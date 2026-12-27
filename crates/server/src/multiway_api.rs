//! Three-player postflop API (`/api/mw/*`): build a 3-way spot, solve it on
//! the GPU when it fits (CPU otherwise), browse, save and load. Status and
//! node replies use the heads-up field names, so the Setup & Solve and
//! Browse pages read both kinds of spot the same way. One postflop spot is
//! loaded at a time: building or loading a 3-way spot drops the heads-up
//! session and the other way round (`drop_session`).

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock, Mutex,
    },
    time::Instant,
};

#[cfg(any(feature = "gpu", test))]
use std::time::Duration;

use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use solver::{
    cfr::Algorithm,
    check_plan::CheckPlan,
    multiway::{
        query::{exploit_view, node_view, MwNodeView},
        tree::MwTreeConfig,
        MwSolver, MwSpot, MwSpotConfig, NP,
    },
    query::{ExploitView, PathStep},
    store::Storage,
    tree::{parse_sizes, StreetSizing},
};

use crate::{bad_request, lock_unpoisoned, panic_msg, ApiError, AppState};

/// Largest tree the builder will attempt (nodes).
const MAX_NODES: usize = 150_000_000;
const SAVE_DIR: &str = "saves/3way";

#[derive(Default)]
struct MwState {
    session: Mutex<Option<MwSession>>,
    status: Arc<Mutex<MwStatus>>,
}

struct MwSession {
    solver: Arc<Mutex<MwSolver>>,
    stop: Arc<AtomicBool>,
    /// Set when the session is being replaced: a solve stopped for that
    /// skips its last accuracy check, which nobody would read.
    discard: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

static MW: LazyLock<MwState> = LazyLock::new(MwState::default);

/// Handlers waiting on the solver. The CPU solve holds the solver for a
/// whole iteration and takes it again at once, and std's mutex is not fair,
/// so a Browse request made during a solve would wait until the solve ends.
/// Handlers lock through `handler_lock`; the solve gives way to them between
/// iterations.
static WAITERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn handler_lock(m: &Mutex<MwSolver>) -> std::sync::MutexGuard<'_, MwSolver> {
    WAITERS.fetch_add(1, Ordering::SeqCst);
    let g = lock_unpoisoned(m);
    WAITERS.fetch_sub(1, Ordering::SeqCst);
    g
}

