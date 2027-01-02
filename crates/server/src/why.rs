//! Browse's WHY view: what a bet gains over a check for every hand, split by
//! what the other player holds and how they answer (`solver::reasons`).
//!
//! The split walks the tree for some of the acting player's hands at a time
//! (`Solver::reasons_step`): a second or so on a wide flop, far less on later
//! streets. The work is done in turns with the solver unlocked in between, so
//! Browse keeps answering while it runs, and `GET /api/why/progress` says how
//! far it is. Only the newest request is worked on: an older one ends as soon
//! as a newer one arrives.
//!
//! Where the range hardly ever takes one of the two actions compared (a
//! range bet: the check line was never solved), the split is made on a
//! private copy of the solve in which every hand takes that action half the
//! time and which is solved on first. The session's own strategies
//! and locks are never touched, and the answer is shown with the session's
//! own frequencies. One copy is kept, for the other bet sizes at the same
//! decision; it goes when the spot or its strategies change.

use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex, Weak,
};

use axum::{extract::State, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use solver::{
    query::PathStep,
    reasons::{RareStep, ReasonsPlan, ReasonsView},
    Solver,
};

use crate::{bad_request, browse_lock, lock_unpoisoned, share, ApiError, AppState};

/// Finished splits kept for a return to the same decision.
const CACHE: usize = 8;

/// The private copy's solve: its accuracy aim as a share of the session's
/// own accuracy, the bounds of that aim (% of the pot), and the bounds of the
/// rounds it may add, which are twice the session's own. Measured on a wide
/// single-raised flop solved to 0.08% in 140 rounds: at that same accuracy
/// (160 more rounds) the gains read 5% under where they settle, at half of it
/// (about 260 more) 2% under.
const LINE_TIGHTER: f64 = 0.5;
const LINE_TARGET: (f64, f64) = (0.03, 0.2);
const LINE_ROUNDS: (u32, u32) = (200, 1000);

#[derive(Default)]
pub(crate) struct WhyState {
    /// Id of the newest request; a job that is not the newest stops.
    newest: AtomicU64,
    progress: Mutex<WhyProgress>,
    cache: Mutex<Vec<(WhyKey, Arc<ReasonsView>)>>,
    aside: Mutex<Option<Aside>>,
}

impl WhyState {
    /// Drop the private copy (the spot is going, or a solve starts and wants
    /// the memory).
    pub(crate) fn forget_aside(&self) {
        *lock_unpoisoned(&self.aside) = None;
    }

    /// True while a WHY request is being worked on.
    pub(crate) fn running(&self) -> bool {
        lock_unpoisoned(&self.progress).running
    }
}

#[derive(Clone, Copy, Default, Serialize)]
pub(crate) struct WhyProgress {
    running: bool,
    done: usize,
    total: usize,
    /// A hardly played line is being solved on the private copy first.
    line: bool,
    /// Rounds that solve has run so far.
    line_rounds: u32,
}

/// The private copy in which the hardly played `actions` at `path` are
/// played, solved; and the state of the session's solve it was copied at.
struct Aside {
    solver: Weak<Mutex<Solver>>,
    path: String,
    actions: Vec<usize>,
    iteration: u32,
    locks: u64,
    copy: Arc<Solver>,
}

/// What a finished split belongs to: the decision, the two actions, the
/// caller's hand groups and the state of the strategies it was read from.
struct WhyKey {
    solver: Weak<Mutex<Solver>>,
    path: String,
    base: usize,
    target: usize,
    groups: Vec<u16>,
    iteration: u32,
    locks: u64,
}

impl WhyKey {
    fn same(&self, other: &WhyKey) -> bool {
        self.solver.ptr_eq(&other.solver)
            && self.path == other.path
            && self.base == other.base
            && self.target == other.target
            && self.iteration == other.iteration
            && self.locks == other.locks
            && self.groups == other.groups
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WhyRequest {
    path: Vec<PathStep>,
    /// Action index to compare with (a check or a call). Default: the first.
    #[serde(default)]
    base: Option<usize>,
    /// Action index to explain (a bet or a raise). Default: the one used most.
    #[serde(default)]
    target: Option<usize>,
    /// A label per hand of the other player, in the order of that player's
    /// hands in `/api/node`: the reply names which labels each reason comes
    /// from. The page sends its own hand types.
    groups: Vec<u16>,
}

pub(crate) fn conflict(msg: &str) -> ApiError {
    (StatusCode::CONFLICT, msg.to_string())
}

pub(crate) const SOLVING: &str = "a solve is running: stop it or let it finish first";
pub(crate) const MOVED: &str = "the strategies changed while this was being worked out";
pub(crate) const SUPERSEDED: &str = "a newer request replaced this one";
pub(crate) const OTHER_SPOT: &str = "Another spot was opened since then.";

pub(crate) async fn why_view(
    state: State<Arc<AppState>>,
    req: Json<WhyRequest>,
) -> Result<axum::response::Response, ApiError> {
    use axum::response::IntoResponse;
    let view = why_split(state, req).await?;
    Ok(Json(&*view).into_response())
}

async fn why_split(
    State(state): State<Arc<AppState>>,
    Json(req): Json<WhyRequest>,
) -> Result<Arc<ReasonsView>, ApiError> {
    let (solver, lock_gen) = crate::session_solver(&state)?;
    if lock_unpoisoned(&state.status).busy() {
        return Err(conflict(SOLVING));
    }
    let me = state.why.newest.fetch_add(1, Ordering::SeqCst) + 1;
    let app = state.clone();
    tokio::task::spawn_blocking(move || run(&app, me, &solver, &lock_gen, &req))
        .await
        .map_err(|e| bad_request(e.to_string()))?
}

pub(crate) async fn why_progress(State(state): State<Arc<AppState>>) -> Json<WhyProgress> {
    Json(*lock_unpoisoned(&state.why.progress))
}

/// Clears `WhyProgress` when a request exits without storing a completed
/// result, as long as no newer request has taken over.
struct ClearProgress<'a> {
    why: &'a WhyState,
    me: u64,
    done: bool,
}

impl Drop for ClearProgress<'_> {
    fn drop(&mut self) {
        if !self.done {
            let mut prog = lock_unpoisoned(&self.why.progress);
            if self.why.newest.load(Ordering::SeqCst) == self.me {
                *prog = WhyProgress::default();
            }
        }
    }
}

fn run(
    app: &AppState,
    me: u64,
    solver: &Arc<Mutex<Solver>>,
    lock_gen: &AtomicU64,
    req: &WhyRequest,
) -> Result<Arc<ReasonsView>, ApiError> {
    let mut guard = ClearProgress {
        why: &app.why,
        me,
        done: false,
    };
    let newest = || app.why.newest.load(Ordering::SeqCst) == me;
    let set = |p: WhyProgress| {
        let mut prog = lock_unpoisoned(&app.why.progress);
        if newest() {
            *prog = p;
        }
    };
    let locks = lock_gen.load(Ordering::Relaxed);
    let runs = {
        let st = lock_unpoisoned(&app.status);
        if st.busy() {
            return Err(conflict(MOVED));
        }
        st.solves
    };
    let plan = {
        let mut s = browse_lock(solver);
        if lock_gen.load(Ordering::Relaxed) != locks || lock_unpoisoned(&app.status).busy() {
            return Err(conflict(MOVED));
        }
        // the pieces lean on suit-symmetric strategies, as /api/node does
        s.ensure_symmetric();
        if let Some(rare) = s.rare_step(&req.path).map_err(bad_request)? {
            return Err(bad_request(never_solved(&s, &rare)));
        }
        s.reasons_plan(&req.path, req.base, req.target)
            .map_err(bad_request)?
    };
    let path = serde_json::to_string(&req.path).unwrap_or_default();
    let key = WhyKey {
        solver: Arc::downgrade(solver),
        path: path.clone(),
        base: plan.base,
        target: plan.target,
        groups: req.groups.clone(),
        iteration: plan.iteration,
        locks,
    };
    {
        // A refinement or undo can change play without advancing iteration.
        // Serialize both cache hits and publication with the strategy swap.
        let _session = current_session(app, solver, locks, runs, &newest)?;
        if let Some((_, hit)) = lock_unpoisoned(&app.why.cache)
            .iter()
            .find(|(k, _)| k.same(&key))
        {
            // `guard` resets progress even on a hit that skips the loop.
            return Ok(hit.clone());
        }
    }
    // Validate `req.groups` before `line_copy` so bad groups never pay for a
    // private solve; `copy` shares the same `Arc<Spot>`, so `acc` fits both.
    let mut acc = browse_lock(solver)
        .reasons_acc(&plan, &req.groups)
        .map_err(bad_request)?;

    // the session's solve is no longer the one the plan was read from
    let moved = || {
        let still_loaded = lock_unpoisoned(&app.session)
            .as_ref()
            .is_some_and(|s| Arc::ptr_eq(&s.solver, solver));
        !still_loaded
            || lock_gen.load(Ordering::Relaxed) != locks
            || browse_lock(solver).iteration != plan.iteration
    };
    let total = plan.len();
    let copy = if plan.unsolved().is_empty() {
        None
    } else {
        Some(line_copy(
            app, solver, &path, req, &plan, locks, runs, &moved, &newest, &set,
        )?)
    };
    // on the copy the two actions are the ones asked for, both played
    let side = match &copy {
        Some(c) => {
            let mut p = c
                .reasons_plan(&req.path, Some(plan.base), Some(plan.target))
                .map_err(bad_request)?;
            p.mark_solved(true, true);
            Some(p)
        }
        None => None,
    };
    let work = side.as_ref().unwrap_or(&plan);

    set(WhyProgress {
        running: true,
        total,
        ..Default::default()
    });
    // One turn is one walk with some of the hands, then other requests get in.
    let turn = work.turn();
    let mut done = 0;
    let mut result = loop {
        if !newest() {
            return Err(conflict(SUPERSEDED));
        }
        if moved() {
            set(WhyProgress::default());
            return Err(conflict(MOVED));
        }
        let end = (done + turn).min(total);
        match &copy {
            // the copy is this job's own: nobody waits for it
            Some(c) => {
                if done >= total {
                    break c.reasons_finish(work, &acc);
                }
                c.reasons_step(work, done..end, &req.groups, &mut acc);
            }
            None => {
                let s = browse_lock(solver);
                if s.iteration != plan.iteration {
                    drop(s);
                    set(WhyProgress::default());
                    return Err(conflict(MOVED));
                }
                if done >= total {
                    break s.reasons_finish(work, &acc);
                }
                s.reasons_step(work, done..end, &req.groups, &mut acc);
            }
        }
        done = end;
        set(WhyProgress {
            running: true,
            done,
            total,
            ..Default::default()
        });
        // a std mutex is not fair: step aside so a waiting Browse request gets it
        std::thread::sleep(std::time::Duration::from_millis(2));
    };
    if copy.is_some() {
        // the numbers are the copy's, the frequencies the session's own
        result.show_as(&plan);
    }
    let result = Arc::new(result);
    let _session = current_session(app, solver, locks, runs, &newest)?;
    let mut cache = lock_unpoisoned(&app.why.cache);
    // splits of spots that are gone, or of strategies that have moved, go first
    cache.retain(|(k, _)| {
        k.solver.strong_count() > 0
            && !(k.solver.ptr_eq(&key.solver)
                && (k.iteration != key.iteration || k.locks != key.locks))
    });
    if cache.len() >= CACHE {
        cache.remove(0);
    }
    cache.push((key, result.clone()));
    drop(cache);
    set(WhyProgress {
        done: total,
        total,
        ..Default::default()
    });
    guard.done = true;
    Ok(result)
}

/// For a sentence about a rare step: who takes it, on which street, and how
/// often.
fn seldom(solver: &Solver, rare: &RareStep) -> (String, &'static str, String) {
    let who = match &solver.positions {
        Some(names) => names[rare.player as usize].clone(),
        None => ["OOP", "IP"][rare.player as usize].to_string(),
    };
    let street = ["flop", "turn", "river"][(rare.street as usize).min(2)];
    (who, street, how_seldom(rare.share))
}

/// "only 1.2%", and for what would read "0.0%" the words for it.
pub(crate) fn how_seldom(share: f32) -> String {
    if share < 0.001 {
        "less than 0.1%".into()
    } else {
        format!("only {:.1}%", share * 100.0)
    }
}

/// Words for a decision that sits behind a step nobody was trained on.
pub(crate) fn never_solved(solver: &Solver, rare: &RareStep) -> String {
    let (who, street, often) = seldom(solver, rare);
    format!(
        "Nothing after \"{}\" on the {street} is solved: {who} takes it {often} of the time. \
         To study this line, give that action some weight in NODE LOCKING on the {street} and solve again.",
        rare.action
    )
}

/// Words for solving further from such a decision: that makes the play right,
/// not the hands that get there.
pub(crate) fn leftover_hands(solver: &Solver, rare: &RareStep) -> String {
    let (who, street, often) = seldom(solver, rare);
    format!(
        "{who} takes \"{}\" on the {street} {often} of the time, so the hands that get here are \
         leftovers, not a real range. SOLVE finds the right play for these hands, but it cannot \
         change them. To study this line, give that action some weight in NODE LOCKING on the \
         {street} and solve again.",
        rare.action
    )
}

/// Sets the flag when it goes, however the work under it ends.
struct Raise<'a>(&'a AtomicBool);

