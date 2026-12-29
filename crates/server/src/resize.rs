//! Browse's "other bet sizes" box and "closer from here" above it: solve on
//! from the decision on screen (`solver::resize`) and show the answer on the
//! same page. With other sizes for the player to act that is one solve per
//! menu asked for, closer is one solve with the sizes the solve has.
//!
//! The session's solver is only read, before the first solve: its strategies,
//! locks and saves never change, however the work ends. Only the newest
//! request is worked on. STOP ends it, and the menus that are done stay. A
//! solve that starts, a changed lock or another spot ends it too, and all its
//! answers go.
//!
//! The solves run on the processor: a branch starts in the middle of a street
//! with either player to act, which the card's solver was never tried on.

use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use solver::{
    check_plan::CheckPlan,
    query::{ActionView, PathStep},
    resize::{Branch, Resized, Worth},
    tree::{parse_sizes, BetSize},
    warm::WARM_CLOCK,
    NodeView, Solver,
};

use crate::{
    bad_request, browse_lock, lock_unpoisoned,
    practice::named_solve,
    share,
    sweep::{warm_enabled, WARM_REACH},
    why::{conflict, leftover_hands, never_solved},
    ApiError, AppState,
};

/// Accuracy of a solve with other sizes, % of the pot at the decision (as size
/// sweeps).
const TARGET: f64 = 0.15;
/// Accuracy of a closer solve, or half of what the loaded play is off when
/// that is less. Measured (before 1.86.1) at eight decisions of a flop and a
/// turn: at 0.05% the range's shares are within 2 points of where they settle,
/// at 0.15% within 6.
const CLOSER: f64 = 0.05;
/// An action that less of the range takes than this has leftovers behind it,
/// not a range. Measured (before 1.86.1) on a flop solved to 0.27% and to 0.06%
/// and a turn to 0.28% and to 0.02%: of the actions under 1% three in 32 were
/// still taken about as often in the closer solve, of those from 2 to 5% 22 in
/// 26.
const LEFTOVERS: f32 = 0.01;
const ROUNDS: u32 = 1000;
/// Menus in one request, and sizes in one menu.
const MENUS: usize = 8;
const SIZES: usize = 5;
/// The most work (hands times actions, over all decisions) of one menu that
/// is started without being asked for. A million is 10 to 14 billion cycles of
/// an M1 Max, so this is about two seconds on eight cores, and seven for the
/// usual five sizes. A turn with wide ranges, three sizes and 4.5 pots behind
/// is just below it, a flop above.
const BY_ITSELF: u64 = 4_000_000;

#[derive(Default)]
pub(crate) struct ResizeState {
    /// Id of the request that is worked on, 0 when none is any more.
    newest: AtomicU64,
    ids: AtomicU64,
    job: Mutex<Job>,
}

impl ResizeState {
    /// End the work and drop the answers (the spot is going, or a solve
    /// starts and wants the machine).
    pub(crate) fn forget(&self) {
        self.newest.store(0, Ordering::SeqCst);
        *lock_unpoisoned(&self.job) = Job::default();
    }

    /// True while a decision is solved on from.
    pub(crate) fn running(&self) -> bool {
        lock_unpoisoned(&self.job).status.running
    }

    #[cfg(test)]
    pub(crate) fn pretend_running(&self) {
        lock_unpoisoned(&self.job).status.running = true;
    }

    /// The same for what somebody asked for. What the page starts by itself does
    /// not count: it makes way for everything else.
    pub(crate) fn wanted(&self) -> bool {
        let job = lock_unpoisoned(&self.job);
        job.status.running && job.wanted
    }

    /// MB of the menus that are held to be shown.
    pub(crate) fn held_mb(&self) -> f64 {
        let job = lock_unpoisoned(&self.job);
        job.kept.iter().flatten().map(|r| mb_of(&r.solver)).sum()
    }

    /// End the work, or only that of request `id`. The menus that are done
    /// stay.
    fn end(&self, id: Option<u64>) {
        let mut job = lock_unpoisoned(&self.job);
        if id.is_some_and(|id| !job.status.running || job.status.id != id) {
            return;
        }
        self.newest.store(0, Ordering::SeqCst);
        if job.status.running && id.is_none() {
            job.status.error = TAKEN_OVER.into(); // read by that window only
        }
        job.status.running = false;
        job.status.exploit_pct = None;
    }

    fn is_newest(&self, id: u64) -> bool {
        self.newest.load(Ordering::SeqCst) == id
    }

    /// Change the job if it is still the newest.
    fn update(&self, id: u64, change: impl FnOnce(&mut Job)) -> bool {
        let mut job = lock_unpoisoned(&self.job);
        let mine = self.is_newest(id) && job.status.id == id;
        if mine {
            change(&mut job);
        }
        mine
    }
}

#[derive(Default)]
struct Job {
    status: ResizeStatus,
    /// Somebody pressed for it (see `ResizeRequest::by_itself`).
    wanted: bool,
    /// The solved menus, in the order of `ResizeStatus::rows`.
    kept: Vec<Option<Arc<Resized>>>,
    from: Option<From>,
}

impl Job {
    /// Let go of the solves; what they came to stays.
    fn make_room(&mut self) {
        self.kept.clear();
        self.status.rows.iter_mut().for_each(|r| r.kept = false);
    }
}

/// A name for the open solve as it stands: another spot, a solve that has
/// ended and a change of the locks each give a new one. Numbers about a
/// decision go together while it is the same.
pub(crate) fn standing(app: &AppState) -> Option<String> {
    let (solver, name) = named_solve(app).ok()?;
    let locks = {
        let session = lock_unpoisoned(&app.session);
        let open = session.as_ref()?;
        if !Arc::ptr_eq(&open.solver, &solver) {
            return None; // another spot was opened just now
        }
        open.lock_gen.load(Ordering::Relaxed)
    };
    let solves = lock_unpoisoned(&app.status).solves;
    Some(format!("{name}/{solves}/{locks}"))
}

/// The decision a job is about, and how the solve stood it was read from.
#[derive(Clone)]
struct From {
    state: String,
    path: Vec<PathStep>,
}

impl From {
    /// The open solve still stands like that. Never call this with the job
    /// locked: a solve that starts locks the session first and the job second.
    fn holds(&self, app: &AppState) -> bool {
        !lock_unpoisoned(&app.status).busy() && standing(app).as_ref() == Some(&self.state)
    }
}

