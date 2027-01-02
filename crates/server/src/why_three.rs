//! Browse's WHY for a three-player solve: what a bet earns more than a check
//! for every hand, split by what the two other players do
//! (`solver::multiway::reasons`).
//!
//! It is worked out in turns as in `why.rs`, with the solver unlocked in
//! between, and the newest request wins. There is no private copy of the
//! solve here: a line the range hardly takes is refused in words.
//!
//! Practice asks for the same splits and shows one hand of them
//! (`of_answer`): a round comes back to the same few decisions of the first
//! street, and they are remembered. My Hands splits for one hand alone
//! (hands_three.rs) and keeps it in the same shape (`of_hand`).

use std::{
    sync::{atomic::AtomicU64, LazyLock, Weak},
    time::{Duration, Instant},
};

use solver::{
    multiway::{query::walk, reasons::MwReasonsView, MwSolver, NP},
    query::ActionView,
    reasons::PLAYED,
};

use super::*;
use crate::why::{conflict, MOVED, SOLVING, SUPERSEDED};

/// Finished splits kept for a return to the same decision: enough for a round
/// of practice, whose hands all come back to the first street's few with their
/// own later ones in between. One is a megabyte at most.
const CACHE: usize = 32;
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
    let view = tokio::task::spawn_blocking(move || split(Some(me), &solver, req))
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

/// The kind of every hand on the board at the decision at `path`: the labels
/// the page sends as `groups`.
pub(crate) fn kinds(s: &MwSolver, path: &[PathStep]) -> Result<[Vec<u16>; NP], String> {
    let dealt = walk(s, path)?.2;
    let board = [&s.spot.board[..], dealt.as_slice()].concat();
    let kind = |p: usize| {
        let hands = s.spot.hands[p].iter().map(|h| {
            let (made, draw) = solver::report::classify(&board, h.c1, h.c2);
            solver::reasons::story_group(made, draw)
        });
        hands.collect()
    };
    Ok(std::array::from_fn(kind))
}

/// `chosen` with every other choice that has solved play behind it (a fold
/// needs none), as [base, target]: the louder of two comes later in the tree.
pub(crate) fn against_others(
    actions: &[ActionView],
    freqs: &[f64],
    chosen: usize,
) -> Vec<[usize; 2]> {
    let solved = |a: usize| actions[a].kind == "fold" || freqs[a] >= PLAYED as f64;
    let others = (0..actions.len()).filter(|&a| a != chosen && solved(a));
    others.map(|a| [chosen.min(a), chosen.max(a)]).collect()
}

/// A split with one of its hands alone, as a decision keeps it (`whys`); none
/// for a hand that goes with no holdings of the others.
pub(crate) fn of_hand(view: &MwReasonsView, hand: usize) -> Option<serde_json::Value> {
    let hand = &view.hands[hand];
    hand.gain?;
    Some(serde_json::json!({
        "base": view.base, "target": view.target, "groups": view.groups, "hands": [hand],
    }))
}

/// WHY for an answer in practice: `hand`'s part of each of these splits
/// ([base, target]) at `path`.
pub(crate) async fn of_answer(
    solver: Arc<Mutex<MwSolver>>,
    path: Vec<PathStep>,
    splits: Vec<[usize; 2]>,
    groups: [Vec<u16>; NP],
    hand: usize,
) -> Result<Vec<serde_json::Value>, ApiError> {
    tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        for [base, target] in splits {
            let req = WhyRequest {
                path: path.clone(),
                base: Some(base),
                target: Some(target),
                groups: groups.clone(),
            };
            out.extend(of_hand(&*split(None, &solver, req)?, hand));
        }
        Ok(out)
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
}

/// `me`: the request's id where a newer one ends it, none for one that is
/// always finished.
fn split(
    me: Option<u64>,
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
        let streets = ["flop", "turn", "river"];
        if !plan.quick {
            return Err(bad_request(format!(
                "This spot is too big to work out WHY on the {}. Pick a decision on a later street.",
                streets[s.spot.tree.root_street as usize]
            )));
        }
        let actions = [plan.base, plan.target];
        let what = s.range_play(&req.path).map_err(bad_request)?.2;
        // (nothing is played behind a fold)
        for index in actions.into_iter().filter(|&a| what[a].kind != "fold") {
            let line = [&req.path[..], &[PathStep::Action { index }]].concat();
            if let Some(rare) = s.rare_step(&line).map_err(bad_request)? {
                return Err(bad_request(format!(
                    "Nothing after \"{}\" on the {} is solved: {} takes it {} of the time. \
                     With three players WHY cannot explain what comes after it yet.",
                    rare.action,
                    streets[rare.street as usize],
                    s.seat_name(rare.player as usize),
                    crate::why::how_seldom(rare.share)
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
    {
        // (the one asked for last goes last: practice comes back to a few)
        let mut cache = lock_unpoisoned(&WHY.cache);
        if let Some(at) = cache.iter().position(|(k, _)| k.same(&key)) {
            cache[at..].rotate_left(1);
            return Ok(cache[cache.len() - 1].1.clone());
        }
    }

    let newest = || me.is_none_or(|me| WHY.newest.load(Ordering::SeqCst) == me);
    let set = |done| {
        let mut progress = lock_unpoisoned(&WHY.progress);
        if me.is_some() && newest() {
            *progress = Progress {
                running: true,
                done,
                total: plan.len(),
            };
        }
    };
    let _ended = me.map(Ended);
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