impl Drop for Raise<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

// LOAD, RE-SOLVE, refinement and undo serialize changes under the session
// lock. Recheck even for work too short for a watcher to have run.
fn current_session<'a>(
    app: &'a AppState,
    solver: &Arc<Mutex<Solver>>,
    locks: u64,
    runs: u32,
    newest: &dyn Fn() -> bool,
) -> Result<std::sync::MutexGuard<'a, Option<crate::Session>>, ApiError> {
    let session = lock_unpoisoned(&app.session);
    if !newest() {
        return Err(conflict(SUPERSEDED));
    }
    let same = session.as_ref().is_some_and(|s| {
        Arc::ptr_eq(&s.solver, solver) && s.lock_gen.load(Ordering::Relaxed) == locks
    });
    let status = lock_unpoisoned(&app.status);
    if !same || status.busy() || status.solves != runs {
        return Err(conflict(MOVED));
    }
    Ok(session)
}

/// The private copy for `plan`'s decision: the kept one when it still fits,
/// else a new one, solved on until it is as accurate as the session's solve.
/// Ends early (409) when the request is replaced or the session's solve
/// moves.
#[allow(clippy::too_many_arguments)]
fn line_copy(
    app: &AppState,
    solver: &Arc<Mutex<Solver>>,
    path: &str,
    req: &WhyRequest,
    plan: &ReasonsPlan,
    locks: u64,
    runs: u32,
    moved: &(dyn Fn() -> bool + Sync),
    newest: &(dyn Fn() -> bool + Sync),
    set: &dyn Fn(WhyProgress),
) -> Result<Arc<Solver>, ApiError> {
    // A short solve can finish before the watcher gets its first timeslice.
    // Check synchronously too, including before caching an old session's copy.
    let cancelled = || !newest() || moved() || lock_unpoisoned(&app.status).busy();
    let conflict_reason = || conflict(if newest() { MOVED } else { SUPERSEDED });
    if cancelled() {
        return Err(conflict_reason());
    }
    let actions = plan.unsolved();
    let from = Arc::downgrade(solver);
    let mut solved_to = lock_unpoisoned(&app.status).exploit_pct;
    let current_session = || current_session(app, solver, locks, runs, newest);
    {
        let _session = current_session()?;
        let mut kept = lock_unpoisoned(&app.why.aside);
        match kept.as_ref() {
            Some(a)
                if a.solver.ptr_eq(&from)
                    && a.path == path
                    && a.iteration == plan.iteration
                    && a.locks == locks
                    && actions.iter().all(|x| a.actions.contains(x)) =>
            {
                return Ok(a.copy.clone())
            }
            // the old copy makes room before the new one is made
            _ => *kept = None,
        }
    }
    const CANNOT: &str = "WHY cannot work out the line the range hardly plays here";
    let mut copy = {
        let s = browse_lock(solver);
        if let Err(need_mb) = crate::room_for_copy(&s) {
            return Err(bad_request(format!(
                "{CANNOT}: it needs {need_mb:.0} MB of free memory."
            )));
        }
        s.fork()
            .map_err(|e| bad_request(format!("{CANNOT}: {e}.")))?
    };
    // The new line starts behind the rest, so the aim is tighter than the
    // session's own accuracy. A loaded save does not say how accurate it is:
    // measured here, before the copy is changed.
    if solved_to <= 0.0 {
        solved_to = copy.exploitability() / copy.spot.tree.config.starting_pot * 100.0;
    }
    let target = (solved_to * LINE_TIGHTER).clamp(LINE_TARGET.0, LINE_TARGET.1);
    copy.play_sometimes(&req.path, &actions)
        .map_err(bad_request)?;
    let rounds = plan
        .iteration
        .saturating_mul(2)
        .clamp(LINE_ROUNDS.0, LINE_ROUNDS.1);
    let progress = |rounds: u32| {
        set(WhyProgress {
            running: true,
            total: plan.len(),
            line: true,
            line_rounds: rounds,
            ..Default::default()
        })
    };
    progress(0);
    if cancelled() {
        return Err(conflict_reason());
    }
    share::make_way(app);
    let (stop, over) = (AtomicBool::new(false), AtomicBool::new(false));
    std::thread::scope(|sc| {
        // the solve only looks at the flag: something has to raise it
        sc.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                if cancelled() {
                    stop.store(true, Ordering::Relaxed);
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        });
        let _over = Raise(&over);
        crate::report_solve_watch(&mut copy, rounds, target, &stop, &|it, _| progress(it));
    });
    if stop.load(Ordering::Relaxed) || cancelled() {
        set(WhyProgress::default());
        return Err(conflict_reason());
    }
    copy.ensure_symmetric();
    let copy = Arc::new(copy);
    let _session = current_session()?;
    *lock_unpoisoned(&app.why.aside) = Some(Aside {
        solver: from,
        path: path.to_string(),
        actions,
        iteration: plan.iteration,
        locks,
        copy: copy.clone(),
    });
    Ok(copy)
}