/// Solve side: with the solver unlocked, let waiting handlers take it
/// (bounded, so a handler that never wakes cannot stall the solve).
fn yield_to_waiters() {
    for _ in 0..200 {
        if WAITERS.load(Ordering::SeqCst) == 0 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[derive(Clone, Serialize, Default)]
pub struct MwTreeInfo {
    pub board: String,
    pub nodes: usize,
    pub action_nodes: usize,
    pub entries: u64,
    pub hands: [usize; NP],
    /// Solver memory (MB) as stored (compressed), the heads-up field name.
    pub arena_mb: f64,
    pub arena_mb_f32: f64,
    /// Estimated GPU memory for a fully resident f32 solve (`vram_mb`, the
    /// heads-up field name), and the least the GPU solver can work with
    /// (16-bit arenas, subtrees swept in groups). 0 without CUDA.
    pub vram_mb: f64,
    pub gpu_min_mb: f64,
    /// GPU memory free for a solve (MB) and whether a GPU can be used.
    pub gpu_cap_mb: u64,
    pub gpu_available: bool,
    pub build_secs: f64,
}

#[derive(Clone, Serialize)]
pub struct MwHistoryPoint {
    pub iteration: u32,
    pub exploit_pct: f64,
    pub elapsed_secs: f64,
}

#[derive(Clone, Serialize, Default)]
pub struct MwStatus {
    /// idle | building | ready | running | done | stopped | error
    pub state: String,
    pub iteration: u32,
    pub exploit_pct: f64,
    pub gaps: [f64; NP],
    pub evs: [f64; NP],
    pub elapsed_secs: f64,
    pub iters_per_sec: f64,
    /// True while the current/last solve ran on the GPU, and the memory it
    /// took there (MB).
    pub gpu: bool,
    pub gpu_used_mb: f64,
    /// Why a solve that could have used the GPU is on the CPU.
    pub gpu_note: String,
    pub error: String,
    pub history: Vec<MwHistoryPoint>,
    pub tree: Option<MwTreeInfo>,
    /// The spot as built (or as rebuilt from a save), so the page can fill
    /// the form in.
    pub spot_request: Option<MwSpotRequest>,
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/mw/spot", post(build))
        .route("/api/mw/solve", post(solve))
        .route("/api/mw/stop", post(stop))
        .route("/api/mw/status", get(status))
        .route("/api/mw/node", post(node))
        .route("/api/mw/exploit", post(exploit))
        .route("/api/mw/save", post(save))
        .route("/api/mw/load", post(load))
        .route("/api/mw/saves", get(list_saves))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SizeRow {
    bet: String,
    raise: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MwSpotRequest {
    board: String,
    /// Ranges in postflop action order (first to act first).
    ranges: [String; NP],
    starting_pot: f64,
    stacks: [f64; NP],
    /// Flop, turn and river sizes (rows for streets before the board's are
    /// ignored), shared by all three players.
    sizes: Vec<SizeRow>,
    #[serde(default)]
    rake_pct: f64,
    #[serde(default)]
    rake_cap: f64,
    #[serde(default)]
    max_raises: Option<u8>,
    #[serde(default)]
    allin_threshold: Option<f64>,
    #[serde(default)]
    add_allin: bool,
    /// Tournament payouts: terminals pay ICM prize-equity changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    icm: Option<solver::icm::postflop::PostflopIcm>,
    /// A side game of the table: what each player gains when a given one wins
    /// the pot, in bb (rows: the winner, first to act first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    side_gains: Option<solver::side_game::Gains>,
    /// The players' seat names in action order (labels only; kept in saves).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seats: Option<[String; NP]>,
}

/// One seat name as it is kept: no markup characters, trimmed, capped to 12
/// characters (matches `cleanName` in `web/js/positions.js`).
fn clean_seat_name(name: &str) -> String {
    let stripped: String = name
        .chars()
        .filter(|c| !matches!(c, '<' | '>' | '&' | '"' | '\'' | '`'))
        .collect();
    stripped
        .trim()
        .chars()
        .take(12)
        .collect::<String>()
        .trim()
        .to_string()
}

fn clean_seats(seats: Option<[String; NP]>) -> Option<[String; NP]> {
    seats.map(|s| s.map(|x| clean_seat_name(&x)))
}

/// The request that rebuilds `config` (a loaded save fills the form from it).
fn spot_request_from_config(config: &MwSpotConfig) -> MwSpotRequest {
    let t = &config.tree;
    MwSpotRequest {
        board: config.board.clone(),
        ranges: config.ranges.clone(),
        starting_pot: t.starting_pot,
        stacks: t.stacks,
        sizes: t.sizing[0]
            .iter()
            .map(|x| SizeRow {
                bet: crate::sizes_to_string(&x.bet),
                raise: crate::sizes_to_string(&x.raise),
            })
            .collect(),
        rake_pct: t.rake_pct * 100.0,
        rake_cap: t.rake_cap,
        max_raises: Some(t.max_raises),
        allin_threshold: Some(t.allin_threshold * 100.0),
        add_allin: t.add_allin,
        icm: t.icm.clone(),
        side_gains: t.side_gains.clone(),
        seats: clean_seats(config.seats.clone()),
    }
}

fn spot_config(req: &MwSpotRequest) -> Result<MwSpotConfig, String> {
    if req.starting_pot.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater)
        || req
            .stacks
            .iter()
            .any(|&s| s.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater))
    {
        return Err("pot and stacks must be positive".into());
    }
    if !(0.0..=100.0).contains(&req.rake_pct) {
        return Err("rake % must be between 0 and 100".into());
    }
    let mut streets: [StreetSizing; 3] = Default::default();
    for (i, row) in req.sizes.iter().take(3).enumerate() {
        streets[i] = StreetSizing {
            bet: parse_sizes(&row.bet)?,
            raise: parse_sizes(&row.raise)?,
            donk: Vec::new(),
        };
    }
    let mut t = MwTreeConfig::uniform(req.starting_pot, req.stacks[0], &[], &[]);
    t.stacks = req.stacks;
    t.rake_pct = req.rake_pct / 100.0;
    t.rake_cap = req.rake_cap;
    t.sizing = std::array::from_fn(|_| streets.clone());
    if let Some(m) = req.max_raises {
        t.max_raises = m;
    }
    // left out: the same default as a two-player spot
    let a = req
        .allin_threshold
        .unwrap_or(crate::DEFAULT_ALLIN_THRESHOLD_PCT);
    if !(a > 0.0 && a <= 100.0) {
        return Err("all-in threshold must be in (0, 100]".into());
    }
    t.allin_threshold = a / 100.0;
    t.add_allin = req.add_allin;
    t.icm = req.icm.clone();
    t.side_gains = req.side_gains.clone();
    let seats = clean_seats(req.seats.clone());
    Ok(MwSpotConfig {
        board: req.board.clone(),
        ranges: req.ranges.clone(),
        tree: t,
        seats,
    })
}

fn tree_info(spot: &MwSpot, build_secs: f64) -> MwTreeInfo {
    #[cfg(feature = "gpu")]
    let (gpu_mb, gpu_min_mb) = {
        let (full, _, min) = solver::multiway::gpu::estimate_with_small(spot, Algorithm::Dcfr);
        (full as f64 / 1e6, min as f64 / 1e6)
    };
    #[cfg(not(feature = "gpu"))]
    let (gpu_mb, gpu_min_mb) = (0.0, 0.0);
    let (gpu_cap_mb, gpu_available) = crate::gpu_budget();
    MwTreeInfo {
        board: spot.config.board.clone(),
        nodes: spot.tree.nodes.len(),
        action_nodes: spot.num_action_nodes(),
        entries: spot.tree.data_size.iter().sum(),
        hands: std::array::from_fn(|k| spot.hands[k].len()),
        arena_mb: spot.arena_bytes(Storage::Compressed) as f64 / 1e6,
        arena_mb_f32: spot.arena_bytes(Storage::F32) as f64 / 1e6,
        vram_mb: gpu_mb,
        gpu_min_mb,
        gpu_cap_mb,
        gpu_available,
        build_secs,
    }
}

fn ram_cap_mb() -> f64 {
    if let Some(v) = std::env::var("SOLVER_MEM_MB")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
    {
        return v;
    }
    solver::sysmem::avail_mem_mb()
        .map(|a| a * 0.8)
        .unwrap_or(48_000.0)
}

/// Solver memory (MB) of the loaded 3-way spot, credited back to the RAM
/// cap while its replacement is checked (it is freed before the new arenas
/// are allocated). A manual SOLVER_MEM_MB cap gets no credit.
pub(crate) fn arena_credit_mb() -> f64 {
    if std::env::var("SOLVER_MEM_MB").is_ok() {
        return 0.0;
    }
    0.8 * lock_unpoisoned(&MW.status)
        .tree
        .as_ref()
        .map(|t| t.arena_mb)
        .unwrap_or(0.0)
}

/// Stops and joins the solve worker, if one is running. The session stays.
fn stop_worker(discard: bool) {
    let worker = {
        let mut g = lock_unpoisoned(&MW.session);
        g.as_mut().and_then(|s| {
            if discard {
                s.discard.store(true, Ordering::Relaxed);
            }
            s.stop.store(true, Ordering::Relaxed);
            s.worker.take()
        })
    };
    if let Some(w) = worker {
        let _ = w.join();
    }
}

/// Stops any running 3-way solve and unloads the 3-way spot. Called when a
/// heads-up spot is built or loaded (one postflop spot at a time), and
/// before a new 3-way spot is installed.
pub(crate) fn drop_session() {
    stop_worker(true);
    *lock_unpoisoned(&MW.session) = None;
    *lock_unpoisoned(&MW.status) = MwStatus::default();
}

/// Called from heads-up `build_spot` / `load_solve` to enforce one postflop
/// spot at a time without clobbering parallel multiway unit tests.
pub(crate) fn drop_session_from_hu() {
    #[cfg(test)]
    let _mw = MW_TEST_LOCK.blocking_lock();
    drop_session();
}

#[cfg(test)]
static MW_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// `request` is the spot as the page sent it (echoed back word for word, so
/// the page can tell its form still describes the tree); a loaded save has
/// none and gets one rebuilt from its config. Stops and joins any worker that
/// raced in before installing the replacement (matching HU `install_session`).
fn install(
    solver: MwSolver,
    info: MwTreeInfo,
    state: &str,
    request: Option<MwSpotRequest>,
    exploit_pct_pot: Option<f64>,
) -> MwStatus {
    let spot_request = request.unwrap_or_else(|| spot_request_from_config(&solver.spot.config));
    let iteration = solver.iteration;
    loop {
        let old_worker = {
            let mut guard = lock_unpoisoned(&MW.session);
            let worker = guard.as_mut().and_then(|old| {
                old.discard.store(true, Ordering::Relaxed);
                old.stop.store(true, Ordering::Relaxed);
                old.worker.take()
            });
            match worker {
                Some(handle) => handle,
                None => {
                    *guard = Some(MwSession {
                        solver: Arc::new(Mutex::new(solver)),
                        stop: Arc::new(AtomicBool::new(false)),
                        discard: Arc::new(AtomicBool::new(false)),
                        worker: None,
                    });
                    let mut st = lock_unpoisoned(&MW.status);
                    *st = MwStatus {
                        state: state.into(),
                        iteration,
                        exploit_pct: exploit_pct_pot.unwrap_or(0.0),
                        tree: Some(info),
                        spot_request: Some(spot_request),
                        ..Default::default()
                    };
                    if let Some(e) = exploit_pct_pot {
                        st.history.push(MwHistoryPoint {
                            iteration,
                            exploit_pct: e,
                            elapsed_secs: 0.0,
                        });
                    }
                    return st.clone();
                }
            }
        };
        let _ = old_worker.join();
    }
}

/// Unloads whatever postflop spot is loaded, heads-up or 3-way.
async fn drop_all(app: &Arc<AppState>) -> Result<(), ApiError> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        crate::stop_current(&app, true);
        drop_session();
    })
    .await
    .map_err(|e| bad_request(e.to_string()))
}

