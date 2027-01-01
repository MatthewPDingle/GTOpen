//! Browse's "other bet sizes" box: solve on from the decision on screen with
//! other sizes for the player to act (`solver::resize`), one solve per menu
//! asked for, and show any of them on the same page.
//!
//! The session's solver is only read, before the first solve: its strategies,
//! locks and saves never change, however the work ends. Only the newest
//! request is worked on. STOP ends it, and the menus that are done stay. A
//! solve that starts, a changed lock or another spot ends it too, and all its
//! answers go.

#[cfg(test)]
mod http;
mod solve;

use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use solver::{
    multiway::{
        query::MwNodeView,
        resize::{MwBranch, MwResized},
        MwSolver,
    },
    query::{ActionView, PathStep},
    resize::{Branch, Resized},
    tree::{parse_sizes, BetSize},
    warm::WARM_CLOCK,
    NodeView, Solver, Storage,
};

use crate::{
    bad_request, browse_lock, lock_unpoisoned, multiway_api as mw,
    practice::named_solve,
    share,
    sweep::{warm_enabled, WARM_REACH},
    why::{conflict, never_solved},
    ApiError, AppState,
};

/// Accuracy of every solve, % of the pot at the decision (as size sweeps).
const TARGET: f64 = 0.15;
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

pub(crate) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/resize", get(status).post(start))
        .route("/api/resize/stop", post(stop))
        .route("/api/resize/node", post(node))
}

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
        let mut job = lock_unpoisoned(&self.job);
        self.newest.store(0, Ordering::SeqCst);
        job.stop.store(true, Ordering::Relaxed);
        *job = Job::default();
    }

    /// True while sizes are being compared.
    pub(crate) fn running(&self) -> bool {
        lock_unpoisoned(&self.job).status.running
    }

    #[cfg(test)]
    pub(crate) fn pretend_running(&self) {
        lock_unpoisoned(&self.job).status.running = true;
    }

    /// The same for sizes somebody asked for. What the page starts by itself
    /// does not count: it makes way for everything else.
    pub(crate) fn wanted(&self) -> bool {
        let job = lock_unpoisoned(&self.job);
        job.status.running && job.wanted
    }

    /// MB of the menus that are held to be shown.
    pub(crate) fn held_mb(&self) -> f64 {
        let job = lock_unpoisoned(&self.job);
        job.kept.iter().flatten().map(|r| r.mb()).sum()
    }

    /// Cancel the previous worker and reserve the next id under one lock.
    /// In particular a late STOP cannot strand a worker in the card queue.
    fn replace(&self) -> u64 {
        let mut job = lock_unpoisoned(&self.job);
        if job.status.running {
            job.status.error = TAKEN_OVER.into();
        }
        job.end();
        let id = self.ids.fetch_add(1, Ordering::SeqCst) + 1;
        self.newest.store(id, Ordering::SeqCst);
        id
    }

    fn end(&self, id: u64) {
        let mut job = lock_unpoisoned(&self.job);
        if job.status.running && job.status.id == id {
            self.newest.store(0, Ordering::SeqCst);
            job.end();
        }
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
    kept: Vec<Option<Arc<Game>>>,
    stop: Arc<AtomicBool>,
    from: Option<From>,
}

impl Job {
    /// End the work. The menus that are done stay.
    fn end(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.status.running = false;
        self.status.exploit_pct = None;
    }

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
    three: bool,
    state: String,
    path: Vec<PathStep>,
}

impl From {
    /// The open solve still stands like that. Never call this with the job
    /// locked: a solve that starts locks the session first and the job second.
    fn holds(&self, app: &AppState) -> bool {
        if self.three {
            return mw::still_open(&self.state);
        }
        !lock_unpoisoned(&app.status).busy() && standing(app).as_ref() == Some(&self.state)
    }
}