/// At most this many hands in one `/api/why/against` request: the combos of
/// one hand of the chart (twelve for an offsuit one).
const AGAINST_HANDS: usize = 16;
const NOT_READY: &str = "WHY has to work this decision out first";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AgainstRequest {
    path: Vec<PathStep>,
    /// As in `WhyRequest`.
    #[serde(default)]
    base: Option<usize>,
    #[serde(default)]
    target: Option<usize>,
    /// The acting player's hands that are asked about, each by its two cards.
    hands: Vec<[u8; 2]>,
    /// As in `WhyRequest`, and the same labels as were sent there: a part is
    /// made of whole kinds of hand, so other labels give other parts.
    groups: Vec<u16>,
}

/// `POST /api/why/against`: which of the other player's hands each part of
/// some hands' splits comes from, for the small chart in Browse's hand popup.
/// `{hands: [{opp, from} | null, ...]}` in the order asked: what the other
/// player holds as the hand's two cards meet it, and per part the hands it
/// comes from, the lists My Hands keeps with a checked hand (`opp_of` and
/// `from_of` in hands.rs; web/js/hand_who.js reads them). `null` for a hand
/// that is not in the range or has no split.
///
/// Asked once `/api/why` has answered for the decision, and read from the
/// same strategies: the session's solve, or the private copy when the range
/// hardly takes one of the two actions (409 when that copy is gone, as while
/// a solve runs). It is one walk of the tree per hand, in between the other
/// Browse requests, and does not replace a `/api/why` in flight.
pub(crate) async fn why_against(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AgainstRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (solver, lock_gen) = crate::session_solver(&state)?;
    if lock_unpoisoned(&state.status).busy() {
        return Err(conflict(SOLVING));
    }
    if req.hands.len() > AGAINST_HANDS {
        return Err(bad_request(format!(
            "at most {AGAINST_HANDS} hands at a time"
        )));
    }
    let app = state.clone();
    tokio::task::spawn_blocking(move || against(&app, &solver, &lock_gen, &req))
        .await
        .map_err(|e| bad_request(e.to_string()))?
        .map(Json)
}