async fn build(
    State(app): State<Arc<AppState>>,
    Json(mut req): Json<MwSpotRequest>,
) -> Result<Json<MwTreeInfo>, ApiError> {
    let cfg = spot_config(&req).map_err(bad_request)?;
    req.seats = cfg.seats.clone();
    // Validate, then swap: the new spot is built and sized before the loaded
    // one is touched, so a refused build leaves an unsaved solve intact.
    let (spot, secs) = tokio::task::spawn_blocking(move || -> Result<(MwSpot, f64), String> {
        let t0 = Instant::now();
        let spot = MwSpot::new_with_limit(cfg, Some(MAX_NODES))?;
        Ok((spot, t0.elapsed().as_secs_f64()))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    let info = tree_info(&spot, secs);
    let tree_mb = spot.tree.bytes() as f64 / 1e6;
    let cap = ram_cap_mb() + arena_credit_mb() + crate::old_arena_credit_mb(&app);
    if info.arena_mb + tree_mb > cap {
        return Err(bad_request(format!(
            "this tree needs {:.0} MB of solver memory + {tree_mb:.0} MB of tree, over the RAM cap of {cap:.0} MB; \
             use fewer bet sizes or a later street",
            info.arena_mb
        )));
    }
    drop_all(&app).await?;
    let solver =
        tokio::task::spawn_blocking(move || MwSolver::new(Arc::new(spot), Storage::Compressed))
            .await
            .map_err(|e| bad_request(e.to_string()))?;
    let info_out = info.clone();
    tokio::task::spawn_blocking(move || {
        install(solver, info, "ready", Some(req), None);
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(info_out))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SolveRequest {
    #[serde(default = "default_iters")]
    max_iterations: u32,
    #[serde(default = "default_target")]
    target_exploit_pct: f64,
    /// Measure the accuracy every so many rounds. Left out (the page does),
    /// the solve works out by itself when to look (`CheckPlan`).
    #[serde(default)]
    check_every: Option<u32>,
    /// auto | gpu | cpu
    #[serde(default)]
    engine: Option<String>,
    #[serde(default)]
    algorithm: Option<String>,
}
fn default_iters() -> u32 {
    1000
}
fn default_target() -> f64 {
    0.3
}

/// True while a three-player solve runs.
pub(crate) fn running() -> bool {
    lock_unpoisoned(&MW.status).state == "running"
}

async fn solve(
    State(app): State<Arc<AppState>>,
    Json(req): Json<SolveRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let engine = req.engine.clone().unwrap_or_else(|| "auto".into());
    if !matches!(engine.as_str(), "auto" | "gpu" | "cpu") {
        return Err(bad_request("engine must be auto, gpu or cpu"));
    }
    let algo = req
        .algorithm
        .as_deref()
        .map(Algorithm::parse)
        .transpose()
        .map_err(bad_request)?;
    if !running() {
        // SAVE has the solver until its file is written. That is waited for
        // here and not with the session in hand, which every request needs.
        let solver = session_solver()?;
        let free = tokio::task::spawn_blocking(move || drop(handler_lock(&solver)));
        free.await.map_err(|e| bad_request(e.to_string()))?;
    }
    {
        let mut g = lock_unpoisoned(&MW.session);
        let sess = g
            .as_mut()
            .ok_or_else(|| bad_request("no 3-way spot built yet"))?;
        if lock_unpoisoned(&MW.status).state == "running" {
            return Err((StatusCode::CONFLICT, "already running".into()));
        }
        if let Some(w) = sess.worker.take() {
            let _ = w.join();
        }
        if let Some(a) = algo {
            lock_unpoisoned(&sess.solver).algo = a;
        }
        sess.stop.store(false, Ordering::Relaxed);
        {
            let mut st = lock_unpoisoned(&MW.status);
            st.state = "running".into();
            st.error.clear();
            st.gpu_note.clear();
            st.gpu = false;
            st.gpu_used_mb = 0.0;
            st.history.clear();
        }
        let solver = sess.solver.clone();
        let stop = sess.stop.clone();
        let discard = sess.discard.clone();
        let status = MW.status.clone();
        let app_worker = app.clone();
        sess.worker = Some(std::thread::spawn(move || {
            let st2 = status.clone();
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                app_worker.share.stand_down();
                run(solver, stop, discard, status, req, engine)
            }));
            let mut st = lock_unpoisoned(&st2);
            match r {
                Ok(Ok(final_state)) => st.state = final_state.into(),
                Ok(Err(e)) => {
                    st.state = "error".into();
                    st.error = e;
                }
                Err(p) => {
                    st.state = "error".into();
                    st.error = format!("solver panicked: {}", panic_msg(&*p));
                }
            }
        }));
    }
    let _ = tokio::task::spawn_blocking(move || app.share.stand_down()).await;
    Ok(Json(serde_json::json!({"ok": true})))
}

fn record(status: &Mutex<MwStatus>, pr: &solver::multiway::MwProgress, base_iter: u32, gpu: bool) {
    let mut st = lock_unpoisoned(status);
    st.iteration = pr.iteration;
    st.exploit_pct = pr.exploit_pct_pot;
    st.gaps = pr.gaps;
    st.evs = pr.evs;
    st.elapsed_secs = pr.elapsed_secs;
    st.iters_per_sec = if pr.elapsed_secs > 0.0 {
        (pr.iteration - base_iter) as f64 / pr.elapsed_secs
    } else {
        0.0
    };
    st.gpu = gpu;
    if st
        .history
        .last()
        .is_some_and(|h| h.iteration == pr.iteration)
    {
        st.history.pop();
    }
    st.history.push(MwHistoryPoint {
        iteration: pr.iteration,
        exploit_pct: pr.exploit_pct_pot,
        elapsed_secs: pr.elapsed_secs,
    });
}

/// Give a solve that starts from nothing its quick first pass
/// (`solver::first_pass`) where that saves time. Returns the warm-started
/// solver and its card start without mutating `*solver` yet, so a GPU load
/// failure or discard never leaves a bare `iteration = 20, strat = 0` state
/// in the session. Whatever goes wrong here, the solve just starts from
/// nothing, as it would have without.
#[cfg(feature = "gpu")]
fn first_pass(
    solver: &Mutex<MwSolver>,
    stop: &AtomicBool,
    discard: &AtomicBool,
    status: &Mutex<MwStatus>,
    req: &SolveRequest,
    budget_bytes: Option<u64>,
    started: Instant,
) -> Option<(MwSolver, solver::multiway::gpu::MwGpuReady)> {
    use solver::first_pass::{MwFirstPass, Plan};
    let (plan, mut pass) = {
        let s = lock_unpoisoned(solver);
        let plan = Plan::of_three(&s, req.target_exploit_pct)?;
        (plan, MwFirstPass::new(&s, plan, budget_bytes).ok()?)
    };
    lock_unpoisoned(status).gpu = true;
    let reset_status = || {
        let it = lock_unpoisoned(solver).iteration;
        let mut st = lock_unpoisoned(status);
        st.gpu = false;
        st.iteration = it;
    };
    let mut rounds = 0;
    // STOP: go on with what it knows by now (`run` then plays one round of
    // the real game and measures that)
    while !stop.load(Ordering::Relaxed) {
        match pass.round() {
            Ok(true) => rounds += 1,
            Ok(false) => break,
            Err(_) => {
                reset_status();
                return None;
            }
        }
        let mut st = lock_unpoisoned(status);
        st.iteration = plan.counts_as(rounds);
        st.elapsed_secs = started.elapsed().as_secs_f64();
    }
    if rounds == 0 || discard.load(Ordering::Relaxed) {
        reset_status();
        return None;
    }
    match pass.hand_over() {
        Ok(pair) => Some(pair),
        Err(_) => {
            reset_status();
            None
        }
    }
}

/// How long a stopped solve on the card may go on: for its last accuracy
/// check, or for the round without which it has nothing to show. A card on
/// which either takes longer is given back without.
#[cfg(any(feature = "gpu", test))]
const LAST_WORDS: Duration = Duration::from_secs(10);

/// When a solve on the card has to come to its end.
#[cfg(any(feature = "gpu", test))]
struct LastWords<'a> {
    stop: &'a AtomicBool,
    /// Nobody wants its last words: another spot takes its place.
    discard: &'a AtomicBool,
    /// When STOP was first seen.
    stopped: std::cell::Cell<Option<Instant>>,
}

