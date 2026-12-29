//! Practice on a new flop every hand: a round plays one spot (two ranges, a
//! pot, stacks and bet sizes), and every hand of it comes on a flop of its own.
//!
//! No flop is solved until the round needs it. One worker solves them one at a
//! time, always one ahead: while the user plays a hand on this flop, the next
//! one is solved, as a report solves its flops. A round so holds two flops at
//! most, writes nothing to disk, and lets go of both when it ends or when
//! nobody has played for a while (`IDLE`).
//!
//! When the next flop is not solved yet, the next hand comes on the same flop
//! (`Turn::Deal::next` says so). Everything else that wants the solver comes
//! first: the flop that is being solved is dropped then (`stand_down`), and
//! solved flops go when another spot is opened (`forget`).
//!
//! `practice.rs` deals the hands; a hand names its flop in `solve`, as it names
//! the open solve otherwise.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};

use axum::{extract::State, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use solver::{cards::cards_to_string, datagen::Rng, query::PathStep, reasons::PLAYED, Solver};

use crate::{
    bad_request, batch_storage_policy, board_set_up, clean_positions, install_solved,
    lock_unpoisoned, panic_msg, practice, replace_postflop_beside, report_solve_inner, resize,
    share, time_left, ApiError, AppState, BoardErr, BoardJob, BoardReady, SpotRequest, TreeInfo,
};

/// Accuracy (% of the pot) and rounds of each flop: those of a report.
const TARGET: f64 = 0.35;
const ROUNDS: u32 = 600;
/// The accuracy is measured every so many rounds (`report_solve_inner`).
const EVERY: u32 = 20;
/// A round nobody plays is put away after this long.
const IDLE: Duration = Duration::from_secs(20 * 60);
/// Flops tried for one that can be solved: a flop can hold every hand of a
/// very narrow range.
const TRIES: usize = 5;

const GONE: &str =
    "This round's flops are put away by now. The next hand starts with a newly solved flop.";

#[derive(Default)]
pub(crate) struct FlopsState {
    round: Mutex<Option<Arc<Round>>>,
    count: AtomicU64,
}

/// A solved flop of a round.
#[derive(Clone)]
pub(crate) struct Flop {
    /// `solve` of the hands dealt on it.
    pub(crate) name: String,
    pub(crate) solver: Arc<Mutex<Solver>>,
    /// Browse has it open too, where it can be locked and solved on.
    pub(crate) open: bool,
    /// Its flop decisions, as far as they were looked at (`practice::look`).
    pub(crate) seen: Arc<Mutex<HashMap<String, Arc<practice::Look>>>>,
    exploit_pct: f64,
    mb: f64,
}

struct Round {
    name: String,
    spot: SpotRequest,
    over: AtomicBool,
    /// Ends the solve that runs: the round is over, or somebody else wants the
    /// solver.
    stop: Arc<AtomicBool>,
    desk: Mutex<Desk>,
    /// Something on the desk has changed.
    moved: Condvar,
}

struct Desk {
    /// The flop hands are dealt on, and the one that waits for the next hand.
    now: Option<Flop>,
    next: Option<Flop>,
    /// The one before. The worker frees its memory, which takes a moment.
    old: Option<Flop>,
    /// Who decides first in the hands asked for, when that is on the flop.
    seats: &'static [usize],
    solving: Option<Solving>,
    /// It waits until something else is done with the solver.
    held: bool,
    /// Flops solved so far, and what the last one took.
    count: u32,
    seconds: Option<f64>,
    /// Why there is no next flop. The next hand asked for tries again.
    error: String,
    /// When a hand was last asked for or played.
    played: Instant,
}

struct Solving {
    board: String,
    began: Instant,
    run: time_left::Run,
    checks: Vec<time_left::Check>,
}

/// How far the next flop is.
#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Coming {
    board: Option<String>,
    /// Seconds it has been solved for, and about how many it still takes.
    seconds: f64,
    left: Option<f64>,
    held: bool,
    /// It cannot be solved.
    error: String,
}

/// What a round has for the next hand.
pub(crate) enum Turn {
    /// The first flop is still being solved.
    Wait(Coming),
    /// `next`: the hand comes on the flop of the hand before, for the next one
    /// is only that far.
    Deal { flop: Flop, next: Option<Coming> },
}