fn against(
    app: &AppState,
    solver: &Arc<Mutex<Solver>>,
    lock_gen: &AtomicU64,
    req: &AgainstRequest,
) -> Result<serde_json::Value, ApiError> {
    let locks = lock_gen.load(Ordering::Relaxed);
    let (plan, board) = {
        let mut s = browse_lock(solver);
        if lock_unpoisoned(&app.status).busy() {
            return Err(conflict(SOLVING));
        }
        s.ensure_symmetric();
        if let Some(rare) = s.rare_step(&req.path).map_err(bad_request)? {
            return Err(bad_request(never_solved(&s, &rare)));
        }
        let plan = s
            .reasons_plan(&req.path, req.base, req.target)
            .map_err(bad_request)?;
        // the board as it lies at the decision, in the suits on the screen
        let mut board = s.spot.board.clone();
        for step in &req.path {
            if let PathStep::Card { card } = step {
                board.push(solver::cards::card_from_str(card).map_err(bad_request)?);
            }
        }
        (plan, board)
    };
    // where the range hardly takes one of the two actions, `/api/why` read
    // its numbers off the private copy: so does this
    let copy = if plan.unsolved().is_empty() {
        None
    } else {
        let path = serde_json::to_string(&req.path).unwrap_or_default();
        let actions = plan.unsolved();
        let kept = lock_unpoisoned(&app.why.aside);
        match kept.as_ref() {
            Some(a)
                if a.solver.ptr_eq(&Arc::downgrade(solver))
                    && a.path == path
                    && a.iteration == plan.iteration
                    && a.locks == locks
                    && actions.iter().all(|x| a.actions.contains(x)) =>
            {
                Some(a.copy.clone())
            }
            _ => return Err(conflict(NOT_READY)),
        }
    };
    let side = match &copy {
        Some(c) => {
            let mut p = c
                .reasons_plan(&req.path, Some(plan.base), Some(plan.target))
                .map_err(bad_request)?;
            p.mark_solved(true, true);
            Some(p)
        }
        None => None,
    };
    let work = side.as_ref().unwrap_or(&plan);
    let who = plan.player;
    let one = |s: &Solver, cards: [u8; 2]| -> Result<serde_json::Value, ApiError> {
        let Some(mine) = s.spot.hands[who]
            .iter()
            .position(|h| crate::hands::same_combo((h.c1, h.c2), (cards[0], cards[1])))
        else {
            return Ok(serde_json::Value::Null);
        };
        let (hand, against) = s
            .reasons_one(work, mine, &req.groups)
            .map_err(bad_request)?;
        Ok(if hand.parts.is_some() {
            serde_json::json!({
                "opp": crate::hands::opp_of(s, who, &board, &against),
                "from": crate::hands::from_of(s, who, &board, &against),
            })
        } else {
            serde_json::Value::Null
        })
    };
    let mut out = Vec::with_capacity(req.hands.len());
    for &cards in &req.hands {
        out.push(match &copy {
            // the copy is nobody else's
            Some(c) => one(c, cards)?,
            // a hand at a time, so other Browse requests get in between
            None => {
                let s = browse_lock(solver);
                if s.iteration != plan.iteration
                    || lock_gen.load(Ordering::Relaxed) != locks
                    || lock_unpoisoned(&app.status).busy()
                {
                    return Err(conflict(MOVED));
                }
                one(&s, cards)?
            }
        });
    }
    Ok(serde_json::json!({ "hands": out }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{install_session, Session, StatusInfo};
    use solver::{Spot, SpotConfig};
    use std::sync::atomic::AtomicBool;

    fn session() -> (Arc<AppState>, Arc<Mutex<Solver>>) {
        let config: SpotConfig = serde_json::from_str(
            r#"{
            "board":"Ks8s4d2c", "range_oop":"QQ-99,AQs,KQs,JTs,T9s,AQo", "range_ip":"AA-TT,AKs,KQs,QJs,76s,AKo",
            "tree":{"starting_pot":20.0,"effective_stack":90.0,
                "oop":[{},{"bet":[{"PotPct":66.0}],"raise":[{"PotPct":60.0}]},{"bet":[{"PotPct":66.0}]}],
                "ip":[{},{"bet":[{"PotPct":50.0}],"raise":[{"PotPct":60.0}]},{"bet":[{"PotPct":66.0}]}]}
        }"#,
        )
        .unwrap();
        let mut solver = Solver::new(Arc::new(Spot::new(config).unwrap()));
        for _ in 0..30 {
            solver.iterate();
        }
        let solver = Arc::new(Mutex::new(solver));
        let state = Arc::new(AppState::default());
        install_session(
            &state,
            Session {
                solver: solver.clone(),
                stop: Arc::new(AtomicBool::new(false)),
                worker: None,
                lock_gen: Arc::new(AtomicU64::new(0)),
            },
            StatusInfo {
                state: "done".into(),
                ..Default::default()
            },
        );
        (state, solver)
    }

    fn request(solver: &Mutex<Solver>, path: Vec<PathStep>) -> WhyRequest {
        let s = lock_unpoisoned(solver);
        let p = s.node_view(&path).unwrap().player.unwrap() as usize;
        WhyRequest {
            path,
            base: None,
            target: None,
            groups: vec![0; s.spot.hands[1 - p].len()],
        }
    }

    #[tokio::test]
    async fn the_split_matches_the_ev_gap_and_a_second_ask_is_remembered() {
        // IP after OOP's check, where both the check and the bet are played
        let (state, solver, path) = ip_checks(0.4);
        let view = why_split(State(state.clone()), Json(request(&solver, path.clone())))
            .await
            .unwrap();
        assert!(!view.aside && view.base_solved && view.target_solved);
        assert!(lock_unpoisoned(&state.why.aside).is_none());
        let node = lock_unpoisoned(&solver).node_view(&path).unwrap();
        // what an action is worth to each hand: with its best reply after it
        // where the range plays the action, its average play where it hardly does
        let worth = |a: usize, solved: bool| -> Vec<Option<f32>> {
            let hands = &node.players[view.player as usize].hands;
            if !solved {
                return hands
                    .iter()
                    .map(|h| h.evs.as_ref().and_then(|e| e[a]))
                    .collect();
            }
            let s = lock_unpoisoned(&solver);
            let p = view.player as usize;
            let walk = s.walk_path(&path).unwrap();
            let n = &s.spot.tree.nodes[walk.node_idx as usize];
            let child = s.spot.tree.children[n.children_start as usize + a];
            let cfv = s.traverse_br(child, p, &walk.reach[1 - p], walk.dealt);
            hands
                .iter()
                .zip(cfv)
                .map(|(h, c)| (h.valid > 1e-9).then(|| c / h.valid + n.put[p] as f32))
                .collect()
        };
        let base = worth(view.base, view.base_solved);
        let target = worth(view.target, view.target_solved);
        let mut seen = 0;
        for (i, h) in view.hands.iter().enumerate() {
            let (Some(gain), Some(parts)) = (h.gain, h.parts) else {
                continue;
            };
            let gap = target[i].unwrap() - base[i].unwrap();
            assert!((gap - gain).abs() < 5e-3, "{}: {gap} vs {gain}", h.combo);
            assert!(
                (parts.iter().sum::<f32>() - gain).abs() < 2e-3,
                "{}",
                h.combo
            );
            seen += 1;
        }
        assert!(seen > 10);
        let p = why_progress(State(state.clone())).await.0;
        assert!(!p.running);
        // progress counts the acting player's hands
        assert_eq!((p.done, p.total), (view.hands.len(), view.hands.len()));
        // the same question again is the very same answer, not a second run
        let again = why_split(State(state.clone()), Json(request(&solver, path.clone())))
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&view, &again));
        // more iterations: the remembered answer is no longer offered
        lock_unpoisoned(&solver).iterate();
        let fresh = why_split(State(state.clone()), Json(request(&solver, path)))
            .await
            .unwrap();
        assert!(!Arc::ptr_eq(&view, &fresh));
        assert_eq!(lock_unpoisoned(&state.why.cache).len(), 1);
    }

    #[tokio::test]
    async fn it_refuses_plainly() {
        let (state, solver) = session();
        // a chance node: nobody acts
        let err = why_split(
            State(state.clone()),
            Json(WhyRequest {
                path: vec![PathStep::Action { index: 0 }, PathStep::Action { index: 0 }],
                base: None,
                target: None,
                groups: vec![],
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        // while a solve runs
        lock_unpoisoned(&state.status).state = "running".into();
        let err = why_split(State(state.clone()), Json(request(&solver, vec![])))
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
        assert!(err.1.contains("solve is running"), "{}", err.1);
        // no spot at all
        let empty = Arc::new(AppState::default());
        let err = why_split(State(empty), Json(request(&solver, vec![])))
            .await
            .unwrap_err();
        assert!(err.1.contains("no spot"), "{}", err.1);
    }

    /// The session with IP betting 99% of the time after OOP's check.
    fn range_bet_session() -> (Arc<AppState>, Arc<Mutex<Solver>>, Vec<PathStep>) {
        ip_checks(0.01)
    }

    /// The session with every hand of IP checking `share` of the time after
    /// OOP's check (a lock), solved on with it.
    fn ip_checks(share: f32) -> (Arc<AppState>, Arc<Mutex<Solver>>, Vec<PathStep>) {
        use solver::query::{HandEdit, LockMode};
        let (state, solver) = session();
        let path = vec![PathStep::Action { index: 0 }];
        {
            let mut s = lock_unpoisoned(&solver);
            let edits = s.spot.hands[1]
                .iter()
                .map(|h| HandEdit {
                    combo: solver::combo_to_string(h.c1, h.c2),
                    freqs: vec![share, 1.0 - share],
                })
                .collect();
            s.lock_node(&path, LockMode::Hands { edits }, "IP's bet".into())
                .unwrap();
            for _ in 0..30 {
                s.iterate();
            }
        }
        (state, solver, path)
    }

    #[tokio::test]
    async fn a_range_bet_is_split_on_a_private_copy_and_the_solve_stays_as_it_is() {
        let (state, solver, path) = range_bet_session();
        let before = {
            let mut s = lock_unpoisoned(&solver);
            s.ensure_symmetric();
            (s.iteration, s.locks.clone(), s.node_view(&path).unwrap())
        };
        let view = why_split(State(state.clone()), Json(request(&solver, path.clone())))
            .await
            .unwrap();
        // the numbers come from the copy, where the check is played ...
        assert!(view.aside && view.base_solved && view.target_solved);
        // ... and are shown with what the session's solve does
        assert!((view.base_share - 0.01).abs() < 1e-3, "{}", view.base_share);
        assert!((view.target_share - 0.99).abs() < 1e-3);
        assert_eq!(view.iteration, before.0);
        let mut seen = 0;
        for h in view.hands.iter().filter(|h| h.reach > 1e-6) {
            assert!((h.freq - 0.99).abs() < 1e-4, "{}", h.combo);
            let (Some(gain), Some(parts)) = (h.gain, h.parts) else {
                continue;
            };
            assert!(
                (parts.iter().sum::<f32>() - gain).abs() < 2e-3,
                "{}",
                h.combo
            );
            seen += 1;
        }
        assert!(seen > 10);
        // nothing of the session's solve moved: no lock, no round, no number
        {
            let s = lock_unpoisoned(&solver);
            assert_eq!(s.iteration, before.0);
            assert_eq!(s.locks, before.1);
            let now = s.node_view(&path).unwrap();
            for (a, b) in before.2.players[1].hands.iter().zip(&now.players[1].hands) {
                assert_eq!(a.strategy, b.strategy, "{}", a.combo);
                assert_eq!(a.evs, b.evs, "{}", a.combo);
            }
        }
        let p = why_progress(State(state.clone())).await.0;
        assert!(!p.running && !p.line);
        // the copy is kept: the same decision asked another way solves nothing again
        let kept = || {
            lock_unpoisoned(&state.why.aside)
                .as_ref()
                .map(|a| a.copy.clone())
        };
        let copy = kept().expect("the copy is kept");
        // it went on from the session's answer (counted as a few rounds, see
        // `restart_after_locks`) and solved further
        assert!(copy.iteration > solver::warm::WARM_CLOCK);
        let mut other = request(&solver, path.clone());
        other.groups[0] = 1;
        let again = why_split(State(state.clone()), Json(other)).await.unwrap();
        assert!(again.aside && !Arc::ptr_eq(&view, &again));
        assert!(Arc::ptr_eq(&copy, &kept().unwrap()));
        // behind the check nobody was trained: said plainly, nothing solved for it
        let err = why_split(
            State(state.clone()),
            Json(WhyRequest {
                path: vec![PathStep::Action { index: 0 }, PathStep::Action { index: 0 }],
                base: None,
                target: None,
                groups: vec![],
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert_eq!(
            err.1,
            "Nothing after \"Check\" on the turn is solved: IP takes it only 1.0% of the time. \
             To study this line, give that action some weight in NODE LOCKING on the turn and solve again."
        );
        // a new solve of the spot starts without the copy
        state.why.forget_aside();
        assert!(kept().is_none());
    }

    #[test]
    fn a_report_works_a_range_bet_out_the_same_way() {
        let stop = AtomicBool::new(false);
        let summary = |share: f32, path: &[PathStep]| {
            let (_, solver, _) = ip_checks(share);
            let mut s = lock_unpoisoned(&solver);
            s.ensure_symmetric();
            let (iteration, locks) = (s.iteration, s.locks.clone());
            let out = crate::board_why(&s, path, 60, 0.3, &stop, None);
            // the board's own solve is left as it was
            assert_eq!((s.iteration, &s.locks), (iteration, &locks));
            out
        };
        let after_check = [PathStep::Action { index: 0 }];
        // IP bets 99% after a check: the check is worked out on a copy
        let Ok(range_bet) = summary(0.01, &after_check) else {
            panic!("no summary");
        };
        assert!(range_bet.aside);
        // the frequencies are the board's own: nearly every hand bets
        let (reach, betting) = range_bet
            .groups
            .iter()
            .fold((0.0, 0.0), |(r, b), g| (r + g.reach, b + g.betting));
        assert!((betting / reach - 0.99).abs() < 1e-3, "{}", betting / reach);
        // both played: read off the solve itself
        let Ok(mixed) = summary(0.4, &after_check) else {
            panic!("no summary");
        };
        assert!(!mixed.aside);
        // OOP hardly ever bets first: no bet to explain, nothing is worked out
        let Ok(quiet) = summary(0.4, &[]) else {
            panic!("no summary");
        };
        assert!(!quiet.aside);
        // a STOP during the copy's solve ends the board
        stop.store(true, Ordering::Relaxed);
        assert!(matches!(
            summary(0.01, &after_check),
            Err(crate::BoardErr::Stopped)
        ));
    }

    #[test]
    fn the_private_solve_ends_when_the_session_starts_solving() {
        let (state, solver, path) = range_bet_session();
        let lock_gen = lock_unpoisoned(&state.session)
            .as_ref()
            .unwrap()
            .lock_gen
            .clone();
        let req = request(&solver, path);
        lock_unpoisoned(&state.status).state = "running".into();
        let err = run(&state, 0, &solver, &lock_gen, &req).unwrap_err();
        assert_eq!(err, conflict(MOVED));
        assert!(lock_unpoisoned(&state.why.aside).is_none());
        assert!(!lock_unpoisoned(&state.why.progress).running);
        // and when a newer request takes its place
        lock_unpoisoned(&state.status).state = "done".into();
        state.why.newest.store(3, Ordering::SeqCst);
        let err = run(&state, 2, &solver, &lock_gen, &req).unwrap_err();
        assert_eq!(err, conflict(SUPERSEDED));
    }

    #[test]
    fn a_private_solve_cannot_put_the_old_copy_back_after_load() {
        let (state, old, path) = range_bet_session();
        let req = request(&old, path);
        let lock_gen = lock_unpoisoned(&state.session)
            .as_ref()
            .unwrap()
            .lock_gen
            .clone();

        // LOAD won the race after the request obtained the previous
        // solver but before its background task got to run.
        let (replacement, _) = session();
        let next = lock_unpoisoned(&replacement.session).take().unwrap();
        install_session(&state, next, StatusInfo::default());
        let err = run(&state, 0, &old, &lock_gen, &req).unwrap_err();
        assert_eq!(err, conflict(MOVED));
        assert!(lock_unpoisoned(&state.why.aside).is_none());
        assert!(!state.why.running());
    }

    #[test]
    fn a_load_while_why_works_is_checked_even_if_the_watcher_misses_it() {
        let (state, old, path) = range_bet_session();
        let req = request(&old, path);
        let plan = lock_unpoisoned(&old)
            .reasons_plan(&req.path, req.base, req.target)
            .unwrap();
        let (replacement, _) = session();
        // The first progress update comes after the copy was made.
        // Model the watcher missing the switch, independent of timing.
        let load = |_: WhyProgress| {
            if let Some(next) = lock_unpoisoned(&replacement.session).take() {
                install_session(&state, next, StatusInfo::default());
            }
        };
        let result = line_copy(
            &state,
            &old,
            &serde_json::to_string(&req.path).unwrap(),
            &req,
            &plan,
            0,
            0,
            &|| false,
            &|| true,
            &load,
        );
        assert!(lock_unpoisoned(&replacement.session).is_none());
        assert_eq!(result.err(), Some(conflict(MOVED)));
        assert!(lock_unpoisoned(&state.why.aside).is_none());
    }

    #[test]
    fn an_older_request_gives_way_and_changed_locks_end_it() {
        let (state, solver) = session();
        let req = request(&solver, vec![]);
        let lock_gen = lock_unpoisoned(&state.session)
            .as_ref()
            .unwrap()
            .lock_gen
            .clone();
        // a newer request has arrived since this one was numbered
        state.why.newest.store(5, Ordering::SeqCst);
        let err = run(&state, 4, &solver, &lock_gen, &req).unwrap_err();
        assert_eq!(err, conflict(SUPERSEDED));
        // the spot was replaced under it
        let other = Arc::new(Mutex::new(Solver::new(
            lock_unpoisoned(&solver).spot.clone(),
        )));
        let err = run(&state, 5, &other, &lock_gen, &req).unwrap_err();
        assert_eq!(err, conflict(MOVED));
        assert!(lock_unpoisoned(&state.why.cache).is_empty());
    }

    #[tokio::test]
    async fn progress_is_cleared_on_cache_hit_and_invalid_groups_skips_line_copy() {
        // Invalid groups on a range-bet node: rejected before line_copy, and
        // any stale running flag left by a superseded worker is cleared.
        let (state, _, path) = range_bet_session();
        *lock_unpoisoned(&state.why.progress) = WhyProgress {
            running: true,
            done: 5,
            total: 20,
            line: true,
            line_rounds: 12,
        };
        let err = why_split(
            State(state.clone()),
            Json(WhyRequest {
                path: path.clone(),
                base: None,
                target: None,
                groups: vec![],
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert!(lock_unpoisoned(&state.why.aside).is_none());
        assert!(!state.why.running());

        // Cache hit after a superseded worker left running: true clears it.
        let (state, solver, path) = ip_checks(0.4);
        let first = why_split(State(state.clone()), Json(request(&solver, path.clone())))
            .await
            .unwrap();
        *lock_unpoisoned(&state.why.progress) = WhyProgress {
            running: true,
            done: 3,
            total: 20,
            line: false,
            line_rounds: 0,
        };
        let hit = why_split(State(state.clone()), Json(request(&solver, path)))
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&first, &hit));
        assert!(!state.why.running());
    }

    #[tokio::test]
    async fn private_copy_keeps_originally_solved_action_solved_after_halving() {
        use solver::query::{HandEdit, LockMode};
        let config: SpotConfig = serde_json::from_str(
            r#"{
            "board":"Ks8s4d2c", "range_oop":"QQ-99,AQs,KQs,JTs,T9s,AQo", "range_ip":"AA-TT,AKs,KQs,QJs,76s,AKo",
            "tree":{"starting_pot":20.0,"effective_stack":90.0,
                "oop":[{},{"bet":[{"PotPct":66.0}],"raise":[{"PotPct":60.0}]},{"bet":[{"PotPct":66.0}]}],
                "ip":[{},{"bet":[{"PotPct":33.0},{"PotPct":100.0}],"raise":[{"PotPct":60.0}]},{"bet":[{"PotPct":66.0}]}]}
        }"#,
        )
        .unwrap();
        let mut solver = Solver::new(Arc::new(Spot::new(config).unwrap()));
        let path = vec![PathStep::Action { index: 0 }];
        let edits = solver.spot.hands[1]
            .iter()
            .map(|h| HandEdit {
                combo: solver::combo_to_string(h.c1, h.c2),
                freqs: vec![0.01, 0.91, 0.08],
            })
            .collect();
        solver
            .lock_node(&path, LockMode::Hands { edits }, "three-way".into())
            .unwrap();
        for _ in 0..25 {
            solver.iterate();
        }
        let solver = Arc::new(Mutex::new(solver));
        let state = Arc::new(AppState::default());
        install_session(
            &state,
            Session {
                solver: solver.clone(),
                stop: Arc::new(AtomicBool::new(false)),
                worker: None,
                lock_gen: Arc::new(AtomicU64::new(0)),
            },
            StatusInfo {
                state: "done".into(),
                ..Default::default()
            },
        );
        let mut req = request(&solver, path);
        req.base = Some(0);
        req.target = Some(2);
        let view = why_split(State(state.clone()), Json(req)).await.unwrap();
        assert!(view.aside && view.base_solved && view.target_solved);
        assert!((view.base_share - 0.01).abs() < 1e-3, "{}", view.base_share);
        assert!(
            (view.target_share - 0.08).abs() < 1e-3,
            "{}",
            view.target_share
        );
        assert!(!state.why.running());
    }

    fn ask(solver: &Mutex<Solver>, path: &[PathStep], hands: Vec<[u8; 2]>) -> Json<AgainstRequest> {
        let WhyRequest { path, groups, .. } = request(solver, path.to_vec());
        Json(AgainstRequest {
            path,
            base: None,
            target: None,
            hands,
            groups,
        })
    }

    /// A flat list of whole numbers of `opp_of` or `from_of`, in rows of `n`.
    fn rows(list: &serde_json::Value, n: usize) -> Vec<Vec<i64>> {
        let flat: Vec<i64> = list
            .as_array()
            .map(|v| v.iter().map(|x| x.as_i64().unwrap()).collect())
            .unwrap_or_default();
        flat.chunks(n).map(|c| c.to_vec()).collect()
    }

    #[tokio::test]
    async fn the_hands_behind_a_split_add_up_to_its_parts() {
        let (state, solver, path) = ip_checks(0.4);
        let view = why_split(State(state.clone()), Json(request(&solver, path.clone())))
            .await
            .unwrap();
        let asked: Vec<_> = view
            .hands
            .iter()
            .filter(|h| h.parts.is_some() && h.reach > 1e-6)
            .take(AGAINST_HANDS - 1)
            .collect();
        assert!(asked.len() > 10);
        // one hand more that IP does not hold
        let stray = solver::cards::parse_cards("3h3d").unwrap();
        let mut hands: Vec<[u8; 2]> = asked.iter().map(|h| [h.c1, h.c2]).collect();
        hands.push([stray[0], stray[1]]);
        let reply = why_against(State(state.clone()), ask(&solver, &path, hands))
            .await
            .unwrap()
            .0;
        let got = reply["hands"].as_array().unwrap();
        assert_eq!(got.len(), asked.len() + 1);
        assert!(got[asked.len()].is_null());
        for (h, g) in asked.iter().zip(got) {
            let parts = h.parts.unwrap();
            let from = g["from"].as_array().unwrap();
            assert_eq!(from.len(), parts.len(), "{}", h.combo);
            // what the range holds against the hand: all of it, cell by cell
            let held: std::collections::BTreeMap<i64, i64> = rows(&g["opp"]["cells"], 2)
                .iter()
                .map(|c| (c[0], c[1]))
                .collect();
            let all: i64 = held.values().sum();
            assert!((all - 10_000).abs() < 100, "{}: {all}", h.combo);
            let mut lit = std::collections::BTreeMap::new();
            for (k, f) in from.iter().enumerate() {
                // the kinds of hand of a part bring the part, in thousandths
                let sum: i64 = rows(&f[0], 3).iter().map(|r| r[1]).sum();
                assert!(
                    (sum as f32 / 1e3 - parts[k]).abs() < 0.03,
                    "{} part {k}: {sum} vs {}",
                    h.combo,
                    parts[k]
                );
                for c in rows(&f[1], 2) {
                    *lit.entry(c[0]).or_insert(0) += c[1];
                }
            }
            // a holding's reply is in one part only: the parts never light
            // more of a cell than the range holds there
            for (cell, share) in lit {
                assert!(share <= held[&cell] + 6, "{} cell {cell}", h.combo);
            }
        }
        // the solve was read, not changed, and a split in flight is not replaced
        let again = why_split(State(state.clone()), Json(request(&solver, path.clone())))
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&view, &again));
        // too many hands at a time, and a running solve
        let many = vec![[asked[0].c1, asked[0].c2]; AGAINST_HANDS + 1];
        let err = why_against(State(state.clone()), ask(&solver, &path, many))
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        lock_unpoisoned(&state.status).state = "running".into();
        let err = why_against(State(state.clone()), ask(&solver, &path, vec![]))
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn the_hands_behind_a_range_bet_are_read_from_the_private_copy() {
        let (state, solver, path) = range_bet_session();
        let hand = {
            let s = lock_unpoisoned(&solver);
            let h = &s.spot.hands[1][0];
            [h.c1, h.c2]
        };
        // before WHY has worked the check out there is nothing to read
        let err = why_against(State(state.clone()), ask(&solver, &path, vec![hand]))
            .await
            .unwrap_err();
        assert_eq!(err, conflict(NOT_READY));
        let view = why_split(State(state.clone()), Json(request(&solver, path.clone())))
            .await
            .unwrap();
        assert!(view.aside);
        let reply = why_against(State(state.clone()), ask(&solver, &path, vec![hand]))
            .await
            .unwrap()
            .0;
        let parts = view.hands[0].parts.unwrap();
        for (k, f) in reply["hands"][0]["from"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let sum: i64 = rows(&f[0], 3).iter().map(|r| r[1]).sum();
            assert!((sum as f32 / 1e3 - parts[k]).abs() < 0.03, "part {k}");
        }
        // the copy went with a new solve: ask WHY again first
        state.why.forget_aside();
        let err = why_against(State(state.clone()), ask(&solver, &path, vec![hand]))
            .await
            .unwrap_err();
        assert_eq!(err, conflict(NOT_READY));
    }
}
