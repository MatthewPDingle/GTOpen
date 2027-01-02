//! Local web server hosting the solver and the browser UI.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

use axum::{
    extract::{Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use solver::{
    cfr::{Algorithm, Solver},
    check_plan::{CheckPlan, POSTFLOP_EVERY, PREFLOP_EVERY},
    game::{Spot, SpotConfig},
    preflop::REFRESH_EVERY,
    query::PathStep,
    range::Range,
    store::Storage,
    tree::{parse_sizes, StreetSizing, TreeConfig},
};

type ApiError = (StatusCode, String);

#[cfg(any(feature = "card", all(feature = "metal", target_os = "macos"), test))]
use solver::check_plan::CopyPace;
use solver::preflop::sample_steps::SampleSteps;

#[cfg_attr(not(feature = "card"), allow(dead_code))]
mod card;
#[cfg(feature = "gpu")]
mod card_ready;
mod hands;
#[cfg(all(feature = "metal", target_os = "macos", not(feature = "card")))]
mod metal;
#[cfg(all(feature = "metal", target_os = "macos", not(feature = "card")))]
mod metal_preflop;
mod multiway4_api;
mod multiway_api;
mod other_sites;
mod page_files;
mod pipeline;
mod practice;
mod practice_flops;
mod practice_three;
mod preflop_locks;
use preflop_locks::*;
mod preflop_saved;
use preflop_saved::PfSave;
mod rangelab;
mod report_card;
mod report_combos;
mod report_queue;
mod resize;
mod river_sizes;
mod saves;
mod share;
mod subgame_api;
mod sweep;
mod three_reports;
mod time_left;
mod version;
mod why;
mod why_three;
mod without_locks;
use solver::without_locks::KeepsPlay;
use without_locks::{both, Also, WithoutLocks, GONE};

#[cfg(all(
    test,
    any(feature = "card", all(feature = "metal", target_os = "macos"))
))]
mod card_lock_tests;
#[cfg(all(test, feature = "card"))]
mod report_tests;

#[cfg(all(test, feature = "metal", target_os = "macos", not(feature = "card")))]
mod metal_preflop_tests;
#[cfg(all(test, feature = "metal", target_os = "macos", not(feature = "card")))]
mod metal_tests;

#[cfg(test)]
mod evidence_tests;
#[cfg(test)]
mod multiway4_tests;
#[cfg(test)]
mod preflop_preview_tests;

#[cfg(test)]
mod browse_live_tests;
#[cfg(test)]
mod postflop_context_tests;
#[cfg(test)]
mod preflop_lock_tests;
#[cfg(test)]
mod preflop_memory_tests;
#[cfg(test)]
mod preflop_stop_tests;
#[cfg(test)]
mod preflop_trust_tests;
#[cfg(test)]
mod resolve_tests;
#[cfg(test)]
mod save_resume_tests;
#[cfg(test)]
mod stop_tests;
#[cfg(test)]
mod time_left_tests;
#[cfg(test)]
mod trust_tests;
#[cfg(test)]
mod without_locks_tests;

fn bad_request(msg: impl Into<String>) -> ApiError {
    (StatusCode::BAD_REQUEST, msg.into())
}

/// Maximum character length for user-supplied save/report/profile/scenario names.
pub(crate) const MAX_SAVE_NAME_CHARS: usize = 100;

/// The file `<dir>/<clean>.<ext>` of a name the user gave (`clean`: without the
/// characters a file name cannot have), or what is wrong with the name. A file
/// that is there already keeps a name over the limit: it could be given before
/// there was one, and must still be opened and deleted.
pub(crate) fn named_file(
    dir: impl AsRef<std::path::Path>,
    clean: &str,
    ext: &str,
) -> Result<std::path::PathBuf, String> {
    if is_windows_reserved(clean) {
        return Err(format!(
            "Windows keeps the name \"{clean}\" for itself: pick another one"
        ));
    }
    let path = dir.as_ref().join(format!("{clean}.{ext}"));
    if clean.chars().count() > MAX_SAVE_NAME_CHARS && !path.exists() {
        return Err(format!(
            "that name is too long ({MAX_SAVE_NAME_CHARS} characters at most)"
        ));
    }
    Ok(path)
}

/// True if `name` (before its first `.`, trimmed of trailing spaces,
/// case-insensitively) is a Windows reserved device name (`CON`, `PRN`, `AUX`,
/// `NUL`, `COM1`-`COM9`, `LPT1`-`LPT9`).
pub(crate) fn is_windows_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end();
    match stem.as_bytes() {
        [a, b, c] => matches!(
            [
                a.to_ascii_lowercase(),
                b.to_ascii_lowercase(),
                c.to_ascii_lowercase()
            ],
            [b'c', b'o', b'n'] | [b'p', b'r', b'n'] | [b'a', b'u', b'x'] | [b'n', b'u', b'l']
        ),
        [a, b, c, d] => {
            matches!(
                [
                    a.to_ascii_lowercase(),
                    b.to_ascii_lowercase(),
                    c.to_ascii_lowercase()
                ],
                [b'c', b'o', b'm'] | [b'l', b'p', b't']
            ) && matches!(d, b'1'..=b'9')
        }
        _ => false,
    }
}

/// Before one of the user's files is read: it may have been deleted since the
/// page listed it, and the system's words for that ("os error 2") say nothing
/// to a player.
fn still_there(path: &std::path::Path, name: &str) -> Result<(), ApiError> {
    match path.is_file() {
        true => Ok(()),
        false => Err(bad_request(format!("\"{name}\" is not there any more"))),
    }
}

/// Deletes one of the user's files. One that is gone already is no fault.
fn delete_file(path: &std::path::Path) -> Result<(), ApiError> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(bad_request(not_deleted(&e))),
        _ => Ok(()),
    }
}

/// Why a file is still there. Windows keeps one that another program has open,
/// and its words for that ("os error 32") say nothing to a player.
fn not_deleted(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(32) => "another program has this file open, a virus scanner or a backup for example: \
                     try again in a moment"
            .into(),
        _ => e.to_string(),
    }
}

/// Human-readable panic payload (panics carry a `&str` or `String`).
fn panic_msg(p: &(dyn std::any::Any + Send)) -> &str {
    p.downcast_ref::<&str>()
        .copied()
        .or_else(|| p.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("unknown panic")
}

/// Lock a mutex even if a panicking task poisoned it. The unwind guards
/// below MUST be able to clear their `running` state no matter where the
/// panic hit, and every solver lock goes through here too: a panic inside a
/// browse handler's blocking closure used to poison the solver mutex, and
/// the next handler that unwrapped it while holding the session guard then
/// poisoned the SESSION mutex — after which every endpoint died until a
/// restart. The solver state after a browse panic is a read-side state; a
/// recovered guard is far better than a wedged server.
fn lock_unpoisoned<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(poisoned) => {
            m.clear_poison();
            poisoned.into_inner()
        }
    }
}

/// Handlers waiting on the preflop solver mutex. The solve worker holds
/// that mutex for a whole iteration and re-takes it immediately, and std's
/// mutex is not fair (a woken waiter loses to the re-locking worker on
/// Windows and Linux alike), so browse/export requests starved for minutes
/// — and, queued in the browser's per-host connection limit, took the
/// status polls down with them. Handlers lock through `pf_solver_lock`; the
/// worker yields to registered waiters between iterations.
static PF_WAITERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Those of them that wait for the EV chart. A chart being worked out gives
/// way to every other handler, but not to a second chart (another window).
static PF_ASIDE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn pf_solver_lock(
    m: &Mutex<solver::preflop::PreflopSolver>,
) -> std::sync::MutexGuard<'_, solver::preflop::PreflopSolver> {
    PF_WAITERS.fetch_add(1, Ordering::SeqCst);
    let g = lock_unpoisoned(m);
    PF_WAITERS.fetch_sub(1, Ordering::SeqCst);
    g
}

/// Worker side of the handoff: with the solver unlocked, give every waiting
/// handler a chance to take it (bounded: a handler that never wakes cannot
/// stall the solve).
fn pf_yield_to_waiters() {
    for _ in 0..200 {
        if PF_WAITERS.load(Ordering::SeqCst) == 0 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// The same handoff for the two-player postflop solver: Browse is open while
/// its solve runs. Handlers lock through `browse_lock`; the CPU solve gives
/// way to them between rounds (`yield_to_browse`). Without it one node of a
/// flop being solved on the CPU was answered only when the solve ended.
static BROWSE_WAITERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub(crate) fn browse_lock(m: &Mutex<Solver>) -> std::sync::MutexGuard<'_, Solver> {
    BROWSE_WAITERS.fetch_add(1, Ordering::SeqCst);
    let g = lock_unpoisoned(m);
    BROWSE_WAITERS.fetch_sub(1, Ordering::SeqCst);
    g
}

fn yield_to_browse() {
    for _ in 0..200 {
        if BROWSE_WAITERS.load(Ordering::SeqCst) == 0 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

#[derive(Default)]
struct AppState {
    session: Mutex<Option<Session>>,
    /// How many two-player spots were opened, counted while `session` is held.
    /// Practice names the open one by it: the place of a solve in memory would
    /// not do, since the next solve often gets it.
    opened: std::sync::atomic::AtomicU64,
    /// Held by whoever ends a postflop solve until it has ended: a new spot
    /// waits for that, as the solve still writes into the status they share.
    /// It can take many seconds (one more accuracy check), so it is not
    /// `session`, which every request needs for a moment, on one of the few
    /// threads that answer the page.
    ending: Mutex<()>,
    /// Set while the postflop session is being replaced: a solve stopped for
    /// that skips its last exploitability measurement, which nobody would read.
    discard_solve: AtomicBool,
    status: Mutex<StatusInfo>,
    preflop: Mutex<Option<PreflopSession>>,
    #[cfg(test)]
    pf_test_dir: std::sync::OnceLock<Arc<PfTestDir>>,
    report: Mutex<ReportStatus>,
    report_stop: Arc<AtomicBool>,
    /// The most recently queried reports' per-board line summaries, parsed
    /// once (a 184-flop report is ~100 MB of JSON on disk). Holds two, most
    /// recent last, so comparing two reports doesn't reload them in turn.
    report_cache: Mutex<Vec<Arc<LoadedReport>>>,
    /// Reports waiting for the running one to end, and the library's pace
    /// (seconds per flop) for time estimates.
    report_queue: report_queue::ReportQueue,
    /// Browse's WHY view: the request being worked on and finished ones.
    why: why::WhyState,
    /// Browse's "other bet sizes": the newest request and its solved menus.
    resize: resize::ResizeState,
    /// My Hands: the run that checks played hands against their flop solves.
    hands: hands::HandsState,
    /// Practice on a new flop every hand: the round and its solved flops.
    flops: practice_flops::FlopsState,
    /// SHARE SOLVES: the opt-in gift of studied flops to the public pool.
    share: share::ShareState,
}

/// A report's per-board line summaries (see solver::report), in memory.
struct LoadedReport {
    name: String,
    /// Players of the report's spot: 2 or 3.
    players: usize,
    flops: Vec<FlopLines>,
}

struct FlopLines {
    board: String,
    weight: u32,
    exploit_pct: f64,
    lines: std::collections::HashMap<String, solver::report::LineSummary>,
}

#[derive(Clone, Serialize, Default)]
struct ReportStatus {
    running: bool,
    name: String,
    done: usize,
    total: usize,
    board: String,
    /// Within-board progress of a size sweep, e.g. "size 50% (3/5)".
    step: String,
    error: String,
    seconds: f64,
    /// Reports waiting for this one to end, next first. Filled in by
    /// `/api/reports/status` only.
    queue: Vec<report_queue::QueueEntry>,
    /// Active size sweep's per-size variant report names (internal only).
    #[serde(skip)]
    variants: Vec<String>,
}

impl ReportStatus {
    /// Whether the run described here writes the report called `name`: its
    /// own, or the one of a size of a size sweep.
    fn writes(&self, name: &str) -> bool {
        same_report(name, &self.name) || self.variants.iter().any(|v| same_report(name, v))
    }
}

struct PreflopSession {
    solver: Arc<Mutex<solver::preflop::PreflopSolver>>,
    /// STOP: the solve ends after one last accuracy check on the strategies
    /// it stops with.
    stop: Arc<AtomicBool>,
    /// Set with `stop` when the session is going away (`halt`): the worker
    /// then skips that last check, and cuts short one that is running.
    abandon: Arc<AtomicBool>,
    status: Arc<Mutex<PreflopStatus>>,
    /// Solve worker thread, if one was ever started. Always joined before the
    /// session is replaced — pf_stop_and_join up front, and pf_install_session
    /// at swap time for a worker that raced in while the build/load ran with
    /// the mutex free — so no zombie solve keeps burning the rayon pool or
    /// holding VRAM into the next session.
    worker: Option<std::thread::JoinHandle<()>>,
}

impl PreflopSession {
    /// Stop a running solve for good, without its last accuracy check: the
    /// session is being replaced, so nobody will read the number.
    fn halt(&self) {
        self.abandon.store(true, Ordering::Relaxed);
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Serialize, Default)]
struct PreflopStatus {
    #[serde(flatten)]
    locks: PfLockState,
    /// A pending lock edit or save reserves the current game.
    #[serde(skip)]
    writing: bool,
    /// The save this game was last written to or opened from.
    #[serde(skip)]
    save: Option<PfSave>,
    /// The name of that save as long as the game in it is this one (filled in
    /// when the status is read), else null.
    saved: Option<String>,
    /// Opened from a save and not solved since.
    opened: bool,
    /// "idle" | "running" | "done" | "stopped"
    state: String,
    /// While running: "waiting" (for a stopped solve to give the graphics
    /// card back), "starting" (an AMD card shows first that it is right),
    /// "iterating", "publishing", "measuring" (the
    /// best-response accuracy pass — long on big trees; the UI explains the
    /// pause) or "final_check" (that pass as the last act of a stopped solve).
    #[serde(default)]
    phase: String,
    /// True from the STOP request until the solve has ended (filled in by
    /// the status handler from the session's stop flag).
    #[serde(default)]
    stopping: bool,
    /// True while the preflop solve runs on the GPU.
    #[serde(default)]
    gpu: bool,
    /// Why it isn't on the GPU (fallback reason), when applicable.
    #[serde(default)]
    gpu_note: String,
    iteration: u32,
    /// Latest coherent CPU strategy snapshot available to node/export handlers.
    published_iteration: u32,
    /// The gap belongs to this snapshot, not the live iteration counter.
    accuracy_iteration: Option<u32>,
    target_gap: Option<f64>,
    /// About how many seconds the running solve still takes (`time_left.rs`),
    /// worked out when the status is read from the accuracy checks so far.
    /// None while nobody can say.
    left_secs: Option<f64>,
    #[serde(skip)]
    run: time_left::Run,
    /// How the last solve read the sample deals.
    #[serde(skip)]
    sample_steps: Option<SampleSteps>,
    #[serde(skip)]
    checks: Vec<time_left::Check>,
    /// When the round of `iteration` was over.
    #[serde(skip)]
    round_at: Option<std::time::Instant>,
    stop_reason: String,
    preview_note: String,
    /// Per-player best-response gaps (bb). For a frozen or fully-ruled seat
    /// the gap is its BLEED against its pinned strategy (it never converges).
    gaps: Vec<f64>,
    /// Sum of the gaps of the seats still learning — the convergence metric
    /// for the preflop model (multiway has no exploitability proper) and
    /// what the solve's target_gap is compared against.
    gap_total: f64,
    evs: Vec<f64>,
    /// Engine truth for the lab UI: the current hero seat (None/null =
    /// table mode). Mirrored from the solver at build/load/table/hero time —
    /// mutations are rejected while a solve runs, so the mirror stays exact.
    hero: Option<usize>,
    /// Engine truth: per-seat frozen flags, positions order.
    frozen: Vec<bool>,
    /// Set when the solve worker died on a panic (state goes to "stopped");
    /// cleared when a new solve starts.
    #[serde(default)]
    error: String,
    /// Non-empty when the game asked for calibrated realization but the fit
    /// file could not be loaded and the engine fell back to static pricing
    /// (mirrors gpu_note: a silent model downgrade is not acceptable).
    #[serde(default)]
    realization_note: String,
    /// Versioned multiway payoff model; saved games retain their original model.
    #[serde(default)]
    multiway_equity_model: String,
    /// Hero mode's "trust the read" dial (None = unset, plays as 100%).
    trust: Option<f32>,
    /// Seats the dial applies to: the other seats with a profile, in hero
    /// mode. Empty = the dial has nothing to act on.
    trust_seats: Vec<usize>,
    /// What the last measured level buys and costs the hero (bb/hand).
    trust_readout: Option<solver::preflop::rnr::PfTrustReadout>,
    /// What the game takes in memory, measured at build/load.
    #[serde(skip)]
    size: Option<PfSize>,
    /// Where the next solve will run, from the memory free right now
    /// (filled in when the status is read).
    plan: Option<PfEnginePlan>,
}

/// What a built Preflop Lab game takes in memory.
#[derive(Clone, Copy)]
struct PfSize {
    /// The regret and strategy tables (MB).
    arena_mb: f64,
    nodes: usize,
    /// The least graphics memory a GPU solve needs (MB): the part fixed by
    /// the tree, and the part that follows the table (locks, profiles, the
    /// trust dial). Zero in a build without the GPU engine.
    gpu_tree_mb: f64,
    gpu_policy_mb: f64,
    /// The same two parts for the GPU's large-game mode, which works on the
    /// tree a part at a time and so needs less. Infinite when the mode does
    /// not cover the game.
    gpu_large_tree_mb: f64,
    gpu_large_policy_mb: f64,
    /// What of the tables is still to come into memory (MB): a Mac's GPU works in
    /// the same. Nothing once the game was loaded or has had a solve.
    #[cfg(all(feature = "metal", target_os = "macos", not(feature = "card")))]
    copy_mb: f64,
    /// Why the game is not one for the Mac's GPU, however much memory is free.
    #[cfg(all(feature = "metal", target_os = "macos", not(feature = "card")))]
    cpu_only: Option<&'static str>,
}

impl PfSize {
    /// What the game takes in RAM besides the copies of a GPU solve (MB).
    fn ram_mb(&self) -> f64 {
        self.arena_mb + self.nodes as f64 * PF_TREE_BYTES_PER_NODE / 1e6
    }
}

// (a build for the Mac's GPU has its own of these, in metal_preflop.rs)
#[cfg(not(all(feature = "metal", target_os = "macos", not(feature = "card"))))]
impl PfSize {
    fn of(s: &solver::preflop::PreflopSolver) -> Self {
        #[cfg(feature = "card")]
        let (gpu_tree_mb, gpu_policy_mb, gpu_large_tree_mb, gpu_large_policy_mb) = (
            solver::preflop::gpu::tree_need_mb(s),
            solver::preflop::gpu::policy_need_mb(s),
            solver::preflop::gpu::large_tree_need_mb(s),
            solver::preflop::gpu::large_policy_need_mb(s),
        );
        #[cfg(not(feature = "card"))]
        let (gpu_tree_mb, gpu_policy_mb, gpu_large_tree_mb, gpu_large_policy_mb) =
            (0.0, 0.0, f64::INFINITY, f64::INFINITY);
        PfSize {
            arena_mb: s.arena_mb(),
            nodes: s.nodes.len(),
            gpu_tree_mb,
            gpu_policy_mb,
            gpu_large_tree_mb,
            gpu_large_policy_mb,
        }
    }

    /// The same for a game that is not built yet.
    #[cfg_attr(not(feature = "card"), allow(unused_variables))]
    fn before(cfg: &solver::preflop::PreflopConfig, est: &solver::preflop::TreeEstimate) -> Self {
        #[cfg(feature = "card")]
        let (gpu_tree_mb, gpu_large_tree_mb) = (
            solver::preflop::gpu::minimum_need_of(cfg, est),
            solver::preflop::gpu::large_need_of(cfg, est),
        );
        #[cfg(not(feature = "card"))]
        let (gpu_tree_mb, gpu_large_tree_mb) = (0.0, f64::INFINITY);
        PfSize {
            arena_mb: est.arena_len as f64 * 8.0 / 1e6,
            nodes: est.nodes as usize,
            gpu_tree_mb,
            gpu_policy_mb: 0.0,
            gpu_large_tree_mb,
            gpu_large_policy_mb: 0.0,
        }
    }

    fn plan(&self) -> PfEnginePlan {
        pf_engine_plan(
            self.arena_mb,
            self.nodes,
            self.gpu_tree_mb + self.gpu_policy_mb,
            self.gpu_large_tree_mb + self.gpu_large_policy_mb,
        )
    }
}

/// How much memory a Preflop Lab game needs and where it will be solved, for
/// the lab to show before a solve. The solve itself still checks the card
/// when it starts and falls back to the CPU if the game does not fit.
#[derive(Clone, Serialize, Default)]
struct PfEnginePlan {
    /// "gpu" | "cpu"
    engine: &'static str,
    /// Why the CPU, in plain words (empty on the GPU).
    reason: String,
    /// RAM the game takes while it is solved (MB).
    ram_mb: f64,
    /// The least graphics memory the GPU solve named by `gpu_mode` needs
    /// (MB), or the least any GPU solve would need when the game solves on
    /// the CPU; 0 without the GPU engine.
    gpu_need_mb: f64,
    /// "" for the normal GPU solve; "large" when the game is too big for it
    /// and solves in the GPU's large-game mode (a part of the tree at a time).
    gpu_mode: &'static str,
    /// Graphics memory a solve may use right now, and the card's size (MB);
    /// 0 when there is no usable card.
    gpu_free_mb: f64,
    gpu_total_mb: f64,
    /// The most the card could give a solve with nothing else on it (MB).
    gpu_limit_mb: f64,
    /// The card's side of the plan, for the lab to word on its own line:
    /// "fits" | "too_big" (for the card even when empty) | "busy" (too
    /// little free right now) | "none" | "refused" | "off" | "unsupported" |
    /// "unused" (a Mac's GPU leaves the game to the CPU, for `reason`).
    card: &'static str,
    /// The GPU works in the computer's own memory (a Mac's): what it needs is
    /// a part of `ram_mb`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    shared: bool,
}

/// The tree outside the two big tables: about 400 bytes a node (measured
/// 330 to 440 on 5M- and 11M-node games).
const PF_TREE_BYTES_PER_NODE: f64 = 400.0;

/// What the machine offers a GPU solve.
// a CPU-only build only makes NoEngine, a GPU build all others, the tests all
#[allow(dead_code)]
enum PfCard {
    /// Built without the GPU engine.
    NoEngine,
    /// SOLVER_GPU=0.
    Off,
    /// No card, or no driver for one.
    Missing,
    /// NVIDIA's driver is there, its runtime compiler (NVRTC) is not.
    NoLibrary,
    /// A card that is there but cannot be used, and why.
    Refused(String),
    /// What a solve may use right now and the card's size (MB).
    Ready { budget_mb: u64, total_mb: u64 },
}

/// The cards this copy of GTOpen can solve on.
const CARDS: &str = match (cfg!(feature = "gpu"), cfg!(feature = "rocm")) {
    (true, true) => "NVIDIA or AMD",
    (false, true) => "AMD",
    _ => "NVIDIA",
};

#[cfg(not(all(feature = "metal", target_os = "macos", not(feature = "card"))))]
fn pf_card() -> PfCard {
    #[cfg(feature = "card")]
    {
        if !gpu_enabled() {
            return PfCard::Off;
        }
        if let Some(why) = solver::device::lab_refused() {
            return PfCard::Refused(why);
        }
        match solver::gpu::vram_info_mb() {
            // the same budget the solve will get
            Some((_, total_mb)) => PfCard::Ready {
                budget_mb: gpu_budget().0,
                total_mb,
            },
            None if solver::gpu::only_nvrtc_missing() => {
                if solver::files::installed() {
                    PfCard::Refused(solver::gpu::INSTALL_AGAIN.into())
                } else {
                    PfCard::NoLibrary
                }
            }
            None => PfCard::Missing,
        }
    }
    #[cfg(not(feature = "card"))]
    PfCard::NoEngine
}

#[cfg(not(all(feature = "metal", target_os = "macos", not(feature = "card"))))]
fn pf_engine_plan(
    arena_mb: f64,
    nodes: usize,
    gpu_need_mb: f64,
    gpu_large_mb: f64,
) -> PfEnginePlan {
    pf_engine_plan_on(&pf_card(), arena_mb, nodes, gpu_need_mb, gpu_large_mb)
}

/// `gpu_need_mb` is what the normal GPU solve needs and `gpu_large_mb` what
/// its large-game mode needs (infinite when the mode does not cover the
/// game). A game that fits in one piece is shown as that; when it only just
/// fits, the solve may still take it in parts, which is faster then.
fn pf_engine_plan_on(
    card: &PfCard,
    arena_mb: f64,
    nodes: usize,
    gpu_need_mb: f64,
    gpu_large_mb: f64,
) -> PfEnginePlan {
    // in the GB that Windows and a card's box use (1024 MB), like the lab
    let gb = |mb: f64| format!("{:.1} GB", mb * 1e6 / (1u64 << 30) as f64);
    let tree_mb = nodes as f64 * PF_TREE_BYTES_PER_NODE / 1e6;
    let mut plan = PfEnginePlan {
        engine: "cpu",
        ram_mb: arena_mb + tree_mb,
        gpu_need_mb,
        ..Default::default()
    };
    let (budget_mb, total_mb) = match card {
        PfCard::NoEngine => {
            plan.card = "unsupported";
            plan.reason = "this copy of GTOpen has no GPU support".into();
            return plan;
        }
        PfCard::Off => {
            plan.card = "off";
            plan.reason = "the GPU is switched off for GTOpen (SOLVER_GPU=0)".into();
            return plan;
        }
        PfCard::Missing => {
            plan.card = "none";
            plan.reason = format!("no {CARDS} GPU found");
            return plan;
        }
        PfCard::NoLibrary => {
            plan.card = "no_library";
            plan.reason = "the GPU cannot be used until NVIDIA's NVRTC library is installed \
                           (see Quick start in the README)"
                .into();
            return plan;
        }
        PfCard::Refused(why) => {
            plan.card = "refused";
            plan.reason = why.clone();
            return plan;
        }
        &PfCard::Ready {
            budget_mb,
            total_mb,
        } => (budget_mb as f64, total_mb as f64),
    };
    plan.gpu_free_mb = budget_mb;
    plan.gpu_total_mb = total_mb;
    // the most the card could give with nothing else on it
    let empty_mb = (total_mb - GPU_MARGIN_MB as f64).max(0.0);
    plan.gpu_limit_mb = empty_mb;
    if gpu_need_mb.is_finite() && gpu_need_mb <= budget_mb {
        plan.card = "fits";
        plan.engine = "gpu";
        // a GPU solve keeps a second copy of the two tables in RAM to hand
        // results back
        plan.ram_mb += arena_mb;
        return plan;
    }
    if gpu_large_mb.is_finite() && gpu_large_mb <= budget_mb {
        plan.card = "fits";
        plan.engine = "gpu";
        plan.gpu_mode = "large";
        plan.gpu_need_mb = gpu_large_mb;
        plan.ram_mb += arena_mb;
        return plan;
    }
    // on the CPU: say the least the card would have had to give
    let gpu_need_mb = gpu_need_mb.min(gpu_large_mb);
    plan.gpu_need_mb = gpu_need_mb;
    if !gpu_need_mb.is_finite() {
        plan.card = "too_big";
        plan.reason = "too big for the GPU".into();
    } else if gpu_need_mb > empty_mb {
        plan.card = "too_big";
        plan.reason = format!(
            "too big for this GPU (needs {} of GPU memory, it has {})",
            gb(gpu_need_mb),
            gb(empty_mb)
        );
    } else if gpu_need_mb > budget_mb {
        plan.card = "busy";
        plan.reason = format!(
            "the GPU has too little memory free right now (needs {}, {} free)",
            gb(gpu_need_mb),
            gb(budget_mb)
        );
    }
    plan
}

struct Session {
    solver: Arc<Mutex<Solver>>,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// Bumped whenever locks change so a running GPU solve can refresh.
    lock_gen: Arc<std::sync::atomic::AtomicU64>,
}

#[derive(Clone, Serialize, Default)]
struct TreeInfo {
    nodes: usize,
    action_nodes: usize,
    /// Estimated solver-arena RAM (MB) for the active storage mode.
    arena_mb: f64,
    /// Estimated VRAM (MB) to solve this spot on the GPU.
    #[serde(default)]
    vram_mb: f64,
    /// The least VRAM (MB) the GPU can solve this spot in, a part at a time
    /// (a Mac's solves it whole or not at all); 0 when the spot fits whole
    /// (not worked out) or there is no GPU.
    #[serde(default)]
    gpu_min_mb: f64,
    /// VRAM ceiling (MB); a spot above `gpu_min_mb` and this runs on the CPU.
    #[serde(default)]
    gpu_cap_mb: u64,
    /// Whether the GPU solver is compiled in and enabled (SOLVER_GPU != 0).
    /// On a Mac: whether it solves this spot.
    #[serde(default)]
    gpu_available: bool,
    hands_oop: usize,
    hands_ip: usize,
    board: String,
    /// A script changed bets of this tree one by one (`add_line` in
    /// docs/upi.md). SETUP cannot show those, and a rebuild leaves them out.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    script_lines: bool,
}

#[derive(Clone, Serialize, Default)]
struct StatusInfo {
    /// idle | ready | running | done | stopped
    state: String,
    /// A private refinement uses the session worker but not the main clock.
    refining: bool,
    #[serde(skip)]
    subgame: subgame_api::Job,
    /// True while the current/last solve ran on the GPU.
    #[serde(default)]
    gpu: bool,
    /// Why the solve is (not) on the GPU — set on fallback so the UI can
    /// explain it (empty when on GPU or solving on CPU by choice).
    #[serde(default)]
    gpu_note: String,
    iteration: u32,
    /// Solves started on this spot. (`iteration` does not say whether a solve
    /// ran since a lock was set: the count restarts with it.)
    #[serde(default)]
    solves: u32,
    exploit_chips: f64,
    exploit_pct: f64,
    /// How accurate the strategies Browse reads are while a solve runs (% of
    /// the pot, as last measured before they were copied for it). None until
    /// this solve has some to show, and again once a lock or the trust level
    /// changes: what is there then answers the game before.
    #[serde(default)]
    shown_pct: Option<f64>,
    elapsed_secs: f64,
    /// About how many seconds the running solve still takes (`time_left.rs`),
    /// worked out when the status is read. None while nobody can say.
    left_secs: Option<f64>,
    #[serde(skip)]
    run: time_left::Run,
    /// Rounds a second of the solve that runs or ran last, 0 before its first.
    /// (`iteration` also counts what a save or a warm start brought along.)
    #[serde(default)]
    iters_per_sec: f64,
    history: Vec<HistoryPoint>,
    tree: Option<TreeInfo>,
    spot_request: Option<SpotRequest>,
    /// Set when the solve worker died on a panic (state goes to "stopped");
    /// cleared when a new solve starts.
    #[serde(default)]
    error: String,
    /// Least-exploitable fits the solve is steering (empty when none).
    #[serde(default)]
    fits: Vec<solver::fit::FitView>,
    /// What happened to the fits when the last solve ended.
    #[serde(default)]
    fit_note: String,
    /// "Trust the read" dial of the session (None = unset, plays as 1).
    #[serde(default)]
    trust: Option<f32>,
    /// What the dial bought and cost when the last solve (or sweep level)
    /// ended. Present once a villain profile is locked; cleared when the
    /// locks change.
    #[serde(default)]
    trust_readout: Option<solver::rnr::TrustReadout>,
    /// The last trust sweep (one warm-started solve per trust level).
    #[serde(default)]
    trust_sweep: Option<TrustSweep>,
    /// The play from before the locks, which Browse can show beside this one.
    without_locks: Option<WithoutLocks>,
}

impl StatusInfo {
    fn busy(&self) -> bool {
        self.refining || self.state == "running"
    }
}

/// A warm-started trust sweep: the levels to solve, in order, and the
/// readout of each level solved so far.
#[derive(Clone, Serialize, Default)]
struct TrustSweep {
    levels: Vec<f32>,
    /// Index of the level being solved (== levels.len() once finished).
    current: usize,
    /// True while the sweep's solve is running.
    running: bool,
    points: Vec<SweepPoint>,
}

#[derive(Clone, Serialize)]
struct SweepPoint {
    #[serde(flatten)]
    readout: solver::rnr::TrustReadout,
    /// Iterations this level took.
    iterations: u32,
    seconds: f64,
}

/// Default sweep: full trust down to none (the hero's GTO play).
const DEFAULT_SWEEP: [f32; 7] = [1.0, 0.9, 0.8, 0.7, 0.5, 0.25, 0.0];

#[derive(Clone, Serialize)]
struct HistoryPoint {
    iteration: u32,
    exploit_pct: f64,
    /// When it was measured, for the time left.
    #[serde(skip)]
    at: std::time::Instant,
}

impl HistoryPoint {
    fn now(iteration: u32, exploit_pct: f64) -> HistoryPoint {
        HistoryPoint {
            iteration,
            exploit_pct,
            at: std::time::Instant::now(),
        }
    }
}

impl StatusInfo {
    /// About how many seconds the solve still takes. Nobody can say it for a
    /// least-exploitable lock, which has an aim of its own beside the target,
    /// and before the last level of a trust sweep.
    fn time_left(&self) -> Option<f64> {
        let more_levels = (self.trust_sweep.as_ref())
            .is_some_and(|w| w.running && w.current + 1 < w.levels.len());
        if self.state != "running" || !self.fits.is_empty() || more_levels {
            return None;
        }
        let checks = (self.history.iter()).map(|h| (h.iteration, h.exploit_pct, h.at));
        self.run.left(self.iteration, None, checks)
    }
}

// ---------------------------------------------------------------------------
// Wire formats
// ---------------------------------------------------------------------------

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SizesRequest {
    bet: String,
    raise: String,
    donk: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SpotRequest {
    board: String,
    range_oop: String,
    range_ip: String,
    starting_pot: f64,
    effective_stack: f64,
    /// Percent, e.g. 5 for 5% rake.
    #[serde(default)]
    rake_pct: f64,
    #[serde(default)]
    rake_cap: f64,
    /// Percent, e.g. 67. This HTTP field is a percent of the effective stack,
    /// unlike `TreeConfig::allin_threshold`, whose CLI and `bench_spot.json`
    /// values are a 0..1 fraction. Use {"percent": 0.85} for an intentional
    /// threshold below 1%; a bare 0.85 is rejected as a likely unit mistake.
    #[serde(
        default = "default_allin_threshold",
        deserialize_with = "deserialize_allin_threshold",
        serialize_with = "serialize_allin_threshold"
    )]
    allin_threshold: f64,
    #[serde(default)]
    add_allin: bool,
    #[serde(default = "default_max_raises")]
    max_raises: u8,
    /// [flop, turn, river]
    oop: Vec<SizesRequest>,
    ip: Vec<SizesRequest>,
    /// Tournament payouts: terminals pay ICM prize-equity changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    icm: Option<solver::icm::postflop::PostflopIcm>,
    /// A side game of the table: what each player gains when a given one wins
    /// the pot, in bb (rows: the winner, first to act first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    side_gains: Option<solver::side_game::Gains>,
    /// The seven-deuce prize: what winning the pot with 7-2 brings and what
    /// the other player pays of it, in bb.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seven_deuce: Option<solver::seven_deuce::SevenDeucePrize>,
    /// The two players' position names, first to act first (e.g. BB, BTN).
    /// Labels only: the page shows them in place of OOP / IP. Kept in saves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    positions: Option<[String; 2]>,
}

/// Position names as they are kept: trimmed, at most 12 characters each, and
/// `None` when neither player has a name (an empty one means "not named").
fn clean_positions(positions: Option<[String; 2]>) -> Option<[String; 2]> {
    let names = positions?.map(|name| name.trim().chars().take(12).collect::<String>());
    names.iter().any(|name| !name.is_empty()).then_some(names)
}

/// The all-in threshold of a new postflop setup, as a percent. The page's
/// field starts on it (`cfg-allinthr` in web/index.html) and a request that
/// leaves the field out gets it, with two players or three. Saved solves
/// carry their own value. The solver's file formats (`TreeConfig`, CLI spot
/// files) keep their own default of 0.85 so files without the field still
/// build the tree they always did.
pub(crate) const DEFAULT_ALLIN_THRESHOLD_PCT: f64 = 67.0;

fn default_allin_threshold() -> f64 {
    DEFAULT_ALLIN_THRESHOLD_PCT
}

/// Validate the `allin_threshold` percent range and name the unit explicitly.
///
/// This HTTP surface takes a percent of the effective stack (e.g. `85` for
/// 85%), while `solver::tree::TreeConfig::allin_threshold` is a fraction that
/// the CLI and `bench_spot.json` use (`0.85`). A fraction sent here is
/// otherwise silently divided by 100 again, so `0.85` becomes `0.85%`: nearly
/// every size is converted to a jam and the tree collapses with a `200`
/// response instead of an error.
fn check_allin_threshold_percent(value: f64) -> Result<(), String> {
    if value.is_finite() && (1.0..=100.0).contains(&value) {
        Ok(())
    } else {
        Err(format!(
            "allin_threshold must be a percent of the effective stack in [1, 100] \
             (e.g. 85 for 85%); got {value}. This field is a percent, unlike the CLI \
             TreeConfig.allin_threshold which is a fraction (0.85). \
             Intentional thresholds below 1% require explicit units, \
             e.g. {{\"percent\": 0.85}} for 0.85%."
        ))
    }
}

/// `deserialize_with` entry point for `SpotRequest::allin_threshold`. Rejecting
/// during deserialization makes an invalid value a `422` through axum's
/// JSON data rejection path. Explicit units preserve intentional low values.
fn deserialize_allin_threshold<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ExplicitPercent {
        percent: f64,
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Threshold {
        Number(f64),
        Percent(ExplicitPercent),
    }
    let value = match Threshold::deserialize(deserializer)? {
        Threshold::Number(value) => {
            check_allin_threshold_percent(value).map_err(serde::de::Error::custom)?;
            value
        }
        Threshold::Percent(explicit) => {
            let value = explicit.percent;
            if !value.is_finite() || value <= 0.0 || value > 100.0 {
                return Err(serde::de::Error::custom(format!(
                    "allin_threshold.percent must be finite and in (0, 100]; got {value}"
                )));
            }
            value
        }
    };
    Ok(value)
}

/// Status/report readbacks must remain valid requests, including low values
/// loaded from existing CLI saves. Ordinary percent clients keep numeric JSON.
fn serialize_allin_threshold<S>(value: &f64, serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    if *value < 1.0 {
        use serde::ser::SerializeStruct;
        let mut explicit = serializer.serialize_struct("ExplicitPercent", 1)?;
        explicit.serialize_field("percent", value)?;
        explicit.end()
    } else {
        serializer.serialize_f64(*value)
    }
}
fn default_max_raises() -> u8 {
    10
}

fn convert_sizing(streets: &[SizesRequest]) -> Result<[StreetSizing; 3], String> {
    if streets.len() != 3 {
        return Err("need sizing for exactly 3 streets".to_string());
    }
    let mut out: [StreetSizing; 3] = Default::default();
    for (i, s) in streets.iter().enumerate() {
        out[i] = StreetSizing {
            bet: parse_sizes(&s.bet)?,
            raise: parse_sizes(&s.raise)?,
            donk: parse_sizes(&s.donk)?,
        };
    }
    Ok(out)
}

impl SpotRequest {
    fn to_spot_config(&self) -> Result<SpotConfig, String> {
        Ok(SpotConfig {
            board: self.board.clone(),
            range_oop: self.range_oop.clone(),
            range_ip: self.range_ip.clone(),
            tree: TreeConfig {
                starting_pot: self.starting_pot,
                effective_stack: self.effective_stack,
                rake_pct: self.rake_pct / 100.0,
                rake_cap: self.rake_cap,
                oop: convert_sizing(&self.oop)?,
                ip: convert_sizing(&self.ip)?,
                allin_threshold: self.allin_threshold / 100.0,
                add_allin: self.add_allin,
                max_raises: self.max_raises,
                carry_aggressor_through_checks: None, // new build: Spot records Some(false)
                single_action_rows: None,             // new build: Spot records Some(false)
                old_chip_limit: None,                 // and here
                icm: self.icm.clone(),
                side_gains: self.side_gains.clone(),
                seven_deuce: self.seven_deuce,
                add_lines: Vec::new(),
                remove_lines: Vec::new(),
            },
        })
    }
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// GPU solving: on when compiled with the `gpu` or `rocm` feature unless
/// SOLVER_GPU=0.
#[cfg(feature = "card")]
fn gpu_enabled() -> bool {
    std::env::var("SOLVER_GPU").as_deref() != Ok("0")
}

/// Why the graphics card that is there is not used, where that is known: an AMD
/// card has to pass a check first.
fn card_trouble() -> Option<String> {
    #[cfg(feature = "card")]
    if gpu_enabled() {
        return solver::device::trouble();
    }
    None
}

/// Safety headroom (MB) kept free on top of the VRAM estimate, for the CUDA
/// context, plan arrays and lock tables not counted in the estimate.
const GPU_MARGIN_MB: u64 = 512;

/// SOLVER_GPU_MEM_MB: the card's budget (MB) set by hand.
fn gpu_manual_mb() -> Option<u64> {
    std::env::var("SOLVER_GPU_MEM_MB").ok()?.parse().ok()
}

/// Effective GPU memory budget (MB) and whether the GPU is usable for this run.
/// By default the budget is the card's *live free* VRAM minus a safety margin,
/// so a spot uses as much VRAM as physically fits; SOLVER_GPU_MEM_MB overrides
/// it with a fixed manual cap. Falls back to 20 GB if VRAM can't be queried.
fn gpu_budget() -> (u64, bool) {
    let manual = gpu_manual_mb();
    #[cfg(feature = "card")]
    {
        if gpu_enabled() {
            if let Some((free_mb, _total)) = solver::gpu::vram_info_mb() {
                return (
                    manual.unwrap_or(free_mb.saturating_sub(GPU_MARGIN_MB)),
                    true,
                );
            }
        }
    }
    (manual.unwrap_or(20_000), false)
}

/// Build the tree-info summary returned to the UI, including the RAM (arena)
/// and estimated VRAM footprint plus the live GPU budget for this spot.
fn tree_info(solver: &Solver) -> TreeInfo {
    let spot = &solver.spot;
    let (gpu_cap_mb, gpu_available) = gpu_budget();
    let vram_mb = spot.vram_estimate_bytes() as f64 / 1e6;
    // Only a spot that may not fit whole pays for the second plan.
    #[cfg(feature = "card")]
    let gpu_min_mb = if gpu_available && vram_mb > gpu_cap_mb as f64 {
        let storage = storage_policy().budget_storage();
        solver::gpu::estimate_low_memory_bytes(spot, true, storage) as f64 / 1e6
    } else {
        0.0
    };
    #[cfg(not(feature = "card"))]
    let gpu_min_mb = 0.0;
    let info = TreeInfo {
        nodes: spot.tree.nodes.len(),
        action_nodes: spot.num_action_nodes(),
        arena_mb: (solver.arena_bytes() + solver.kept_bytes()) as f64 / 1e6,
        vram_mb,
        gpu_min_mb,
        gpu_cap_mb,
        gpu_available,
        hands_oop: spot.hands[0].len(),
        hands_ip: spot.hands[1].len(),
        board: spot.config.board.clone(),
        script_lines: spot.config.tree.has_lines(),
    };
    #[cfg(all(feature = "metal", target_os = "macos", not(feature = "card")))]
    let info = metal::plan(solver, info);
    info
}

/// Solver-arena RAM cap (MB): SOLVER_MEM_MB override, else 80% of currently
/// available system memory (never above 48 GB), so a laptop refuses a spot
/// sized for a workstation instead of thrashing into OOM.
fn mem_cap_mb() -> f64 {
    mem_cap_of(solver::sysmem::avail_mem_mb())
}

/// The same cap for memory that is taken on top of all that is open: a report,
/// a copy of the open solve, PCFR+'s third arena, a save that is read before
/// the open spot goes. (The two differ on a Mac only, see `sysmem`.)
fn mem_cap_beside_mb() -> f64 {
    mem_cap_of(solver::sysmem::avail_mem_beside_mb())
}

fn mem_cap_of(avail_mb: Option<f64>) -> f64 {
    if let Some(v) = std::env::var("SOLVER_MEM_MB")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
    {
        return v;
    }
    match avail_mb {
        Some(a) => (a * 0.8).min(48_000.0),
        None => 48_000.0, // no memory probe on this platform: keep the old cap
    }
}

/// Arena storage policy for two-player solves: full-precision `F32` when the
/// tree and its working copies fit under `cap_mb`, 16-bit `Compressed`
/// otherwise, and for a tree that the graphics card can only solve in smaller
/// numbers. `F32` is no slower, and only there a player model finds the hands
/// it should move: it goes by what they hardly ever do, which 16 bits round to
/// nothing. Setting `SOLVER_COMPRESS=0` or `SOLVER_COMPRESS=1` forces a fixed
/// format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StoragePolicy {
    Auto,
    Fixed(Storage),
}

fn storage_policy_from(env: Option<&str>) -> StoragePolicy {
    match env {
        Some("0") => StoragePolicy::Fixed(Storage::F32),
        Some("1") => StoragePolicy::Fixed(Storage::Compressed),
        _ => StoragePolicy::Auto,
    }
}

pub(crate) fn storage_policy() -> StoragePolicy {
    storage_policy_from(std::env::var("SOLVER_COMPRESS").ok().as_deref())
}

impl StoragePolicy {
    /// Widest storage this policy may choose, used to bound `Spot::new_with_limit`
    /// before the exact arena bytes are known.
    pub(crate) fn budget_storage(self) -> Storage {
        match self {
            StoragePolicy::Auto => Storage::Compressed,
            StoragePolicy::Fixed(s) => s,
        }
    }

    /// Pick arena storage for `spot` under `cap_mb`. In `Auto` mode
    /// `Storage::F32` needs room for `f32_factor` copies of the arenas (plus
    /// `tree_mb`) under `cap_mb`, and a graphics card whose budget (`card_mb`,
    /// MB) takes the whole solve, unless the processor solves it (`None`).
    ///
    /// Returns `Ok((storage, arena_mb))` when the chosen storage fits under
    /// `cap_mb`, or `Err((storage, arena_mb))` when even the fallback exceeds it.
    pub(crate) fn choose(
        self,
        spot: &Spot,
        cap_mb: f64,
        f32_factor: f64,
        card_mb: Option<f64>,
    ) -> Result<(Storage, f64), (Storage, f64)> {
        let pick = match self {
            StoragePolicy::Fixed(s) => s,
            StoragePolicy::Auto => {
                let f32_mb = spot.arena_bytes_for(Storage::F32) as f64 / 1e6;
                let tree_mb = spot.tree_bytes() as f64 / 1e6;
                let whole =
                    card_mb.is_none_or(|card| spot.vram_estimate_bytes() as f64 / 1e6 <= card);
                if whole && f32_mb * f32_factor + tree_mb <= cap_mb {
                    Storage::F32
                } else {
                    Storage::Compressed
                }
            }
        };
        let arena_mb = spot.arena_bytes_for(pick) as f64 / 1e6;
        if arena_mb > cap_mb {
            Err((pick, arena_mb))
        } else {
            Ok((pick, arena_mb))
        }
    }
}

/// The graphics card's budget (MB) for a batch solve's `StoragePolicy::choose`,
/// or `None` when no card is usable.
pub(crate) fn batch_card_mb() -> Option<f64> {
    let (budget_mb, usable) = gpu_budget();
    usable.then_some(budget_mb as f64)
}

/// What other programs leave of it, where the card's driver does not count them
/// (AMD's on Windows). A solve that does not fit there has to hold its numbers
/// in 16 bits: only then can the card solve it in less memory.
fn beside_others(card_mb: Option<f64>) -> Option<f64> {
    let mb = card_mb?;
    #[cfg(feature = "card")]
    let mb = solver::gpu::others_mb().map_or(mb, |others| (mb - others).max(0.0));
    Some(mb)
}

/// Arena-copy headroom multiplier required before `StoragePolicy::Auto` picks
/// `Storage::F32` for a report board, so working copies (warm-start `Carry`,
/// `WHY` aside forks, or trust-dial `free_arenas`) are not starved on tight RAM.
fn report_f32_factor(villain: Option<&ReportVillain>, has_why: bool, has_carry: bool) -> f64 {
    let has_trust = villain.is_some_and(|v| v.trust.is_some());
    let mut factor = 1.0;
    if has_carry {
        // Carry keeps up to two warm sources (regrets only = 2 * 0.5 arenas);
        // with a villain, leave_copy adds 0.5 and trust free_arenas adds 0.5.
        factor += if has_trust {
            2.0
        } else if villain.is_some() {
            1.5
        } else {
            1.0
        };
    } else if has_why && !has_trust {
        // board_why may fork one full copy of the solver alongside the board.
        factor += 1.0;
    } else if has_trust {
        // Trust the read allocates one player's free_arenas (0.5 of the arenas).
        factor += 0.5;
    }
    factor
}

/// True when the memory cap is a manual SOLVER_MEM_MB override (an absolute
/// arena budget) rather than the dynamic 80%-of-MemAvailable estimate.
fn mem_cap_is_manual() -> bool {
    std::env::var("SOLVER_MEM_MB")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .is_some()
}

/// Whether the memory cap has room for `more_mb` beside an open spot that
/// holds `held_mb`, its tree included. A manual cap is a budget for
/// everything; the dynamic one is a share of what is free NOW, which that spot
/// has come out of already.
pub(crate) fn fits_beside(held_mb: f64, more_mb: f64) -> bool {
    let counted = if mem_cap_is_manual() { held_mb } else { 0.0 };
    counted + more_mb <= mem_cap_beside_mb()
}

/// Arena MB of the CURRENT session (0 when none) — validation now runs
/// before the old session is dropped, so the dynamic memory cap gets this
/// credited back (dropping the session frees it before the new arena is
/// allocated), and what Browse's other bet sizes and a practice round's flops
/// hold, which goes with it. See `credit_mb`. Less what the open Preflop Lab game takes, where the cap does
/// not say so by itself (`lab_game_mb`).
fn old_arena_credit_mb(state: &AppState) -> f64 {
    let old = lock_unpoisoned(&state.status)
        .tree
        .as_ref()
        .map(|t| t.arena_mb)
        .unwrap_or(0.0);
    credit_mb(old + state.resize.held_mb() + state.flops.held_mb()) - lab_game_mb(state)
}

/// What an open Preflop Lab game takes from the memory cap: it stays when a
/// spot after the flop is replaced. Windows and Linux leave it out of the free
/// memory. A Mac's cap counts all that GTOpen holds, so it is taken off here,
/// as large as it gets once it is solved.
fn lab_game_mb(state: &AppState) -> f64 {
    if !cfg!(target_os = "macos") || mem_cap_is_manual() {
        return 0.0;
    }
    let held = lock_unpoisoned(&state.preflop).as_ref().map(|game| {
        let st = lock_unpoisoned(&game.status);
        match &st.plan {
            // (the Mac's GPU keeps what it works in for as long as it solves)
            Some(plan) if st.state == "running" => plan.ram_mb,
            _ => st.size.map_or(0.0, |size| size.ram_mb()),
        }
    });
    0.8 * held.unwrap_or(0.0)
}

/// What the memory cap gains when an open spot of `arena_mb` makes room. A
/// manual SOLVER_MEM_MB cap gets no credit: it is an absolute arena budget and
/// only one arena exists at allocation time. A Mac's cap counts the open spot
/// already.
pub(crate) fn credit_mb(arena_mb: f64) -> f64 {
    if mem_cap_is_manual() {
        return 0.0;
    }
    // the cap is 80% of MemAvailable, so freed memory is credited at 80% too
    0.8 * solver::sysmem::gained_mb(arena_mb)
}

/// Tree-node budget for `Spot::new_with_limit`, derived from the arena
/// memory cap: the tree build aborts early once the node count alone proves
/// the precise post-build arena gate must refuse the spot, instead of
/// OOMing mid-build. Uses the same cost model as `Spot::arena_bytes_for`
/// with deliberately LOW per-node constants (>= 2 actions on >= 1/4 of the
/// nodes, the smaller range's hand count) plus 4x headroom, so it only
/// fires on spots the precise gate could never accept.
fn node_budget(cap_mb: f64, config: &SpotConfig, storage: Storage) -> usize {
    // hands per player after board-card removal (best effort — a bad board
    // or range produces its proper error inside Spot::new_with_limit)
    let board_mask = solver::cards::parse_cards(&config.board)
        .map(|b| b.iter().fold(0u64, |m, &c| m | solver::cards::card_mask(c)))
        .unwrap_or(0);
    let nh_min = [&config.range_oop, &config.range_ip]
        .iter()
        .filter_map(|r| Range::parse(r).ok())
        .map(|r| {
            (0..solver::cards::NUM_COMBOS)
                .filter(|&i| {
                    r.weights[i] > 0.0 && {
                        let (c1, c2) = solver::cards::combo_from_index(i);
                        (solver::cards::card_mask(c1) | solver::cards::card_mask(c2)) & board_mask
                            == 0
                    }
                })
                .count()
        })
        .min()
        .unwrap_or(1)
        .max(1);
    let per_entry = match storage {
        Storage::F32 => 8.0,        // two f32 arenas
        Storage::Compressed => 4.0, // two i16 arenas
    };
    let per_node = 0.25 * 2.0 * nh_min as f64 * per_entry
        + if storage == Storage::Compressed {
            16.0
        } else {
            0.0
        };
    let cap_bytes = cap_mb.max(0.0) * 1e6;
    let arena_budget = (cap_bytes * 4.0) / per_node;
    // The tree itself (64-byte Node + child slots + actions, ~100 B/node)
    // is NOT low-balled like the arena constants, so it gets no headroom:
    // with a tiny range the arena term shrinks to ~18 B/node and the arena
    // budget alone admitted a Vec<Node> far larger than physical RAM — the
    // OOM killer, not this gate, ended those builds (postflop AND preflop
    // sessions lost).
    let tree_budget = cap_bytes / TREE_BYTES_PER_NODE;
    (arena_budget.min(tree_budget).ceil() as usize).max(1_000)
}

/// Rough bytes per tree node (`Tree::bytes` measures the real thing after
/// the build): a 64-byte Node plus its share of the child-slot and action
/// arenas.
const TREE_BYTES_PER_NODE: f64 = 100.0;

/// All postflop kinds share this short-lived replacement gate. Validation
/// happens first. Teardown, allocation and installation run in one blocking
/// task, even if the request is cancelled while waiting for the old worker.
async fn replace_postflop<T: Send + 'static>(
    app: Arc<AppState>,
    install: impl FnOnce(&Arc<AppState>, Option<Session>) -> Result<T, String> + Send + 'static,
) -> Result<Json<T>, ApiError> {
    replace_postflop_beside(app, |app, old| {
        app.flops.forget();
        install(app, old)
    })
    .await
}

/// `replace_postflop`, for a flop of a practice round: the round goes on.
async fn replace_postflop_beside<T: Send + 'static>(
    app: Arc<AppState>,
    install: impl FnOnce(&Arc<AppState>, Option<Session>) -> Result<T, String> + Send + 'static,
) -> Result<Json<T>, ApiError> {
    static REPLACING: Mutex<()> = Mutex::new(());
    tokio::task::spawn_blocking(move || {
        let _swap = lock_unpoisoned(&REPLACING);
        let old = stop_current(&app, true);
        multiway_api::drop_session();
        multiway4_api::drop_session();
        app.why.forget_aside();
        app.resize.forget();
        install(&app, old)
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map(Json)
    .map_err(bad_request)
}

async fn build_spot(
    State(state): State<Arc<AppState>>,
    Json(mut req): Json<SpotRequest>,
) -> Result<Json<TreeInfo>, ApiError> {
    req.positions = clean_positions(req.positions.take());
    let config = req.to_spot_config().map_err(bad_request)?;

    // Validate-then-swap: build and size-check the NEW spot before touching
    // the current session, so a refused build (bad board/range, memory cap)
    // leaves the existing — possibly unsaved — solve intact. Memory during
    // validation: old session (tree + arenas) plus the new spot (tree, NO
    // arenas); the new arenas are allocated only after the old session is
    // dropped below. A solve goes over to full numbers as it starts, where
    // they fit (`solve_in_full`).
    let storage = storage_policy().budget_storage();
    let cap_mb = mem_cap_mb()
        + old_arena_credit_mb(&state)
        + multiway_api::arena_credit_mb()
        + multiway4_api::arena_credit_mb();
    let node_cap = node_budget(cap_mb, &config, storage);
    let spot = tokio::task::spawn_blocking(move || Spot::new_with_limit(config, Some(node_cap)))
        .await
        .map_err(|e| bad_request(e.to_string()))?
        .map_err(bad_request)?;

    let arena_mb = spot.arena_bytes_for(storage) as f64 / 1e6;
    let tree_mb = spot.tree_bytes() as f64 / 1e6;
    if arena_mb + tree_mb > cap_mb {
        return Err(bad_request(format!(
            "tree too large ({arena_mb:.0} MB of solver data + {tree_mb:.0} MB of tree, cap {cap_mb:.0} MB); \
             reduce bet sizes or set SOLVER_MEM_MB to override"
        )));
    }

    #[cfg(test)]
    let _mw = multiway_api::MW_TEST_LOCK.lock().await;
    replace_postflop(state, move |app, old| {
        let room_mb = cap_mb - arena_mb - tree_mb;
        let last = old.and_then(|old| last_answer(old, &spot, room_mb));
        let mut solver = Solver::with_storage(Arc::new(spot), storage);
        solver.positions = req.positions.clone();
        if let Some(last) = last {
            if let Err(e) = solver.carry_regrets(&last) {
                println!("the new spot starts from nothing: {e}");
            }
        }
        // (now that the old one is gone: a GPU has that much more room)
        let info = tree_info(&solver);
        let session = Session {
            solver: Arc::new(Mutex::new(solver)),
            stop: Arc::new(AtomicBool::new(false)),
            worker: None,
            lock_gen: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        };
        let status = StatusInfo {
            state: "ready".to_string(),
            tree: Some(info.clone()),
            spot_request: Some(req),
            ..Default::default()
        };
        install_session(app, session, status);
        Ok(info)
    })
    .await
}

/// What the replaced session learned, when the new spot is an edit of its
/// spot: the new solve starts from there and needs fewer rounds. `None` when
/// the two have too little in common, when the old solve does not fit in
/// memory (`room_mb`) beside the new one, or when somebody still reads it.
fn last_answer(old: Session, spot: &Spot, room_mb: f64) -> Option<solver::warm::WarmSource> {
    if !sweep::warm_enabled() {
        return None;
    }
    let mut last = Arc::try_unwrap(old.solver).ok()?.into_inner().ok()?;
    let held_mb = (last.regret_bytes() + last.spot.tree_bytes()) as f64 / 1e6;
    if held_mb > room_mb || !last.is_near(spot) {
        return None;
    }
    if last.spot.suit_perms != spot.suit_perms {
        // the new ranges are alike by suit in other ways than the old ones
        last.ensure_symmetric();
    }
    Some(last.into_warm_source())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SolveRequest {
    #[serde(default = "default_max_iterations")]
    max_iterations: u32,
    #[serde(default = "default_target")]
    target_exploit_pct: f64,
    /// Measure the accuracy every so many rounds. Left out (the page does),
    /// the solve works out by itself when to look (`CheckPlan`).
    #[serde(default)]
    check_every: Option<u32>,
    /// "dcfr" (default), "cfr+" or "pcfr+".
    #[serde(default)]
    algorithm: Option<String>,
    /// Set the "trust the read" dial (0..=1) before solving.
    #[serde(default)]
    trust: Option<f32>,
    /// Trust sweep: solve each level in turn, warm-started, recording a
    /// readout per level. Empty = the default levels. `max_iterations` and
    /// the target apply to each level. Needs a villain profile lock.
    #[serde(default)]
    sweep: Option<Vec<f32>>,
}

fn default_max_iterations() -> u32 {
    2000
}
fn default_target() -> f64 {
    0.3
}

async fn start_solve(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SolveRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut without_locks = None;
    if !lock_unpoisoned(&state.status).busy() {
        // SAVE has the solver until its file is written. That is waited for
        // here and not with the session in hand, which every request needs.
        let (solver, _) = session_solver(&state)?;
        let app = state.clone();
        let kept = move || keep_play(&app, &mut lock_unpoisoned(&solver));
        without_locks = tokio::task::spawn_blocking(kept)
            .await
            .map_err(|e| bad_request(e.to_string()))?;
    }
    start_solve_launch(&state, req, without_locks)?;
    let app = state.clone();
    let _ = tokio::task::spawn_blocking(move || share::make_way(&app)).await;
    Ok(Json(serde_json::json!({"ok": true})))
}

/// The averages of the open solve are about to be written over: see
/// `without_locks::keep`. Returns what the status is to say then.
fn keep_play(app: &AppState, s: &mut Solver) -> Option<WithoutLocks> {
    let (pct, said) = {
        let st = lock_unpoisoned(&app.status);
        let measured = st.history.last().filter(|h| h.iteration == s.iteration);
        (measured.map(|h| h.exploit_pct), st.without_locks.clone())
    };
    let mb = |bytes: u64| bytes as f64 / 1e6;
    let room = (mb(s.arena_bytes() + s.spot.tree_bytes()), mb(to_come(s)));
    without_locks::keep(s, pct, room, said)
}

fn start_solve_launch(
    state: &Arc<AppState>,
    req: SolveRequest,
    without_locks: Option<WithoutLocks>,
) -> Result<(), ApiError> {
    let mut session_guard = lock_unpoisoned(&state.session);
    let session = session_guard
        .as_mut()
        .ok_or_else(|| bad_request("no spot built yet"))?;

    {
        let status = lock_unpoisoned(&state.status);
        if status.busy() {
            return Err((StatusCode::CONFLICT, "already running".to_string()));
        }
    }

    // The dial and the sweep plan come first: the RAM gate below has to know
    // whether this solve keeps a second, free villain.
    let sweep_levels = req.sweep.as_ref().map(|levels| {
        if levels.is_empty() {
            DEFAULT_SWEEP.to_vec()
        } else {
            levels.clone()
        }
    });
    let first_trust = sweep_levels.as_ref().map(|l| l[0]).or(req.trust);

    // SOLVE once more goes on from the answer that is there
    let (goes_on, flop) = {
        let mut solver = lock_unpoisoned(&session.solver);
        // A loaded save can already select PCFR+ without prediction arenas.
        // Gate the effective algorithm even when the request omits it.
        let algo = req
            .algorithm
            .as_deref()
            .map(Algorithm::parse)
            .transpose()
            .map_err(bad_request)?
            .unwrap_or(solver.algo);
        // PCFR+ allocates a third, regret-sized arena pair on its first
        // iteration — outside the build-time gate, which sized the spot for
        // two. Re-check the cap here so a spot admitted near the limit can't
        // grow 50% past it on the worker thread and take the server down.
        if algo == Algorithm::PcfrPlus && !solver.has_preds() {
            let storage = solver.storage;
            let will_use_rnr = sweep_levels
                .as_ref()
                .is_some_and(|ls| ls.iter().any(|&t| t < 1.0))
                || first_trust.or(solver.trust()).is_some_and(|t| t < 1.0);
            let free_pred_bytes = solver
                .read_villain()
                .filter(|_| will_use_rnr)
                .map_or(0, |v| solver.regrets[v].bytes());
            let extra_mb =
                (solver.spot.pred_bytes_for(storage, algo) + free_pred_bytes) as f64 / 1e6;
            let have_mb = solver.arena_bytes() as f64 / 1e6;
            let tree_mb = solver.spot.tree_bytes() as f64 / 1e6;
            let cap_mb = mem_cap_beside_mb();
            if !fits_beside(have_mb + tree_mb, extra_mb) {
                return Err(bad_request(format!(
                    "pcfr+ needs another {extra_mb:.0} MB of prediction arenas ({:.0} MB with the \
                     tree, 1.5x the DCFR footprint) — over the RAM cap ({cap_mb:.0} MB); use dcfr or \
                     cfr+, or set SOLVER_MEM_MB to override",
                    have_mb + tree_mb + extra_mb
                )));
            }
            drop(solver);
            // the status readout's "RAM" must show what the solve will hold
            if let Some(t) = lock_unpoisoned(&state.status).tree.as_mut() {
                t.arena_mb = t.arena_mb.max(have_mb + extra_mb);
            }
            solver = lock_unpoisoned(&session.solver);
        }
        // everything that can refuse the request comes before the first change
        // to the solver
        if let Some(levels) = &sweep_levels {
            if levels.len() > 21 {
                return Err(bad_request("a trust sweep takes at most 21 levels"));
            }
            if solver.read_villain().is_none() {
                return Err(bad_request(
                    "a trust sweep needs a villain profile lock: lock a villain first",
                ));
            }
        }
        if let Some(t) = (sweep_levels.iter().flatten())
            .chain(&first_trust)
            .find(|t| !t.is_finite() || !(0.0..=1.0).contains(*t))
        {
            return Err(bad_request(format!(
                "trust must be between 0 and 1, got {t}"
            )));
        }
        solver.algo = algo;
        // an edited spot starts from the last answer (see `last_answer`)
        solver.begin_carried();
        if let Some(t) = first_trust {
            solver.set_trust(Some(t)).map_err(bad_request)?;
        }
        let goes_on = solver.iteration > 0 && !solver.locks_moved();
        (goes_on, solver.spot.board.len() == 3)
    };

    session.stop.store(false, Ordering::Relaxed);
    state.discard_solve.store(false, Ordering::Relaxed);
    let solver = session.solver.clone();
    let stop = session.stop.clone();
    let lock_gen = session.lock_gen.clone();
    let app = state.clone();
    let every = req.check_every.unwrap_or(POSTFLOP_EVERY);
    let run =
        time_left::Run::new(req.target_exploit_pct, req.max_iterations, every, &stop).flop(flop);

    // the solve wants the memory, and WHY's private copy is of the old strategies
    state.why.forget_aside();
    state.resize.forget();
    {
        let mut status = lock_unpoisoned(&state.status);
        status.subgame = Default::default();
        status.state = "running".to_string();
        status.solves += 1;
        status.iters_per_sec = 0.0;
        status.gpu = false;
        status.gpu_note = String::new();
        status.error = String::new();
        // what Browse reads until there is something newer
        status.shown_pct = (goes_on && status.exploit_pct > 0.0).then_some(status.exploit_pct);
        status.history.clear();
        status.run = run;
        status.fit_note = String::new();
        status.without_locks = without_locks;
        if let Some(t) = first_trust {
            status.trust = Some(t);
        }
        if let Some(levels) = sweep_levels {
            status.trust_sweep = Some(TrustSweep {
                levels,
                current: 0,
                running: true,
                points: Vec::new(),
            });
        }
    }

    let handle = std::thread::spawn(move || {
        // Unwind guard: the worker's "not running" states are set only on
        // its normal exits, so an uncaught panic would leave state ==
        // "running" forever and every later /api/solve would 409 until a
        // rebuild. Catch it, record it, and always leave a resolvable state.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            share::make_way(&app);
            // Per-run iteration budget: the solver's counter is CUMULATIVE
            // (it survives stop/resume and save/load — DCFR discounting
            // needs it), so this run measures itself against max_iterations
            // from its own base. Without this, RE-SOLVE after a maxed-out or
            // loaded solve exits after one iteration and never adapts to new
            // locks.
            #[cfg_attr(not(feature = "card"), allow(unused_mut))]
            let mut base = lock_unpoisoned(&solver).iteration;
            // (stopped before its first round: nothing to load the card for)
            #[cfg(feature = "card")]
            if gpu_enabled() && !(base == 0 && stop.load(Ordering::Relaxed)) {
                match gpu_solve_loop(&solver, &stop, &lock_gen, &app, &req, &mut base) {
                    Ok(()) => return,
                    Err(err) => {
                        // the CPU loop resumes from the iteration of the last
                        // whole copy (see gpu_solve_loop's doc comment)
                        let resume_it = lock_unpoisoned(&solver).iteration;
                        println!(
                            "gpu solve unavailable ({err}); falling back to CPU \
                             (resuming from iteration {resume_it})"
                        );
                        let mut st = lock_unpoisoned(&app.status);
                        st.gpu = false;
                        st.gpu_note = format!("GPU unavailable: {err} — running on CPU");
                        // don't leave the counter/chart ahead of the state we
                        // actually resume from; a copy that broke off may have
                        // changed that state, so STOP measures it again
                        st.iteration = resume_it;
                        st.history.retain(|h| h.iteration < resume_it);
                        st.run.new_pace(base);
                    }
                }
            }
            #[cfg(all(feature = "metal", target_os = "macos", not(feature = "card")))]
            if !(base == 0 && stop.load(Ordering::Relaxed))
                && metal::solve(&solver, &stop, &lock_gen, &app, &req, base)
            {
                return;
            }
            let _ = &lock_gen;
            cpu_solve_loop(&solver, &stop, &app, &req, base);
        }));
        if let Err(p) = result {
            let msg = panic_msg(p.as_ref());
            eprintln!("solve worker panicked: {msg}");
            // un-poison the solver mutex so browse/save handlers keep
            // working on the last coherent-enough state instead of panicking
            solver.clear_poison();
            let mut st = lock_unpoisoned(&app.status);
            st.state = "stopped".to_string();
            st.error = format!("solve crashed: {msg}");
            if let Some(sw) = st.trust_sweep.as_mut() {
                sw.running = false;
            }
        }
        // a flop solved to the end is one the user studied: SHARE SOLVES may
        // give that solve, as it is, to the pool
        let solved = {
            let st = lock_unpoisoned(&app.status);
            (st.state == "done")
                .then(|| st.spot_request.clone())
                .flatten()
                .map(|spot| (spot, st.iteration, st.exploit_pct, st.elapsed_secs))
        };
        if let Some((spot, iterations, exploit_pct, seconds)) = solved {
            if app.share.on() {
                let mut s = lock_unpoisoned(&solver);
                // the status is this solver's still (no other spot was built since)
                if s.iteration == iterations && s.spot.config.board == spot.board {
                    s.ensure_symmetric();
                    share::offer_solved(
                        &app.share,
                        share::Finished {
                            solver: &s,
                            view: None,
                            iterations,
                            exploit_pct,
                            seconds,
                            source: "postflop",
                            lab: None,
                        },
                    );
                }
            }
            share::offer(
                &app.share,
                &spot,
                std::slice::from_ref(&spot.board),
                "postflop",
            );
        }
    });
    session.worker = Some(handle);
    Ok(())
}

/// Lock every running least-exploitable fit as one undoable edit (called
/// when a solve ends, however it ends). Returns the status note, or None
/// when there were no fits.
fn finish_fits(s: &mut Solver) -> Option<String> {
    if !s.has_fits() {
        return None;
    }
    let done = s.record_lock_edit(|s| {
        let labels = s.materialize_fits()?;
        let label = match labels.as_slice() {
            [one] => format!("Least-exploitable lock · {one}"),
            many => format!("Least-exploitable locks · {} nodes", many.len()),
        };
        Ok((labels, label))
    });
    Some(match done {
        Ok(labels) => format!(
            "locked {} least-exploitable fit{}",
            labels.len(),
            if labels.len() == 1 { "" } else { "s" }
        ),
        Err(e) => format!("least-exploitable fit could not be locked: {e}"),
    })
}

fn end_fits_status(st: &mut StatusInfo, note: Option<String>) {
    if let Some(note) = note {
        st.fits.clear();
        st.fit_note = note;
    }
}

/// A solve (or one trust-sweep level) reached its target or budget: record
/// the trust readout, and when a sweep has another level, set it on the
/// solver and return true (the caller keeps iterating; a GPU solve must
/// `update_locks` first). Called with the solver locked.
fn finish_level(
    s: &mut Solver,
    app: &AppState,
    readout: Option<solver::rnr::TrustReadout>,
    iterations: u32,
    seconds: f64,
) -> bool {
    let mut st = lock_unpoisoned(&app.status);
    st.trust_readout = readout.clone();
    let Some(sw) = st.trust_sweep.as_mut().filter(|w| w.running) else {
        return false;
    };
    if let Some(r) = readout {
        sw.points.push(SweepPoint {
            readout: r,
            iterations,
            seconds,
        });
    }
    sw.current += 1;
    if sw.current >= sw.levels.len() {
        sw.running = false;
        return false;
    }
    let t = sw.levels[sw.current];
    if let Err(e) = s.set_trust(Some(t)) {
        // validated when the sweep started; never expected
        sw.running = false;
        st.error = e;
        return false;
    }
    st.trust = Some(t);
    // each level converges from its own restart: a fresh chart per level
    st.history.clear();
    st.shown_pct = None;
    true
}

/// A solve ended before its target (STOP, or a crash): a running sweep ends
/// with the levels it finished.
fn end_sweep(app: &AppState) {
    if let Some(sw) = lock_unpoisoned(&app.status).trust_sweep.as_mut() {
        sw.running = false;
    }
}

/// Whether a stopping postflop solve at `iteration` should measure its
/// exploitability one last time: not when the session is being replaced,
/// nothing was solved, or the number on show was measured at this iteration.
fn measure_at_stop(app: &AppState, iteration: u32) -> bool {
    iteration > 0
        && !app.discard_solve.load(Ordering::Relaxed)
        && lock_unpoisoned(&app.status)
            .history
            .last()
            .map(|h| h.iteration)
            != Some(iteration)
}

/// Rounds a second when `rounds` were done since `start`.
fn rate(rounds: u32, start: std::time::Instant) -> f64 {
    rounds as f64 / start.elapsed().as_secs_f64().max(1e-9)
}

/// A stopped solve's last exploitability measurement, taken on the
/// strategies it stops with.
fn record_last_measurement(
    st: &mut StatusInfo,
    iteration: u32,
    exploit: f64,
    pot: f64,
    elapsed: f64,
) {
    let pct = exploit / pot * 100.0;
    st.shown_pct = Some(pct);
    st.iteration = iteration;
    st.exploit_chips = exploit;
    st.exploit_pct = pct;
    st.elapsed_secs = elapsed;
    st.history.push(HistoryPoint::now(iteration, pct));
}

/// A solve is about to go on after its locks changed (`Solver::locks_moved`):
/// restart it from its last answer, unless that still meets the target as it
/// stands (`pct`, % pot) and there is next to nothing to relearn. True when it
/// restarted. A running least-exploitable fit always changes the game, which
/// the measurement does not see.
fn restart_for_locks(s: &mut Solver, pct: f64, target: f64) -> bool {
    if pct <= target && !s.has_fits() {
        s.accept_locks();
        return false;
    }
    let epoch = s.average_epoch;
    s.restart_after_locks(s.iteration);
    s.average_epoch != epoch
}

/// Goes over to full numbers for the solve that starts, where there is room.
fn solve_in_full(s: &mut Solver, app: &AppState) {
    if room_in_full(s) {
        s.keep_in(Storage::F32);
    }
    show_held(s, app);
}

/// Whether the memory cap has room for the full numbers of a solve twice (WHY
/// makes a copy). The build only asked for 16 bits, once.
fn room_in_full(s: &Solver) -> bool {
    // before the first round the arenas are untouched and take no memory yet
    let held = if s.iteration > 0 { s.arena_bytes() } else { 0 };
    let cap_mb = mem_cap_beside_mb() + credit_mb(held as f64 / 1e6);
    let copies = match s.algo {
        Algorithm::PcfrPlus => 3.0,
        _ => 2.0,
    };
    let choice = storage_policy().choose(&s.spot, cap_mb, copies, None);
    matches!(choice, Ok((Storage::F32, _)))
}

/// Says what the open spot takes now.
fn show_held(s: &Solver, app: &AppState) {
    if let Some(tree) = lock_unpoisoned(&app.status).tree.as_mut() {
        tree.arena_mb = (s.arena_bytes() + to_come(s) + s.kept_bytes()) as f64 / 1e6;
    }
}

/// What a solve still takes on top of its arenas (PCFR+'s third, in bytes).
fn to_come(s: &Solver) -> u64 {
    match s.has_preds() {
        true => 0,
        false => s.spot.pred_bytes_for(s.storage, s.algo),
    }
}

/// `solve_in_full` for a solve on the card, which needs the arrays here only
/// when a first copy comes back: they are made ready while it works.
#[cfg(feature = "card")]
struct FullNumbers(Option<std::thread::JoinHandle<solver::cfr::Arenas>>);

#[cfg(feature = "card")]
impl FullNumbers {
    fn prepare(gpu: &solver::gpu::GpuSolver, s: &Solver) -> FullNumbers {
        // (a card that works in smaller numbers has none to give)
        let whole = gpu.small_numbers().is_none();
        let wanted = whole && s.storage != Storage::F32 && room_in_full(s);
        FullNumbers(wanted.then(|| {
            let spot = s.spot.clone();
            std::thread::spawn(move || solver::cfr::Arenas::ready(&spot, Storage::F32))
        }))
    }

    /// `sync_to_cpu`, the first time into the full arrays. A copy fills them
    /// whole, so nothing goes over from the old ones, which come back if it
    /// breaks off.
    fn copy_back(
        &mut self,
        gpu: &mut solver::gpu::GpuSolver,
        s: &mut Solver,
        app: &AppState,
    ) -> Result<(), String> {
        let ready = self.0.take().and_then(|made| made.join().ok());
        let old = ready.map(|arenas| s.swap_arenas(arenas));
        let copied = gpu.sync_to_cpu(s);
        if let (Err(_), Some(old)) = (&copied, old) {
            s.swap_arenas(old);
        }
        show_held(s, app);
        copied
    }
}

/// CPU solve loop. `base` is the solver's cumulative iteration at the start
/// of THIS run: termination compares (iteration - base) against the request's
/// max_iterations (per-run semantics, like report_solve), while the status
/// keeps reporting the cumulative counter the UI expects.
fn cpu_solve_loop(
    solver: &Arc<Mutex<Solver>>,
    stop: &AtomicBool,
    app: &Arc<AppState>,
    req: &SolveRequest,
    mut base: u32,
) {
    let start = std::time::Instant::now();
    let mut level_start = std::time::Instant::now();
    let (pot, mut seen_epoch) = {
        let mut s = lock_unpoisoned(solver);
        solve_in_full(&mut s, app);
        let pot = s.spot.tree.config.starting_pot;
        if s.iteration > solver::warm::WARM_CLOCK && s.locks_moved() {
            let pct = s.exploitability() / pot * 100.0;
            if restart_for_locks(&mut s, pct, req.target_exploit_pct) {
                base = s.iteration;
            }
        }
        (pot, s.average_epoch)
    };
    let mut plan = CheckPlan::postflop(base, req.target_exploit_pct).every(base, req.check_every);
    loop {
        if stop.load(Ordering::Relaxed) {
            let (note, last) = {
                let mut s = lock_unpoisoned(solver);
                let note = finish_fits(&mut s);
                s.ensure_symmetric();
                // the number shown for a stopped solve belongs to what it leaves
                let last =
                    measure_at_stop(app, s.iteration).then(|| (s.iteration, s.exploitability()));
                (note, last)
            };
            end_sweep(app);
            let mut st = lock_unpoisoned(&app.status);
            if let Some((it, e)) = last {
                record_last_measurement(&mut st, it, e, pot, start.elapsed().as_secs_f64());
            }
            end_fits_status(&mut st, note);
            st.state = "stopped".to_string();
            break;
        }
        yield_to_browse();
        let (it, epoch) = {
            let mut s = lock_unpoisoned(solver);
            if s.locks_moved() {
                // a lock set or removed while the solve runs
                let rounds = s.iteration;
                s.restart_after_locks(rounds);
            }
            s.iterate();
            (s.iteration, s.average_epoch)
        };
        if epoch != seen_epoch || it <= base {
            // the dial (POST /api/trust) or a lock moved mid-solve and
            // restarted the averages: the budget and chart start again
            seen_epoch = epoch;
            base = it - 1;
            plan.restart(base);
            level_start = std::time::Instant::now();
            let mut st = lock_unpoisoned(&app.status);
            st.history.clear();
            st.shown_pct = None;
        }
        let run_it = it.saturating_sub(base);
        if plan.due(it) || run_it >= req.max_iterations {
            let (e, fits, fit_err) = {
                let s = lock_unpoisoned(solver);
                let fits = s.fits_view();
                let err = fits.iter().map(|f| f.max_error as f64).fold(0.0, f64::max);
                (s.exploitability(), fits, err)
            };
            let pct = e / pot * 100.0;
            plan.measured(it, pct);
            let mut st = lock_unpoisoned(&app.status);
            st.iteration = it;
            st.exploit_chips = e;
            st.exploit_pct = pct;
            st.shown_pct = Some(pct);
            st.elapsed_secs = start.elapsed().as_secs_f64();
            st.iters_per_sec = rate(run_it, level_start);
            st.history.push(HistoryPoint::now(it, pct));
            st.fits = fits;
            let on_target = fit_err <= solver::fit::FIT_TOLERANCE;
            if (pct <= req.target_exploit_pct && on_target) || run_it >= req.max_iterations {
                drop(st);
                let mut s = lock_unpoisoned(solver);
                if s.locks_moved() || s.average_epoch != epoch {
                    // a lock or the dial moved during this check: not in the
                    // answer yet, so the solve is not over
                    continue;
                }
                let readout = s.trust_readout().ok();
                if finish_level(
                    &mut s,
                    app,
                    readout,
                    run_it,
                    level_start.elapsed().as_secs_f64(),
                ) {
                    base = s.iteration;
                    plan.restart(base);
                    seen_epoch = s.average_epoch;
                    level_start = std::time::Instant::now();
                    continue;
                }
                let note = finish_fits(&mut s);
                s.ensure_symmetric();
                // (the solver is held until it says so: the next lock finds a
                // solve that is over)
                let mut st = lock_unpoisoned(&app.status);
                end_fits_status(&mut st, note);
                st.state = "done".to_string();
                break;
            }
        } else {
            let mut st = lock_unpoisoned(&app.status);
            st.iteration = it;
            st.elapsed_secs = start.elapsed().as_secs_f64();
            st.iters_per_sec = rate(run_it, level_start);
        }
    }
}

/// GPU-backed solve loop: iterations run in VRAM; the CPU solver is FULLY
/// refreshed (regrets + strategy, sync_to_cpu) now and then (`CopyPace`) and
/// at stop/finish, so between syncs the CPU always holds a coherent
/// (regret, strategy, iteration) triple from the same GPU checkpoint.
///
/// Fallback: on any mid-solve GPU error this function attempts one final full
/// sync before returning Err. If that sync succeeds the CPU solver is at the
/// exact failure point; if the context is too broken even for the download,
/// the CPU solver still holds the last full checkpoint. A sync that breaks off
/// half way leaves arrays of both rounds side by side (`sync_to_cpu`): the CPU
/// solves on from there as from any start, and its accuracy counts only once
/// it is measured again.
#[cfg(feature = "card")]
fn gpu_solve_loop(
    solver: &Arc<Mutex<Solver>>,
    stop: &Arc<AtomicBool>,
    lock_gen: &std::sync::atomic::AtomicU64,
    app: &Arc<AppState>,
    req: &SolveRequest,
    base: &mut u32,
) -> Result<(), String> {
    use solver::gpu::GpuSolver;
    let _card = card::take(stop, || {});
    let started = std::time::Instant::now();
    // (asked first: nothing is planned for a card that is not used)
    if let Some(why) = solver::device::refused() {
        return Err(why);
    }
    let (budget_mb, usable) = gpu_budget();
    let budget = budget_mb * 1_000_000;
    let headstart = first_pass(solver, stop, app, req, budget, started);
    let started = headstart.as_ref().map(|_| started);
    if stop.load(Ordering::Relaxed) && app.discard_solve.load(Ordering::Relaxed) {
        // another spot takes its place: nobody will look at this one
        end_sweep(app);
        lock_unpoisoned(&app.status).state = "stopped".to_string();
        return Ok(());
    }
    let had_headstart = headstart.is_some();
    let (mut gpu, mut full, pot, run_base) = {
        let mut s = lock_unpoisoned(solver);
        // fits restart their node's average before the arenas are uploaded
        s.prepare_fits();
        // the normal layout whenever it fits; a tree too big for it is solved
        // in smaller numbers, or a part at a time, rather than sent to the
        // CPU (GpuSolver::new_auto)
        let mut run_base = if had_headstart { s.iteration } else { *base };
        let mut built = GpuSolver::new_auto_from(&s, budget, headstart);
        if usable && needs_16_bits(&s, &built, budget) {
            drop(built);
            let full = s.keep_in(Storage::Compressed);
            built = GpuSolver::new_auto(&s, budget);
            if let (Err(_), Some(full)) = (&built, full) {
                // the processor goes on, and needs nothing rounded
                s.swap_arenas(full);
            }
        }
        let mut gpu = match built {
            Ok(g) => g,
            Err(e) => {
                if had_headstart && stop.load(Ordering::Relaxed) {
                    // no round of the real game will follow the first pass:
                    // that has no strategy to show
                    s.reset_cold();
                }
                // (else the processor goes on from the first pass)
                *base = s.iteration;
                return Err(e);
            }
        };
        let pot = s.spot.tree.config.starting_pot;
        if s.iteration > solver::warm::WARM_CLOCK && s.locks_moved() {
            let pct = gpu.exploitability(&s)? / pot * 100.0;
            if restart_for_locks(&mut s, pct, req.target_exploit_pct) {
                run_base = s.iteration;
                if gpu.groups().is_empty() {
                    gpu.update_locks(&s)?;
                } else {
                    // solved a part at a time (the last lock was removed):
                    // the restarted averages are uploaded again
                    drop(gpu);
                    gpu = GpuSolver::new_auto(&s, budget)?;
                }
            }
        } else if !stop.load(Ordering::Relaxed) {
            // (too young for a restart)
            s.accept_locks();
        }
        let full = FullNumbers::prepare(&gpu, &s);
        *base = run_base;
        (gpu, full, pot, run_base)
    };
    if !gpu.groups().is_empty() || gpu.small_numbers().is_some() {
        println!("the tree does not fit the GPU as it is: {}", gpu.describe());
    }
    {
        let mut st = lock_unpoisoned(&app.status);
        st.gpu = true;
        st.gpu_note = String::new();
    }
    println!("solving on GPU");
    // the time shown is the user's wait, so a first pass counts
    let start = started.unwrap_or_else(std::time::Instant::now);
    let result = gpu_solve_inner(
        &mut gpu, &mut full, solver, stop, lock_gen, app, req, run_base, pot, start,
    );
    if result.is_err() {
        // best-effort final sync — see the fallback guarantee above
        let mut s = lock_unpoisoned(solver);
        let _ = full.copy_back(&mut gpu, &mut s, app);
    }
    result
}

/// Whether the card, which has less room than when this solve went over to full
/// numbers, takes it whole only from 16-bit ones: those can go there in smaller
/// numbers. `built`: what came of it in full.
#[cfg(feature = "card")]
fn needs_16_bits(s: &Solver, built: &Result<solver::gpu::GpuSolver, String>, budget: u64) -> bool {
    if s.storage == Storage::Compressed || storage_policy() != StoragePolicy::Auto {
        return false;
    }
    match built {
        Ok(gpu) => !gpu.groups().is_empty(),
        Err(_) => {
            let read = s.rnr_active().map(|r| r.villain);
            s.algo != Algorithm::PcfrPlus
                && solver::gpu::estimate_locked_bytes(
                    &s.spot,
                    s.use_isomorphism,
                    Storage::Compressed,
                    read,
                ) <= budget
        }
    }
}

/// Give a solve that starts from nothing its quick first pass
/// (`solver::first_pass`) where that saves time. When it had one the solver
/// holds a warm start, and what comes back is its start on the card. Whatever
/// goes wrong here, the solve just starts from nothing, as it would have
/// without.
#[cfg(feature = "card")]
fn first_pass(
    solver: &Arc<Mutex<Solver>>,
    stop: &AtomicBool,
    app: &Arc<AppState>,
    req: &SolveRequest,
    budget: u64,
    started: std::time::Instant,
) -> Option<solver::gpu::GpuReady> {
    use solver::first_pass::{FirstPass, Plan};
    let (plan, mut pass) = {
        let s = lock_unpoisoned(solver);
        let plan = Plan::of(&s, req.target_exploit_pct)?;
        (plan, FirstPass::new(&s, plan, budget).ok()?)
    };
    lock_unpoisoned(&app.status).gpu = true;
    let reset_status = || {
        let it = lock_unpoisoned(solver).iteration;
        let mut st = lock_unpoisoned(&app.status);
        st.gpu = false;
        st.iteration = it;
    };
    let mut rounds = 0;
    // STOP: go on with what it knows by now (`gpu_solve_inner` then plays one
    // round of the real game and measures that)
    while !stop.load(Ordering::Relaxed) {
        match pass.round() {
            Ok(true) => rounds += 1,
            Ok(false) => break,
            Err(_) => {
                reset_status();
                return None;
            }
        }
        let mut st = lock_unpoisoned(&app.status);
        st.iteration = plan.counts_as(rounds);
        st.elapsed_secs = started.elapsed().as_secs_f64();
    }
    if rounds == 0 || app.discard_solve.load(Ordering::Relaxed) {
        reset_status();
        return None;
    }
    let mut s = lock_unpoisoned(solver);
    match pass.hand_over(&mut s) {
        Ok(ready) => Some(ready),
        Err(_) => {
            s.reset_cold();
            drop(s);
            reset_status();
            None
        }
    }
}

#[cfg(feature = "card")]
#[allow(clippy::too_many_arguments)]
fn gpu_solve_inner(
    gpu: &mut solver::gpu::GpuSolver,
    full: &mut FullNumbers,
    solver: &Arc<Mutex<Solver>>,
    stop: &AtomicBool,
    lock_gen: &std::sync::atomic::AtomicU64,
    app: &Arc<AppState>,
    req: &SolveRequest,
    mut base: u32,
    pot: f64,
    start: std::time::Instant,
) -> Result<(), String> {
    let mut level_start = std::time::Instant::now();
    let mut seen_gen = lock_gen.load(Ordering::Relaxed);
    let mut plan = CheckPlan::postflop(base, req.target_exploit_pct).every(base, req.check_every);
    let mut copies = CopyPace::new();
    loop {
        // locks that changed come before STOP: the accuracy on show for a
        // stopped solve is that of the spot with them
        let stopping = stop.load(Ordering::Relaxed);
        let mut restarted = false;
        let g = lock_gen.load(Ordering::Relaxed);
        if g != seen_gen {
            seen_gen = g;
            let mut s = lock_unpoisoned(solver);
            // keep the device's dual progress for fits that stay, then a fit
            // added mid-solve restarts its node's average on both sides
            gpu.download_fits(&mut s)?;
            // (a solve that stops here keeps what it has learned: the next
            // SOLVE restarts it, as on the processor)
            let fresh = if stopping {
                Vec::new()
            } else {
                s.prepare_fits()
            };
            let moved = s.locks_moved() && !stopping;
            let grouped = !gpu.groups().is_empty();
            if moved && !grouped {
                // counted on the card: the copy here is of the last sync
                s.restart_after_locks(gpu.iteration);
            }
            let prev_epoch = gpu.average_epoch();
            if let Err(err) = gpu.update_locks(&s) {
                // the last sync brings the card's old averages back: whatever
                // restarted them here, a lock or a new trust level, has to
                // restart them again on the processor
                if moved || s.average_epoch != prev_epoch {
                    s.mark_locks_moved();
                }
                return Err(err);
            }
            if moved && grouped {
                s.accept_locks();
            }
            gpu.update_fits(&s, &fresh)?;
            if gpu.average_epoch() != prev_epoch || gpu.iteration < base {
                // a new trust level (POST /api/trust) or a lock restarted the
                // averages: the budget and chart start again
                base = gpu.iteration;
                plan.restart(base);
                copies = CopyPace::new();
                level_start = std::time::Instant::now();
                let mut st = lock_unpoisoned(&app.status);
                st.history.clear();
                st.shown_pct = None;
                restarted = true;
            } else if stopping {
                // an accuracy measured in this very round is without the locks
                let mut st = lock_unpoisoned(&app.status);
                st.history.pop_if(|h| h.iteration == gpu.iteration);
            }
        }
        // a warm start has no strategy to show before its first round, nor has
        // a solve whose averages were just restarted
        let bare = restarted || (base == solver::warm::WARM_CLOCK && gpu.iteration == base);
        if stopping && !bare {
            let mut s = lock_unpoisoned(solver);
            // the number shown for a stopped solve belongs to what it leaves
            // (best response on the device, as at every check)
            let last = if measure_at_stop(app, gpu.iteration) {
                Some((gpu.iteration, gpu.exploitability(&s)?))
            } else {
                None
            };
            full.copy_back(gpu, &mut s, app)?;
            gpu.download_fits(&mut s)?;
            let note = finish_fits(&mut s);
            s.ensure_symmetric();
            drop(s);
            end_sweep(app);
            let mut st = lock_unpoisoned(&app.status);
            if let Some((it, e)) = last {
                record_last_measurement(&mut st, it, e, pot, start.elapsed().as_secs_f64());
            }
            end_fits_status(&mut st, note);
            st.state = "stopped".to_string();
            return Ok(());
        }
        gpu.iterate()?;
        let it = gpu.iteration;
        // per-run budget: cumulative counter, per-run termination (like the
        // CPU loop — RE-SOLVE must not exit after one iteration)
        let run_it = it.saturating_sub(base);
        if plan.due(it) || run_it >= req.max_iterations {
            let mut advanced = false;
            let (e, finished, fits, note) = {
                let mut s = lock_unpoisoned(solver);
                // locks or a trust level that changed meanwhile come first
                if lock_gen.load(Ordering::Relaxed) != seen_gen
                    || s.average_epoch != gpu.average_epoch()
                {
                    continue;
                }
                // best response runs on the GPU (~50ms); the full arena
                // download is only paid now and then and when it ends
                let e = gpu.exploitability(&s)?;
                let pct = e / pot * 100.0;
                plan.measured(it, pct);
                // running fits: their lines' arenas and bounties are tiny,
                // so the readout and stopping rule stay fresh every check
                let fits = if s.has_fits() {
                    gpu.sync_fit_lines(&mut s)?;
                    gpu.download_fits(&mut s)?;
                    s.fits_view()
                } else {
                    Vec::new()
                };
                let on_target = fits
                    .iter()
                    .all(|f| f.max_error as f64 <= solver::fit::FIT_TOLERANCE);
                let mut finished =
                    (pct <= req.target_exploit_pct && on_target) || run_it >= req.max_iterations;
                if finished {
                    // readout on the device (~0.04 s); a sweep moves on to
                    // its next level without a download
                    let readout = gpu.trust_readout(&s).ok();
                    if finish_level(
                        &mut s,
                        app,
                        readout,
                        run_it,
                        level_start.elapsed().as_secs_f64(),
                    ) {
                        if let Err(err) = gpu.update_locks(&s) {
                            s.mark_locks_moved(); // see above
                            return Err(err);
                        }
                        base = gpu.iteration;
                        plan.restart(base);
                        level_start = std::time::Instant::now();
                        finished = false;
                        advanced = true;
                    }
                }
                let mut note = None;
                if finished {
                    full.copy_back(gpu, &mut s, app)?;
                    note = finish_fits(&mut s);
                    s.ensure_symmetric();
                }
                (e, finished, fits, note)
            };
            let pct = e / pot * 100.0;
            copies.measured(pct);
            let mut st = lock_unpoisoned(&app.status);
            st.iteration = it;
            st.exploit_chips = e;
            st.exploit_pct = pct;
            st.elapsed_secs = start.elapsed().as_secs_f64();
            if !advanced {
                // (a new sweep level starts its clock and its chart afresh)
                st.iters_per_sec = rate(run_it, level_start);
                st.history.push(HistoryPoint::now(it, pct));
            }
            st.fits = fits;
            end_fits_status(&mut st, note);
            if finished {
                st.shown_pct = Some(pct);
                st.state = "done".to_string();
                return Ok(());
            }
        } else {
            if run_it % QUEUED_ROUNDS == 0 {
                gpu.synchronize()?;
            }
            let mut copied = false;
            if copies.due_to_read() {
                // FULL sync, not strategy-only: keeps mid-solve browsing
                // fresh, and leaves a coherent regret+strategy checkpoint
                // for the CPU fallback (a strategy-only sync would strand
                // the CPU on fresh averages over stale regrets if the GPU
                // dies)
                gpu.synchronize()?;
                let mut s = lock_unpoisoned(solver);
                copies.copied(|| full.copy_back(gpu, &mut s, app))?;
                copied = true;
            }
            let mut st = lock_unpoisoned(&app.status);
            if copied {
                st.shown_pct = st.history.last().map(|h| h.exploit_pct);
            }
            st.iteration = it;
            st.elapsed_secs = start.elapsed().as_secs_f64();
            st.iters_per_sec = rate(run_it, level_start);
        }
    }
}

/// Rounds the graphics card may have waiting between two accuracy checks: more
/// would only make STOP slower to answer.
#[cfg(feature = "card")]
const QUEUED_ROUNDS: u32 = 10;

async fn stop_solve(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let st = state.clone();
    tokio::task::spawn_blocking(move || {
        stop_current(&st, false);
    })
    .await
    .ok();
    Json(serde_json::json!({"ok": true}))
}

/// Install a new postflop session under the session lock. Any session that
/// acquired a solve worker while the caller was building or loading (the
/// window between its stop_current and this install — the slot is None, so
/// a concurrent build's stop_current joins nothing) is stopped and joined
/// first. Otherwise that worker ran on as an orphan, writing iteration and
/// history into the NEW session's status, unstoppable until max_iterations.
fn install_session(state: &Arc<AppState>, session: Session, status: StatusInfo) {
    let _ending = lock_unpoisoned(&state.ending);
    let mut guard = without_solve(state);
    *guard = Some(session);
    state.opened.fetch_add(1, Ordering::Relaxed);
    *lock_unpoisoned(&state.status) = status;
    // WHY's private copy and other bet sizes belonged to the solve that is gone
    state.why.forget_aside();
    state.resize.forget();
}

/// The session with no solve in it, for a caller that holds `ending` and puts
/// another one in its place. The session is free while this waits for a solve
/// to end; one that begins in the meantime is ended too.
fn without_solve(state: &AppState) -> std::sync::MutexGuard<'_, Option<Session>> {
    loop {
        let mut open = lock_unpoisoned(&state.session);
        let worker = open.as_mut().and_then(|s| {
            state.discard_solve.store(true, Ordering::Relaxed);
            s.stop.store(true, Ordering::Relaxed);
            s.worker.take()
        });
        let Some(worker) = worker else { return open };
        drop(open);
        let _ = worker.join();
    }
}

/// Stop the running solve and wait for its end; Browse can read the session
/// meanwhile. With `drop_session` the session goes too: it is returned, to be
/// dropped or learned from.
fn stop_current(state: &Arc<AppState>, drop_session: bool) -> Option<Session> {
    if drop_session {
        // (for a solve that somebody else is stopping, too)
        state.discard_solve.store(true, Ordering::Relaxed);
    }
    let _ending = lock_unpoisoned(&state.ending);
    if !drop_session {
        let worker = lock_unpoisoned(&state.session).as_mut().and_then(|s| {
            s.stop.store(true, Ordering::Relaxed);
            s.worker.take()
        });
        if let Some(worker) = worker {
            let _ = worker.join();
        }
        return None;
    }
    let old = without_solve(state).take()?;
    *lock_unpoisoned(&state.status) = StatusInfo {
        state: "idle".to_string(),
        ..Default::default()
    };
    Some(old)
}

async fn get_status(State(state): State<Arc<AppState>>) -> Json<StatusInfo> {
    let mut st = lock_unpoisoned(&state.status).clone();
    st.left_secs = st.time_left();
    Json(st)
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
    /// Send the play from before the locks along, where it is kept.
    #[serde(default)]
    also_without_locks: Also,
}

/// A node as Browse shows it.
#[derive(Serialize)]
struct NodeReply {
    #[serde(flatten)]
    view: solver::query::NodeView,
    /// The same decision before the locks (`also_without_locks`).
    #[serde(skip_serializing_if = "Option::is_none")]
    without_locks: Option<solver::query::NodeView>,
    /// PRACTICE can deal hands at this decision (`Solver::can_deal_at`).
    drill: bool,
    /// The solve it was read from, for the drill.
    solve: String,
    /// How that solve stood, for numbers worked out beside it
    /// (`resize::standing`).
    state: Option<String>,
}

async fn get_node(
    State(state): State<Arc<AppState>>,
    Json(req): Json<NodeViewRequest>,
) -> Result<Json<NodeReply>, ApiError> {
    let (solver, solve) = practice::named_solve(&state)?;
    let stands = resize::standing(&state);
    let view = tokio::task::spawn_blocking(move || {
        let mut s = browse_lock(&solver);
        let (view, without_locks) = both(&mut *s, req.also_without_locks, |s| {
            s.ensure_symmetric();
            s.node_view(&req.path)
        })?;
        Ok::<_, String>(NodeReply {
            view,
            without_locks,
            drill: s.can_deal_at(&req.path)?,
            solve,
            state: stands,
        })
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    Ok(Json(view))
}

// ---------------------------------------------------------------------------
// Preflop solver (multiway, equity-model postflop)
// ---------------------------------------------------------------------------

/// The 169-class pairwise equity table, exact: read from disk once.
fn preflop_equity() -> Arc<solver::preflop::equity::EquityTable> {
    static T: std::sync::OnceLock<Arc<solver::preflop::equity::EquityTable>> =
        std::sync::OnceLock::new();
    T.get_or_init(|| {
        #[cfg(test)]
        {
            let repo_exact = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../cache/preflop_eq169_exact.bin"
            );
            if std::path::Path::new(repo_exact).exists() {
                Arc::new(solver::preflop::equity::EquityTable::load_or_build_exact(
                    repo_exact,
                ))
            } else {
                Arc::new(solver::preflop::equity::EquityTable::build(1000))
            }
        }
        #[cfg(not(test))]
        Arc::new(solver::preflop::equity::EquityTable::standard())
    })
    .clone()
}

/// Stop a running preflop solve AND reap its worker thread before the
/// session is replaced: a merely-signalled worker keeps running through its
/// current (possibly long) measuring pass, burning the shared rayon pool and
/// holding its VRAM into the next session's build/solve. `halt` also skips
/// the last accuracy check a plain STOP ends with.
async fn pf_stop_and_join(state: &Arc<AppState>, expected: Option<&str>) -> Result<(), ApiError> {
    let old_worker = {
        let mut guard = lock_unpoisoned(&state.preflop);
        pf_check_replace(&guard, expected)?;
        guard.as_mut().and_then(|s| {
            s.halt();
            s.worker.take()
        })
    };
    if let Some(h) = old_worker {
        tokio::task::spawn_blocking(move || {
            let _ = h.join();
        })
        .await
        .map_err(|e| bad_request(e.to_string()))?;
    }
    Ok(())
}

/// Install a freshly built/loaded preflop session, reaping any worker that
/// raced in against the OLD session first. `pf_stop_and_join` runs before the
/// long build/load, but the preflop mutex is free WHILE it runs, so a
/// concurrent pf_solve can pass its 409 check (the old worker was just
/// joined, status is no longer "running") and legitimately spawn a worker
/// against the session about to be replaced. pf_solve holds the mutex for its
/// whole body, so its spawn+store is atomic with respect to the lock scopes
/// here: each round either finds that worker's handle in the session (signal
/// its stop flag — the session's own, so the signal reaches it — take it, and
/// join OUTSIDE the lock), or finds no worker and swaps the session in the
/// SAME scope. Old workers are therefore always joined exactly once, none can
/// outlive its session, and a worker can only ever be spawned against the
/// session currently in AppState.
async fn pf_install_session(
    state: &Arc<AppState>,
    session: PreflopSession,
    expected: Option<&str>,
) -> Result<(), ApiError> {
    let mut session = Some(session);
    loop {
        let old_worker = {
            let mut guard = lock_unpoisoned(&state.preflop);
            pf_check_replace(&guard, expected)?;
            let worker = guard.as_mut().and_then(|s| {
                s.halt();
                s.worker.take()
            });
            match worker {
                Some(h) => h,
                None => {
                    *guard = session.take();
                    return Ok(());
                }
            }
        };
        tokio::task::spawn_blocking(move || {
            let _ = old_worker.join();
        })
        .await
        .map_err(|e| bad_request(e.to_string()))?;
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PfBuildOptions {
    #[serde(default)]
    multiway_model: Option<String>,
    expected: Option<String>,
}
impl PfBuildOptions {
    fn model(&self) -> Result<&str, ApiError> {
        match self
            .multiway_model
            .as_deref()
            .unwrap_or("three_way_table_v1")
        {
            model @ ("coupled_deck_v1" | "three_way_table_v1") => Ok(model),
            _ => Err(bad_request(
                "unsupported fresh-build multiway_model; use coupled_deck_v1 or three_way_table_v1",
            )),
        }
    }
}

async fn pf_build(
    State(state): State<Arc<AppState>>,
    Query(options): Query<PfBuildOptions>,
    Json(cfg): Json<solver::preflop::PreflopConfig>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // Reject invalid model or config before touching the old session or stop flag.
    // JSON config is unchanged; saved-game load/RE-SOLVE never uses this option.
    let model = options.model()?.to_string();
    solver::preflop::validate_config(&cfg).map_err(bad_request)?;
    // stop AND join a running preflop solve before replacing the session
    pf_stop_and_join(&state, options.expected.as_deref()).await?;
    let built = tokio::task::spawn_blocking(move || {
        let eq = preflop_equity();
        let mut built = solver::preflop::PreflopSolver::new(cfg, eq)?;
        built.set_multiway_equity_model(&model)?;
        let size = PfSize::of(&built);
        Ok::<_, String>((built, size))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    let (built, size) = built;
    let nodes = built.nodes.len();
    let action_nodes = built.nodes.iter().filter(|n| n.kind == 0).count();
    let arena_mb = built.arena_mb();
    let multiway_equity_model = built.multiway_equity_model();
    let icm = built.icm_summary();
    let status = PreflopStatus {
        size: Some(size),
        state: "idle".into(),
        hero: built.hero,
        frozen: built.seat_frozen.clone(),
        realization_note: built.realization_note.clone(),
        multiway_equity_model: multiway_equity_model.into(),
        ..Default::default()
    };
    let lock_state = status.locks.clone();
    pf_install_session(
        &state,
        PreflopSession {
            solver: Arc::new(Mutex::new(built)),
            stop: Arc::new(AtomicBool::new(false)),
            abandon: Arc::new(AtomicBool::new(false)),
            status: Arc::new(Mutex::new(status)),
            worker: None,
        },
        options.expected.as_deref(),
    )
    .await?;
    Ok(Json(serde_json::json!({
        "nodes": nodes, "action_nodes": action_nodes, "arena_mb": arena_mb,
        "lock_state": lock_state,
        "multiway_equity_model": multiway_equity_model, "icm": icm,
        "plan": size.plan()
    })))
}

/// Dry-run tree sizing for the lab's live estimate — no state touched.
async fn pf_estimate(
    Json(cfg): Json<solver::preflop::PreflopConfig>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let est = tokio::task::spawn_blocking(move || {
        let est = solver::preflop::estimate_tree(&cfg)?;
        let plan = PfSize::before(&cfg, &est).plan();
        // what a pot is worth in the side game, for the form to say
        let side_gains = cfg
            .side_game
            .as_ref()
            .and_then(|game| game.gains(cfg.positions.len()));
        Ok::<_, String>((est, plan, side_gains))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    let (est, plan, side_gains) = est;
    let arena_mb = est.arena_len as f64 * 8.0 / 1e6;
    let (limit_nodes, limit_mb) = (
        solver::preflop::limit_nodes(),
        solver::preflop::limit_arena_mb(),
    );
    let ok = !est.truncated && est.nodes <= limit_nodes && arena_mb <= limit_mb;
    Ok(Json(serde_json::json!({
        "nodes": est.nodes,
        "action_nodes": est.action_nodes,
        "arena_mb": arena_mb,
        "truncated": est.truncated,
        "ok": ok,
        "limit_nodes": limit_nodes,
        "limit_arena_mb": limit_mb,
        "plan": plan,
        "side_gains": side_gains,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PfSolveRequest {
    expected: Option<String>,
    #[serde(default = "pf_default_iterations")]
    iterations: u32,
    /// Measure the accuracy every so many rounds. Left out (the page does),
    /// the solve works out by itself when to look (`CheckPlan`).
    #[serde(default)]
    check_every: Option<u32>,
    /// Stop when the summed best-response gap (bb) drops below this.
    #[serde(default = "pf_default_target")]
    target_gap: f64,
    /// Versioned opt-in: publish real learned snapshots from iteration 2 on.
    // only a GPU solve publishes previews; the field keeps the opt-in on the wire
    #[cfg_attr(
        not(any(feature = "card", all(feature = "metal", target_os = "macos"))),
        allow(dead_code)
    )]
    #[serde(default)]
    early_preview: bool,
}
fn pf_default_iterations() -> u32 {
    2000
}
fn pf_default_target() -> f64 {
    0.01
}

/// The first preview comes after two rounds, later ones when `copies` says so.
/// Cadence is independent of the accuracy/convergence schedule and solver math.
// only a GPU solve publishes previews; the tests pin the cadence
#[cfg(any(feature = "card", all(feature = "metal", target_os = "macos"), test))]
fn pf_preview_due(done: u32, enabled: bool, copies: &CopyPace) -> bool {
    enabled && (done == 2 || (done > 2 && copies.due()))
}

/// Caller holds the solver mutex throughout the transactional download and
/// metadata commit. Failed transfers leave the previous CPU generation tagged.
/// The download callback must itself stage both arenas before modifying either.
#[cfg(any(feature = "card", all(feature = "metal", target_os = "macos"), test))]
fn pf_publish_gpu_snapshot(
    s: &mut solver::preflop::PreflopSolver,
    status: &Mutex<PreflopStatus>,
    iteration: u32,
    download: impl FnOnce(&mut solver::preflop::PreflopSolver) -> Result<(), String>,
) -> Result<(), String> {
    download(s)?;
    s.iteration = iteration;
    lock_unpoisoned(status).published_iteration = iteration;
    Ok(())
}

/// Best-response gaps and EVs on the CPU as a solve reports them. Under the
/// learned realization they are measured against the net's output at the
/// strategies being measured, not the blend the solve iterates on.
fn pf_measured_gaps(s: &mut solver::preflop::PreflopSolver) -> (Vec<f64>, Vec<f64>) {
    s.leaf_measure_begin();
    let out = s.check_accuracy();
    s.leaf_measure_end();
    out
}

/// A preflop solve is about to go on after its point locks changed: restart
/// it from its last answer, unless that still meets the target as it stands
/// (`gap`) and there is next to nothing to relearn; a restart would cost it
/// some 500 rounds. Returns what `PreflopSolver::restart_after_locks` does.
fn pf_restart_for_locks(
    s: &mut solver::preflop::PreflopSolver,
    gap: f64,
    target: f64,
) -> Option<f32> {
    if gap < target {
        s.accept_locks();
        return None;
    }
    s.restart_after_locks()
}

/// How a preflop solve ended.
#[derive(Clone, Copy, PartialEq)]
enum PfEnd {
    /// Target or iteration limit, straight after an accuracy check.
    Done,
    /// STOP, after one last accuracy check on the strategies it stopped with.
    Stopped,
    /// Cut off with no accuracy check on what it leaves: a crash, a session
    /// being replaced, or a STOP before the first iteration finished.
    Interrupted,
}

/// Caller holds the solver mutex. Publish terminal state only after clearing
/// cancellation, so a reader observing stopped/done cannot receive canceled
/// zero-valued evaluations. Interrupted native arenas retain existing counter
/// semantics, but are never advertised with a stale measured accuracy.
fn pf_finish_preflop(
    s: &mut solver::preflop::PreflopSolver,
    status: &Mutex<PreflopStatus>,
    reason: &str,
    end: PfEnd,
    error: Option<String>,
) {
    s.set_stop_flag(None);
    let mut st = lock_unpoisoned(status);
    // The restart check may consume the solver's flag before the first
    // round. Keep OLD SOLVE through that check and all running previews.
    if end == PfEnd::Interrupted && st.locks.locks_moved {
        s.defer_lock_check();
    }
    st.locks.locks_moved = s.locks_moved();
    if end == PfEnd::Interrupted {
        st.invalidate_accuracy(s.iteration);
        st.preview_note = "Snapshot may include an interrupted player sweep; accuracy has not been measured for this snapshot.".into();
    }
    st.iteration = s.iteration;
    st.published_iteration = s.iteration;
    st.stop_reason = reason.into();
    st.phase = "idle".into();
    if let Some(error) = error {
        st.error = error;
    }
    st.state = if end == PfEnd::Done {
        "done"
    } else {
        "stopped"
    }
    .into();
}

#[derive(Clone, Serialize)]
struct PfPublication {
    #[serde(flatten)]
    locks: PfLockState,
    multiway_model: String,
    published_iteration: u32,
    accuracy_iteration: Option<u32>,
    gap_total: Option<f64>,
    target_gap: Option<f64>,
    converged: bool,
}
impl PreflopStatus {
    fn publication(&self) -> PfPublication {
        PfPublication {
            locks: self.locks.clone(),
            multiway_model: self.multiway_equity_model.clone(),
            published_iteration: self.published_iteration,
            accuracy_iteration: self.accuracy_iteration,
            gap_total: self.accuracy_iteration.map(|_| self.gap_total),
            target_gap: self.target_gap,
            converged: !self.locks.locks_moved
                && self.stop_reason == "target_reached"
                && self.accuracy_iteration == Some(self.published_iteration),
        }
    }
    /// The name of the save that holds this very game, if one does.
    fn save_name(&self) -> Option<String> {
        self.save.as_ref()?.name(self.locks.revision)
    }

    /// The last accuracy check, for a save of the game.
    fn measured(&self) -> Option<solver::preflop::Measured> {
        Some(solver::preflop::Measured {
            iteration: self.accuracy_iteration?,
            gaps: self.gaps.clone(),
            gap_total: self.gap_total,
            evs: self.evs.clone(),
            target_gap: self.target_gap,
            stop_reason: self.stop_reason.clone(),
        })
    }

    /// The check that a loaded game was saved with.
    fn set_measured(&mut self, m: solver::preflop::Measured) {
        self.accuracy_iteration = Some(m.iteration);
        self.gaps = m.gaps;
        self.gap_total = m.gap_total;
        self.evs = m.evs;
        self.target_gap = m.target_gap;
        self.stop_reason = m.stop_reason;
    }

    fn invalidate_accuracy(&mut self, iteration: u32) {
        self.iteration = iteration;
        self.published_iteration = iteration;
        self.accuracy_iteration = None;
        self.checks.clear();
        self.gaps.clear();
        self.evs.clear();
        self.gap_total = 0.0;
        self.stop_reason.clear();
        self.preview_note.clear();
        self.trust_readout = None;
    }

    /// Mirror the dial's engine state (hero, profiles and trust shape it).
    fn mirror_trust(&mut self, s: &solver::preflop::PreflopSolver) {
        self.locks.locks_moved = s.locks_moved();
        self.trust = s.trust();
        self.trust_seats = s.trust_seats();
        self.locks.rnr_active = self.trust.is_some() && !self.trust_seats.is_empty();
        self.refresh_gpu_policy_size(s);
    }

    /// Recompute the policy-dependent part of the GPU memory estimate
    /// (point locks, profiles, and the trust dial).
    fn refresh_gpu_policy_size(&mut self, s: &solver::preflop::PreflopSolver) {
        #[cfg(feature = "card")]
        if let Some(size) = self.size.as_mut() {
            size.gpu_policy_mb = solver::preflop::gpu::policy_need_mb(s);
            size.gpu_large_policy_mb = solver::preflop::gpu::large_policy_need_mb(s);
        }
        #[cfg(all(feature = "metal", target_os = "macos", not(feature = "card")))]
        if let Some(size) = self.size.as_mut() {
            size.gpu_policy_mb = metal_preflop::policy_mb(s);
        }
        #[cfg(not(any(feature = "card", all(feature = "metal", target_os = "macos"))))]
        let _ = s;
    }
}

/// A solve's use of the graphics card, once one that is still stopping has given
/// it back: its page says that it waits.
#[cfg(any(feature = "card", all(feature = "metal", target_os = "macos")))]
fn pf_take_card(stop: &Arc<AtomicBool>, status: &Mutex<PreflopStatus>) -> card::CardUse<'static> {
    let waiting = std::cell::Cell::new(false);
    let card = card::take(stop, || {
        waiting.set(true);
        lock_unpoisoned(status).phase = "waiting".into();
    });
    if waiting.get() {
        let mut st = lock_unpoisoned(status);
        st.phase = "iterating".into();
        st.plan = st.size.map(|size| size.plan());
    }
    card
}
#[derive(Serialize)]
struct PfPublished<T> {
    #[serde(flatten)]
    result: T,
    publication: PfPublication,
}

/// The live preflop game's handles: solver, stop flag and status.
type PfSessionHandles = (
    Arc<Mutex<solver::preflop::PreflopSolver>>,
    Arc<AtomicBool>,
    Arc<Mutex<PreflopStatus>>,
);

fn pf_session(state: &AppState) -> Result<PfSessionHandles, ApiError> {
    lock_unpoisoned(&state.preflop)
        .as_ref()
        .map(|s| (s.solver.clone(), s.stop.clone(), s.status.clone()))
        .ok_or_else(|| bad_request("no preflop game built yet"))
}

/// Read-only queries need an idle solver. Mutations reserve it with PfWrite
/// before waiting, so a solve cannot start with the pre-edit stamp.
fn pf_reject_if_running(status: &Mutex<PreflopStatus>) -> Result<(), ApiError> {
    lock_unpoisoned(status).check_idle(None)
}

async fn pf_solve(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PfSolveRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    pf_solve_start(&state, req)?;
    let app = state.clone();
    let _ = tokio::task::spawn_blocking(move || share::make_way(&app)).await;
    Ok(Json(serde_json::json!({"ok": true})))
}

fn pf_solve_start(state: &Arc<AppState>, req: PfSolveRequest) -> Result<(), ApiError> {
    if !req.target_gap.is_finite() || req.target_gap < 0.0 {
        return Err(bad_request("target_gap must be finite and nonnegative"));
    }
    let mut guard = lock_unpoisoned(&state.preflop);
    let session = guard
        .as_mut()
        .ok_or_else(|| bad_request("no preflop game built yet"))?;
    let (solver, stop, abandon, status) = (
        session.solver.clone(),
        session.stop.clone(),
        session.abandon.clone(),
        session.status.clone(),
    );
    {
        // check-and-set in ONE lock scope: a second POST while a solve runs
        // gets 409 instead of spawning a second thread over the same solver
        let mut st = lock_unpoisoned(&status);
        st.check_edit(req.expected.as_deref())?;
        if st.state == "running" {
            return Err((
                StatusCode::CONFLICT,
                "a preflop solve is already running".to_string(),
            ));
        }
        stop.store(false, Ordering::Relaxed);
        abandon.store(false, Ordering::Relaxed);
        st.plan = st.size.map(|size| size.plan());
        st.state = "running".into();
        st.opened = false;
        st.locks.revision += 1;
        st.stop_reason.clear();
        st.preview_note.clear();
        st.target_gap = Some(req.target_gap);
        let every = req.check_every.unwrap_or(PREFLOP_EVERY);
        st.run = time_left::Run::new(req.target_gap, req.iterations, every, &stop).preflop();
        st.checks.clear();
        st.round_at = None;
        st.error = String::new();
    }
    // the previous worker (if any) has finished — its last act is setting a
    // non-"running" state — so this join is instant; it reaps the thread
    // (and, on GPU builds, its VRAM) before the new solve starts
    if let Some(h) = session.worker.take() {
        let _ = h.join();
    }
    let app = state.clone();
    let handle = std::thread::spawn(move || {
        // Unwind guard: like the postflop worker, state leaves "running"
        // only on the loop's normal exits — an uncaught panic would 409
        // every later pf_solve AND every pf_reject_if_running mutation
        // (table, hero, locks) until a rebuild. The join in pf_solve stays
        // instant too: even a panicked worker's last act is setting a
        // non-"running" state.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            share::make_way(&app);
            let max = req.iterations.max(1);
            let mut done = 0u32;
            // cooperative stop: the CPU traversal polls this at its fan-out
            // nodes and the GPU engine between per-player sweeps, so STOP lands
            // within a fraction of an iteration instead of after a whole one
            // (plus a full accuracy pass) on big games
            {
                let mut s = pf_solver_lock(&solver);
                s.set_stop_flag(Some(stop.clone()));
                s.leaf_refresh_every(REFRESH_EVERY);
            }
            // ...and cleared on every exit (normal, stopped, panic) so a later
            // browse/export/hero traversal never sees a stale "stop" and bails
            struct ClearStop(Arc<Mutex<solver::preflop::PreflopSolver>>);
            impl Drop for ClearStop {
                fn drop(&mut self) {
                    // A concurrent snapshot reader may briefly own this lock. Do
                    // not leave a stopped flag attached merely because it won.
                    lock_unpoisoned(&self.0).set_stop_flag(None);
                }
            }
            let _clear_stop = ClearStop(solver.clone());

            // GPU when built with the feature, enabled, and the game fits the
            // VRAM budget; anything else — including a card that fails in the
            // middle — falls back to the CPU + system RAM without losing progress.
            #[cfg(feature = "card")]
            let _card = gpu_enabled().then(|| pf_take_card(&stop, &status));
            // Pots on the sample deals: rounds learn on a share of the deals, and
            // on more of them the closer the solve gets.
            // GTOPEN_FULL_SAMPLES=1 is for comparing against that.
            let learns_on_all = std::env::var_os("GTOPEN_FULL_SAMPLES").is_some();
            // A game that was measured goes on with the deals its gap asks for,
            // and with what its solve before this one learned about it.
            let (mut sample_steps, on_a_share) = {
                let mut s = lock_unpoisoned(&solver);
                let st = lock_unpoisoned(&status);
                let new = SampleSteps::new(s.cfg.icm.is_some());
                let steps = if st.accuracy_iteration == Some(s.iteration) {
                    (st.sample_steps.clone().unwrap_or(new)).go_on(st.gap_total)
                } else {
                    new
                };
                // (what the processor's rounds go by, if there are any)
                s.learn_on((!learns_on_all).then_some(&steps));
                (steps, !learns_on_all && s.has_sampled_pots())
            };
            #[cfg(feature = "card")]
            // no card (or no driver for it) is the processor's job, not an error
            let mut gpu: Option<solver::preflop::gpu::PreflopGpu> =
                if gpu_enabled() && solver::gpu::vram_info_mb().is_some() {
                    let budget = gpu_budget().0;
                    let mut s = lock_unpoisoned(&solver);
                    // an AMD card has to show first that it is right: some
                    // seconds, and the page says what they are for
                    let amd = solver::device::is_amd();
                    if amd {
                        lock_unpoisoned(&status).phase = "starting".into();
                    }
                    let engine = solver::preflop::gpu::PreflopGpu::new_throughput(&s, budget);
                    if amd {
                        lock_unpoisoned(&status).phase = "iterating".into();
                    }
                    match engine {
                        Ok((mut g, selection)) => {
                            // The card's rounds learn on a rotating share of the
                            // sample deals, its checks read all of them. The
                            // engine says where that does not apply (the trust
                            // dial, no such pots) and stays as it was.
                            let rotation = if learns_on_all {
                                Err("GTOPEN_FULL_SAMPLES is set".to_string())
                            } else {
                                use solver::preflop::gpu::{LEARN_SAMPLES, LEARN_SEED};
                                g.learn_on_samples(&s, LEARN_SAMPLES, LEARN_SEED)
                                    .and_then(|()| g.set_learning_samples(sample_steps.samples()))
                            };
                            match &rotation {
                                Ok(()) => println!(
                                    "preflop learning on {} of 1024 multiway samples a pass",
                                    g.learning_samples()
                                ),
                                Err(why) => {
                                    println!("preflop learning on every multiway sample: {why}")
                                }
                            }
                            if !g.runs_the_nets(&s) {
                                s.leaf_refresh_every(solver::preflop::REFRESH_EVERY_APART);
                            }
                            let mut st = lock_unpoisoned(&status);
                            st.gpu = true;
                            st.gpu_note = if selection.mode == "large_game" {
                                "Large-game GPU mode".into()
                            } else if selection.mode == "retained_cohorts" {
                                "Shared GPU evaluation".into()
                            } else if selection.static_cdf {
                                "Memory-efficient GPU evaluation".into()
                            } else {
                                format!(
                                    "Standard GPU evaluation: {}",
                                    selection
                                        .fallback_reason
                                        .as_deref()
                                        .unwrap_or("shared evaluation unavailable")
                                )
                            };
                            println!(
                                "preflop solving on GPU: {}",
                                serde_json::to_string(&selection).unwrap()
                            );
                            Some(g)
                        }
                        Err(err) => {
                            println!("preflop gpu unavailable ({err}); solving on CPU");
                            let mut st = lock_unpoisoned(&status);
                            st.gpu = false;
                            // the plan's plain reason when it saw this coming
                            st.gpu_note = match st.size.map(|size| size.plan()) {
                                Some(plan) if plan.engine == "cpu" => {
                                    format!("Solving on the CPU: {}.", plan.reason)
                                }
                                _ => format!(
                                    "Solving on the CPU: the GPU could not take this game ({err})."
                                ),
                            };
                            None
                        }
                    }
                } else {
                    None
                };

            // The host solver remains the last coherent published snapshot while
            // device work runs. Only the device worker advances this private clock.
            #[cfg(feature = "card")]
            let mut gpu_iteration = lock_unpoisoned(&solver).iteration;
            // Tracks whether the CPU solver already holds an exact snapshot of the
            // device arenas at `gpu_iteration`, avoiding duplicate full-arena
            // downloads when Leafnet refreshes, previews, and checkpoints coincide.
            #[cfg(feature = "card")]
            let mut gpu_synced_iter: Option<u32> = Some(gpu_iteration);
            // Previews of a running solve are for the reader alone.
            #[cfg(feature = "card")]
            let mut copies = CopyPace::new();

            // The solve's own round count plans the checks, so they fall on the
            // rounds Leafnet refreshes at, also when a stopped solve goes on.
            let (mut start_round, mut plan) = {
                let s = lock_unpoisoned(&solver);
                let slow = s.leaf_terminals().is_some() && s.live_seats().iter().all(|l| *l);
                let plan = CheckPlan::preflop(s.iteration, req.target_gap, slow)
                    .every(s.iteration, req.check_every);
                (s.iteration, plan)
            };
            // The point locks changed: a check before the first round says
            // whether the answer so far still holds (`pf_restart_for_locks`).
            // A young solve never needs a restart. Its first completed
            // iteration accepts the locks, so a STOP before it keeps them due.
            let mut weigh_locks = {
                let s = lock_unpoisoned(&solver);
                s.locks_moved() && s.iteration > solver::warm::WARM_CLOCK
            };
            // the Mac's own GPU first: what it leaves goes on below
            #[cfg(all(feature = "metal", target_os = "macos", not(feature = "card")))]
            {
                if metal_preflop::solve(
                    &solver,
                    &status,
                    &stop,
                    &abandon,
                    &req,
                    &mut start_round,
                    &mut plan,
                    &mut weigh_locks,
                    (!learns_on_all).then_some(&mut sample_steps),
                ) {
                    return;
                }
                let mut s = lock_unpoisoned(&solver);
                s.learn_on((!learns_on_all).then_some(&sample_steps));
                done += s.iteration - start_round;
            }

            loop {
                pf_yield_to_waiters();
                // STOP ends the solve with one last accuracy check (the checkpoint
                // code below) on the strategies it stops with, so the gap it
                // reports is the gap of what is left on screen. There is no check
                // when the session is going away or nothing was solved yet.
                let stopping = stop.load(Ordering::Relaxed);
                let check_at_stop = stopping && !abandon.load(Ordering::Relaxed) && {
                    #[cfg(feature = "card")]
                    let solved = if gpu.is_some() {
                        gpu_iteration
                    } else {
                        lock_unpoisoned(&solver).iteration
                    };
                    #[cfg(not(feature = "card"))]
                    let solved = lock_unpoisoned(&solver).iteration;
                    solved > 0
                };
                if stopping && !check_at_stop {
                    #[cfg(feature = "card")]
                    if let Some(g) = gpu.as_mut() {
                        let mut s = lock_unpoisoned(&solver);
                        if gpu_synced_iter != Some(gpu_iteration) {
                            if let Err(err) =
                                pf_publish_gpu_snapshot(&mut s, &status, gpu_iteration, |s| {
                                    g.sync_to_cpu(s)?;
                                    g.sync_leaf_corr_to_cpu(s)
                                })
                            {
                                // final download failed: browse/save keep serving
                                // the last successful checkpoint — say so instead
                                // of silently presenting stale data as current
                                println!(
                                    "preflop gpu final sync failed ({err}); \
                                 CPU data is from the last checkpoint"
                                );
                                let mut st = lock_unpoisoned(&status);
                                st.gpu = false;
                                st.gpu_note = format!(
                                    "GPU final sync failed: {err} — browse/save show \
                                 the last completed checkpoint"
                                );
                                s.iteration = st.published_iteration;
                            } else {
                                lock_unpoisoned(&status).published_iteration = s.iteration;
                                let _ = g.leaf_settle_on_gpu(&mut s, gpu_iteration);
                            }
                        } else {
                            let _ = g.leaf_settle_on_gpu(&mut s, gpu_iteration);
                        }
                    }
                    let mut s = lock_unpoisoned(&solver);
                    // learned realization: leave the game priced with the net's
                    // output at the strategies it stops with, as a reload prices it
                    s.leaf_settle(false);
                    pf_finish_preflop(&mut s, &status, "stopped", PfEnd::Interrupted, None);
                    return;
                }
                let mut s = lock_unpoisoned(&solver);
                // an accuracy check answers to `abandon` alone (see below)
                s.set_stop_flag(Some(stop.clone()));
                if !stopping && !weigh_locks {
                    // false: the pass was cut short by STOP, some seats swept
                    #[cfg(feature = "card")]
                    let completed = {
                        let mut completed;
                        let mut failed: Option<String> = None;
                        match gpu.as_mut() {
                            Some(g) => {
                                // GPU state is self-contained after construction. Do not
                                // make each click wait for another full device iteration.
                                drop(s);
                                gpu_synced_iter = None;
                                let result = g.try_iterate_counter(&mut gpu_iteration, Some(&stop));
                                s = lock_unpoisoned(&solver);
                                completed = matches!(result, Ok(true));
                                if completed {
                                    s.accept_locks();
                                }
                                match result {
                                    Err(err) => failed = Some(err),
                                    // learned realization: refresh the flop
                                    // corrections from the device's averages
                                    // (directly on GPU when supported, else CPU fallback)
                                    Ok(true) if s.leaf_refresh_due(gpu_iteration) => {
                                        match g.refresh_leaf_on_gpu(&mut s, gpu_iteration) {
                                            Ok(true) => {}
                                            Ok(false) => {
                                                match pf_publish_gpu_snapshot(
                                                    &mut s,
                                                    &status,
                                                    gpu_iteration,
                                                    |s| g.sync_to_cpu(s),
                                                ) {
                                                    Ok(()) => {
                                                        gpu_synced_iter = Some(gpu_iteration);
                                                        s.refresh_leaf_values();
                                                        if let Err(err) = g.upload_leaf_corr(&s) {
                                                            failed = Some(format!(
                                                                "learned correction upload failed: {err}"
                                                            ));
                                                        }
                                                    }
                                                    Err(err) => {
                                                        failed = Some(format!(
                                                            "learned correction sync failed: {err}"
                                                        ))
                                                    }
                                                }
                                            }
                                            Err(err) => {
                                                failed = Some(format!(
                                                    "GPU learned refresh failed: {err}"
                                                ));
                                            }
                                        }
                                    }
                                    Ok(_) => {}
                                }
                                // The three-player net, on the same schedule: on the
                                // card, or on the host from a download of the solve
                                // where the card has no room for it.
                                if completed
                                    && failed.is_none()
                                    && g.has_leaf3()
                                    && s.leaf3_refresh_due(gpu_iteration)
                                {
                                    match g.refresh_leaf3_on_gpu(&mut s, gpu_iteration) {
                                        Ok(true) if gpu_synced_iter == Some(gpu_iteration) => {
                                            // the host has this round's strategies already
                                            // (the refresh above downloaded them): give it
                                            // the corrections that belong to them
                                            if let Err(err) = g.sync_leaf_corr_to_cpu(&mut s) {
                                                failed = Some(format!(
                                                    "three-player correction download failed: {err}"
                                                ));
                                            }
                                        }
                                        Ok(true) => {}
                                        Ok(false) => {
                                            let synced = if gpu_synced_iter == Some(gpu_iteration) {
                                                Ok(())
                                            } else {
                                                pf_publish_gpu_snapshot(
                                                    &mut s,
                                                    &status,
                                                    gpu_iteration,
                                                    |s| {
                                                        g.sync_to_cpu(s)?;
                                                        g.sync_leaf_corr_to_cpu(s)
                                                    },
                                                )
                                            };
                                            match synced {
                                                Ok(()) => {
                                                    gpu_synced_iter = Some(gpu_iteration);
                                                    s.refresh_leaf3_values();
                                                    if let Err(err) = g.upload_leaf3_corr(&s) {
                                                        failed = Some(format!(
                                                            "three-player correction upload failed: {err}"
                                                        ));
                                                    }
                                                }
                                                Err(err) => {
                                                    failed = Some(format!(
                                                        "three-player correction sync failed: {err}"
                                                    ))
                                                }
                                            }
                                        }
                                        Err(err) => {
                                            failed = Some(format!(
                                                "three-player refresh on the card failed: {err}"
                                            ))
                                        }
                                    }
                                }
                            }
                            None => {
                                completed = s.try_iterate();
                            }
                        }
                        if let Some(err) = failed {
                            println!("preflop gpu failed mid-solve ({err}); continuing on CPU");
                            if let Some(mut g) = gpu.take() {
                                if let Err(e2) =
                                    pf_publish_gpu_snapshot(&mut s, &status, gpu_iteration, |s| {
                                        g.sync_to_cpu(s)?;
                                        if g.sync_leaf_corr_to_cpu(s).is_err() {
                                            s.leaf_mark_moved();
                                        }
                                        Ok(())
                                    })
                                {
                                    println!(
                                        "preflop gpu sync after failure also failed ({e2}); \
                                 CPU resumes from the last checkpoint"
                                    );
                                }
                            }
                            {
                                let mut st = lock_unpoisoned(&status);
                                st.gpu = false;
                                st.run.new_pace(start_round);
                                st.gpu_note =
                                    format!("GPU failed mid-solve: {err} — continuing on CPU");
                            }
                            s.leaf_refresh_every(REFRESH_EVERY);
                            // the device's pass is lost; this one decides
                            completed = s.try_iterate();
                        }
                        completed
                    };
                    #[cfg(not(feature = "card"))]
                    let completed = s.try_iterate();
                    if stop.load(Ordering::Relaxed) {
                        // STOP: nothing to publish here, the loop head takes over. A
                        // pass cut short moved the strategies without moving the
                        // iteration count, so the net's output for this iteration no
                        // longer belongs to them.
                        if !completed {
                            s.leaf_mark_moved();
                            #[cfg(feature = "card")]
                            if let Some(g) = gpu.as_mut() {
                                g.leaf_mark_moved();
                            }
                        }
                        drop(s);
                        continue;
                    }
                    done += 1;
                    if !plan.due(start_round + done) && done < max {
                        #[cfg(feature = "card")]
                        let iteration = if gpu.is_some() {
                            gpu_iteration
                        } else {
                            s.iteration
                        };
                        #[cfg(not(feature = "card"))]
                        let iteration = s.iteration;
                        // Real learned preview: no extra CFR or accuracy pass. A GPU
                        // download stages BOTH arenas transactionally for coherent reads.
                        #[cfg(feature = "card")]
                        let published = if let Some(g) = gpu.as_mut() {
                            if gpu_synced_iter == Some(gpu_iteration) {
                                copies.fresh();
                                true
                            } else if pf_preview_due(done, req.early_preview, &copies) {
                                lock_unpoisoned(&status).phase = "publishing".into();
                                match copies.copied(|| {
                                    pf_publish_gpu_snapshot(&mut s, &status, gpu_iteration, |s| {
                                        g.sync_to_cpu(s)?;
                                        g.sync_leaf_corr_to_cpu(s)
                                    })
                                }) {
                                    Ok(()) => {
                                        gpu_synced_iter = Some(gpu_iteration);
                                        true
                                    }
                                    Err(err) => {
                                        lock_unpoisoned(&status).preview_note = format!(
                                    "Early preview unavailable ({err}); keeping the previous snapshot.");
                                        false
                                    }
                                }
                            } else {
                                false
                            }
                        } else {
                            true
                        }; // CPU arenas already contain the completed pass.
                        #[cfg(not(feature = "card"))]
                        let published = true;
                        let mut st = lock_unpoisoned(&status);
                        st.iteration = iteration;
                        st.round_at = Some(std::time::Instant::now());
                        st.phase = "iterating".into();
                        if published {
                            st.published_iteration = iteration;
                            st.preview_note.clear();
                        }
                        drop(st);
                        drop(s);
                        continue;
                    }
                }
                #[cfg(feature = "card")]
                let iteration = if gpu.is_some() {
                    gpu_iteration
                } else {
                    s.iteration
                };
                #[cfg(not(feature = "card"))]
                let iteration = s.iteration;
                {
                    // Announce accuracy work before it runs. GPU measurement leaves
                    // the published host snapshot available; CPU work holds it.
                    {
                        let mut st = lock_unpoisoned(&status);
                        st.iteration = iteration;
                        st.round_at = Some(std::time::Instant::now());
                        st.phase = if stopping { "final_check" } else { "measuring" }.into();
                    }
                    // STOP does not cut an accuracy check short: the check that is
                    // running becomes the solve's last one. Only `abandon` does.
                    s.set_stop_flag(Some(abandon.clone()));
                    #[cfg(feature = "card")]
                    let (gaps, evs) = {
                        // a failed checkpoint download counts as a GPU failure
                        // too: the device can no longer keep the CPU in sync,
                        // so fall back instead of silently serving stale data
                        let mut gpu_err: Option<String> = None;
                        let mut ge_gpu: Option<(Vec<f64>, Vec<f64>)> = None;
                        if let Some(g) = gpu.as_mut() {
                            // Learned realization: measure against the net's output
                            // at this snapshot's strategies (the gap a reload of it
                            // reports), not the blend the solve iterates on.
                            let mut gpu_leaf_measured = false;
                            let leaf_ready = if s.leaf_terminals().is_some() {
                                match g.leaf_measure_begin_on_gpu(&mut s, gpu_iteration) {
                                    Ok(true) => {
                                        gpu_leaf_measured = true;
                                        Ok(())
                                    }
                                    Ok(false) => {
                                        let synced =
                                            if s.leaf_values_stale_at(gpu_iteration)
                                                && gpu_synced_iter != Some(gpu_iteration)
                                            {
                                                pf_publish_gpu_snapshot(
                                                    &mut s,
                                                    &status,
                                                    gpu_iteration,
                                                    |s| g.sync_to_cpu(s),
                                                )
                                                .map(|()| {
                                                    gpu_synced_iter = Some(gpu_iteration);
                                                })
                                                .map_err(|err| {
                                                    format!("learned correction sync failed: {err}")
                                                })
                                            } else {
                                                Ok(())
                                            };
                                        synced.and_then(|()| {
                                            s.leaf_measure_begin();
                                            g.upload_leaf_corr(&s).map_err(|err| {
                                                format!("learned correction upload failed: {err}")
                                            })
                                        })
                                    }
                                    Err(err) => {
                                        Err(format!("GPU learned measurement failed: {err}"))
                                    }
                                }
                            } else {
                                Ok(())
                            };
                            match leaf_ready {
                                Err(err) => {
                                    if gpu_leaf_measured {
                                        let _ = g.leaf_measure_end_on_gpu(&mut s);
                                    } else {
                                        s.leaf_measure_end();
                                    }
                                    gpu_err = Some(err);
                                }
                                Ok(()) => {
                                    // Accuracy uses device buffers only. Readers may keep
                                    // using the previous host snapshot while it is measured.
                                    drop(s);
                                    let measured = g.gaps_and_evs();
                                    s = lock_unpoisoned(&solver);
                                    // back to the corrections the solve iterates on
                                    let restored = if gpu_leaf_measured {
                                        g.leaf_measure_end_on_gpu(&mut s).map_err(|err| {
                                            format!("GPU learned restore failed: {err}")
                                        })
                                    } else {
                                        s.leaf_measure_end();
                                        g.upload_leaf_corr(&s).map_err(|err| {
                                            format!("learned correction upload failed: {err}")
                                        })
                                    };
                                    match measured.and_then(|ge| restored.map(|()| ge)) {
                                        Ok(ge) => {
                                            // keep browse/export in sync with the device
                                            // (skip if already synced at this iteration by a
                                            // Leafnet refresh or measurement sync above)
                                            if gpu_synced_iter == Some(gpu_iteration) {
                                                match g.sync_leaf_corr_to_cpu(&mut s) {
                                                    Ok(()) => ge_gpu = Some(ge),
                                                    Err(err) => {
                                                        gpu_err = Some(format!(
                                                            "checkpoint leaf sync failed: {err}"
                                                        ))
                                                    }
                                                }
                                            } else {
                                                match pf_publish_gpu_snapshot(
                                                    &mut s,
                                                    &status,
                                                    gpu_iteration,
                                                    |s| {
                                                        g.sync_to_cpu(s)?;
                                                        g.sync_leaf_corr_to_cpu(s)
                                                    },
                                                ) {
                                                    Ok(()) => {
                                                        gpu_synced_iter = Some(gpu_iteration);
                                                        ge_gpu = Some(ge);
                                                    }
                                                    Err(err) => {
                                                        gpu_err = Some(format!(
                                                            "checkpoint sync failed: {err}"
                                                        ))
                                                    }
                                                }
                                            }
                                        }
                                        Err(err) => gpu_err = Some(err),
                                    }
                                }
                            }
                        }
                        if let Some(err) = gpu_err {
                            println!("preflop gpu checkpoint failed ({err}); on CPU");
                            if let Some(mut g) = gpu.take() {
                                if let Err(e2) =
                                    pf_publish_gpu_snapshot(&mut s, &status, gpu_iteration, |s| {
                                        g.sync_to_cpu(s)?;
                                        if g.sync_leaf_corr_to_cpu(s).is_err() {
                                            s.leaf_mark_moved();
                                        }
                                        Ok(())
                                    })
                                {
                                    println!(
                                        "preflop gpu sync after failure also failed ({e2}); \
                                     CPU resumes from the last checkpoint"
                                    );
                                }
                            }
                            s.leaf_refresh_every(REFRESH_EVERY);
                            let mut st = lock_unpoisoned(&status);
                            st.gpu = false;
                            st.run.new_pace(start_round);
                            st.gpu_note = format!("GPU failed: {err} — continuing on CPU");
                            drop(st);
                            pf_measured_gaps(&mut s)
                        } else {
                            match ge_gpu {
                                Some(ge) => ge,
                                None => pf_measured_gaps(&mut s),
                            }
                        }
                    };
                    #[cfg(not(feature = "card"))]
                    let (gaps, evs) = pf_measured_gaps(&mut s);
                    // the trust dial's readout (hero mode with a dial), measured
                    // on the same snapshot as the gaps
                    #[cfg(feature = "card")]
                    let trust_readout = match gpu.as_mut() {
                        Some(g) => g.trust_readout().and_then(|r| {
                            r.map_err(|err| println!("preflop gpu trust readout failed ({err})"))
                                .ok()
                        }),
                        None => s.trust_readout().ok(),
                    };
                    #[cfg(not(feature = "card"))]
                    let trust_readout = s.trust_readout().ok();
                    // Convergence is measured on the seats still LEARNING: a
                    // frozen or fully-ruled seat's gap is its bleed against its
                    // pinned strategy and never converges, so summing it made
                    // the target unreachable in table/hero mode (every such solve
                    // ran to max iterations) and turned the "BR gap" readout into
                    // a bleed total.
                    let live = s.live_seats();
                    // Failed GPU transfers can leave an older host snapshot for
                    // CPU evaluation; label the generation actually measured.
                    let iteration = s.iteration;
                    // Update the snapshot tag while holding the same solver lock as
                    // its arenas. Node/export cannot observe mixed generations.
                    lock_unpoisoned(&status).published_iteration = s.iteration;
                    if abandon.load(Ordering::Relaxed) {
                        // the accuracy pass was cut short — its numbers are
                        // partial; the loop head ends the solve without them
                        stop.store(true, Ordering::Relaxed);
                        continue;
                    }
                    // a STOP that came during the check: this was the last one
                    let stopping = stopping || stop.load(Ordering::Relaxed);
                    let total: f64 = gaps
                        .iter()
                        .zip(&live)
                        .filter(|(_, l)| **l)
                        .map(|(g, _)| g)
                        .sum();
                    // More sample deals as the gap falls, or when it no longer does.
                    sample_steps.measured(iteration, total);
                    s.learn_on((!learns_on_all).then_some(&sample_steps));
                    #[cfg(feature = "card")]
                    if let Some(g) = gpu.as_mut() {
                        let want = sample_steps.samples();
                        if g.can_rotate() && g.learning_samples() != want {
                            match g.set_learning_samples(want) {
                                Ok(()) => println!(
                                    "preflop learning on {} of 1024 multiway samples a pass from round {iteration} (gap {total:.5})",
                                    g.learning_samples()
                                ),
                                Err(err) => println!("preflop gpu: changing the sample share failed ({err})"),
                            }
                        }
                        copies.fresh();
                    }
                    // (a STOP here leaves the question to the next solve)
                    if weigh_locks && !stopping {
                        weigh_locks = false;
                        if let Some(keep) = pf_restart_for_locks(&mut s, total, req.target_gap) {
                            start_round = s.iteration;
                            plan.restart(start_round);
                            sample_steps.restart();
                            lock_unpoisoned(&status).invalidate_accuracy(start_round);
                            #[cfg(feature = "card")]
                            if let Some(g) = gpu.as_mut() {
                                gpu_iteration = start_round;
                                // the check left host and card with the same averages
                                gpu_synced_iter = Some(gpu_iteration);
                                if let Err(err) = g.scale_averages(keep) {
                                    println!("preflop gpu: restart after the locks failed ({err}); continuing on CPU");
                                    gpu = None;
                                    s.leaf_refresh_every(REFRESH_EVERY);
                                    let mut st = lock_unpoisoned(&status);
                                    st.gpu = false;
                                    st.gpu_note = format!("GPU failed: {err} — continuing on CPU");
                                }
                            }
                            #[cfg(not(feature = "card"))]
                            let _ = keep;
                        }
                        continue;
                    }
                    plan.measured(start_round + done, total);
                    let mut st = lock_unpoisoned(&status);
                    st.iteration = iteration;
                    st.phase = "iterating".into();
                    st.accuracy_iteration = Some(iteration);
                    #[cfg(feature = "card")]
                    let (learns, on_card) = match &gpu {
                        Some(g) => (g.can_rotate(), true),
                        None => (on_a_share, false),
                    };
                    #[cfg(not(feature = "card"))]
                    let (learns, on_card) = (on_a_share, false);
                    if learns {
                        st.run.learns_on(&sample_steps, on_card);
                        st.sample_steps = Some(sample_steps.clone());
                    }
                    st.checks
                        .push((iteration, total, std::time::Instant::now()));
                    st.preview_note.clear();
                    st.gaps = gaps;
                    st.gap_total = total;
                    st.evs = evs;
                    st.trust_readout = trust_readout;
                    if total < req.target_gap || done >= max || stopping {
                        let (reason, end) = if stopping && done == 0 && st.locks.locks_moved {
                            s.defer_lock_check();
                            ("stopped", PfEnd::Stopped)
                        } else if total < req.target_gap {
                            ("target_reached", PfEnd::Done)
                        } else if done >= max {
                            ("iteration_limit", PfEnd::Done)
                        } else {
                            ("stopped", PfEnd::Stopped)
                        };
                        drop(st);
                        // learned realization: the finished game is priced as it
                        // was just measured, and as a reload will price it
                        #[cfg(feature = "card")]
                        if let Some(g) = gpu.as_mut() {
                            let _ = g.leaf_settle_on_gpu(&mut s, gpu_iteration);
                        }
                        s.leaf_settle(false);
                        pf_finish_preflop(&mut s, &status, reason, end, None);
                        return;
                    }
                }
            }
        }));
        if let Err(p) = result {
            let msg = panic_msg(p.as_ref());
            eprintln!("preflop solve worker panicked: {msg}");
            // un-poison the solver mutex so browse/save handlers keep
            // working instead of panicking on a poisoned lock
            solver.clear_poison();
            let mut s = lock_unpoisoned(&solver);
            pf_finish_preflop(
                &mut s,
                &status,
                "error",
                PfEnd::Interrupted,
                Some(format!("solve crashed: {msg}")),
            );
        }
    });
    session.worker = Some(handle);
    Ok(())
}

async fn pf_stop(
    State(state): State<Arc<AppState>>,
    Query(guard): Query<PfExpected>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // Check and signal the same run under the locks used by pf_solve_start.
    let session = lock_unpoisoned(&state.preflop);
    let game = session
        .as_ref()
        .ok_or_else(|| bad_request("no preflop game built yet"))?;
    let st = lock_unpoisoned(&game.status);
    st.check_edit(guard.expected.as_deref())?;
    game.stop.store(true, Ordering::Relaxed);
    Ok(Json(serde_json::json!({"ok": true})))
}

async fn pf_status(State(state): State<Arc<AppState>>) -> Json<PreflopStatus> {
    let mut st = lock_unpoisoned(&state.preflop)
        .as_ref()
        .map(|s| {
            let mut st = lock_unpoisoned(&s.status).clone();
            st.stopping = st.state == "running" && s.stop.load(Ordering::Relaxed);
            if st.state == "running" {
                st.left_secs = (st.run).left(st.iteration, st.round_at, st.checks.iter().copied());
            }
            st
        })
        .unwrap_or_default();
    // a running solve keeps the plan it started with: the card is its own now
    if st.state != "running" {
        st.plan = st.size.map(|size| size.plan());
    }
    st.saved = st.save_name();
    Json(st)
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PfPathRequest {
    path: Vec<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PfActionEvsRequest {
    path: Vec<usize>,
    #[serde(default = "default_true")]
    hands: bool,
    /// Break off when another request or a solve waits for the game: the reply
    /// is then null, and the chart asks again later.
    #[serde(default)]
    give_way: bool,
}

// ---- player profiles ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PfSeatModel {
    #[serde(default)]
    frozen: bool,
    #[serde(default)]
    profile: Option<solver::preflop::SeatProfile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PfTableRequest {
    expected: Option<String>,
    seats: Vec<PfSeatModel>,
    /// Keep the learned strategy sums (evaluate a strategy solved against
    /// one table against another). Default false: a changed table resets.
    #[serde(default)]
    keep_learned: bool,
}

/// Best-response gaps and EVs (bb/hand) of the current average strategies,
/// without iterating: pair with `keep_learned` table swaps to evaluate a
/// solved strategy against other opponents.
async fn pf_evaluate(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (solver, _, status) = pf_session(&state)?;
    let out = tokio::task::spawn_blocking(move || {
        let mut s = pf_solver_lock(&solver);
        pf_reject_if_running(&status)?;
        // learned realization: the table's rules may have changed since the
        // flop corrections were computed, so price the strategies as they are now
        s.leaf_settle(true);
        let (gaps, evs) = s.gaps_and_evs();
        Ok::<serde_json::Value, ApiError>(
            serde_json::json!({ "iteration": s.iteration, "gaps": gaps, "evs": evs }),
        )
    })
    .await
    .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(out))
}

async fn pf_table(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PfTableRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let write = PfWrite::begin(&state, req.expected.as_deref())?;
    let out = tokio::task::spawn_blocking(move || {
        let mut s = write.solver()?;
        let frozen = req.seats.iter().map(|x| x.frozen).collect();
        let profiles = req.seats.into_iter().map(|x| x.profile).collect();
        if req.keep_learned {
            s.set_table_keep(frozen, profiles).map_err(bad_request)?;
        } else {
            s.set_table(frozen, profiles).map_err(bad_request)?;
        }
        // mirror engine truth (set_table clears hero and may reset learning)
        let mut st = lock_unpoisoned(&write.status);
        st.hero = s.hero;
        st.frozen = s.seat_frozen.clone();
        st.invalidate_accuracy(s.iteration);
        st.locks.revision += 1;
        st.mirror_trust(&s);
        Ok::<_, ApiError>(serde_json::json!({
            "ok": true, "overrides": s.has_overrides(), "hero": s.hero, "lock_state": st.locks,
        }))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(out))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PfGenerateRequest {
    seat: usize,
    stats: solver::preflop::HudStats,
    #[serde(default)]
    name: String,
    #[serde(default = "default_adaptive_from")]
    adaptive_from: Option<f64>,
}

fn default_adaptive_from() -> Option<f64> {
    Some(0.25)
}

/// Pure model inspection. It does not acquire or replace either live solver.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PfContextualPreviewRequest {
    version: String,
    cfg: solver::preflop::PreflopConfig,
    seat: usize,
    context: solver::preflop::contextual::ContextualInput,
}

async fn pf_contextual_preview(
    Json(req): Json<PfContextualPreviewRequest>,
) -> Result<Json<solver::preflop::contextual::ContextualPrediction>, ApiError> {
    solver::preflop::contextual::predict(&req.version, &req.cfg, req.seat, &req.context)
        .map(Json)
        .map_err(bad_request)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PfModelEvidenceRequest {
    cfg: solver::preflop::PreflopConfig,
    seat: usize,
    profile: solver::preflop::SeatProfile,
    bucket: u8,
    #[serde(default)]
    cold: bool,
    #[serde(default)]
    vs_4bet: bool,
    #[serde(default)]
    limp_context: Option<solver::preflop::evidence::LimpEvidenceContext>,
    #[serde(default)]
    context: Option<solver::preflop::contextual::ContextualInput>,
}

/// Pure provenance inspection; no AppState or live solver lock is involved.
/// Leaf nets realization "leafnet" can use: the shipped nets (v2, the
/// default of a new game, and v1) and every net the leaf-net harness kept
/// (see solver::preflop::leafnet_catalog).
async fn pf_leafnets() -> Result<Json<serde_json::Value>, ApiError> {
    tokio::task::spawn_blocking(solver::preflop::leafnet_catalog::list)
        .await
        .map(Json)
        .map_err(|e| bad_request(e.to_string()))
}

async fn pf_capabilities() -> Json<serde_json::Value> {
    Json(
        serde_json::json!({"raise_multiples":true,"model_evidence_sizing":true,"early_preview_v1":true,"fresh_build_multiway_models":["coupled_deck_v1","three_way_table_v1"]}),
    )
}

async fn pf_model_evidence(
    Json(req): Json<PfModelEvidenceRequest>,
) -> Result<Json<solver::preflop::evidence::ModelEvidence>, ApiError> {
    let context = solver::preflop::evidence::EvidenceContext {
        bucket: req.bucket,
        cold: req.cold,
        vs_4bet: req.vs_4bet,
        limp_context: req.limp_context,
        context: req.context,
    };
    solver::preflop::evidence::profile_evidence(&req.cfg, req.seat, &req.profile, &context)
        .map(Json)
        .map_err(bad_request)
}

async fn pf_generate(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PfGenerateRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (solver, _, _) = pf_session(&state)?;
    let out = tokio::task::spawn_blocking(move || {
        let s = pf_solver_lock(&solver);
        let name = if req.name.is_empty() {
            "custom"
        } else {
            &req.name
        };
        let (mut profile, implied) = s.generate_profile(req.seat, &req.stats, name)?;
        if req
            .adaptive_from
            .is_some_and(|f| !f.is_finite() || f <= 0.0 || f > 1.0)
        {
            return Err("adaptive_from must be a stack fraction in (0, 1]".to_string());
        }
        profile
            .response
            .get_or_insert_with(Default::default)
            .adaptive_from = req.adaptive_from;
        let mut implied = serde_json::to_value(implied).map_err(|e| e.to_string())?;
        implied["model_evidence"] = serde_json::to_value(
            solver::preflop::evidence::generated_evidence(&s.cfg, req.seat, &profile),
        )
        .map_err(|e| e.to_string())?;
        Ok((profile, implied))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    Ok(Json(
        serde_json::json!({"profile": out.0, "implied": out.1}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileLocksRequest {
    /// Villain seat in the postflop spot: 0 = OOP, 1 = IP.
    player: usize,
    stats: solver::query::PostflopStats,
    /// Who arrives at the flop with the initiative (last preflop raiser).
    #[serde(default)]
    aggressor: Option<usize>,
    #[serde(default)]
    pot_type: Option<solver::query::PostflopPotType>,
    /// Profile name for the undo history ("Profile locks · IP = Whale").
    #[serde(default)]
    name: Option<String>,
}

/// Compile a postflop stat profile into node locks across the villain's
/// whole tree. Returns {locked, rows: [{label, target, achieved}]}.
async fn profile_locks(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ProfileLocksRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (summary, history) = subgame_api::edit(&state, move |s| {
        let who = if req.player == 0 { "OOP" } else { "IP" };
        let label = match req.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            Some(name) => format!("Profile locks · {who} = {name}"),
            None => format!("Profile locks · {who}"),
        };
        let summary = s.record_lock_edit(|s| {
            Ok((
                s.lock_profile_context(req.player, &req.stats, req.aggressor, req.pot_type)?,
                label,
            ))
        })?;
        Ok::<_, String>((summary, s.lock_history()))
    })
    .await?;
    clear_trust_readout(&state);
    let mut out = serde_json::json!(summary);
    out["history"] = serde_json::json!(history);
    Ok(Json(out))
}

async fn profile_locks_clear(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (n, history) = subgame_api::edit(&state, move |s| {
        let n = s.record_lock_edit(|s| {
            Ok((s.clear_profile_locks(), "Clear profile locks".to_string()))
        })?;
        Ok::<_, String>((n, s.lock_history()))
    })
    .await?;
    clear_trust_readout(&state);
    Ok(Json(serde_json::json!({"cleared": n, "history": history})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustRequest {
    /// Probability (0..=1) that the villain plays his profile; null unsets
    /// the dial (full trust, today's lock-and-re-adapt solve).
    trust: Option<f32>,
}

/// Set the "trust the read" dial. A running solve picks it up at once
/// (a new level restarts the average strategy); otherwise it applies from
/// the next SOLVE. Refused while a trust sweep runs.
async fn set_trust(
    State(state): State<Arc<AppState>>,
    Json(req): Json<TrustRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if lock_unpoisoned(&state.status)
        .trust_sweep
        .as_ref()
        .is_some_and(|w| w.running)
    {
        return Err((
            StatusCode::CONFLICT,
            "a trust sweep is running: stop it first".to_string(),
        ));
    }
    let app = state.clone();
    let (villain, without_locks, emptied) = subgame_api::edit(&state, move |s| {
        // (a new level starts the averages again at once)
        let without_locks = keep_play(&app, s);
        s.set_trust(req.trust)?;
        Ok::<_, String>((s.read_villain(), without_locks, s.iteration == 0))
    })
    .await?;
    let mut st = lock_unpoisoned(&state.status);
    if emptied && !st.busy() {
        // until the next solve there is no play to show: not solved yet
        st.iteration = 0;
        st.exploit_chips = 0.0;
        st.exploit_pct = 0.0;
        st.history.clear();
    }
    st.trust = req.trust;
    st.without_locks = without_locks;
    // the readout describes the old level until the next solve ends, and so
    // does the accuracy of what Browse reads until the next check
    st.trust_readout = None;
    st.shown_pct = None;
    Ok(Json(
        serde_json::json!({"trust": req.trust, "villain": villain}),
    ))
}

/// Locks changed under the readout: it no longer describes the solve, nor
/// does the accuracy of what Browse reads, and the last sweep curve no longer
/// describes the read. (A plain solve keeps the curve: pick a level on it,
/// then RE-SOLVE.)
fn clear_trust_readout(state: &AppState) {
    let mut st = lock_unpoisoned(&state.status);
    st.trust_readout = None;
    st.shown_pct = None;
    if st.trust_sweep.as_ref().is_some_and(|w| !w.running) {
        st.trust_sweep = None;
    }
}

// Each test state owns its saves. Tests that simulate a restart can share
// the directory explicitly, and the last owner cleans it up.
#[cfg(test)]
#[derive(Debug)]
struct PfTestDir(std::path::PathBuf);

#[cfg(test)]
impl PfTestDir {
    fn new() -> Arc<Self> {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("gtopen-pf-{}-{id}", std::process::id()));
            match std::fs::create_dir(&dir) {
                Ok(()) => return Arc::new(Self(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("cannot create test save directory: {e}"),
            }
        }
    }
}

#[cfg(test)]
impl Drop for PfTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl AppState {
    fn pf_games_dir(&self) -> &std::path::Path {
        #[cfg(not(test))]
        {
            std::path::Path::new("saves/preflop")
        }
        #[cfg(test)]
        {
            &self.pf_test_dir.get_or_init(PfTestDir::new).0
        }
    }
}

fn pf_game_path(dir: &std::path::Path, name: &str) -> Result<std::path::PathBuf, String> {
    let clean: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-' || *c == '_')
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return Err("give the save a name".into());
    }
    named_file(dir, clean, "gtop")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PfGameName {
    name: String,
    expected: Option<String>,
}

async fn pf_save_game(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PfGameName>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let write = PfWrite::begin(&state, req.expected.as_deref())?;
    let path = pf_game_path(state.pf_games_dir(), &req.name).map_err(bad_request)?;
    let writing = saves::writing(&path);
    let (iteration, saved) = tokio::task::spawn_blocking(move || {
        let _writing = writing;
        let s = write.solver()?;
        std::fs::create_dir_all(state.pf_games_dir()).map_err(|e| bad_request(e.to_string()))?;
        let measured = lock_unpoisoned(&write.status).measured();
        s.save_measured(path.to_str().unwrap(), measured)
            .map_err(bad_request)?;
        Ok::<_, ApiError>((s.iteration, write.saved(&path)))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(
        serde_json::json!({ "ok": true, "iteration": iteration, "saved": saved }),
    ))
}

async fn pf_load_game(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PfGameName>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // Validate the name and file existence before stopping a running solve so
    // a typo or missing save never kills active work.
    let path = pf_game_path(state.pf_games_dir(), &req.name).map_err(bad_request)?;
    let reading = saves::reading(&path);
    still_there(&path, &req.name)?;
    std::fs::File::open(&path).map_err(|e| bad_request(format!("{}: {e}", path.display())))?;
    // stop AND join a running preflop solve before replacing the session
    pf_stop_and_join(&state, req.expected.as_deref()).await?;
    let loaded = tokio::task::spawn_blocking(move || {
        let _reading = reading;
        // before the file is read: one put in its place meanwhile is another
        // game (which starts at revision 0)
        let save = PfSave::at(&path, 0);
        let (loaded, measured) = solver::preflop::PreflopSolver::load_measured(
            path.to_str().unwrap(),
            preflop_equity(),
        )?;
        let size = PfSize::of(&loaded);
        let locks = loaded.point_locks_view();
        Ok::<_, String>((loaded, measured, size, locks, save))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    let (loaded, measured, size, locks, save) = loaded;
    let seats: Vec<serde_json::Value> = (0..loaded.cfg.positions.len())
        .map(|i| {
            serde_json::json!({
                "frozen": loaded.seat_frozen[i],
                "profile": loaded.seat_profiles[i],
            })
        })
        .collect();
    let mut out = serde_json::json!({
        "config": loaded.cfg,
        "multiway_equity_model": loaded.multiway_equity_model(),
        "icm": loaded.icm_summary(),
        "nodes": loaded.nodes.len(),
        "action_nodes": loaded.nodes.iter().filter(|n| n.kind == 0).count(),
        "arena_mb": loaded.arena_mb(),
        "iteration": loaded.iteration,
        "hero": loaded.hero,
        "table_frozen": loaded.table_frozen(),
        "seats": seats,
        "locks": locks,
        "plan": size.plan(),
    });
    let mut status = PreflopStatus {
        size: Some(size),
        save,
        opened: true,
        state: "stopped".into(),
        iteration: loaded.iteration,
        published_iteration: loaded.iteration,
        hero: loaded.hero,
        frozen: loaded.seat_frozen.clone(),
        realization_note: loaded.realization_note.clone(),
        multiway_equity_model: loaded.multiway_equity_model().into(),
        ..Default::default()
    };
    status.mirror_trust(&loaded);
    if let Some(measured) = measured {
        status.set_measured(measured);
    }
    status.locks.lock_count = locks.len();
    out["lock_state"] = serde_json::json!(status.locks);
    pf_install_session(
        &state,
        PreflopSession {
            solver: Arc::new(Mutex::new(loaded)),
            stop: Arc::new(AtomicBool::new(false)),
            abandon: Arc::new(AtomicBool::new(false)),
            status: Arc::new(Mutex::new(status)),
            worker: None,
        },
        req.expected.as_deref(),
    )
    .await?;
    Ok(Json(out))
}

/// The live preflop session — config, seat models, iteration, hero/frozen
/// and solve state — in the shape `/api/preflop/load` returns, so a
/// reloaded lab tab can adopt the running (or solved) game instead of
/// showing an empty lab whose next BUILD/SOLVE would silently kill it.
/// `saved` names the save that holds this very game, as in the status.
async fn pf_session_info(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (solver, _, status) = pf_session(&state)?;
    let out = tokio::task::spawn_blocking(move || {
        let s = pf_solver_lock(&solver);
        let st = lock_unpoisoned(&status).clone();
        let seats: Vec<serde_json::Value> = (0..s.n)
            .map(|i| {
                serde_json::json!({
                    "frozen": s.seat_frozen[i],
                    "profile": s.seat_profiles[i],
                })
            })
            .collect();
        serde_json::json!({
            "config": s.cfg,
            "nodes": s.nodes.len(),
            "action_nodes": s.nodes.iter().filter(|n| n.kind == 0).count(),
            "arena_mb": s.arena_mb(),
            "plan": st.size.map(|size| size.plan()),
            "iteration": s.iteration,
            "publication": st.publication(),
            "seats": seats,
            "locks": s.point_locks_view(),
            "locks_mark": s.point_locks_mark(),
            "lock_state": st.locks,
            "hero": s.hero,
            "table_frozen": s.table_frozen(),
            "frozen": s.seat_frozen,
            "realization_note": s.realization_note,
            "multiway_equity_model": s.multiway_equity_model(),
            "icm": s.icm_summary(),
            "state": st.state,
            "saved": st.save_name(),
        })
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(out))
}

// ---------------------------------------------------------------------------
// Flop reports: solve one spot config across a canonical flop subset in a
// background thread, extracting per-flop aggregates (and optionally locking
// a villain to his postflop profile before measuring).
// ---------------------------------------------------------------------------

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportVillain {
    /// 0 = OOP, 1 = IP.
    player: usize,
    name: String,
    stats: solver::query::PostflopStats,
    #[serde(default)]
    aggressor: Option<usize>,
    #[serde(default)]
    pot_type: Option<solver::query::PostflopPotType>,
    /// "Trust the read" for the hero's re-adapt: the chance (0..=1) that
    /// the villain plays this profile. Unset = full trust (max exploit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trust: Option<f32>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportRequest {
    name: String,
    /// The two-player spot; left out when `three` is there.
    #[serde(default = "no_spot")]
    spot: SpotRequest,
    /// A three-player spot: a report of its own kind (three_reports.rs),
    /// without size sweep, player model or WHY.
    #[serde(default)]
    three: Option<multiway_api::MwSpotRequest>,
    #[serde(default = "report_dflt_flops")]
    flops: usize,
    /// Explicit boards (weight 1 each) instead of the canonical flop subset,
    /// e.g. Browse's "find best size" on its one board.
    #[serde(default)]
    boards: Option<Vec<String>>,
    #[serde(default = "report_dflt_iters")]
    max_iterations: u32,
    #[serde(default = "report_dflt_target")]
    target: f64,
    #[serde(default)]
    villain: Option<ReportVillain>,
    /// Size sweep: solve one single-size tree per candidate size of one
    /// player's first bet and keep the best (see sweep.rs).
    #[serde(default)]
    sweep: Option<sweep::SweepSpec>,
    /// Set on the per-size variant reports a sweep writes.
    #[serde(skip)]
    sweep_parent: Option<String>,
    /// Also work out why each kind of hand bets (Browse's WHY) at each
    /// player's first bet on every board, for the report's Why view. Costs
    /// run time; not with a size sweep or a "trust the read" below 100%.
    #[serde(default)]
    why: bool,
}
/// Stands in for the two-player spot a request leaves out; `report_check_spot`
/// refuses it unless there is a three-player one.
fn no_spot() -> SpotRequest {
    SpotRequest {
        board: String::new(),
        range_oop: String::new(),
        range_ip: String::new(),
        starting_pot: 0.0,
        effective_stack: 0.0,
        rake_pct: 0.0,
        rake_cap: 0.0,
        allin_threshold: default_allin_threshold(),
        add_allin: false,
        max_raises: default_max_raises(),
        oop: Vec::new(),
        ip: Vec::new(),
        icm: None,
        side_gains: None,
        seven_deuce: None,
        positions: None,
    }
}
fn report_dflt_flops() -> usize {
    95
}
fn report_dflt_iters() -> u32 {
    600
}
fn report_dflt_target() -> f64 {
    0.35
}

/// Per-board line summaries live beside the report JSON: `<name>.lines/<board>.json`.
fn report_lines_dir(name: &str) -> Result<std::path::PathBuf, String> {
    let json = report_path(name)?;
    Ok(json.with_extension("lines"))
}

fn report_path(name: &str) -> Result<std::path::PathBuf, String> {
    let clean: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-' || *c == '_')
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return Err("give the report a name".into());
    }
    named_file("saves/reports", clean, "json")
}

/// Whether two names are kept in one file. Windows and macOS take names that
/// differ in upper and lower case only for the same one, so they are the same
/// everywhere (the page's `fileKey`).
fn same_report(a: &str, b: &str) -> bool {
    let file = |name: &str| report_path(name).map(|p| p.to_string_lossy().to_lowercase());
    matches!((file(a), file(b)), (Ok(a), Ok(b)) if a == b)
}

/// A report's file as it was written; `None` when there is none to read.
fn kept_report(path: &std::path::Path) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Deletes the per-size reports of the size sweep kept at `path`, if it is
/// one: they go with it, and when another report takes its place.
fn delete_variants(path: &std::path::Path) {
    let Some(v) = kept_report(path).filter(|v| v["kind"] == "sweep") else {
        return;
    };
    for name in sweep::variant_names(&v) {
        if let (Ok(p), Ok(dir)) = (report_path(&name), report_lines_dir(&name)) {
            // (one the user has written over with a report of its own stays)
            if kept_report(&p).is_some_and(|r| r["sweep_parent"] != v["name"]) {
                continue;
            }
            let _ = std::fs::remove_dir_all(dir);
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Per-player EV/EQ aggregates (weighted by reach x valid, the convention
/// used everywhere else — per-hand EVs are normalized by the card-removal-
/// adjusted opponent mass, so only the pair mass aggregates them back to a
/// true range EV) + reach-weighted action
/// frequencies at a node.
fn report_node_stats(
    view: &solver::query::NodeView,
    chip_ev: bool,
) -> (Vec<serde_json::Value>, Option<serde_json::Value>) {
    let mut players = Vec::new();
    for player in &view.players {
        let (mut wev, mut weq, mut wt) = (0f64, 0f64, 0f64);
        for h in &player.hands {
            if let (Some(eq), Some(ev)) = (h.eq, h.ev) {
                let w = h.reach as f64 * h.valid as f64;
                wev += ev as f64 * w;
                weq += eq as f64 * w;
                wt += w;
            }
        }
        let (ev, eq) = if wt > 1e-12 {
            (wev / wt, weq / wt)
        } else {
            (0.0, 0.0)
        };
        let eqr = chip_ev.then(|| if eq > 0.02 { ev / (view.pot * eq) } else { 0.0 });
        players.push(serde_json::json!({"ev": ev, "eq": eq, "eqr": eqr}));
    }
    let strat = view.player.map(|actor| {
        let actor = actor as usize;
        let na = view.actions.len();
        let (mut sums, mut total) = (vec![0f64; na], 0f64);
        for h in &view.players[actor].hands {
            if let Some(st) = &h.strategy {
                total += h.reach as f64;
                for a in 0..na {
                    sums[a] += st[a] as f64 * h.reach as f64;
                }
            }
        }
        let freqs: Vec<f64> = sums
            .iter()
            .map(|s| if total > 1e-12 { s / total } else { 0.0 })
            .collect();
        serde_json::json!({
            "actor": actor,
            "actions": view.actions.iter().map(|a| a.label.clone()).collect::<Vec<_>>(),
            "kinds": view.actions.iter().map(|a| a.kind.clone()).collect::<Vec<_>>(),
            "freqs": freqs,
        })
    });
    (players, strat)
}

async fn report_run(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ReportRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let flops = report_check(&req)?;
    tokio::task::spawn_blocking(move || report_launch(state, req, flops))
        .await
        .map_err(|e| bad_request(e.to_string()))?
}

/// Everything a report request must pass before it may run or wait in the
/// queue; returns the boards it covers.
fn report_check(req: &ReportRequest) -> Result<Vec<(String, u32)>, ApiError> {
    report_path(&req.name).map_err(bad_request)?;
    report_check_spot(req)?;
    let flops = report_boards(req).map_err(bad_request)?;
    if let Some(spec) = &req.sweep {
        sweep::validate(spec, req).map_err(bad_request)?;
    }
    Ok(flops)
}

/// The spot and villain half of `report_check` (no name needed: the time
/// estimate uses it for a form that has no name yet).
fn report_check_spot(req: &ReportRequest) -> Result<(), ApiError> {
    // validate the config once before going background — the sizing strings
    // AND the parts the tree builder used to discover only inside the worker
    // (ranges, pot/stack, villain seat): by then the claim write below had
    // replaced a same-named finished report with an empty partial, and the
    // reason was never persisted
    if let Some(three) = &req.three {
        if req.sweep.is_some() || req.villain.is_some() || req.why {
            return Err(bad_request(
                "best size, player models and WHY are for two players only for now",
            ));
        }
        return multiway_api::check_report_spot(three).map_err(bad_request);
    }
    let mut probe = req.spot.clone();
    if probe.range_oop.is_empty() && probe.range_ip.is_empty() && probe.oop.is_empty() {
        return Err(bad_request("the spot is missing"));
    }
    probe.board = "AhKs2d".into();
    probe.to_spot_config().map_err(bad_request)?;
    for (who, text) in [("OOP", &req.spot.range_oop), ("IP", &req.spot.range_ip)] {
        let r = Range::parse(text).map_err(|e| bad_request(format!("{who} range: {e}")))?;
        if r.weights.iter().all(|w| *w <= 0.0) {
            return Err(bad_request(format!("{who} range is empty")));
        }
    }
    let (pot, stack) = (req.spot.starting_pot, req.spot.effective_stack);
    if !(pot.is_finite() && pot > 0.0 && stack.is_finite() && stack > 0.0) {
        return Err(bad_request(
            "pot and stacks must be positive finite numbers",
        ));
    }
    if let Some(v) = &req.villain {
        if v.player > 1 {
            return Err(bad_request("villain must be 0 (OOP) or 1 (IP)"));
        }
        if v.aggressor.is_some_and(|p| p > 1) {
            return Err(bad_request("aggressor must be 0 (OOP) or 1 (IP)"));
        }
        if let Some(t) = v
            .trust
            .filter(|t| !t.is_finite() || !(0.0..=1.0).contains(t))
        {
            return Err(bad_request(format!(
                "trust must be between 0 and 1, got {t}"
            )));
        }
        if let Some(data) = &v.stats.contextual_betting {
            data.validate().map_err(bad_request)?;
        }
    }
    Ok(())
}

/// Start a checked report now: 409 when another one is running.
fn report_launch(
    state: Arc<AppState>,
    req: ReportRequest,
    flops: Vec<(String, u32)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = report_path(&req.name).map_err(bad_request)?;
    std::fs::create_dir_all("saves/reports").map_err(|e| bad_request(e.to_string()))?;
    if req.sweep.is_some() {
        return sweep::start(state, req, path, flops);
    }
    let lines_dir = report_lines_dir(&req.name).map_err(bad_request)?;
    claim_report(&state, &req.name, flops.len())?;
    // a re-run must not inherit boards from an older run of the same name,
    // nor the per-size reports of a size sweep it is written over
    delete_variants(&path);
    let _ = std::fs::remove_dir_all(&lines_dir);
    if let Err(e) = std::fs::create_dir_all(&lines_dir) {
        {
            let mut r = lock_unpoisoned(&state.report);
            r.running = false;
            r.variants.clear();
        }
        report_queue::start_next(&state);
        return Err(bad_request(e.to_string()));
    }
    let app = state.clone();
    std::thread::spawn(move || {
        let t0 = std::time::Instant::now();
        // Unwind guard: running=false was set only at the loop's normal end,
        // so an uncaught panic anywhere in the worker (a solver bug, a bad
        // save, an fs surprise) left running=true forever and every later
        // /api/reports/run returned 409 until a server restart. The panic is
        // recorded as the report error instead.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut rows: Vec<serde_json::Value> = Vec::new();
            let mut err = String::new();
            let mut stopped = false;
            // Claim the report file up front (empty partial): the first periodic
            // write below overwrites a same-named file anyway, and the panic
            // path outside may only annotate a file that belongs to THIS run.
            let _ = write_report(&path, &req, &rows, false);
            // The same node budget + arena gate the BUILD TREE path applies:
            // reports.js sends the SETUP fields straight here without building,
            // so an oversized sizing config must abort cheaply mid-build instead
            // of OOMing the server once per flop. The config is identical for
            // every flop (only the board changes), so a refused first flop fails
            // the whole report fast through the existing error break, before any
            // solving starts. The cap is snapshotted once so every flop is judged
            // against the same budget; no old-arena credit — the report never
            // drops the browse session, whose memory this cap leaves out.
            let storage = storage_policy();
            let cap_mb = mem_cap_beside_mb();
            let mut solved_flops: Vec<String> = Vec::new();
            // While the card solves one flop, the next is set up and the last
            // is read out (pipeline.rs). Without a card the solve itself uses
            // every core, so the flops go one after the other.
            let (room, card) = (pipeline::Room::default(), pipeline::Card::new());
            let overlap = card.budget_mb().is_some();
            #[cfg(feature = "card")]
            let _keep = overlap.then(solver::gpu::KeepStaging::new);
            let job = BoardJob {
                stop: &app.report_stop,
                spot: &req.spot,
                villain: req.villain.as_ref(),
                max_iterations: req.max_iterations,
                target: req.target,
                storage,
                cap_mb,
                lines_dir: Some(&lines_dir),
                why: req.why,
                share: Some(&app.share),
                batch: overlap.then_some((&room, &card)),
            };
            let mut since = std::time::Instant::now();
            pipeline::run(
                flops.len(),
                overlap,
                |i| {
                    let board = &flops[i].0;
                    match &req.three {
                        Some(spot) => three_reports::set_up(&job, spot, board)
                            .map(|ready| AnyReady::Three(Box::new(ready))),
                        None => board_set_up(&job, board, None)
                            .map(|ready| AnyReady::Two(Box::new(ready))),
                    }
                },
                |i, ready| {
                    {
                        let mut r = lock_unpoisoned(&app.report);
                        r.board = flops[i].0.clone();
                        r.seconds = t0.elapsed().as_secs_f64();
                    }
                    card.alone(|| match ready {
                        AnyReady::Two(ready) => board_play(&job, *ready, None).map(AnyPlayed::Two),
                        AnyReady::Three(ready) => {
                            three_reports::play(&job, *ready).map(AnyPlayed::Three)
                        }
                    })
                },
                |i, played| match played {
                    AnyPlayed::Two(played) => board_read(&job, &flops[i].0, played, None),
                    AnyPlayed::Three(played) => three_reports::read(&job, &flops[i].0, played),
                },
                |i, solved| {
                    let (board, weight) = &flops[i];
                    let b = match solved {
                        Ok(b) => b,
                        Err(e) => {
                            match e {
                                BoardErr::Stopped => stopped = true,
                                BoardErr::Failed(e) => err = e,
                            }
                            // the flop after this one may be on the card
                            app.report_stop.store(true, Ordering::Relaxed);
                            return false;
                        }
                    };
                    // the flop's share of the report's time: less than the
                    // time spent on it, which its neighbours overlap
                    let mut row = b.row(board, *weight);
                    row["wall_seconds"] = serde_json::json!(since.elapsed().as_secs_f64());
                    since = std::time::Instant::now();
                    rows.push(row);
                    solved_flops.push(board.clone());
                    {
                        let mut r = lock_unpoisoned(&app.report);
                        r.done = rows.len();
                        r.seconds = t0.elapsed().as_secs_f64();
                    }
                    // a report that was open in the tab must not serve stale boards
                    lock_unpoisoned(&app.report_cache).clear();
                    // a three-player flop can take minutes: keep each one
                    let keep_every = if req.three.is_some() { 1 } else { 8 };
                    if rows.len().is_multiple_of(keep_every) {
                        let _ = write_report(&path, &req, &rows, false);
                    }
                    true
                },
            );
            // SHARE SOLVES may give the flops this report solved to the pool
            if req.three.is_none() {
                share::offer(&app.share, &req.spot, &solved_flops, "report");
            }
            let done = rows.len();
            // a user STOP is not an error, but the report is NOT complete: the
            // library must show it as PARTIAL, not pass it off as a full study
            if let Err(e) = write_report(&path, &req, &rows, err.is_empty() && !stopped) {
                if err.is_empty() {
                    err = e;
                }
            }
            // the file must say WHY it is partial once the transient status is
            // gone (only the panic path used to stamp an error)
            if !err.is_empty() {
                mark_report_failed(&path, &err);
            }
            (done, err)
        }));
        let mut r = lock_unpoisoned(&app.report);
        r.running = false;
        r.variants.clear();
        r.seconds = t0.elapsed().as_secs_f64();
        match outcome {
            Ok((done, err)) => {
                r.done = done;
                r.error = err;
                drop(r); // the next report in the queue takes this lock
            }
            Err(p) => {
                // r.done keeps the last flop index the loop published
                let msg = format!("report crashed: {}", panic_msg(p.as_ref()));
                eprintln!("report worker panicked: {}", panic_msg(p.as_ref()));
                r.error = msg.clone();
                drop(r); // no file IO under the status lock
                mark_report_failed(&path, &msg);
            }
        }
        report_queue::start_next(&app);
    });
    Ok(Json(serde_json::json!({"ok": true})))
}

/// The boards a report runs over: the explicit `boards` (weight 1, checked
/// and deduplicated) or the canonical flop subset.
fn report_boards(req: &ReportRequest) -> Result<Vec<(String, u32)>, String> {
    let Some(boards) = &req.boards else {
        return Ok(solver::cards::canonical_flops_subset(req.flops));
    };
    let mut out: Vec<(String, u32)> = Vec::new();
    for b in boards {
        let b = b.trim().to_string();
        let cards = solver::cards::parse_cards(&b).map_err(|e| format!("board {b:?}: {e}"))?;
        if !(3..=5).contains(&cards.len()) {
            return Err(format!("board {b:?} must have 3 to 5 cards"));
        }
        for (i, c) in cards.iter().enumerate() {
            if cards[..i].contains(c) {
                return Err(format!("board {b:?} repeats a card"));
            }
        }
        if !out.iter().any(|(x, _)| *x == b) {
            out.push((b, 1));
        }
    }
    if out.is_empty() {
        return Err("give at least one board".into());
    }
    if out.len() > 2000 {
        return Err("at most 2000 boards".into());
    }
    Ok(out)
}

/// Mark a report as running (check-and-set in ONE lock scope: two racing
/// POSTs can't both pass the running check and spawn two workers over the
/// same status/file).
fn claim_report(state: &AppState, name: &str, total: usize) -> Result<(), ApiError> {
    claim_report_with_variants(state, name, total, Vec::new())
}

fn claim_report_with_variants(
    state: &AppState,
    name: &str,
    total: usize,
    variants: Vec<String>,
) -> Result<(), ApiError> {
    let mut r = lock_unpoisoned(&state.report);
    if r.running {
        return Err((StatusCode::CONFLICT, "a report is already running".into()));
    }
    // My Hands solves flops the same way and takes this lock before it
    // starts, so the two never run side by side
    if state.hands.running() {
        return Err((
            StatusCode::CONFLICT,
            "My Hands is checking hands; a report can start when it ends".into(),
        ));
    }
    state.report_stop.store(false, Ordering::Relaxed);
    *r = ReportStatus {
        running: true,
        name: name.to_string(),
        total,
        variants,
        ..Default::default()
    };
    drop(r);
    share::make_way(state);
    Ok(())
}

/// Why a board's solve ended without a result.
enum BoardErr {
    /// STOP arrived mid-solve: the board is unconverged and is discarded.
    Stopped,
    Failed(String),
}

/// One solved board of a report: everything its row and a size sweep need.
struct BoardSolve {
    iterations: u32,
    /// Exploitability of the (first, unlocked) solve, % pot.
    exploit_pct: f64,
    /// Exploitability after the hero re-adapted to a locked villain.
    adapt_exploit_pct: Option<f64>,
    engine: &'static str,
    seconds: f64,
    lines_seconds: f64,
    n_lines: usize,
    /// Time the WHY part took (0 when it was not asked for).
    why_seconds: f64,
    players: Vec<serde_json::Value>,
    root: Option<serde_json::Value>,
    vs_check: serde_json::Value,
    villain_lock: serde_json::Value,
}

impl BoardSolve {
    fn row(&self, board: &str, weight: u32) -> serde_json::Value {
        serde_json::json!({
            "board": board, "weight": weight, "iterations": self.iterations,
            "exploit_pct": self.exploit_pct, "seconds": self.seconds, "engine": self.engine,
            "lines_seconds": self.lines_seconds, "n_lines": self.n_lines,
            "why_seconds": self.why_seconds,
            "players": self.players, "root": self.root, "vs_check": self.vs_check,
            "villain_lock": self.villain_lock,
        })
    }
}

/// What the boards of a report have in common.
struct BoardJob<'a> {
    stop: &'a AtomicBool,
    spot: &'a SpotRequest,
    villain: Option<&'a ReportVillain>,
    max_iterations: u32,
    target: f64,
    storage: StoragePolicy,
    cap_mb: f64,
    lines_dir: Option<&'a std::path::Path>,
    why: bool,
    share: Option<&'a share::ShareState>,
    /// The other boards of an overlapped report (see pipeline.rs): their
    /// memory and the card they share. `None`: one board at a time.
    batch: Option<(&'a pipeline::Room, &'a pipeline::Card)>,
}

/// A board ready to be solved.
struct BoardReady<'a> {
    // before `_room`: the memory is free before the claim on it is
    solver: Solver,
    arena_mb: f64,
    /// Where the round count begins (a warm start's is not 0).
    clock: u32,
    card: CardStart,
    seconds: f64,
    _room: Option<pipeline::Claim<'a>>,
}

/// A flop between two steps of a report, by its number of players.
enum AnyReady<'a> {
    Two(Box<BoardReady<'a>>),
    Three(Box<three_reports::Ready<'a>>),
}
enum AnyPlayed<'a> {
    Two(BoardPlayed<'a>),
    Three(three_reports::Played<'a>),
}

/// A solved board, still to be read.
struct BoardPlayed<'a> {
    solver: Solver,
    iterations: u32,
    exploit_pct: f64,
    adapt_exploit_pct: Option<f64>,
    engine: &'static str,
    villain_lock: serde_json::Value,
    seconds: f64,
    _room: Option<pipeline::Claim<'a>>,
}

/// Build, solve and summarize one board of a report: the spot config with
/// `board` substituted, solved to `target` % pot (then, with a villain, his
/// profile locked and the hero re-adapted), with the root stats and, when
/// `lines_dir` is given, the per-node line summaries written beside the
/// report. A size sweep's way in; a report overlaps the three steps.
#[allow(clippy::too_many_arguments)]
fn solve_board(
    stop: &AtomicBool,
    spot: &SpotRequest,
    board: &str,
    villain: Option<&ReportVillain>,
    max_iterations: u32,
    target: f64,
    storage: StoragePolicy,
    cap_mb: f64,
    lines_dir: Option<&std::path::Path>,
    why: bool,
    share: Option<&share::ShareState>,
    mut carry: Option<&mut sweep::Carry>,
) -> Result<BoardSolve, BoardErr> {
    let job = BoardJob {
        stop,
        spot,
        villain,
        max_iterations,
        target,
        storage,
        cap_mb,
        lines_dir,
        why,
        share,
        batch: None,
    };
    let ready = board_set_up(&job, board, carry.as_deref_mut())?;
    let played = board_play(&job, ready, carry.as_deref_mut())?;
    board_read(&job, board, played, carry)
}

/// The first step of `solve_board`: the tree, and the arenas it is solved
/// in. Nothing here uses the card.
fn board_set_up<'a>(
    job: &BoardJob<'a>,
    board: &str,
    carry: Option<&mut sweep::Carry>,
) -> Result<BoardReady<'a>, BoardErr> {
    if job.stop.load(Ordering::Relaxed) {
        return Err(BoardErr::Stopped);
    }
    let cap_mb = job.cap_mb;
    let mut sr = job.spot.clone();
    sr.board = board.to_string();
    let cfg = sr.to_spot_config().map_err(BoardErr::Failed)?;
    // STRICT build (this is a new tree, not a saved one), under the
    // node budget derived from the memory cap.
    let node_cap = node_budget(cap_mb, &cfg, job.storage.budget_storage());
    let built = Spot::new_with_limit(cfg, Some(node_cap))
        .map_err(|e| BoardErr::Failed(format!("{board}: {e}")))?;
    let has_why = job.lines_dir.is_some() && job.why;
    let factor = report_f32_factor(job.villain, has_why, carry.is_some());
    let card_mb = job
        .batch
        .map_or_else(batch_card_mb, |(_, card)| card.budget_mb());
    let (storage, arena_mb) = job
        .storage
        .choose(&built, cap_mb, factor, beside_others(card_mb))
        .map_err(|(_, arena_mb)| {
            BoardErr::Failed(format!(
                "{board}: tree too large ({arena_mb:.0} MB of solver data, \
                 cap {cap_mb:.0} MB); reduce bet sizes or set SOLVER_MEM_MB to override"
            ))
        })?;
    // all this board will hold until it has been read, its working copies too
    let room = job
        .batch
        .map(|(room, _)| room.claim(arena_mb * factor + batch_tree_mb(&built), cap_mb));
    let t0 = std::time::Instant::now();
    let mut solver = Solver::with_storage(Arc::new(built), storage);
    // a size comparison starts from a neighbouring size's solve of this
    // board when it has one; `clock` is where the round count then begins
    let clock = match carry {
        Some(c) => c.start(&mut solver, arena_mb, cap_mb),
        None => 0,
    };
    let card = CardStart::of(&solver, card_mb.is_some());
    Ok(BoardReady {
        solver,
        arena_mb,
        clock,
        card,
        seconds: t0.elapsed().as_secs_f64(),
        _room: room,
    })
}

/// The second step of `solve_board`: the solve, on the card when there is
/// one, with a villain's profile locked and answered.
fn board_play<'a>(
    job: &BoardJob<'a>,
    ready: BoardReady<'a>,
    mut carry: Option<&mut sweep::Carry>,
) -> Result<BoardPlayed<'a>, BoardErr> {
    let BoardReady {
        mut solver,
        arena_mb,
        clock,
        card,
        seconds,
        _room,
    } = ready;
    let (stop, max_iterations, target) = (job.stop, job.max_iterations, job.target);
    let t0 = std::time::Instant::now();
    let mut lock_summary = serde_json::Value::Null;
    let mut adapt_pct = None;
    let need_final_regrets = |has_trust: bool| job.lines_dir.is_some() && job.why && !has_trust;
    let (iters, pct, engine) = if let Some(v) = job.villain {
        // Keep the GpuSolver alive across baseline -> profile lock -> adaptation
        // so we skip rebuilding GpuPlan, reallocating VRAM, and re-uploading
        // gigabytes of arenas — and compute trust_readout directly on the GPU.
        #[cfg(feature = "card")]
        let mut live_gpu: Option<solver::gpu::GpuSolver> = None;
        #[cfg(feature = "card")]
        let baseline_need_regrets = carry.is_some();
        let (iters, pct, engine) = {
            #[cfg(feature = "card")]
            {
                if gpu_enabled() {
                    match card.go(&solver, gpu_budget().0.saturating_mul(1_000_000)) {
                        Ok(mut gpu) => {
                            let base = solver.iteration;
                            match gpu_run_loop(
                                &mut gpu,
                                &mut solver,
                                base,
                                max_iterations,
                                target,
                                stop,
                                &|_, _| {},
                            ) {
                                GpuRun::Done(it, pct) => {
                                    match gpu_sync_solver(
                                        &mut gpu,
                                        &mut solver,
                                        baseline_need_regrets,
                                    ) {
                                        Ok(()) => {
                                            live_gpu = Some(gpu);
                                            (it, pct, "gpu")
                                        }
                                        Err(e) => {
                                            println!(
                                                "report: GPU readback failed on {} ({e}); solving on CPU",
                                                solver.spot.config.board
                                            );
                                            report_solve_cpu(
                                                &mut solver,
                                                max_iterations,
                                                target,
                                                stop,
                                                &|_, _| {},
                                            )
                                        }
                                    }
                                }
                                GpuRun::Stopped(it) => (it, -1.0, "gpu"),
                                GpuRun::Failed(e) => {
                                    println!(
                                        "report: no GPU solve of {} ({e}); solving on CPU",
                                        solver.spot.config.board
                                    );
                                    report_solve_cpu(
                                        &mut solver,
                                        max_iterations,
                                        target,
                                        stop,
                                        &|_, _| {},
                                    )
                                }
                            }
                        }
                        Err(e) => {
                            println!(
                                "report: no GPU solve of {} ({e}); solving on CPU",
                                solver.spot.config.board
                            );
                            report_solve_cpu(&mut solver, max_iterations, target, stop, &|_, _| {})
                        }
                    }
                } else {
                    report_solve_cpu(&mut solver, max_iterations, target, stop, &|_, _| {})
                }
            }
            #[cfg(not(feature = "card"))]
            {
                report_solve(&mut solver, max_iterations, target, stop)
            }
        };
        if pct < 0.0 {
            // STOP arrived mid-solve (the -1 sentinel): the board is
            // unconverged — discard it instead of recording a garbage row
            return Err(BoardErr::Stopped);
        }
        if let Some(c) = carry.as_deref_mut() {
            // the next size starts from the solve of the spot, not from the
            // hero's answer to the locked villain: keep a copy before the lock
            c.leave_copy(&solver, arena_mb, job.cap_mb);
        }
        match solver.lock_profile_context(v.player, &v.stats, v.aggressor, v.pot_type) {
            Ok(sm) => {
                lock_summary = serde_json::json!({
                    "locked": sm.locked,
                    "root_evidence": sm.root_evidence,
                });
                if v.trust.is_some() {
                    solver.set_trust(v.trust).map_err(BoardErr::Failed)?;
                }
                if solver.locks_moved() {
                    // the hero answers the locked villain from the solve of
                    // the spot, whose averages are of another game (the dial
                    // restarted them already when it moved)
                    solver.restart_after_locks(iters);
                }
                let final_need_regrets = need_final_regrets(v.trust.is_some());
                #[cfg_attr(not(feature = "card"), allow(unused_mut))]
                let mut gpu_readout = None;
                let pct2 = {
                    #[cfg(feature = "card")]
                    let mut adapted_on_gpu: Option<f64> = None;
                    #[cfg(feature = "card")]
                    if let Some(mut gpu) = live_gpu.take() {
                        let adapt_res = gpu.update_locks(&solver).and_then(|()| {
                            let base = gpu.iteration;
                            match gpu_run_loop(
                                &mut gpu,
                                &mut solver,
                                base,
                                max_iterations / 2,
                                target,
                                stop,
                                &|_, _| {},
                            ) {
                                GpuRun::Done(_, p2) => {
                                    if v.trust.is_some() {
                                        gpu_readout = gpu.trust_readout(&solver).ok();
                                    }
                                    gpu_sync_solver(&mut gpu, &mut solver, final_need_regrets)?;
                                    Ok(p2)
                                }
                                GpuRun::Stopped(_) => Ok(-1.0),
                                GpuRun::Failed(e) => Err(e),
                            }
                        });
                        match adapt_res {
                            Ok(p2) => adapted_on_gpu = Some(p2),
                            Err(e) => {
                                // Restore regrets if baseline only synced strat so
                                // the CPU fallback starts from the exact baseline,
                                // while preserving hero regrets cleared by
                                // `restart_after_locks` (`kept.forgot`).
                                if !baseline_need_regrets {
                                    let _ = gpu.sync_regrets(&mut solver);
                                    if let Some(p) = solver.forgot_regrets() {
                                        solver.regrets[p].clear();
                                    }
                                }
                                drop(gpu);
                                println!(
                                    "report: GPU adaptation failed on {} ({e}); adapting on CPU",
                                    solver.spot.config.board
                                );
                            }
                        }
                    }
                    #[cfg(feature = "card")]
                    let fallback = adapted_on_gpu;
                    #[cfg(not(feature = "card"))]
                    let fallback: Option<f64> = None;
                    match fallback {
                        Some(p2) => p2,
                        None => {
                            let (_, p2, _) = report_solve_with_sync(
                                &mut solver,
                                max_iterations / 2,
                                target,
                                stop,
                                final_need_regrets,
                                CardStart::default(),
                            );
                            p2
                        }
                    }
                };
                if pct2 < 0.0 {
                    // STOP mid-re-adapt: hero is half-adapted to the
                    // locked villain — discard this board too
                    return Err(BoardErr::Stopped);
                }
                adapt_pct = Some(pct2);
                if v.trust.is_some() {
                    if let Some(r) = gpu_readout.or_else(|| solver.trust_readout().ok()) {
                        lock_summary["trust"] = serde_json::json!(r);
                    }
                }
            }
            Err(e) => {
                return Err(BoardErr::Failed(format!(
                    "villain lock failed on {}: {e}",
                    solver.spot.config.board
                )))
            }
        }
        (iters - clock, pct, engine)
    } else {
        // Ordinary reports only read average strategies (`strat`), never
        // `regrets`, unless warm-starting a sweep or running WHY aside copies.
        let need_regrets = carry.is_some() || need_final_regrets(false);
        let (iters, pct, engine) = report_solve_with_sync(
            &mut solver,
            max_iterations,
            target,
            stop,
            need_regrets,
            card,
        );
        if pct < 0.0 {
            // STOP arrived mid-solve (the -1 sentinel): the board is
            // unconverged — discard it instead of recording a garbage row
            return Err(BoardErr::Stopped);
        }
        (iters - clock, pct, engine)
    };
    Ok(BoardPlayed {
        solver,
        iterations: iters,
        exploit_pct: pct,
        adapt_exploit_pct: adapt_pct,
        engine,
        villain_lock: lock_summary,
        seconds: seconds + t0.elapsed().as_secs_f64(),
        _room,
    })
}

/// The last step of `solve_board`: what the report keeps of the solve.
fn board_read(
    job: &BoardJob,
    board: &str,
    played: BoardPlayed,
    carry: Option<&mut sweep::Carry>,
) -> Result<BoardSolve, BoardErr> {
    let BoardPlayed {
        mut solver,
        iterations: iters,
        exploit_pct: pct,
        adapt_exploit_pct,
        engine,
        villain_lock,
        seconds,
        _room,
    } = played;
    let (stop, max_iterations, target) = (job.stop, job.max_iterations, job.target);
    let villain = job.villain;
    let t0 = std::time::Instant::now();
    solver.ensure_symmetric();
    let view = solver.node_view(&[]).map_err(BoardErr::Failed)?;
    let chip_ev = solver.spot.tree.config.chip_ev();
    // SHARE SOLVES may give this flop's solve, as it is, to the pool (never
    // one against a villain: that is his play, not the solve of the spot)
    if let (Some(share), None) = (job.share, villain) {
        share::offer_solved(
            share,
            share::Finished {
                solver: &solver,
                view: Some(&view),
                iterations: iters,
                exploit_pct: pct,
                seconds: seconds + t0.elapsed().as_secs_f64(),
                source: "report",
                lab: None,
            },
        );
    }
    let (mut lines_secs, mut n_lines, mut why_secs) = (0.0, 0, 0.0);
    if let Some(dir) = job.lines_dir {
        // every recorded node of this board, for any-node aggregation
        // (a few MB per board; the solve itself is never kept)
        let lt0 = std::time::Instant::now();
        let mut lines = solver.report_lines();
        lines_secs = lt0.elapsed().as_secs_f64();
        n_lines = lines.len();
        // the dial's blend of two villains is not one fixed strategy to explain
        if job.why && villain.is_none_or(|v| v.trust.is_none()) {
            let wt0 = std::time::Instant::now();
            // each player's first bet: the root, and the reply to a root check
            let mut spots = vec![(String::new(), Vec::new())];
            if let Some(ci) = view.actions.iter().position(|a| a.kind == "check") {
                spots.push((
                    format!("a{ci}"),
                    vec![solver::query::PathStep::Action { index: ci }],
                ));
            }
            for (key, path) in spots {
                let card = job.batch.map(|(_, card)| card);
                match board_why(&solver, &path, max_iterations, target, stop, card) {
                    Err(BoardErr::Stopped) => return Err(BoardErr::Stopped),
                    // no bet to explain here (a check-only node): nothing to keep
                    Err(BoardErr::Failed(_)) => {}
                    Ok(summary) => {
                        if let Some(line) = lines.get_mut(&key) {
                            line.why = Some(summary);
                        }
                    }
                }
            }
            why_secs = wt0.elapsed().as_secs_f64();
        }
        write_lines(dir, board, &lines)?;
    }
    // Keep the two hand tables we already read, once STOP during WHY can
    // no longer discard this flop. Browsing loads only the line summaries.
    let combo_dir = job.lines_dir.filter(|_| view.board.len() == 3);
    let stats = |v: &solver::NodeView| {
        let (players, mut strat) = report_node_stats(v, chip_ev);
        if let (Some(dir), Some(s)) = (combo_dir, &mut strat) {
            s["combos"] = report_combos::save(dir, v)?.into();
        }
        Ok::<_, BoardErr>((players, strat))
    };
    let (players, root_strat) = stats(&view)?;
    let mut vs_check = serde_json::Value::Null;
    if let Some(ci) = view.actions.iter().position(|a| a.kind == "check") {
        if let Ok(v2) = solver.node_view(&[solver::query::PathStep::Action { index: ci }]) {
            vs_check = stats(&v2)?.1.unwrap_or_default();
        }
    }
    let seconds = seconds + t0.elapsed().as_secs_f64();
    if let (Some(c), None) = (carry, villain) {
        // everything has been read from this solve: its regrets go to the
        // next size of the board
        c.leave(solver);
    }
    Ok(BoardSolve {
        iterations: iters,
        exploit_pct: pct,
        adapt_exploit_pct,
        engine,
        seconds,
        lines_seconds: lines_secs,
        n_lines,
        why_seconds: why_secs,
        players,
        root: root_strat,
        vs_check,
        villain_lock,
    })
}

/// Keeps a flop's line summaries beside the report.
fn write_lines(
    dir: &std::path::Path,
    board: &str,
    lines: &std::collections::BTreeMap<String, solver::report::LineSummary>,
) -> Result<(), BoardErr> {
    let text = serde_json::to_string(lines)
        .map_err(|e| BoardErr::Failed(format!("{board}: serializing line summaries: {e}")))?;
    std::fs::write(dir.join(format!("{board}.json")), text)
        .map_err(|e| BoardErr::Failed(format!("{board}: writing line summaries: {e}")))
}

/// Whether a second copy of `solver`'s arenas fits under the memory cap
/// (`Err`: the MB it needs).
fn room_for_copy(solver: &Solver) -> Result<(), f64> {
    let need_mb = solver.arena_bytes() as f64 / 1e6;
    let tree_mb = solver.spot.tree_bytes() as f64 / 1e6;
    match fits_beside(need_mb + tree_mb, need_mb) {
        true => Ok(()),
        false => Err(need_mb),
    }
}

/// Why the actor at `path` bets, by kind of hand (Browse's WHY, pooled for a
/// report). Done in short steps so a STOP is heard between them.
///
/// Where the range bets nearly always, the board's solve never learned what
/// a check earns: as in Browse, the check is then played on a private copy
/// that is solved on (`max_iterations`, `target`: the board's own budget),
/// and the summary says so (`aside`). A decision behind a step that is
/// hardly taken, or one whose bet is hardly made, is left as it is read: the
/// page leaves it out.
fn board_why(
    solver: &Solver,
    path: &[solver::query::PathStep],
    max_iterations: u32,
    target: f64,
    stop: &AtomicBool,
    card: Option<&pipeline::Card>,
) -> Result<solver::reasons::WhySummary, BoardErr> {
    let shown = solver
        .reasons_plan(path, None, None)
        .map_err(BoardErr::Failed)?;
    let behind = solver.rare_step(path).map_err(BoardErr::Failed)?.is_some();
    let copy = if !behind && shown.unsolved() == [shown.base] && room_for_copy(solver).is_ok() {
        match solver.fork() {
            Ok(mut copy) => {
                copy.play_sometimes(path, &[shown.base])
                    .map_err(BoardErr::Failed)?;
                // another board may be on the card: this one takes its turn
                let mut solve_on = || report_solve(&mut copy, max_iterations, target, stop);
                let (_, pct, _) = match card {
                    Some(card) => card.alone(solve_on),
                    None => solve_on(),
                };
                if pct < 0.0 {
                    return Err(BoardErr::Stopped);
                }
                copy.ensure_symmetric();
                Some(copy)
            }
            Err(_) => None,
        }
    } else {
        None
    };
    let from = copy.as_ref().unwrap_or(solver);
    let side = match &copy {
        Some(c) => {
            let mut p = c
                .reasons_plan(path, Some(shown.base), Some(shown.target))
                .map_err(BoardErr::Failed)?;
            p.mark_solved(true, true);
            Some(p)
        }
        None => None,
    };
    let plan = side.as_ref().unwrap_or(&shown);
    let groups = from.story_groups(1 - plan.player);
    let mut acc = from.reasons_acc(plan, &groups).map_err(BoardErr::Failed)?;
    let step = plan.turn();
    let mut at = 0;
    while at < plan.len() {
        if stop.load(Ordering::Relaxed) {
            return Err(BoardErr::Stopped);
        }
        let end = (at + step).min(plan.len());
        from.reasons_step(plan, at..end, &groups, &mut acc);
        at = end;
    }
    let mut view = from.reasons_finish(plan, &acc);
    if copy.is_some() {
        // the copy's numbers, the board's own frequencies
        view.show_as(&shown);
    }
    Ok(solver::reasons::why_summary(
        &view,
        &from.story_groups(plan.player),
    ))
}

#[derive(Deserialize)]
struct ReportLinesRequest {
    name: String,
    /// Line key: `a<i>` per action step, `c` per (any) card step, comma
    /// separated; "" = the flop root.
    #[serde(default)]
    line: String,
}

/// Reports kept parsed in memory: the one being read and one to compare.
const REPORT_CACHE_SIZE: usize = 2;

/// Load (or reuse) a report's per-board line summaries.
fn load_report_lines(state: &AppState, name: &str) -> Result<Arc<LoadedReport>, String> {
    {
        let mut cache = lock_unpoisoned(&state.report_cache);
        if let Some(i) = cache.iter().position(|r| r.name == name) {
            let r = cache.remove(i);
            cache.push(r.clone());
            return Ok(r);
        }
    }
    let path = report_path(name)?;
    still_there(&path, name).map_err(|(_, gone)| gone)?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if v.get("kind").and_then(|x| x.as_str()) == Some("sweep") {
        return Err("this is a size-sweep report: open its Best size view, or one of its size variants to browse by node".into());
    }
    let three = is_three_report(&v);
    if !three && v.get("lines").and_then(|x| x.as_bool()) != Some(true) {
        return Err("this report predates line summaries — re-run it to browse it by node".into());
    }
    let dir = report_lines_dir(name)?;
    let mut flops = Vec::new();
    for row in v
        .get("flops")
        .and_then(|f| f.as_array())
        .cloned()
        .unwrap_or_default()
    {
        let Some(board) = row.get("board").and_then(|b| b.as_str()) else {
            continue;
        };
        let p = dir.join(format!("{board}.json"));
        let Ok(text) = std::fs::read_to_string(&p) else {
            continue;
        };
        let lines: std::collections::HashMap<String, solver::report::LineSummary> =
            serde_json::from_str(&text).map_err(|e| format!("{board}: {e}"))?;
        flops.push(FlopLines {
            board: board.to_string(),
            weight: row.get("weight").and_then(|w| w.as_u64()).unwrap_or(1) as u32,
            exploit_pct: row
                .get("exploit_pct")
                .and_then(|x| x.as_f64())
                .unwrap_or(0.0),
            lines,
        });
    }
    if flops.is_empty() {
        return Err("no per-board line summaries found for this report".into());
    }
    let loaded = Arc::new(LoadedReport {
        name: name.to_string(),
        players: if three { 3 } else { 2 },
        flops,
    });
    let mut cache = lock_unpoisoned(&state.report_cache);
    cache.retain(|r| r.name != name);
    if cache.len() >= REPORT_CACHE_SIZE {
        cache.remove(0);
    }
    cache.push(loaded.clone());
    Ok(loaded)
}

/// All-board aggregate of one line (for the ribbon): frequencies and EVs
/// pooled with flop weight x pair mass.
fn aggregate_line(rep: &LoadedReport, key: &str) -> Option<serde_json::Value> {
    let mut proto: Option<&solver::report::LineSummary> = None;
    let mut fsum: Vec<f64> = Vec::new();
    let mut fw = 0f64;
    let np = rep.players;
    let mut pev = vec![0f64; np];
    let mut pw = vec![0f64; np];
    let mut n = 0usize;
    for f in &rep.flops {
        let Some(s) = f.lines.get(key) else { continue };
        n += 1;
        if proto.is_none() {
            proto = Some(s);
            fsum = vec![0.0; s.freqs.len()];
        }
        let wf = f.weight as f64;
        if let Some(a) = s.actor {
            let w = wf * s.players.get(a as usize).map_or(1.0, |p| p.w as f64);
            for (x, y) in fsum.iter_mut().zip(&s.freqs) {
                *x += w * *y as f64;
            }
            fw += w;
        }
        for p in 0..np {
            if let Some(ps) = s.players.get(p) {
                let w = wf * ps.w as f64;
                pev[p] += w * ps.ev as f64;
                pw[p] += w;
            }
        }
    }
    let s = proto?;
    let mut out = serde_json::json!({
        "key": key,
        "kind": s.kind, "street": s.street, "pot": s.pot, "actor": s.actor,
        "actions": s.actions, "kinds": s.kinds,
        "freqs": fsum.iter().map(|x| if fw > 1e-12 { x / fw } else { 0.0 }).collect::<Vec<_>>(),
        "ev": (0..np).map(|p| if pw[p] > 1e-12 { pev[p] / pw[p] } else { 0.0 }).collect::<Vec<_>>(),
        "n_flops": n,
    });
    if np > 2 {
        // who has folded on the way here
        out["out"] = s.players.iter().map(|p| p.out).collect();
    }
    Some(out)
}

/// One line of a report across every board: the per-board summaries (the
/// tab filters/sorts/aggregates them client-side) plus the all-board
/// aggregate of every prefix of the line for the action ribbon.
async fn report_lines(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ReportLinesRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let name = req.name.clone();
    let rep = tokio::task::spawn_blocking(move || load_report_lines(&state, &name))
        .await
        .map_err(|e| bad_request(e.to_string()))?
        .map_err(bad_request)?;
    let key = req.line.trim().to_string();
    // prefixes: "", "a0", "a0,c", ...
    let steps: Vec<&str> = if key.is_empty() {
        Vec::new()
    } else {
        key.split(',').collect()
    };
    let mut history = Vec::new();
    for i in 0..=steps.len() {
        let k = steps[..i].join(",");
        match aggregate_line(&rep, &k) {
            Some(h) => history.push(h),
            None => {
                return Err(bad_request(format!(
                    "line {k:?} is not recorded in this report (river lines are kept to the first response)"
                )))
            }
        }
    }
    let rows: Vec<serde_json::Value> = rep
        .flops
        .iter()
        .filter_map(|f| {
            f.lines.get(&key).map(|s| {
                let mut row = serde_json::json!({
                    "board": f.board, "weight": f.weight, "exploit_pct": f.exploit_pct, "s": s,
                });
                // The denominator of Global % in a flop aggregation table.
                if rep.players == 2 && s.street == 0 && s.actor.is_some() {
                    if let Some(p) = f.lines.get("").and_then(|root| root.players.first()) {
                        row["root_w"] = p.w.into();
                    }
                }
                row
            })
        })
        .collect();
    Ok(Json(serde_json::json!({
        "name": rep.name, "line": key, "history": history, "rows": rows,
    })))
}

/// (iterations, exploitability % of pot, engine) — engine is "gpu" or "cpu"
/// so a report never hides which one solved a board.
fn report_solve(
    solver: &mut Solver,
    max_iterations: u32,
    target: f64,
    stop: &AtomicBool,
) -> (u32, f64, &'static str) {
    report_solve_watch(solver, max_iterations, target, stop, &|_, _| {})
}

/// Like `report_solve`, allowing callers that only read average strategies
/// (ordinary reports without warm-start or WHY) to skip downloading regrets.
fn report_solve_with_sync(
    solver: &mut Solver,
    max_iterations: u32,
    target: f64,
    stop: &AtomicBool,
    sync_regrets: bool,
    card: CardStart,
) -> (u32, f64, &'static str) {
    report_solve_inner(
        solver,
        max_iterations,
        target,
        stop,
        &|_, _| {},
        sync_regrets,
        card,
    )
}

/// What the graphics card's start of a solve needs from the processor, when
/// it was worked out ahead ([`CardStart::of`]); empty, the start does it all.
#[derive(Default)]
struct CardStart {
    #[cfg(feature = "card")]
    ready: Option<solver::gpu::GpuReady>,
}

impl CardStart {
    /// `usable`: there is a card to start on.
    #[cfg_attr(not(feature = "card"), allow(unused_variables))]
    fn of(solver: &Solver, usable: bool) -> CardStart {
        CardStart {
            #[cfg(feature = "card")]
            ready: usable
                .then(|| solver::gpu::GpuReady::of_new(solver))
                .flatten(),
        }
    }

    /// The solve on the card, or why not.
    #[cfg(feature = "card")]
    fn go(self, solver: &Solver, budget_bytes: u64) -> Result<solver::gpu::GpuSolver, String> {
        if let Some(why) = solver::device::refused() {
            return Err(why);
        }
        solver::gpu::GpuSolver::new_auto_from(solver, budget_bytes, self.ready)
            .map_err(|e| format!("it does not fit the card: {e}"))
    }
}

/// Memory (MB) a batch's solve holds beside its arenas: the tree, and about
/// as much again for the lists the card walks it by.
fn batch_tree_mb(spot: &Spot) -> f64 {
    2.0 * spot.tree_bytes() as f64 / 1e6
}

/// How a solve on the graphics card went.
#[cfg_attr(not(feature = "card"), allow(dead_code))]
enum GpuRun {
    /// Iterations and accuracy (% of the pot) at the end.
    Done(u32, f64),
    /// Stopped by the user at this iteration.
    Stopped(u32),
    /// The card could not take the solve or lost it part way: why.
    Failed(String),
}

// The two single-precision best responses can cancel just below zero.
// Callers use negative percentages for STOP. Only absorb roundoff within
// one millionth of the pot; reject larger errors before publishing a result.
#[cfg(any(feature = "card", test))]
fn card_accuracy_pct(pct: f64) -> Option<f64> {
    (pct.is_finite() && pct >= -0.0001).then(|| pct.max(0.0))
}

#[test]
fn card_accuracy_roundoff_is_not_stop() {
    assert_eq!(card_accuracy_pct(-0.00001), Some(0.0));
    assert_eq!(card_accuracy_pct(0.02), Some(0.02));
    assert_eq!(card_accuracy_pct(-0.01), None);
    assert_eq!(card_accuracy_pct(-1.0), None);
    assert_eq!(card_accuracy_pct(f64::NAN), None);
}

/// Every least-exploitable fit of a solve plays its actions as often as it
/// should (true without one): until then a solve is not done.
fn fits_on_target(solver: &Solver) -> bool {
    solver.fit_max_error() <= solver::fit::FIT_TOLERANCE
}

/// Run an existing `GpuSolver` for up to `max_iterations` additional rounds or
/// until exploitability reaches `target` (% pot), without syncing or dropping
/// the device engine.
#[cfg(feature = "card")]
fn gpu_run_loop(
    gpu: &mut solver::gpu::GpuSolver,
    solver: &mut Solver,
    base: u32,
    max_iterations: u32,
    target: f64,
    stop: &AtomicBool,
    seen: &dyn Fn(u32, f64),
) -> GpuRun {
    let pot = solver.spot.tree.config.starting_pot;
    loop {
        if stop.load(Ordering::Relaxed) {
            return GpuRun::Stopped(gpu.iteration);
        }
        if let Err(e) = gpu.iterate() {
            return GpuRun::Failed(format!("the card failed in the middle of the solve: {e}"));
        }
        // max_iterations is an ADDITIONAL iteration budget, just like the
        // CPU path (adaptation starts at a nonzero base).
        let it = gpu.iteration - base;
        if it % 20 == 0 || it >= max_iterations {
            let e = match gpu.exploitability(solver) {
                Ok(e) => e,
                Err(e) => {
                    return GpuRun::Failed(format!(
                        "the card failed in the middle of the solve: {e}"
                    ))
                }
            };
            let raw = e / pot * 100.0;
            let Some(pct) = card_accuracy_pct(raw) else {
                return GpuRun::Failed(format!("invalid card accuracy: {raw}% of the pot"));
            };
            seen(it, pct);
            if solver.has_fits() {
                // (their line's arenas and prices, which are tiny)
                let fits = gpu
                    .sync_fit_lines(solver)
                    .and_then(|()| gpu.download_fits(solver));
                if let Err(e) = fits {
                    return GpuRun::Failed(format!("the card's numbers could not be read: {e}"));
                }
            }
            if (pct <= target && fits_on_target(solver)) || it >= max_iterations {
                return GpuRun::Done(gpu.iteration, pct);
            }
        }
    }
}

#[cfg(feature = "card")]
fn gpu_sync_solver(
    gpu: &mut solver::gpu::GpuSolver,
    solver: &mut Solver,
    sync_regrets: bool,
) -> Result<(), String> {
    if sync_regrets {
        gpu.sync_to_cpu(solver)
    } else {
        gpu.sync_strategy(solver)
    }
}

/// One solve on the graphics card and nowhere else, to `target` (% of the
/// pot) or `max_iterations` more iterations. The solver holds the result
/// only after `Done` or `Stopped`.
#[cfg(feature = "card")]
fn gpu_solve(
    solver: &mut Solver,
    max_iterations: u32,
    target: f64,
    stop: &AtomicBool,
    seen: &dyn Fn(u32, f64),
    card: CardStart,
) -> GpuRun {
    gpu_solve_with_sync(solver, max_iterations, target, stop, seen, true, card)
}

#[cfg(feature = "card")]
fn gpu_solve_with_sync(
    solver: &mut Solver,
    max_iterations: u32,
    target: f64,
    stop: &AtomicBool,
    seen: &dyn Fn(u32, f64),
    sync_regrets: bool,
    card: CardStart,
) -> GpuRun {
    if !gpu_enabled() {
        return GpuRun::Failed("the graphics card is switched off (SOLVER_GPU=0)".into());
    }
    let base = solver.iteration;
    // Both fresh and profile-adaptation solves can run on the GPU. New
    // devices upload the current arenas and locks, preserving the baseline.
    let mut gpu = match card.go(solver, gpu_budget().0.saturating_mul(1_000_000)) {
        Ok(gpu) => gpu,
        Err(why) => return GpuRun::Failed(why),
    };
    match gpu_run_loop(&mut gpu, solver, base, max_iterations, target, stop, seen) {
        GpuRun::Done(it, pct) => match gpu_sync_solver(&mut gpu, solver, sync_regrets) {
            Ok(_) => GpuRun::Done(it, pct),
            Err(e) => GpuRun::Failed(format!(
                "the result could not be read back from the card: {e}"
            )),
        },
        GpuRun::Stopped(it) => {
            let _ = gpu_sync_solver(&mut gpu, solver, sync_regrets);
            GpuRun::Stopped(it)
        }
        GpuRun::Failed(e) => GpuRun::Failed(e),
    }
}

#[cfg(not(feature = "card"))]
fn gpu_solve(
    _solver: &mut Solver,
    _max_iterations: u32,
    _target: f64,
    _stop: &AtomicBool,
    _seen: &dyn Fn(u32, f64),
    _card: CardStart,
) -> GpuRun {
    GpuRun::Failed("this GTOpen was built without the graphics card engine".into())
}

/// Free and total memory of the graphics card in MB; `None` when no card
/// answers (none fitted, switched off, or a driver that has stopped).
fn card_mb() -> Option<(u64, u64)> {
    #[cfg(feature = "card")]
    {
        if gpu_enabled() {
            return solver::gpu::vram_info_mb();
        }
    }
    None
}

/// `report_solve`, telling `seen` the iterations run so far and the accuracy
/// (% of the pot) each time it is measured.
fn report_solve_watch(
    solver: &mut Solver,
    max_iterations: u32,
    target: f64,
    stop: &AtomicBool,
    seen: &dyn Fn(u32, f64),
) -> (u32, f64, &'static str) {
    let card = CardStart::default();
    report_solve_inner(solver, max_iterations, target, stop, seen, true, card)
}

fn report_solve_inner(
    solver: &mut Solver,
    max_iterations: u32,
    target: f64,
    stop: &AtomicBool,
    seen: &dyn Fn(u32, f64),
    sync_regrets: bool,
    card: CardStart,
) -> (u32, f64, &'static str) {
    #[cfg(not(feature = "card"))]
    let _ = (sync_regrets, card);
    #[cfg(feature = "card")]
    if gpu_enabled() {
        match gpu_solve_with_sync(
            solver,
            max_iterations,
            target,
            stop,
            seen,
            sync_regrets,
            card,
        ) {
            GpuRun::Done(iterations, pct) => return (iterations, pct, "gpu"),
            GpuRun::Stopped(iterations) => return (iterations, -1.0, "gpu"),
            // LOUD fallback: a report silently crawling on CPU because the
            // trees don't fit VRAM is the worst way to lose an afternoon
            GpuRun::Failed(e) => println!(
                "report: no GPU solve of {} ({e}); solving on CPU",
                solver.spot.config.board
            ),
        }
    }
    #[cfg(all(feature = "metal", target_os = "macos", not(feature = "card")))]
    if let Some(done) = metal::report_solve(solver, max_iterations, target, stop, seen) {
        return done;
    }
    report_solve_cpu(solver, max_iterations, target, stop, seen)
}

fn report_solve_cpu(
    solver: &mut Solver,
    max_iterations: u32,
    target: f64,
    stop: &AtomicBool,
    seen: &dyn Fn(u32, f64),
) -> (u32, f64, &'static str) {
    let pot = solver.spot.tree.config.starting_pot;
    let base = solver.iteration;
    loop {
        if stop.load(Ordering::Relaxed) {
            return (solver.iteration, -1.0, "cpu");
        }
        solver.iterate();
        let it = solver.iteration - base;
        if it.is_multiple_of(20) || it >= max_iterations {
            let pct = solver.exploitability() / pot * 100.0;
            // Nothing left to gain can round to a hair under zero here too.
            let pct = if pct < 0.0 { 0.0 } else { pct };
            seen(it, pct);
            if (pct <= target && fits_on_target(solver)) || it >= max_iterations {
                return (solver.iteration, pct, "cpu");
            }
        }
    }
}

/// The `kind` of a three-player report's file. Its `lines` is 3 where a
/// two-player report says `true`: a GTOpen from before three-player reports
/// then answers that it cannot read the file by node, instead of showing two
/// of the three players.
const THREE_KIND: &str = "three";

fn is_three_report(report: &serde_json::Value) -> bool {
    report.get("kind").and_then(|k| k.as_str()) == Some(THREE_KIND)
}

fn write_report(
    path: &std::path::Path,
    req: &ReportRequest,
    rows: &[serde_json::Value],
    complete: bool,
) -> Result<(), String> {
    let mut out = serde_json::json!({
        "name": req.name,
        "created": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        "spot": req.spot,
        "villain": req.villain,
        "target_pct": req.target,
        "complete": complete,
        "lines": true,
        "why": req.why,
        "sweep_parent": req.sweep_parent,
        "flops": rows,
    });
    if let Some(three) = &req.three {
        out["kind"] = THREE_KIND.into();
        out["lines"] = 3.into();
        out["spot"] = serde_json::json!(three);
    }
    // an AMD card that is not used: the page says why next to the count
    if rows.iter().any(|row| row["engine"] == "cpu") {
        let three = || req.three.as_ref().and_then(|_| three_reports::refused());
        if let Some(why) = card_trouble().or_else(three) {
            out["cpu_because"] = why.into();
        }
    }
    let text = serde_json::to_string(&out).map_err(|e| e.to_string())?;
    // temp file + rename: report_get/report_list read this path while the
    // worker rewrites it every 8 flops — a truncate-in-place write would
    // hand them empty/partial JSON. The .tmp extension keeps report_list
    // (which only picks up .json) from ever seeing the staging file.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Best-effort: stamp the partial report file of a crashed run with the
/// failure, so the library shows WHY the study is incomplete. The worker
/// claims the file before its first flop, so the file always belongs to the
/// run that died; every failure here is swallowed (the report status already
/// carries the error).
fn mark_report_failed(path: &std::path::Path, error: &str) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    v["complete"] = serde_json::Value::Bool(false);
    v["error"] = serde_json::Value::String(error.to_string());
    let Ok(out) = serde_json::to_string(&v) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, out).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

async fn report_status(State(state): State<Arc<AppState>>) -> Json<ReportStatus> {
    let mut status = lock_unpoisoned(&state.report).clone();
    status.queue = state.report_queue.entries();
    Json(status)
}

/// STOP names the report it stands beside: when that one has just ended, the
/// next of the queue is running and is not to be stopped for it. Without a
/// name (an older page, a script) it is the running one.
async fn report_stop_run(
    State(state): State<Arc<AppState>>,
    report: Result<Json<ReportName>, axum::extract::rejection::JsonRejection>,
) -> Json<serde_json::Value> {
    let run = lock_unpoisoned(&state.report);
    if report.map_or(true, |Json(report)| same_report(&report.name, &run.name)) {
        state.report_stop.store(true, Ordering::Relaxed);
    }
    Json(serde_json::json!({"ok": true}))
}

/// Identity of one report for the library, normalized here so no client parses
/// a report name or guesses a spot from it.
#[derive(Default, Serialize)]
struct ReportSummary {
    /// Display title: the name with the run id, leading game block and
    /// opponent/variant suffix removed.
    title: String,
    /// Table size, stakes and depth: only present when the name carried them
    /// (report files do not record blinds or seats).
    #[serde(skip_serializing_if = "Option::is_none")]
    players: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stakes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bb: Option<f64>,
    /// The spot, as solved: pot-share chips, rake in percent of the pot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pot: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stack: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rake_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rake_cap: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_raises: Option<u64>,
    /// Convergence target, % pot.
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<f64>,
    /// Swept size of a per-size variant report, % pot.
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<f64>,
    /// One entry per street: "33 75/r60" (bet / raise / donk).
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    oop_sizes: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    ip_sizes: Vec<String>,
    /// A three-player report's stacks, first to act first, and the size menu
    /// the players share.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    stacks: Vec<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    shared_sizes: Vec<String>,
    /// A sweep's candidate sizes.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    sweep_sizes: Vec<f64>,
}

/// Strip the "overnight-YYYYMMDD-HHMMSS-hex " prefix study runs put in front of
/// report names.
fn strip_run_id(s: &str) -> Option<&str> {
    let rest = s.strip_prefix("overnight-")?;
    let b = rest.as_bytes();
    if b.len() < 16 || b[8] != b'-' || b[15] != b'-' {
        return None;
    }
    if !b[..8].iter().all(|c| c.is_ascii_digit()) || !b[9..15].iter().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let tail = &rest[16..];
    let end = tail.find(' ')?;
    if end == 0 || !tail[..end].bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(tail[end..].trim_start())
}

/// "6-max 100bb 2-5: 1% rake BTN vs BB …" — the table size, stakes and depth
/// the study tooling writes in front of a report name. Report files do not
/// record blinds or seats, so this is the only source.
fn split_game(name: &str) -> Option<((u32, String, f64), &str)> {
    let (players, rest) = name.split_once(' ')?;
    let players: u32 = players.strip_suffix("-max")?.parse().ok()?;
    if !(2..=10).contains(&players) {
        return None;
    }
    let (depth, rest) = rest.trim_start().split_once(' ')?;
    let bb: f64 = depth.strip_suffix("bb")?.parse().ok()?;
    if !(bb.is_finite() && bb > 0.0) {
        return None;
    }
    let (stakes, rest) = rest.trim_start().split_once(' ')?;
    let stakes = stakes.trim_start_matches('$').trim_end_matches(':');
    let mut parts = stakes.split(['-', '/']);
    let (small, big) = (parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let (small, big): (f64, f64) = (small.parse().ok()?, big.parse().ok()?);
    if !(small > 0.0 && big > 0.0) {
        return None;
    }
    Some(((players, format!("{small}/{big}"), bb), rest.trim_start()))
}

/// Strip a leading "1% rake " between the game block's colon and the positions.
fn strip_rake_prefix(s: &str) -> &str {
    let mut words = s.splitn(3, ' ');
    let first = words.next().unwrap_or("");
    if first.ends_with('%') && words.next().is_some_and(|w| w.eq_ignore_ascii_case("rake")) {
        return words.next().unwrap_or("");
    }
    s
}

/// A report's display title and the game block its name carried, if any.
fn report_title(name: &str) -> (Option<(u32, String, f64)>, String) {
    let body = strip_run_id(name.trim()).unwrap_or_else(|| name.trim());
    let mut title = body.to_string();
    let game = split_game(body).map(|(game, rest)| {
        title = strip_rake_prefix(rest).trim().to_string();
        game
    });
    for suffix in [
        " - GTO postflop",
        " - fish station",
        " - fish folder",
        " - TAG station",
        " - TAG folder",
    ] {
        if let Some(t) = title.strip_suffix(suffix) {
            title = t.trim_end().to_string();
        }
    }
    // "6-max 100bb 2-5: 1% rake" and friends leave nothing after the prefix:
    // an empty title would reach the library as a blank row
    if title.is_empty() {
        title = body.to_string();
    }
    (game, title)
}

fn size_menu(spot: Option<&serde_json::Value>, side: &str) -> Vec<String> {
    menu_rows(spot.and_then(|s| s.get(side)))
}

fn menu_rows(rows: Option<&serde_json::Value>) -> Vec<String> {
    let Some(rows) = rows.and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    rows.iter()
        .map(|row| {
            let field = |k: &str| row.get(k).and_then(|x| x.as_str()).unwrap_or("");
            let mut out = field("bet").to_string();
            if !field("raise").is_empty() {
                out.push_str(&format!("/r{}", field("raise")));
            }
            if !field("donk").is_empty() {
                out.push_str(&format!("/d{}", field("donk")));
            }
            out
        })
        .collect()
}

fn report_summary(v: &serde_json::Value, size: Option<f64>) -> ReportSummary {
    let spot = v.get("spot");
    let num = |key: &str| {
        spot.and_then(|s| s.get(key))
            .and_then(|x| x.as_f64())
            .filter(|x| x.is_finite())
    };
    let (game, title) = report_title(v.get("name").and_then(|x| x.as_str()).unwrap_or(""));
    // A per-size variant is identified by the sweep it belongs to, which the
    // file records; the swept size carries the difference.
    let (game, title) = match v.get("sweep_parent").and_then(|x| x.as_str()) {
        Some(parent) => {
            let (parent_game, parent_title) = report_title(parent);
            (parent_game.or(game), parent_title)
        }
        None => (game, title),
    };
    let finite = |x: f64| x.is_finite().then_some(x);
    ReportSummary {
        title,
        players: game.as_ref().map(|g| g.0),
        stakes: game.as_ref().map(|g| g.1.clone()),
        bb: game.as_ref().map(|g| g.2),
        pot: num("starting_pot"),
        stack: num("effective_stack"),
        rake_pct: num("rake_pct"),
        rake_cap: num("rake_cap"),
        max_raises: spot
            .and_then(|s| s.get("max_raises"))
            .and_then(|x| x.as_u64()),
        target: v
            .get("target_pct")
            .and_then(|x| x.as_f64())
            .and_then(finite),
        size: size.and_then(finite),
        oop_sizes: size_menu(spot, "oop"),
        ip_sizes: size_menu(spot, "ip"),
        stacks: spot
            .and_then(|s| s.get("stacks"))
            .and_then(|x| x.as_array())
            .map_or(Vec::new(), |x| {
                x.iter().filter_map(|v| v.as_f64()).collect()
            }),
        shared_sizes: size_menu(spot, "sizes"),
        sweep_sizes: v
            .get("grid")
            .and_then(|g| g.as_array())
            .map(|g| {
                g.iter()
                    .filter_map(|x| x.as_f64().and_then(finite))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

async fn report_list(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    Json(serde_json::json!(report_library(&state)))
}

/// The library's entries, newest first. Also notes each report's pace for the
/// time estimates (`report_queue`).
fn report_library(state: &AppState) -> Vec<serde_json::Value> {
    // One file is parsed at a time and only its library entry is kept: report
    // files can be a few MB per flop (size sweeps with keep_variants), so a
    // whole library parsed at once would be gigabytes.
    let mut out: Vec<serde_json::Value> = Vec::new();
    // name of a per-size variant -> size, from the variant tables of the sweeps
    let mut variant_sizes: std::collections::HashMap<String, f64> =
        std::collections::HashMap::new();
    // entries whose size was not known when they were read (the sweep may come
    // later in the directory listing): patched once every file has been seen
    let mut pending_sizes: Vec<(usize, String)> = Vec::new();
    let mut pace: Vec<report_queue::Pace> = Vec::new();
    if let Ok(rd) = std::fs::read_dir("saves/reports") {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&p) else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            // A per-size variant's report file does not repeat the size it
            // swept; its parent sweep's variant table does. Read that instead
            // of the name suffix.
            if v.get("kind").and_then(|k| k.as_str()) == Some("sweep") {
                for var in v
                    .get("variants")
                    .and_then(|x| x.as_array())
                    .into_iter()
                    .flatten()
                {
                    let name = var.get("name").and_then(|x| x.as_str());
                    let size = var.get("size").and_then(|x| x.as_f64());
                    if let (Some(name), Some(size)) = (name, size) {
                        variant_sizes.insert(name.to_string(), size);
                    }
                }
            }
            let name = v.get("name").and_then(|x| x.as_str());
            let size = name.and_then(|n| variant_sizes.get(n)).copied();
            let summary = report_summary(&v, size);
            // only a per-size variant can gain a size this way
            if size.is_none() && v.get("sweep_parent").is_some() {
                if let Some(n) = name {
                    pending_sizes.push((out.len(), n.to_string()));
                }
            }
            if let Some(p) = report_queue::Pace::of(&v) {
                pace.push(p);
            }
            out.push(serde_json::json!({
                "name": name,
                "created": v.get("created"),
                "n_flops": v.get("flops").and_then(|f| f.as_array()).map(|a| a.len()),
                "complete": v.get("complete"),
                "lines": is_three_report(&v) || v.get("lines").and_then(|x| x.as_bool()).unwrap_or(false),
                "villain": v.get("villain").and_then(|x| x.get("name")),
                "kind": v.get("kind").and_then(|x| x.as_str()).unwrap_or("report"),
                "sweep_parent": v.get("sweep_parent"),
                "board_sample": v.get("flops").and_then(|f| f.get(0)).and_then(|r| r.get("board")),
                "summary": summary,
            }));
        }
    }
    // sweeps read after their variants: fill in the size the parent names
    for (i, name) in pending_sizes {
        let Some(size) = variant_sizes.get(&name).copied().filter(|s| s.is_finite()) else {
            continue;
        };
        if let Some(summary) = out.get_mut(i).and_then(|e| e.get_mut("summary")) {
            summary["size"] = serde_json::json!(size);
        }
    }
    out.sort_by_key(|v| -(v.get("created").and_then(|c| c.as_i64()).unwrap_or(0)));
    state.report_queue.set_pace(pace);
    out
}

#[derive(Deserialize)]
struct ReportName {
    name: String,
}

async fn report_get(Json(req): Json<ReportName>) -> Result<Json<serde_json::Value>, ApiError> {
    let path = report_path(&req.name).map_err(bad_request)?;
    still_there(&path, &req.name)?;
    let text = std::fs::read_to_string(&path).map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(
        serde_json::from_str(&text).map_err(|e| bad_request(e.to_string()))?,
    ))
}

async fn report_delete(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ReportName>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = report_path(&req.name).map_err(bad_request)?;
    // the run that writes a report needs its folder to the end, and a size
    // sweep those of its sizes too: without one it would stop with an error
    let kept = kept_report(&path);
    let parent = kept.as_ref().and_then(|v| v["sweep_parent"].as_str());
    let written = {
        let run = lock_unpoisoned(&state.report);
        run.running && (run.writes(&req.name) || parent.is_some_and(|p| run.writes(p)))
    };
    if written {
        return Err((
            StatusCode::CONFLICT,
            "this report is still running: stop it before you delete it".into(),
        ));
    }
    delete_variants(&path);
    if let Ok(dir) = report_lines_dir(&req.name) {
        let _ = std::fs::remove_dir_all(dir);
    }
    delete_file(&path)?;
    // a deleted report, or one of a size of it, is not to be opened from memory
    lock_unpoisoned(&state.report_cache).clear();
    Ok(Json(serde_json::json!({"ok": true})))
}

// ----- Range Lab reference charts (local, never bundled; see rangelab.rs) -----

async fn rl_blocking<T: Send + 'static>(
    f: impl FnOnce(&rangelab::Library) -> T + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(move || f(&rangelab::library()))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn rl_summary() -> Result<Json<serde_json::Value>, ApiError> {
    Ok(Json(rl_blocking(|lib| lib.summary()).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RlSituationsRequest {
    tag: String,
    variant: String,
    depth: f64,
}

async fn rl_situations(
    Json(req): Json<RlSituationsRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    Ok(Json(
        rl_blocking(move |lib| lib.situations(&req.tag, &req.variant, req.depth)).await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RlSpotRequest {
    id: usize,
}

async fn rl_spot(Json(req): Json<RlSpotRequest>) -> Result<Json<serde_json::Value>, ApiError> {
    rl_blocking(move |lib| lib.spot(req.id))
        .await?
        .map(Json)
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                "no such pre-solved GTO chart (the data files may have changed; reload the list)"
                    .to_string(),
            )
        })
}

async fn rl_match(
    Json(req): Json<rangelab::MatchRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    Ok(Json(
        rl_blocking(
            move |lib| serde_json::json!({"spot": lib.find(&req).and_then(|id| lib.spot(id))}),
        )
        .await?,
    ))
}

async fn rl_tree(
    Json(req): Json<rangelab::TreeRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    rl_blocking(move |lib| lib.tree(&req))
        .await?
        .map(Json)
        .map_err(bad_request)
}

async fn rl_export(
    Json(req): Json<rangelab::TreeRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    rl_blocking(move |lib| lib.export(&req))
        .await?
        .map(Json)
        .map_err(bad_request)
}

async fn pf_archetypes() -> Json<serde_json::Value> {
    let mut list: Vec<serde_json::Value> = solver::preflop::archetypes_all()
        .into_iter()
        .map(|a| serde_json::json!({"name": a.name, "stats": a.stats, "postflop": a.postflop, "note": a.note}))
        .collect();
    // Separate opt-in entry: no rewrite of the installed source or saved
    // profiles. Derive the unchanged situations from the same measured pool.
    if let Some(mut candidate) = list
        .iter()
        .find(|a| a["name"] == "Data · Ignition · NL10 regular · Pool")
        .cloned()
    {
        if candidate["stats"]["dataset"].is_object() {
            candidate["name"] = serde_json::json!("Data · Ignition · NL10 regular · Contextual v1");
            candidate["stats"]["dataset"]["contextual_reraise"] =
                serde_json::json!(solver::preflop::contextual::MODEL_ID);
            candidate["note"] = serde_json::json!("Experimental contextual re-raise model v1. Uses actual prior entry, raise depth and call price. Retrospective Ignition NL10 evaluation: 9.3% lower log loss, not a win-rate estimate. Supported on 3–6 player tables without antes, with 0.5/1 blinds; other formats retain the existing measured fallback. Opening, vs-limp and single-raise policies stay with the measured pool. Older profiles and saved games are unchanged.");
            list.push(candidate);
        }
    }
    Json(serde_json::json!(list))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PfHeroRequest {
    expected: Option<String>,
    seat: Option<usize>,
}

async fn pf_hero(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PfHeroRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let write = PfWrite::begin(&state, req.expected.as_deref())?;
    let locks = tokio::task::spawn_blocking(move || {
        let mut s = write.solver()?;
        let back_to_table = s.hero.is_some() && req.seat.is_none();
        s.set_hero(req.seat).map_err(bad_request)?;
        // learned realization: the table's play is back, but the flop
        // corrections are still the ones the hero's solve ended with
        if back_to_table {
            s.leaf_settle(true);
        }
        // mirror engine truth (hero mode rewrites the frozen mask)
        let mut st = lock_unpoisoned(&write.status);
        st.hero = s.hero;
        st.frozen = s.seat_frozen.clone();
        st.invalidate_accuracy(s.iteration);
        st.locks.revision += 1;
        st.mirror_trust(&s);
        Ok::<_, ApiError>(st.locks.clone())
    })
    .await
    .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(serde_json::json!({"ok": true, "lock_state": locks})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PfTrustRequest {
    expected: Option<String>,
    /// 0..1, or null to unset the dial (plain hero mode).
    trust: Option<f32>,
}

/// Hero mode's "trust the read" dial: each other seat with a profile plays
/// it with probability `trust` and otherwise adapts to the hero. A new
/// level restarts the hero's average (RE-SOLVE to adapt).
async fn pf_trust(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PfTrustRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let write = PfWrite::begin(&state, req.expected.as_deref())?;
    let out = tokio::task::spawn_blocking(move || {
        let mut s = write.solver()?;
        let before = s.trust();
        s.set_trust(req.trust).map_err(bad_request)?;
        let mut st = lock_unpoisoned(&write.status);
        // Even None <-> 100% changes which seats learn and contribute to
        // the gap, though the hero's average and iteration survive it.
        if s.trust() != before {
            st.invalidate_accuracy(s.iteration);
            st.locks.revision += 1;
        }
        st.trust_readout = None;
        st.mirror_trust(&s);
        Ok::<_, ApiError>(serde_json::json!({
            "ok": true, "trust": s.trust(), "seats": s.trust_seats(), "hero": s.hero, "lock_state": st.locks,
        }))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(out))
}

/// Writes one of the user's files. The one it replaces stays until the new one
/// is there whole: on a full disk it would be lost otherwise.
fn replace_file(path: &std::path::Path, v: &serde_json::Value) -> Result<(), ApiError> {
    let text = serde_json::to_string_pretty(v).map_err(|e| bad_request(e.to_string()))?;
    hands::write_whole(path, &text).map_err(bad_request)
}

/// The files of a folder of such ones (a write that a crash ended leaves
/// another beside them).
fn json_files(dir: &str) -> impl Iterator<Item = std::path::PathBuf> {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    files
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
}

fn profile_path(name: &str) -> Result<std::path::PathBuf, String> {
    let clean: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-' || *c == '_')
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return Err("profile needs a name".into());
    }
    named_file("saves/profiles", clean, "json")
}

async fn pf_profiles_list() -> Json<serde_json::Value> {
    let mut names: Vec<String> = json_files("saves/profiles")
        .filter_map(|p| Some(p.file_stem()?.to_string_lossy().to_string()))
        .collect();
    names.sort();
    Json(serde_json::json!(names))
}

#[derive(Deserialize)]
struct PfProfileSave {
    name: String,
    /// Stored as sent (after checking it IS a SeatProfile): the editor keeps
    /// the HUD stats the ranges were generated from under `stats`, which the
    /// engine's struct doesn't carry — the file must round-trip them.
    profile: serde_json::Value,
}

// Keep the raw JSON (painted ranges and editor-only keys included). Both
// copies of the optional read must be valid before replacing a saved player.
fn check_profile_file(value: &serde_json::Value) -> Result<(), String> {
    use solver::preflop::{validate_fold_to_4bet, SeatProfile};
    let profile: SeatProfile = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    if let Some(response) = profile.response {
        response.validate_vs_4bet()?;
    }
    if let Some(fold) = value.get("stats").and_then(|s| s.get("fold_to_4bet")) {
        let pct = serde_json::from_value(fold.clone()).map_err(|e| format!("fold_to_4bet: {e}"))?;
        validate_fold_to_4bet(pct)?;
    }
    Ok(())
}

async fn pf_profile_save(
    Json(req): Json<PfProfileSave>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = profile_path(&req.name).map_err(bad_request)?;
    check_profile_file(&req.profile)
        .map_err(|e| bad_request(format!("not a valid profile: {e}")))?;
    std::fs::create_dir_all("saves/profiles").map_err(|e| bad_request(e.to_string()))?;
    replace_file(&path, &req.profile)?;
    Ok(Json(serde_json::json!({"ok": true})))
}

#[derive(Deserialize)]
struct PfProfileGet {
    name: String,
}

async fn pf_profile_get(
    Json(req): Json<PfProfileGet>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = profile_path(&req.name).map_err(bad_request)?;
    still_there(&path, &req.name)?;
    let bytes = std::fs::read(&path).map_err(|e| bad_request(e.to_string()))?;
    let v: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| bad_request(e.to_string()))?;
    check_profile_file(&v).map_err(|e| bad_request(format!("saved profile is not valid: {e}")))?;
    Ok(Json(v))
}

// ---- user scenarios (the lab's SET UP THE SCENARIO presets, saved) ----

fn scenario_path(name: &str) -> Result<std::path::PathBuf, String> {
    // "$2/2" is a normal scenario name: slashes and colons become '-' on disk only (the
    // name inside the file is kept verbatim)
    let clean: String = name
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c == ':' {
                '-'
            } else {
                c
            }
        })
        .filter(|c| c.is_alphanumeric() || " -_.,:%$+()".contains(*c))
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return Err("scenario needs a name".into());
    }
    named_file("saves/scenarios", clean, "json")
}

/// Every saved scenario, name + the field values the lab form holds.
async fn pf_scenarios_list() -> Json<serde_json::Value> {
    let mut out: Vec<serde_json::Value> = json_files("saves/scenarios")
        .filter_map(|p| hands::read_json(&p))
        .collect();
    out.sort_by(|a, b| {
        a.get("name")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_lowercase()
            .cmp(
                &b.get("name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_lowercase(),
            )
    });
    Json(serde_json::json!(out))
}

#[derive(Deserialize)]
struct PfScenarioSave {
    name: String,
    scenario: serde_json::Value,
}

async fn pf_scenario_save(
    Json(req): Json<PfScenarioSave>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = scenario_path(&req.name).map_err(bad_request)?;
    if !req.scenario.is_object() {
        return Err(bad_request("scenario must be an object"));
    }
    let mut v = req.scenario;
    v["name"] = serde_json::Value::String(req.name.trim().to_string());
    std::fs::create_dir_all("saves/scenarios").map_err(|e| bad_request(e.to_string()))?;
    replace_file(&path, &v)?;
    Ok(Json(serde_json::json!({"ok": true})))
}

#[derive(Deserialize)]
struct PfScenarioName {
    name: String,
}

async fn pf_scenario_delete(
    Json(req): Json<PfScenarioName>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = scenario_path(&req.name).map_err(bad_request)?;
    delete_file(&path)?;
    Ok(Json(serde_json::json!({"ok": true})))
}

async fn pf_node(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PfPathRequest>,
) -> Result<Json<PfPublished<solver::preflop::PreflopNodeView>>, ApiError> {
    let (solver, _, status) = pf_session(&state)?;
    let view = tokio::task::spawn_blocking(move || {
        let s = pf_solver_lock(&solver);
        let mut result = s.node_view(&req.path)?;
        if let Some(note) = result.history.iter().find_map(|h| h.strategy_note.clone()) {
            result.strategy_note = Some(note);
            result.strategy = None;
            result.exportable = false;
            result.exportable3 = false;
        }
        let publication = lock_unpoisoned(&status).publication();
        Ok::<_, String>(PfPublished {
            result,
            publication,
        })
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    Ok(Json(view))
}

/// EVs at a preflop decision for every hand class of the seat to act, in bb
/// from the deal on (`PreflopSolver::measured_node_evs_for`). `evs` is what
/// each action is worth, `na x 169`, action-major like `strategy`: My Hands
/// prices a played action with it (passing `"hands": false` to skip the
/// per-hand array). `hand` (169, null when `"hands": false`) is what each class
/// makes as the chart plays it, null where there is none: the EV view of the
/// lab's grid. `zero` (169) is what giving the hand up leaves each class, which
/// the grid counts from. `note` says why when no class has an EV, `publication`
/// which strategy it is about. With `"give_way": true` the reply is null when
/// something else wanted the game meanwhile.
async fn pf_action_evs(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PfActionEvsRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (solver, _, status) = pf_session(&state)?;
    tokio::task::spawn_blocking(move || {
        // the solver lock first, as every reader of a game that may be solving
        PF_ASIDE.fetch_add(req.give_way as usize, Ordering::SeqCst);
        let mut s = pf_solver_lock(&solver);
        PF_ASIDE.fetch_sub(req.give_way as usize, Ordering::SeqCst);
        // check idle and snapshot publication under one lock before computing:
        // a concurrent RE-SOLVE bumps status.locks.revision before waiting on `solver`
        let publication = {
            let st = lock_unpoisoned(&status);
            st.check_idle(None)?;
            st.publication()
        };
        let evs = if req.give_way {
            let Some(out) = s
                .chart_evs(&req.path, req.hands, || {
                    PF_WAITERS.load(Ordering::SeqCst) > PF_ASIDE.load(Ordering::SeqCst)
                })
                .map_err(bad_request)?
            else {
                return Ok(Json(serde_json::Value::Null));
            };
            out
        } else {
            s.measured_node_evs_for(&req.path, req.hands)
                .map_err(bad_request)?
        };
        let zero = req
            .hands
            .then(|| s.give_up_values(&req.path, &evs.actions))
            .transpose()
            .map_err(bad_request)?;
        Ok(Json(serde_json::json!({
            "zero": zero,
            "evs": evs.actions,
            "hand": req.hands.then_some(evs.hands),
            "note": evs.note,
            "iteration": s.iteration,
            "publication": publication,
        })))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
}

async fn pf_export(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PfPathRequest>,
) -> Result<Json<PfPublished<solver::preflop::PreflopExport>>, ApiError> {
    let (solver, _, status) = pf_session(&state)?;
    let app = state.clone();
    let out = tokio::task::spawn_blocking(move || {
        let s = pf_solver_lock(&solver);
        let view = s.node_view(&req.path)?;
        if let Some(note) = view.history.iter().find_map(|h| h.strategy_note.clone()) {
            return Err(note);
        }
        let result = s.export_spot(&req.path)?;
        // with SHARE SOLVES on, remember what the Lab handed over: only a
        // spot built from it, untouched, is ever shared
        share::note_export(&app.share, &s, &req.path);
        let publication = lock_unpoisoned(&status).publication();
        Ok(PfPublished {
            result,
            publication,
        })
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    Ok(Json(out))
}

async fn pf_export3(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PfPathRequest>,
) -> Result<Json<PfPublished<solver::preflop::PreflopExport3>>, ApiError> {
    let (solver, _, status) = pf_session(&state)?;
    let out = tokio::task::spawn_blocking(move || {
        let s = pf_solver_lock(&solver);
        let view = s.node_view(&req.path)?;
        if let Some(note) = view.history.iter().find_map(|h| h.strategy_note.clone()) {
            return Err(note);
        }
        let result = s.export_spot_3way(&req.path)?;
        let publication = lock_unpoisoned(&status).publication();
        Ok::<_, String>(PfPublished {
            result,
            publication,
        })
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    Ok(Json(out))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExploitRequest {
    path: Vec<PathStep>,
    /// 0 = OOP, 1 = IP: the player whose best response to compute.
    exploiter: u8,
}

async fn exploit_view(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExploitRequest>,
) -> Result<Json<solver::query::ExploitView>, ApiError> {
    let solver = {
        let guard = lock_unpoisoned(&state.session);
        guard
            .as_ref()
            .map(|s| s.solver.clone())
            .ok_or_else(|| bad_request("no spot built yet"))?
    };
    let view = tokio::task::spawn_blocking(move || {
        let s = browse_lock(&solver);
        s.exploit_view(&req.path, req.exploiter as usize)
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    Ok(Json(view))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LockRequest {
    path: Vec<PathStep>,
    /// How to build the lock: freeze / range frequencies / per-hand edits.
    mode: solver::query::LockMode,
    #[serde(default)]
    label: String,
    /// Also freeze (lock as solved) every unlocked earlier decision on the
    /// line, so a re-solve can't shift the play leading up to this lock.
    #[serde(default)]
    lock_path: bool,
    /// Like `lock_path`, but only the earlier decisions of the player being
    /// locked: how that player gets here stays as solved, the other player's
    /// earlier play stays free to answer the lock. Wins over `lock_path`.
    #[serde(default)]
    lock_path_own: bool,
}

/// The session's postflop solver and its lock generation counter.
fn session_solver(
    state: &AppState,
) -> Result<(Arc<Mutex<Solver>>, Arc<std::sync::atomic::AtomicU64>), ApiError> {
    let guard = lock_unpoisoned(&state.session);
    guard
        .as_ref()
        .map(|s| (s.solver.clone(), s.lock_gen.clone()))
        .ok_or_else(|| bad_request("no spot built yet"))
}

/// Let the solver pick up the edits and cancel comparisons, including a
/// worker waiting for another process's turn on the card. A late edit
/// from a spot just closed must not end work on the new one.
fn note_lock_edit(state: &AppState, lock_gen: &Arc<std::sync::atomic::AtomicU64>) {
    let session = lock_unpoisoned(&state.session);
    lock_gen.fetch_add(1, Ordering::Relaxed);
    if session
        .as_ref()
        .is_some_and(|s| Arc::ptr_eq(&s.lock_gen, lock_gen))
    {
        state.resize.forget();
    }
}

/// History label for a lock request: what it did, then where.
fn lock_edit_label(mode: &solver::query::LockMode, at: &str, frozen: usize) -> String {
    use solver::query::LockMode;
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

async fn lock_node(
    State(state): State<Arc<AppState>>,
    Json(req): Json<LockRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (frozen, history) = subgame_api::edit(&state, move |s| {
        let at = if req.label.is_empty() {
            s.path_description(&req.path)?
        } else {
            req.label.clone()
        };
        let frozen = s.record_lock_edit(|s| {
            let frozen = if req.lock_path_own {
                // the target first: a refused lock leaves nothing frozen
                s.lock_node(&req.path, req.mode.clone(), at.clone())?;
                s.freeze_own_line(&req.path, &at)?
            } else {
                s.lock_node_on_line(&req.path, req.mode.clone(), at.clone(), req.lock_path)?
            };
            Ok((frozen, lock_edit_label(&req.mode, &at, frozen)))
        })?;
        Ok::<_, String>((frozen, s.lock_history()))
    })
    .await?;
    clear_trust_readout(&state);
    Ok(Json(
        serde_json::json!({"ok": true, "frozen": frozen, "history": history}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FitRequest {
    path: Vec<PathStep>,
    /// Target overall frequency per action (normalized like a Range lock).
    freqs: Vec<f32>,
    #[serde(default)]
    label: String,
    /// Also freeze every unlocked earlier decision on the line first.
    #[serde(default)]
    lock_path: bool,
    /// Like `lock_path`, but only the fitted player's own earlier decisions.
    #[serde(default)]
    lock_path_own: bool,
}

/// Start a least-exploitable (full) fit at a node. The next solve steers the
/// node onto the targets and locks the result when it ends; frozen line
/// decisions and a replaced lock are one undoable edit.
async fn start_fit(
    State(state): State<Arc<AppState>>,
    Json(req): Json<FitRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (frozen, fits, history) = subgame_api::edit(&state, move |s| {
        let at = if req.label.is_empty() {
            s.path_description(&req.path)?
        } else {
            req.label.clone()
        };
        let fit_label = format!("{at} (least exploitable)");
        let frozen = s.record_lock_edit(|s| {
            let frozen = if req.lock_path_own {
                s.freeze_own_line(&req.path, &fit_label)?
            } else if req.lock_path {
                s.freeze_line(&req.path, &fit_label)?
            } else {
                0
            };
            s.add_fit(&req.path, &req.freqs, fit_label.clone())?;
            let line = match frozen {
                0 => String::new(),
                1 => " (+1 earlier decision frozen)".to_string(),
                n => format!(" (+{n} earlier decisions frozen)"),
            };
            Ok((frozen, format!("Start least-exploitable fit · {at}{line}")))
        })?;
        Ok::<_, String>((frozen, s.fits_view(), s.lock_history()))
    })
    .await?;
    lock_unpoisoned(&state.status).fits = fits.clone();
    Ok(Json(
        serde_json::json!({"ok": true, "frozen": frozen, "fits": fits, "history": history}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FitCancelRequest {
    /// The fit to drop; None drops every running fit.
    #[serde(default)]
    path: Option<Vec<PathStep>>,
}

async fn cancel_fit(
    State(state): State<Arc<AppState>>,
    Json(req): Json<FitCancelRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (removed, fits) = subgame_api::edit(&state, move |s| {
        let removed = match &req.path {
            Some(p) => s.remove_fit(p)? as usize,
            None => s.clear_fits(),
        };
        Ok::<_, String>((removed, s.fits_view()))
    })
    .await?;
    lock_unpoisoned(&state.status).fits = fits.clone();
    Ok(Json(
        serde_json::json!({"ok": true, "removed": removed, "fits": fits}),
    ))
}

async fn list_fits(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<solver::fit::FitView>>, ApiError> {
    let (solver, _) = session_solver(&state)?;
    let fits = tokio::task::spawn_blocking(move || browse_lock(&solver).fits_view())
        .await
        .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(fits))
}

async fn unlock_node(
    State(state): State<Arc<AppState>>,
    Json(req): Json<NodeRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (removed, history) = subgame_api::edit(&state, move |s| {
        let label = format!("Unlock · {}", s.path_description(&req.path)?);
        let removed = s.record_lock_edit(|s| Ok((s.unlock_node(&req.path)?, label)))?;
        Ok::<_, String>((removed, s.lock_history()))
    })
    .await?;
    clear_trust_readout(&state);
    Ok(Json(
        serde_json::json!({"ok": true, "removed": removed, "history": history}),
    ))
}

async fn lock_history(
    State(state): State<Arc<AppState>>,
) -> Result<Json<solver::LockHistoryView>, ApiError> {
    let (solver, _) = session_solver(&state)?;
    let view = tokio::task::spawn_blocking(move || browse_lock(&solver).lock_history())
        .await
        .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(view))
}

/// Undo (or redo) the most recent lock edit. `label` names the edit
/// stepped over; null when there was nothing to step.
async fn lock_history_step(
    state: Arc<AppState>,
    undo: bool,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (label, history) = subgame_api::edit_if_changed(&state, move |s| {
        let label = if undo {
            s.undo_lock_edit()?
        } else {
            s.redo_lock_edit()?
        };
        let changed = label.is_some();
        Ok(((label, s.lock_history()), changed))
    })
    .await?;
    if label.is_some() {
        clear_trust_readout(&state);
    }
    Ok(Json(
        serde_json::json!({"ok": true, "label": label, "history": history}),
    ))
}

async fn lock_undo(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    lock_history_step(state, true).await
}

async fn lock_redo(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    lock_history_step(state, false).await
}

/// Every lock with its place in the tree and what it makes the range do:
/// the list of locks the Browse tab shows.
async fn list_locks_detail(
    State(state): State<Arc<AppState>>,
) -> Result<Json<solver::LocksView>, ApiError> {
    let (solver, _) = session_solver(&state)?;
    let view = tokio::task::spawn_blocking(move || browse_lock(&solver).locks_view())
        .await
        .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(view))
}

/// Remove every lock (and running fit) as one undoable edit.
async fn clear_locks(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (removed, fits, history) = subgame_api::edit(&state, move |s| {
        let removed =
            s.record_lock_edit(|s| Ok((s.clear_all_locks(), "Clear all locks".to_string())))?;
        Ok::<_, String>((removed, s.fits_view(), s.lock_history()))
    })
    .await?;
    lock_unpoisoned(&state.status).fits = fits;
    clear_trust_readout(&state);
    Ok(Json(
        serde_json::json!({"ok": true, "removed": removed, "history": history}),
    ))
}

async fn list_locks(State(state): State<Arc<AppState>>) -> Result<Json<Vec<String>>, ApiError> {
    let solver = {
        let guard = lock_unpoisoned(&state.session);
        guard
            .as_ref()
            .map(|s| s.solver.clone())
            .ok_or_else(|| bad_request("no spot built yet"))?
    };
    let locks = tokio::task::spawn_blocking(move || {
        let s = browse_lock(&solver);
        s.list_locks()
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(locks))
}

async fn runouts(
    State(state): State<Arc<AppState>>,
    Json(req): Json<NodeRequest>,
) -> Result<Json<solver::query::RunoutsReport>, ApiError> {
    let solver = {
        let guard = lock_unpoisoned(&state.session);
        guard
            .as_ref()
            .map(|s| s.solver.clone())
            .ok_or_else(|| bad_request("no spot built yet"))?
    };
    let report = tokio::task::spawn_blocking(move || {
        let mut s = browse_lock(&solver);
        s.ensure_symmetric();
        s.runouts(&req.path)
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    Ok(Json(report))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandRunoutsRequest {
    path: Vec<PathStep>,
    /// Whose hand it is: 0 acts first, 1 last.
    player: usize,
    /// "AsKs", in any order.
    hand: String,
    /// Read the play from before the locks, not the solve.
    #[serde(default)]
    without_locks: bool,
}

/// One hand on every turn and river card that can still come.
async fn hand_runouts(
    State(state): State<Arc<AppState>>,
    Json(req): Json<HandRunoutsRequest>,
) -> Result<Json<solver::hand_runouts::HandRunoutsView>, ApiError> {
    // three and four players have solvers of their own, and then this is empty
    let (solver, _) = session_solver(&state)
        .map_err(|_| bad_request("one hand on every runout needs a two-player spot"))?;
    let view = tokio::task::spawn_blocking(move || {
        let look = |s: &mut Solver| s.hand_runouts(&req.path, req.player, &req.hand);
        let mut s = browse_lock(&solver);
        match req.without_locks {
            true => s.without_locks(look).ok_or(GONE)?,
            false => look(&mut s),
        }
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    Ok(Json(view))
}

#[derive(Deserialize)]
struct ParseRangeRequest {
    text: String,
}

#[derive(Serialize)]
struct ParseRangeResponse {
    weights: Vec<f32>,
    combos: f32,
    compact: String,
}

async fn parse_range(
    Json(req): Json<ParseRangeRequest>,
) -> Result<Json<ParseRangeResponse>, ApiError> {
    let range = Range::parse(&req.text).map_err(bad_request)?;
    Ok(Json(ParseRangeResponse {
        combos: range.num_combos(),
        compact: range.to_string_compact(),
        weights: range.weights,
    }))
}

// ---------------------------------------------------------------------------
// Save / load
// ---------------------------------------------------------------------------

fn saves_dir() -> std::path::PathBuf {
    let dir = std::path::PathBuf::from("saves");
    std::fs::create_dir_all(&dir).ok();
    dir
}

/// The name of a postflop save, for two players or for three, without the
/// characters a file name cannot have. Letters are letters in any alphabet.
fn clean_save_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_' || *c == ' ' || *c == '.')
        .collect();
    // (dots stay: the page asks "overwrite it?" by this very name)
    clean.trim().to_string()
}

fn sanitize_name(name: &str) -> Result<String, ApiError> {
    let clean = clean_save_name(name);
    if clean.is_empty() {
        return Err(bad_request("invalid save name"));
    }
    solve_path(&clean)?;
    Ok(clean)
}

/// The file of a two-player save, by its clean name.
fn solve_path(name: &str) -> Result<std::path::PathBuf, ApiError> {
    named_file(saves_dir(), name, "gto").map_err(bad_request)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveRequest {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PositionsRequest {
    /// `[first to act, last to act]`; null or two empty names clears them.
    positions: Option<[String; 2]>,
}

/// Name the two players of the spot that is loaded (BB, BTN, ...). The names
/// are labels: the tree and the solve are untouched, so this works on a
/// finished or a running solve alike. They live with the session's spot
/// request (the page reads them from `/api/status`) and go into its saves.
async fn set_positions(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PositionsRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let positions = clean_positions(req.positions);
    let solver = {
        let mut status = lock_unpoisoned(&state.status);
        let spot = status
            .spot_request
            .as_mut()
            .ok_or_else(|| bad_request("no spot built yet"))?;
        spot.positions = positions.clone();
        drop(status);
        lock_unpoisoned(&state.session)
            .as_ref()
            .map(|s| s.solver.clone())
    };
    if let Some(solver) = solver {
        let pos = positions.clone();
        tokio::task::spawn_blocking(move || {
            browse_lock(&solver).positions = pos;
        })
        .await
        .map_err(|e| bad_request(e.to_string()))?;
    }
    Ok(Json(serde_json::json!({ "positions": positions })))
}

async fn save_solve(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SaveRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // While a GPU solve is running, the CPU-side arenas hold the last full
    // checkpoint (they refresh every 4th check), so a save now would
    // checkpoint stale data. Stop first to force a final sync.
    if lock_unpoisoned(&state.status).busy() {
        return Err((
            StatusCode::CONFLICT,
            "stop the solve before saving (mid-solve saves can checkpoint stale data)".to_string(),
        ));
    }
    let name = sanitize_name(&req.name)?;
    let solver = {
        let guard = lock_unpoisoned(&state.session);
        guard
            .as_ref()
            .map(|s| s.solver.clone())
            .ok_or_else(|| bad_request("no spot built yet"))?
    };
    let path = solve_path(&name)?;
    let writing = saves::writing(&path);
    let path_str = path.to_str().unwrap().to_string();
    // the position names and the measured accuracy live with the session
    let (positions, measured) = {
        let st = lock_unpoisoned(&state.status);
        let names = (st.spot_request.as_ref()).and_then(|spot| spot.positions.clone());
        (
            names,
            st.history.last().map(|h| (h.iteration, h.exploit_pct)),
        )
    };
    let app = state.clone();
    tokio::task::spawn_blocking(move || {
        let _writing = writing;
        let mut s = browse_lock(&solver);
        if lock_unpoisoned(&app.status).busy() {
            return Err((
                StatusCode::CONFLICT,
                "stop the solve before saving (mid-solve saves can checkpoint stale data)"
                    .to_string(),
            ));
        }
        s.positions = positions;
        // the accuracy only while it is true of what is saved
        let measured = measured.filter(|m| m.0 == s.iteration && !s.locks_moved());
        s.save_small(&path_str, measured.map(|m| m.1))
            .map_err(bad_request)
    })
    .await
    .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(serde_json::json!({"ok": true})))
}

/// Match the loader's known header fields before replacing a live session;
/// unknown future fields are still ignored.
#[derive(Deserialize)]
struct SaveHeaderPeek {
    config: SpotConfig,
    #[allow(dead_code)]
    iteration: u32,
    /// Typed here only so peek rejects a malformed value; `Solver::load`
    /// applies it. Anything load can refuse must fail in the peek, or the
    /// validate-then-swap path drops the current session for a bad file.
    #[serde(default)]
    #[allow(dead_code)]
    algo: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    use_isomorphism: Option<bool>,
    #[serde(default)]
    locks: Vec<(u32, Vec<f32>)>,
    #[serde(default)]
    lock_labels: Vec<(u32, String)>,
    #[serde(default)]
    model: Option<solver::query::PlayerModel>,
    #[serde(default)]
    trust: Option<solver::save::SavedTrust>,
    #[serde(default)]
    free_villain: Option<usize>,
    /// Small saves only.
    #[serde(default)]
    exploit_pct: Option<f64>,
    #[serde(default)]
    shape: Option<[u64; 3]>,
    #[serde(default)]
    without_locks: Option<solver::without_locks::SavedPlay>,
}

/// A vetted save: its rebuilt spot, the player whose free version ("trust the
/// read") the file holds beside the play of the two, and what only a small one
/// has: the accuracy it was saved with (percent of the pot), and maybe the play
/// from before its locks.
struct PeekedSave {
    spot: Spot,
    free_villain: Option<usize>,
    small: bool,
    exploit_pct: Option<f64>,
    without_locks: bool,
}

/// Validate a .gto save WITHOUT allocating solver arenas: file exists, magic
/// matches, header JSON and config parse, the spot rebuilds (LENIENT, under
/// the tree node budget — vetting must match the real lenient load path so
/// pre-fix saves with a raise-only token in a bet list still pass), the lock
/// section is well-formed for that tree, every arena section's recorded
/// length matches the rebuilt tree, and the file actually contains all the
/// bytes (a small save: that every block is there and undamaged). Returns the
/// rebuilt spot so the caller can size-check it against the memory cap. The
/// real load re-reads the file afterwards.
fn peek_save(path: &str, cap_mb: f64, storage: Storage) -> Result<PeekedSave, String> {
    use std::io::{Read, Seek, SeekFrom};
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let file_len = file.metadata().map_err(|e| e.to_string())?.len();
    let mut r = std::io::BufReader::new(file);
    let mut magic = [0u8; 10];
    r.read_exact(&mut magic).map_err(|e| e.to_string())?;
    if !solver::save::known_magic(&magic) {
        return Err("not a solver save file".to_string());
    }
    let mut header_line = Vec::new();
    loop {
        let mut b = [0u8; 1];
        r.read_exact(&mut b)
            .map_err(|_| "file truncated (unterminated header)".to_string())?;
        if b[0] == b'\n' {
            break;
        }
        header_line.push(b[0]);
    }
    let header: SaveHeaderPeek =
        serde_json::from_slice(&header_line).map_err(|e| format!("bad header: {e}"))?;
    // The real loader refuses an unknown engine tag; do it here, while the
    // current session still exists.
    if let Some(tag) = &header.algo {
        Algorithm::parse(tag).map_err(|e| format!("bad header: {e}"))?;
    }
    if let Some(model) = &header.model {
        model.validate().map_err(|e| format!("bad header: {e}"))?;
    }
    let node_cap = node_budget(cap_mb, &header.config, storage);
    // a save without the shape switch predates the check-through fix (the
    // loader in solver::save does the same): rebuild it the way it was built
    let mut config = header.config;
    config
        .tree
        .carry_aggressor_through_checks
        .get_or_insert(true);
    config.tree.single_action_rows.get_or_insert(true);
    config.tree.old_chip_limit.get_or_insert(true);
    let spot = Spot::new_lenient_with_limit(config, Some(node_cap))?;
    // Malformed lock entries would panic at the first query once installed:
    // refuse them HERE, while the current session (and its unsaved solve)
    // still exists — load_with_storage validates too, but by then the old
    // session is already gone.
    solver::save::validate_locks(&spot, &header.locks)
        .map_err(|e| format!("bad lock section: {e}"))?;
    solver::save::validate_lock_labels(&spot, &header.locks, &header.lock_labels)
        .map_err(|e| format!("bad lock_labels section: {e}"))?;
    let free_villain = solver::save::validate_trust(
        &magic,
        &spot,
        &header.lock_labels,
        header.trust,
        header.free_villain,
    )
    .map_err(|e| format!("bad header: {e}"))?;
    if solver::save::is_small(&magic) {
        let without_locks = header.without_locks.is_some_and(|play| play.is_kept());
        let free = free_villain.is_some();
        solver::save::check_small(&spot, header.shape, free, without_locks, &mut r)?;
        return Ok(PeekedSave {
            spot,
            free_villain,
            small: true,
            exploit_pct: header.exploit_pct,
            without_locks,
        });
    }
    // Four arena sections (regrets x2, strategy x2) and the free villain's two
    // if the file has him, each length-prefixed:
    // verify the recorded lengths and the total file size, so a truncated or
    // config-mismatched save is refused BEFORE the current session is lost.
    let mut pos = r.stream_position().map_err(|e| e.to_string())?;
    let sections = [0, 1, 0, 1].into_iter();
    for p in sections.chain(free_villain.into_iter().flat_map(|v| [v, v])) {
        let mut len_bytes = [0u8; 8];
        r.read_exact(&mut len_bytes)
            .map_err(|_| "file truncated (missing arena)".to_string())?;
        let len = u64::from_le_bytes(len_bytes);
        let expected = spot.tree.data_size[p];
        if len != expected {
            return Err(format!(
                "arena size mismatch: file {len}, expected {expected} (tree config changed?)"
            ));
        }
        pos += 8 + len * 4;
        r.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
    }
    if pos > file_len {
        return Err(format!(
            "file truncated ({file_len} bytes, arenas need {pos})"
        ));
    }
    Ok(PeekedSave {
        spot,
        free_villain,
        small: false,
        exploit_pct: None,
        without_locks: false,
    })
}

async fn load_solve(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SaveRequest>,
) -> Result<Json<TreeInfo>, ApiError> {
    let name = sanitize_name(&req.name)?;
    let path = solve_path(&name)?;
    let reading = saves::reading(&path);
    still_there(&path, &name)?;
    let path_str = path
        .to_str()
        .ok_or_else(|| bad_request("bad path"))?
        .to_string();

    // Validate-then-swap: fully vet the save (and enforce the same memory
    // cap the build path enforces) BEFORE dropping the current session, so a
    // missing/corrupt/oversized file can't destroy unsaved work. Only the
    // probe spot (tree, no arenas) coexists with the old session; the loaded
    // arenas are allocated after the old ones are freed.
    let storage = storage_policy().budget_storage();
    let cap_mb = mem_cap_mb()
        + old_arena_credit_mb(&state)
        + multiway_api::arena_credit_mb()
        + multiway4_api::arena_credit_mb();
    let probe_path = path_str.clone();
    let probe = tokio::task::spawn_blocking(move || peek_save(&probe_path, cap_mb, storage))
        .await
        .map_err(|e| bad_request(e.to_string()))?
        .map_err(bad_request)?;
    let entries = probe.spot.tree.data_size;
    let arenas_mb = probe.spot.arena_bytes_for(storage) as f64 / 1e6;
    // the free villain's two arenas are as large as that player's own
    let free_mb = (probe.free_villain).map_or(0.0, |v| {
        arenas_mb * entries[v] as f64 / (entries[0] + entries[1]).max(1) as f64
    });
    let probe_arena_mb = arenas_mb + free_mb;
    // Gate on the loader's true PEAK, not the steady-state arena size:
    // load_with_storage allocates all the arenas up front, then decodes each
    // section through a transient vec![0f32; data_size[p]] staging buffer
    // while the arenas are fully resident, so the peak is arenas + the larger
    // player's section as f32 (worst under Compressed, where one section's
    // staging is roughly half the whole arena footprint). Gating the steady
    // state alone admits saves that thrash into swap mid-load — after the old
    // session is already gone. (A small save is unpacked into the arenas.)
    let staging_mb = match probe.small {
        true => 0.0,
        false => entries[0].max(entries[1]) as f64 * 4.0 / 1e6,
    };
    let (exploit_pct, in_file) = (probe.exploit_pct, probe.without_locks);
    let peak_mb = probe_arena_mb + staging_mb;
    if peak_mb > cap_mb {
        return Err(bad_request(format!(
            "save too large to load ({probe_arena_mb:.0} MB of solver data \
             + {staging_mb:.0} MB load staging = {peak_mb:.0} MB peak, cap {cap_mb:.0} MB); \
             set SOLVER_MEM_MB to override"
        )));
    }
    drop(probe); // free the probe tree before the real load rebuilds it

    #[cfg(test)]
    let _mw = multiway_api::MW_TEST_LOCK.lock().await;
    replace_postflop(state, move |app, old| {
        let _reading = reading;
        drop(old);
        let room = |bytes| probe_arena_mb + bytes as f64 / 1e6 <= cap_mb;
        let mut solver = Solver::load_with_room(&path_str, storage, room)?;
        solver.positions = clean_positions(solver.positions.take());
        let solver = Arc::new(Mutex::new(solver));
        Ok(install_solved(app, solver, exploit_pct, in_file))
    })
    .await
}

/// Make a finished solve the open spot. `exploit_pct`: its accuracy (% of the
/// pot), if it is known. `in_file`: it was saved with its play from before the
/// locks.
fn install_solved(
    app: &Arc<AppState>,
    solver: Arc<Mutex<Solver>>,
    exploit_pct: Option<f64>,
    in_file: bool,
) -> TreeInfo {
    let (info, status) = {
        let s = lock_unpoisoned(&solver);
        let spot = &s.spot;
        let info = tree_info(&s);
        let mut spot_request = spot_request_from_config(&spot.config);
        if let Some(req) = spot_request.as_mut() {
            req.positions = s.positions.clone();
        }
        let pct = exploit_pct.unwrap_or(0.0);
        let status = StatusInfo {
            state: "done".to_string(),
            iteration: s.iteration,
            exploit_pct: pct,
            exploit_chips: pct / 100.0 * spot.tree.config.starting_pot,
            history: (exploit_pct.map(|pct| HistoryPoint::now(s.iteration, pct)))
                .into_iter()
                .collect(),
            tree: Some(info.clone()),
            spot_request,
            trust: s.trust(),
            without_locks: without_locks::opened(&*s, in_file),
            ..Default::default()
        };
        (info, status)
    };
    let session = Session {
        solver,
        stop: Arc::new(AtomicBool::new(false)),
        worker: None,
        lock_gen: Arc::new(std::sync::atomic::AtomicU64::new(0)),
    };
    install_session(app, session, status);
    info
}

fn sizes_to_string(sizes: &[solver::tree::BetSize]) -> String {
    sizes
        .iter()
        .map(|s| match s {
            solver::tree::BetSize::PotPct(p) => format!("{p}"),
            solver::tree::BetSize::PrevMult(m) => format!("{m}x"),
            solver::tree::BetSize::AllIn => "a".to_string(),
            solver::tree::BetSize::Geometric(n, most) => {
                let streets = if *n > 0 { n.to_string() } else { String::new() };
                let most = most.map_or(String::new(), |p| p.to_string());
                format!("{streets}e{most}")
            }
            solver::tree::BetSize::AllInUpTo(p) => format!("a{p}"),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn spot_request_from_config(config: &SpotConfig) -> Option<SpotRequest> {
    let t = &config.tree;
    let conv = |s: &[StreetSizing; 3]| -> Vec<SizesRequest> {
        s.iter()
            .map(|x| SizesRequest {
                bet: sizes_to_string(&x.bet),
                raise: sizes_to_string(&x.raise),
                donk: sizes_to_string(&x.donk),
            })
            .collect()
    };
    Some(SpotRequest {
        board: config.board.clone(),
        range_oop: config.range_oop.clone(),
        range_ip: config.range_ip.clone(),
        starting_pot: t.starting_pot,
        effective_stack: t.effective_stack,
        rake_pct: t.rake_pct * 100.0,
        rake_cap: t.rake_cap,
        allin_threshold: t.allin_threshold * 100.0,
        add_allin: t.add_allin,
        max_raises: t.max_raises,
        oop: conv(&t.oop),
        ip: conv(&t.ip),
        icm: t.icm.clone(),
        side_gains: t.side_gains.clone(),
        seven_deuce: t.seven_deuce,
        positions: None, // names are not part of the config; the caller adds them
    })
}

async fn get_presets() -> Json<serde_json::Value> {
    Json(serde_json::json!([
        {
            "name": "BTN open (~44%)",
            "range": "22+,A2s+,K5s+,Q7s+,J7s+,T7s+,96s+,86s+,75s+,64s+,54s,43s,A2o+,K9o+,Q9o+,J9o+,T8o+,98o,87o"
        },
        {
            "name": "BB defend vs BTN open",
            "range": "55-22,A8s-A2s,K9s-K2s,Q9s-Q4s,J9s-J6s,T9s-T6s,98s-95s,87s-84s,76s-74s,65s-63s,54s-52s,43s,42s,32s,AJo-A2o,KTo-K8o,QTo-Q8o,JTo-J8o,T9o-T8o,98o,87o,76o,65o"
        },
        {
            "name": "CO open (~30%)",
            "range": "22+,A2s+,K8s+,Q9s+,J9s+,T8s+,97s+,86s+,76s,65s,54s,A8o+,A5o,KTo+,QTo+,JTo,T9o"
        },
        {
            "name": "UTG open (~18%)",
            "range": "44+,A5s-A2s,ATs+,KTs+,QTs+,JTs,T9s,98s,87s,76s,AJo+,KQo"
        },
        {
            "name": "3-bettor (BB vs BTN 3bet)",
            "range": "99+,AJs+,KQs,A5s-A4s,KJs,QJs,JTs,T9s,AQo+,76s,65s"
        },
        {
            "name": "BTN call vs BB 3bet",
            "range": "JJ-22,AQs-A9s,A5s-A4s,KTs+,QTs+,J9s+,T8s+,97s+,87s,76s,65s,54s,AQo-AJo,KQo"
        },
        {
            "name": "Polarized river example",
            "range": "AA,KK,A5s-A2s"
        },
        {
            "name": "Condensed river example",
            "range": "QQ-88,AJs-A9s,KQs,KJs"
        }
    ]))
}

// ---------------------------------------------------------------------------

/// SMT hurts this memory-bound workload, so solve with one thread per physical
/// core, and never with more than this process may use (a container or an
/// affinity mask can allow fewer). A processor without SMT, such as Apple
/// silicon, uses every core.
fn default_threads(physical: usize, available: usize) -> usize {
    physical.min(available).max(1)
}

fn init_rayon() {
    let threads = std::env::var("SOLVER_THREADS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or_else(|| {
            default_threads(
                num_cpus::get_physical(),
                std::thread::available_parallelism().map_or(8, |n| n.get()),
            )
        });
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_global()
        .ok();
    println!("solver threads: {threads}");
}

/// The installed app (crates/desktop) starts this server and holds the other
/// end of its standard input. That end closes when the app quits, or is ended,
/// so no server stays behind without an icon to close it. A server does the
/// same with its second run (`card_ready`).
fn end_with_the_app() {
    std::thread::spawn(|| {
        std::io::copy(&mut std::io::stdin(), &mut std::io::sink()).ok();
        std::process::exit(0);
    });
}

/// AMD's libraries can end the program that calls them, and with it what the
/// user has not saved. So another run of this one, which ends in here, tries
/// all that is new to a card or a driver first (`solver::hip::apart`).
#[cfg(feature = "rocm")]
fn try_amd_card_apart() {
    const WORD: &str = "--try-amd-card";
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some(WORD) {
        solver::hip::apart::run(args);
    }
    solver::hip::apart::try_first(WORD, "cache/amd_card_tried.txt".into());
}

/// Resolve the HTTP listen address from `GTOPEN_HOST` (an IPv4/IPv6 literal,
/// loopback by default) and `PORT`. Hostnames are rejected: resolving one can
/// yield several addresses, and the loopback default already covers
/// `localhost`.
fn bind_addr(host: Option<&str>, port: u16) -> Result<SocketAddr, String> {
    let host = host
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .unwrap_or("127.0.0.1");
    let ip: IpAddr = host.parse().map_err(|_| {
        format!("GTOPEN_HOST={host:?} is not an IP address (use an IPv4 or IPv6 literal)")
    })?;
    Ok(SocketAddr::new(ip, port))
}

/// Use a reachable loopback URL for wildcard listeners without assuming that
/// an IPv6 socket also accepts IPv4 connections (it does not on Windows).
fn browser_addr(mut addr: SocketAddr) -> SocketAddr {
    if addr.ip().is_unspecified() {
        addr.set_ip(match addr.ip() {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
        });
    }
    addr
}

#[cfg(feature = "gpu")]
fn write_card_programs() {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("--write-card-programs") {
        return;
    }
    let folder = args.next().expect("the folder to write to");
    let families: Vec<u32> = args
        .map(|a| a.parse().expect("a card family, such as 75"))
        .collect();
    match solver::gpu::programs::write(folder.as_ref(), &families) {
        Ok(n) => println!("{n} card programs in {folder}"),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
    std::process::exit(0);
}

#[tokio::main]
async fn main() {
    #[cfg(feature = "gpu")]
    {
        write_card_programs();
        card_ready::run_if_asked();
    }
    // (before all else: that other run is to do nothing more)
    #[cfg(feature = "rocm")]
    try_amd_card_apart();
    if solver::files::installed() {
        end_with_the_app();
    }
    init_rayon();
    let state = Arc::new(AppState {
        session: Mutex::new(None),
        opened: Default::default(),
        ending: Mutex::new(()),
        discard_solve: AtomicBool::new(false),
        status: Mutex::new(StatusInfo {
            state: "idle".to_string(),
            ..Default::default()
        }),
        preflop: Mutex::new(None),
        #[cfg(test)]
        pf_test_dir: Default::default(),
        report: Mutex::new(ReportStatus::default()),
        report_stop: Arc::new(AtomicBool::new(false)),
        report_cache: Mutex::new(Vec::new()),
        report_queue: Default::default(),
        why: Default::default(),
        resize: Default::default(),
        flops: Default::default(),
        hands: Default::default(),
        share: Default::default(),
    });
    share::start(state.clone());

    let serve_dir = tower_http::services::ServeDir::new(solver::files::shipped("web"))
        .append_index_html_on_directories(true);

    let app = Router::new()
        .merge(subgame_api::routes())
        .route("/api/version", get(version::get_version))
        .route("/api/spot", post(build_spot))
        .route("/api/spot/positions", post(set_positions))
        .route("/api/solve", post(start_solve))
        .route("/api/stop", post(stop_solve))
        .route("/api/status", get(get_status))
        .route("/api/node", post(get_node))
        .route("/api/exploit", post(exploit_view))
        .route("/api/why", post(why::why_view))
        .route("/api/why/progress", get(why::why_progress))
        .route("/api/why/against", post(why::why_against))
        .merge(resize::routes())
        .route("/api/lock", post(lock_node))
        .route(
            "/api/profile_locks",
            post(profile_locks).delete(profile_locks_clear),
        )
        .route("/api/trust", post(set_trust))
        .route("/api/share", get(share::get).post(share::set))
        .route("/api/share/sent", get(share::sent))
        .route("/api/share/sent/file", get(share::sent_file))
        .route("/api/reports/run", post(report_run))
        .route("/api/reports/status", get(report_status))
        .route("/api/reports/stop", post(report_stop_run))
        .route("/api/reports/queue", post(report_queue::add))
        .route("/api/reports/queue/remove", post(report_queue::remove))
        .route("/api/reports/estimate", post(report_queue::estimate))
        .route("/api/reports/card", post(report_card::card))
        .route("/api/reports", get(report_list))
        .route("/api/reports/get", post(report_get))
        .route("/api/reports/lines", post(report_lines))
        .route("/api/reports/combos", post(report_combos::get))
        .route("/api/reports/delete", post(report_delete))
        .route("/api/unlock", post(unlock_node))
        .route("/api/fit", post(start_fit))
        .route("/api/fit/cancel", post(cancel_fit))
        .route("/api/fits", get(list_fits))
        .route("/api/locks", get(list_locks))
        .route("/api/locks/list", get(list_locks_detail))
        .route("/api/locks/clear", post(clear_locks))
        .route("/api/locks/history", get(lock_history))
        .route("/api/locks/undo", post(lock_undo))
        .route("/api/locks/redo", post(lock_redo))
        .route("/api/runouts", post(runouts))
        .route("/api/hand_runouts", post(hand_runouts))
        .route("/api/range/parse", post(parse_range))
        .route("/api/save", post(save_solve))
        .route("/api/load", post(load_solve))
        .route("/api/saves", get(saves::solves))
        .route("/api/saves/delete", post(saves::delete_solve))
        .route("/api/presets", get(get_presets))
        .route("/api/preflop/spot", post(pf_build))
        .route("/api/preflop/estimate", post(pf_estimate))
        .route("/api/preflop/solve", post(pf_solve))
        .route("/api/preflop/stop", post(pf_stop))
        .route("/api/preflop/status", get(pf_status))
        .route("/api/preflop/evaluate", get(pf_evaluate))
        .route("/api/preflop/session", get(pf_session_info))
        .route("/api/preflop/node", post(pf_node))
        .route("/api/preflop/action-evs", post(pf_action_evs))
        .route("/api/preflop/export", post(pf_export))
        .route(
            "/api/practice",
            get(practice::rounds).post(practice::keep_round),
        )
        .route("/api/practice/deal", post(practice::deal))
        .route("/api/practice/act", post(practice::act))
        .route("/api/practice/why", post(practice::why))
        .route("/api/practice/preflop", post(practice::preflop))
        .route("/api/practice/lines", get(practice::lines))
        .route("/api/practice/flops", post(practice_flops::start))
        .route("/api/practice/flops/end", post(practice_flops::end))
        .route("/api/practice/flops/open", post(practice_flops::open))
        .route("/api/hands", get(hands::list))
        .route("/api/hands/get", post(hands::get))
        // A session of a few thousand hands, each flop with its two ranges,
        // is far over Axum's 2 MiB default.
        .route(
            "/api/hands/save",
            post(hands::save).layer(axum::extract::DefaultBodyLimit::max(256 * 1024 * 1024)),
        )
        .route("/api/hands/note", post(hands::note))
        .route("/api/hands/delete", post(hands::delete))
        .route(
            "/api/hands/run",
            post(hands::run).layer(axum::extract::DefaultBodyLimit::max(256 * 1024 * 1024)),
        )
        .route("/api/hands/status", get(hands::status))
        .route("/api/hands/stop", post(hands::stop))
        .route("/api/preflop/export3", post(pf_export3))
        // Nine empirical profiles can legitimately exceed Axum's 2 MiB default.
        .route(
            "/api/preflop/table",
            post(pf_table).layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route(
            "/api/preflop/generate",
            post(pf_generate).layer(axum::extract::DefaultBodyLimit::max(8 * 1024 * 1024)),
        )
        .route(
            "/api/preflop/contextual-preview",
            post(pf_contextual_preview),
        )
        .route(
            "/api/preflop/model-evidence",
            post(pf_model_evidence).layer(axum::extract::DefaultBodyLimit::max(8 * 1024 * 1024)),
        )
        .route("/api/preflop/capabilities", get(pf_capabilities))
        .route("/api/preflop/leafnets", get(pf_leafnets))
        .route("/api/preflop/archetypes", get(pf_archetypes))
        .route("/api/preflop/rangelab", get(rl_summary))
        .route("/api/preflop/rangelab/situations", post(rl_situations))
        .route("/api/preflop/rangelab/spot", post(rl_spot))
        .route("/api/preflop/rangelab/match", post(rl_match))
        .route("/api/preflop/rangelab/node", post(rl_tree))
        .route("/api/preflop/rangelab/export", post(rl_export))
        .route("/api/preflop/save", post(pf_save_game))
        .route("/api/preflop/load", post(pf_load_game))
        .route("/api/preflop/saves", get(saves::games))
        .route("/api/preflop/saves/delete", post(saves::delete_game))
        .route("/api/preflop/hero", post(pf_hero))
        .route("/api/preflop/trust", post(pf_trust))
        .route("/api/preflop/profiles", get(pf_profiles_list))
        .route(
            "/api/preflop/profiles/save",
            post(pf_profile_save).layer(axum::extract::DefaultBodyLimit::max(8 * 1024 * 1024)),
        )
        .route("/api/preflop/profiles/get", post(pf_profile_get))
        .route("/api/preflop/scenarios", get(pf_scenarios_list))
        .route("/api/preflop/scenarios/save", post(pf_scenario_save))
        .route("/api/preflop/scenarios/delete", post(pf_scenario_delete))
        .route("/api/preflop/lock", post(pf_lock))
        .route("/api/preflop/unlock", post(pf_unlock))
        .route("/api/preflop/locks", get(pf_locks))
        .route("/api/preflop/locks/clear", post(pf_locks_clear))
        .route("/api/preflop/locks/undo", post(pf_locks_undo))
        .route("/api/preflop/locks/redo", post(pf_locks_redo))
        // Aggregate research artifacts share the app's local-only listener.
        .nest_service(
            "/research/preflop-evolution",
            tower_http::services::ServeDir::new("research/preflop-evolution"),
        )
        .nest_service(
            "/research/ignition-reraise",
            tower_http::services::ServeDir::new("research/ignition-reraise"),
        )
        .nest_service(
            "/research/ignition-action-sizes",
            tower_http::services::ServeDir::new("research/ignition-action-sizes"),
        )
        .nest_service("/docs", tower_http::services::ServeDir::new("docs"))
        .merge(multiway_api::routes())
        .merge(multiway4_api::routes())
        .fallback_service(serve_dir)
        .layer(axum::middleware::from_fn(page_files::keep_only_the_same))
        .layer(axum::middleware::from_fn(other_sites::refuse))
        .with_state(state);

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3737);
    let host = std::env::var("GTOPEN_HOST").ok();
    let addr = match bind_addr(host.as_deref(), port) {
        Ok(addr) => addr,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    if !addr.ip().is_loopback() {
        eprintln!(
            "warning: listening on {addr} without authentication. Anyone who can reach \
             this port can run solves, change locks, write saves and read docs/ and research/."
        );
    }
    let shown = browser_addr(addr);
    println!("GTO solver running at http://{shown}");
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("cannot bind {addr}: {error}");
            std::process::exit(1);
        }
    };
    #[cfg(feature = "gpu")]
    card_ready::start();
    if let Err(error) = axum::serve(listener, app).await {
        eprintln!("server error: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod report_summary_tests {
    use super::{report_node_stats, report_summary, report_title, Solver, Spot, SpotRequest};
    use serde_json::json;

    #[test]
    fn report_root_uses_equity_realization_only_for_chip_ev() {
        let read = |icm, side_gains, seven_deuce| {
            let menus = vec![json!({"bet": "", "raise": "", "donk": ""}); 3];
            let req: SpotRequest = serde_json::from_value(json!({
                "board": "2c3d7h8sKh", "range_oop": "AsAd", "range_ip": "QhQc",
                "starting_pot": 10., "effective_stack": 20.,
                "oop": menus, "ip": menus, "icm": icm, "side_gains": side_gains,
                "seven_deuce": seven_deuce,
            }))
            .unwrap();
            let spot = Spot::new(req.to_spot_config().unwrap()).unwrap();
            let chip_ev = spot.tree.config.chip_ev();
            let view = Solver::new(spot.into()).node_view(&[]).unwrap();
            let (players, _) = report_node_stats(&view, chip_ev);
            assert_eq!(players[0]["eq"], 1.0);
            players[0].clone()
        };
        let chips = read(json!(null), json!(null), json!(null));
        assert!(chips["eqr"].as_f64().unwrap() > 0.0);
        let wta = read(
            json!({"payouts": [100], "others": [30]}),
            json!(null),
            json!(null),
        );
        assert_eq!(chips, wta);
        for p in [
            read(
                json!({"payouts": [50, 50], "others": [30]}),
                json!(null),
                json!(null),
            ),
            read(json!(null), json!([[3, -3], [-3, 3]]), json!(null)),
            read(json!(null), json!(null), json!({"gain": 15, "pay": 5})),
        ] {
            assert!(p["ev"].as_f64().unwrap() > 0.0);
            assert!(p["eqr"].is_null());
        }
    }

    #[test]
    fn game_block_and_run_id_leave_a_readable_title() {
        let (game, title) = report_title(
            "overnight-20261030-093012-a1b2c3 6-max 100bb 2-5: 1% rake BTN vs BB SRP vs fish - fish station",
        );
        let game = game.expect("game block");
        assert_eq!((game.0, game.1.as_str(), game.2), (6, "2/5", 100.0));
        assert_eq!(title, "BTN vs BB SRP vs fish");
    }

    #[test]
    fn a_name_without_a_game_block_keeps_its_title() {
        let (game, title) = report_title("BTN vs BB SRP");
        assert!(game.is_none());
        assert_eq!(title, "BTN vs BB SRP");
    }

    #[test]
    fn summary_reads_the_spot_and_the_swept_size() {
        let v = serde_json::json!({
            "name": "BTN vs BB",
            "spot": {
                "starting_pot": 6.0, "effective_stack": 100.0,
                "rake_pct": 5.0, "rake_cap": 10.0, "max_raises": 3,
                "oop": [{"bet": "33 75", "raise": "60", "donk": ""},
                        {"bet": "75", "raise": "60", "donk": ""}],
                "ip": [{"bet": "33 75", "raise": "60", "donk": ""},
                       {"bet": "75", "raise": "60", "donk": ""}],
            },
            "target_pct": 0.35,
        });
        let s = report_summary(&v, Some(12.5));
        assert_eq!(s.pot, Some(6.0));
        assert_eq!(s.max_raises, Some(3));
        assert_eq!(s.target, Some(0.35));
        assert_eq!(s.size, Some(12.5));
        assert_eq!(s.oop_sizes, ["33 75/r60", "75/r60"]);
        assert!(s.players.is_none() && s.stakes.is_none());
    }

    #[test]
    fn a_per_size_variant_is_named_by_its_sweep() {
        let variant = serde_json::json!({
            "name": "6-max 100bb 2-5: BTN vs BB sweep size 12_5",
            "sweep_parent": "6-max 100bb 2-5: BTN vs BB sweep",
        });
        let s = report_summary(&variant, Some(12.5));
        assert_eq!(s.title, "BTN vs BB sweep");
        assert_eq!(
            (s.players, s.stakes.as_deref(), s.bb),
            (Some(6), Some("2/5"), Some(100.0))
        );
        assert_eq!(s.size, Some(12.5));
    }

    #[test]
    fn a_legacy_file_without_a_spot_still_summarizes() {
        let s = report_summary(&serde_json::json!({"name": "old report"}), None);
        assert_eq!(s.title, "old report");
        assert!(s.pot.is_none() && s.rake_pct.is_none() && s.oop_sizes.is_empty());
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(
            json.as_object().unwrap().len(),
            1,
            "only the title is known"
        );
    }

    #[test]
    fn malformed_names_keep_a_readable_title() {
        for name in [
            "",
            " ",
            "6-max",
            "6-max 100bb",
            "6-max 100bb 2-5:",
            "6-max 100bb 2-5: 1% rake",
            "6-max xbb 2-5: BTN vs BB",
            "99-max 100bb 2-5: BTN vs BB",
            "6-max 0bb 2-5: BTN vs BB",
            "6-max 100bb 0-5: BTN vs BB",
            "overnight-2026-a1b2c3 x",
            "overnight-20261030-093012",
            "overnight-20261030-093012-zzzz no space",
            "… · 🂡 vs 🂢",
            "-max 100bb 2-5: x",
        ] {
            let (game, title) = report_title(name);
            if !name.trim().is_empty() {
                assert!(!title.is_empty(), "empty title for {name:?}");
            }
            if let Some((players, stakes, bb)) = game {
                assert!((2..=10).contains(&players) && bb > 0.0 && bb.is_finite());
                assert!(!stakes.is_empty());
            }
        }
        // no spot and no name at all must still serialize
        let s = report_summary(&serde_json::json!({}), None);
        assert_eq!(s.title, "");
        assert!(serde_json::to_value(&s).is_ok());
    }
}

#[cfg(test)]
mod scenario_filename_tests {
    use super::scenario_path;

    #[test]
    fn scenario_names_cannot_create_windows_alternate_streams() {
        let name = "8-max 150bb $2/2: limps + 10%, 9 cap rake";
        let path = scenario_path(name).unwrap();
        assert_eq!(
            path.parent().unwrap(),
            std::path::Path::new("saves/scenarios")
        );
        assert_eq!(
            path.file_name().unwrap().to_str().unwrap(),
            "8-max 150bb $2-2- limps + 10%, 9 cap rake.json"
        );
        assert!(!path.file_name().unwrap().to_str().unwrap().contains(':'));
    }

    /// Saved over an older one, a player model or a scenario takes its place at
    /// once: the old file is never emptied first, which on a full disk would
    /// leave neither. What reads the old one reads it to its end.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_model_or_a_scenario_is_replaced_whole() {
        use super::*;
        let name = format!("unit whole {}", std::process::id());
        let paths = [profile_path(&name).unwrap(), scenario_path(&name).unwrap()];
        let save = |note: &'static str| {
            let name = name.clone();
            async move {
                let profile = serde_json::json!({"name": name, "buckets": [], "note": note});
                let scenario = serde_json::json!({ "note": note });
                let (a, b) = (name.clone(), name);
                let _ = pf_profile_save(Json(PfProfileSave { name: a, profile })).await?;
                pf_scenario_save(Json(PfScenarioSave { name: b, scenario })).await
            }
        };
        let _ = save("old").await.unwrap();
        let open = paths.each_ref().map(|p| std::fs::File::open(p).unwrap());
        let _ = save("new").await.unwrap();
        let old = open.map(|f| std::io::read_to_string(f).unwrap());
        let new = paths
            .each_ref()
            .map(|p| hands::read_json(p).unwrap()["note"].clone());
        // what a crash in the middle of a write leaves is in no list
        let left = paths.each_ref().map(|p| p.with_extension("tmp1-1"));
        for path in &left {
            std::fs::write(path, "{}").unwrap();
        }
        let Json(models) = pf_profiles_list().await;
        let Json(scenarios) = pf_scenarios_list().await;
        for path in paths.iter().chain(&left) {
            std::fs::remove_file(path).unwrap();
        }
        assert!(old.iter().all(|t| t.contains("\"old\"")), "{old:?}");
        assert_eq!(new, ["new", "new"]);
        let of = |list: &serde_json::Value, own: fn(&serde_json::Value) -> &serde_json::Value| {
            let all = list.as_array().unwrap().iter();
            all.filter(|v| *own(v) == name).count()
        };
        assert_eq!((of(&models, |v| v), of(&scenarios, |v| &v["name"])), (1, 1));
    }
}

#[cfg(test)]
mod allin_threshold_tests {
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use tower::ServiceExt;

    use super::*;

    /// Minimal valid `SpotRequest`; `allin_threshold` is added per case.
    const BASE: &str = r#"{
        "board": "Ks7h2d",
        "range_oop": "AA",
        "range_ip": "KK",
        "starting_pot": 60.0,
        "effective_stack": 300.0,
        "oop": [
            {"bet": "33 75", "raise": "100", "donk": ""},
            {"bet": "75", "raise": "100", "donk": ""},
            {"bet": "75", "raise": "100", "donk": ""}
        ],
        "ip": [
            {"bet": "33 75", "raise": "100", "donk": ""},
            {"bet": "75", "raise": "100", "donk": ""},
            {"bet": "75", "raise": "100", "donk": ""}
        ]
    }"#;

    fn parse_with_threshold(literal: &str) -> Result<SpotRequest, serde_json::Error> {
        let mut value: serde_json::Value = serde_json::from_str(BASE).unwrap();
        value["allin_threshold"] = serde_json::from_str(literal).unwrap();
        serde_json::from_value(value)
    }

    #[test]
    fn accepts_a_percent() {
        for literal in ["1", "1.0", "85", "100"] {
            assert!(
                parse_with_threshold(literal).is_ok(),
                "percent {literal} should be accepted"
            );
        }
    }

    #[test]
    fn defaults_to_67_when_absent() {
        let req: SpotRequest = serde_json::from_str(BASE).unwrap();
        assert_eq!(req.allin_threshold, 67.0);
        assert_eq!(req.to_spot_config().unwrap().tree.allin_threshold, 0.67);
    }

    /// The page's field starts on the same number a request without the
    /// field gets, so a new setup means one thing everywhere.
    #[test]
    fn page_field_starts_on_the_default() {
        let page = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/index.html"),
        )
        .unwrap();
        let field = format!("id=\"cfg-allinthr\" value=\"{DEFAULT_ALLIN_THRESHOLD_PCT}\"");
        assert!(page.contains(&field), "web/index.html should hold {field}");
    }

    #[test]
    fn rejects_a_fraction_and_out_of_range() {
        // 0.85 is the CLI fraction; on this surface it means 0.85% and used to
        // silently collapse the tree instead of erroring.
        for literal in ["0", "0.5", "0.85", "0.999", "100.5", "1000", "-5"] {
            assert!(
                parse_with_threshold(literal).is_err(),
                "value {literal} should be rejected"
            );
        }
    }

    #[test]
    fn message_names_the_unit_and_the_offending_value() {
        let err = check_allin_threshold_percent(0.85).unwrap_err();
        assert!(
            err.contains("percent"),
            "message should name the unit: {err}"
        );
        assert!(err.contains("0.85"), "message should echo the value: {err}");
    }

    /// A solve that is opened shows its sizes the way they were typed.
    #[test]
    fn sizes_come_back_as_they_were_typed() {
        for typed in ["33 75", "2.5x a", "e", "2e 33", "e150", "3e87.5 a"] {
            let sizes = solver::tree::parse_sizes(typed).unwrap();
            assert_eq!(sizes_to_string(&sizes), typed);
        }
    }

    #[test]
    fn percent_values_convert_once_and_round_trip() {
        for (literal, percent) in [
            ("1", 1.0),
            ("85", 85.0),
            ("100", 100.0),
            (r#"{"percent":0.85}"#, 0.85),
            (r#"{"percent":0.001}"#, 0.001),
            (r#"{"percent":1}"#, 1.0),
        ] {
            let req = parse_with_threshold(literal).unwrap();
            assert_eq!(
                req.to_spot_config().unwrap().tree.allin_threshold,
                percent / 100.0
            );
            let echoed = serde_json::to_value(&req).unwrap();
            let restored: SpotRequest = serde_json::from_value(echoed.clone()).unwrap();
            assert_eq!(restored.allin_threshold, percent);
            if percent < 1.0 {
                assert_eq!(
                    echoed["allin_threshold"],
                    serde_json::json!({"percent": percent})
                );
            } else {
                assert_eq!(echoed["allin_threshold"], serde_json::json!(percent));
            }
        }
        let req: SpotRequest = serde_json::from_str(BASE).unwrap();
        assert_eq!(req.to_spot_config().unwrap().tree.allin_threshold, 0.67);
    }

    #[test]
    fn explicit_percent_is_strict_and_finite() {
        for literal in [
            r#"{"percent":0}"#,
            r#"{"percent":-0.85}"#,
            r#"{"percent":101}"#,
            r#"{"percent":0.85,"fraction":0.85}"#,
            r#"{"fraction":0.85}"#,
            r#"{"percent":"85"}"#,
            "null",
            "true",
            "[]",
            "\"85\"",
        ] {
            assert!(parse_with_threshold(literal).is_err(), "{literal}");
        }
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(check_allin_threshold_percent(value).is_err());
        }
    }

    #[test]
    fn issue5_tree_shape_reproduces_the_old_conversion_and_preserves_defaults() {
        use solver::tree::{Action, TreeBuilder};
        let mut req: SpotRequest = serde_json::from_str(BASE).unwrap();
        req.max_raises = 4;
        for sizing in req.oop.iter_mut().chain(req.ip.iter_mut()) {
            sizing.bet = "33 75".into();
        }
        let board = solver::cards::parse_cards(&req.board).unwrap();
        let summarize = |req: &SpotRequest| {
            let cfg = req.to_spot_config().unwrap();
            let tree = TreeBuilder::build(&cfg.tree, &board, [6, 3]).unwrap();
            let root = &tree.nodes[0];
            let start = root.actions_start as usize;
            (
                tree.nodes.len(),
                tree.actions[start..start + root.num_children as usize].to_vec(),
            )
        };
        // Left out, the threshold is 67: the same tree as asking for 67.
        let normal = summarize(&req);
        assert_eq!(
            normal,
            (
                1_345_971,
                vec![Action::Check, Action::Bet(19.8), Action::Bet(45.0)]
            )
        );
        req.allin_threshold = 67.0;
        assert_eq!(summarize(&req), normal);
        // 85, the default before, still builds the tree it always did.
        req.allin_threshold = 85.0;
        assert_eq!(
            summarize(&req),
            (
                1_454_457,
                vec![Action::Check, Action::Bet(19.8), Action::Bet(45.0)]
            )
        );
        // Bypass the new wire validation to reproduce the pre-fix 0.85 / 100.
        req.allin_threshold = 0.85;
        assert_eq!(
            summarize(&req),
            (31_761, vec![Action::Check, Action::Bet(300.0)])
        );
        assert!(parse_with_threshold("0.85").is_err());
    }

    async fn post_json(app: Router, path: &str, body: serde_json::Value) -> (StatusCode, String) {
        let response = app
            .oneshot(
                Request::post(path)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    #[test]
    fn lock_edit_labels_say_what_and_where() {
        use solver::query::{HandEdit, LockMode};
        assert_eq!(
            lock_edit_label(&LockMode::Freeze, "Ks7h2d root", 0),
            "Lock as solved · Ks7h2d root"
        );
        assert_eq!(
            lock_edit_label(&LockMode::Range { freqs: vec![1.0] }, "x", 1),
            "Lock frequencies · x (+1 earlier decision frozen)"
        );
        let edits = |n: usize| {
            (0..n)
                .map(|_| HandEdit {
                    combo: "AsAh".into(),
                    freqs: vec![1.0],
                })
                .collect()
        };
        assert_eq!(
            lock_edit_label(&LockMode::Hands { edits: edits(1) }, "x", 2),
            "Lock AsAh · x (+2 earlier decisions frozen)"
        );
        assert_eq!(
            lock_edit_label(&LockMode::Hands { edits: edits(4) }, "x", 0),
            "Lock 4 combos · x"
        );
    }

    #[tokio::test]
    async fn lock_edits_undo_and_redo_over_http() {
        let state = Arc::new(AppState::default());
        let app = Router::new()
            .route("/api/spot", post(build_spot))
            .route("/api/lock", post(lock_node))
            .route("/api/unlock", post(unlock_node))
            .route("/api/locks/undo", post(lock_undo))
            .route("/api/locks/redo", post(lock_redo))
            .with_state(state.clone());
        let mut body: serde_json::Value = serde_json::from_str(BASE).unwrap();
        body["board"] = serde_json::json!("Ks7h2d3c4s");
        let (status, response) = post_json(app.clone(), "/api/spot", body).await;
        assert_eq!(status, StatusCode::OK, "{response}");
        let locks = || {
            lock_unpoisoned(&lock_unpoisoned(&state.session).as_ref().unwrap().solver)
                .locks
                .len()
        };
        let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();

        // OOP checks, IP's decision: lock it and freeze the check before it
        let lock = serde_json::json!({"path": [{"type": "action", "index": 0}],
            "mode": {"kind": "freeze"}, "lock_path": true});
        let (status, response) = post_json(app.clone(), "/api/lock", lock).await;
        assert_eq!(status, StatusCode::OK, "{response}");
        let out = json(&response);
        assert_eq!(out["frozen"], 1);
        assert_eq!(
            out["history"]["undo"][0],
            "Lock as solved · Ks7h2d3c4s Check (+1 earlier decision frozen)"
        );
        assert_eq!(locks(), 2);

        let (status, response) =
            post_json(app.clone(), "/api/unlock", serde_json::json!({"path": []})).await;
        assert_eq!(status, StatusCode::OK, "{response}");
        assert_eq!(
            json(&response)["history"]["undo"][0],
            "Unlock · Ks7h2d3c4s root"
        );
        assert_eq!(locks(), 1);

        let (_, response) =
            post_json(app.clone(), "/api/locks/undo", serde_json::json!(null)).await;
        assert_eq!(json(&response)["label"], "Unlock · Ks7h2d3c4s root");
        assert_eq!(locks(), 2);
        let (_, response) =
            post_json(app.clone(), "/api/locks/undo", serde_json::json!(null)).await;
        assert_eq!(locks(), 0);
        assert_eq!(
            json(&response)["history"]["redo"].as_array().unwrap().len(),
            2
        );
        let (_, response) =
            post_json(app.clone(), "/api/locks/undo", serde_json::json!(null)).await;
        assert!(json(&response)["label"].is_null(), "nothing left to undo");
        let (_, response) =
            post_json(app.clone(), "/api/locks/redo", serde_json::json!(null)).await;
        assert!(json(&response)["label"]
            .as_str()
            .unwrap()
            .starts_with("Lock as solved"));
        assert_eq!(locks(), 2);

        // a refused lock changes nothing and keeps redo
        let bad = serde_json::json!({"path": [{"type": "action", "index": 9}], "mode": {"kind": "freeze"}});
        let (status, _) = post_json(app.clone(), "/api/lock", bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (_, response) =
            post_json(app.clone(), "/api/locks/redo", serde_json::json!(null)).await;
        assert_eq!(json(&response)["label"], "Unlock · Ks7h2d3c4s root");
        assert_eq!(locks(), 1);
    }

    /// The players' position names are labels on the loaded spot: sent with
    /// the build or set afterwards without a rebuild, echoed by the status,
    /// and kept in the save.
    #[tokio::test]
    async fn position_names_follow_the_spot_into_status_and_saves() {
        let state = Arc::new(AppState::default());
        let app = Router::new()
            .route("/api/spot", post(build_spot))
            .route("/api/spot/positions", post(set_positions))
            .route("/api/status", get(get_status))
            .route("/api/save", post(save_solve))
            .route("/api/load", post(load_solve))
            .with_state(state.clone());
        let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        let named = || async {
            let response = app
                .clone()
                .oneshot(Request::get("/api/status").body(Body::empty()).unwrap())
                .await
                .unwrap();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            serde_json::from_slice::<serde_json::Value>(&body).unwrap()["spot_request"]["positions"]
                .clone()
        };

        // no spot yet: nothing to name
        let names = serde_json::json!({"positions": ["BB", "BTN"]});
        let (status, _) = post_json(app.clone(), "/api/spot/positions", names.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // a spot built without names has none (the page falls back to OOP / IP)
        let mut body: serde_json::Value = serde_json::from_str(BASE).unwrap();
        body["board"] = serde_json::json!("Ks7h2d3c4s");
        let (status, response) = post_json(app.clone(), "/api/spot", body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{response}");
        assert!(named().await.is_null());

        // names sent with the build are trimmed and capped
        body["positions"] = serde_json::json!(["  BB ", "a-very-long-seat-name"]);
        let (status, response) = post_json(app.clone(), "/api/spot", body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{response}");
        assert_eq!(named().await, serde_json::json!(["BB", "a-very-long-"]));

        // renaming needs no rebuild: the session (and a solve on it) stays
        let solver_before = Arc::as_ptr(&lock_unpoisoned(&state.session).as_ref().unwrap().solver);
        let (status, response) = post_json(app.clone(), "/api/spot/positions", names).await;
        assert_eq!(status, StatusCode::OK, "{response}");
        assert_eq!(
            json(&response)["positions"],
            serde_json::json!(["BB", "BTN"])
        );
        assert_eq!(named().await, serde_json::json!(["BB", "BTN"]));
        let solver_after = Arc::as_ptr(&lock_unpoisoned(&state.session).as_ref().unwrap().solver);
        assert_eq!(solver_before, solver_after);

        // the save keeps them, and a load brings them back
        let save = format!("positions-test-{}", std::process::id());
        let name = serde_json::json!({ "name": save });
        let (status, response) = post_json(app.clone(), "/api/save", name.clone()).await;
        assert_eq!(status, StatusCode::OK, "{response}");
        let cleared = serde_json::json!({"positions": ["", " "]});
        let (_, response) = post_json(app.clone(), "/api/spot/positions", cleared).await;
        assert!(
            json(&response)["positions"].is_null(),
            "two empty names clear them"
        );
        assert!(named().await.is_null());
        let (status, response) = post_json(app.clone(), "/api/load", name.clone()).await;
        assert_eq!(status, StatusCode::OK, "{response}");
        assert_eq!(named().await, serde_json::json!(["BB", "BTN"]));

        // one name alone is kept; the other player stays unnamed
        let one = serde_json::json!({"positions": ["", "BTN"]});
        let (_, response) = post_json(app.clone(), "/api/spot/positions", one).await;
        assert_eq!(json(&response)["positions"], serde_json::json!(["", "BTN"]));

        // a save made without names loads without them
        let (_, _) = post_json(
            app.clone(),
            "/api/spot/positions",
            serde_json::json!({"positions": null}),
        )
        .await;
        let (status, _) = post_json(app.clone(), "/api/save", name.clone()).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = post_json(app.clone(), "/api/load", name).await;
        assert_eq!(status, StatusCode::OK);
        assert!(named().await.is_null());
        std::fs::remove_file(saves_dir().join(format!("{save}.gto"))).unwrap();
    }

    #[tokio::test]
    async fn the_lock_list_and_clear_all_work_over_http() {
        let state = Arc::new(AppState::default());
        let app = Router::new()
            .route("/api/spot", post(build_spot))
            .route("/api/lock", post(lock_node))
            .route("/api/locks/list", get(list_locks_detail))
            .route("/api/locks/clear", post(clear_locks))
            .route("/api/locks/undo", post(lock_undo))
            .with_state(state.clone());
        let mut body: serde_json::Value = serde_json::from_str(BASE).unwrap();
        body["board"] = serde_json::json!("Ks7h2d3c4s");
        let (status, response) = post_json(app.clone(), "/api/spot", body).await;
        assert_eq!(status, StatusCode::OK, "{response}");
        let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        let list = || async {
            let response = app
                .clone()
                .oneshot(Request::get("/api/locks/list").body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            serde_json::from_slice::<serde_json::Value>(&body).unwrap()
        };
        assert_eq!(list().await["locks"].as_array().unwrap().len(), 0);

        // OOP checks, IP bets, OOP's answer: lock it and keep OOP's own earlier
        // decision (the check). IP's bet between them stays free.
        let at =
            serde_json::json!([{"type": "action", "index": 0}, {"type": "action", "index": 1}]);
        let lock =
            serde_json::json!({"path": at, "mode": {"kind": "freeze"}, "lock_path_own": true});
        let (status, response) = post_json(app.clone(), "/api/lock", lock).await;
        assert_eq!(status, StatusCode::OK, "{response}");
        assert_eq!(
            json(&response)["frozen"],
            1,
            "only OOP's check, not IP's bet"
        );
        let view = list().await;
        let locks = view["locks"].as_array().unwrap();
        assert_eq!(locks.len(), 2, "{view}");
        // tree order: the root first
        assert_eq!(locks[0]["path"], serde_json::json!([]));
        assert_eq!(locks[0]["player"], 0);
        assert_eq!(locks[0]["kind"], "kept");
        assert_eq!(locks[0]["line"].as_array().unwrap().len(), 0);
        assert_eq!(locks[1]["path"], at);
        assert_eq!(locks[1]["player"], 0);
        assert_eq!(locks[1]["kind"], "manual");
        assert_eq!(locks[1]["line"].as_array().unwrap().len(), 2);
        assert_eq!(locks[1]["line"][0], "Check");
        assert_eq!(
            locks[1]["actions"].as_array().unwrap().len(),
            locks[1]["freqs"].as_array().unwrap().len()
        );
        assert_eq!(view["profile"], serde_json::json!([0, 0]));

        // clear all is one edit: one undo brings both locks back
        let (status, response) =
            post_json(app.clone(), "/api/locks/clear", serde_json::json!(null)).await;
        assert_eq!(status, StatusCode::OK, "{response}");
        assert_eq!(json(&response)["removed"], 2);
        assert_eq!(json(&response)["history"]["undo"][0], "Clear all locks");
        assert_eq!(list().await["locks"].as_array().unwrap().len(), 0);
        let (_, response) =
            post_json(app.clone(), "/api/locks/undo", serde_json::json!(null)).await;
        assert_eq!(json(&response)["label"], "Clear all locks");
        assert_eq!(list().await["locks"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn http_rejections_preserve_the_current_session_and_reports() {
        let state = Arc::new(AppState::default());
        let app = Router::new()
            .route("/api/spot", post(build_spot))
            .route("/api/reports/run", post(report_run))
            .with_state(state.clone());
        let mut body: serde_json::Value = serde_json::from_str(BASE).unwrap();
        body["board"] = serde_json::json!("Ks7h2d3c4s");
        let (status, response) = post_json(app.clone(), "/api/spot", body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{response}");
        let original = lock_unpoisoned(&state.session)
            .as_ref()
            .unwrap()
            .solver
            .clone();
        for literal in ["0.85", "0", "-1", "100.1", "null", r#"{"percent":0}"#] {
            body["allin_threshold"] = serde_json::from_str(literal).unwrap();
            let (status, error) = post_json(app.clone(), "/api/spot", body.clone()).await;
            assert_eq!(
                status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{literal}: {error}"
            );
            let current = lock_unpoisoned(&state.session)
                .as_ref()
                .unwrap()
                .solver
                .clone();
            assert!(Arc::ptr_eq(&original, &current));
            let (status, error) = post_json(
                app.clone(),
                "/api/reports/run",
                serde_json::json!({"name":"unit-check", "spot":body}),
            )
            .await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{error}");
            assert!(!lock_unpoisoned(&state.report).running);
            assert!(lock_unpoisoned(&state.report).name.is_empty());
        }
        for literal in ["1", "85", "100", r#"{"percent":0.85}"#] {
            body["allin_threshold"] = serde_json::from_str(literal).unwrap();
            let (status, response) = post_json(app.clone(), "/api/spot", body.clone()).await;
            assert_eq!(status, StatusCode::OK, "{literal}: {response}");
        }
    }
}

#[cfg(test)]
mod bind_addr_tests {
    use super::*;

    #[test]
    fn defaults_to_loopback_and_accepts_ip_literals() {
        for (host, expected) in [
            (None, "127.0.0.1:3737"),
            (Some(""), "127.0.0.1:3737"),
            (Some("   "), "127.0.0.1:3737"),
            (Some("0.0.0.0"), "0.0.0.0:3737"),
            (Some(" 192.168.1.5 "), "192.168.1.5:3737"),
            (Some("::1"), "[::1]:3737"),
            (Some("::"), "[::]:3737"),
        ] {
            let resolved = bind_addr(host, 3737).unwrap();
            assert_eq!(resolved.to_string(), expected, "{host:?}");
        }
    }

    #[test]
    fn browser_urls_preserve_address_family_and_port() {
        for (bound, expected) in [
            ("0.0.0.0:3737", "127.0.0.1:3737"),
            ("[::]:4242", "[::1]:4242"),
            ("127.0.0.1:3737", "127.0.0.1:3737"),
            ("[::1]:3737", "[::1]:3737"),
            ("192.0.2.1:3737", "192.0.2.1:3737"),
            ("[2001:db8::1]:3737", "[2001:db8::1]:3737"),
        ] {
            assert_eq!(browser_addr(bound.parse().unwrap()).to_string(), expected);
        }
    }

    #[tokio::test]
    async fn wildcard_browser_addresses_reach_the_listener() {
        for host in ["0.0.0.0", "::"] {
            let addr = bind_addr(Some(host), 0).unwrap();
            let listener = match tokio::net::TcpListener::bind(addr).await {
                Ok(listener) => listener,
                Err(error)
                    if host == "::"
                        && matches!(
                            error.kind(),
                            std::io::ErrorKind::AddrNotAvailable | std::io::ErrorKind::Unsupported
                        ) =>
                {
                    eprintln!("IPv6 unavailable on this host: {error}");
                    continue;
                }
                Err(error) => panic!("cannot bind {addr}: {error}"),
            };
            let shown = browser_addr(listener.local_addr().unwrap());
            std::net::TcpStream::connect_timeout(&shown, std::time::Duration::from_secs(1))
                .unwrap_or_else(|error| {
                    panic!("advertised address {shown} is unreachable: {error}")
                });
        }
    }

    #[test]
    fn rejects_hostnames_and_malformed_addresses() {
        for host in ["localhost", "example.com", "1.2.3.4:5", "not an ip"] {
            let error = bind_addr(Some(host), 3737).unwrap_err();
            assert!(error.contains("is not an IP address"), "{host:?}: {error}");
        }
    }
}

#[cfg(test)]
mod storage_tests {
    use super::*;

    fn tiny_request() -> SpotRequest {
        serde_json::from_value(serde_json::json!({
            "board": "Ks7h2d3c4s",
            "range_oop": "QQ,JJ,TT,99,AhKh,AsKs,87s,A5s",
            "range_ip": "AA,KK,AQs,JTs,T9s,65s",
            "starting_pot": 60.0,
            "effective_stack": 300.0,
            "oop": [
                {"bet": "75", "raise": "100", "donk": ""},
                {"bet": "75", "raise": "100", "donk": ""},
                {"bet": "75", "raise": "100", "donk": ""}
            ],
            "ip": [
                {"bet": "75", "raise": "100", "donk": ""},
                {"bet": "75", "raise": "100", "donk": ""},
                {"bet": "75", "raise": "100", "donk": ""}
            ]
        }))
        .unwrap()
    }

    fn tiny_spot() -> Spot {
        Spot::new(tiny_request().to_spot_config().unwrap()).unwrap()
    }

    #[test]
    fn env_override_controls_storage_policy() {
        assert_eq!(storage_policy_from(None), StoragePolicy::Auto);
        assert_eq!(storage_policy_from(Some("auto")), StoragePolicy::Auto);
        assert_eq!(
            storage_policy_from(Some("0")),
            StoragePolicy::Fixed(Storage::F32)
        );
        assert_eq!(
            storage_policy_from(Some("1")),
            StoragePolicy::Fixed(Storage::Compressed)
        );
    }

    /// A card budget that takes any test spot.
    const CARD: Option<f64> = Some(1e9);

    #[test]
    fn auto_picks_f32_when_it_fits_and_falls_back_to_compressed() {
        let spot = tiny_spot();
        let f32_mb = spot.arena_bytes_for(Storage::F32) as f64 / 1e6;
        let comp_mb = spot.arena_bytes_for(Storage::Compressed) as f64 / 1e6;
        let tree_mb = spot.tree_bytes() as f64 / 1e6;
        assert!(f32_mb > comp_mb);

        // Plenty of room: picks F32.
        let (s, mb) = StoragePolicy::Auto
            .choose(&spot, f32_mb + tree_mb + 1.0, 1.0, CARD)
            .unwrap();
        assert_eq!(s, Storage::F32);
        assert!((mb - f32_mb).abs() < 1e-9);

        // Enough for Compressed (and even 1x F32), but not 2x F32 (e.g. sweep/WHY):
        // falls back cleanly to Compressed.
        let tight_for_double = f32_mb * 1.5 + tree_mb;
        let (s, mb) = StoragePolicy::Auto
            .choose(&spot, tight_for_double, 2.0, CARD)
            .unwrap();
        assert_eq!(s, Storage::Compressed);
        assert!((mb - comp_mb).abs() < 1e-9);

        // Between comp_mb and f32_mb + tree_mb: Auto falls back to Compressed,
        // whereas Fixed(F32) refuses rather than silently compressing.
        let between = (comp_mb + f32_mb) * 0.5;
        assert_eq!(
            StoragePolicy::Auto
                .choose(&spot, between, 1.0, CARD)
                .unwrap()
                .0,
            Storage::Compressed
        );
        assert_eq!(
            StoragePolicy::Fixed(Storage::F32)
                .choose(&spot, between, 1.0, CARD)
                .unwrap_err()
                .0,
            Storage::F32
        );
        assert_eq!(
            StoragePolicy::Fixed(Storage::Compressed)
                .choose(&spot, f32_mb * 10.0, 1.0, CARD)
                .unwrap()
                .0,
            Storage::Compressed
        );

        // Without a card it goes by the memory alone. One that does not take
        // the whole solve needs it in 16 bits, to solve it in smaller numbers.
        let roomy = f32_mb * 10.0 + tree_mb;
        assert_eq!(
            StoragePolicy::Auto
                .choose(&spot, roomy, 1.0, None)
                .unwrap()
                .0,
            Storage::F32
        );
        let vram_mb = spot.vram_estimate_bytes() as f64 / 1e6;
        assert_eq!(
            StoragePolicy::Auto
                .choose(&spot, roomy, 1.0, Some(vram_mb * 0.5))
                .unwrap()
                .0,
            Storage::Compressed
        );
        // SOLVER_COMPRESS=0 still forces F32 there.
        assert_eq!(
            StoragePolicy::Fixed(Storage::F32)
                .choose(&spot, roomy, 1.0, Some(vram_mb * 0.5))
                .unwrap()
                .0,
            Storage::F32
        );

        // Below comp_mb: even Auto rejects.
        assert_eq!(
            StoragePolicy::Auto
                .choose(&spot, comp_mb * 0.5, 1.0, CARD)
                .unwrap_err()
                .0,
            Storage::Compressed
        );
    }

    /// The open spot is solved in full numbers where there is room, and the memory
    /// shown is what that takes.
    #[tokio::test]
    async fn the_open_spot_is_solved_in_full_numbers() {
        let state = Arc::new(AppState::default());
        let built = build_spot(State(state.clone()), Json(tiny_request())).await;
        let built_mb = built.unwrap().0.arena_mb;
        let solver = session_solver(&state).unwrap().0;
        assert_eq!(lock_unpoisoned(&solver).storage, Storage::Compressed);
        for _ in 0..2 {
            let req = serde_json::from_value(serde_json::json!({"max_iterations": 30}));
            let _ = start_solve(State(state.clone()), Json(req.unwrap()))
                .await
                .unwrap();
            while lock_unpoisoned(&state.status).busy() {
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
            let s = lock_unpoisoned(&solver);
            assert_eq!(s.storage, Storage::F32);
            let shown = lock_unpoisoned(&state.status)
                .tree
                .as_ref()
                .unwrap()
                .arena_mb;
            assert_eq!(shown, s.arena_bytes() as f64 / 1e6);
            assert!(shown > 1.5 * built_mb);
        }
    }

    #[test]
    fn f32_headroom_factor_accounts_for_working_copies() {
        let stats: solver::query::PostflopStats = serde_json::from_value(serde_json::json!({
            "cbet": [70.0, 60.0, 50.0],
            "fold_to_bet": [50.0, 50.0, 50.0],
            "raise_bet": 10.0,
            "donk": 5.0,
            "bet_size": "min"
        }))
        .unwrap();
        let villain = ReportVillain {
            player: 1,
            name: "V".into(),
            stats: stats.clone(),
            aggressor: Some(1),
            pot_type: None,
            trust: None,
        };
        let trusted = ReportVillain {
            trust: Some(0.5),
            ..villain.clone()
        };

        assert_eq!(report_f32_factor(None, false, false), 1.0);
        assert_eq!(report_f32_factor(Some(&villain), false, false), 1.0);
        assert_eq!(report_f32_factor(Some(&trusted), false, false), 1.5);
        assert_eq!(report_f32_factor(None, true, false), 2.0);
        assert_eq!(report_f32_factor(Some(&villain), true, false), 2.0);
        // Trust skips WHY aside forks, so only free_arenas needs headroom.
        assert_eq!(report_f32_factor(Some(&trusted), true, false), 1.5);
        assert_eq!(report_f32_factor(None, false, true), 2.0);
        assert_eq!(report_f32_factor(Some(&villain), false, true), 2.5);
        assert_eq!(report_f32_factor(Some(&trusted), false, true), 3.0);
    }
}

#[cfg(test)]
mod server_stability_tests {
    use super::*;

    #[test]
    fn windows_reserved_and_overlong_names_rejected_across_sanitizers() {
        for reserved in [
            "CON", "con", "Con", "PRN", "AUX", "NUL", "COM1", "com9", "LPT1", "lpt9", "CON.test",
            "NUL.json", "COM1.gto", "CON .txt",
        ] {
            assert!(is_windows_reserved(reserved), "{reserved}");
        }
        for ok in ["COM0", "LPT0", "CON1", "CONSOLE", "normal", "😀", "", "..."] {
            assert!(!is_windows_reserved(ok), "{ok}");
        }

        for bad in [
            "CON", "con", "PRN", "AUX", "NUL", "COM1", "COM9", "LPT1", "LPT9", "CON.",
        ] {
            assert!(sanitize_name(bad).is_err(), "sanitize_name({bad})");
            assert!(
                pf_game_path(std::path::Path::new("."), bad).is_err(),
                "pf_game_path({bad})"
            );
            assert!(report_path(bad).is_err(), "report_path({bad})");
            assert!(profile_path(bad).is_err(), "profile_path({bad})");
            assert!(scenario_path(bad).is_err(), "scenario_path({bad})");
        }
        for dotted in ["CON.test", "NUL.json", "COM1.gto"] {
            assert!(sanitize_name(dotted).is_err(), "sanitize_name({dotted})");
            assert!(scenario_path(dotted).is_err(), "scenario_path({dotted})");
        }

        let too_long = "a".repeat(MAX_SAVE_NAME_CHARS + 1);
        let at_limit = "a".repeat(MAX_SAVE_NAME_CHARS);
        assert!(sanitize_name(&too_long).is_err());
        assert!(pf_game_path(std::path::Path::new("."), &too_long).is_err());
        assert!(report_path(&too_long).is_err());
        assert!(profile_path(&too_long).is_err());
        assert!(scenario_path(&too_long).is_err());

        assert!(sanitize_name(&at_limit).is_ok());
        assert!(pf_game_path(std::path::Path::new("."), &at_limit).is_ok());
        assert!(report_path(&at_limit).is_ok());
        assert!(profile_path(&at_limit).is_ok());
        assert!(scenario_path(&at_limit).is_ok());
    }

    /// There was no limit once: what was saved under a longer name can
    /// still be opened, saved over and deleted.
    #[test]
    fn a_file_with_a_longer_name_stays_within_reach() {
        let name = format!("long {} {}", std::process::id(), "a".repeat(110));
        let path = report_path(&name[..90])
            .unwrap()
            .with_file_name(format!("{name}.json"));
        assert!(report_path(&name).is_err());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{}").unwrap();
        let found = report_path(&name);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(found, Ok(path));
    }

    /// The page asks before it saves over a file, by the name with its dots. A
    /// name that lost them here would replace another save without a question.
    #[test]
    fn a_name_keeps_its_dots() {
        for name in ["BTN v BB 2.5x.", ".old", "a..b", "..."] {
            assert_eq!(sanitize_name(name).unwrap(), name);
            let file = scenario_path(name).unwrap();
            assert_eq!(file.file_name().unwrap(), format!("{name}.json").as_str());
        }
    }

    fn minimal_report_req(name: &str, with_sweep: bool) -> ReportRequest {
        let mut body = serde_json::json!({
            "name": name,
            "boards": ["AhKs2d"],
            "spot": {
                "board": "AhKs2d",
                "range_oop": "AA,KK",
                "range_ip": "QQ,JJ",
                "starting_pot": 20.0,
                "effective_stack": 90.0,
                "oop": [
                    {"bet": "50", "raise": "", "donk": ""},
                    {"bet": "50", "raise": "", "donk": ""},
                    {"bet": "50", "raise": "", "donk": ""}
                ],
                "ip": [
                    {"bet": "50", "raise": "", "donk": ""},
                    {"bet": "50", "raise": "", "donk": ""},
                    {"bet": "50", "raise": "", "donk": ""}
                ]
            }
        });
        if with_sweep {
            body["sweep"] = serde_json::json!({
                "player": 0,
                "sizes": [50],
                "refine": 0,
                "max_iterations": 10,
                "keep_variants": true
            });
        }
        serde_json::from_value(body).unwrap()
    }

    #[test]
    fn report_lines_dir_preserved_on_409_during_hands_run() {
        let pid = std::process::id();
        let rep_name = format!("pr7_preserve_rep_{pid}");
        let sw_name = format!("pr7_preserve_sw_{pid}");
        let sw_var_name = format!("{sw_name} size 50");

        let rep_lines = report_lines_dir(&rep_name).unwrap();
        let sw_lines = report_lines_dir(&sw_name).unwrap();
        let sw_var_lines = report_lines_dir(&sw_var_name).unwrap();
        std::fs::create_dir_all(&rep_lines).unwrap();
        std::fs::create_dir_all(&sw_lines).unwrap();
        std::fs::create_dir_all(&sw_var_lines).unwrap();
        let rep_sentinel = rep_lines.join("AhKs2d.json");
        let sw_sentinel = sw_lines.join("keep.json");
        let sw_var_sentinel = sw_var_lines.join("AhKs2d.json");
        std::fs::write(&rep_sentinel, "{}").unwrap();
        std::fs::write(&sw_sentinel, "{}").unwrap();
        std::fs::write(&sw_var_sentinel, "{}").unwrap();

        let state = Arc::new(AppState::default());
        state.hands.set_running_for_test(true);

        // Ordinary report launch returns 409 and MUST NOT wipe .lines/.
        let req = minimal_report_req(&rep_name, false);
        let flops = report_check(&req).unwrap();
        let err = report_launch(state.clone(), req, flops).unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
        assert!(rep_sentinel.exists(), "report .lines/ was wiped on 409");

        // Size sweep launch returns 409 and MUST NOT wipe parent or variant .lines/.
        let req = minimal_report_req(&sw_name, true);
        let flops = report_check(&req).unwrap();
        let err = report_launch(state.clone(), req, flops).unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
        assert!(sw_sentinel.exists(), "sweep .lines/ was wiped on 409");
        assert!(
            sw_var_sentinel.exists(),
            "sweep variant .lines/ was wiped on 409"
        );

        state.hands.set_running_for_test(false);
        let _ = std::fs::remove_dir_all(&rep_lines);
        let _ = std::fs::remove_dir_all(&sw_lines);
        let _ = std::fs::remove_dir_all(&sw_var_lines);
    }

    #[tokio::test]
    async fn report_delete_refuses_running_report_or_sweep_variant_and_evicts_cache() {
        let pid = std::process::id();
        let name = format!("pr7_del_{pid}");
        let path = report_path(&name).unwrap();
        let lines_dir = report_lines_dir(&name).unwrap();
        std::fs::create_dir_all("saves/reports").unwrap();
        std::fs::create_dir_all(&lines_dir).unwrap();
        std::fs::write(&path, r#"{"name":"x","flops":[]}"#).unwrap();

        let state = Arc::new(AppState::default());
        lock_unpoisoned(&state.report_cache).push(Arc::new(LoadedReport {
            name: name.clone(),
            players: 2,
            flops: Vec::new(),
        }));

        // 1) Refuses 409 when this report is directly running.
        {
            let mut r = lock_unpoisoned(&state.report);
            r.running = true;
            r.name = name.clone();
        }
        let err = report_delete(
            State(state.clone()),
            Json(ReportName { name: name.clone() }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
        assert!(path.exists());
        assert_eq!(lock_unpoisoned(&state.report_cache).len(), 1);

        // 2) Refuses 409 when this report is an active sweep variant.
        {
            let mut r = lock_unpoisoned(&state.report);
            r.running = true;
            r.name = format!("pr7_parent_sw_{pid}");
            r.variants = vec![name.clone()];
        }
        let err = report_delete(
            State(state.clone()),
            Json(ReportName { name: name.clone() }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
        assert!(path.exists());

        // 3) Succeeds once idle, deletes files, and evicts report_cache entry.
        {
            let mut r = lock_unpoisoned(&state.report);
            r.running = false;
            r.variants.clear();
        }
        let _ = report_delete(
            State(state.clone()),
            Json(ReportName { name: name.clone() }),
        )
        .await
        .unwrap();
        assert!(!path.exists());
        assert!(!lines_dir.exists());
        assert!(lock_unpoisoned(&state.report_cache).is_empty());
    }

    #[tokio::test]
    async fn build_spot_and_set_positions_keep_solver_positions_synced() {
        let state = Arc::new(AppState::default());
        let req: SpotRequest = serde_json::from_value(serde_json::json!({
            "board": "Ks9h5d3c2s",
            "range_oop": "AA",
            "range_ip": "KK",
            "starting_pot": 10.0,
            "effective_stack": 20.0,
            "positions": ["BB", "BTN"],
            "oop": [
                {"bet": "", "raise": "", "donk": ""},
                {"bet": "", "raise": "", "donk": ""},
                {"bet": "50", "raise": "", "donk": ""}
            ],
            "ip": [
                {"bet": "", "raise": "", "donk": ""},
                {"bet": "", "raise": "", "donk": ""},
                {"bet": "50", "raise": "", "donk": ""}
            ]
        }))
        .unwrap();
        let _ = build_spot(State(state.clone()), Json(req)).await.unwrap();

        let (solver, _) = session_solver(&state).unwrap();
        assert_eq!(
            lock_unpoisoned(&solver).positions,
            Some(["BB".into(), "BTN".into()])
        );
        assert_eq!(
            lock_unpoisoned(&state.status)
                .spot_request
                .as_ref()
                .and_then(|r| r.positions.clone()),
            Some(["BB".into(), "BTN".into()])
        );

        // Renaming via set_positions updates both status and solver.
        let _ = set_positions(
            State(state.clone()),
            Json(PositionsRequest {
                positions: Some(["SB".into(), "CO".into()]),
            }),
        )
        .await
        .unwrap();
        assert_eq!(
            lock_unpoisoned(&solver).positions,
            Some(["SB".into(), "CO".into()])
        );
        assert_eq!(
            lock_unpoisoned(&state.status)
                .spot_request
                .as_ref()
                .and_then(|r| r.positions.clone()),
            Some(["SB".into(), "CO".into()])
        );

        // Clearing positions clears both.
        let _ = set_positions(
            State(state.clone()),
            Json(PositionsRequest { positions: None }),
        )
        .await
        .unwrap();
        assert_eq!(lock_unpoisoned(&solver).positions, None);
        assert_eq!(
            lock_unpoisoned(&state.status)
                .spot_request
                .as_ref()
                .and_then(|r| r.positions.clone()),
            None
        );
    }

    #[tokio::test]
    async fn pf_build_and_pf_load_validate_before_stopping_running_session() {
        let cfg: solver::preflop::PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions": ["SB", "BB"],
            "posts": [0.5, 1.0],
            "stack": 10.0,
            "open_raises": [2.5],
            "raise_mults": [],
            "max_raises": 1,
            "realization": "raw"
        }))
        .unwrap();
        let solver = solver::preflop::PreflopSolver::new(cfg, preflop_equity()).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let abandon = Arc::new(AtomicBool::new(false));
        let state = Arc::new(AppState::default());
        pf_install_session(
            &state,
            PreflopSession {
                solver: Arc::new(Mutex::new(solver)),
                stop: stop.clone(),
                abandon: abandon.clone(),
                status: Arc::new(Mutex::new(PreflopStatus {
                    state: "running".into(),
                    ..Default::default()
                })),
                worker: None,
            },
            None,
        )
        .await
        .unwrap();

        // Invalid config in pf_build must NOT halt the running session.
        let bad_cfg: solver::preflop::PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions": ["OnlyOne"],
            "posts": [1.0],
            "stack": 10.0,
            "open_raises": [2.5],
            "raise_mults": [],
            "max_raises": 1,
            "realization": "raw"
        }))
        .unwrap();
        let err = pf_build(
            State(state.clone()),
            Query(PfBuildOptions::default()),
            Json(bad_cfg),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert!(!stop.load(Ordering::Relaxed));
        assert!(!abandon.load(Ordering::Relaxed));

        // Reserved or missing save name in pf_load_game must NOT halt the running session.
        for bad_name in ["CON", "pr7_nonexistent_save_999999"] {
            let err = pf_load_game(
                State(state.clone()),
                Json(PfGameName {
                    name: bad_name.into(),
                    expected: None,
                }),
            )
            .await
            .unwrap_err();
            assert_eq!(err.0, StatusCode::BAD_REQUEST, "{bad_name}");
            assert!(!stop.load(Ordering::Relaxed), "{bad_name}");
            assert!(!abandon.load(Ordering::Relaxed), "{bad_name}");
        }
    }
}

#[cfg(test)]
mod preflop_ev_tests {
    use super::*;

    /// The EV view of the lab's grid asks `action-evs` for the decision that
    /// `node` shows: the hands' EVs average to the seat's EV on the status, they
    /// are stamped with the strategy they belong to, and My Hands still finds
    /// what it read there before. No answer while a solve is running.
    #[tokio::test]
    async fn action_evs_carry_every_hands_ev_and_whose_strategy_it_is() {
        use solver::preflop::equity::{class_prob, EquityTable, NUM_CLASSES};
        let cfg = serde_json::from_value(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 10.0,
            "open_raises": [2.0], "raise_mults": [3.0], "max_raises": 2, "add_allin": true,
            "limp": true, "realization": "raw"
        }))
        .unwrap();
        let mut s =
            solver::preflop::PreflopSolver::new(cfg, Arc::new(EquityTable::build(200))).unwrap();
        for _ in 0..20 {
            s.iterate();
        }
        let (_, seats) = pf_measured_gaps(&mut s);
        let actions = s.action_values(&[]).unwrap();
        let status = Arc::new(Mutex::new(PreflopStatus {
            state: "done".into(),
            iteration: 20,
            published_iteration: 20,
            ..Default::default()
        }));
        let state = Arc::new(AppState::default());
        *state.preflop.lock().unwrap() = Some(PreflopSession {
            solver: Arc::new(Mutex::new(s)),
            stop: Arc::new(AtomicBool::new(false)),
            abandon: Arc::new(AtomicBool::new(false)),
            status: status.clone(),
            worker: None,
        });
        let evs_req = |body: serde_json::Value| Json(serde_json::from_value(body).unwrap());
        let evs = |path| {
            pf_action_evs(
                State(state.clone()),
                evs_req(serde_json::json!({ "path": path })),
            )
        };

        let Json(out) = evs(serde_json::json!([])).await.unwrap();
        assert_eq!(out["evs"], serde_json::json!(actions));
        assert_eq!(out["iteration"], 20);
        assert!(out["note"].is_null());
        let hand: Vec<f64> = serde_json::from_value(out["hand"].clone()).unwrap();
        assert_eq!(hand.len(), NUM_CLASSES);
        let average: f64 = (0..NUM_CLASSES)
            .map(|h| class_prob(h) as f64 * hand[h])
            .sum();
        assert!(
            (average - seats[0]).abs() < 1e-6,
            "{average} vs {}",
            seats[0]
        );
        let node = pf_node(
            State(state.clone()),
            Json(serde_json::from_value(serde_json::json!({ "path": [] })).unwrap()),
        )
        .await
        .unwrap();
        assert_eq!(
            out["publication"],
            serde_json::to_value(&node.publication).unwrap()
        );

        // My Hands can opt out of the per-hand array
        let Json(actions_only) = pf_action_evs(
            State(state.clone()),
            evs_req(serde_json::json!({ "path": [], "hands": false })),
        )
        .await
        .unwrap();
        assert_eq!(actions_only["evs"], serde_json::json!(actions));
        assert!(actions_only["hand"].is_null());
        assert!(actions_only["note"].is_null());
        assert_eq!(actions_only["publication"], out["publication"]);

        // a line's end is no decision, and a running solve is not read
        let err = evs(serde_json::json!([0, 0])).await.unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        status.lock().unwrap().state = "running".into();
        let err = evs(serde_json::json!([])).await.unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
    }
}

#[cfg(test)]
mod thread_tests {
    use super::default_threads;

    #[test]
    fn one_thread_per_physical_core() {
        assert_eq!(default_threads(16, 32), 16); // SMT: Ryzen 5950X
        assert_eq!(default_threads(10, 10), 10); // no SMT: Apple M1 Max
        assert_eq!(default_threads(16, 4), 4); // limited to four
        assert_eq!(default_threads(0, 1), 1);
    }
}

#[cfg(test)]
mod memory_cap_tests {
    use super::*;

    /// The cap is 80% of the free memory, so an open spot that makes room for
    /// the next one brings 80% of its own. A Mac's cap counts that spot
    /// already: twice would let the second spot be larger than the first.
    #[test]
    fn an_open_spot_makes_room_once() {
        if mem_cap_is_manual() {
            return;
        }
        assert_eq!(mem_cap_of(Some(10_000.0)), 8_000.0);
        assert_eq!(mem_cap_of(Some(100_000.0)), 48_000.0);
        let on_a_mac = cfg!(target_os = "macos");
        assert_eq!(credit_mb(1_000.0), if on_a_mac { 0.0 } else { 800.0 });
    }
}

#[cfg(test)]
mod hand_runouts_tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use serde_json::{json, Value};
    use tower::ServiceExt;

    async fn post_to(app: &Router, path: &str, body: Value) -> (StatusCode, String) {
        let request = Request::post(path)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let reply = app.clone().oneshot(request).await.unwrap();
        let status = reply.status();
        let body = to_bytes(reply.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    async fn ask(app: &Router, path: &str, body: Value) -> Value {
        let (status, reply) = post_to(app, path, body).await;
        assert_eq!(status, StatusCode::OK, "{path}: {reply}");
        serde_json::from_str(&reply).unwrap()
    }

    fn routes(state: Arc<AppState>) -> Router {
        Router::new()
            .route("/api/spot", post(build_spot))
            .route("/api/node", post(get_node))
            .route("/api/hand_runouts", post(hand_runouts))
            .merge(multiway_api::routes())
            .merge(multiway4_api::routes())
            .with_state(state)
    }

    /// A small two-player spot, a few rounds in. The suit twins are left as
    /// the solve leaves them: not filled in.
    async fn solved(board: &str) -> Router {
        let state = Arc::new(AppState::default());
        let app = routes(state.clone());
        let street = |bet: &str| json!({"bet": bet, "raise": "60", "donk": ""});
        let sizes = json!([street("50"), street("50"), street("75")]);
        let spot = json!({"board": board, "range_oop": "AK,KQ,QQ,88,T9s",
            "range_ip": "AQ,KJs,JJ,99,87s", "starting_pot": 10.0, "effective_stack": 30.0,
            "oop": sizes, "ip": sizes});
        ask(&app, "/api/spot", spot).await;
        let (solver, _) = session_solver(&state).map_err(|_| "no spot").unwrap();
        for _ in 0..8 {
            lock_unpoisoned(&solver).iterate();
        }
        app
    }

    fn steps(path: &str) -> Value {
        (path.split_whitespace())
            .map(|s| match s.parse::<usize>() {
                Ok(index) => json!({"type": "action", "index": index}),
                Err(_) => json!({"type": "card", "card": s}),
            })
            .collect()
    }

    async fn map(app: &Router, path: &str, player: usize, hand: &str) -> Value {
        let body = json!({"path": steps(path), "player": player, "hand": hand});
        ask(app, "/api/hand_runouts", body).await
    }

    /// The same line, and the same numbers but for the last place.
    fn alike(a: &(String, f64, f64), b: &(String, f64, f64)) -> bool {
        a.0 == b.0 && (a.1 - b.1).abs() < 1.01e-4 && (a.2 - b.2).abs() < 1.01e-3
    }

    /// A map's cell for a runout, by its cards: its line in words, how often
    /// it is played and what the hand puts in.
    fn cell(map: &Value, runout: &[&str]) -> (String, f64, f64) {
        let cards = map["cards"].as_array().unwrap();
        let at = runout.iter().fold(0, |at, card| {
            let k = cards.iter().position(|c| c == card);
            at * cards.len() + k.unwrap_or_else(|| panic!("{card} cannot come"))
        });
        let line = &map["legend"][map["line_idx"][at].as_u64().unwrap() as usize];
        (
            line["label"].as_str().unwrap().to_string(),
            map["line_prob"][at].as_f64().unwrap(),
            map["put_in"][at].as_f64().unwrap(),
        )
    }

    /// Every list of cells has `cells` entries, the empty ones where `none` says.
    fn check_cells(map: &Value, cells: usize, none: impl Fn(usize) -> bool) {
        for list in [
            "line_idx",
            "line_prob",
            "river_prob",
            "put_in",
            "added_put_in",
        ] {
            let list = map[list].as_array().unwrap();
            assert_eq!(list.len(), cells);
            assert!((list.iter().enumerate()).all(|(at, x)| x.is_null() == none(at)));
        }
        let lines = map["legend"].as_array().unwrap();
        let runouts: u64 = (lines.iter()).map(|l| l["runouts"].as_u64().unwrap()).sum();
        assert_eq!(runouts as usize, (0..cells).filter(|&at| !none(at)).count());
        for at in (0..cells).filter(|&at| !none(at)) {
            let of = |list: &str| map[list][at].as_f64().unwrap();
            assert!((0.0..=1.0).contains(&of("line_prob")));
            assert!((0.0..=1.0).contains(&of("river_prob")));
            let start = map["starting_put"].as_f64().unwrap();
            assert!((of("put_in") - of("added_put_in") - start).abs() < 2e-3);
        }
    }

    #[tokio::test]
    async fn hand_runouts_of_a_flop_have_every_turn_and_river() {
        let app = solved("Qh8d3c").await;
        // "KsAs" and "AsKs" are one hand
        let map = map(&app, "", 0, "KsAs").await;
        assert_eq!((&map["hand"], &map["player"]), (&json!("AsKs"), &json!(0)));
        assert_eq!(map["streets_left"], 2);
        assert_eq!(map["board"], json!(["Qh", "8d", "3c"]));
        let cards = map["cards"].as_array().unwrap();
        assert_eq!(cards.len(), 52 - 3 - 2);
        for gone in ["As", "Ks", "Qh", "8d", "3c"] {
            assert!(!cards.contains(&json!(gone)), "{gone} cannot come");
        }
        check_cells(&map, 47 * 47, |at| at / 47 == at % 47);
        // the pot is Browse's, and the line opens with what Browse says the
        // hand does most
        let node = ask(&app, "/api/node", json!({"path": []})).await;
        assert_eq!(map["pot"], node["pot"]);
        assert_eq!(map["starting_put"], node["put"][0]);
        let hands = node["players"][0]["hands"].as_array().unwrap();
        // As is card 51 and Ks card 47
        let own = (hands.iter())
            .find(|h| [&h["c1"], &h["c2"]].iter().all(|c| **c == 51 || **c == 47))
            .unwrap();
        let play: Vec<f64> = (own["strategy"].as_array().unwrap().iter())
            .map(|x| x.as_f64().unwrap())
            .collect();
        let most = usize::from(play[1] > play[0]);
        for line in map["legend"].as_array().unwrap() {
            assert_eq!(line["steps"][0], json!(most), "{play:?} {line}");
        }
    }

    #[tokio::test]
    async fn hand_runouts_of_a_turn_have_every_river() {
        let app = solved("Qh8d3c").await;
        let one = map(&app, "0 0 2s", 1, "JhJd").await;
        assert_eq!(
            (&one["streets_left"], &one["player"]),
            (&json!(1), &json!(1))
        );
        assert_eq!(one["board"], json!(["Qh", "8d", "3c", "2s"]));
        let cards = one["cards"].as_array().unwrap();
        assert_eq!(cards.len(), 52 - 4 - 2);
        assert!(!cards.contains(&json!("2s")) && !cards.contains(&json!("Jh")));
        check_cells(&one, 46, |_| false);
        // a turn card still to come after the bets of the flop: the whole map
        let two = map(&app, "0 1 1", 1, "KhJh").await;
        assert_eq!(two["streets_left"], 2);
        check_cells(&two, 47 * 47, |at| at / 47 == at % 47);
    }

    #[tokio::test]
    async fn hand_runouts_of_suit_twins_are_the_same() {
        // clubs, diamonds and spades are alike: CFR solves one of them
        let app = solved("Kh9h5h").await;
        let spades = map(&app, "", 0, "AsKs").await;
        let clubs = map(&app, "", 0, "AcKc").await;
        let turned = |c: &str| c.replace('s', "x").replace('c', "s").replace('x', "c");
        let cards: Vec<&str> = (spades["cards"].as_array().unwrap().iter())
            .map(|c| c.as_str().unwrap())
            .collect();
        let mut seen = std::collections::HashSet::new();
        for t in &cards {
            for r in cards.iter().filter(|r| *r != t) {
                let one = cell(&spades, &[t, r]);
                let two = cell(&clubs, &[&turned(t), &turned(r)]);
                assert!(alike(&one, &two), "{t}{r}: {one:?} {two:?}");
                seen.insert(one.2.to_bits());
            }
        }
        assert!(
            seen.len() > 100,
            "one answer everywhere would prove nothing"
        );
        // the same with the turn on the table, on both of the twin branches
        let spade = map(&app, "0 0 2s", 1, "AdQd").await;
        let club = map(&app, "0 0 2c", 1, "AdQd").await;
        for r in ["Js", "Jc", "Jd", "Jh", "7s", "7c", "3d"] {
            let (one, two) = (cell(&spade, &[r]), cell(&club, &[&turned(r)]));
            assert!(alike(&one, &two), "{r}: {one:?} {two:?}");
        }
    }

    #[tokio::test]
    async fn hand_runouts_that_cannot_be_are_refused() {
        let app = solved("Qh8d3c").await;
        for (path, player, hand, why) in [
            ("0 0 2s 0 0 2c", 0, "AsKs", "the river is already dealt"),
            ("0 1 0", 0, "AsKs", "the hand is over"),
            ("", 0, "AsAh", "AsAh is not in this player's range"),
            ("", 0, "QhQs", "Qh is on the board"),
            ("0 0 Kd", 0, "AdKd", "Kd is on the board"),
            ("", 0, "AsKx", "invalid"),
            ("", 0, "As", "a hand of two cards"),
            ("", 2, "AsKs", "player must be"),
            ("9", 0, "AsKs", "out of range"),
        ] {
            let body = json!({"path": steps(path), "player": player, "hand": hand});
            let (status, said) = post_to(&app, "/api/hand_runouts", body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{path} {hand}: {said}");
            assert!(said.contains(why), "{path} {hand}: {said}");
        }
        // three and four players have no such map, and neither has nothing
        let other = solved("Qh8d3c").await; // (building it takes the lock too)
        let _mw = multiway_api::MW_TEST_LOCK.lock().await;
        let spot = |ranges: Value, stacks: Value| {
            let none = json!({"bet": "", "raise": ""});
            json!({"board": "Ks9d4c2h", "ranges": ranges, "starting_pot": 20, "stacks": stacks,
                "sizes": [none, none, {"bet": "50", "raise": ""}], "max_raises": 0})
        };
        let three = spot(json!(["AA", "QQ", "JJ"]), json!([12, 18, 32]));
        ask(&app, "/api/mw/spot", three).await;
        let four = spot(json!(["AA", "QQ", "JJ", "TT"]), json!([12, 18, 32, 32]));
        ask(&other, "/api/mw4/spot", four).await;
        let body = json!({"path": [], "player": 0, "hand": "AsAh"});
        for app in [app, other, routes(Arc::new(AppState::default()))] {
            let (status, said) = post_to(&app, "/api/hand_runouts", body.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert!(said.contains("needs a two-player spot"), "{said}");
        }
    }
}