#[cfg(any(feature = "gpu", test))]
impl LastWords<'_> {
    /// Whether to give up on work that began at `began` and takes `whole`:
    /// after STOP, as soon as it cannot be done in time any more.
    fn too_late(&self, began: Instant, whole: Duration) -> bool {
        if self.discard.load(Ordering::Relaxed) {
            return true;
        }
        if !self.stop.load(Ordering::Relaxed) {
            return false;
        }
        let now = Instant::now();
        let stopped = self.stopped.get().unwrap_or(now);
        self.stopped.set(Some(stopped));
        now.max(began + whole) >= stopped + LAST_WORDS
    }
}

/// Show the round a solve is at between two accuracy checks.
#[cfg(feature = "gpu")]
fn count(status: &Mutex<MwStatus>, iteration: u32, elapsed: f64, base: u32) {
    let mut st = lock_unpoisoned(status);
    st.iteration = iteration;
    st.elapsed_secs = elapsed;
    st.iters_per_sec = (iteration - base) as f64 / elapsed.max(1e-9);
}

/// Solve worker: GPU when allowed and it fits, else CPU. Returns the final
/// state name.
fn run(
    solver: Arc<Mutex<MwSolver>>,
    stop: Arc<AtomicBool>,
    discard: Arc<AtomicBool>,
    status: Arc<Mutex<MwStatus>>,
    req: SolveRequest,
    engine: String,
) -> Result<&'static str, String> {
    #[cfg(feature = "gpu")]
    if engine == "gpu" && !crate::gpu_enabled() {
        return Err(
            "GPU solve unavailable: the graphics card is switched off (SOLVER_GPU=0)".into(),
        );
    }
    #[cfg(feature = "gpu")]
    if engine != "cpu" && crate::gpu_enabled() {
        use solver::multiway::gpu::{MwGpuOptions, MwGpuSolver, SmallNumbers};
        let _card = crate::card::take(&stop, || {});
        let started = Instant::now();
        // only a cap set by hand: without one the solver reads the card
        // itself, for the first pass and again for the solve after it
        let budget_bytes = crate::gpu_manual_mb().map(|mb| mb.saturating_mul(1_000_000));
        let nvrtc = solver::gpu::ensure_nvrtc();
        let headstart = if nvrtc.is_ok() {
            first_pass(
                &solver,
                &stop,
                &discard,
                &status,
                &req,
                budget_bytes,
                started,
            )
        } else {
            None
        };
        let started = headstart.as_ref().map(|_| started);
        let last_words = LastWords {
            stop: &stop,
            discard: &discard,
            stopped: Default::default(),
        };
        // (after STOP in the first pass, its time runs from here on)
        if last_words.too_late(Instant::now(), Duration::ZERO) {
            return Ok("stopped"); // another spot takes its place
        }
        let (mut warm, ready) = match headstart {
            Some((w, r)) => (Some(w), Some(r)),
            None => (None, None),
        };
        let gpu = nvrtc.and_then(|()| {
            // what does not fit otherwise is solved in smaller numbers
            let options = MwGpuOptions {
                budget_bytes,
                small: SmallNumbers::ToFit,
                ..Default::default()
            };
            match &warm {
                Some(w) => MwGpuSolver::from_solver_ready(w, &options, ready),
                None => {
                    let mut s = lock_unpoisoned(&solver);
                    // (the card reads none of the branches this fills)
                    s.ensure_symmetric();
                    MwGpuSolver::from_solver_ready(&s, &options, None)
                }
            }
        });
        match gpu {
            Ok(mut g) => {
                if let Some(w) = warm.take() {
                    *lock_unpoisoned(&solver) = w;
                }
                println!("solving three players: {}", g.describe());
                {
                    let mut st = lock_unpoisoned(&status);
                    st.gpu = true;
                    st.gpu_used_mb = g.device_bytes() as f64 / 1e6;
                }
                let base = g.iteration;
                // the time shown is the user's wait, so a first pass counts
                let start = started.unwrap_or_else(Instant::now);
                let elapsed = || start.elapsed().as_secs_f64();
                // Keeps the browsable copy fresh.
                let mut copies = solver::check_plan::CopyPace::new();
                let mut synced = true;
                let mut measured = true;
                let mut done = false;
                let mut plan =
                    CheckPlan::postflop(base, req.target_exploit_pct).every(base, req.check_every);
                let stopped = || stop.load(Ordering::Relaxed);
                // What an accuracy check takes at least: as much as two rounds.
                // Not known from the first one, which also loads the kernels.
                let mut check = Duration::ZERO;
                while g.iteration < base.saturating_add(req.max_iterations) {
                    // a warm start has no strategy to show before its first round
                    let bare = started.is_some() && g.iteration == base;
                    if stopped() && !bare {
                        break;
                    }
                    let began = Instant::now();
                    let first = || last_words.too_late(began, Duration::ZERO);
                    let quit: &dyn Fn() -> bool = if bare { &first } else { &stopped };
                    let whole = g.iterate_until(quit)?;
                    // (a part of a round changes the strategies too)
                    (measured, synced) = (false, false);
                    if !whole {
                        if bare {
                            // not one round: as if it had never been started
                            let mut s = lock_unpoisoned(&solver);
                            let (spot, storage) = (s.spot.clone(), s.storage);
                            *s = MwSolver::new(spot, storage);
                            count(&status, 0, elapsed(), 0);
                            (measured, synced) = (true, true); // nothing is left of it
                        }
                        break;
                    }
                    count(&status, g.iteration, elapsed(), base);
                    let k = g.iteration - base;
                    if k > 1 {
                        let two = 2 * began.elapsed();
                        check = if k == 2 { two } else { check.min(two) };
                    }
                    if plan.due(g.iteration) || k >= req.max_iterations {
                        let began = Instant::now();
                        let quit = || last_words.too_late(began, check);
                        if let Some(pr) = g.progress_until(elapsed(), Some(&quit))? {
                            measured = true;
                            plan.measured(g.iteration, pr.exploit_pct_pot);
                            record(&status, &pr, base, true);
                            done = pr.exploit_pct_pot <= req.target_exploit_pct;
                        }
                    }
                    if done || k >= req.max_iterations || copies.due() {
                        let s = copies.copied(|| g.to_cpu())?;
                        *lock_unpoisoned(&solver) = s;
                        synced = true;
                    }
                    if done {
                        break;
                    }
                }
                if !discard.load(Ordering::Relaxed) {
                    // (also when the last round was just copied for Browse)
                    if !measured {
                        let began = Instant::now();
                        let quit = || last_words.too_late(began, check);
                        if let Some(pr) = g.progress_until(elapsed(), Some(&quit))? {
                            record(&status, &pr, base, true);
                        }
                    }
                    if !synced {
                        *lock_unpoisoned(&solver) = g.to_cpu()?;
                    }
                }
                return Ok(if done {
                    "done"
                } else if stop.load(Ordering::Relaxed) {
                    "stopped"
                } else {
                    "done"
                });
            }
            Err(e) if engine == "gpu" => {
                let it = lock_unpoisoned(&solver).iteration;
                let mut st = lock_unpoisoned(&status);
                st.gpu = false;
                st.iteration = it;
                return Err(format!("GPU solve unavailable: {e}"));
            }
            Err(e) => {
                // the processor goes on from the first pass, as the card would
                // have (stopped by now: there is no round of it to show)
                if let Some(w) = warm.take().filter(|_| !stop.load(Ordering::Relaxed)) {
                    *lock_unpoisoned(&solver) = w;
                }
                let it = lock_unpoisoned(&solver).iteration;
                let mut st = lock_unpoisoned(&status);
                st.gpu = false;
                st.iteration = it;
                st.gpu_note = format!("on the CPU, the GPU could not take it ({e})");
            }
        }
    }
    #[cfg(not(feature = "gpu"))]
    if engine == "gpu" {
        return Err("this copy of GTOpen cannot use a GPU: set Solve on to Auto or CPU".into());
    }
    let base = lock_unpoisoned(&solver).iteration;
    let start = Instant::now();
    let mut done = false;
    let mut checked = base;
    let mut plan = CheckPlan::postflop(base, req.target_exploit_pct).every(base, req.check_every);
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        yield_to_waiters();
        let mut s = lock_unpoisoned(&solver);
        if s.iteration >= base.saturating_add(req.max_iterations) {
            break;
        }
        s.iterate();
        let k = s.iteration.saturating_sub(base);
        if plan.due(s.iteration) || k >= req.max_iterations {
            let pr = s.progress(start.elapsed().as_secs_f64());
            checked = s.iteration;
            plan.measured(checked, pr.exploit_pct_pot);
            drop(s);
            record(&status, &pr, base, false);
            if pr.exploit_pct_pot <= req.target_exploit_pct {
                done = true;
                break;
            }
        }
    }
    // A stopped solve measures its accuracy once more, so the figure shown
    // belongs to the strategies it leaves (skipped when the spot is being
    // replaced).
    if !discard.load(Ordering::Relaxed) {
        let s = lock_unpoisoned(&solver);
        if s.iteration > checked {
            let pr = s.progress(start.elapsed().as_secs_f64());
            drop(s);
            record(&status, &pr, base, false);
        }
    }
    Ok(if done || !stop.load(Ordering::Relaxed) {
        "done"
    } else {
        "stopped"
    })
}