impl Flop {
    /// The solve that is open in Browse, in the same shape.
    pub(crate) fn opened(name: String, solver: Arc<Mutex<Solver>>) -> Flop {
        Flop {
            name,
            solver,
            open: true,
            seen: Arc::default(),
            exploit_pct: 0.0,
            mb: 0.0,
        }
    }
}

impl Round {
    fn desk(&self) -> MutexGuard<'_, Desk> {
        lock_unpoisoned(&self.desk)
    }

    fn end(&self) {
        let mut desk = self.desk();
        self.over.store(true, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
        let solved = [desk.now.take(), desk.next.take(), desk.old.take()];
        self.moved.notify_all();
        drop(desk);
        drop(solved); // (this takes a moment)
    }

    /// End the solve that runs and wait until it has let go of the machine.
    fn stand_down(&self) {
        let mut desk = self.desk();
        let since = Instant::now();
        while desk.solving.is_some() && since.elapsed() < Duration::from_secs(20) {
            // (set again each time: the worker clears it when it begins)
            self.stop.store(true, Ordering::SeqCst);
            desk = self.pause(desk, Duration::from_millis(50));
        }
    }

    fn pause<'a>(&self, desk: MutexGuard<'a, Desk>, most: Duration) -> MutexGuard<'a, Desk> {
        let waited = self.moved.wait_timeout(desk, most);
        waited.unwrap_or_else(|p| p.into_inner()).0
    }

    /// Wait until the round needs another flop; false when it is over.
    fn wants_a_flop(&self) -> bool {
        let mut desk = self.desk();
        loop {
            if self.over.load(Ordering::SeqCst) || desk.played.elapsed() > IDLE {
                return false;
            }
            if desk.next.is_none() && desk.error.is_empty() {
                return true;
            }
            desk = self.pause(desk, Duration::from_secs(5));
        }
    }

    fn coming(&self, desk: &Desk) -> Coming {
        let Some(s) = &desk.solving else {
            return Coming {
                held: desk.held,
                error: desk.error.clone(),
                ..Default::default()
            };
        };
        let seconds = s.began.elapsed().as_secs_f64();
        let round = s.checks.last().map_or(0, |c| c.0);
        let left = (s.run.left(round, None, s.checks.iter().copied())).map(|left| {
            // it was worked out for the moment of the last check
            let since = s.checks.last().map_or(0.0, |c| c.2.elapsed().as_secs_f64());
            left - since
        });
        Coming {
            board: Some(s.board.clone()),
            seconds,
            left: left
                .or_else(|| desk.seconds.map(|last| last - seconds))
                .map(|left| left.max(1.0)),
            ..Default::default()
        }
    }

    fn turn(&self, seats: &'static [usize]) -> Turn {
        let mut desk = self.desk();
        desk.played = Instant::now();
        desk.seats = seats;
        let next = match desk.next.take() {
            Some(next) => {
                desk.old = desk.now.replace(next);
                None
            }
            None => Some(self.coming(&desk)),
        };
        desk.error.clear();
        self.moved.notify_all();
        match &desk.now {
            Some(flop) => Turn::Deal {
                flop: flop.clone(),
                next,
            },
            None => Turn::Wait(next.unwrap_or_default()),
        }
    }

    fn held_mb(&self) -> f64 {
        let desk = self.desk();
        // (one that is open in Browse is counted there)
        let held = [&desk.now, &desk.next, &desk.old].into_iter().flatten();
        held.filter(|f| !f.open).map(|f| f.mb).sum()
    }
}

impl FlopsState {
    fn current(&self) -> Option<Arc<Round>> {
        lock_unpoisoned(&self.round).clone()
    }

    fn round(&self, name: &str) -> Result<Arc<Round>, ApiError> {
        self.current().filter(|r| r.name == name).ok_or_else(gone)
    }

    /// True while a flop is being solved.
    pub(crate) fn running(&self) -> bool {
        self.current().is_some_and(|r| r.desk().solving.is_some())
    }

    /// MB of the solved flops, which go when another spot is opened.
    pub(crate) fn held_mb(&self) -> f64 {
        self.current().map_or(0.0, |r| r.held_mb())
    }

    /// The user wants the solver: end the flop that is being solved, now, and
    /// wait until it has let go. The solved ones stay.
    pub(crate) fn stand_down(&self) {
        if let Some(round) = self.current() {
            round.stand_down();
        }
    }

    /// End the round, or only the one with this name.
    fn end(&self, name: Option<&str>) {
        let round = {
            let mut round = lock_unpoisoned(&self.round);
            if name.is_some_and(|n| round.as_ref().is_some_and(|r| r.name != n)) {
                return;
            }
            round.take()
        };
        if let Some(round) = round {
            round.end();
            round.stand_down();
        }
    }