/// The bets or raises of a decision ("Bet 4.5 (75%)"), and how often the range
/// makes each.
#[derive(Clone, Debug, Default, Serialize)]
struct Bets {
    actions: Vec<String>,
    freqs: Vec<f64>,
}

impl Bets {
    fn of((actions, freqs): (Vec<ActionView>, Vec<f64>)) -> Bets {
        let (actions, freqs) = actions
            .into_iter()
            .zip(freqs)
            .filter(|(a, _)| a.kind == "bet" || a.kind == "raise")
            .map(|(a, f)| (a.label, f))
            .unzip();
        Bets { actions, freqs }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct ResizeStatus {
    /// Names this request; 0 = nothing asked for yet, or its answers are gone.
    id: u64,
    running: bool,
    /// How the solve stood it was read from (`standing`).
    state: String,
    /// Solved with the loaded solve's own sizes: one menu, "".
    closer: bool,
    /// The menus asked for, solved in this order; `rows` has the finished ones.
    menus: Vec<String>,
    /// Index of the menu that is being solved, and how close that solve is
    /// (% of the pot), once measured.
    at: usize,
    exploit_pct: Option<f64>,
    target_pct: f64,
    player: u8,
    pot: f64,
    /// EV of the player to act in the loaded solve, how far that play is from
    /// the best at this decision (chips), and the bets it has there.
    ev: f64,
    gap: f64,
    own: Bets,
    /// Said where the hands that get here cannot be relied on.
    hands: String,
    rows: Vec<Row>,
    /// Index of the row with the highest EV.
    best: Option<usize>,
    error: String,
    seconds: f64,
}

#[derive(Clone, Debug, Serialize)]
struct Row {
    menu: String,
    /// Other menus asked for that come to the same bets (both all-in).
    same: Vec<String>,
    #[serde(flatten)]
    bets: Bets,
    /// EV of the player to act, and the solve's own gap (chips).
    ev: f64,
    gap: f64,
    /// Level with the best: closer than the two solves can tell.
    tie: bool,
    /// Still held, so it can be shown.
    kept: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResizeRequest {
    path: Vec<PathStep>,
    /// The solve `path` was read from (`solve` of `/api/node`): it means
    /// something else in another one.
    #[serde(default)]
    solve: Option<String>,
    /// One solve each: "75", or "33 75" for both sizes in one menu.
    #[serde(default)]
    menus: Vec<String>,
    /// Instead of `menus`: the solve's own sizes, closer.
    #[serde(default)]
    closer: bool,
    /// Asked for by the page itself, not by a click: only what takes a moment
    /// is started, and it makes way for whatever somebody asked for.
    #[serde(default)]
    by_itself: bool,
}

/// A name and the sizes it stands for; none: the solve's own.
type Menu = (String, Option<Vec<BetSize>>);

const RUNNING: &str = "A solve is running. This has to wait until it stops or finishes.";
const TAKEN_OVER: &str = "Another window asked for something else, so this ended.";
const REPLACED: &str = "Something else was asked for, or the solve has changed.";
const GONE: &str = "This answer is gone: the solve has changed, or another was asked for since.";

/// MB of memory a solve may take now, beside everything that is loaded.
pub(crate) fn room_mb(in_use_mb: f64) -> f64 {
    let cap = crate::mem_cap_beside_mb();
    if crate::mem_cap_is_manual() {
        (cap - in_use_mb).max(0.0)
    } else {
        cap
    }
}

/// MB a solve takes up, with its locks: those of a model on every decision of
/// a player are about half as much as the rest.
fn mb_of(solver: &Solver) -> f64 {
    let locks: usize = solver.locks.values().map(|sigma| sigma.len() * 4).sum();
    (solver.arena_bytes() + solver.spot.tree_bytes() + locks as u64) as f64 / 1e6
}

/// Build one menu's tree if it fits in memory; it comes with the MB its solve
/// will take.
fn build(
    branch: &Branch,
    sizes: Option<&[BetSize]>,
    room: f64,
) -> Result<(solver::Spot, f64), String> {
    let too_big = || {
        format!(
            "This needs more memory than is free now ({room:.0} MB). Try it on a later street, or with fewer sizes in Setup."
        )
    };
    let nodes = (room * 1e6 / crate::TREE_BYTES_PER_NODE) as usize;
    let spot = branch.spot(sizes, Some(nodes.max(1000))).map_err(|e| {
        if e.contains("max_nodes") {
            too_big()
        } else {
            e
        }
    })?;
    let storage = crate::storage_from_env();
    let bytes = spot.arena_bytes_for(storage) + spot.tree_bytes() + branch.lock_bytes();
    let mb = bytes as f64 / 1e6;
    if mb > room {
        return Err(too_big());
    }
    Ok((spot, mb))
}

/// The menus of a request, read.
fn menus_of(asked: &[String]) -> Result<Vec<Menu>, String> {
    if asked.is_empty() || asked.len() > MENUS {
        return Err(format!("Give 1 to {MENUS} sizes to compare."));
    }
    asked
        .iter()
        .map(|text| {
            let sizes = parse_sizes(text)?;
            if sizes.is_empty() || sizes.len() > SIZES {
                return Err(format!("One menu takes 1 to {SIZES} sizes."));
            }
            Ok((text.trim().to_string(), Some(sizes)))
        })
        .collect()
}

/// The open solve, and `path` in it. `solve` names the one it was read from.
fn opened(
    app: &AppState,
    solve: Option<&String>,
    path: Vec<PathStep>,
) -> Result<(Arc<Mutex<Solver>>, From), ApiError> {
    let (solver, name) = named_solve(app)?;
    let stands = standing(app).filter(|_| solve.is_none_or(|s| *s == name));
    let Some(state) = stands else {
        return Err(conflict("Another spot was opened since then."));
    };
    if lock_unpoisoned(&app.status).state == "running" {
        return Err(conflict(RUNNING));
    }
    Ok((solver, From { state, path }))
}

pub(crate) async fn start(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ResizeRequest>,
) -> Result<Json<ResizeStatus>, ApiError> {
    let (solver, from) = opened(&state, req.solve.as_ref(), req.path)?;
    let menus = match req.closer {
        false => menus_of(&req.menus).map_err(bad_request)?,
        true if req.menus.is_empty() => vec![(String::new(), None)],
        true => return Err(bad_request("Closer keeps the sizes of the solve.")),
    };
    if lock_unpoisoned(&state.status).busy() {
        return Err(conflict(
            "A solve is running. Other bet sizes and SOLVE CLOSER can wait until it stops or finishes.",
        ));
    }
    if req.by_itself && share::busy(&state) {
        return Ok(Json(ResizeStatus::default()));
    }
    state.resize.end(None);
    let id = state.resize.ids.fetch_add(1, Ordering::SeqCst) + 1;
    state.resize.newest.store(id, Ordering::SeqCst);
    let app = state.clone();
    tokio::task::spawn_blocking(move || {
        begin(&app, id, &solver, from, menus, req.closer, !req.by_itself)
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LoadedRequest {
    path: Vec<PathStep>,
    /// As in `ResizeRequest`.
    #[serde(default)]
    solve: Option<String>,
}

/// How close the loaded solve plays a decision, asked for by the page itself: a
/// status with nothing solved, empty (`pot` 0) beside other work. It ends when
/// nobody waits for it: the page hung up, which drops this future.
pub(crate) async fn loaded(
    State(state): State<Arc<AppState>>,
    Json(req): Json<LoadedRequest>,
) -> Result<Json<ResizeStatus>, ApiError> {
    struct HungUp(Arc<AtomicBool>);
    impl Drop for HungUp {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let (solver, from) = opened(&state, req.solve.as_ref(), req.path)?;
    if share::busy(&state) {
        return Ok(Json(ResizeStatus::default()));
    }
    let gone = Arc::new(AtomicBool::new(false));
    let _hung_up = HungUp(gone.clone());
    tokio::task::spawn_blocking(move || {
        let read = read(&solver, &from, For::Look)?;
        let going = || !gone.load(Ordering::Relaxed) && from.holds(&state);
        let before = measure(&read.branch, &solver, &going)?;
        Ok(Json(read.status(&from, &before)))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
}

/// What a decision is read out of the solve for.
#[derive(Clone, Copy, PartialEq)]
enum For {
    Sizes,
    Closer,
    /// Only to say how close the solve plays it.
    Look,
}

/// A decision read out of the open solve.
struct Read {
    branch: Arc<Branch>,
    own: Bets,
    /// `ResizeStatus::hands`.
    hands: String,
    /// MB the solve itself takes up, and the branch with its copy of the locks.
    held: f64,
}

impl Read {
    /// The decision as the solve plays it, with nothing solved yet.
    fn status(&self, from: &From, before: &Worth) -> ResizeStatus {
        let b = &self.branch;
        ResizeStatus {
            state: from.state.clone(),
            player: b.player,
            pot: b.pot,
            ev: before.ev[b.player as usize],
            gap: before.gap,
            own: self.own.clone(),
            hands: self.hands.clone(),
            ..Default::default()
        }
    }
}

/// Read the decision out of the session's solve. Other sizes are refused in a
/// line that is hardly ever played, where closer is of most use.
fn read(solver: &Mutex<Solver>, from: &From, what: For) -> Result<Read, ApiError> {
    let path = &from.path;
    let mut s = browse_lock(solver);
    if s.iteration == 0 {
        return Err(bad_request("Solve this spot first."));
    }
    s.ensure_symmetric();
    let mut hands = String::new();
    if what != For::Sizes {
        let step = s.step_under(path, LEFTOVERS, false).map_err(bad_request)?;
        hands = step.map_or(hands, |rare| leftover_hands(&s, &rare));
    } else if let Some(rare) = s.rare_step(path).map_err(bad_request)? {
        return Err(bad_request(never_solved(&s, &rare)));
    }
    let branch = match what {
        For::Sizes => s.branch_at(path),
        For::Closer => s.closer_at(path),
        For::Look => s.look_at(path),
    };
    let branch = branch.map_err(bad_request)?;
    let held = mb_of(&s) + branch.lock_bytes() as f64 / 1e6;
    Ok(Read {
        branch: Arc::new(branch),
        own: Bets::of(s.action_shares(path, &[]).map_err(bad_request)?),
        hands,
        held,
    })
}

/// How the solve plays the decision, as long as `going` says so.
fn measure(
    branch: &Branch,
    solver: &Mutex<Solver>,
    going: &dyn Fn() -> bool,
) -> Result<Worth, ApiError> {
    let worth = branch.worth(|p, best| {
        // a std mutex is not fair: step aside so a waiting Browse request gets it
        std::thread::sleep(Duration::from_millis(2));
        if !going() {
            return Err(REPLACED.into());
        }
        branch.value(&browse_lock(solver), p, best)
    });
    worth.map_err(|e| match e == REPLACED {
        true => conflict(REPLACED),
        false => bad_request(e),
    })
}

/// Read the decision out of the session's solve and start the work. Until it
/// is clear that it starts, finished answers of the request before stay.
fn begin(
    app: &Arc<AppState>,
    id: u64,
    solver: &Mutex<Solver>,
    from: From,
    menus: Vec<Menu>,
    closer: bool,
    wanted: bool,
) -> Result<ResizeStatus, ApiError> {
    let what = if closer { For::Closer } else { For::Sizes };
    let read = read(solver, &from, what)?;
    // a size that is no bet here is said before anything starts: the ones
    // after it would never be solved
    for sizes in menus.iter().filter_map(|m| m.1.as_ref()) {
        read.branch.takes(sizes).map_err(bad_request)?;
    }
    if wanted && app.resize.is_newest(id) {
        // the answers before this make room for it
        lock_unpoisoned(&app.resize.job).make_room();
    }
    // the first menu's tree says at once whether this can be done
    let room = room_mb(read.held);
    let (spot, _) = build(&read.branch, menus[0].1.as_deref(), room).map_err(bad_request)?;
    let work = spot.tree.data_size.iter().sum::<u64>();
    drop(spot);
    if !wanted && work > BY_ITSELF {
        return Ok(ResizeStatus::default());
    }
    let newest = || app.resize.is_newest(id) && from.holds(app);
    let before = measure(&read.branch, solver, &newest)?;
    let target = match closer {
        true => (before.gap / read.branch.pot * 100.0 / 2.0).clamp(0.01, CLOSER),
        false => TARGET,
    };
    let status = ResizeStatus {
        id,
        running: true,
        closer,
        menus: menus.iter().map(|m| m.0.clone()).collect(),
        target_pct: target,
        ..read.status(&from, &before)
    };
    {
        let mut job = lock_unpoisoned(&app.resize.job);
        if !app.resize.is_newest(id) {
            return Err(conflict(REPLACED));
        }
        *job = Job {
            status: status.clone(),
            wanted,
            kept: Vec::new(),
            from: Some(from.clone()),
        };
    }
    let app = app.clone();
    let Read { branch, held, .. } = read;
    std::thread::spawn(move || {
        let going = || loop {
            if !(app.resize.is_newest(id) && from.holds(&app)) {
                return false;
            }
            if wanted || !share::busy(&app) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let work = std::panic::AssertUnwindSafe(|| {
            if wanted {
                share::make_way(&app);
            }
            run(&app.resize, id, &going, &branch, &menus, target, held)
        });
        let end = std::panic::catch_unwind(work)
            .unwrap_or_else(|p| Err(format!("This went wrong: {}", crate::panic_msg(p.as_ref()))));
        app.resize.update(id, |job| {
            job.status.running = false;
            job.status.exploit_pct = None;
            if let Err(e) = end {
                job.status.error = e;
            }
        });
    });
    Ok(status)
}

/// Solve the menus one after the other to `target`, as long as `going` says so.
/// `Ok` also when it was told to end.
fn run(
    state: &ResizeState,
    id: u64,
    going: &dyn Fn() -> bool,
    branch: &Arc<Branch>,
    menus: &[Menu],
    target: f64,
    held: f64,
) -> Result<(), String> {
    let began = Instant::now();
    let mut last: Option<(f64, Arc<Resized>)> = None;
    let mut kept_mb = 0.0;
    for (at, (menu, sizes)) in menus.iter().enumerate() {
        let room = room_mb(held + kept_mb);
        let (spot, mb) = build(branch, sizes.as_deref(), room)?;
        let mut sub = branch.solver(spot, crate::storage_from_env());
        // two menus that come to the same bets (both all-in) are one row
        let actions = Bets::of(sub.plays()?).actions;
        let mut known = false;
        let mine = state.update(id, |job| {
            job.status.at = at;
            job.status.exploit_pct = None;
            if let Some(row) = job
                .status
                .rows
                .iter_mut()
                .find(|r| r.bets.actions == actions)
            {
                row.same.push(menu.clone());
                known = true;
            }
        });
        if !mine {
            return Ok(());
        }
        if known {
            continue;
        }
        let size = match sizes.as_deref() {
            Some([BetSize::PotPct(x)]) => Some(*x),
            _ => None,
        };
        if let (Some(x), Some((y, near))) = (size, &last) {
            let fits = mb + near.solver.regret_bytes() as f64 / 1e6 <= room;
            if warm_enabled() && fits && (x / y).max(y / x) <= WARM_REACH {
                // a head start only: without it the solve starts from nothing
                let _ = sub
                    .solver
                    .warm_start(&near.solver.warm_source(), WARM_CLOCK);
            }
        }
        let watch = |pct: f64| {
            state.update(id, |job| {
                job.status.exploit_pct = Some(pct);
                job.status.seconds = began.elapsed().as_secs_f64();
            });
        };
        if !solve(&mut sub.solver, branch.pot, target, going, &watch) {
            if state.is_newest(id) {
                state.forget(); // a lock changed, or a solve or a spot is new
            }
            return Ok(());
        }
        sub.solver.ensure_symmetric();
        let worth = sub.worth()?;
        let bets = Bets::of(sub.plays()?);
        let sub = Arc::new(sub);
        // held to be shown, as long as that leaves plenty; one can be solved
        // again by itself at a click
        let keep = menus.len() == 1 || kept_mb + mb <= room_mb(held) / 4.0;
        if keep {
            kept_mb += mb;
        }
        last = size.filter(|_| keep).map(|x| (x, sub.clone()));
        let row = Row {
            menu: menu.clone(),
            same: Vec::new(),
            bets,
            ev: worth.ev[branch.player as usize],
            gap: worth.gap,
            tie: false,
            kept: keep,
        };
        let mine = state.update(id, |job| {
            job.status.rows.push(row);
            job.kept.push(keep.then_some(sub));
            job.status.seconds = began.elapsed().as_secs_f64();
            rank(&mut job.status);
        });
        if !mine {
            return Ok(());
        }
    }
    Ok(())
}

/// Mark the best row and those too close to it to tell apart.
fn rank(status: &mut ResizeStatus) {
    let rows = &mut status.rows;
    let best = (0..rows.len()).max_by(|&a, &b| rows[a].ev.total_cmp(&rows[b].ev));
    status.best = best;
    let Some(b) = best else { return };
    let (ev, gap) = (rows[b].ev, rows[b].gap);
    for (i, r) in rows.iter_mut().enumerate() {
        r.tie = i != b && ev - r.ev <= gap + r.gap;
    }
}

/// Solve to `target` % of `pot`; false when `going` said to end.
fn solve(
    solver: &mut Solver,
    pot: f64,
    target: f64,
    going: &dyn Fn() -> bool,
    watch: &dyn Fn(f64),
) -> bool {
    let base = solver.iteration;
    let mut plan = CheckPlan::postflop(base, target);
    loop {
        if !going() {
            return false;
        }
        solver.iterate();
        let it = solver.iteration;
        if plan.due(it) || it - base >= ROUNDS {
            let pct = solver.exploitability() / pot * 100.0;
            plan.measured(it, pct);
            watch(pct);
            if pct <= target || it - base >= ROUNDS {
                return true;
            }
        }
    }
}

/// How the newest request is doing, with the menus solved so far. Nothing (id
/// 0) once they are about another solve than the open one.
pub(crate) async fn status(State(state): State<Arc<AppState>>) -> Json<ResizeStatus> {
    let (status, from) = {
        let job = lock_unpoisoned(&state.resize.job);
        (job.status.clone(), job.from.clone())
    };
    let old = from.is_some_and(|f| !f.holds(&state));
    Json(if old { ResizeStatus::default() } else { status })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StopRequest {
    id: u64,
}

/// End the work of one request, never that of another window; the menus that
/// are done stay.
pub(crate) async fn stop(
    State(state): State<Arc<AppState>>,
    Json(req): Json<StopRequest>,
) -> Json<ResizeStatus> {
    state.resize.end(Some(req.id));
    status(State(state)).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ShowRequest {
    id: u64,
    row: usize,
    /// From the root of the whole tree: the decision's own path, then steps
    /// in the tree with the other sizes.
    path: Vec<PathStep>,
}

/// A node of one of the solved menus, in the shape of `/api/node`.
pub(crate) async fn node(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ShowRequest>,
) -> Result<Json<NodeView>, ApiError> {
    let (sub, from) = {
        let job = lock_unpoisoned(&state.resize.job);
        let asked = job.status.id == req.id && req.id != 0;
        let sub = job.kept.get(req.row).cloned().flatten().filter(|_| asked);
        (sub, job.from.clone())
    };
    let (Some(sub), Some(from)) = (sub, from.filter(|f| f.holds(&state))) else {
        return Err(conflict(GONE));
    };
    let from = from.path;
    let text = |p: &[PathStep]| serde_json::to_string(p).unwrap_or_default();
    if req.path.len() < from.len() || text(&req.path[..from.len()]) != text(&from) {
        return Err(bad_request(
            "That is not after the decision this was solved from.",
        ));
    }
    let view = tokio::task::spawn_blocking(move || sub.view(&req.path[from.len()..]))
        .await
        .map_err(|e| bad_request(e.to_string()))?
        .map_err(bad_request)?;
    Ok(Json(view))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{install_session, start_solve, Session, StatusInfo};
    use axum::http::StatusCode;
    use solver::{query::LockMode, Spot, SpotConfig};
    use std::sync::atomic::AtomicBool;

    fn act(index: usize) -> PathStep {
        PathStep::Action { index }
    }

    /// A small river, solved for some rounds and open.
    fn session(rounds: u32) -> (Arc<AppState>, Arc<Mutex<Solver>>) {
        session_on("Ks8s4d2c7h", 90.0, rounds)
    }

    fn session_on(board: &str, stack: f64, rounds: u32) -> (Arc<AppState>, Arc<Mutex<Solver>>) {
        let street = r#"{"bet":[{"PotPct":50.0}],"raise":[{"PrevMult":3.0}]}"#;
        let river = r#"{"bet":[{"PotPct":66.0}],"raise":["AllIn"]}"#;
        let config: SpotConfig = serde_json::from_str(&format!(
            r#"{{"board":"{board}",
            "range_oop":"QQ-99,AQs,KQs,JTs,AQo,88:0.5",
            "range_ip":"AA-TT,AKs,KQs,QJs,76s,AKo",
            "tree":{{"starting_pot":20.0,"effective_stack":{stack},
                "oop":[{street},{street},{street}],"ip":[{street},{street},{river}]}}}}"#
        ))
        .unwrap();
        let mut solver = Solver::new(Arc::new(Spot::new(config).unwrap()));
        for _ in 0..rounds {
            solver.iterate();
        }
        solver.ensure_symmetric();
        let solver = Arc::new(Mutex::new(solver));
        let state = Arc::new(AppState::default());
        open(&state, &solver);
        (state, solver)
    }

    fn open(state: &Arc<AppState>, solver: &Arc<Mutex<Solver>>) {
        install_session(
            state,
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
    }

    fn request(path: Vec<PathStep>, menus: &[&str]) -> ResizeRequest {
        ResizeRequest {
            path,
            solve: None,
            menus: menus.iter().map(|m| m.to_string()).collect(),
            closer: false,
            by_itself: false,
        }
    }

    async fn send(state: &Arc<AppState>, req: ResizeRequest) -> Result<ResizeStatus, ApiError> {
        start(State(state.clone()), Json(req)).await.map(|j| j.0)
    }

    async fn ask(
        state: &Arc<AppState>,
        path: Vec<PathStep>,
        menus: &[&str],
    ) -> Result<ResizeStatus, ApiError> {
        send(state, request(path, menus)).await
    }

    async fn closer(state: &Arc<AppState>, path: Vec<PathStep>) -> Result<ResizeStatus, ApiError> {
        let mut req = request(path, &[]);
        req.closer = true;
        send(state, req).await
    }

    /// How close the loaded solve plays a decision.
    async fn see(state: &Arc<AppState>, path: Vec<PathStep>) -> Result<ResizeStatus, ApiError> {
        let req = LoadedRequest { path, solve: None };
        loaded(State(state.clone()), Json(req)).await.map(|j| j.0)
    }

    /// What the page asks for without a click.
    async fn itself(state: &Arc<AppState>, menus: &[&str]) -> ResizeStatus {
        let mut req = request(vec![], menus);
        req.by_itself = true;
        send(state, req).await.unwrap()
    }

    async fn now(state: &Arc<AppState>) -> ResizeStatus {
        status(State(state.clone())).await.0
    }

    async fn ended(state: &Arc<AppState>) -> ResizeStatus {
        loop {
            let st = now(state).await;
            if !st.running {
                return st;
            }
            pause(20).await;
        }
    }

    async fn pause(ms: u64) {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }

    /// What Browse is told of the solve a decision was read from.
    async fn stands(state: &Arc<AppState>) -> String {
        let root = crate::NodeRequest { path: vec![] };
        let node = crate::get_node(State(state.clone()), Json(root)).await;
        node.unwrap().0.state.unwrap()
    }

    async fn show(
        state: &Arc<AppState>,
        id: u64,
        row: usize,
        path: Vec<PathStep>,
    ) -> Result<NodeView, ApiError> {
        node(State(state.clone()), Json(ShowRequest { id, row, path }))
            .await
            .map(|j| j.0)
    }

    /// All a solve holds that a reader or a save could see.
    fn picture(solver: &Mutex<Solver>) -> String {
        let s = lock_unpoisoned(solver);
        let views: Vec<_> = [vec![], vec![act(0)], vec![act(1)], vec![act(0), act(1)]]
            .iter()
            .map(|p| s.node_view(p).unwrap())
            .collect();
        format!("{} {}", s.iteration, serde_json::to_string(&views).unwrap())
    }

    /// The solve has all but dropped OOP's bet by now.
    #[tokio::test]
    async fn a_rare_line_is_solved_closer_and_the_solve_stays() {
        let (state, solver) = session(100);
        let before = picture(&solver);
        let bet = vec![act(1)];
        let now = see(&state, bet.clone()).await.unwrap();
        assert_eq!((now.id, now.running, now.rows.len()), (0, false, 0));
        assert_eq!(now.state, stands(&state).await);
        assert!(now.gap / now.pot > 0.005, "{now:?}");
        let said = "OOP takes \"Bet 10 (50%)\" on the river ";
        assert!(now.hands.starts_with(said), "{}", now.hands);
        assert!(now.hands.contains("not reliable"), "{}", now.hands);
        // no sizes are compared there
        assert!(ask(&state, bet.clone(), &["50"]).await.is_err());
        let first = closer(&state, bet.clone()).await.unwrap();
        assert!(first.closer && first.running && first.target_pct <= CLOSER);
        assert_eq!((first.gap, &first.hands), (now.gap, &now.hands));
        assert!(state.resize.wanted(), "somebody pressed for it");
        let st = ended(&state).await;
        assert_eq!((st.error.as_str(), st.rows.len()), ("", 1));
        assert!(st.rows[0].gap / st.pot * 100.0 <= st.target_pct + 1e-6);
        // shown with the solve's own actions, here and further down
        for path in [bet, vec![act(1), act(2)]] {
            let own = show(&state, st.id, 0, path.clone()).await.unwrap();
            let full = lock_unpoisoned(&solver).node_view(&path).unwrap();
            let labels = |v: &NodeView| -> Vec<String> {
                v.actions.iter().map(|a| a.label.clone()).collect()
            };
            assert_eq!(labels(&own), labels(&full));
        }
        assert!(before == picture(&solver));
        // a line that is played has hands to go by
        assert_eq!(see(&state, vec![act(0)]).await.unwrap().hands, "");
    }

    #[tokio::test]
    async fn closer_keeps_the_solves_locks_until_one_changes() {
        let (state, solver) = session(100);
        let freqs = vec![0.75, 0.25];
        lock_unpoisoned(&solver)
            .lock_node(&[act(0)], LockMode::Range { freqs }, "IP".into())
            .unwrap();
        // the hands get there as they did without the lock
        let e = closer(&state, vec![act(0)]).await.unwrap_err();
        assert!(e.1.contains("Solve again first"), "{}", e.1);
        for _ in 0..50 {
            lock_unpoisoned(&solver).iterate();
        }
        let e = ask(&state, vec![act(0)], &["50"]).await.unwrap_err();
        assert!(e.1.contains("locked"), "{}", e.1);
        closer(&state, vec![act(0)]).await.unwrap();
        let st = ended(&state).await;
        assert_eq!(st.error, "");
        let bets = st.rows[0].bets.freqs[0];
        assert!((bets - 0.25).abs() < 1e-3, "{:?}", st.rows);
        let v = show(&state, st.id, 0, vec![act(0)]).await.unwrap();
        assert!(v.locked);
        let gen = lock_unpoisoned(&state.session)
            .as_ref()
            .unwrap()
            .lock_gen
            .clone();
        gen.fetch_add(1, Ordering::Relaxed);
        let e = show(&state, st.id, 0, vec![act(0)]).await.unwrap_err();
        assert_eq!(e.0, StatusCode::CONFLICT);
    }

    /// Locks that come along are there three times: in the open solve, in what
    /// was read out of it and in the solve of that.
    #[test]
    fn locks_count_as_memory() {
        let (_, solver) = session(100);
        let bare = {
            let mut s = lock_unpoisoned(&solver);
            let bare = mb_of(&s);
            let freqs = vec![0.75, 0.25];
            s.lock_node(&[act(0)], LockMode::Range { freqs }, "IP".into())
                .unwrap();
            s.iterate();
            bare
        };
        let from = From {
            state: String::new(),
            path: vec![act(0)],
        };
        let read = read(&solver, &from, For::Closer).unwrap();
        let locks = read.branch.lock_bytes() as f64 / 1e6;
        let open = lock_unpoisoned(&solver)
            .locks
            .values()
            .map(Vec::len)
            .sum::<usize>();
        assert!(locks > 0.0);
        assert!((read.held - bare - open as f64 * 4e-6 - locks).abs() < 1e-9);
        let (spot, mb) = build(&read.branch, None, 1000.0).unwrap();
        let own = read.branch.solver(spot, crate::storage_from_env());
        assert!((mb - mb_of(&own.solver)).abs() < 1e-9, "said {mb} MB");
        assert!(mb_of(&own.solver) > locks);
    }

    /// More menus than are solved before a test looks.
    const LONG: [&str; 8] = ["20", "30", "45", "65", "95", "140", "20 95", "30 140"];

    #[tokio::test]
    async fn sizes_are_compared_and_shown_and_the_solve_stays() {
        let (state, solver) = session(300);
        let before = picture(&solver);
        let menus = ["33", "75", "33 75", "500", "600"];
        let first = ask(&state, vec![act(0)], &menus).await.unwrap();
        assert!(first.running && first.id > 0 && first.player == 1);
        assert_eq!(first.state, stands(&state).await);
        assert_eq!(first.own.actions, ["Bet 13.20 (66%)"]);
        assert!(first.own.freqs[0] > 0.05 && first.own.freqs[0] < 1.0);
        let st = ended(&state).await;
        assert_eq!(st.error, "");
        // 500% and 600% are both all-in: one row, which says so
        let names: Vec<&str> = st.rows.iter().map(|r| r.menu.as_str()).collect();
        assert_eq!(names, ["33", "75", "33 75", "500"]);
        assert_eq!(
            (st.rows[3].same.as_slice(), st.at),
            (&["600".into()][..], 4)
        );
        let best = st.best.unwrap();
        assert!(st.rows.iter().all(|r| r.ev <= st.rows[best].ev));
        for r in &st.rows {
            assert!(r.kept && r.gap / st.pot * 100.0 <= TARGET + 1e-6);
            assert_eq!(r.bets.actions.len(), r.bets.freqs.len());
        }
        // both sizes at once are worth at least either one
        let slack = st.rows[2].gap * 2.0 + st.rows[1].gap * 2.0;
        assert!(st.rows[2].ev >= st.rows[1].ev.max(st.rows[0].ev) - slack);
        // shown at the decision, and further down its own tree
        let v = show(&state, st.id, 1, vec![act(0)]).await.unwrap();
        assert_eq!(v.actions[1].label, "Bet 15 (75%)");
        assert_eq!(v.history.len(), 2);
        let v = show(&state, st.id, 2, vec![act(0), act(2)]).await.unwrap();
        assert_eq!(
            (v.player, v.actions.len(), v.history.len()),
            (Some(0), 3, 3)
        );
        // not before the decision, nor at another one, nor under an old id
        for path in [vec![], vec![act(1)]] {
            let e = show(&state, st.id, 1, path).await.unwrap_err();
            assert!(e.1.contains("not after the decision"), "{}", e.1);
        }
        let e = show(&state, st.id + 9, 1, vec![act(0)]).await.unwrap_err();
        assert_eq!(e.0, StatusCode::CONFLICT);
        assert!(before == picture(&solver));
        // a new spot has the memory these take
        assert!(state.resize.held_mb() > 0.0);
        let credit = crate::old_arena_credit_mb(&state);
        assert!((credit - crate::credit_mb(state.resize.held_mb())).abs() < 1e-9);
    }

    #[tokio::test]
    async fn it_ends_when_told_and_what_is_done_stays() {
        let (state, solver) = session(100);
        let before = picture(&solver);
        let end = |id| stop(State(state.clone()), Json(StopRequest { id }));
        let long = ask(&state, vec![], &LONG).await.unwrap();
        while now(&state).await.rows.is_empty() {
            pause(1).await;
        }
        assert!(end(long.id + 1).await.running, "that is not this request");
        let st = end(long.id).await.0;
        assert!(st.id == long.id && !st.running && !st.rows.is_empty());
        pause(200).await;
        let later = now(&state).await;
        assert_eq!((later.rows.len(), later.running), (st.rows.len(), false));
        assert_eq!(later.error, "");
        assert!(show(&state, st.id, 0, vec![]).await.is_ok());
        assert!(before == picture(&solver));

        // a newer request takes over; one that cannot be done ends the work
        // too, and leaves what is there with the reason
        let a = ask(&state, vec![], &LONG).await.unwrap();
        assert!(ask(&state, vec![], &["3x"]).await.is_err());
        let st = now(&state).await;
        assert_eq!((st.id, st.running), (a.id, false));
        assert!(st.error.contains("Another window"), "{}", st.error);
        ask(&state, vec![], &LONG).await.unwrap();
        let b = ask(&state, vec![act(0)], &["50"]).await.unwrap();
        assert!(b.id > a.id);
        let st = ended(&state).await;
        assert_eq!((st.id, st.rows.len(), st.player), (b.id, 1, 1));
        assert_eq!(st.error, "");
        assert!(ask(&state, vec![], &["3x"]).await.is_err());
        assert!(show(&state, b.id, 0, vec![act(0)]).await.is_ok());
    }

    #[tokio::test]
    async fn a_lock_a_solve_and_a_new_spot_end_it() {
        let (state, solver) = session(100);
        let gen = lock_unpoisoned(&state.session)
            .as_ref()
            .unwrap()
            .lock_gen
            .clone();
        // a lock changes: what was compared is neither told nor shown
        let a = ask(&state, vec![act(0)], &["33"]).await.unwrap();
        assert_eq!(ended(&state).await.state, stands(&state).await);
        assert!(show(&state, a.id, 0, vec![act(0)]).await.is_ok());
        gen.fetch_add(1, Ordering::Relaxed);
        assert_eq!(now(&state).await.id, 0);
        let e = show(&state, a.id, 0, vec![act(0)]).await.unwrap_err();
        assert_eq!(e.0, StatusCode::CONFLICT);
        // the same while it works; the lock stays
        ask(&state, vec![], &LONG).await.unwrap();
        let freqs = vec![0.5, 0.5];
        lock_unpoisoned(&solver)
            .lock_node(&[], LockMode::Range { freqs }, "OOP".into())
            .unwrap();
        gen.fetch_add(1, Ordering::Relaxed);
        assert_ne!(stands(&state).await, a.state);
        let st = ended(&state).await;
        assert_eq!((st.id, st.error.as_str()), (0, ""));
        let e = ask(&state, vec![], &["50"]).await.unwrap_err();
        assert!(e.1.contains("locked"), "{}", e.1);
        let e = ask(&state, vec![act(0)], &["50"]).await.unwrap_err();
        assert!(e.1.contains("Solve again first"), "{}", e.1);
        assert!(lock_unpoisoned(&solver).node_view(&[]).unwrap().locked);

        // a solve starts
        lock_unpoisoned(&solver).clear_locks();
        lock_unpoisoned(&solver).iterate();
        let a = ask(&state, vec![act(0)], &LONG).await.unwrap();
        assert!(state.resize.wanted() && share::busy(&state));
        let again = serde_json::from_value(serde_json::json!({"max_iterations": 25}));
        let _ = start_solve(State(state.clone()), Json(again.unwrap()))
            .await
            .unwrap();
        assert_eq!(now(&state).await.id, 0);
        while lock_unpoisoned(&state.status).state == "running" {
            pause(5).await;
        }
        assert_eq!(now(&state).await.id, 0, "the old worker says no more");
        assert_ne!(stands(&state).await, a.state);

        // another spot: its lines mean something else
        let (_, name) = named_solve(&state).unwrap();
        ask(&state, vec![act(0)], &LONG).await.unwrap();
        let (_, other) = session(100);
        open(&state, &other);
        assert_eq!(now(&state).await.id, 0);
        let mut old = request(vec![act(0)], &["50"]);
        old.solve = Some(name);
        let e = send(&state, old).await.unwrap_err();
        assert!(e.1.contains("Another spot was opened"), "{}", e.1);
        let mut new = request(vec![act(0)], &["50"]);
        new.solve = Some(named_solve(&state).unwrap().1);
        assert!(send(&state, new).await.is_ok());
    }

    /// What finished sizes take is free again before a solve or another spot
    /// needs it.
    #[tokio::test]
    async fn the_memory_goes_back() {
        let (state, solver) = session(50);
        let held = || state.resize.held_mb();
        let compare = || async {
            ask(&state, vec![], &["50"]).await.unwrap();
            ended(&state).await;
            assert!(held() > 0.0);
        };
        compare().await;
        let again = serde_json::from_value(serde_json::json!({"max_iterations": 1}));
        let _ = start_solve(State(state.clone()), Json(again.unwrap()))
            .await
            .unwrap();
        assert_eq!(held(), 0.0);
        while lock_unpoisoned(&state.status).state == "running" {
            pause(5).await;
        }
        compare().await;
        open(&state, &solver);
        assert_eq!(held(), 0.0);
        compare().await;
        let _one = crate::multiway_api::MW_TEST_LOCK.lock().await;
        let left = crate::replace_postflop(state.clone(), |app, _| Ok(app.resize.held_mb()));
        assert_eq!(left.await.unwrap().0, 0.0);
    }

    /// Sizes the two solves cannot tell apart are level.
    #[test]
    fn closer_than_the_gaps_is_level() {
        let row = |(ev, gap)| Row {
            menu: String::new(),
            same: Vec::new(),
            bets: Bets::default(),
            ev,
            gap,
            tie: false,
            kept: true,
        };
        let mut st = ResizeStatus {
            rows: [(5.0, 0.02), (5.1, 0.03), (5.04, 0.04), (5.05, 0.01)]
                .map(row)
                .into(),
            ..Default::default()
        };
        rank(&mut st);
        assert_eq!(st.best, Some(1));
        let level: Vec<bool> = st.rows.iter().map(|r| r.tie).collect();
        assert_eq!(level, [false, false, true, false]);
    }

    #[tokio::test]
    async fn what_cannot_be_done_is_said() {
        let (state, solver) = session(0);
        let said = |r: Result<ResizeStatus, ApiError>| r.err().unwrap();
        assert!(said(ask(&state, vec![], &["50"]).await)
            .1
            .contains("Solve this spot first"));
        for _ in 0..50 {
            lock_unpoisoned(&solver).iterate();
        }
        for menus in [&[][..], &["x"], &["0"], &["-5"], &[""], &["1 2 3 4 5 6"]] {
            assert!(ask(&state, vec![], menus).await.is_err(), "{menus:?}");
        }
        assert!(ask(&state, vec![], &["50"; 9]).await.is_err());
        // before anything starts: 75 would never be solved
        let e = said(ask(&state, vec![], &["50", "3x", "75"]).await);
        assert!(e.1.contains("raises a bet"), "{}", e.1);
        assert_eq!(now(&state).await.id, 0);
        assert!(ask(&state, vec![act(7)], &["50"]).await.is_err());
        assert!(see(&state, vec![act(7)]).await.is_err());
        let mut both = request(vec![], &["50"]);
        both.closer = true;
        let e = said(send(&state, both).await);
        assert!(e.1.contains("keeps the sizes"), "{}", e.1);
        // while the spot itself is being solved, or a line of it further
        lock_unpoisoned(&state.status).state = "running".into();
        let e = said(ask(&state, vec![], &["50"]).await);
        assert_eq!(e.0, StatusCode::CONFLICT);
        assert!(e.1.contains("A solve is running"));
        assert_eq!(said(see(&state, vec![]).await).0, StatusCode::CONFLICT);
        lock_unpoisoned(&state.status).state = "done".into();
        lock_unpoisoned(&state.status).refining = true;
        let e = said(ask(&state, vec![], &["50"]).await);
        assert_eq!(e.0, StatusCode::CONFLICT);
        lock_unpoisoned(&state.status).refining = false;
        assert!(ask(&state, vec![], &["50"]).await.is_ok());
        ended(&state).await;
        // behind a step the solve hardly ever takes nobody has learned to play
        {
            let mut s = lock_unpoisoned(&solver);
            let freqs = vec![0.99, 0.01];
            s.lock_node(&[], LockMode::Range { freqs }, "OOP".into())
                .unwrap();
            s.iterate();
        }
        let e = said(ask(&state, vec![act(1)], &["50"]).await);
        assert!(e.1.contains("Nothing after"), "{}", e.1);
        assert!(ask(&state, vec![act(0)], &["50"]).await.is_ok());
        ended(&state).await;
        // too big for the memory there is
        let mut s = lock_unpoisoned(&solver);
        s.clear_locks();
        s.iterate();
        let branch = s.branch_at(&[]).unwrap();
        for sizes in [Some(&parse_sizes("50").unwrap()[..]), None] {
            let e = build(&branch, sizes, 0.0001).err().unwrap();
            assert!(e.contains("more memory"), "{e}");
        }
        drop(s);
        // nobody waits for the answer any more
        let e = measure(&branch, &solver, &|| false).unwrap_err();
        assert_eq!(e.0, StatusCode::CONFLICT);
    }

    /// A flop is more than what starts without being asked for.
    #[tokio::test]
    async fn by_itself_only_what_is_quick_starts() {
        let (state, _) = session_on("Ks8s4d", 40.0, 1);
        assert_eq!(itself(&state, &["50"]).await.id, 0);
        assert!(ask(&state, vec![], &["50"]).await.unwrap().id > 0);
        state.resize.forget();
    }

    /// What nobody asked for makes way: it does not start beside other work,
    /// waits for work that starts, and leaves what somebody asked for alone,
    /// in another window too.
    #[tokio::test]
    async fn by_itself_it_makes_way_for_other_work() {
        let (state, _) = session(100);
        let busy = |on: bool| lock_unpoisoned(&state.report).running = on;
        busy(true);
        assert_eq!(itself(&state, &["50"]).await.id, 0);
        assert_eq!(see(&state, vec![]).await.unwrap().pot, 0.0);
        busy(false);
        assert_eq!(see(&state, vec![]).await.unwrap().pot, 20.0);
        let st = itself(&state, &LONG).await;
        assert!(st.id > 0 && !state.resize.wanted());
        busy(true);
        pause(100).await; // (the round or the check it was in)
        let done = now(&state).await.rows.len();
        pause(200).await;
        let st = now(&state).await;
        assert_eq!((st.rows.len(), st.running), (done, true));
        busy(false);
        assert_eq!(ended(&state).await.rows.len(), LONG.len());

        let asked = ask(&state, vec![act(0)], &LONG).await.unwrap();
        assert_eq!(itself(&state, &["50"]).await.id, 0);
        assert_eq!(now(&state).await.id, asked.id);
        assert_eq!(ended(&state).await.rows.len(), LONG.len());
        // finished answers go only when it does start
        busy(true);
        assert_eq!(itself(&state, &["50"]).await.id, 0);
        assert!(show(&state, asked.id, 0, vec![act(0)]).await.is_ok());
        busy(false);
        assert!(itself(&state, &["50"]).await.id > asked.id);
        assert!(show(&state, asked.id, 0, vec![act(0)]).await.is_err());
    }
}
