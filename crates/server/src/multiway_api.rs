//! Three-player postflop API (`/api/mw/*`): build a 3-way spot, solve it on
//! the GPU when it fits (CPU otherwise), browse, save and load. Status and
//! node replies use the heads-up field names, so the Setup & Solve and
//! Browse pages read both kinds of spot the same way. One postflop spot is
//! loaded at a time: building or loading a 3-way spot drops the heads-up
//! session and the other way round (`drop_session`).

use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, LazyLock, Mutex,
    },
    time::{Duration, Instant},
};

use axum::{
    body::Bytes,
    extract::{Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use solver::{
    cfr::Algorithm,
    check_plan::{CheckPlan, POSTFLOP_EVERY},
    multiway::{
        profile::MwLocksView,
        query::{exploit_view, node_view, strategy_view, MwNodeView},
        tree::MwTreeConfig,
        MwSolver, MwSpot, MwSpotConfig, NP,
    },
    query::{ExploitView, LockMode, PathStep, PostflopPotType, PostflopStats},
    store::Storage,
    tree::{parse_sizes, BetSize, StreetSizing},
    without_locks::KeepsPlay,
    LockHistoryView,
};

use crate::practice_three::solve_name;
use crate::{
    bad_request, lock_unpoisoned, panic_msg,
    saves::Save,
    share, time_left,
    without_locks::{self, both, Also, WithoutLocks},
    ApiError, AppState,
};

/// Largest tree the builder will attempt (nodes).
pub(crate) const MAX_NODES: usize = 150_000_000;
const SAVE_DIR: &str = "saves/3way";

#[derive(Default)]
struct MwState {
    /// Serializes worker teardown against session replacement (matching HU
    /// `AppState::ending`) so concurrent STOP and build/load cannot orphan a
    /// worker onto a newer session's status.
    ending: Mutex<()>,
    session: Mutex<Option<MwSession>>,
    status: Arc<Mutex<MwStatus>>,
    next_gen: AtomicU64,
}

struct MwSession {
    gen: u64,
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

pub(crate) fn handler_lock(m: &Mutex<MwSolver>) -> std::sync::MutexGuard<'_, MwSolver> {
    WAITERS.fetch_add(1, Ordering::SeqCst);
    let g = lock_unpoisoned(m);
    WAITERS.fetch_sub(1, Ordering::SeqCst);
    g
}

/// Solve side (and WHY's): with the solver unlocked, let waiting handlers take it
/// (bounded, so a handler that never wakes cannot stall the solve).
pub(crate) fn yield_to_waiters() {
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
    /// Solver memory (MB) as stored, the heads-up field name: compressed until
    /// a solve finds room for full numbers.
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
    /// When it was measured, for the time left.
    #[serde(skip)]
    pub at: Instant,
}

#[derive(Clone, Serialize, Default)]
pub struct MwStatus {
    /// Session generation this status belongs to (not serialized).
    #[serde(skip)]
    session_gen: u64,
    /// Only a session whose sizes were compared has anything to let go
    /// of on a lock edit. Do not keep the server alive from the static MW.
    #[serde(skip)]
    comparing: std::sync::Weak<AppState>,
    /// Zero-lock GPU VRAM baselines (bytes) for O(num_locks) interactive
    /// updates on lock edits without rebuilding GPU layouts under lock.
    #[serde(skip)]
    base_vram_bytes: u64,
    #[serde(skip)]
    base_gpu_min_bytes: u64,
    #[cfg(feature = "card")]
    #[serde(skip)]
    base_storage: Option<Storage>,
    #[cfg(feature = "card")]
    #[serde(skip)]
    base_algo: Option<Algorithm>,
    #[cfg(feature = "card")]
    #[serde(skip)]
    base_iso: bool,
    /// idle | building | ready | running | done | stopped | error
    pub state: String,
    pub iteration: u32,
    /// Monotonic counter of solves started on this spot (matching HU
    /// `StatusInfo::solves`), so Browse clears its stale-solve banner even
    /// after a lock restart or early exit.
    pub solves: u32,
    /// True when locks changed since the last completed solve step.
    pub locks_moved: bool,
    /// STOP or a card that gave up left a round in the middle, and no check has
    /// measured since what that part of it changed.
    #[serde(skip)]
    part_of_round: bool,
    /// Counts the changes of the locks and player models of this spot, so what
    /// was worked out from the solve can be kept until one of them changes
    /// (`answer_state`). Not serialized.
    #[serde(skip)]
    lock_edits: u64,
    pub exploit_pct: f64,
    /// How accurate the strategies Browse reads are while a solve runs (as in
    /// the two-player status): None until this solve has some to show, and
    /// again once the locks change.
    pub shown_pct: Option<f64>,
    pub gaps: [f64; NP],
    pub evs: [f64; NP],
    pub elapsed_secs: f64,
    pub iters_per_sec: f64,
    /// About how many seconds the running solve still takes (`time_left.rs`),
    /// worked out when the status is read. None while nobody can say.
    pub left_secs: Option<f64>,
    #[serde(skip)]
    run: time_left::Run,
    /// True while the current/last solve ran on the GPU, and the memory it
    /// took there (MB).
    pub gpu: bool,
    pub gpu_used_mb: f64,
    /// True where "Solve on" gave it to the CPU: it is not on its way to a GPU.
    pub cpu: bool,
    /// Why a solve that could have used the GPU is on the CPU.
    pub gpu_note: String,
    pub error: String,
    pub history: Vec<MwHistoryPoint>,
    pub tree: Option<MwTreeInfo>,
    /// The spot as built (or as rebuilt from a save), so the page can fill
    /// the form in.
    pub spot_request: Option<MwSpotRequest>,
    /// The play from before the locks, which Browse can show beside this one.
    pub(crate) without_locks: Option<WithoutLocks>,
    /// The accuracy of the solve whose play the first lock changed: that is not
    /// measured again once it is the one without locks.
    #[serde(skip)]
    unlocked_pct: Option<f64>,
}

impl MwStatus {
    /// The accuracy (% of the pot) of the strategies `solver` has, if they are
    /// the ones that were measured last.
    fn measured(&self, solver: &MwSolver) -> Option<f64> {
        let moved = solver.locks_moved();
        self.measured_at(solver.iteration).filter(|_| !moved)
    }

    fn measured_at(&self, iteration: u32) -> Option<f64> {
        let last = self.history.last()?;
        let same = last.iteration == iteration && !self.part_of_round;
        same.then_some(last.exploit_pct)
    }

    /// What was measured says nothing about the strategies there are now.
    fn forget_accuracy(&mut self) {
        self.history.clear();
        self.exploit_pct = 0.0;
        self.shown_pct = None;
        self.gaps = [0.0; NP];
        self.evs = [0.0; NP];
    }
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/mw/spot", post(build))
        .route("/api/mw/solve", post(solve))
        .route("/api/mw/stop", post(stop))
        .route("/api/mw/status", get(status))
        .route("/api/mw/node", post(node))
        .route("/api/mw/exploit", post(exploit))
        .route("/api/mw/lock", post(lock_node))
        .route("/api/mw/unlock", post(unlock_node))
        .route("/api/mw/locks", get(list_locks))
        .route("/api/mw/locks/list", get(list_locks_detail))
        .route("/api/mw/locks/clear", post(clear_locks))
        .route("/api/mw/locks/history", get(lock_history))
        .route("/api/mw/locks/undo", post(lock_undo))
        .route("/api/mw/locks/redo", post(lock_redo))
        .route(
            "/api/mw/profile_locks",
            post(profile_locks).delete(profile_locks_clear),
        )
        .route("/api/mw/save", post(save))
        .route("/api/mw/load", post(load))
        .route("/api/mw/saves", get(list_saves))
        .route("/api/mw/why", post(crate::why_three::why_view))
        .route("/api/mw/why/progress", get(crate::why_three::why_progress))
        .route("/api/mw/practice/deal", post(crate::practice_three::deal))
        .route("/api/mw/practice/act", post(crate::practice_three::act))
        .route("/api/mw/practice/why", post(crate::practice_three::why))
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SizeRow {
    pub(crate) bet: String,
    pub(crate) raise: String,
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
    /// ignored), shared by all three players. Left out when `seat_sizes` is
    /// there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sizes: Option<Vec<SizeRow>>,
    /// The same rows for each player on their own, in action order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seat_sizes: Option<[Vec<SizeRow>; NP]>,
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
pub(crate) fn clean_seat_name(name: &str) -> String {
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

impl MwSpotRequest {
    /// The settings this request left out, as the solver took them. The rest
    /// stays in the words it was sent in.
    fn complete(mut self, tree: &MwTreeConfig) -> Self {
        self.max_raises.get_or_insert(tree.max_raises);
        self.allin_threshold
            .get_or_insert(tree.allin_threshold * 100.0);
        let seats = self.seat_sizes.iter_mut().flatten();
        for rows in self.sizes.iter_mut().chain(seats) {
            rows.resize_with(3, SizeRow::default);
        }
        self
    }
}

/// The request that rebuilds `config` (a loaded save fills the form from it).
fn spot_request_from_config(config: &MwSpotConfig) -> MwSpotRequest {
    let t = &config.tree;
    let rows = |streets: &[StreetSizing; 3]| -> Vec<SizeRow> {
        let row = |x: &StreetSizing| SizeRow {
            bet: crate::sizes_to_string(&x.bet),
            raise: crate::sizes_to_string(&x.raise),
        };
        streets.iter().map(row).collect()
    };
    let shared = t.shared_sizing();
    MwSpotRequest {
        board: config.board.clone(),
        ranges: config.ranges.clone(),
        starting_pot: t.starting_pot,
        stacks: t.stacks,
        sizes: shared.map(rows),
        seat_sizes: shared.is_none().then(|| t.sizing.each_ref().map(rows)),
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

pub(crate) fn shared_sizes(sizes: &[SizeRow]) -> Result<[StreetSizing; 3], String> {
    street_sizes(sizes, "")
}

/// One menu's rows as the tree builder takes them. `whose` starts the error
/// messages (empty for a shared menu).
fn street_sizes(rows: &[SizeRow], whose: &str) -> Result<[StreetSizing; 3], String> {
    let mut streets: [StreetSizing; 3] = Default::default();
    for (i, row) in rows.iter().take(3).enumerate() {
        let street = ["flop", "turn", "river"][i];
        let at = |kind: &str, e: &str| format!("{whose}{street} {kind}: {e}");
        let bet = parse_sizes(&row.bet).map_err(|e| at("bet", &e))?;
        if bet.iter().any(|b| matches!(b, BetSize::PrevMult(_))) {
            return Err(at("bet", "'x' sizes are for raises only"));
        }
        streets[i] = StreetSizing {
            bet,
            raise: parse_sizes(&row.raise).map_err(|e| at("raise", &e))?,
            donk: Vec::new(),
        };
    }
    Ok(streets)
}

/// Each player's menus, from either form of the request.
fn sizing(req: &MwSpotRequest) -> Result<[[StreetSizing; 3]; NP], String> {
    match (&req.sizes, &req.seat_sizes) {
        (Some(rows), None) => {
            let shared = shared_sizes(rows)?;
            Ok(std::array::from_fn(|_| shared.clone()))
        }
        (None, Some(seats)) => {
            let mut out: [[StreetSizing; 3]; NP] = Default::default();
            for (p, rows) in seats.iter().enumerate() {
                let name = req.seats.as_ref().map(|names| clean_seat_name(&names[p]));
                let who = name
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| format!("player {}", p + 1));
                out[p] = street_sizes(rows, &format!("{who} "))?;
            }
            Ok(out)
        }
        (Some(_), Some(_)) => Err("give sizes or seat_sizes, not both".into()),
        (None, None) => Err("bet sizes are missing: give sizes or seat_sizes".into()),
    }
}

pub(crate) fn spot_config(req: &MwSpotRequest) -> Result<MwSpotConfig, String> {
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
    let mut t = MwTreeConfig::uniform(req.starting_pot, req.stacks[0], &[], &[]);
    t.stacks = req.stacks;
    t.rake_pct = req.rake_pct / 100.0;
    t.rake_cap = req.rake_cap;
    t.sizing = sizing(req)?;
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

fn tree_info_for_solver(s: &MwSolver, build_secs: f64) -> MwTreeInfo {
    let mut info = tree_info(&s.spot, build_secs);
    #[cfg(feature = "card")]
    {
        let (full, _, min) = solver::multiway::gpu::estimate_solver_with_small(s);
        info.vram_mb = full as f64 / 1e6;
        info.gpu_min_mb = min as f64 / 1e6;
    }
    info.arena_mb += s.kept_bytes() as f64 / 1e6;
    info
}

/// What a flop report asks of its spot before it starts: everything that does
/// not depend on the flop.
pub(crate) fn check_report_spot(req: &MwSpotRequest) -> Result<(), String> {
    let cfg = spot_config(req)?;
    for (p, text) in cfg.ranges.iter().enumerate() {
        let who = match &cfg.seats {
            Some(seats) if !seats[p].is_empty() => seats[p].clone(),
            _ => format!("player {}", p + 1),
        };
        let range = solver::range::Range::parse(text).map_err(|e| format!("{who} range: {e}"))?;
        if range.weights.iter().all(|w| *w <= 0.0) {
            return Err(format!("{who} range is empty"));
        }
    }
    if let Some(icm) = &cfg.tree.icm {
        let t = &cfg.tree;
        icm.validate_multiway(&t.stacks, t.starting_pot, t.rake_pct)?;
    }
    match &cfg.tree.side_gains {
        Some(_) if cfg.tree.icm.is_some() => Err(solver::side_game::NOT_WITH_ICM.into()),
        Some(gains) => solver::side_game::validate_gains(gains, NP),
        None => Ok(()),
    }
}

/// One flop of a report: the spot on `board`.
pub(crate) fn board_spot(req: &MwSpotRequest, board: &str) -> Result<MwSpot, String> {
    let mut cfg = spot_config(req)?;
    cfg.board = board.to_string();
    MwSpot::new_with_limit(cfg, Some(MAX_NODES))
}

fn tree_info(spot: &MwSpot, build_secs: f64) -> MwTreeInfo {
    #[cfg(feature = "card")]
    let (gpu_mb, gpu_min_mb) = {
        let (full, _, min) = solver::multiway::gpu::estimate_with_small(spot, Algorithm::Dcfr);
        (full as f64 / 1e6, min as f64 / 1e6)
    };
    #[cfg(not(feature = "card"))]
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

/// Whether the memory cap has room for all of this solve in `storage`. In F32 it
/// takes twice what `build` checked, and PCFR+ half as much again.
fn has_room(s: &MwSolver, algo: Algorithm, storage: Storage) -> bool {
    // before the first round the arenas are untouched and take no memory yet
    let held = if s.iteration > 0 { s.arena_bytes() } else { 0 };
    let cap_mb = ram_cap_mb() + crate::credit_mb(held as f64 / 1e6);
    solve_mb(&s.spot, algo, storage) <= cap_mb
}

/// Memory (MB) of a solve of `spot`, its tree included.
fn solve_mb(spot: &MwSpot, algo: Algorithm, storage: Storage) -> f64 {
    solver_mb(spot, algo, storage) + spot.tree.bytes() as f64 / 1e6
}

/// ... and without the tree.
fn solver_mb(spot: &MwSpot, algo: Algorithm, storage: Storage) -> f64 {
    let arenas = spot.arena_bytes(storage) as f64 / 1e6;
    if algo == Algorithm::PcfrPlus {
        1.5 * arenas
    } else {
        arenas
    }
}

/// The open spot now holds its numbers as `s` does: what it takes, and what
/// there will be once it makes room (`arena_credit_mb`).
fn show_memory(s: &MwSolver, status: &Mutex<MwStatus>, sess_gen: u64) {
    let mb = solver_mb(&s.spot, s.algo, s.storage) + s.kept_bytes() as f64 / 1e6;
    with_status_gen(status, sess_gen, |st| {
        if let Some(tree) = &mut st.tree {
            tree.arena_mb = mb;
        }
    });
}

/// A solve is about to write over the averages: see `without_locks::keep`.
fn keep_play(s: &mut MwSolver) -> Option<WithoutLocks> {
    let (pct, said) = {
        let st = lock_unpoisoned(&MW.status);
        (st.unlocked_pct, st.without_locks.clone())
    };
    let held_mb = (s.arena_bytes() + s.spot.tree.bytes()) as f64 / 1e6;
    let to_come_mb = solve_mb(&s.spot, s.algo, s.storage) - held_mb;
    without_locks::keep(s, pct, (held_mb, to_come_mb), said)
}

/// Solver memory (MB) of the loaded 3-way spot, credited back to the RAM
/// cap while its replacement is checked (it is freed before the new arenas
/// are allocated). See `credit_mb`.
pub(crate) fn arena_credit_mb() -> f64 {
    let open = lock_unpoisoned(&MW.status)
        .tree
        .as_ref()
        .map(|t| t.arena_mb)
        .unwrap_or(0.0);
    crate::credit_mb(open)
}

/// Stops and joins the solve worker, if one is running. The session stays.
fn stop_worker(discard: bool) {
    let _ending = lock_unpoisoned(&MW.ending);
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
    let _ending = lock_unpoisoned(&MW.ending);
    // Atomically detach the old session and advance `session_gen` BEFORE
    // joining its worker so no concurrent `solve()` or lock edit can attach
    // to or restart the departing session.
    let worker = {
        let mut g = lock_unpoisoned(&MW.session);
        let old = g.take();
        let gen = MW.next_gen.fetch_add(1, Ordering::Relaxed) + 1;
        *lock_unpoisoned(&MW.status) = MwStatus {
            session_gen: gen,
            ..Default::default()
        };
        old.and_then(|mut s| {
            s.discard.store(true, Ordering::Relaxed);
            s.stop.store(true, Ordering::Relaxed);
            s.worker.take()
        })
    };
    if let Some(w) = worker {
        let _ = w.join();
    }
}

/// HU builds in unrelated tests must not replace the multiway sessions
/// held by a test that is exercising either set of routes.
#[cfg(test)]
pub(crate) static MW_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn lock_sigma_bytes(s: &MwSolver) -> u64 {
    s.locks.values().map(|v| v.len() as u64 * 4).sum()
}

/// `request` is the spot as it was sent. It is echoed back word for word, with
/// the settings it left out filled in, so the page can tell its form still
/// describes the tree. A loaded save has none and gets one rebuilt from its
/// config. `in_file`: it was saved with its play from before the locks.
/// Serializes with `MW.ending` and atomically detaches/joins any previous worker
/// before installing the replacement.
fn install(
    solver: MwSolver,
    info: MwTreeInfo,
    state: &str,
    request: Option<MwSpotRequest>,
    exploit_pct_pot: Option<f64>,
    in_file: bool,
) -> MwStatus {
    let _ending = lock_unpoisoned(&MW.ending);
    let config = &solver.spot.config;
    let spot_request = request.map_or_else(
        || spot_request_from_config(config),
        |request| request.complete(&config.tree),
    );
    let iteration = solver.iteration;
    let locks_moved = solver.locks_moved();
    let exploit = if locks_moved { None } else { exploit_pct_pot };
    let without_locks = without_locks::opened(&solver, in_file);
    let lock_bytes = lock_sigma_bytes(&solver);
    let base_vram_bytes = ((info.vram_mb * 1e6).round() as u64).saturating_sub(lock_bytes);
    let base_gpu_min_bytes = ((info.gpu_min_mb * 1e6).round() as u64).saturating_sub(lock_bytes);
    #[cfg(feature = "card")]
    let (base_storage, base_algo, base_iso) = (
        Some(solver.storage),
        Some(solver.algo),
        solver.use_isomorphism,
    );
    // Atomically detach any old session and invalidate its `session_gen`
    // BEFORE joining its worker outside `MW.session`, matching `drop_session()`.
    let old_worker = {
        let mut guard = lock_unpoisoned(&MW.session);
        let old = guard.take();
        if old.is_some() {
            let dead_gen = MW.next_gen.fetch_add(1, Ordering::Relaxed) + 1;
            *lock_unpoisoned(&MW.status) = MwStatus {
                session_gen: dead_gen,
                ..Default::default()
            };
        }
        old.and_then(|mut s| {
            s.discard.store(true, Ordering::Relaxed);
            s.stop.store(true, Ordering::Relaxed);
            s.worker.take()
        })
    };
    if let Some(handle) = old_worker {
        let _ = handle.join();
    }
    let mut guard = lock_unpoisoned(&MW.session);
    let gen = MW.next_gen.fetch_add(1, Ordering::Relaxed) + 1;
    *guard = Some(MwSession {
        gen,
        solver: Arc::new(Mutex::new(solver)),
        stop: Arc::new(AtomicBool::new(false)),
        discard: Arc::new(AtomicBool::new(false)),
        worker: None,
    });
    let mut st = lock_unpoisoned(&MW.status);
    *st = MwStatus {
        session_gen: gen,
        base_vram_bytes,
        base_gpu_min_bytes,
        #[cfg(feature = "card")]
        base_storage,
        #[cfg(feature = "card")]
        base_algo,
        #[cfg(feature = "card")]
        base_iso,
        state: state.into(),
        iteration,
        solves: 0,
        locks_moved,
        exploit_pct: exploit.unwrap_or(0.0),
        shown_pct: exploit,
        tree: Some(info),
        spot_request: Some(spot_request),
        without_locks,
        ..Default::default()
    };
    if let Some(e) = exploit {
        st.history.push(MwHistoryPoint {
            iteration,
            exploit_pct: e,
            elapsed_secs: 0.0,
            at: Instant::now(),
        });
    }
    st.clone()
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
    let cap = ram_cap_mb()
        + arena_credit_mb()
        + crate::old_arena_credit_mb(&app)
        + crate::multiway4_api::arena_credit_mb();
    if info.arena_mb + tree_mb > cap {
        return Err(bad_request(format!(
            "this tree needs {:.0} MB of solver memory + {tree_mb:.0} MB of tree, over the RAM cap of {cap:.0} MB; \
             use fewer bet sizes or a later street",
            info.arena_mb
        )));
    }
    crate::replace_postflop(app, move |_, old| {
        drop(old);
        let solver = MwSolver::new(Arc::new(spot), Storage::Compressed);
        install(solver, info.clone(), "ready", Some(req), None, false);
        Ok(info)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SolveRequest {
    #[serde(default = "default_iters")]
    pub(crate) max_iterations: u32,
    #[serde(default = "default_target")]
    pub(crate) target_exploit_pct: f64,
    /// Measure the accuracy every so many rounds. Left out (the page does),
    /// the solve works out by itself when to look (`CheckPlan`).
    #[serde(default)]
    pub(crate) check_every: Option<u32>,
    /// auto | gpu | cpu
    #[serde(default)]
    pub(crate) engine: Option<String>,
    #[serde(default)]
    pub(crate) algorithm: Option<String>,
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

/// Names the answer the loaded solver holds: another one once a solve starts
/// or a round is run. None after a lock or a player model changed the play,
/// until that is solved: only a solve takes `locks_moved` back. (The locks
/// themselves are not looked at. A model has one at every decision of its
/// player, a third of the solve's memory.)
pub(crate) fn answer_id(s: &MwSolver) -> Option<(u32, u32)> {
    let solves = lock_unpoisoned(&MW.status).solves;
    (!s.locks_moved()).then_some((solves, s.iteration))
}

/// Names what the loaded spot holds apart from its rounds: other numbers once
/// a solve has started or a lock or a player model has changed.
pub(crate) fn answer_state() -> (u32, u64) {
    let st = lock_unpoisoned(&MW.status);
    (st.solves, st.lock_edits)
}

/// Apply `f` to `status` only if it still belongs to `sess_gen`.
fn with_status_gen(status: &Mutex<MwStatus>, sess_gen: u64, f: impl FnOnce(&mut MwStatus)) {
    let mut st = lock_unpoisoned(status);
    if st.session_gen == sess_gen {
        f(&mut st);
    }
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
    let (solver_for_wait, expected_gen) = session_solver_with_gen()?;
    let mut without_locks = None;
    if !running() {
        // SAVE has the solver until its file is written. That is waited for
        // here and not with the session in hand, which every request needs.
        let kept = move || keep_play(&mut handler_lock(&solver_for_wait));
        without_locks = tokio::task::spawn_blocking(kept)
            .await
            .map_err(|e| bad_request(e.to_string()))?;
    }
    let app_start = app.clone();
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let _ending = lock_unpoisoned(&MW.ending);
        let prev_worker = {
            let mut g = lock_unpoisoned(&MW.session);
            let sess = g.as_mut().ok_or_else(|| {
                (
                    StatusCode::CONFLICT,
                    "the 3-way spot was replaced before solve could start".into(),
                )
            })?;
            if sess.gen != expected_gen {
                return Err((
                    StatusCode::CONFLICT,
                    "the 3-way spot was replaced before solve could start".into(),
                ));
            }
            if lock_unpoisoned(&MW.status).state == "running" {
                return Err((StatusCode::CONFLICT, "already running".into()));
            }
            sess.worker.take()
        };
        if let Some(w) = prev_worker {
            let _ = w.join();
        }
        let mut g = lock_unpoisoned(&MW.session);
        let sess = g.as_mut().ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                "the 3-way spot was replaced before solve could start".into(),
            )
        })?;
        if sess.gen != expected_gen {
            return Err((
                StatusCode::CONFLICT,
                "the 3-way spot was replaced before solve could start".into(),
            ));
        }
        if lock_unpoisoned(&MW.status).state == "running" {
            return Err((StatusCode::CONFLICT, "already running".into()));
        }
        {
            let mut solver = lock_unpoisoned(&sess.solver);
            let algo = algo.unwrap_or(solver.algo);
            // `build` has not counted what PCFR+ takes on top
            let more = algo == Algorithm::PcfrPlus && solver.preds.is_none();
            if more && !has_room(&solver, algo, solver.storage) {
                return Err(bad_request(
                    "PCFR+ needs half as much memory again, more than this computer has free: \
                     use DCFR, or fewer bet sizes",
                ));
            }
            solver.algo = algo;
        }
        sess.stop.store(false, Ordering::Relaxed);
        app_start.resize.forget();
        let sess_gen = sess.gen;
        {
            let mut st = lock_unpoisoned(&MW.status);
            st.state = "running".into();
            st.solves = st.solves.saturating_add(1);
            st.error.clear();
            st.gpu_note.clear();
            st.gpu = false;
            st.gpu_used_mb = 0.0;
            st.cpu = engine == "cpu";
            st.iters_per_sec = 0.0;
            st.without_locks = without_locks;
            // SOLVE once more goes on from the answer that is there, and Browse
            // reads that until there is something newer
            let goes_on = st.iteration > 0 && !st.locks_moved;
            st.shown_pct = (goes_on && st.exploit_pct > 0.0).then_some(st.exploit_pct);
            // the round that accuracy is from stays with it: STOP may come
            // before there is another one
            let last = st.history.pop().filter(|_| goes_on);
            st.history.clear();
            st.history.extend(last);
            let every = req.check_every.unwrap_or(POSTFLOP_EVERY);
            let target = req.target_exploit_pct;
            st.run = time_left::Run::new(target, req.max_iterations, every, &sess.stop);
            if goes_on {
                // (that one says nothing about the time this solve takes)
                let round = st.iteration;
                st.run.new_pace(round);
            }
        }
        let solver = sess.solver.clone();
        let stop = sess.stop.clone();
        let discard = sess.discard.clone();
        let status = MW.status.clone();
        let app_worker = app_start;
        sess.worker = Some(std::thread::spawn(move || {
            let st2 = status.clone();
            let solver_after = solver.clone();
            let discard_after = discard.clone();
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                share::make_way(&app_worker);
                run(solver, stop, discard, status, sess_gen, req, engine)
            }));
            // If storage/algo/isomorphism changed during solve, refresh the
            // cached zero-lock GPU VRAM baseline outside the status mutex.
            #[cfg(feature = "card")]
            if !discard_after.load(Ordering::Relaxed) {
                let need_refresh = {
                    let s = lock_unpoisoned(&solver_after);
                    let st = lock_unpoisoned(&st2);
                    st.session_gen == sess_gen
                        && (st.base_storage != Some(s.storage)
                            || st.base_algo != Some(s.algo)
                            || st.base_iso != s.use_isomorphism)
                };
                if need_refresh {
                    let s = lock_unpoisoned(&solver_after);
                    let (full, _, min) = solver::multiway::gpu::estimate_solver_with_small(&s);
                    let lb = lock_sigma_bytes(&s);
                    let (storage, algo, iso) = (s.storage, s.algo, s.use_isomorphism);
                    drop(s);
                    with_status_gen(&st2, sess_gen, |st| {
                        st.base_vram_bytes = full.saturating_sub(lb);
                        st.base_gpu_min_bytes = min.saturating_sub(lb);
                        st.base_storage = Some(storage);
                        st.base_algo = Some(algo);
                        st.base_iso = iso;
                        if let Some(tree) = st.tree.as_mut() {
                            tree.vram_mb = full as f64 / 1e6;
                            tree.gpu_min_mb = min as f64 / 1e6;
                        }
                    });
                }
            }
            #[cfg(not(feature = "card"))]
            let _ = (&solver_after, &discard_after);
            let mut st = lock_unpoisoned(&st2);
            if st.session_gen != sess_gen {
                return;
            }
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
        Ok(())
    })
    .await
    .map_err(|e| bad_request(e.to_string()))??;
    let _ = tokio::task::spawn_blocking(move || share::make_way(&app)).await;
    Ok(Json(serde_json::json!({"ok": true})))
}

fn record(
    status: &Mutex<MwStatus>,
    sess_gen: u64,
    pr: &solver::multiway::MwProgress,
    base_iter: u32,
    gpu: bool,
) {
    with_status_gen(status, sess_gen, |st| {
        st.iteration = pr.iteration;
        st.part_of_round = false;
        st.exploit_pct = pr.exploit_pct_pot;
        st.gaps = pr.gaps;
        st.evs = pr.evs;
        st.elapsed_secs = pr.elapsed_secs;
        st.iters_per_sec = if pr.elapsed_secs > 0.0 {
            pr.iteration.saturating_sub(base_iter) as f64 / pr.elapsed_secs
        } else {
            0.0
        };
        st.gpu = gpu;
        if !gpu {
            // the processor solves on the very copy Browse reads
            st.shown_pct = Some(pr.exploit_pct_pot);
        }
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
            at: Instant::now(),
        });
    });
}

/// Give a solve that starts from nothing its quick first pass
/// (`solver::first_pass`) where that saves time. Returns the warm-started
/// solver and its card start without mutating `*solver` yet, so a GPU load
/// failure or discard never leaves a bare `iteration = 20, strat = 0` state
/// in the session. Whatever goes wrong here, the solve just starts from
/// nothing, as it would have without.
#[cfg(feature = "card")]
fn first_pass(
    solver: &Mutex<MwSolver>,
    stop: &AtomicBool,
    discard: &AtomicBool,
    status: &Mutex<MwStatus>,
    sess_gen: u64,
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
    with_status_gen(status, sess_gen, |st| st.gpu = true);
    let reset_status = || {
        let it = lock_unpoisoned(solver).iteration;
        with_status_gen(status, sess_gen, |st| {
            st.gpu = false;
            st.iteration = it;
        });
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
        with_status_gen(status, sess_gen, |st| {
            st.iteration = plan.counts_as(rounds);
            st.elapsed_secs = started.elapsed().as_secs_f64();
        });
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

/// How long a stopped solve may go on: for its last accuracy check, or for the
/// round without which it has nothing to show. Where either takes longer it
/// ends without.
const LAST_WORDS: Duration = Duration::from_secs(10);

/// When a stopped solve has to come to its end.
pub(crate) struct LastWords<'a> {
    pub(crate) stop: &'a AtomicBool,
    /// Nobody wants its last words: another spot takes its place.
    pub(crate) discard: &'a AtomicBool,
    /// When STOP was first seen.
    pub(crate) stopped: Mutex<Option<Instant>>,
}

impl LastWords<'_> {
    /// Whether to give up on work that began at `began` and takes `whole`:
    /// after STOP, as soon as it cannot be done in time any more.
    pub(crate) fn too_late(&self, began: Instant, whole: Duration) -> bool {
        if self.discard.load(Ordering::Relaxed) {
            return true;
        }
        if !self.stop.load(Ordering::Relaxed) {
            return false;
        }
        let now = Instant::now();
        let stopped = *lock_unpoisoned(&self.stopped).get_or_insert(now);
        now.max(began + whole) >= stopped + LAST_WORDS
    }
}

/// Show the round a solve is at between two accuracy checks.
fn count(status: &Mutex<MwStatus>, sess_gen: u64, iteration: u32, elapsed: f64, base: u32) {
    with_status_gen(status, sess_gen, |st| {
        st.iteration = iteration;
        st.elapsed_secs = elapsed;
        st.iters_per_sec = (iteration - base) as f64 / elapsed.max(1e-9);
    });
}

/// The card gave up in the middle of a solve that began at round `base`. `solver`
/// holds what there is of it: the last copy, maybe with parts of a later round.
/// Only what was measured before that round still counts, and `req` is left with
/// the rounds after it. Returns the round.
#[cfg(any(feature = "card", test))]
fn gave_up(
    solver: &Mutex<MwSolver>,
    status: &Mutex<MwStatus>,
    sess_gen: u64,
    req: &mut SolveRequest,
    base: u32,
) -> u32 {
    let (round, locks_moved) = {
        let s = lock_unpoisoned(solver);
        (s.iteration, s.locks_moved())
    };
    with_status_gen(status, sess_gen, |st| {
        (st.gpu, st.gpu_used_mb) = (false, 0.0);
        (st.iteration, st.locks_moved) = (round, locks_moved);
        st.history.retain(|h| h.iteration < round);
        st.shown_pct = st.history.last().map(|h| h.exploit_pct);
        st.exploit_pct = st.shown_pct.unwrap_or(0.0);
        // (without a round there is nothing to measure)
        st.part_of_round = round > 0;
        st.run.new_pace(base);
    });
    let last = base.saturating_add(req.max_iterations);
    req.max_iterations = last.saturating_sub(round);
    round
}

/// Browse reads the strategies just copied off the card: they are as good as
/// the last accuracy check found.
#[cfg(feature = "card")]
fn shown(status: &Mutex<MwStatus>, sess_gen: u64) {
    with_status_gen(status, sess_gen, |st| {
        st.shown_pct = st.history.last().map(|h| h.exploit_pct);
    });
}

/// Copy the card's strategies into the solver that Browse and SAVE read, which
/// wait for it.
#[cfg(feature = "card")]
fn copy_back(
    g: &solver::multiway::gpu::MwGpuSolver,
    solver: &Mutex<MwSolver>,
    status: &Mutex<MwStatus>,
    sess_gen: u64,
) -> Result<(), String> {
    let mut s = lock_unpoisoned(solver);
    let copied = g.sync_to_cpu(&mut s);
    show_memory(&s, status, sess_gen);
    copied
}

/// Solve worker: GPU when allowed and it fits, else CPU. Returns the final
/// state name. A solve that the card gives up on the way is the CPU's from there.
fn run(
    solver: Arc<Mutex<MwSolver>>,
    stop: Arc<AtomicBool>,
    discard: Arc<AtomicBool>,
    status: Arc<Mutex<MwStatus>>,
    sess_gen: u64,
    req: SolveRequest,
    engine: String,
) -> Result<&'static str, String> {
    let last_words = LastWords {
        stop: &stop,
        discard: &discard,
        stopped: Default::default(),
    };
    #[cfg_attr(not(feature = "card"), allow(unused_mut))]
    let (mut from_first_pass, mut req) = (false, req);
    #[cfg(feature = "card")]
    if engine == "gpu" && !crate::gpu_enabled() {
        return Err(
            "GPU solve unavailable: the graphics card is switched off (SOLVER_GPU=0)".into(),
        );
    }
    #[cfg(feature = "card")]
    if engine != "cpu" && crate::gpu_enabled() {
        use solver::multiway::gpu::{MwGpuOptions, MwGpuSolver, SmallNumbers};
        let _card = crate::card::take(&stop, || {});
        let started = Instant::now();
        // only a cap set by hand: without one the solver reads the card
        // itself, for the first pass and again for the solve after it
        let budget_bytes = crate::gpu_manual_mb().map(|mb| mb.saturating_mul(1_000_000));
        // The answer comes back in the card's numbers: full ones only where this
        // computer has room for them.
        let storage = {
            let s = lock_unpoisoned(&solver);
            (!has_room(&s, s.algo, Storage::F32)).then_some(Storage::Compressed)
        };
        // (an AMD card that is not used is asked first: nothing is planned for it)
        let cuda = solver::gpu::ensure_cuda()
            .and_then(|()| solver::device::refused_three().map_or(Ok(()), Err));
        let headstart = if cuda.is_ok() && req.max_iterations > 0 {
            first_pass(
                &solver,
                &stop,
                &discard,
                &status,
                sess_gen,
                &req,
                budget_bytes,
                started,
            )
        } else {
            None
        };
        let started = headstart.as_ref().map(|_| started);
        // (after STOP in the first pass, its time runs from here on)
        if last_words.too_late(Instant::now(), Duration::ZERO) {
            return Ok("stopped"); // another spot takes its place
        }
        let (mut warm, ready) = match headstart {
            Some((w, r)) => (Some(w), Some(r)),
            None => (None, None),
        };
        let gpu = cuda.and_then(|()| {
            // what does not fit otherwise is solved in smaller numbers
            let options = MwGpuOptions {
                storage,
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
        let locks_moved = lock_unpoisoned(&solver).locks_moved();
        match gpu {
            Ok(mut g) => {
                let mut base = g.iteration;
                let mut on_card = || -> Result<&'static str, String> {
                    if let Some(w) = warm.take() {
                        let mut s = lock_unpoisoned(&solver);
                        s.adopt_from_gpu(w)?;
                        // Keep `locks_moved` intact until the first real-game round
                        // finishes (prevents warm-start interruption from clearing it).
                        if locks_moved {
                            s.mark_locks_moved();
                        }
                    }
                    println!("solving three players: {}", g.describe());
                    with_status_gen(&status, sess_gen, |st| {
                        st.gpu = true;
                        st.gpu_used_mb = g.device_bytes() as f64 / 1e6;
                    });
                    // the time shown is the user's wait, so a first pass counts
                    let start = started.unwrap_or_else(Instant::now);
                    let elapsed = || start.elapsed().as_secs_f64();
                    // Keeps the browsable copy fresh.
                    let mut copies = solver::check_plan::CopyPace::new();
                    let mut synced = true;
                    let mut measured = true;
                    let mut done = false;
                    let stopped = || stop.load(Ordering::Relaxed);
                    // What an accuracy check takes at least: as much as two rounds.
                    // Not known from the first one, which also loads the kernels.
                    let mut check = Duration::ZERO;
                    // After a lock edit on a solved spot, check whether the
                    // current strategies still meet the target; if not, scale
                    // the averages and rewind the DCFR clock to WARM_CLOCK.
                    // Skip when `started.is_some()` (fresh unlocked first_pass warm
                    // start needs its mandatory first real-game round).
                    if locks_moved && started.is_none() {
                        if g.iteration > solver::warm::WARM_CLOCK {
                            let began = Instant::now();
                            let quit = || last_words.too_late(began, check);
                            match g.progress_until(elapsed(), Some(&quit))? {
                                Some(pr) if pr.exploit_pct_pot <= req.target_exploit_pct => {
                                    g.accept_locks();
                                    // Sync measured GPU state (e.g. if quantized
                                    // on upload) so Browse and Save match `pr`.
                                    copy_back(&g, &solver, &status, sess_gen)?;
                                    record(&status, sess_gen, &pr, base, true);
                                    shown(&status, sess_gen);
                                    with_status_gen(&status, sess_gen, |st| st.locks_moved = false);
                                    return Ok("done");
                                }
                                Some(pr) => {
                                    // Do not rewind the clock if STOP already arrived
                                    // or zero iterations were requested: sync the
                                    // measured GPU state to CPU so Browse/Save match
                                    // `pr`, while keeping `locks_moved = true`.
                                    if stopped() || req.max_iterations == 0 {
                                        if !discard.load(Ordering::Relaxed) {
                                            copy_back(&g, &solver, &status, sess_gen)?;
                                            record(&status, sess_gen, &pr, base, true);
                                            shown(&status, sess_gen);
                                        }
                                        return Ok(if stopped() { "stopped" } else { "done" });
                                    }
                                    let old_it = g.iteration;
                                    if g.restart_after_locks(old_it)? {
                                        base = g.iteration;
                                        lock_unpoisoned(&solver).restart_after_locks(old_it);
                                        // Keep `locks_moved = true` until the first
                                        // adapted round completes in the loop below.
                                        with_status_gen(&status, sess_gen, |st| {
                                            st.iteration = g.iteration;
                                            st.forget_accuracy();
                                        });
                                        measured = false;
                                    }
                                }
                                None => return Ok("stopped"),
                            }
                        } else if stopped() || req.max_iterations == 0 {
                            // Do not clear `locks_moved` when no iteration will run.
                            return Ok(if stopped() { "stopped" } else { "done" });
                        }
                    }
                    let mut plan = CheckPlan::postflop(base, req.target_exploit_pct)
                        .every(base, req.check_every);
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
                            if bare || g.iteration == 0 {
                                // Not one whole round completed (either from a
                                // warm start or from iteration 0): leave clean
                                // zero arenas instead of partially written round-0
                                // device data, and preserve `locks_moved` if set.
                                let mut s = lock_unpoisoned(&solver);
                                s.reset_arenas();
                                if locks_moved {
                                    s.mark_locks_moved();
                                }
                                drop(s);
                                count(&status, sess_gen, 0, elapsed(), 0);
                                (measured, synced) = (true, true);
                            }
                            with_status_gen(&status, sess_gen, |st| st.part_of_round = !measured);
                            break;
                        }
                        count(&status, sess_gen, g.iteration, elapsed(), base);
                        with_status_gen(&status, sess_gen, |st| st.locks_moved = false);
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
                                copies.measured(pr.exploit_pct_pot);
                                record(&status, sess_gen, &pr, base, true);
                                done = pr.exploit_pct_pot <= req.target_exploit_pct;
                            }
                        }
                        if done || k >= req.max_iterations || copies.due_to_read() {
                            copies.copied(|| copy_back(&g, &solver, &status, sess_gen))?;
                            shown(&status, sess_gen);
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
                                record(&status, sess_gen, &pr, base, true);
                            }
                        }
                        if !synced {
                            copy_back(&g, &solver, &status, sess_gen)?;
                        }
                        shown(&status, sess_gen);
                    }
                    Ok(if done {
                        "done"
                    } else if stop.load(Ordering::Relaxed) {
                        "stopped"
                    } else {
                        "done"
                    })
                };
                let why = match on_card() {
                    Ok(end) => return Ok(end),
                    Err(why) => why,
                };
                // As with two players: one more copy, so that no round is lost,
                // and the last one counts where the card cannot give that.
                let _ = copy_back(&g, &solver, &status, sess_gen);
                let round = gave_up(&solver, &status, sess_gen, &mut req, base);
                if engine == "gpu" {
                    return Err(format!("GPU solve unavailable: {why}"));
                }
                println!(
                    "gpu solve unavailable ({why}); falling back to CPU \
                     (resuming from iteration {round})"
                );
                with_status_gen(&status, sess_gen, |st| {
                    st.gpu_note = format!("GPU unavailable: {why} — running on CPU");
                });
                from_first_pass = started.is_some() && round == base;
            }
            Err(e) if engine == "gpu" => {
                let it = lock_unpoisoned(&solver).iteration;
                with_status_gen(&status, sess_gen, |st| {
                    st.gpu = false;
                    st.iteration = it;
                });
                return Err(format!("GPU solve unavailable: {e}"));
            }
            Err(e) => {
                // the processor goes on from the first pass, as the card would
                // have (stopped by now: there is no round of it to show)
                if let Some(w) = warm.take().filter(|_| !stop.load(Ordering::Relaxed)) {
                    lock_unpoisoned(&solver).adopt_from_gpu(w)?;
                    from_first_pass = true;
                }
                let it = lock_unpoisoned(&solver).iteration;
                with_status_gen(&status, sess_gen, |st| {
                    st.gpu = false;
                    st.iteration = it;
                    st.run.new_pace(it);
                    st.gpu_note = format!("on the CPU, the GPU could not take it ({e})");
                });
            }
        }
    }
    #[cfg(not(feature = "card"))]
    if engine == "gpu" {
        return Err("this copy of GTOpen cannot use a GPU: set Solve on to Auto or CPU".into());
    }
    Ok(on_cpu(
        &solver,
        &last_words,
        &status,
        sess_gen,
        &req,
        from_first_pass,
    ))
}

/// The solve on the processor. `bare`: it goes on from a first pass and has no
/// strategy to show before its first round. Returns the final state name.
fn on_cpu(
    solver: &Mutex<MwSolver>,
    last_words: &LastWords,
    status: &Mutex<MwStatus>,
    sess_gen: u64,
    req: &SolveRequest,
    mut bare: bool,
) -> &'static str {
    let stopped = || last_words.stop.load(Ordering::Relaxed);
    let ending = || if stopped() { "stopped" } else { "done" };
    let start = Instant::now();
    let elapsed = || start.elapsed().as_secs_f64();
    // How long the last accuracy check took. Before the first one, two rounds
    // and a half: on a flop a check takes at least as long, and one that is
    // begun after STOP and cannot be done in time is waited for in vain.
    let mut check = Duration::ZERO;
    let mut checked = false;
    // Whether the accuracy on show is that of the strategies there are.
    let mut measured = !lock_unpoisoned(status).part_of_round;
    let base = {
        let mut s = lock_unpoisoned(solver);
        // As fast as 16 bits here, and a player model put on later is only
        // right with full numbers: it goes by what a hand hardly ever does.
        if has_room(&s, s.algo, Storage::F32) {
            s.keep_in(Storage::F32);
        }
        show_memory(&s, status, sess_gen);
        let cur = s.iteration;
        if s.locks_moved() {
            if cur > solver::warm::WARM_CLOCK {
                let began = Instant::now();
                let quit = || last_words.too_late(began, check);
                let Some(pr) = s.progress_until(elapsed(), &quit) else {
                    return "stopped";
                };
                (check, checked) = (began.elapsed(), true);
                if pr.exploit_pct_pot <= req.target_exploit_pct {
                    s.accept_locks();
                    drop(s);
                    record(status, sess_gen, &pr, cur, false);
                    with_status_gen(status, sess_gen, |st| st.locks_moved = false);
                    return "done";
                }
                if stopped() || req.max_iterations == 0 {
                    drop(s);
                    record(status, sess_gen, &pr, cur, false);
                    return ending();
                }
                let restarted = s.restart_after_locks(cur);
                let new_it = s.iteration;
                drop(s);
                measured = !restarted;
                with_status_gen(status, sess_gen, |st| {
                    st.iteration = new_it;
                    if restarted {
                        st.forget_accuracy();
                    }
                });
                new_it
            } else if stopped() || req.max_iterations == 0 {
                // Keep `locks_moved = true` when zero iterations will execute.
                return ending();
            } else {
                cur
            }
        } else {
            cur
        }
    };
    let mut done = false;
    let mut plan = CheckPlan::postflop(base, req.target_exploit_pct).every(base, req.check_every);
    while (bare || !stopped()) && !last_words.discard.load(Ordering::Relaxed) {
        yield_to_waiters();
        let mut s = lock_unpoisoned(solver);
        if s.iteration >= base.saturating_add(req.max_iterations) {
            break;
        }
        let began = Instant::now();
        let first = || last_words.too_late(began, Duration::ZERO);
        let whole = s.iterate_until(if bare { &first } else { &stopped });
        // (a round that was left would have taken longer still)
        let guess = began.elapsed() * 5 / 2;
        if !checked && (whole || guess > check) {
            check = guess;
        }
        if !whole {
            if bare {
                // not one round: as if it had never been started
                s.reset_arenas();
            }
            // (a part of a round changes the strategies too)
            measured = s.iteration == 0;
            let from = base.min(s.iteration);
            count(status, sess_gen, s.iteration, elapsed(), from);
            with_status_gen(status, sess_gen, |st| st.part_of_round = !measured);
            break;
        }
        (bare, measured) = (false, false);
        count(status, sess_gen, s.iteration, elapsed(), base);
        with_status_gen(status, sess_gen, |st| st.locks_moved = false);
        let k = s.iteration.saturating_sub(base);
        if plan.due(s.iteration) || k >= req.max_iterations {
            let began = Instant::now();
            let quit = || last_words.too_late(began, check);
            let Some(pr) = s.progress_until(elapsed(), &quit) else {
                break;
            };
            (check, checked, measured) = (began.elapsed(), true, true);
            plan.measured(s.iteration, pr.exploit_pct_pot);
            drop(s);
            record(status, sess_gen, &pr, base, false);
            if pr.exploit_pct_pot <= req.target_exploit_pct {
                done = true;
                break;
            }
        }
    }
    // A stopped solve measures its accuracy once more, so the figure shown
    // belongs to the strategies it leaves (skipped when the spot is being
    // replaced, and where it would take too long).
    if !measured && !last_words.discard.load(Ordering::Relaxed) {
        let began = Instant::now();
        let quit = || last_words.too_late(began, check);
        let pr = lock_unpoisoned(solver).progress_until(elapsed(), &quit);
        if let Some(pr) = pr {
            record(status, sess_gen, &pr, base, false);
        }
    }
    if done {
        "done"
    } else {
        ending()
    }
}