    /// Another spot is opened and wants the memory.
    pub(crate) fn forget(&self) {
        self.end(None);
    }

    /// The flop with this name, if it is a name of a round's flop at all.
    pub(crate) fn find(&self, solve: &str) -> Option<Result<Flop, ApiError>> {
        let (round, _) = solve.split_once('/')?;
        let flop = self.round(round).and_then(|r| {
            let mut desk = r.desk();
            desk.played = Instant::now();
            desk.now
                .clone()
                .filter(|f| f.name == solve)
                .ok_or_else(gone)
        });
        Some(flop)
    }

    /// What the round has for its next hand, in which one of `seats` makes the
    /// first decision on the flop (none: on a later street).
    pub(crate) fn turn(&self, round: &str, seats: &'static [usize]) -> Result<Turn, ApiError> {
        Ok(self.round(round)?.turn(seats))
    }
}

/// The page starts the round again at this status.
fn gone() -> ApiError {
    (StatusCode::GONE, GONE.into())
}

/// Three random cards, highest first.
fn random_flop(rng: &mut Rng) -> String {
    let mut deck: Vec<u8> = (0..52).collect();
    for i in 0..3 {
        let j = i + rng.below(52 - i as u64) as usize;
        deck.swap(i, j);
    }
    let mut flop = [deck[0], deck[1], deck[2]];
    flop.sort_unstable_by(|a, b| b.cmp(a));
    cards_to_string(&flop)
}

/// The worker of a round.
fn work(app: &Arc<AppState>, round: &Round) {
    let mut rng = practice::fresh_rng();
    let mut failed = 0;
    while round.wants_a_flop() {
        match solve_next(app, round, random_flop(&mut rng)) {
            Ok(flop) => {
                failed = 0;
                look_ahead(app, round, &flop);
            }
            Err(BoardErr::Stopped) => {
                let desk = round.desk();
                if !round.over.load(Ordering::SeqCst) {
                    drop(round.pause(desk, Duration::from_millis(300)));
                }
            }
            Err(BoardErr::Failed(e)) => {
                failed += 1;
                if failed == TRIES || too_big(&e) {
                    failed = 0;
                    round.desk().error = if too_big(&e) { TOO_BIG.into() } else { e };
                    round.moved.notify_all();
                }
            }
        }
    }
    app.flops.end(Some(&round.name));
}

const TOO_BIG: &str = "Another flop of this spot needs more memory than is free now. Give it fewer bet sizes in Setup, or close other programs.";
fn too_big(error: &str) -> bool {
    error.contains("too large") || error.contains("max_nodes")
}

/// Look at the decisions on a new flop that a hand can begin with, so the hand
/// is there as soon as it is asked for.
fn look_ahead(app: &AppState, round: &Round, flop: &Flop) {
    let seats = round.desk().seats;
    for &seat in seats {
        let mut paths = vec![Vec::new()];
        if seat == 1 {
            // after what the other player does first, the most common first
            let shares = lock_unpoisoned(&flop.solver).action_shares(&[], &[]);
            let shares = shares.map_or(Vec::new(), |(_, shares)| shares);
            let mut played: Vec<usize> = (0..shares.len()).collect();
            played.retain(|&a| shares[a] >= PLAYED as f64);
            played.sort_by(|&a, &b| shares[b].total_cmp(&shares[a]));
            let steps = played.into_iter().map(|index| PathStep::Action { index });
            paths = steps.map(|step| vec![step]).collect();
        }
        for path in paths {
            if round.over.load(Ordering::SeqCst) || share::asked_for(app) {
                return;
            }
            // (one that cannot be looked at says why when a hand comes there)
            let _ = practice::look(&lock_unpoisoned(&flop.solver), flop, &path, seat);
        }
    }
}

