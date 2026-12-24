//! Browse's WHY for a three-player solve: what a bet earns more than a check
//! for every hand, split by what the two other players do
//! (`solver::multiway::reasons`).
//!
//! It is worked out in turns as in `why.rs`, with the solver unlocked in
//! between, and the newest request wins. There is no private copy of the
//! solve here: a line the range hardly takes is refused in words.

use std::{
    sync::{atomic::AtomicU64, LazyLock, Weak},
    time::{Duration, Instant},
};

use solver::multiway::{reasons::MwReasonsView, MwSolver, NP};

use super::*;
use crate::why::{conflict, MOVED, SOLVING, SUPERSEDED};

/// Finished splits kept for a return to the same decision.
const CACHE: usize = 8;
/// How long the solver is held at a time, about.
const TURN: Duration = Duration::from_millis(100);

#[derive(Default)]
struct WhyState {
    /// Id of the newest request; a job that is not the newest stops.
    newest: AtomicU64,
    progress: Mutex<Progress>,
    cache: Mutex<Vec<(Key, Arc<MwReasonsView>)>>,
}

static WHY: LazyLock<WhyState> = LazyLock::new(WhyState::default);

#[derive(Clone, Copy, Default, Serialize)]
pub(crate) struct Progress {
    running: bool,
    done: usize,
    total: usize,
}

/// What a finished split belongs to.
struct Key {
    solver: Weak<Mutex<MwSolver>>,
    /// `multiway_api::answer_id` of the solve it was read from.
    answer: (u32, u32),
    path: String,
    actions: [usize; 2],
    groups: [Vec<u16>; NP],
}

impl Key {
    fn same_solve(&self, other: &Key) -> bool {
        self.solver.ptr_eq(&other.solver) && self.answer == other.answer
    }

    fn same(&self, other: &Key) -> bool {
        self.same_solve(other)
            && self.path == other.path
            && self.actions == other.actions
            && self.groups == other.groups
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WhyRequest {
    path: Vec<PathStep>,
    /// Action index to compare with. Default: the check or the call.
    #[serde(default)]
    base: Option<usize>,
    /// Action index to explain. Default: the bet or raise used most.
    #[serde(default)]
    target: Option<usize>,
    /// For each player a label per hand, in the order of `/api/mw/node` (the
    /// bettor's may be empty): the reply names the hands that stay or fold by
    /// them.
    groups: [Vec<u16>; NP],
}

pub(crate) async fn why_view(
    Json(req): Json<WhyRequest>,
) -> Result<axum::response::Response, ApiError> {
    use axum::response::IntoResponse;
    let solver = multiway_api::session_solver()?;
    let me = {
        // The one this replaces leaves without a word, so what it last said
        // of itself goes now.
        let mut progress = lock_unpoisoned(&WHY.progress);
        *progress = Progress::default();
        WHY.newest.fetch_add(1, Ordering::SeqCst) + 1
    };
    let view = tokio::task::spawn_blocking(move || split(me, &solver, req))
        .await
        .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(&*view).into_response())
}

pub(crate) async fn why_progress() -> Json<Progress> {
    Json(*lock_unpoisoned(&WHY.progress))
}

/// True while a WHY request is being worked on.
pub(crate) fn running() -> bool {
    lock_unpoisoned(&WHY.progress).running
}

/// Says that nothing is worked on any more when a request ends, however it
/// ends, unless a newer one has taken over by then.
struct Ended(u64);

impl Drop for Ended {
    fn drop(&mut self) {
        let mut progress = lock_unpoisoned(&WHY.progress);
        if WHY.newest.load(Ordering::SeqCst) == self.0 {
            progress.running = false;
        }
    }
}

fn split(
    me: u64,
    solver: &Arc<Mutex<MwSolver>>,
    req: WhyRequest,
) -> Result<Arc<MwReasonsView>, ApiError> {
    let (plan, key, mut acc) = {
        let mut s = multiway_api::handler_lock(solver);
        if multiway_api::running() {
            return Err(conflict(SOLVING));
        }
        if s.iteration == 0 {
            return Err(bad_request("The open spot is not solved yet."));
        }
        let Some(answer) = multiway_api::answer_id(&s) else {
            return Err(bad_request(
                "The locks have changed since the solve. Solve again to see why a hand bets.",
            ));
        };
        s.ensure_symmetric();
        let plan = s
            .reasons_plan(&req.path, req.base, req.target)
            .map_err(bad_request)?;
        let actions = [plan.base, plan.target];
        for index in actions {
            let line = [&req.path[..], &[PathStep::Action { index }]].concat();
            if let Some(rare) = s.rare_step(&line).map_err(bad_request)? {
                return Err(bad_request(format!(
                    "Nothing after \"{}\" on the {} is solved: {} takes it only {:.1}% of the time. \
                     WHY needs that play: give it some weight in NODE LOCKING there and solve again.",
                    rare.action,
                    ["flop", "turn", "river"][rare.street as usize],
                    s.seat_name(rare.player as usize),
                    rare.share * 100.0
                )));
            }
        }
        let acc = s.reasons_acc(&plan, &req.groups).map_err(bad_request)?;
        let key = Key {
            solver: Arc::downgrade(solver),
            answer,
            path: serde_json::to_string(&req.path).unwrap_or_default(),
            actions,
            groups: req.groups,
        };
        (plan, key, acc)
    };
    let kept = |cache: &[(Key, Arc<MwReasonsView>)]| {
        let hit = cache.iter().find(|(k, _)| k.same(&key));
        hit.map(|(_, view)| view.clone())
    };
    if let Some(view) = kept(&lock_unpoisoned(&WHY.cache)) {
        return Ok(view);
    }

    let newest = || WHY.newest.load(Ordering::SeqCst) == me;
    let set = |done| {
        let mut progress = lock_unpoisoned(&WHY.progress);
        if newest() {
            *progress = Progress {
                running: true,
                done,
                total: plan.len(),
            };
        }
    };
    let _ended = Ended(me);
    let (mut done, mut turn) = (0, 1);
    let view = loop {
        if !newest() {
            return Err(conflict(SUPERSEDED));
        }
        set(done);
        let still_open = multiway_api::session_solver().is_ok_and(|s| Arc::ptr_eq(&s, solver));
        // (as a handler: a solve that has started meanwhile lets this in
        // between two rounds, to be told that it is over)
        let s = multiway_api::handler_lock(solver);
        let same = multiway_api::answer_id(&s) == Some(key.answer);
        if !still_open || multiway_api::running() || !same {
            return Err(conflict(MOVED));
        }
        if done == plan.len() {
            break s.reasons_finish(&plan, acc);
        }
        let held = Instant::now();
        let end = (done + turn).min(plan.len());
        s.reasons_step(&plan, done..end, &mut acc);
        drop(s);
        done = end;
        let held = held.elapsed();
        if held < TURN / 2 {
            turn *= 2;
        } else if held > TURN {
            turn = turn.div_ceil(2);
        }
        multiway_api::yield_to_waiters();
    };
    let view = Arc::new(view);
    let mut cache = lock_unpoisoned(&WHY.cache);
    cache.retain(|(k, _)| k.same_solve(&key));
    if cache.len() >= CACHE {
        cache.remove(0);
    }
    cache.push((key, view.clone()));
    Ok(view)
}