/// Returns when the solve has ended (after its last accuracy check, where
/// there is time for one).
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
    if st.state == "running" {
        st.left_secs = time_left(&st.run, st.iteration, &st.history);
    }
    Json(st)
}

/// About how many seconds a solve that has played `round` rounds still takes.
pub(crate) fn time_left(
    run: &time_left::Run,
    round: u32,
    history: &[MwHistoryPoint],
) -> Option<f64> {
    let checks = history.iter().map(|h| (h.iteration, h.exploit_pct, h.at));
    run.left(round, None, checks)
}

pub(crate) fn session_solver() -> Result<Arc<Mutex<MwSolver>>, ApiError> {
    lock_unpoisoned(&MW.session)
        .as_ref()
        .map(|s| s.solver.clone())
        .ok_or_else(|| bad_request("no 3-way spot built yet"))
}

/// The open solve and its number, which no other one ever has.
pub(crate) fn session_solver_with_gen() -> Result<(Arc<Mutex<MwSolver>>, u64), ApiError> {
    lock_unpoisoned(&MW.session)
        .as_ref()
        .map(|s| (s.solver.clone(), s.gen))
        .ok_or_else(|| bad_request("no 3-way spot built yet"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeRequest {
    path: Vec<PathStep>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeViewRequest {
    path: Vec<PathStep>,
    /// Leave out the equities and EVs, which take nearly all of the time.
    #[serde(default)]
    strategy_only: bool,
    /// Send the play from before the locks along, where it is kept.
    #[serde(default)]
    also_without_locks: Also,
}

/// A node as Browse shows it.
#[derive(Serialize)]
struct NodeReply {
    #[serde(flatten)]
    view: MwNodeView,
    /// The same decision before the locks (`also_without_locks`).
    #[serde(skip_serializing_if = "Option::is_none")]
    without_locks: Option<MwNodeView>,
    /// PRACTICE can deal hands at this decision (`MwSolver::can_deal_at`).
    drill: bool,
    /// The solve it was read from, for the drill and the other bet sizes, and
    /// how that stood (`standing`).
    solve: String,
    state: String,
}

/// A name for the open solve as it stands, as `resize::standing` has it for
/// two players.
fn standing(st: &MwStatus) -> String {
    format!(
        "{}/{}/{}",
        solve_name(st.session_gen),
        st.solves,
        st.lock_edits
    )
}

pub(crate) fn still_open(state: &str) -> bool {
    let st = lock_unpoisoned(&MW.status);
    st.state != "running" && standing(&st) == state
}

pub(crate) fn resize_source(
    app: &Arc<AppState>,
) -> Result<(Arc<Mutex<MwSolver>>, String, String), ApiError> {
    let (solver, gen) = session_solver_with_gen()?;
    let mut st = lock_unpoisoned(&MW.status);
    if st.session_gen != gen {
        return Err(crate::why::conflict("Another spot was opened since then."));
    }
    if st.state == "running" {
        return Err(crate::why::conflict(crate::resize::RUNNING));
    }
    st.comparing = Arc::downgrade(app);
    Ok((solver, solve_name(gen), standing(&st)))
}

async fn node(Json(req): Json<NodeViewRequest>) -> Result<Json<NodeReply>, ApiError> {
    let (solver, gen) = session_solver_with_gen()?;
    let v = tokio::task::spawn_blocking(move || {
        let mut s = handler_lock(&solver);
        let (view, without_locks) = both(&mut *s, req.also_without_locks, |s| {
            s.ensure_symmetric();
            if req.strategy_only {
                strategy_view(s, &req.path)
            } else {
                node_view(s, &req.path)
            }
        })
        .map_err(bad_request)?;
        let drill = s.can_deal_at(&req.path).map_err(bad_request)?;
        let st = lock_unpoisoned(&MW.status);
        if st.session_gen != gen {
            return Err(crate::why::conflict("Another spot was opened since then."));
        }
        Ok(NodeReply {
            view,
            without_locks,
            drill,
            solve: solve_name(gen),
            state: standing(&st),
        })
    })
    .await
    .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExploitRequest {
    pub(crate) path: Vec<PathStep>,
    pub(crate) exploiter: usize,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MwLockRequest {
    pub(crate) path: Vec<PathStep>,
    pub(crate) mode: LockMode,
    #[serde(default)]
    pub(crate) label: String,
    #[serde(default)]
    pub(crate) lock_path: bool,
    #[serde(default)]
    pub(crate) lock_path_own: bool,
}

pub(crate) fn mw_lock_edit_label(mode: &LockMode, at: &str, frozen: usize) -> String {
    let what = match mode {
        LockMode::Freeze => "Lock as solved".to_string(),
        LockMode::Range { .. } => "Lock frequencies".to_string(),
        LockMode::Fit { .. } => "Lock frequencies (least EV loss)".to_string(),
        LockMode::Hands { edits } => match edits.as_slice() {
            [one] => format!("Lock {}", one.combo),
            many => format!("Lock {} combos", many.len()),
        },
    };
    let line = match frozen {
        0 => String::new(),
        1 => " (+1 earlier decision frozen)".to_string(),
        n => format!(" (+{n} earlier decisions frozen)"),
    };
    format!("{what} · {at}{line}")
}

fn reject_if_running() -> Result<(), ApiError> {
    if running() {
        return Err((
            StatusCode::CONFLICT,
            "stop the solve before changing locks".into(),
        ));
    }
    Ok(())
}

/// Must be called while holding `solver`: verifies the session generation has
/// not been replaced AND no solve is running.
fn reject_if_stale_or_running(sess_gen: u64) -> Result<(), ApiError> {
    let st = lock_unpoisoned(&MW.status);
    if st.session_gen != sess_gen {
        return Err((
            StatusCode::CONFLICT,
            "the 3-way spot was replaced while editing locks".into(),
        ));
    }
    if st.state == "running" {
        return Err((
            StatusCode::CONFLICT,
            "stop the solve before changing locks".into(),
        ));
    }
    Ok(())
}

/// After a lock mutation on `s`, verify `sess_gen` is still live (returning
/// `409 Conflict` if the spot was replaced while editing, e.g. during a slow
/// Fit), clear stale pre-lock accuracy from `MW.status`, and update the live
/// VRAM estimate in O(num_locks) using the cached zero-lock baseline.
fn sync_status_after_lock_edit(
    s: &MwSolver,
    sess_gen: u64,
    changed: bool,
    moved_changed: bool,
) -> Result<(), ApiError> {
    let lock_bytes = lock_sigma_bytes(s);
    let mut st = lock_unpoisoned(&MW.status);
    if st.session_gen != sess_gen {
        return Err((
            StatusCode::CONFLICT,
            "the 3-way spot was replaced while editing locks".into(),
        ));
    }
    if !changed {
        return Ok(());
    }
    st.lock_edits += 1;
    if let Some(app) = st.comparing.upgrade() {
        app.resize.forget();
    }
    if !st.locks_moved {
        st.unlocked_pct = st.measured_at(s.iteration);
    }
    st.locks_moved = s.locks_moved();
    if moved_changed || s.locks_moved() {
        st.forget_accuracy();
    }
    let base_vram = st.base_vram_bytes;
    let base_min = st.base_gpu_min_bytes;
    if let Some(tree) = st.tree.as_mut() {
        if base_vram > 0 {
            tree.vram_mb = (base_vram + lock_bytes) as f64 / 1e6;
        }
        if base_min > 0 {
            tree.gpu_min_mb = (base_min + lock_bytes) as f64 / 1e6;
        }
    }
    Ok(())
}

async fn lock_node(Json(req): Json<MwLockRequest>) -> Result<Json<serde_json::Value>, ApiError> {
    reject_if_running()?;
    let (solver, sess_gen) = session_solver_with_gen()?;
    let (frozen, history) = tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
        let mut s = handler_lock(&solver);
        reject_if_stale_or_running(sess_gen)?;
        let before_moved = s.locks_moved();
        let at = if req.label.is_empty() {
            s.path_description(&req.path).map_err(bad_request)?
        } else {
            req.label.clone()
        };
        let frozen = s
            .record_lock_edit(|s| {
                let frozen = if req.lock_path_own {
                    s.lock_node(&req.path, req.mode.clone(), at.clone())?;
                    s.freeze_own_line(&req.path, &at)?
                } else {
                    s.lock_node_on_line(&req.path, req.mode.clone(), at.clone(), req.lock_path)?
                };
                Ok((frozen, mw_lock_edit_label(&req.mode, &at, frozen)))
            })
            .map_err(bad_request)?;
        sync_status_after_lock_edit(&s, sess_gen, true, s.locks_moved() != before_moved)?;
        Ok((frozen, s.lock_history()))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(
        serde_json::json!({"ok": true, "frozen": frozen, "history": history}),
    ))
}

async fn unlock_node(Json(req): Json<NodeRequest>) -> Result<Json<serde_json::Value>, ApiError> {
    reject_if_running()?;
    let (solver, sess_gen) = session_solver_with_gen()?;
    let (removed, history) = tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
        let mut s = handler_lock(&solver);
        reject_if_stale_or_running(sess_gen)?;
        let before_moved = s.locks_moved();
        let desc = s.path_description(&req.path).map_err(bad_request)?;
        let label = format!("Unlock · {desc}");
        let removed = s
            .record_lock_edit(|s| Ok((s.unlock_node(&req.path)?, label)))
            .map_err(bad_request)?;
        sync_status_after_lock_edit(&s, sess_gen, removed, s.locks_moved() != before_moved)?;
        Ok((removed, s.lock_history()))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(
        serde_json::json!({"ok": true, "removed": removed, "history": history}),
    ))
}

async fn list_locks() -> Result<Json<Vec<String>>, ApiError> {
    let solver = session_solver()?;
    let locks = tokio::task::spawn_blocking(move || handler_lock(&solver).list_locks())
        .await
        .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(locks))
}

async fn list_locks_detail() -> Result<Json<MwLocksView>, ApiError> {
    let solver = session_solver()?;
    let view = tokio::task::spawn_blocking(move || handler_lock(&solver).locks_view_by_seat())
        .await
        .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(view))
}

async fn clear_locks() -> Result<Json<serde_json::Value>, ApiError> {
    reject_if_running()?;
    let (solver, sess_gen) = session_solver_with_gen()?;
    let (removed, history) = tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
        let mut s = handler_lock(&solver);
        reject_if_stale_or_running(sess_gen)?;
        let before_moved = s.locks_moved();
        let removed = s
            .record_lock_edit(|s| Ok((s.clear_all_locks(), "Clear all locks".to_string())))
            .map_err(bad_request)?;
        sync_status_after_lock_edit(&s, sess_gen, removed > 0, s.locks_moved() != before_moved)?;
        Ok((removed, s.lock_history()))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(
        serde_json::json!({"ok": true, "removed": removed, "history": history}),
    ))
}

async fn lock_history() -> Result<Json<LockHistoryView>, ApiError> {
    let solver = session_solver()?;
    let view = tokio::task::spawn_blocking(move || handler_lock(&solver).lock_history())
        .await
        .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(view))
}