/// Solve one flop and put it on the desk.
fn solve_next(app: &AppState, round: &Round, board: String) -> Result<Flop, BoardErr> {
    let old = round.desk().old.take();
    drop(old);
    let began = Instant::now();
    {
        let mut desk = round.desk();
        round
            .stop
            .store(round.over.load(Ordering::SeqCst), Ordering::SeqCst);
        desk.solving = Some(Solving {
            board: board.clone(),
            began,
            run: time_left::Run::new(TARGET, ROUNDS, EVERY, &round.stop).flop(true),
            checks: Vec::new(),
        });
    }
    // Whoever starts something first says so and then asks this solve to end,
    // and this one says so before it looks: one of the two sees the other.
    let held = share::asked_for(app);
    let solved = if held {
        Err(BoardErr::Stopped)
    } else {
        app.share.stand_down();
        solve(round, &board)
    };
    let mut desk = round.desk();
    desk.held = held;
    desk.solving = None;
    round.moved.notify_all();
    let (solver, exploit_pct) = solved?;
    if round.over.load(Ordering::SeqCst) {
        return Err(BoardErr::Stopped);
    }
    desk.count += 1;
    desk.seconds = Some(began.elapsed().as_secs_f64());
    let flop = Flop {
        name: format!("{}/{}", round.name, desk.count),
        mb: (solver.arena_bytes() + solver.spot.tree_bytes()) as f64 / 1e6,
        solver: Arc::new(Mutex::new(solver)),
        open: false,
        seen: Arc::default(),
        exploit_pct,
    };
    desk.next = Some(flop.clone());
    Ok(flop)
}

fn solve(round: &Round, board: &str) -> Result<(Solver, f64), BoardErr> {
    let job = BoardJob {
        stop: &round.stop,
        spot: &round.spot,
        villain: None,
        max_iterations: ROUNDS,
        target: TARGET,
        storage: batch_storage_policy(),
        cap_mb: resize::room_mb(round.held_mb()),
        lines_dir: None,
        why: false,
        share: None,
        batch: None,
    };
    let BoardReady {
        mut solver, card, ..
    } = board_set_up(&job, board, None)?;
    solver.positions = round.spot.positions.clone();
    let seen = |rounds, pct| {
        if let Some(s) = &mut round.desk().solving {
            s.checks.push((rounds, pct, Instant::now()));
        }
    };
    // (with the regrets, so Browse can solve on from it)
    let (_, pct, _) =
        report_solve_inner(&mut solver, ROUNDS, TARGET, &round.stop, &seen, true, card);
    if pct < 0.0 {
        return Err(BoardErr::Stopped);
    }
    solver.ensure_symmetric();
    Ok((solver, pct))
}

// ------------------------------------------------------------- endpoints --

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StartRequest {
    /// The spot the hands are of; its board does not count.
    spot: SpotRequest,
}

/// Start a round. The one before it ends: there is one at a time.
pub(crate) async fn start(
    State(state): State<Arc<AppState>>,
    Json(req): Json<StartRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut spot = req.spot;
    spot.positions = clean_positions(spot.positions.take());
    spot.to_spot_config().map_err(bad_request)?;
    let name = tokio::task::spawn_blocking(move || begin(&state, spot))
        .await
        .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(serde_json::json!({ "round": name })))
}