/// Returns when the solve has ended (after its last accuracy check).
async fn stop() -> Json<serde_json::Value> {
    tokio::task::spawn_blocking(|| stop_worker(false))
        .await
        .ok();
    Json(serde_json::json!({"ok": true}))
}

async fn status() -> Json<MwStatus> {
    let mut st = lock_unpoisoned(&MW.status).clone();
    if st.state.is_empty() {
        st.state = "idle".into();
    }
    Json(st)
}

fn session_solver() -> Result<Arc<Mutex<MwSolver>>, ApiError> {
    lock_unpoisoned(&MW.session)
        .as_ref()
        .map(|s| s.solver.clone())
        .ok_or_else(|| bad_request("no 3-way spot built yet"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeRequest {
    path: Vec<PathStep>,
}

async fn node(Json(req): Json<NodeRequest>) -> Result<Json<MwNodeView>, ApiError> {
    let solver = session_solver()?;
    let v = tokio::task::spawn_blocking(move || {
        let mut s = handler_lock(&solver);
        s.ensure_symmetric();
        node_view(&s, &req.path)
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExploitRequest {
    path: Vec<PathStep>,
    exploiter: usize,
}

async fn exploit(Json(req): Json<ExploitRequest>) -> Result<Json<ExploitView>, ApiError> {
    let solver = session_solver()?;
    let v = tokio::task::spawn_blocking(move || {
        let mut s = handler_lock(&solver);
        s.ensure_symmetric();
        exploit_view(&s, &req.path, req.exploiter)
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    Ok(Json(v))
}

fn save_path(name: &str) -> Result<std::path::PathBuf, String> {
    let clean: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let clean = clean.trim_matches('.').trim().to_string();
    if clean.is_empty() {
        return Err("save name is empty".into());
    }
    crate::named_file(SAVE_DIR, &clean, "gtomw")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NameRequest {
    name: String,
}

async fn save(Json(req): Json<NameRequest>) -> Result<Json<serde_json::Value>, ApiError> {
    if running() {
        return Err((
            StatusCode::CONFLICT,
            "stop the solve before saving (mid-solve saves can checkpoint stale data)".into(),
        ));
    }
    let solver = session_solver()?;
    let path = save_path(&req.name).map_err(bad_request)?;
    let out = path.clone();
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        std::fs::create_dir_all(SAVE_DIR).map_err(|e| bad_request(e.to_string()))?;
        let mut s = handler_lock(&solver);
        let exploit = {
            let st = lock_unpoisoned(&MW.status);
            if st.state == "running" {
                return Err((
                    StatusCode::CONFLICT,
                    "stop the solve before saving (mid-solve saves can checkpoint stale data)"
                        .into(),
                ));
            }
            st.history
                .last()
                .filter(|h| h.iteration == s.iteration)
                .map(|h| h.exploit_pct)
        };
        s.ensure_symmetric();
        let tmp = path.with_extension("tmp");
        let res = (|| -> Result<(), String> {
            let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
            solver::multiway::save::save(&s, exploit, &mut f)?;
            f.sync_all().map_err(|e| e.to_string())?;
            drop(f);
            std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
        })();
        if res.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        res.map_err(bad_request)
    })
    .await
    .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(
        serde_json::json!({"ok": true, "path": out.to_string_lossy()}),
    ))
}

async fn load(
    State(app): State<Arc<AppState>>,
    Json(req): Json<NameRequest>,
) -> Result<Json<MwStatus>, ApiError> {
    let path = save_path(&req.name).map_err(bad_request)?;
    // Vet the file (header, algo, tree node limit, RAM cap, exact payload length)
    // BEFORE dropping the loaded spot so a bad/truncated/oversized save cannot
    // destroy unsaved work.
    let cap = ram_cap_mb() + arena_credit_mb() + crate::old_arena_credit_mb(&app);
    let probe = path.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let f = std::fs::File::open(&probe).map_err(|e| format!("{}: {e}", probe.display()))?;
        let (hdr, spot) = solver::multiway::save::check(&f, Some(MAX_NODES))?;
        if let Some(a) = &hdr.algo {
            Algorithm::parse(a)?;
        }
        let arena_mb = spot.arena_bytes(Storage::Compressed) as f64 / 1e6;
        let tree_mb = spot.tree.bytes() as f64 / 1e6;
        if arena_mb + tree_mb > cap {
            return Err(format!(
                "this save needs {arena_mb:.0} MB of solver memory + {tree_mb:.0} MB of tree, \
                 over the RAM cap of {cap:.0} MB"
            ));
        }
        Ok(())
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    drop_all(&app).await?;
    let (s, hdr, secs) = tokio::task::spawn_blocking(move || {
        let t0 = Instant::now();
        let f = std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let (s, hdr) =
            solver::multiway::save::load_with_limit(f, Storage::Compressed, Some(MAX_NODES))?;
        Ok::<_, String>((s, hdr, t0.elapsed().as_secs_f64()))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    let info = tree_info(&s.spot, secs);
    let st =
        tokio::task::spawn_blocking(move || install(s, info, "done", None, hdr.exploit_pct_pot))
            .await
            .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(st))
}

#[derive(Serialize)]
struct SaveEntry {
    name: String,
    board: String,
    iteration: u32,
    exploit_pct: Option<f64>,
}

async fn list_saves() -> Json<Vec<SaveEntry>> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(SAVE_DIR) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("gtomw") {
                continue;
            }
            let Ok(f) = std::fs::File::open(&p) else {
                continue;
            };
            if let Ok(h) = solver::multiway::save::peek(f) {
                out.push(SaveEntry {
                    name: p
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    board: h.config.board,
                    iteration: h.iteration,
                    exploit_pct: h.exploit_pct_pot,
                });
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Json(out)
}

#[cfg(test)]
mod seat_tests {
    use super::*;

    fn sample_request(seats: Option<[String; NP]>) -> MwSpotRequest {
        MwSpotRequest {
            board: "Ks9d4c".into(),
            ranges: ["AA", "KK", "QQ"].map(String::from),
            starting_pot: 30.0,
            stacks: [45.0, 45.0, 45.0],
            sizes: vec![SizeRow {
                bet: "50".into(),
                raise: "60".into(),
            }],
            rake_pct: 0.0,
            rake_cap: 0.0,
            max_raises: Some(3),
            allin_threshold: Some(67.0),
            add_allin: true,
            icm: None,
            side_gains: None,
            seats,
        }
    }

    #[test]
    fn seat_sanitization_strips_markup_and_caps_length_on_build_and_load() {
        let dirty = [
            "<img src=x onerror=alert(1)>".to_string(),
            "  \"CO\" & 'x' `y`  ".to_string(),
            "a-very-long-seat-name".to_string(),
        ];
        let expected = [
            "img src=x on".to_string(),
            "CO  x y".to_string(),
            "a-very-long-".to_string(),
        ];

        // Build path (`spot_config`)
        let cfg = spot_config(&sample_request(Some(dirty.clone()))).unwrap();
        assert_eq!(cfg.seats, Some(expected.clone()));

        // Load path (`spot_request_from_config`, e.g. crafted `.gtomw` save)
        let raw_cfg = MwSpotConfig {
            board: "Ks9d4c".into(),
            ranges: ["AA", "KK", "QQ"].map(String::from),
            tree: MwTreeConfig::uniform(30.0, 45.0, &[], &[]),
            seats: Some(dirty),
        };
        let loaded = spot_request_from_config(&raw_cfg);
        assert_eq!(loaded.seats, Some(expected));
        for seat in loaded.seats.as_ref().unwrap() {
            assert!(seat.chars().count() <= 12);
            assert!(!seat.contains(['<', '>', '&', '"', '\'', '`']));
        }

        // Trailing space exposed by the 12-char cap is trimmed too
        assert_eq!(clean_seat_name("hello world !"), "hello world");
        assert_eq!(clean_seat_name("<b>BTN</b>"), "bBTN/b");
        assert_eq!(clean_seat_name("<>&\"'`"), "");
        assert_eq!(clean_seat_name("UTG+1"), "UTG+1");
        // Multi-byte UTF-8 caps cleanly by Unicode scalar values (12 chars)
        assert_eq!(clean_seat_name("ИгрокПервыйДваТри"), "ИгрокПервыйД");
        assert_eq!(
            clean_seat_name("プレイヤー名前テスト一二三四"),
            "プレイヤー名前テスト一二"
        );

        // Valid seats and omitted seats pass through unchanged
        let clean = ["BB", "CO", "BTN"].map(String::from);
        let ok_cfg = spot_config(&sample_request(Some(clean.clone()))).unwrap();
        assert_eq!(ok_cfg.seats, Some(clean.clone()));
        assert_eq!(spot_request_from_config(&ok_cfg).seats, Some(clean));

        let none_cfg = spot_config(&sample_request(None)).unwrap();
        assert_eq!(none_cfg.seats, None);
        assert_eq!(spot_request_from_config(&none_cfg).seats, None);
    }
}

#[cfg(test)]
mod last_words_tests {
    use super::*;

    #[test]
    fn a_stopped_solve_starts_nothing_it_cannot_end_in_time() {
        let [stop, discard] = [(); 2].map(|_| AtomicBool::new(false));
        let last_words = LastWords {
            stop: &stop,
            discard: &discard,
            stopped: Default::default(),
        };
        let secs = Duration::from_secs;
        let now = Instant::now();
        assert!(!last_words.too_late(now, secs(3600)));

        stop.store(true, Ordering::Relaxed);
        assert!(!last_words.too_late(now, Duration::ZERO));
        assert!(!last_words.too_late(now, secs(8)));
        assert!(last_words.too_late(now, secs(12)));
        // most of it was done when STOP came
        let before = now.checked_sub(secs(8)).unwrap();
        assert!(!last_words.too_late(before, secs(12)));

        // the time runs from STOP on, however little the next step takes
        last_words.stopped.set(now.checked_sub(secs(11)));
        assert!(last_words.too_late(now, Duration::ZERO));

        stop.store(false, Ordering::Relaxed);
        discard.store(true, Ordering::Relaxed);
        assert!(last_words.too_late(now, Duration::ZERO));
    }
}

#[cfg(test)]
mod load_tests {
    use super::*;
    use solver::{multiway::MwTreeConfig, tree::parse_sizes};

    fn river(iterations: u32) -> MwSolver {
        let spot = MwSpot::new(MwSpotConfig {
            board: "Ks9d4c7h2s".into(),
            ranges: ["AA,KQs,QJs", "KK-JJ,AKs", "QQ-88,AQs"].map(String::from),
            tree: MwTreeConfig::uniform(30.0, 45.0, &parse_sizes("66").unwrap(), &[]),
            seats: None,
        })
        .unwrap();
        let mut s = MwSolver::new(Arc::new(spot), Storage::Compressed);
        s.iteration = iterations;
        s
    }

    /// A save is looked at before the solve that is open goes for it: one that
    /// was cut off takes nobody's work along.
    #[tokio::test]
    async fn a_save_that_was_cut_off_leaves_the_open_solve_alone() {
        let _guard = MW_TEST_LOCK.lock().await;
        let open = river(7);
        let info = tree_info(&open.spot, 0.0);
        install(open, info, "done", None, None);
        let iteration = || {
            let session = lock_unpoisoned(&MW.session);
            let solver = session.as_ref().map(|s| s.solver.clone());
            solver.map(|s| lock_unpoisoned(&s).iteration)
        };
        let mut full = Vec::new();
        solver::multiway::save::save(&river(9), None, &mut full).unwrap();
        let name = format!("unit cut {}", std::process::id());
        let path = save_path(&name).unwrap();
        std::fs::create_dir_all(SAVE_DIR).unwrap();
        let mut seen = Vec::new();
        for left in [full.len() - 1, full.len() / 2, full.len()] {
            std::fs::write(&path, &full[..left]).unwrap();
            let request = Json(NameRequest { name: name.clone() });
            let opened = load(State(Arc::new(AppState::default())), request).await;
            seen.push((opened.is_ok(), iteration()));
        }
        std::fs::remove_file(&path).unwrap();
        assert_eq!(seen, [(false, Some(7)), (false, Some(7)), (true, Some(9))]);
        drop_session();
    }
}

#[cfg(test)]
mod hardening_tests {
    use super::*;

    fn tiny_river_request() -> MwSpotRequest {
        MwSpotRequest {
            board: "Ks9d4c7h2s".into(),
            ranges: ["AA,KK".into(), "QQ,JJ".into(), "TT,99".into()],
            starting_pot: 30.0,
            stacks: [60.0; NP],
            sizes: vec![
                SizeRow {
                    bet: "50".into(),
                    raise: String::new(),
                },
                SizeRow {
                    bet: "50".into(),
                    raise: String::new(),
                },
                SizeRow {
                    bet: "50".into(),
                    raise: String::new(),
                },
            ],
            rake_pct: 0.0,
            rake_cap: 0.0,
            max_raises: Some(1),
            allin_threshold: Some(85.0),
            add_allin: false,
            icm: None,
            side_gains: None,
            seats: None,
        }
    }

    #[test]
    fn save_path_rejects_windows_reserved_and_overlong_names() {
        for bad in [
            "CON",
            "con",
            "PRN",
            "AUX",
            "NUL",
            "COM1",
            "COM9",
            "LPT1",
            "LPT9",
            "CON.test",
            "NUL.gtomw",
            "...",
        ] {
            assert!(save_path(bad).is_err(), "{bad}");
        }
        assert!(save_path(&"x".repeat(crate::MAX_SAVE_NAME_CHARS + 1)).is_err());
        assert!(save_path(&"x".repeat(crate::MAX_SAVE_NAME_CHARS)).is_ok());
        assert!(save_path("COM0").is_ok());
        assert!(save_path("v1.2 spot").is_ok());
    }

    #[tokio::test]
    async fn save_409_unmeasured_exploit_none_corrupt_load_preserves_session_and_stand_down() {
        let _guard = MW_TEST_LOCK.lock().await;
        let app = Arc::new(AppState::default());
        let pid = std::process::id();
        let save_name = format!("pr7_mw_ok_{pid}");
        let trunc_name = format!("pr7_mw_trunc_{pid}");
        let trail_name = format!("pr7_mw_trail_{pid}");
        let cleanup = [
            save_path(&save_name).unwrap(),
            save_path(&trunc_name).unwrap(),
            save_path(&trail_name).unwrap(),
        ];

        let _ = build(State(app.clone()), Json(tiny_river_request()))
            .await
            .unwrap();

        // 1) save() returns 409 Conflict while running.
        lock_unpoisoned(&MW.status).state = "running".into();
        let err = save(Json(NameRequest {
            name: save_name.clone(),
        }))
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
        lock_unpoisoned(&MW.status).state = "stopped".into();

        // 2) solve() rejects an invalid engine BEFORE mutating solver.algo.
        let err = solve(
            State(app.clone()),
            Json(SolveRequest {
                max_iterations: 1,
                target_exploit_pct: 100.0,
                check_every: None,
                engine: Some("bogus".into()),
                algorithm: Some("cfr+".into()),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert_eq!(
            lock_unpoisoned(&session_solver().unwrap()).algo,
            Algorithm::Dcfr
        );

        // 3) save() writes exploit_pct_pot: None when iteration has no matching history point.
        {
            let s = session_solver().unwrap();
            lock_unpoisoned(&s).iteration = 5;
            let mut st = lock_unpoisoned(&MW.status);
            st.iteration = 5;
            st.exploit_pct = 0.0;
            st.history.clear();
        }
        let _ = save(Json(NameRequest {
            name: save_name.clone(),
        }))
        .await
        .unwrap();
        let hdr = solver::multiway::save::peek(std::fs::File::open(&cleanup[0]).unwrap()).unwrap();
        assert_eq!(hdr.iteration, 5);
        assert_eq!(hdr.exploit_pct_pot, None);

        // 4) Truncated and trailing-bytes .gtomw loads fail 400 and preserve the live session.
        let good_bytes = std::fs::read(&cleanup[0]).unwrap();
        std::fs::write(&cleanup[1], &good_bytes[..good_bytes.len() - 4]).unwrap();
        let mut trail_bytes = good_bytes.clone();
        trail_bytes.push(0x42);
        std::fs::write(&cleanup[2], &trail_bytes).unwrap();

        for bad_name in [&trunc_name, &trail_name] {
            let err = load(
                State(app.clone()),
                Json(NameRequest {
                    name: bad_name.clone(),
                }),
            )
            .await
            .err()
            .expect("corrupt save should fail");
            assert_eq!(err.0, StatusCode::BAD_REQUEST, "{bad_name}");
            assert!(
                lock_unpoisoned(&MW.session).is_some(),
                "live session was dropped on bad load {bad_name}"
            );
            assert_eq!(lock_unpoisoned(&MW.status).iteration, 5);
        }

        // 5) multiway_api::solve stands down ShareState without AB-BA deadlock.
        app.share.set_test_on_solver(true);
        let app2 = app.clone();
        let pool = std::thread::spawn(move || {
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(5) {
                if running() && app2.share.is_test_stopped() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            app2.share.set_test_on_solver(false);
        });
        let t0 = Instant::now();
        let _ = solve(
            State(app.clone()),
            Json(SolveRequest {
                max_iterations: 1,
                target_exploit_pct: 100.0,
                check_every: None,
                engine: Some("cpu".into()),
                algorithm: None,
            }),
        )
        .await
        .unwrap();
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "multiway solve deadlocked on stand_down: {:?}",
            t0.elapsed()
        );
        assert!(!app.share.is_test_on_solver());
        pool.join().unwrap();

        drop_session();
        for p in &cleanup {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[cfg(all(test, feature = "gpu"))]
mod first_pass_tests {
    use super::*;
    use solver::{first_pass::Plan, multiway::MwTreeConfig, tree::parse_sizes, warm::WARM_CLOCK};

    /// While it lives, small flops get a first pass too.
    struct EveryFlop(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);
    impl EveryFlop {
        fn new() -> Self {
            static ONE_TEST: Mutex<()> = Mutex::new(());
            let turn = lock_unpoisoned(&ONE_TEST);
            std::env::set_var("SOLVER_FIRST_PASS", "1");
            EveryFlop(turn)
        }
    }
    impl Drop for EveryFlop {
        fn drop(&mut self) {
            std::env::remove_var("SOLVER_FIRST_PASS");
        }
    }

    fn small_flop() -> MwSolver {
        let bets = parse_sizes("66").unwrap();
        let spot = MwSpot::new(MwSpotConfig {
            board: "Ks9d4c".into(),
            ranges: ["AA,KQs,QJs,99,44", "KK-JJ,AKs,JTs,77", "QQ-88,AQs,T9s,KQo"].map(String::from),
            tree: MwTreeConfig::uniform(30.0, 45.0, &bets, &[]),
            seats: None,
        })
        .unwrap();
        MwSolver::new(Arc::new(spot), Storage::Compressed)
    }

    fn request() -> SolveRequest {
        SolveRequest {
            max_iterations: 1000,
            target_exploit_pct: 0.1,
            check_every: None,
            engine: None,
            algorithm: None,
        }
    }

    /// A small flop, solved until the first pass has gone a few rounds and is
    /// then stopped (`discard`: because another spot takes its place).
    fn stopped_early(discard: bool) -> (MwSolver, MwStatus) {
        let _every = EveryFlop::new();
        let solver = small_flop();
        assert!(Plan::of_three(&solver, 0.1).is_some());
        let solver = Arc::new(Mutex::new(solver));
        let status = Arc::new(Mutex::new(MwStatus::default()));
        let [stop, thrown_away] = [(); 2].map(|_| Arc::new(AtomicBool::new(false)));
        let req = request();
        let solve = {
            let (solver, stop) = (solver.clone(), stop.clone());
            let (status, thrown_away) = (status.clone(), thrown_away.clone());
            std::thread::spawn(move || run(solver, stop, thrown_away, status, req, "gpu".into()))
        };
        while lock_unpoisoned(&status).iteration == 0 && !solve.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        thrown_away.store(discard, Ordering::Relaxed);
        stop.store(true, Ordering::Relaxed);
        assert_eq!(solve.join().unwrap(), Ok("stopped"));
        let status = lock_unpoisoned(&status).clone();
        let solver = Arc::into_inner(solver).unwrap().into_inner().unwrap();
        (solver, status)
    }

    #[test]
    fn stop_in_the_first_pass_shows_the_real_accuracy() {
        let (solver, st) = stopped_early(false);
        assert!(st.gpu);
        assert_eq!(
            (st.iteration, solver.iteration),
            (WARM_CLOCK + 1, WARM_CLOCK + 1)
        );
        let real = solver.progress(0.0).exploit_pct_pot;
        let shown = st.exploit_pct;
        assert!((shown - real).abs() < 0.05, "{shown} shown, really {real}");
    }

    /// The card has room for the first pass and not for the real game: the
    /// processor goes on from what was learned, not from nothing.
    #[test]
    fn the_processor_goes_on_from_the_first_pass() {
        let _every = EveryFlop::new();
        let mut room_gb = 1.0;
        let end = loop {
            std::env::set_var("SOLVER_GPU_MEM_GB", format!("{room_gb}"));
            let solver = Arc::new(Mutex::new(small_flop()));
            let status = Arc::new(Mutex::new(MwStatus::default()));
            let [stop, discard] = [(); 2].map(|_| Arc::new(AtomicBool::new(false)));
            let req = SolveRequest {
                max_iterations: 1,
                ..request()
            };
            let end = run(
                solver.clone(),
                stop,
                discard,
                status.clone(),
                req,
                "auto".into(),
            );
            assert_eq!(end, Ok("done"));
            let st = lock_unpoisoned(&status).clone();
            if !st.gpu {
                let rounds = lock_unpoisoned(&solver).iteration;
                break (rounds, st.iteration, st.gpu_note);
            }
            room_gb *= 0.93;
        };
        std::env::remove_var("SOLVER_GPU_MEM_GB");
        assert_eq!(
            (end.0, end.1),
            (WARM_CLOCK + 1, WARM_CLOCK + 1),
            "{}",
            end.2
        );
        assert!(end.2.contains("the GPU could not take it"), "{}", end.2);
    }

    #[test]
    fn a_new_spot_ends_the_first_pass_at_once() {
        let (solver, st) = stopped_early(true);
        assert!(st.history.is_empty() && solver.iteration <= WARM_CLOCK);
    }
}

#[cfg(all(test, feature = "gpu"))]
mod stop_after_a_copy_tests {
    use super::*;
    use solver::{multiway::MwTreeConfig, tree::parse_sizes};

    /// STOP comes right after a round was copied for Browse. Where a round
    /// takes a second and more, every one is.
    #[test]
    fn stop_right_after_a_copy_still_measures_the_accuracy() {
        let bets = parse_sizes("66").unwrap();
        let spot = MwSpot::new(MwSpotConfig {
            board: "Ks9d4c7h2s".into(),
            ranges: ["AA,KQs,QJs,99,44", "KK-JJ,AKs,JTs,77", "QQ-88,AQs,T9s,KQo"].map(String::from),
            tree: MwTreeConfig::uniform(30.0, 45.0, &bets, &[]),
            seats: None,
        })
        .unwrap();
        let solver = MwSolver::new(Arc::new(spot), Storage::Compressed);
        let solver = Arc::new(Mutex::new(solver));
        let status = Arc::new(Mutex::new(MwStatus::default()));
        let [stop, discard] = [(); 2].map(|_| Arc::new(AtomicBool::new(false)));
        let req = SolveRequest {
            max_iterations: 100_000_000,
            target_exploit_pct: 0.0,
            check_every: Some(100_000_000), // none before STOP
            engine: None,
            algorithm: None,
        };
        let solve = {
            let (solver, stop, status) = (solver.clone(), stop.clone(), status.clone());
            std::thread::spawn(move || run(solver, stop, discard, status, req, "gpu".into()))
        };
        let pause = || std::thread::sleep(Duration::from_millis(5));
        let rounds = || lock_unpoisoned(&status).iteration;
        while rounds() == 0 && !solve.is_finished() {
            pause();
        }
        // The copy waits for whoever browses. Once the solve stands still
        // there, STOP is pressed before it can go on.
        let browsing = lock_unpoisoned(&solver);
        let mut last = (rounds(), Instant::now());
        while last.1.elapsed() < Duration::from_secs(3) {
            pause();
            if rounds() != last.0 {
                last = (rounds(), Instant::now());
            }
        }
        stop.store(true, Ordering::Relaxed);
        drop(browsing);
        assert_eq!(solve.join().unwrap(), Ok("stopped"));

        let (solver, st) = (lock_unpoisoned(&solver), lock_unpoisoned(&status));
        assert!(solver.iteration > 0);
        let shown = st.history.last().map(|h| h.iteration);
        assert_eq!(shown, Some(solver.iteration), "the round it is from");
        let real = solver.progress(0.0).exploit_pct_pot;
        let shown = st.exploit_pct;
        assert!((shown - real).abs() < 0.05, "{shown} shown, really {real}");
    }
}