async fn lock_history_step(undo: bool) -> Result<Json<serde_json::Value>, ApiError> {
    reject_if_running()?;
    let (solver, sess_gen) = session_solver_with_gen()?;
    let (label, history) = tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
        let mut s = handler_lock(&solver);
        reject_if_stale_or_running(sess_gen)?;
        let before_moved = s.locks_moved();
        let res = if undo {
            s.undo_lock_edit()
        } else {
            s.redo_lock_edit()
        };
        let label = res.map_err(bad_request)?;
        sync_status_after_lock_edit(
            &s,
            sess_gen,
            label.is_some(),
            s.locks_moved() != before_moved,
        )?;
        Ok((label, s.lock_history()))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(
        serde_json::json!({"ok": true, "label": label, "history": history}),
    ))
}

async fn lock_undo() -> Result<Json<serde_json::Value>, ApiError> {
    lock_history_step(true).await
}

async fn lock_redo() -> Result<Json<serde_json::Value>, ApiError> {
    lock_history_step(false).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MwProfileLocksRequest {
    /// The player to model: 0, 1 or 2 in acting order.
    player: usize,
    stats: PostflopStats,
    /// Who arrives with the initiative (the last preflop raiser), if any of
    /// the three does.
    #[serde(default)]
    aggressor: Option<usize>,
    #[serde(default)]
    pot_type: Option<PostflopPotType>,
    /// Profile name for the undo history ("Profile locks · BTN = Whale").
    #[serde(default)]
    name: Option<String>,
}

/// Whether there is memory for a player model: a number for each of the
/// player's hands and actions at every decision (about a third of what the
/// solve takes), and as much again for the copy that takes it back.
fn room_for_model(s: &MwSolver, player: usize) -> Result<(), String> {
    let entries = s.spot.tree.data_size.get(player).copied().unwrap_or(0);
    let need = 2.0 * 4.0 * entries as f64 / 1e9;
    let free = ram_cap_mb() / 1e3;
    if need > free {
        return Err(format!(
            "a player model needs {need:.1} GB of memory here and {free:.1} GB are free: \
             use fewer bet sizes or a later street"
        ));
    }
    Ok(())
}

/// Compile a postflop stat profile into locks on every decision of one player,
/// as heads-up `/api/profile_locks`. The models of the other two stay on.
/// Returns {locked, rows: [{label, target, achieved}], root_evidence, history}.
async fn profile_locks(
    Json(req): Json<MwProfileLocksRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    reject_if_running()?;
    let (solver, sess_gen) = session_solver_with_gen()?;
    let out = tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
        let mut s = handler_lock(&solver);
        reject_if_stale_or_running(sess_gen)?;
        room_for_model(&s, req.player).map_err(bad_request)?;
        let before_moved = s.locks_moved();
        let summary = s
            .record_lock_edit(|s| {
                let summary =
                    s.lock_profile_context(req.player, &req.stats, req.aggressor, req.pot_type)?;
                let who = s.seat_name(req.player);
                let name = req.name.as_deref().unwrap_or_default().trim();
                let label = match name {
                    "" => format!("Profile locks · {who}"),
                    name => format!("Profile locks · {who} = {name}"),
                };
                Ok((summary, label))
            })
            .map_err(bad_request)?;
        sync_status_after_lock_edit(&s, sess_gen, true, s.locks_moved() != before_moved)?;
        let mut out = serde_json::json!(summary);
        out["history"] = serde_json::json!(s.lock_history());
        Ok(out)
    })
    .await
    .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(out))
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClearProfileRequest {
    #[serde(default)]
    player: Option<usize>,
}