fn begin(app: &Arc<AppState>, spot: SpotRequest) -> String {
    app.flops.end(None);
    let n = app.flops.count.fetch_add(1, Ordering::Relaxed);
    let round = Arc::new(Round {
        name: format!("{:x}-flops-{n}", practice::started()),
        spot,
        over: AtomicBool::new(false),
        stop: Arc::default(),
        desk: Mutex::new(Desk {
            now: None,
            next: None,
            old: None,
            seats: &[],
            solving: None,
            held: false,
            count: 0,
            seconds: None,
            error: String::new(),
            played: Instant::now(),
        }),
        moved: Condvar::new(),
    });
    if let Some(other) = lock_unpoisoned(&app.flops.round).replace(round.clone()) {
        other.end(); // two were started at once
    }
    let (app, name) = (app.clone(), round.name.clone());
    std::thread::spawn(move || {
        let work = std::panic::AssertUnwindSafe(|| work(&app, &round));
        if let Err(p) = std::panic::catch_unwind(work) {
            eprintln!("practice worker panicked: {}", panic_msg(p.as_ref()));
            let mut desk = round.desk();
            desk.solving = None;
            desk.error = "This flop could not be solved. Start a new round.".into();
            round.moved.notify_all();
        }
    });
    name
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EndRequest {
    round: String,
}

/// The round is over: its flops go.
pub(crate) async fn end(
    State(state): State<Arc<AppState>>,
    Json(req): Json<EndRequest>,
) -> Json<serde_json::Value> {
    let _ = tokio::task::spawn_blocking(move || state.flops.end(Some(&req.round))).await;
    Json(serde_json::json!({ "ok": true }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OpenRequest {
    solve: String,
}

/// Open the flop of a hand in Browse, as it is solved. The round goes on.
pub(crate) async fn open(
    State(state): State<Arc<AppState>>,
    Json(req): Json<OpenRequest>,
) -> Result<Json<TreeInfo>, ApiError> {
    let flop = state
        .flops
        .find(&req.solve)
        .unwrap_or_else(|| Err(gone()))?;
    replace_postflop_beside(state, move |app, old| {
        drop(old);
        let info = install_solved(app, flop.solver.clone(), Some(flop.exploit_pct));
        if let Some(round) = app.flops.current() {
            let mut desk = round.desk();
            if let Some(now) = desk.now.as_mut().filter(|f| f.name == flop.name) {
                now.open = true;
            }
        }
        Ok(info)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::practice::{act, deal};
    use serde_json::{json, Value};

    fn spot() -> SpotRequest {
        let sizes = json!([
            {"bet": "", "raise": "", "donk": ""},
            {"bet": "", "raise": "", "donk": ""},
            {"bet": "50", "raise": "", "donk": ""}
        ]);
        serde_json::from_value(json!({
            "board": "", "range_oop": "AA,KK,QQ", "range_ip": "AA,KK,QQ",
            "starting_pot": 20.0, "effective_stack": 40.0, "rake_pct": 0.0, "rake_cap": 0.0,
            "oop": sizes, "ip": sizes, "allin_threshold": 67.0, "add_allin": false,
            "max_raises": 1, "positions": ["BB", "BTN"]
        }))
        .unwrap()
    }

    fn read<T: serde::de::DeserializeOwned>(body: Value) -> Json<T> {
        Json(serde_json::from_value(body).unwrap())
    }

    async fn begin_round(app: &Arc<AppState>) -> String {
        let body = Json(StartRequest { spot: spot() });
        let Json(out) = start(State(app.clone()), body).await.unwrap();
        out["round"].as_str().unwrap().to_string()
    }

    async fn ask(app: &Arc<AppState>, round: &str) -> Result<Value, ApiError> {
        let hand = deal(State(app.clone()), read(json!({"round": round}))).await?;
        Ok(hand.0)
    }

    async fn until(what: &str, mut there: impl FnMut() -> bool) {
        let since = Instant::now();
        while !there() {
            assert!(since.elapsed() < Duration::from_secs(60), "{what}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn has_next(app: &AppState) -> bool {
        app.flops.current().is_some_and(|r| r.desk().next.is_some())
    }

    async fn play(app: &Arc<AppState>, hand: &Value) -> Result<Value, ApiError> {
        let body = json!({
            "solve": hand["solve"], "path": hand["path"], "hero": hand["hero"],
            "cards": hand["cards"], "chosen": 0
        });
        Ok(act(State(app.clone()), read(body)).await?.0)
    }

    /// The first flop is waited for, then every hand has one of its own; the
    /// flop of the hand before is gone then.
    #[tokio::test]
    async fn every_hand_comes_on_a_flop_of_its_own() {
        let app = Arc::new(AppState::default());
        let round = begin_round(&app).await;
        let mut hands: Vec<Value> = Vec::new();
        for _ in 0..3 {
            until("no flop was solved", || has_next(&app)).await;
            let hand = ask(&app, &round).await.unwrap();
            assert!(hand["next"].is_null(), "{hand}");
            assert_eq!(hand["positions"], json!(["BB", "BTN"]));
            play(&app, &hand).await.unwrap();
            if let Some(last) = hands.last() {
                assert_ne!(last["solve"], hand["solve"]);
                assert_eq!(play(&app, last).await.unwrap_err().0, StatusCode::GONE);
            }
            hands.push(hand);
        }
        let _ = end(State(app.clone()), read(json!({"round": round}))).await;
        assert_eq!(app.flops.held_mb(), 0.0);
        assert_eq!(ask(&app, &round).await.unwrap_err().0, StatusCode::GONE);
    }

    /// A solve somebody started comes first: the round waits, and its next
    /// hand is on the same flop.
    /// The first decisions on the next flop are ready before a hand comes there,
    /// but not for a flop that can be changed in Browse.
    #[tokio::test]
    async fn a_flop_is_looked_at_before_its_first_hand() {
        let app = Arc::new(AppState::default());
        let round = begin_round(&app).await;
        ask(&app, &round).await.unwrap(); // (says that both seats are asked for)
        let next = || app.flops.current().and_then(|r| r.desk().next.clone());
        let both = || next().is_some_and(|f| lock_unpoisoned(&f.seen).len() == 2);
        until("the next flop was not looked at", both).await;
        let mut flop = next().unwrap();
        let look = |flop: &Flop| practice::look(&lock_unpoisoned(&flop.solver), flop, &[], 0);
        assert!(Arc::ptr_eq(&look(&flop).unwrap(), &look(&flop).unwrap()));
        flop.open = true;
        assert!(!Arc::ptr_eq(&look(&flop).unwrap(), &look(&flop).unwrap()));
    }

    #[tokio::test]
    async fn a_round_makes_way_for_a_solve() {
        let app = Arc::new(AppState::default());
        lock_unpoisoned(&app.status).state = "running".into();
        let round = begin_round(&app).await;
        let waits = || async { ask(&app, &round).await.unwrap()["wait"]["held"] == true };
        while !waits().await {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        lock_unpoisoned(&app.status).state = "done".into();
        until("no flop was solved", || has_next(&app)).await;

        // (as a solve starts: it says so, then asks for the machine)
        lock_unpoisoned(&app.status).state = "running".into();
        let first = ask(&app, &round).await.unwrap();
        let other = app.clone();
        let free = tokio::task::spawn_blocking(move || share::make_way(&other));
        free.await.unwrap();
        assert!(!app.flops.running() && !has_next(&app));
        play(&app, &first).await.unwrap();
        let second = ask(&app, &round).await.unwrap();
        assert_eq!(second["solve"], first["solve"]);
        assert!(second["next"].is_object(), "{second}");

        lock_unpoisoned(&app.status).state = "done".into();
        until("the round did not go on", || has_next(&app)).await;
        let third = ask(&app, &round).await.unwrap();
        assert_ne!(third["solve"], first["solve"]);
        until("it is not one ahead", || has_next(&app)).await;
        assert!(!share::asked_for(&app));
    }

    /// SHOW IN BROWSE: the flop becomes the open solve, and the hand and the
    /// round go on. Any other spot ends the round.
    #[tokio::test]
    async fn a_flop_can_be_opened_in_browse() {
        let app = Arc::new(AppState::default());
        let round = begin_round(&app).await;
        until("no flop was solved", || has_next(&app)).await;
        let hand = ask(&app, &round).await.unwrap();
        let which = read(json!({"solve": hand["solve"]}));
        let Json(info) = open(State(app.clone()), which).await.unwrap();
        let shown = lock_unpoisoned(&app.status).clone();
        assert_eq!(shown.state, "done");
        assert!(shown.exploit_pct > 0.0 && shown.exploit_pct <= TARGET);
        let request = shown.spot_request.unwrap();
        assert_eq!(request.board, info.board);
        assert_eq!(request.positions, Some(["BB".into(), "BTN".into()]));
        play(&app, &hand).await.unwrap();
        lock_unpoisoned(&app.status).state = "running".into();
        let busy = play(&app, &hand).await.unwrap_err();
        assert_eq!(busy.0, StatusCode::CONFLICT, "it is solved on in Browse");
        lock_unpoisoned(&app.status).state = "done".into();
        until("the round did not go on", || has_next(&app)).await;

        let away = crate::replace_postflop(app.clone(), |_, _| Ok(()));
        let _ = away.await.unwrap();
        assert_eq!(play(&app, &hand).await.unwrap_err().0, StatusCode::GONE);
        assert!(app.flops.current().is_none());
    }

    /// A spot that cannot be solved says why, and the next hand tries again.
    #[tokio::test]
    async fn what_cannot_be_solved_is_said() {
        let app = Arc::new(AppState::default());
        let mut broke = spot();
        broke.effective_stack = -1.0;
        let body = Json(StartRequest { spot: broke });
        let Json(out) = start(State(app.clone()), body).await.unwrap();
        let round = out["round"].as_str().unwrap().to_string();
        for _ in 0..2 {
            let mut error = String::new();
            while error.is_empty() {
                let hand = ask(&app, &round).await.unwrap();
                error = hand["wait"]["error"].as_str().unwrap().to_string();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    }

    #[test]
    fn a_flop_is_three_different_cards_highest_first() {
        let mut rng = Rng::new(3);
        for _ in 0..500 {
            let cards = solver::cards::parse_cards(&random_flop(&mut rng)).unwrap();
            assert_eq!(cards.len(), 3);
            assert!(cards[0] > cards[1] && cards[1] > cards[2]);
        }
    }
}