/// The bets or raises of a decision ("Bet 4.5 (75%)"), and how often the range
/// makes each.
#[derive(Clone, Debug, Default, Serialize)]
struct Bets {
    actions: Vec<String>,
    freqs: Vec<f64>,
    /// Two different amounts can round to the same Browse label.
    #[serde(skip)]
    amounts: Vec<f64>,
}

impl Bets {
    fn of((actions, freqs): (Vec<ActionView>, Vec<f64>)) -> Bets {
        let mut bets = Bets::default();
        for (a, f) in actions.into_iter().zip(freqs) {
            if a.kind == "bet" || a.kind == "raise" {
                bets.amounts.push(a.amount);
                bets.actions.push(a.label);
                bets.freqs.push(f);
            }
        }
        bets
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct ResizeStatus {
    /// Names this request; 0 = nothing asked for yet, or its answers are gone.
    id: u64,
    running: bool,
    /// How the solve stood it was read from (`standing`).
    state: String,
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
    /// the best at this decision (chips), and the bets it has there. With a
    /// player model on: once solved here again like the menus (`own_again`).
    ev: f64,
    gap: f64,
    own: Bets,
    /// Rebuild the model from the play with each menu, then answer it.
    model: bool,
    answering: bool,
    /// The solve's own sizes are being solved, before the menus.
    own_again: bool,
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
    /// Both stages, when there is a model, finished on the card or a Mac's GPU.
    gpu: bool,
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
    menus: Vec<String>,
    /// Asked for by the page itself, not by a click: only what takes a moment
    /// is started, and it makes way for whatever somebody asked for.
    #[serde(default)]
    by_itself: bool,
}

/// A name and the sizes it stands for.
type Menu = (String, Vec<BetSize>);

pub(crate) const RUNNING: &str =
    "A solve is running. Other bet sizes can be compared when it stops or finishes.";
const TAKEN_OVER: &str = "Another window asked for something else, so this ended.";
const REPLACED: &str = "Something else was asked for, or the solve has changed.";
const GONE: &str = "These sizes are gone: the solve has changed, or others were compared since.";

/// MB of memory a solve may take now, beside everything that is loaded.
pub(crate) fn room_mb(in_use_mb: f64) -> f64 {
    let cap = crate::mem_cap_beside_mb();
    if crate::mem_cap_is_manual() {
        (cap - in_use_mb).max(0.0)
    } else {
        cap
    }
}

fn mb_of(solver: &Solver) -> f64 {
    let locks: usize = solver.locks.values().map(Vec::len).sum();
    (solver.arena_bytes() + solver.spot.tree_bytes() + locks as u64 * 4) as f64 / 1e6
}

fn mw_mb(solver: &MwSolver) -> f64 {
    let locks: usize = solver.locks.values().map(Vec::len).sum();
    (solver.arena_bytes() + solver.spot.tree.bytes() + locks as u64 * 4) as f64 / 1e6
}

/// The worker keeps only the decision. Nothing holds the session's solver
/// once its value at that decision has been read.
enum Parent {
    Two(Arc<Mutex<Solver>>),
    Three(Arc<Mutex<MwSolver>>),
}

enum Decision {
    Two(Arc<Branch>),
    Three(Arc<MwBranch>),
}

enum Game {
    Two(Box<Resized>),
    Three(Box<MwResized>),
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Shown {
    Two(NodeView),
    Three(MwNodeView),
}

impl Game {
    fn mb(&self) -> f64 {
        match self {
            Self::Two(r) => mb_of(&r.solver),
            Self::Three(r) => mw_mb(&r.solver),
        }
    }

    fn bets(&self) -> Result<Bets, String> {
        match self {
            Self::Two(r) => r.plays(),
            Self::Three(r) => r.plays(),
        }
        .map(Bets::of)
    }

    fn view(&self, path: &[PathStep]) -> Result<Shown, String> {
        match self {
            Self::Two(r) => r.view(path).map(Shown::Two),
            Self::Three(r) => r.view(path).map(Shown::Three),
        }
    }

    /// Put the player models on the menu as solved. True when there is an
    /// answer to them to learn.
    fn apply_model(&mut self) -> Result<bool, String> {
        match self {
            Self::Two(r) => r.apply_model(),
            Self::Three(r) => r.apply_model(),
        }
    }

    fn value(&mut self, player: usize) -> Result<(f64, f64), String> {
        match self {
            Self::Two(r) => {
                r.solver.ensure_symmetric();
                let w = r.worth()?;
                Ok((w.ev[player], w.gap))
            }
            Self::Three(r) => {
                r.solver.ensure_symmetric();
                let w = r.worth()?;
                Ok((w.ev[player], w.gap))
            }
        }
    }
}

impl Decision {
    fn about(&self) -> (u8, f64, bool) {
        match self {
            Self::Two(b) => (b.player, b.pot, b.has_model()),
            Self::Three(b) => (b.player, b.pot, b.has_model()),
        }
    }

    fn takes(&self, sizes: &[BetSize]) -> Result<(), String> {
        match self {
            Self::Two(b) => b.takes(sizes),
            Self::Three(b) => b.takes(sizes),
        }
    }
}

/// A tree before its solver arenas are allocated. The first menu also
/// serves as a probe for memory and work when the page asks by itself.
struct Built {
    mb: f64,
    work: u64,
    start: Box<dyn FnOnce() -> Game + Send>,
}

/// `sizes`: None keeps those of the solve.
fn build(branch: &Decision, sizes: Option<&[BetSize]>, room: f64) -> Result<Built, String> {
    let too_big = || {
        format!(
        "This needs more memory than is free now ({room:.0} MB). Try it on a later street, or with fewer sizes in Setup."
    )
    };
    let error = |e: String| {
        if e.contains("max_nodes") || e.contains("over the budget") {
            too_big()
        } else {
            e
        }
    };
    let nodes = (room * 1e6 / crate::TREE_BYTES_PER_NODE) as usize;
    let limit = Some(nodes.clamp(1000, mw::MAX_NODES));
    let policy = crate::storage_policy();
    let (_, _, model) = branch.about();
    // A model moves only mixed hands. Rounding a small share to
    // zero can change the read even when the baseline EV agrees.
    let storage_for = |need: &dyn Fn(Storage) -> f64| match policy {
        crate::StoragePolicy::Auto if model && need(Storage::F32) <= room => Storage::F32,
        _ => policy.budget_storage(),
    };
    // the menu is solved, and then the answer to the model
    let passes = if model { 2 } else { 1 };
    let built = match branch {
        Decision::Two(b) => {
            let spot = b.spot(sizes, limit).map_err(error)?;
            let b = b.clone();
            let need = |storage| (b.solve_bytes(&spot, storage) + spot.tree_bytes()) as f64 / 1e6;
            let storage = storage_for(&need);
            Built {
                mb: need(storage),
                work: spot.tree.data_size.iter().sum::<u64>() * passes,
                start: Box::new(move || Game::Two(Box::new(b.solver(spot, storage)))),
            }
        }
        Decision::Three(b) => {
            let spot = b.spot(sizes, limit).map_err(error)?;
            let b = b.clone();
            let need = |storage| (b.solve_bytes(&spot, storage) + spot.tree.bytes()) as f64 / 1e6;
            let storage = storage_for(&need);
            Built {
                mb: need(storage),
                // pricing two opponents is dearer than one
                work: spot.tree.data_size.iter().sum::<u64>() * 3 * passes,
                start: Box::new(move || Game::Three(Box::new(b.solver(spot, storage)))),
            }
        }
    };
    if built.mb > room {
        return Err(too_big());
    }
    Ok(built)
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
            Ok((text.trim().to_string(), sizes))
        })
        .collect()
}

pub(crate) async fn start(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ResizeRequest>,
) -> Result<Json<ResizeStatus>, ApiError> {
    let (solver, name, stands) = match named_solve(&state) {
        Ok((solver, name)) => {
            if lock_unpoisoned(&state.status).busy() {
                return Err(conflict(RUNNING));
            }
            (Parent::Two(solver), name, standing(&state))
        }
        Err(_) => {
            let (s, name, stands) = mw::resize_source(&state)?;
            (Parent::Three(s), name, Some(stands))
        }
    };
    let Some(stands) = stands.filter(|state| {
        state.starts_with(&format!("{name}/")) && req.solve.as_ref().is_none_or(|s| *s == name)
    }) else {
        return Err(conflict("Another spot was opened since then."));
    };
    let menus = menus_of(&req.menus).map_err(bad_request)?;
    if req.by_itself && share::busy(&state) {
        return Ok(Json(ResizeStatus::default()));
    }
    let id = state.resize.replace();
    let from = From {
        three: matches!(solver, Parent::Three(_)),
        state: stands,
        path: req.path,
    };
    let app = state.clone();
    tokio::task::spawn_blocking(move || begin(&app, id, &solver, from, menus, !req.by_itself))
        .await
        .map_err(|e| bad_request(e.to_string()))?
        .map(Json)
}

/// Read the decision out of the session's solve and start the work. Until it
/// is clear that it starts, finished answers of the request before stay.
fn begin(
    app: &Arc<AppState>,
    id: u64,
    solver: &Parent,
    from: From,
    menus: Vec<Menu>,
    wanted: bool,
) -> Result<ResizeStatus, ApiError> {
    let (branch, own, held) = match solver {
        Parent::Two(s) => {
            let mut s = browse_lock(s);
            if s.iteration == 0 {
                return Err(bad_request("Solve this spot first."));
            }
            s.ensure_symmetric();
            if let Some(rare) = s.rare_step(&from.path).map_err(bad_request)? {
                return Err(bad_request(never_solved(&s, &rare)));
            }
            let branch = s.branch_at(&from.path).map_err(bad_request)?;
            let own = Bets::of(s.action_shares(&from.path, &[]).map_err(bad_request)?);
            (Decision::Two(Arc::new(branch)), own, mb_of(&s))
        }
        Parent::Three(s) => {
            let mut s = mw::handler_lock(s);
            if s.iteration == 0 {
                return Err(bad_request("Solve this spot first."));
            }
            s.ensure_symmetric();
            if let Some(rare) = s.rare_step(&from.path).map_err(bad_request)? {
                let street = ["flop", "turn", "river"][(rare.street as usize).min(2)];
                return Err(bad_request(format!(
                    "Nothing after \"{}\" on the {street} is solved: {} takes it only {:.1}% of the time. \
                     To study this line, give that action some weight in NODE LOCKING on the {street} and solve again.",
                    rare.action,
                    s.seat_name(rare.player as usize),
                    rare.share * 100.0
                )));
            }
            let branch = s.branch_at(&from.path).map_err(bad_request)?;
            let own = Bets::of(branch.plays(&s));
            (Decision::Three(Arc::new(branch)), own, mw_mb(&s))
        }
    };
    let (player, pot, model) = branch.about();
    // a size that is no bet here is said before anything starts: the ones
    // after it would never be solved
    for (_, sizes) in &menus {
        branch.takes(sizes).map_err(bad_request)?;
    }
    if wanted {
        // the answers before this make room for it
        let mut job = lock_unpoisoned(&app.resize.job);
        if !app.resize.is_newest(id) {
            return Err(conflict(REPLACED));
        }
        job.make_room();
    }
    // the first menu's tree says at once whether this can be done
    let first = build(&branch, Some(&menus[0].1), room_mb(held)).map_err(bad_request)?;
    if !wanted && first.work > BY_ITSELF {
        return Ok(ResizeStatus::default());
    }
    let before = || {
        // a std mutex is not fair: step aside so a waiting Browse request gets it
        std::thread::sleep(Duration::from_millis(2));
        if app.resize.is_newest(id) && from.holds(app) {
            Ok(())
        } else {
            Err(REPLACED.to_string())
        }
    };
    let p = player as usize;
    let (ev, gap) = match (&branch, solver) {
        (Decision::Two(b), Parent::Two(s)) => (|| -> Result<(f64, f64), String> {
            before()?;
            let rnr = browse_lock(s).rnr_active();
            if let Some(r) = rnr {
                before()?;
                let ev = b.value(&browse_lock(s), p, false)?;
                before()?;
                let gap = b.rnr_gap(&browse_lock(s), &r)?;
                Ok((ev, gap))
            } else {
                b.worth(|q, best| {
                    before()?;
                    b.value(&browse_lock(s), q, best)
                })
                .map(|w| (w.ev[p], w.gap))
            }
        })(),
        (Decision::Three(b), Parent::Three(s)) => b
            .worth(|q, best| {
                before()?;
                b.value(&mw::handler_lock(s), q, best)
            })
            .map(|w| (w.ev[p], w.gap)),
        _ => unreachable!(),
    }
    .map_err(|e| {
        if e == REPLACED {
            conflict(REPLACED)
        } else {
            bad_request(e)
        }
    })?;
    let stop = Arc::new(AtomicBool::new(false));
    let status = ResizeStatus {
        id,
        running: true,
        state: from.state.clone(),
        menus: menus.iter().map(|m| m.0.clone()).collect(),
        target_pct: TARGET,
        player,
        pot,
        model,
        ev,
        gap,
        own,
        ..Default::default()
    };
    {
        let mut job = lock_unpoisoned(&app.resize.job);
        if !app.resize.is_newest(id) {
            return Err(conflict(REPLACED));
        }
        *job = Job {
            status: status.clone(),
            wanted,
            stop: stop.clone(),
            kept: Vec::new(),
            from: Some(from.clone()),
        };
    }
    let app = app.clone();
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
            let job = Request {
                state: &app.resize,
                id,
                #[cfg(any(feature = "card", all(feature = "metal", target_os = "macos")))]
                wanted,
                going: &going,
                stop: &stop,
            };
            run(&job, &branch, &menus, held, first)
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

struct Request<'a> {
    state: &'a ResizeState,
    id: u64,
    #[cfg(any(feature = "card", all(feature = "metal", target_os = "macos")))]
    wanted: bool,
    going: &'a dyn Fn() -> bool,
    stop: &'a Arc<AtomicBool>,
}

/// A menu that was solved, and what that came to for the player to act.
#[derive(Clone)]
struct Solved {
    game: Arc<Game>,
    bets: Bets,
    ev: f64,
    gap: f64,
    gpu: bool,
}

/// Solve one menu and, with a player model on, the answer to it. `spare_mb`:
/// memory that is free beside `game`. None when the work was ended.
fn solve_menu(
    request: &Request<'_>,
    branch: &Decision,
    mut game: Game,
    #[cfg_attr(not(feature = "card"), allow(unused_variables))] spare_mb: f64,
    began: Instant,
) -> Result<Option<Solved>, String> {
    let (state, id) = (request.state, request.id);
    let (player, pot, _) = branch.about();
    let watch = |pct: f64| {
        state.update(id, |job| {
            job.status.exploit_pct = Some(pct);
            job.status.seconds = began.elapsed().as_secs_f64();
        });
    };
    let run = solve::Run {
        pot,
        #[cfg(feature = "card")]
        spare_mb,
        #[cfg(any(feature = "card", all(feature = "metal", target_os = "macos")))]
        wanted: request.wanted,
        going: request.going,
        stop: request.stop,
        watch: &watch,
    };
    let Some(mut gpu) = run.menu(&mut game)? else {
        return Ok(None);
    };
    if !(request.going)() {
        return Ok(None);
    }
    if game.apply_model()? {
        state.update(id, |job| {
            job.status.answering = true;
            job.status.exploit_pct = None;
        });
        let Some(on_card) = run.menu(&mut game)? else {
            return Ok(None);
        };
        gpu &= on_card;
    }
    if !(request.going)() {
        return Ok(None);
    }
    let (ev, gap) = game.value(player as usize)?;
    Ok(Some(Solved {
        bets: game.bets()?,
        game: Arc::new(game),
        ev,
        gap,
        gpu,
    }))
}

/// Solve the menus one after the other, as long as `going` says so.
fn run(
    request: &Request<'_>,
    branch: &Decision,
    menus: &[Menu],
    held: f64,
    first: Built,
) -> Result<(), String> {
    let (state, id, going) = (request.state, request.id, request.going);
    let (_, _, model) = branch.about();
    let began = Instant::now();
    let mut last: Option<(f64, Arc<Game>)> = None;
    let mut kept_mb = 0.0;
    let mut first = Some(first);
    // A player model is built from the play of a solve, and two solves of one
    // spot that are both close come to different play where it matters little.
    // The model makes that much: its EV moves by some percent of the pot. So
    // the menus are held against the solve's own sizes solved the same way,
    // not against the loaded solve.
    let mut own: Option<Solved> = None;
    if model {
        if !state.update(id, |job| job.status.own_again = true) {
            return Ok(());
        }
        let room = room_mb(held);
        let built = build(branch, None, room)?;
        let spare = room - built.mb;
        let Some(done) = solve_menu(request, branch, (built.start)(), spare, began)? else {
            return Ok(());
        };
        state.update(id, |job| {
            job.status.own_again = false;
            job.status.ev = done.ev;
            job.status.gap = done.gap;
            job.status.own = done.bets.clone();
        });
        // often one of the menus: it is not solved twice
        if done.game.mb() <= room / 4.0 {
            kept_mb += done.game.mb();
            own = Some(done);
        }
    }
    for (at, (menu, sizes)) in menus.iter().enumerate() {
        if !going() {
            break;
        }
        let room = room_mb(held + kept_mb);
        let built = match first.take() {
            Some(tree) => tree,
            None => build(branch, Some(sizes), room)?,
        };
        let mb = built.mb;
        let mut sub = (built.start)();
        // two menus that come to the same bets (both all-in) are one row
        let amounts = sub.bets()?.amounts;
        let mut known = false;
        let mine = state.update(id, |job| {
            job.status.at = at;
            job.status.answering = false;
            job.status.exploit_pct = None;
            if let Some(row) = job
                .status
                .rows
                .iter_mut()
                .find(|r| r.bets.amounts == amounts)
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
        let size = match sizes[..] {
            [BetSize::PotPct(x)] => Some(x),
            _ => None,
        };
        let done = if let Some(done) = own.take_if(|o| o.bets.amounts == amounts) {
            kept_mb -= done.game.mb(); // counted below, if it is kept
            done
        } else {
            if let (Game::Two(sub), Some(x), Some((y, near))) = (&mut sub, size, &last) {
                if let Game::Two(near) = &**near {
                    let fits = mb + near.solver.regret_bytes() as f64 / 1e6 <= room;
                    // A model's answer cannot seed the baseline. Avoid copying
                    // regrets for a locked or predictive solve that rejects them.
                    if !model
                        && sub.solver.locks.is_empty()
                        && sub.solver.algo == solver::cfr::Algorithm::Dcfr
                        && warm_enabled()
                        && fits
                        && (x / y).max(y / x) <= WARM_REACH
                    {
                        let _ = sub
                            .solver
                            .warm_start(&near.solver.warm_source(), WARM_CLOCK);
                    }
                }
            }
            match solve_menu(request, branch, sub, room - mb, began)? {
                Some(done) => done,
                None => break,
            }
        };
        let mb = done.game.mb();
        // held to be shown, as long as that leaves plenty; one can be solved
        // again by itself at a click
        let keep = menus.len() == 1 || kept_mb + mb <= room_mb(held) / 4.0;
        if keep {
            kept_mb += mb;
        }
        last = size.filter(|_| keep).map(|x| (x, done.game.clone()));
        let row = Row {
            menu: menu.clone(),
            same: Vec::new(),
            bets: done.bets,
            ev: done.ev,
            gap: done.gap,
            gpu: done.gpu,
            tie: false,
            kept: keep,
        };
        let mine = state.update(id, |job| {
            job.status.rows.push(row);
            job.kept.push(keep.then_some(done.game));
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
    state.resize.end(req.id);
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
) -> Result<Json<Shown>, ApiError> {
    let (sub, from) = {
        let job = lock_unpoisoned(&state.resize.job);
        let asked = job.status.id == req.id && req.id != 0;
        let sub = job.kept.get(req.row).cloned().flatten().filter(|_| asked);
        (sub, job.from.clone())
    };
    let (Some(sub), Some(from)) = (sub, from.filter(|f| f.holds(&state))) else {
        return Err(conflict(GONE));
    };
    if !req.path.starts_with(&from.path) {
        return Err(bad_request(
            "That is not after the decision these sizes are for.",
        ));
    }
    let n = from.path.len();
    let view = tokio::task::spawn_blocking(move || sub.view(&req.path[n..]))
        .await
        .map_err(|e| bad_request(e.to_string()))?
        .map_err(bad_request)?;
    if !from.holds(&state) || lock_unpoisoned(&state.resize.job).status.id != req.id {
        return Err(conflict(GONE));
    }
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
    pub(super) fn session(rounds: u32) -> (Arc<AppState>, Arc<Mutex<Solver>>) {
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
        let root = serde_json::from_value(serde_json::json!({"path": []})).unwrap();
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
            .map(|j| match j.0 {
                Shown::Two(v) => v,
                Shown::Three(_) => panic!("expected a two-player node"),
            })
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
    async fn two_amounts_with_one_rounded_label_are_two_rows() {
        let (state, _) = session(40);
        ask(&state, vec![], &["50.1234", "50.1235"]).await.unwrap();
        let st = ended(&state).await;
        assert_eq!(st.rows.len(), 2);
        let (a, b) = (&st.rows[0].bets, &st.rows[1].bets);
        assert_eq!(a.actions, b.actions);
        assert_ne!(a.amounts, b.amounts);
    }

    #[tokio::test]
    async fn it_ends_when_told_and_what_is_done_stays() {
        // A river can finish all eight menus in one Windows timer tick.
        let (state, solver) = session_on("Ks8s4d2c", 90.0, 10);
        let before = picture(&solver);
        let end = |id| stop(State(state.clone()), Json(StopRequest { id }));
        let long = ask(&state, vec![], &LONG).await.unwrap();
        let flag = lock_unpoisoned(&state.resize.job).stop.clone();
        loop {
            let st = now(&state).await;
            assert!(st.running, "{st:?}");
            if !st.rows.is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(end(long.id + 1).await.running, "that is not this request");
        assert!(!flag.load(Ordering::Relaxed));
        let st = end(long.id).await.0;
        assert!(flag.load(Ordering::Relaxed));
        assert!(st.id == long.id && !st.running && !st.rows.is_empty());
        assert!(st.rows.len() < LONG.len());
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
        assert!(e.1.contains("Solve again first"), "{}", e.1);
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
            gpu: false,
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
        // while the spot itself is being solved, or a line of it further
        lock_unpoisoned(&state.status).state = "running".into();
        let e = said(ask(&state, vec![], &["50"]).await);
        assert_eq!(e.0, StatusCode::CONFLICT);
        assert!(e.1.contains("A solve is running"));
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
        let e = build(
            &Decision::Two(Arc::new(branch)),
            Some(&parse_sizes("50").unwrap()),
            0.0001,
        )
        .err()
        .unwrap();
        assert!(e.contains("more memory"), "{e}");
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
        let _one = crate::multiway_api::MW_TEST_LOCK.lock().await; // (a three-player solve is other work)
        let (state, _) = session_on("Ks8s4d2c", 90.0, 10);
        let busy = |on: bool| lock_unpoisoned(&state.report).running = on;
        busy(true);
        assert_eq!(itself(&state, &["50"]).await.id, 0);
        busy(false);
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