/// Take player models off: that of `player`, named in the query or in a JSON
/// body, or all of them when neither names one. Locks the user set stay.
async fn profile_locks_clear(
    Query(query): Query<ClearProfileRequest>,
    body: Bytes,
) -> Result<Json<serde_json::Value>, ApiError> {
    reject_if_running()?;
    // What cannot be read is an error, and not a request to clear them all.
    // (Serde would take [] for a request without a player: hence the map.)
    let body = match body.trim_ascii() {
        [] => ClearProfileRequest::default(),
        text => serde_json::from_slice::<serde_json::Map<_, _>>(text)
            .and_then(|map| serde_json::from_value(map.into()))
            .map_err(|e| bad_request(e.to_string()))?,
    };
    let player = match (query.player, body.player) {
        (Some(a), Some(b)) if a != b => {
            return Err(bad_request("the query and the body name different players"));
        }
        (a, b) => a.or(b),
    };
    let (solver, sess_gen) = session_solver_with_gen()?;
    let (cleared, history) = tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
        let mut s = handler_lock(&solver);
        reject_if_stale_or_running(sess_gen)?;
        let before_moved = s.locks_moved();
        let cleared = s
            .record_lock_edit(|s| {
                let Some(p) = player else {
                    return Ok((s.clear_profile_locks(), "Clear profile locks".to_string()));
                };
                let cleared = s.clear_profile_locks_for(p)?;
                Ok((cleared, format!("Clear profile locks · {}", s.seat_name(p))))
            })
            .map_err(bad_request)?;
        sync_status_after_lock_edit(&s, sess_gen, cleared > 0, s.locks_moved() != before_moved)?;
        Ok((cleared, s.lock_history()))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(
        serde_json::json!({"cleared": cleared, "history": history}),
    ))
}

/// The file of a save. Its name is made as with two players, which is also
/// what the page goes by when it asks before a save is written over. Until
/// 1.83.0 a letter outside a to z became a dash: a file from then is found by
/// the name it has in the list.
pub(crate) fn save_path(name: &str) -> Result<std::path::PathBuf, String> {
    let clean = crate::clean_save_name(name);
    if clean.chars().all(|c| matches!(c, '.' | ' ')) {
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
    let (solver, sess_gen) = session_solver_with_gen()?;
    let path = save_path(&req.name).map_err(bad_request)?;
    let writing = crate::saves::writing(&path);
    let out = path.clone();
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let _writing = writing;
        std::fs::create_dir_all(SAVE_DIR).map_err(|e| bad_request(e.to_string()))?;
        let s = handler_lock(&solver);
        let exploit = {
            let st = lock_unpoisoned(&MW.status);
            if st.session_gen != sess_gen {
                return Err((
                    StatusCode::CONFLICT,
                    "the 3-way spot was replaced before saving".into(),
                ));
            }
            if st.state == "running" {
                return Err((
                    StatusCode::CONFLICT,
                    "stop the solve before saving (mid-solve saves can checkpoint stale data)"
                        .into(),
                ));
            }
            st.measured(&s)
        };
        let tmp = path.with_extension("tmp");
        let res = (|| -> Result<(), String> {
            let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
            solver::multiway::save::save_small(&s, exploit, &mut f)?;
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
    let reading = crate::saves::reading(&path);
    crate::still_there(&path, &req.name)?;
    // Vet the file (header, algo, tree node limit, RAM cap, exact payload length)
    // BEFORE dropping the loaded spot so a bad/truncated/oversized save cannot
    // destroy unsaved work.
    let cap = ram_cap_mb()
        + arena_credit_mb()
        + crate::old_arena_credit_mb(&app)
        + crate::multiway4_api::arena_credit_mb();
    let probe = path.clone();
    let needs_mb = tokio::task::spawn_blocking(move || -> Result<f64, String> {
        let f = std::fs::File::open(&probe).map_err(|e| format!("{}: {e}", probe.display()))?;
        let (hdr, spot) = solver::multiway::save::check(&f, Some(MAX_NODES))?;
        if let Some(a) = &hdr.algo {
            Algorithm::parse(a)?;
        }
        let arena_mb = spot.arena_bytes(Storage::Compressed) as f64 / 1e6;
        let tree_mb = spot.tree.bytes() as f64 / 1e6;
        // Account for both the parsed header lock buffers and the solver's map.
        let lock_peak_mb = 2.0 * solver::multiway::save::lock_bytes(&hdr, &spot) as f64 / 1e6;
        let needs_mb = arena_mb + tree_mb + lock_peak_mb;
        if needs_mb > cap {
            return Err(format!(
                "this save needs {arena_mb:.0} MB of solver memory + {tree_mb:.0} MB of tree \
                 + {lock_peak_mb:.0} MB of lock buffers, over the RAM cap of {cap:.0} MB"
            ));
        }
        Ok(needs_mb)
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    crate::replace_postflop(app, move |_, old| {
        let _reading = reading;
        drop(old);
        let t0 = Instant::now();
        let f = std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let room = |bytes| needs_mb + bytes as f64 / 1e6 <= cap;
        let (storage, nodes) = (Storage::Compressed, Some(MAX_NODES));
        let (s, hdr) = solver::multiway::save::load_with_room(f, storage, nodes, room)?;
        let info = tree_info_for_solver(&s, t0.elapsed().as_secs_f64());
        let in_file = hdr.without_locks.is_some_and(|play| play.is_kept());
        Ok(install(s, info, "done", None, hdr.exploit_pct_pot, in_file))
    })
    .await
}

#[derive(Serialize)]
struct SaveEntry {
    #[serde(flatten)]
    save: Save,
    board: String,
    iteration: u32,
    exploit_pct: Option<f64>,
}

/// The saves whose header can be read.
pub(crate) fn saved_files() -> Vec<Save> {
    saved_entries().into_iter().map(|s| s.save).collect()
}

async fn list_saves() -> Json<Vec<SaveEntry>> {
    Json(saved_entries())
}

fn saved_entries() -> Vec<SaveEntry> {
    let mut out = Vec::new();
    for save in crate::saves::files(SAVE_DIR, "gtomw") {
        let path = std::path::Path::new(SAVE_DIR).join(format!("{}.gtomw", save.name));
        let Ok(f) = std::fs::File::open(path) else {
            continue;
        };
        if let Ok(h) = solver::multiway::save::peek_summary(f) {
            out.push(SaveEntry {
                save,
                board: h.board().to_string(),
                iteration: h.iteration,
                exploit_pct: h.effective_exploit_pct(),
            });
        }
    }
    out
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
            sizes: Some(vec![SizeRow {
                bet: "50".into(),
                raise: "60".into(),
            }]),
            seat_sizes: None,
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
mod echo_tests {
    use super::*;

    /// SETUP takes a spot that a program built from this echo. With a setting
    /// missing it read "SETUP changed", and SOLVE built another spot.
    #[tokio::test]
    async fn a_spot_names_the_settings_its_request_left_out() {
        let _guard = MW_TEST_LOCK.lock().await;
        let short: MwSpotRequest = serde_json::from_value(serde_json::json!({
            "board": "Ks 9d 4c 7h 2s",
            "ranges": ["AA", "KK", "QQ"],
            "starting_pot": 30.0,
            "stacks": [60.0, 60.0, 60.0],
            "sizes": [{ "bet": "50, 75", "raise": "a" }],
        }))
        .unwrap();
        let asked = spot_config(&short).unwrap().tree;
        let app = State(Arc::new(AppState::default()));
        assert!(build(app, Json(short)).await.is_ok());
        let told = lock_unpoisoned(&MW.status).spot_request.clone().unwrap();
        drop_session();
        assert_eq!(told.max_raises, Some(asked.max_raises));
        assert_eq!(
            told.allin_threshold,
            Some(crate::DEFAULT_ALLIN_THRESHOLD_PCT)
        );
        let sizes = told.sizes.unwrap();
        assert_eq!(sizes.len(), 3);
        // the rest is still in the words it was sent in
        assert_eq!(sizes[0].bet, "50, 75");
        assert_eq!(told.board, "Ks 9d 4c 7h 2s");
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
        *lock_unpoisoned(&last_words.stopped) = now.checked_sub(secs(11));
        assert!(last_words.too_late(now, Duration::ZERO));

        stop.store(false, Ordering::Relaxed);
        discard.store(true, Ordering::Relaxed);
        assert!(last_words.too_late(now, Duration::ZERO));
    }
}

#[cfg(test)]
mod stop_on_the_processor_tests {
    use super::*;
    use solver::{
        multiway::{MwProgress, MwTreeConfig},
        tree::parse_sizes,
        warm::WARM_CLOCK,
    };

    fn spot(board: &str, bets: &str) -> MwSolver {
        let bets = parse_sizes(bets).unwrap();
        let ranges = [
            "22+,A2s+,KTs+,QJo",
            "77+,A8s+,KQo,J9s+",
            "TT+,ATo+,T8s+,65s",
        ];
        let spot = MwSpot::new(MwSpotConfig {
            board: board.into(),
            ranges: ranges.map(String::from),
            tree: MwTreeConfig::uniform(30.0, 90.0, &bets, &bets),
            seats: None,
        })
        .unwrap();
        MwSolver::new(Arc::new(spot), Storage::Compressed)
    }

    /// Without an end of its own, measured after every `check_every` rounds.
    fn request(check_every: u32) -> SolveRequest {
        SolveRequest {
            max_iterations: 100_000_000,
            target_exploit_pct: 0.0,
            check_every: Some(check_every),
            engine: None,
            algorithm: None,
        }
    }

    /// When STOP is taken to have come: with all the time a busy computer may
    /// need for its last words, or with none of it left.
    fn time_left(enough: bool) -> Mutex<Option<Instant>> {
        let now = Instant::now();
        Mutex::new(match enough {
            true => now.checked_add(Duration::from_secs(3600)),
            false => now.checked_sub(LAST_WORDS),
        })
    }

    /// Solves until `stop_now` returns, and then stops.
    fn stopped_when(
        solver: &Mutex<MwSolver>,
        status: &Mutex<MwStatus>,
        check_every: u32,
        enough: bool,
        stop_now: impl FnOnce(&AtomicBool),
    ) {
        let [stop, discard] = [(); 2].map(|_| AtomicBool::new(false));
        let last_words = LastWords {
            stop: &stop,
            discard: &discard,
            stopped: time_left(enough),
        };
        std::thread::scope(|scope| {
            let req = request(check_every);
            let words = &last_words;
            let solve = scope.spawn(move || on_cpu(solver, words, status, 0, &req, false));
            stop_now(&discard);
            stop.store(true, Ordering::Relaxed);
            assert_eq!(solve.join().unwrap(), "stopped");
        });
    }

    /// Waits until a round has the solver.
    fn in_a_round(solver: &Mutex<MwSolver>) {
        let mut busy = 0;
        while busy < 3 {
            std::thread::sleep(Duration::from_millis(1));
            busy = match solver.try_lock() {
                Ok(_) => 0,
                Err(_) => busy + 1,
            };
        }
    }

    /// The accuracy on show is that of the strategies there are.
    fn assert_shown_is_real(solver: &MwSolver, st: &MwStatus) {
        let shown = st.history.last().unwrap();
        assert_eq!(st.iteration, solver.iteration);
        assert_eq!(shown.iteration, solver.iteration);
        let (shown, real) = (shown.exploit_pct, solver.progress(0.0).exploit_pct_pot);
        assert!((shown - real).abs() < 1e-6, "{shown} shown, really {real}");
    }

    /// STOP comes in a round after a check. What that round had changed by then
    /// counts for the accuracy too.
    #[test]
    fn stop_in_a_round_measures_what_it_leaves() {
        let solver = Mutex::new(spot("Ks9d4c7h", "66"));
        let last = |st: &MwStatus| st.history.last().map(|h| (h.iteration, h.exploit_pct));
        let mut parts = 0;
        for later in 0..60 {
            let (status, mut before) = (Mutex::default(), None);
            stopped_when(&solver, &status, 1, true, |_| {
                while lock_unpoisoned(&status).history.is_empty() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                std::thread::sleep(Duration::from_millis(7 * later));
                before = last(&lock_unpoisoned(&status));
            });
            let st = lock_unpoisoned(&status);
            assert_shown_is_real(&lock_unpoisoned(&solver), &st);
            // the same round and another accuracy: a part of the next one
            let (before, after) = (before.unwrap(), last(&st).unwrap());
            parts += (before.0 == after.0 && before.1 != after.1) as usize;
            if parts == 3 {
                return;
            }
        }
        panic!("STOP came in the middle of a round {parts} times");
    }

    /// STOP comes in a round after a check, with no time for another. The
    /// accuracy on show is from before that round, and a save has none.
    #[test]
    fn a_part_of_a_round_nobody_measured_is_saved_without_an_accuracy() {
        let solver = Mutex::new(spot("Ks9d4c7h", "66"));
        let mut parts = 0;
        for later in 0..60 {
            let status = Mutex::default();
            stopped_when(&solver, &status, 1, false, |_| {
                while lock_unpoisoned(&status).history.is_empty() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                std::thread::sleep(Duration::from_millis(7 * later));
            });
            let (solver, mut st) = (lock_unpoisoned(&solver), lock_unpoisoned(&status));
            let (last, real) = (st.history.last().unwrap(), solver.progress(0.0));
            if let Some(saved) = st.measured(&solver) {
                assert!((saved - real.exploit_pct_pot).abs() < 1e-6, "{saved}");
            } else if last.iteration == solver.iteration {
                // (equal where STOP came before the round had changed anything)
                parts += (last.exploit_pct != real.exploit_pct_pot) as usize;
            }
            // measured after all
            drop(st);
            record(&status, 0, &real, 0, false);
            st = lock_unpoisoned(&status);
            assert_eq!(st.measured(&solver), Some(real.exploit_pct_pot));
            if parts == 3 {
                return;
            }
        }
        panic!("STOP came in the middle of a round {parts} times");
    }

    /// A part of the very first round is no answer.
    #[test]
    fn stop_in_the_first_round_leaves_the_spot_unsolved() {
        let (solver, status) = (Mutex::new(spot("Ks9d4c7h", "33 66")), Mutex::default());
        stopped_when(&solver, &status, 1, true, |_| in_a_round(&solver));
        let st = lock_unpoisoned(&status);
        assert_eq!((st.iteration, lock_unpoisoned(&solver).iteration), (0, 0));
        assert!(st.history.is_empty());
    }

    /// The round is on show between two checks, and after a STOP that leaves
    /// the last check no time the old accuracy keeps the round it is from.
    #[test]
    fn a_check_that_cannot_be_done_in_time_is_left_out() {
        let mut s = spot("Ks9d4c7h", "33 66");
        (0..3).for_each(|_| s.iterate());
        let (solver, status) = (Mutex::new(s), Mutex::new(MwStatus::default()));
        let pr = lock_unpoisoned(&solver).progress(0.0);
        record(&status, 0, &pr, 0, false);
        lock_unpoisoned(&solver).iterate();
        stopped_when(&solver, &status, 100_000_000, false, |_| {
            while lock_unpoisoned(&status).iteration < 5 {
                std::thread::sleep(Duration::from_millis(1));
            }
            in_a_round(&solver);
        });
        let st = lock_unpoisoned(&status);
        assert_eq!(st.iteration, lock_unpoisoned(&solver).iteration);
        assert!(st.iteration >= 5);
        let shown: Vec<_> = st.history.iter().map(|h| h.iteration).collect();
        assert_eq!(shown, [3], "the accuracy from before, and its round");
        assert_eq!(st.exploit_pct, pr.exploit_pct_pot);
    }

    /// A solve that goes on from a first pass has a strategy to show once the
    /// first round is over. After STOP that round gets its time, no longer.
    #[test]
    fn a_stopped_first_pass_gets_one_round_or_leaves_nothing() {
        for in_time in [true, false] {
            let mut warm = spot("Ks9d4c7h", "a");
            warm.iteration = WARM_CLOCK;
            let (solver, status) = (Mutex::new(warm), Mutex::default());
            let [stop, discard] = [true, false].map(AtomicBool::new);
            let last_words = LastWords {
                stop: &stop,
                discard: &discard,
                stopped: time_left(in_time),
            };
            let end = on_cpu(&solver, &last_words, &status, 0, &request(1), true);
            assert_eq!(end, "stopped");
            let (solver, st) = (lock_unpoisoned(&solver), lock_unpoisoned(&status));
            if in_time {
                assert_eq!(st.iteration, WARM_CLOCK + 1);
                assert_shown_is_real(&solver, &st);
            } else {
                assert_eq!((st.iteration, solver.iteration), (0, 0));
                assert!(st.history.is_empty());
                let mut learned = solver.regrets.iter().chain(&solver.strat);
                assert!(learned.all(|store| store.is_blank()));
            }
        }
    }

    /// What a card that is lost in round 47 leaves: its last copy, from round
    /// `copied`, and a status that is ahead of it. The solve began at round 5.
    fn given_up(copied: u32) -> (Mutex<MwSolver>, Mutex<MwStatus>, SolveRequest) {
        let (mut solver, status) = (spot("Ks9d4c7h2s", "66"), Mutex::default());
        (0..copied).for_each(|_| solver.iterate());
        for iteration in [10, 20, 30, 40] {
            let pr = MwProgress {
                iteration,
                gaps: [1.0; NP],
                evs: [1.0; NP],
                exploit_chips: 1.0,
                exploit_pct_pot: 100.0 / iteration as f64,
                elapsed_secs: 1.0,
            };
            record(&status, 0, &pr, 5, true);
        }
        count(&status, 0, 46, 1.0, 5);
        let (solver, mut req) = (Mutex::new(solver), request(100));
        req.max_iterations = 60;
        assert_eq!(gave_up(&solver, &status, 0, &mut req, 5), copied);
        (solver, status, req)
    }

    /// The processor plays the rounds since the last copy again, and as many as
    /// were asked for in all. What the card measured from that copy on is gone.
    #[test]
    fn the_processor_goes_on_from_the_last_copy_of_the_card() {
        let rounds = |st: &MwStatus| st.history.iter().map(|h| h.iteration).collect::<Vec<_>>();
        for stopped in [false, true] {
            let (solver, status, req) = given_up(30);
            {
                let (solver, st) = (lock_unpoisoned(&solver), lock_unpoisoned(&status));
                assert_eq!((st.gpu, st.iteration), (false, 30));
                assert_eq!((rounds(&st), st.exploit_pct), (vec![10, 20], 5.0));
                assert_eq!((st.shown_pct, st.measured(&solver)), (Some(5.0), None));
            }
            let [stop, discard] = [stopped, false].map(AtomicBool::new);
            let last_words = LastWords {
                stop: &stop,
                discard: &discard,
                stopped: time_left(true),
            };
            let end = on_cpu(&solver, &last_words, &status, 0, &req, false);
            assert_eq!(end, if stopped { "stopped" } else { "done" });
            let (solver, st) = (lock_unpoisoned(&solver), lock_unpoisoned(&status));
            // (stopped before its first round it measures what the card left)
            assert_eq!(solver.iteration, if stopped { 30 } else { 65 });
            assert_eq!(rounds(&st), [10, 20, solver.iteration]);
            assert_shown_is_real(&solver, &st);
        }
    }

    /// A card that is lost before its first copy leaves nothing to show.
    #[test]
    fn a_card_that_gave_up_before_a_copy_leaves_nothing() {
        let (solver, status, req) = given_up(0);
        assert_eq!(req.max_iterations, 65);
        let [stop, discard] = [true, false].map(AtomicBool::new);
        let last_words = LastWords {
            stop: &stop,
            discard: &discard,
            stopped: time_left(true),
        };
        on_cpu(&solver, &last_words, &status, 0, &req, false);
        let st = lock_unpoisoned(&status);
        assert_eq!((st.iteration, lock_unpoisoned(&solver).iteration), (0, 0));
        assert_eq!((st.exploit_pct, st.shown_pct), (0.0, None));
        assert!(st.history.is_empty());
    }

    /// Another spot takes the place of this one: nothing is waited for.
    #[test]
    fn a_new_spot_waits_for_no_last_check() {
        let solver = Mutex::new(spot("Ks9d4c7h", "33 66"));
        lock_unpoisoned(&solver).iterate();
        let status = Mutex::default();
        stopped_when(&solver, &status, 100_000_000, true, |discard| {
            in_a_round(&solver);
            discard.store(true, Ordering::Relaxed);
        });
        assert!(lock_unpoisoned(&status).history.is_empty());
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
        install(open, info, "done", None, None, false);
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
            sizes: Some(vec![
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
            ]),
            seat_sizes: None,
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
        assert!(!app.share.on_solver());
        pool.join().unwrap();

        drop_session();
        for p in &cleanup {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[cfg(test)]
mod size_tests {
    use super::*;
    use serde_json::{json, Value};

    /// A turn spot with the given size fields.
    fn request(sizes: Value) -> Result<MwSpotRequest, serde_json::Error> {
        let mut spot = json!({
            "board": "Ks9d4c7h", "starting_pot": 30, "stacks": [60, 90, 75],
            "ranges": ["AA,KQs,QJs", "KK,AKs,JTs", "QQ,AQs,T9s"], "seats": ["SB", " ", "BTN"],
        });
        for (k, v) in sizes.as_object().unwrap() {
            spot[k] = v.clone();
        }
        serde_json::from_value(spot)
    }

    fn rows(bets: [&str; 3], raises: [&str; 3]) -> Value {
        (0..3)
            .map(|i| json!({"bet": bets[i], "raise": raises[i]}))
            .collect()
    }

    fn solved(cfg: MwSpotConfig) -> MwSolver {
        let mut s = MwSolver::new(Arc::new(MwSpot::new(cfg).unwrap()), Storage::Compressed);
        (0..8).for_each(|_| s.iterate());
        s
    }

    #[test]
    fn one_menu_or_the_same_one_per_seat_is_one_game() {
        let menu = rows(["33", "50 100", "75"], ["", "60", "a"]);
        let shared = request(json!({"sizes": menu})).unwrap();
        let apart = request(json!({"seat_sizes": [menu, menu, menu]})).unwrap();
        let [a, b] = [&shared, &apart].map(|r| solved(spot_config(r).unwrap()));
        let tree = |s: &MwSolver| serde_json::to_string(&s.spot.tree).unwrap();
        assert_eq!(tree(&a), tree(&b));
        for (i, n) in a.spot.tree.nodes.iter().enumerate() {
            if n.kind == solver::multiway::tree::KIND_ACTION {
                assert_eq!(a.average_strategy(i as u32), b.average_strategy(i as u32));
            }
        }
        // a save of either comes back as the shared menu
        let back = spot_request_from_config(&b.spot.config);
        assert!(back.seat_sizes.is_none());
        assert_eq!(json!(back.sizes), menu);
    }

    #[test]
    fn each_seat_keeps_its_own_menu() {
        let menus = json!([
            rows(["", "33", "50"], ["", "", ""]),
            rows(["", "50 100", "75"], ["", "2.5x", "a"]),
            rows(["", "", "150"], ["", "60", "60"]),
        ]);
        let req = request(json!({"seat_sizes": menus})).unwrap();
        // the echo is word for word, without the form that was not sent
        let echo = json!(req);
        assert_eq!(echo["seat_sizes"], menus);
        assert!(echo.get("sizes").is_none());
        let cfg = spot_config(&req).unwrap();
        assert_eq!(cfg.tree.sizing[1][1].raise, [BetSize::PrevMult(2.5)]);
        assert_eq!(cfg.tree.sizing[2][2].bet, [BetSize::PotPct(150.0)]);
        let back = spot_request_from_config(&cfg);
        assert!(back.sizes.is_none());
        assert_eq!(json!(back.seat_sizes), menus);
    }

    #[test]
    fn wrong_sizes_say_where() {
        let menu = rows(["33", "50", "75"], ["", "60", "a"]);
        let why = |sizes: Value| spot_config(&request(sizes).unwrap()).unwrap_err();
        assert!(why(json!({})).contains("missing"));
        assert!(why(json!({"sizes": menu, "seat_sizes": [menu, menu, menu]})).contains("not both"));
        let bad = rows(["33", "50", "75"], ["", "sixty", "a"]);
        let e = why(json!({"seat_sizes": [menu, menu, bad]}));
        assert!(e.starts_with("BTN turn raise: invalid size"), "{e}");
        let bad = rows(["2x", "50", "75"], ["", "", ""]);
        let e = why(json!({"seat_sizes": [menu, bad, menu]}));
        assert!(e.starts_with("player 2 flop bet: 'x' sizes"), "{e}");
        let e = why(json!({"sizes": bad}));
        assert!(e.starts_with("flop bet: 'x' sizes"), "{e}");
        assert!(request(json!({"seat_sizes": [menu, menu]})).is_err());
    }

    /// An all-in with a limit ("a300") and a geometric size ("e", "2e",
    /// "e150") are one player's own as any other size is.
    #[test]
    fn a_limited_all_in_and_a_geometric_size_for_one_player() {
        let menus = json!([
            rows(["", "33 e", "a300"], ["", "2e", "e150"]),
            rows(["", "e150", "75"], ["", "a300 2.5x", "a"]),
            rows(["", "50", "e"], ["", "60", "a150"]),
        ]);
        let req = request(json!({"seat_sizes": menus})).unwrap();
        let cfg = spot_config(&req).unwrap();
        let of = |p: usize, street: usize| &cfg.tree.sizing[p][street];
        let geometric = |streets| BetSize::Geometric(streets, None);
        assert_eq!(of(0, 1).bet, [BetSize::PotPct(33.0), geometric(0)]);
        assert_eq!(of(0, 1).raise, [geometric(2)]);
        assert_eq!(of(0, 2).bet, [BetSize::AllInUpTo(300.0)]);
        assert_eq!(of(1, 1).bet, [BetSize::Geometric(0, Some(150.0))]);
        assert_eq!(
            of(1, 1).raise,
            [BetSize::AllInUpTo(300.0), BetSize::PrevMult(2.5)]
        );
        assert_eq!(of(2, 2).raise, [BetSize::AllInUpTo(150.0)]);

        // the first player's two turn bets, the second's one, the third's half pot
        let spot = MwSpot::new(cfg.clone()).unwrap();
        let tree = &spot.tree;
        let bets = |line: &[usize]| -> Vec<f64> {
            let mut node = &tree.nodes[0];
            for &a in line {
                node = &tree.nodes[tree.child(node, a) as usize];
            }
            let acts = tree.node_actions(node).iter();
            acts.filter_map(|a| match a {
                solver::tree::Action::Bet(to) => Some((to * 100.0).round() / 100.0),
                _ => None,
            })
            .collect()
        };
        // a pot of 30 and 60 behind: over two streets that is 61.8% of the pot
        assert_eq!(bets(&[]), [9.9, 18.54]);
        // 75 of the 90 behind can be called: 72.5%, under the 150 it may be
        assert_eq!(bets(&[0]), [21.74]);
        assert_eq!(bets(&[0, 0]), [15.0]);

        // and a save, or a spot that is open, says them in the same words
        let back = spot_request_from_config(&cfg);
        assert!(back.sizes.is_none());
        assert_eq!(json!(back.seat_sizes), menus);
    }

    #[test]
    fn a_wrong_limit_or_geometric_size_says_where() {
        let menu = rows(["33", "50", "75"], ["", "60", "a"]);
        let why = |sizes: Value| spot_config(&request(sizes).unwrap()).unwrap_err();
        let third = |bad: Value| why(json!({"seat_sizes": [menu, menu, bad]}));
        let e = third(rows(["33", "50", "a0"], ["", "60", "a"]));
        assert!(e.starts_with("BTN river bet: an all-in limit"), "{e}");
        let e = third(rows(["33", "4e", "75"], ["", "60", "a"]));
        assert!(e.starts_with("BTN turn bet: invalid size token"), "{e}");
        assert!(e.contains("a geometric size is 'e', '2e' or '3e'"), "{e}");
        let e = third(rows(["33", "50", "75"], ["", "e0", "a"]));
        assert!(e.starts_with("BTN turn raise: invalid size token"), "{e}");
        let e = third(rows(["33", "50", "75"], ["", "60", "1x"]));
        assert!(e.starts_with("BTN river raise: raise multiple"), "{e}");
        // a raise multiple in a bet row is refused beside them
        let bad = rows(["33", "e 2x a300", "75"], ["", "60", "a"]);
        let e = why(json!({"seat_sizes": [bad, menu, menu]}));
        assert_eq!(e, "SB turn bet: 'x' sizes are for raises only");
        // one menu for all says the street and the row
        let e = why(json!({"sizes": rows(["33", "50", "a0"], ["", "60", "a"])}));
        assert!(e.starts_with("river bet: an all-in limit"), "{e}");
    }

    /// The echo of a spot names all three streets for each player, as it does
    /// for one menu: Setup compares it with its own rows.
    #[test]
    fn the_echo_has_three_streets_for_each_player() {
        let short = json!([
            [{"bet": "50", "raise": "a"}],
            [],
            [{"bet": "33", "raise": ""}, {"bet": "66", "raise": "60"}],
        ]);
        let req = request(json!({"seat_sizes": short})).unwrap();
        let tree = spot_config(&req).unwrap().tree;
        let told = json!(req.complete(&tree));
        let none = json!({"bet": "", "raise": ""});
        assert_eq!(
            told["seat_sizes"],
            json!([
                [{"bet": "50", "raise": "a"}, none, none],
                [none, none, none],
                [{"bet": "33", "raise": ""}, {"bet": "66", "raise": "60"}, none],
            ])
        );
        assert!(told.get("sizes").is_none());
    }
}

#[cfg(test)]
mod room_tests {
    use super::*;

    fn request() -> MwSpotRequest {
        serde_json::from_value(serde_json::json!({
            "board": "Ks9d4c2h8d",
            "ranges": ["AA,KQs", "QQ,JTs", "TT,AKs"],
            "starting_pot": 20.0,
            "stacks": [40.0, 40.0, 40.0],
            "sizes": [{"bet": "50", "raise": ""}],
        }))
        .unwrap()
    }

    /// What a solve is let into memory with is what its solver then holds.
    #[test]
    fn a_solve_is_counted_as_large_as_it_gets() {
        let config = spot_config(&request()).unwrap();
        let spot = Arc::new(MwSpot::new(config).unwrap());
        for storage in [Storage::Compressed, Storage::F32] {
            for algo in [Algorithm::Dcfr, Algorithm::PcfrPlus] {
                let mut s = MwSolver::new(spot.clone(), storage);
                s.algo = algo;
                s.iterate();
                let held = (s.arena_bytes() + spot.tree.bytes()) as f64 / 1e6;
                let told = solve_mb(&spot, algo, storage);
                assert!(
                    (told / held - 1.0).abs() < 0.01,
                    "{storage:?} {algo:?}: {told} {held}"
                );
            }
        }
    }

    /// The processor solves in full numbers where there is room, an opened save
    /// too, and the memory shown is what that takes.
    #[test]
    fn the_processor_solves_in_full_numbers() {
        let config = spot_config(&request()).unwrap();
        let spot = Arc::new(MwSpot::new(config).unwrap());
        let mut opened = MwSolver::new(spot.clone(), Storage::Compressed);
        (0..5).for_each(|_| opened.iterate());
        for solver in [MwSolver::new(spot.clone(), Storage::Compressed), opened] {
            let last = solver.iteration + 3;
            let solver = Arc::new(Mutex::new(solver));
            let status = Arc::new(Mutex::new(MwStatus {
                tree: Some(tree_info(&spot, 0.0)),
                ..Default::default()
            }));
            let [stop, discard] = [(); 2].map(|_| Arc::new(AtomicBool::new(false)));
            let req = SolveRequest {
                max_iterations: 3,
                target_exploit_pct: 0.0,
                check_every: None,
                engine: None,
                algorithm: None,
            };
            let ended = run(
                solver.clone(),
                stop,
                discard,
                status.clone(),
                0,
                req,
                "cpu".into(),
            );
            assert_eq!(ended, Ok("done"));
            let s = lock_unpoisoned(&solver);
            assert_eq!((s.storage, s.iteration), (Storage::F32, last));
            let shown = lock_unpoisoned(&status).tree.as_ref().unwrap().arena_mb;
            assert_eq!(shown, s.arena_bytes() as f64 / 1e6);
        }
    }
}

#[cfg(all(test, feature = "card"))]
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
            std::thread::spawn(move || run(solver, stop, thrown_away, status, 0, req, "gpu".into()))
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
                0,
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

#[cfg(all(test, feature = "card"))]
mod card_copy_tests {
    use super::*;
    use solver::{
        multiway::{gpu::MwGpuSolver, MwTreeConfig},
        tree::parse_sizes,
    };

    fn river() -> MwSolver {
        let bets = parse_sizes("66").unwrap();
        let spot = MwSpot::new(MwSpotConfig {
            board: "Ks9d4c7h2s".into(),
            ranges: ["AA,KQs,QJs,99,44", "KK-JJ,AKs,JTs,77", "QQ-88,AQs,T9s,KQo"].map(String::from),
            tree: MwTreeConfig::uniform(30.0, 45.0, &bets, &[]),
            seats: None,
        })
        .unwrap();
        MwSolver::new(Arc::new(spot), Storage::Compressed)
    }

    fn endless() -> SolveRequest {
        SolveRequest {
            max_iterations: 100_000_000,
            target_exploit_pct: 0.0,
            // (nothing is copied before the first ones say how good it is)
            check_every: Some(100),
            engine: None,
            algorithm: None,
        }
    }

    /// The accuracy from before a copy that breaks off is not that of what it
    /// leaves: the page shows none, and a save gets none.
    #[test]
    fn a_copy_that_breaks_off_takes_the_accuracy_with_it() {
        let mut solver = river();
        (0..10).for_each(|_| solver.iterate());
        // (a copy into another spot fails, as one from a lost card does)
        let card = MwGpuSolver::from_solver_with(&river(), &Default::default()).unwrap();
        let status = Mutex::default();
        record(&status, 0, &solver.progress(0.0), 0, false);
        assert!(lock_unpoisoned(&status).measured(&solver).is_some());

        let solver = Mutex::new(solver);
        copy_back(&card, &solver, &status, 0).unwrap_err();
        gave_up(&solver, &status, 0, &mut endless(), 0);
        let (st, solver) = (lock_unpoisoned(&status), lock_unpoisoned(&solver));
        assert_eq!((st.measured(&solver), st.shown_pct), (None, None));
        assert_eq!((st.exploit_pct, st.history.len()), (0.0, 0));
    }

    /// STOP comes right after a round was copied for Browse. Where a round
    /// takes a second and more, every one is.
    #[test]
    fn stop_right_after_a_copy_still_measures_the_accuracy() {
        let solver = Arc::new(Mutex::new(river()));
        let status = Arc::new(Mutex::new(MwStatus::default()));
        let [stop, discard] = [(); 2].map(|_| Arc::new(AtomicBool::new(false)));
        let req = endless();
        let solve = {
            let (solver, stop, status) = (solver.clone(), stop.clone(), status.clone());
            std::thread::spawn(move || run(solver, stop, discard, status, 0, req, "gpu".into()))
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

    /// The card is lost in the middle of a solve. The processor goes on from the
    /// last copy, unless "Solve on" says GPU.
    #[test]
    fn a_solve_the_card_gives_up_is_the_processors() {
        for engine in ["auto", "gpu"] {
            let solver = Arc::new(Mutex::new(river()));
            let status = Arc::new(Mutex::new(MwStatus::default()));
            let [stop, discard] = [(); 2].map(|_| Arc::new(AtomicBool::new(false)));
            let solve = {
                let (solver, stop, status) = (solver.clone(), stop.clone(), status.clone());
                let run = move || run(solver, stop, discard, status, 0, endless(), engine.into());
                std::thread::spawn(run)
            };
            let wait = |until: &dyn Fn(&MwStatus) -> bool| {
                while !until(&lock_unpoisoned(&status)) && !solve.is_finished() {
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            wait(&|st| st.gpu && st.iteration > 0);
            // (a copy into another spot fails, as one from a lost card does)
            let mut last_copy = river();
            (0..30).for_each(|_| last_copy.iterate());
            *lock_unpoisoned(&solver) = last_copy;
            wait(&|st| !st.gpu && st.iteration > 40);
            stop.store(true, Ordering::Relaxed);
            let end = solve.join().unwrap();

            let (solver, st) = (lock_unpoisoned(&solver), lock_unpoisoned(&status));
            assert_eq!((st.gpu, st.iteration), (false, solver.iteration));
            if engine == "gpu" {
                let why = end.unwrap_err();
                assert!(why.starts_with("GPU solve unavailable: "), "{why}");
                assert_eq!((solver.iteration, st.exploit_pct), (30, 0.0));
                continue;
            }
            assert_eq!(end, Ok("stopped"));
            let note = &st.gpu_note;
            assert!(note.starts_with("GPU unavailable: "), "{note}");
            assert!(solver.iteration > 40);
            let (shown, real) = (st.exploit_pct, solver.progress(0.0).exploit_pct_pot);
            assert!((shown - real).abs() < 1e-6, "{shown} shown, really {real}");
        }
    }
}

#[cfg(test)]
mod solve_again_tests {
    use super::*;

    /// SOLVE goes on from an answer whose accuracy is known. STOP before the
    /// next check leaves that on show, and the page has to say which round it
    /// is from.
    #[tokio::test]
    async fn the_accuracy_from_before_keeps_its_round() {
        let _guard = MW_TEST_LOCK.lock().await;
        drop_session();
        let app = Arc::new(AppState::default());
        let spot = serde_json::json!({
            "board": "Ks9d4c7h2s",
            "ranges": ["AA,KK,QQ", "JJ,TT,99", "AKs,AQs,KQs"],
            "starting_pot": 30.0,
            "stacks": [45.0, 45.0, 45.0],
            "sizes": [{"bet": "50", "raise": "a"}, {"bet": "50", "raise": "a"}, {"bet": "50", "raise": "a"}],
        });
        let spot = serde_json::from_value(spot).unwrap();
        let _ = build(State(app.clone()), Json(spot)).await.unwrap();
        let mut shown = vec![];
        // (no round at all is a STOP before the first one)
        for max_iterations in [3, 0, 2] {
            let req = serde_json::json!({"max_iterations": max_iterations, "target_exploit_pct": 0.0, "engine": "cpu"});
            let req = serde_json::from_value(req).unwrap();
            let _ = solve(State(app.clone()), Json(req)).await.unwrap();
            while running() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let st = lock_unpoisoned(&MW.status).clone();
            let last = st.history.last().unwrap();
            assert_eq!(last.exploit_pct, st.exploit_pct);
            // (the speed is that of this solve)
            assert_eq!(st.iters_per_sec > 0.0, max_iterations > 0);
            shown.push(st.history.iter().map(|h| h.iteration).collect::<Vec<_>>());
        }
        assert_eq!(shown, [vec![3], vec![3], vec![3, 5]]);
        drop_session();
    }
}

#[cfg(test)]
mod lock_api_tests {
    use super::*;
    use solver::query::HandEdit;

    #[tokio::test]
    async fn mw_lock_endpoints_lifecycle_conflict_and_solve_preserve_metadata() {
        let _guard = MW_TEST_LOCK.lock().await;
        drop_session();
        let app = Arc::new(AppState::default());

        // Build a fast 3-way river spot (no suit symmetry on Ks9d4c7h2s).
        let req: MwSpotRequest = serde_json::from_value(serde_json::json!({
            "board": "Ks9d4c7h2s",
            "ranges": ["AA,KK,QQ", "JJ,TT,99", "AKs,AQs,KQs"],
            "starting_pot": 30.0,
            "stacks": [45.0, 45.0, 45.0],
            "sizes": [
                {"bet": "50", "raise": "a"},
                {"bet": "50", "raise": "a"},
                {"bet": "50", "raise": "a"}
            ],
            "seats": ["BB", "CO", "BTN"]
        }))
        .unwrap();
        let _ = build(State(app.clone()), Json(req.clone())).await.unwrap();

        // Lock root (P0 = BB) to 100% check via Range, and P2 (BTN) after Check > Check via Hands + lock_path_own.
        let Json(res) = lock_node(Json(MwLockRequest {
            path: vec![],
            mode: LockMode::Range {
                freqs: vec![1.0, 0.0],
            },
            label: "BB root check".into(),
            lock_path: false,
            lock_path_own: false,
        }))
        .await
        .unwrap();
        assert_eq!(res["history"]["locked_nodes"], 1);

        let Json(res) = lock_node(Json(MwLockRequest {
            path: vec![PathStep::Action { index: 0 }, PathStep::Action { index: 0 }],
            mode: LockMode::Hands {
                edits: vec![HandEdit {
                    combo: "AsQs".into(),
                    freqs: vec![0.0, 1.0],
                }],
            },
            label: "BTN AsQs bet".into(),
            lock_path: false,
            lock_path_own: true,
        }))
        .await
        .unwrap();
        assert_eq!(res["history"]["locked_nodes"], 2);
        assert_eq!(res["history"]["undo"].as_array().unwrap().len(), 2);

        // Verify GET /api/mw/locks, /locks/list, /locks/history, /node.
        let Json(labels) = list_locks().await.unwrap();
        assert_eq!(labels.len(), 2);

        let Json(list) = list_locks_detail().await.unwrap();
        assert_eq!(list.locks.len(), 2);
        assert_eq!(list.locks[1].player, 2);

        let Json(nv) = node(Json(NodeViewRequest {
            path: vec![],
            strategy_only: false,
            also_without_locks: Also::No,
        }))
        .await
        .unwrap();
        assert!(nv.view.locked);
        let light = serde_json::json!({"path": [], "strategy_only": true});
        let Json(bare) = node(Json(serde_json::from_value(light).unwrap()))
            .await
            .unwrap();
        assert!(bare.view.locked);
        let ev = |v: &MwNodeView| v.players[0].hands.iter().any(|h| h.ev.is_some());
        assert!(
            ev(&nv.view) && !ev(&bare.view),
            "the strategy alone has no EVs"
        );

        // Undo & Redo roundtrip.
        let Json(u) = lock_undo().await.unwrap();
        assert_eq!(u["history"]["locked_nodes"], 1);
        assert_eq!(u["history"]["redo"].as_array().unwrap().len(), 1);

        let Json(r) = lock_redo().await.unwrap();
        assert_eq!(r["history"]["locked_nodes"], 2);

        // Simulate running state: mutating lock endpoints must return 409 Conflict,
        // while read-only lock queries still succeed.
        lock_unpoisoned(&MW.status).state = "running".into();
        assert_eq!(
            lock_node(Json(MwLockRequest {
                path: vec![],
                mode: LockMode::Freeze,
                label: String::new(),
                lock_path: false,
                lock_path_own: false,
            }))
            .await
            .unwrap_err()
            .0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            unlock_node(Json(NodeRequest { path: vec![] }))
                .await
                .unwrap_err()
                .0,
            StatusCode::CONFLICT
        );
        assert_eq!(clear_locks().await.unwrap_err().0, StatusCode::CONFLICT);
        assert_eq!(lock_undo().await.unwrap_err().0, StatusCode::CONFLICT);
        assert_eq!(lock_redo().await.unwrap_err().0, StatusCode::CONFLICT);
        assert!(list_locks_detail().await.is_ok());
        lock_unpoisoned(&MW.status).state = "ready".into();

        // Solve on GPU when compiled with gpu feature (else CPU) and verify
        // lock_labels and lock_history survive intact across GPU/CPU solve syncs.
        #[cfg(feature = "card")]
        let engine = if crate::gpu_enabled() { "auto" } else { "cpu" };
        #[cfg(not(feature = "card"))]
        let engine = "cpu";
        let _ = solve(
            State(app.clone()),
            Json(SolveRequest {
                max_iterations: 40,
                target_exploit_pct: 0.0,
                check_every: Some(20),
                engine: Some(engine.into()),
                algorithm: None,
            }),
        )
        .await
        .unwrap();
        for _ in 0..400 {
            let Json(s) = status().await;
            if s.state != "running" {
                assert_eq!(s.state, "done", "solve failed: {}", s.error);
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        // Labels & Undo stack MUST survive GPU adopt_from_gpu syncs!
        let Json(hist) = lock_history().await.unwrap();
        assert_eq!(hist.locked_nodes, 2);
        assert_eq!(hist.undo.len(), 2);
        let Json(labels) = list_locks().await.unwrap();
        assert_eq!(labels.len(), 2);

        // Change a lock after > WARM_CLOCK iterations: stale pre-lock accuracy
        // must be cleared immediately, and saving before re-solve must NOT save
        // the old exploitability.
        let _ = lock_node(Json(MwLockRequest {
            path: vec![],
            mode: LockMode::Range {
                freqs: vec![0.0, 1.0],
            },
            label: "BB root bet".into(),
            lock_path: false,
            lock_path_own: false,
        }))
        .await
        .unwrap();
        let Json(stale_st) = status().await;
        assert!(stale_st.locks_moved);
        assert!(stale_st.history.is_empty());
        assert_eq!(stale_st.exploit_pct, 0.0);
        let pre_resolve_save = format!("mw_lock_stale_{}", std::process::id());
        let _ = save(Json(NameRequest {
            name: pre_resolve_save.clone(),
        }))
        .await
        .unwrap();
        let pre_path = save_path(&pre_resolve_save).unwrap();
        let pre_hdr =
            solver::multiway::save::peek(std::fs::File::open(&pre_path).unwrap()).unwrap();
        let _ = std::fs::remove_file(&pre_path);
        assert!(
            pre_hdr.exploit_pct_pot.is_none(),
            "must not save stale pre-lock exploitability"
        );
        assert_eq!(pre_hdr.locks_moved, Some(true));

        // max_iterations == 0 after a lock change must NOT rewind iteration to WARM_CLOCK.
        let _ = solve(
            State(app.clone()),
            Json(SolveRequest {
                max_iterations: 0,
                target_exploit_pct: 0.0,
                check_every: Some(25),
                engine: Some(engine.into()),
                algorithm: None,
            }),
        )
        .await
        .unwrap();
        for _ in 0..400 {
            let Json(s) = status().await;
            if s.state != "running" {
                assert_eq!(s.state, "done");
                assert_eq!(s.iteration, 40, "0-iter check must not rewind iteration");
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        // Now re-solve with positive budget: restarts at WARM_CLOCK (20) + 25 = 45,
        // and increments `solves` so Browse clears its stale-solve banner.
        let solves_before = status().await.0.solves;
        let _ = solve(
            State(app.clone()),
            Json(SolveRequest {
                max_iterations: 25,
                target_exploit_pct: 0.0,
                check_every: Some(25),
                engine: Some(engine.into()),
                algorithm: None,
            }),
        )
        .await
        .unwrap();
        let mut final_st = MwStatus::default();
        for _ in 0..400 {
            let Json(s) = status().await;
            if s.state != "running" {
                final_st = s;
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert_eq!(
            final_st.state, "done",
            "re-solve failed: {}",
            final_st.error
        );
        assert_eq!(final_st.iteration, solver::warm::WARM_CLOCK + 25);
        assert_eq!(final_st.solves, solves_before + 1);
        assert!(!final_st.locks_moved);

        // Stale session generation rejected with 409 Conflict (both before and
        // after lock edit).
        let cur_gen = lock_unpoisoned(&MW.status).session_gen;
        assert_eq!(
            reject_if_stale_or_running(cur_gen.wrapping_sub(1))
                .unwrap_err()
                .0,
            StatusCode::CONFLICT
        );
        {
            let solver_arc = session_solver().unwrap();
            let s = lock_unpoisoned(&solver_arc);
            assert_eq!(
                sync_status_after_lock_edit(&s, cur_gen.wrapping_sub(1), true, true)
                    .unwrap_err()
                    .0,
                StatusCode::CONFLICT
            );
        }

        // R2-05: At iteration <= WARM_CLOCK, solve(max_iterations=0) must NOT
        // clear locks_moved.
        let mut req_short = req.clone();
        req_short.board = "Ks9d4c7h2s".into();
        let _ = build(State(app.clone()), Json(req_short.clone()))
            .await
            .unwrap();
        let _ = solve(
            State(app.clone()),
            Json(SolveRequest {
                max_iterations: 5,
                target_exploit_pct: 0.0,
                check_every: Some(5),
                engine: Some("cpu".into()),
                algorithm: None,
            }),
        )
        .await
        .unwrap();
        for _ in 0..200 {
            if status().await.0.state != "running" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let _ = lock_node(Json(MwLockRequest {
            path: vec![],
            mode: LockMode::Range {
                freqs: vec![0.4, 0.6],
            },
            label: "early-lock".into(),
            lock_path: false,
            lock_path_own: false,
        }))
        .await
        .unwrap();
        assert!(status().await.0.locks_moved);
        let _ = solve(
            State(app.clone()),
            Json(SolveRequest {
                max_iterations: 0,
                target_exploit_pct: 0.0,
                check_every: Some(5),
                engine: Some("cpu".into()),
                algorithm: None,
            }),
        )
        .await
        .unwrap();
        for _ in 0..200 {
            if status().await.0.state != "running" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            status().await.0.locks_moved,
            "0-iter solve at iter <= WARM_CLOCK must keep locks_moved=true"
        );
        assert!(lock_unpoisoned(&session_solver().unwrap()).locks_moved());

        // R2-02: Real concurrent race: hold old solver mutex (as SAVE does),
        // call solve(), replace session via install() (as BUILD does), release
        // old solver mutex -> solve() MUST return 409 and NOT start on spot B.
        let old_solver = session_solver().unwrap();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let _g = lock_unpoisoned(&old_solver);
            let _ = locked_tx.send(());
            let _ = release_rx.recv();
        });
        locked_rx.recv().unwrap();
        let app_race = app.clone();
        let solve_fut = tokio::spawn(async move {
            solve(
                State(app_race),
                Json(SolveRequest {
                    max_iterations: 10,
                    target_exploit_pct: 0.0,
                    check_every: Some(10),
                    engine: Some("cpu".into()),
                    algorithm: Some("pcfr+".into()),
                }),
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        // Replace session with a fresh spot B while solve() is blocked waiting on A.
        let cfg_b = spot_config(&req_short).unwrap();
        let sp_b = Arc::new(MwSpot::new(cfg_b).unwrap());
        let info_b = tree_info(&sp_b, 0.0);
        let solver_b = MwSolver::new(sp_b, Storage::Compressed);
        install(solver_b, info_b, "ready", Some(req_short), None, false);
        let _ = release_tx.send(());
        holder.join().unwrap();
        let race_res = solve_fut.await.unwrap();
        assert_eq!(
            race_res.unwrap_err().0,
            StatusCode::CONFLICT,
            "solve blocked on replaced session A must return 409, not solve B"
        );
        let st_b = status().await.0;
        assert_eq!(st_b.state, "ready");
        assert_eq!(st_b.solves, 0);
        assert_eq!(
            lock_unpoisoned(&session_solver().unwrap()).algo,
            Algorithm::Dcfr
        );

        // Restore original locked session for Save + Load + Unlock + Clear checks.
        let _ = build(State(app.clone()), Json(req.clone())).await.unwrap();
        let _ = lock_node(Json(MwLockRequest {
            path: vec![],
            mode: LockMode::Range {
                freqs: vec![0.5, 0.5],
            },
            label: "root-50-50".into(),
            lock_path: false,
            lock_path_own: false,
        }))
        .await
        .unwrap();
        let _ = lock_node(Json(MwLockRequest {
            path: vec![PathStep::Action { index: 0 }, PathStep::Action { index: 0 }],
            mode: LockMode::Range {
                freqs: vec![0.2, 0.8],
            },
            label: "btn-20-80".into(),
            lock_path: false,
            lock_path_own: false,
        }))
        .await
        .unwrap();
        let _ = solve(
            State(app.clone()),
            Json(SolveRequest {
                max_iterations: 25,
                target_exploit_pct: 0.0,
                check_every: Some(25),
                engine: Some("cpu".into()),
                algorithm: None,
            }),
        )
        .await
        .unwrap();
        for _ in 0..200 {
            if status().await.0.state != "running" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Save + Load roundtrip preserves locks and labels cleanly.
        let save_name = format!("mw_lock_test_{}", std::process::id());
        let _ = save(Json(NameRequest {
            name: save_name.clone(),
        }))
        .await
        .unwrap();
        let path = save_path(&save_name).unwrap();
        let loaded_st = load(
            State(app.clone()),
            Json(NameRequest {
                name: save_name.clone(),
            }),
        )
        .await
        .unwrap()
        .0;
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded_st.iteration, 25);
        // SOLVE once more goes on from that answer: until something newer is
        // measured (here at STOP) the status says how good that one is
        assert!(loaded_st.exploit_pct > 0.0);
        assert_eq!(loaded_st.shown_pct, Some(loaded_st.exploit_pct));
        let _ = solve(
            State(app.clone()),
            Json(SolveRequest {
                max_iterations: 100_000,
                target_exploit_pct: 0.0,
                check_every: Some(100_000),
                engine: Some("cpu".into()),
                algorithm: None,
            }),
        )
        .await
        .unwrap();
        assert_eq!(status().await.0.shown_pct, loaded_st.shown_pct);
        let _ = stop().await;
        let Json(loaded_labels) = list_locks().await.unwrap();
        assert_eq!(loaded_labels.len(), 2);

        // Unlock & Clear all locks.
        let Json(u) = unlock_node(Json(NodeRequest { path: vec![] }))
            .await
            .unwrap();
        assert_eq!(u["removed"], true);
        assert_eq!(u["history"]["locked_nodes"], 1);

        let Json(c) = clear_locks().await.unwrap();
        assert_eq!(c["removed"], 1);
        assert_eq!(c["history"]["locked_nodes"], 0);

        drop_session();
    }
}

#[cfg(test)]
mod profile_lock_api_tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use serde_json::{json, Value};
    use tower::ServiceExt;

    const MODELS: &str = "/api/mw/profile_locks";

    /// One request to the routes, as the page sends it: without a body when
    /// there is nothing to say. The answer is JSON, or the text of an error.
    async fn ask(app: &Router, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let req = Request::builder().method(method).uri(path);
        let req = match body {
            Value::Null => req.body(Body::empty()),
            body => req
                .header("content-type", "application/json")
                .body(Body::from(body.to_string())),
        };
        let reply = app.clone().oneshot(req.unwrap()).await.unwrap();
        let status = reply.status();
        let bytes = to_bytes(reply.into_body(), 16 << 20).await.unwrap();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        let out = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (status, out)
    }

    async fn ok(app: &Router, method: &str, path: &str, body: Value) -> Value {
        let (status, out) = ask(app, method, path, body).await;
        assert_eq!(status, StatusCode::OK, "{method} {path}: {out}");
        out
    }

    /// The decisions the models hold by player, and the user's own locks.
    async fn on(app: &Router) -> (Value, usize) {
        let list = ok(app, "GET", "/api/mw/locks/list", Value::Null).await;
        (
            list["profile"].clone(),
            list["locks"].as_array().unwrap().len(),
        )
    }

    async fn solve(app: &Router) -> Value {
        let rounds = json!({"max_iterations": 10, "target_exploit_pct": 0, "engine": "cpu"});
        ok(app, "POST", "/api/mw/solve", rounds).await;
        for _ in 0..1000 {
            let st = ok(app, "GET", "/api/mw/status", Value::Null).await;
            if st["state"] != "running" {
                assert_eq!(st["state"], "done", "{st}");
                return st;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the solve does not end");
    }

    async fn build(app: &Router) {
        let sizes = json!({"bet": "50", "raise": "a"});
        let spot = json!({
            "board": "Ks9d4c7h2s",
            "ranges": ["AA,KK,QQ,99,AQs", "JJ,TT,99,KQs,AKo", "AKs,AQs,KQs,QQ,77"],
            "starting_pot": 30,
            "stacks": [45, 45, 45],
            "sizes": [sizes, sizes, sizes],
            "seats": ["BB", "CO", "BTN"]
        });
        ok(app, "POST", "/api/mw/spot", spot).await;
    }

    fn nit() -> Value {
        json!({"cbet": [30, 25, 20], "fold_to_bet": [75, 75, 75], "raise_bet": 3, "donk": 5})
    }

    fn whale() -> Value {
        json!({"cbet": [40, 35, 30], "fold_to_bet": [15, 18, 20], "raise_bet": 4,
               "donk": 10, "lead": 8, "stab": 45, "bet_pct": 60})
    }

    #[tokio::test]
    async fn two_players_get_a_model_each_and_lose_it_alone() {
        let _guard = MW_TEST_LOCK.lock().await;
        drop_session();
        let app = routes().with_state(Arc::new(AppState::default()));
        let first = json!({"player": 0, "stats": nit(), "aggressor": 1, "name": " Nit "});
        let second =
            json!({"player": 2, "stats": whale(), "aggressor": 1, "pot_type": "single_raised"});

        let (status, why) = ask(&app, "POST", MODELS, first.clone()).await;
        assert_eq!(
            (status, why),
            (StatusCode::BAD_REQUEST, "no 3-way spot built yet".into())
        );
        build(&app).await;
        let (status, why) = ask(&app, "POST", MODELS, first.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            why.as_str().unwrap().starts_with("solve the spot first"),
            "{why}"
        );
        assert_eq!(on(&app).await, (json!([0, 0, 0]), 0));

        // one player: what was asked for is what they do, and the accuracy of
        // the solve before is no longer shown
        let free = solve(&app).await;
        assert!(free["exploit_pct"].as_f64().unwrap() > 0.0);
        let out = ok(&app, "POST", MODELS, first.clone()).await;
        let one = out["locked"].as_u64().unwrap();
        assert!(one > 0);
        let rows = out["rows"].as_array().unwrap();
        assert!(
            rows.iter().any(|r| r["label"] == "river fold vs bet"),
            "{out}"
        );
        for r in rows {
            let [target, achieved] = ["target", "achieved"].map(|k| r[k].as_f64().unwrap());
            assert!((target - achieved).abs() < 1.0, "{r}");
        }
        assert!(
            out.get("root_evidence").is_none(),
            "as heads-up without contexts"
        );
        assert_eq!(out["history"]["undo"], json!(["Profile locks · BB = Nit"]));
        assert_eq!(out["history"]["profile_players"], json!([0]));
        assert_eq!(out["history"]["locked_nodes"], one);
        let st = ok(&app, "GET", "/api/mw/status", Value::Null).await;
        assert_eq!(st["locks_moved"], true);
        assert_eq!(
            (&st["shown_pct"], &st["history"]),
            (&Value::Null, &json!([]))
        );
        let vram = |st: &Value| st["tree"]["vram_mb"].as_f64().unwrap();
        assert!(
            vram(&st) > vram(&free) || vram(&free) == 0.0,
            "0 without a card"
        );

        // a second one, and a lock of the user's own on the third player
        let out = ok(&app, "POST", MODELS, second.clone()).await;
        let two = out["locked"].as_u64().unwrap();
        assert_eq!(out["history"]["profile_players"], json!([0, 2]));
        assert_eq!(out["history"]["undo"][0], "Profile locks · BTN");
        let mine = json!({"path": [{"type": "action", "index": 0}],
                          "mode": {"kind": "range", "freqs": [0.5, 0.5]}});
        let out = ok(&app, "POST", "/api/mw/lock", mine).await;
        assert_eq!(out["history"]["profile_players"], json!([0, 2]));
        assert_eq!(on(&app).await, (json!([one, 0, two]), 1));

        // the solve answers them, and they stay on
        let st = solve(&app).await;
        assert_eq!(
            (&st["locks_moved"], &st["iteration"]),
            (&json!(false), &json!(20))
        );
        assert_eq!(on(&app).await, (json!([one, 0, two]), 1));
        // the same model once more is no change: nothing to undo or to solve
        let out = ok(&app, "POST", MODELS, first).await;
        assert_eq!(out["locked"], one);
        assert_eq!(out["history"]["undo"].as_array().unwrap().len(), 3);
        let st = ok(&app, "GET", "/api/mw/status", Value::Null).await;
        assert_eq!(st["locks_moved"], false);
        assert_ne!(st["history"], json!([]));

        // off for one player, by the query or by a body, and back again
        for (path, body, player, label) in [
            (
                format!("{MODELS}?player=0"),
                Value::Null,
                0usize,
                "Clear profile locks · BB",
            ),
            (
                MODELS.into(),
                json!({"player": 2}),
                2,
                "Clear profile locks · BTN",
            ),
        ] {
            let mut left = json!([one, 0, two]);
            let went = left[player].take();
            left[player] = json!(0);
            let out = ok(&app, "DELETE", &path, body).await;
            assert_eq!(out["cleared"], went);
            assert_eq!(out["history"]["undo"][0], label);
            assert_eq!(out["history"]["profile_players"], json!([2 - player]));
            assert_eq!(on(&app).await, (left.clone(), 1));
            let out = ok(&app, "POST", "/api/mw/locks/undo", Value::Null).await;
            assert_eq!(out["label"], label);
            assert_eq!(out["history"]["profile_players"], json!([0, 2]));
            assert_eq!(on(&app).await, (json!([one, 0, two]), 1));
            ok(&app, "POST", "/api/mw/locks/redo", Value::Null).await;
            assert_eq!(on(&app).await, (left, 1));
            ok(&app, "POST", "/api/mw/locks/undo", Value::Null).await;
        }

        // with nobody named, all of them: no body, and what a page may send
        // for one. The user's own lock stays.
        for body in [Value::Null, json!({}), json!({"player": null})] {
            let out = ok(&app, "DELETE", MODELS, body).await;
            assert_eq!(out["cleared"], one + two);
            assert_eq!(out["history"]["undo"][0], "Clear profile locks");
            assert_eq!(out["history"]["profile_players"], json!([]));
            assert_eq!(on(&app).await, (json!([0, 0, 0]), 1));
            let out = ok(&app, "DELETE", MODELS, Value::Null).await;
            assert_eq!(out["cleared"], 0);
            assert_eq!(
                out["history"]["undo"][0], "Clear profile locks",
                "no second entry"
            );
            ok(&app, "POST", "/api/mw/locks/undo", Value::Null).await;
            assert_eq!(on(&app).await, (json!([one, 0, two]), 1));
        }
        ok(&app, "POST", "/api/mw/locks/clear", Value::Null).await;
        let st = ok(&app, "GET", "/api/mw/status", Value::Null).await;
        assert_eq!(vram(&st), vram(&free));
        drop_session();
    }

    #[tokio::test]
    async fn a_refused_request_leaves_the_models_as_they_are() {
        let _guard = MW_TEST_LOCK.lock().await;
        drop_session();
        let app = routes().with_state(Arc::new(AppState::default()));
        build(&app).await;
        solve(&app).await;
        let good = json!({"player": 1, "stats": nit(), "aggressor": 1});
        ok(&app, "POST", MODELS, good.clone()).await;
        let before = on(&app).await;

        let with = |key: &str, value: Value| {
            let mut req = good.clone();
            req[key] = value;
            req
        };
        let mut over = nit();
        over["lead"] = json!(101);
        let mut bad_cbet = nit();
        bad_cbet["cbet"] = json!([150, 20, 20]);
        let mut bad_fold = nit();
        bad_fold["fold_to_bet"] = json!([50, 50, -5]);
        let mut bad_raise = nit();
        bad_raise["raise_bet"] = json!(-1);
        let mut bad_donk = nit();
        bad_donk["donk"] = json!(250);
        let query = |q: &str| format!("{MODELS}?{q}");
        for (method, path, body) in [
            ("POST", MODELS.into(), with("player", json!(3))),
            ("POST", MODELS.into(), with("player", json!(u64::MAX))),
            ("POST", MODELS.into(), with("aggressor", json!(3))),
            ("POST", MODELS.into(), with("stats", over)),
            ("POST", MODELS.into(), with("stats", bad_cbet)),
            ("POST", MODELS.into(), with("stats", bad_fold)),
            ("POST", MODELS.into(), with("stats", bad_raise)),
            ("POST", MODELS.into(), with("stats", bad_donk)),
            ("DELETE", query("player=3"), Value::Null),
            ("DELETE", MODELS.into(), json!({"player": 3})),
            // none of these may end up as "all players"
            ("DELETE", query("player="), Value::Null),
            ("DELETE", query("seat=0"), Value::Null),
            ("DELETE", MODELS.into(), json!({"seat": 0})),
            ("DELETE", MODELS.into(), json!("player 0")),
            ("DELETE", MODELS.into(), json!([])),
            ("DELETE", query("player=0"), json!({"player": 1})),
        ] {
            let (status, why) = ask(&app, method, &path, body.clone()).await;
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "{method} {path} {body}: {why}"
            );
        }
        // a name that is not known is not passed over (422, as heads-up)
        let (status, why) = ask(&app, "POST", MODELS, with("agressor", json!(0))).await;
        assert!(status.is_client_error(), "{why}");

        lock_unpoisoned(&MW.status).state = "running".into();
        for (method, body) in [("POST", good.clone()), ("DELETE", Value::Null)] {
            let (status, why) = ask(&app, method, MODELS, body).await;
            assert_eq!(status, StatusCode::CONFLICT, "{method}: {why}");
        }
        assert_eq!(on(&app).await, before, "looking is allowed meanwhile");
        lock_unpoisoned(&MW.status).state = "done".into();

        let history = ok(&app, "GET", "/api/mw/locks/history", Value::Null).await;
        assert_eq!(history["undo"], json!(["Profile locks · CO"]));
        assert_eq!(history["profile_players"], json!([1]));
        drop_session();
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use solver::{query::LockMode, tree::parse_sizes};

    /// A turn solved on the processor, then once more, with locks set in
    /// between or not and with somebody looking at the second solve or not:
    /// the status and three decisions at the end, and how often it was looked at.
    fn solved(look: bool, lock: bool) -> (MwStatus, Vec<String>, usize) {
        let bets = parse_sizes("66").unwrap();
        let spot = MwSpot::new(MwSpotConfig {
            // spades and diamonds are alike here: a look fills the twin branches
            board: "Kh9h5h2c".into(),
            ranges: ["AA,KQs,QJs,99", "KK,QQ,AKs,JTs", "JJ-99,AQs,T9s"].map(String::from),
            tree: MwTreeConfig::uniform(30.0, 45.0, &bets, &bets),
            seats: None,
        })
        .unwrap();
        let solver = Arc::new(Mutex::new(MwSolver::new(
            Arc::new(spot),
            Storage::Compressed,
        )));
        let status = Arc::new(Mutex::new(MwStatus::default()));
        let solve = || {
            let [stop, discard] = [(); 2].map(|_| Arc::new(AtomicBool::new(false)));
            let (solver, status) = (solver.clone(), status.clone());
            let req = SolveRequest {
                max_iterations: 24, // (a lock restarts a solve of more than 20)
                target_exploit_pct: 0.0,
                check_every: None,
                engine: None,
                algorithm: None,
            };
            std::thread::spawn(move || run(solver, stop, discard, status, 0, req, "cpu".into()))
        };
        assert_eq!(solve().join().unwrap(), Ok("done"));

        let river = |card: &str| {
            let mut path = vec![PathStep::Action { index: 0 }; NP];
            path.push(PathStep::Card { card: card.into() });
            path
        };
        let paths = [vec![], river("3s"), river("3d")];
        if lock {
            let mut s = lock_unpoisoned(&solver);
            for path in &paths[..2] {
                let freqs = vec![0.25, 0.75];
                s.lock_node(path, LockMode::Range { freqs }, "x".into())
                    .unwrap();
            }
        }
        let view = || {
            let mut s = handler_lock(&solver);
            s.ensure_symmetric();
            let read = |path: &Vec<PathStep>| node_view(&s, path).unwrap();
            (paths.iter().map(read))
                .map(|view| serde_json::to_string(&view).unwrap())
                .collect::<Vec<_>>()
        };
        let again = solve();
        let mut looks = 0;
        while !again.is_finished() {
            if look {
                view();
                looks += 1;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(again.join().unwrap(), Ok("done"));
        let st = lock_unpoisoned(&status).clone();
        (st, view(), looks)
    }

    #[test]
    fn looking_at_a_running_solve_changes_nothing_in_it() {
        for lock in [false, true] {
            let (alone, untouched, _) = solved(false, lock);
            let (watched, nodes, looks) = solved(true, lock);
            assert!(looks > 1);
            assert_eq!(nodes[0].contains(r#""locked":true"#), lock);
            assert_eq!(watched.iteration, alone.iteration);
            assert_eq!(watched.exploit_pct, alone.exploit_pct);
            assert!(nodes == untouched, "the same solve to the last digit");
            assert_eq!(watched.shown_pct, Some(watched.exploit_pct));
        }
    }
}
