//! Exact four-player postflop. Browse and the solve worker share one host
//! solver, updated between GPU rounds too. Each replacement gets its own
//! status, stop flags and lock journal. See crate::replace_postflop.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, post},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use solver::{
    cards::{card_from_str, card_to_string, cards_to_string, parse_cards},
    check_plan::{CheckPlan, POSTFLOP_EVERY},
    multiway4::{
        tree::Kind, Mw4NodeView, Mw4Progress, Mw4Solver, Mw4Spot, Mw4SpotConfig, Mw4TreeConfig, NP,
    },
    query::{ActionView, ExploitView, HistoryStep, PathStep},
    tree::{Action, StreetSizing},
    without_locks::KeepsPlay,
    Algorithm, Storage,
};

use crate::{
    bad_request, lock_unpoisoned,
    multiway_api::{
        clean_seat_name, shared_sizes, ExploitRequest, LastWords, MwHistoryPoint, SizeRow,
        SolveRequest, MAX_NODES,
    },
    panic_msg, replace_postflop, share, time_left,
    without_locks::{self, both, WithoutLocks},
    ApiError, AppState, NodeViewRequest,
};

mod checkpoint;
mod engine;
mod locks;

pub(crate) use checkpoint::save_path;

// Even the arena-free probe owns a betting tree and showdown tables.
// Avoid concurrent copies when two tabs estimate, build or open a save.
static PREPARING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const SMALLER: &str = "Try a turn or river, fewer sizes or a lower raise cap.";

pub(crate) fn routes() -> Router<Arc<AppState>> {
    routes_with_limits(MAX_NODES, f64::INFINITY)
}

// A router can have tighter budgets (also used to exercise both gates in
// tests without changing a process-wide environment variable).
#[derive(Clone, Copy)]
struct Limits {
    max_nodes: usize,
    max_mb: f64,
    max_gpu_bytes: u64,
}

impl Limits {
    /// For what comes on top of the open spot.
    fn cap_mb(self) -> f64 {
        crate::mem_cap_beside_mb().max(0.0).min(self.max_mb)
    }
}

pub(crate) fn routes_with_limits(max_nodes: usize, max_mb: f64) -> Router<Arc<AppState>> {
    routes_with_budgets(max_nodes, max_mb, u64::MAX)
}

pub(crate) fn routes_with_budgets(
    max_nodes: usize,
    max_mb: f64,
    max_gpu_bytes: u64,
) -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/mw4/estimate", post(estimate))
        .route("/api/mw4/spot", post(build))
        .route("/api/mw4/status", get(status))
        .route("/api/mw4/solve", post(solve))
        .route("/api/mw4/stop", post(stop))
        .route("/api/mw4/node", post(node))
        .route("/api/mw4/exploit", post(exploit))
        .route("/api/mw4/lock", post(locks::lock))
        .route("/api/mw4/unlock", post(locks::unlock))
        .route("/api/mw4/locks", get(locks::list))
        .route("/api/mw4/locks/list", get(locks::detail))
        .route("/api/mw4/locks/clear", post(locks::clear))
        .route("/api/mw4/locks/history", get(locks::history))
        .route("/api/mw4/locks/undo", post(locks::undo))
        .route("/api/mw4/locks/redo", post(locks::redo))
        .route("/api/mw4/save", post(checkpoint::save))
        .route("/api/mw4/load", post(checkpoint::load))
        .layer(Extension(Limits {
            max_nodes,
            max_mb,
            max_gpu_bytes,
        }))
}

// Most spots use the three-player format, one row per street. Native
// GTO4PF01 files can have a different menu for every seat. Preserve those
// menus in Setup so an estimate, or a later rebuild, uses the same tree.
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum Sizes {
    Shared(Vec<SizeRow>),
    BySeat([Vec<SizeRow>; NP]),
}

impl Sizes {
    fn parse(&self) -> Result<[[StreetSizing; 3]; NP], String> {
        let parse = |rows: &[SizeRow]| {
            if rows.len() > 3 {
                return Err("give at most three size rows (flop, turn, river)".into());
            }
            shared_sizes(rows)
        };
        match self {
            Self::Shared(rows) => {
                let menu = parse(rows)?;
                Ok(std::array::from_fn(|_| menu.clone()))
            }
            Self::BySeat([a, b, c, d]) => Ok([parse(a)?, parse(b)?, parse(c)?, parse(d)?]),
        }
    }

    fn from_tree(tree: &Mw4TreeConfig) -> Self {
        let rows = tree.sizing.each_ref().map(|menu| {
            menu.iter()
                .map(|row| SizeRow {
                    bet: crate::sizes_to_string(&row.bet),
                    raise: crate::sizes_to_string(&row.raise),
                })
                .collect::<Vec<_>>()
        });
        if rows.iter().all(|m| *m == rows[0]) {
            Self::Shared(rows[0].clone())
        } else {
            Self::BySeat(rows)
        }
    }

    fn padded(mut self) -> Self {
        let pad = |rows: &mut Vec<SizeRow>| rows.resize_with(3, SizeRow::default);
        match &mut self {
            Self::Shared(rows) => pad(rows),
            Self::BySeat(seats) => seats.iter_mut().for_each(pad),
        }
        self
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SpotRequest {
    board: String,
    #[serde(default)]
    dead: String,
    ranges: [String; NP],
    starting_pot: f64,
    stacks: [f64; NP],
    sizes: Sizes,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seats: Option<[String; NP]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    icm: Option<solver::icm::postflop::PostflopIcm>,
    /// Optional so a page choosing PCFR+ can budget the third arena up front.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    algorithm: Option<String>,
}

fn algorithm(name: &str) -> Result<Algorithm, String> {
    match Algorithm::parse(name) {
        Ok(a @ (Algorithm::Dcfr | Algorithm::PcfrPlus)) => Ok(a),
        _ => Err("four players support DCFR or PCFR+".into()),
    }
}

impl SpotRequest {
    fn config(&self) -> Result<Mw4SpotConfig, String> {
        let mut tree = Mw4TreeConfig::uniform(self.starting_pot, self.stacks[0], &[], &[]);
        tree.stacks = self.stacks;
        tree.sizing = self.sizes.parse()?;
        tree.rake_pct = self.rake_pct / 100.0;
        tree.rake_cap = self.rake_cap;
        tree.max_raises = self.max_raises.unwrap_or(tree.max_raises);
        tree.allin_threshold = self
            .allin_threshold
            .unwrap_or(crate::DEFAULT_ALLIN_THRESHOLD_PCT)
            / 100.0;
        tree.add_allin = self.add_allin;
        tree.icm = self.icm.clone();
        Ok(Mw4SpotConfig {
            board: self.board.clone(),
            dead: self.dead.clone(),
            ranges: self.ranges.clone(),
            tree,
        })
    }

    // Echo a complete form even when a client left settings at their
    // defaults or a native save used spaces or commas between cards.
    fn from_spot(
        spot: &Mw4Spot,
        algo: Algorithm,
        seats: Option<[String; NP]>,
    ) -> Result<Self, String> {
        let c = spot.config();
        let t = &c.tree;
        Ok(Self {
            board: cards_to_string(&parse_cards(&c.board)?),
            dead: cards_to_string(&parse_cards(&c.dead)?),
            ranges: c.ranges.clone(),
            starting_pot: t.starting_pot,
            stacks: t.stacks,
            sizes: Sizes::from_tree(t),
            rake_pct: t.rake_pct * 100.0,
            rake_cap: t.rake_cap,
            max_raises: Some(t.max_raises),
            allin_threshold: Some(t.allin_threshold * 100.0),
            add_allin: t.add_allin,
            seats: seats.map(|names| names.map(|n| clean_seat_name(&n))),
            icm: t.icm.clone(),
            algorithm: Some(algo.name().into()),
        })
    }
}

#[derive(Serialize)]
struct Estimate {
    nodes: usize,
    tree_bytes: u64,
    arena_bytes_f32: u64,
    arena_bytes_compressed: u64,
    recommended_storage: Storage,
    fits_memory: bool,
    mem_cap_mb: f64,
    #[serde(flatten)]
    device: engine::Info,
}

fn arena_bytes(spot: &Mw4Spot, storage: Storage, prediction: bool) -> u64 {
    let bytes = spot.arena_bytes(storage);
    if prediction {
        bytes + bytes / 2
    } else {
        bytes
    }
}

// Only the betting topology is stored. The node limit and arena layout,
// on the other hand, count *ordered* public histories. The two orders of
// the same turn and river share one rank table.
struct Layout {
    runs: [usize; 3],
    deck: Vec<u8>,
    nodes: usize,
    tree_bytes: u64,
}

impl Layout {
    fn new(spot: &Mw4Spot) -> Result<Self, String> {
        let cfg = spot.config();
        let board = parse_cards(&cfg.board)?;
        let dead = parse_cards(&cfg.dead)?;
        let deck: Vec<_> = (0..52)
            .filter(|c| !board.contains(c) && !dead.contains(c))
            .collect();
        let root = board.len() - 3;
        let mut runs = [1; 3];
        for i in root..2 {
            runs[i + 1] = runs[i] * (deck.len() - (i - root));
        }
        let t = spot.tree();
        let nodes = t.nodes.iter().map(|n| runs[n.street as usize]).sum();
        // Menus with many sizes can collapse to just one bet at this
        // stack depth. The configuration still owns all of the sizes.
        fn allocation<T>(v: &Vec<T>) -> usize {
            v.capacity() * size_of::<T>()
        }
        let mut bytes = size_of::<Mw4Spot>() + allocation(&t.nodes);
        for n in &t.nodes {
            bytes += allocation(&n.actions);
        }
        bytes += cfg.board.capacity() + cfg.dead.capacity();
        bytes += cfg.ranges.iter().map(String::capacity).sum::<usize>();
        for row in cfg.tree.sizing.iter().flatten() {
            bytes += allocation(&row.bet) + allocation(&row.raise) + allocation(&row.donk);
        }
        if let Some(icm) = &cfg.tree.icm {
            bytes +=
                allocation(&icm.payouts) + allocation(&icm.others) + allocation(&icm.field_groups);
            if let Some(bounties) = &icm.bounties {
                bytes += allocation(&bounties.seats);
            }
        }
        // Reserve room for the solver's private board/hand and payoff
        // tables too. A terminal may share a price table with other nodes.
        let hands = spot.hands().iter().map(Vec::len).sum::<usize>();
        let boards = runs[root..].iter().sum::<usize>();
        let ranks = if root == 0 {
            boards - runs[2] / 2
        } else {
            boards
        };
        // Each rank row has a 16-byte entry per hand. Allow for board
        // vectors, ranked-row headers, deals, suit maps and their inverses.
        bytes += spot.hands().iter().map(allocation).sum::<usize>();
        bytes += ranks * hands * 16 + boards * 384 + hands * (16 + 16 * spot.symmetry_count());
        bytes += t.nodes.len() * size_of::<usize>();
        let terminals = t
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, Kind::Fold | Kind::Showdown))
            .count();
        bytes += terminals * if cfg.tree.icm.is_some() { 3200 } else { 176 };
        Ok(Self {
            runs,
            deck,
            nodes,
            tree_bytes: bytes as u64,
        })
    }
}

impl Estimate {
    fn new(
        spot: &Mw4Spot,
        layout: &Layout,
        algo: Algorithm,
        live_cap_mb: f64,
        mem_cap_mb: f64,
    ) -> Self {
        let pred = algo == Algorithm::PcfrPlus;
        let arena_bytes_f32 = arena_bytes(spot, Storage::F32, pred);
        let arena_bytes_compressed = arena_bytes(spot, Storage::Compressed, pred);
        let tree_fits = layout.tree_bytes as f64 / 1e6 <= live_cap_mb;
        let fits = |bytes: u64| {
            tree_fits && bytes.saturating_add(layout.tree_bytes) as f64 / 1e6 <= mem_cap_mb
        };
        let recommended_storage =
            if fits(arena_bytes_f32) || arena_bytes_f32 <= arena_bytes_compressed {
                Storage::F32
            } else {
                Storage::Compressed
            };
        Self {
            nodes: layout.nodes,
            tree_bytes: layout.tree_bytes,
            arena_bytes_f32,
            arena_bytes_compressed,
            recommended_storage,
            device: engine::Info::estimate(solver::multiway4::gpu_bytes(
                spot,
                recommended_storage,
                algo,
            )),
            fits_memory: fits(arena_bytes_f32.min(arena_bytes_compressed)),
            mem_cap_mb,
        }
    }

    fn require_fit(&self) -> Result<(), ApiError> {
        if self.fits_memory {
            return Ok(());
        }
        Err(bad_request(format!(
            "Four players need {:.2} MB including the tree, over the RAM cap of {:.2} MB. {SMALLER}",
            (self.arena_bytes_f32.min(self.arena_bytes_compressed) + self.tree_bytes) as f64 / 1e6,
            self.mem_cap_mb,
        )))
    }
}

struct Prepared {
    spot: Arc<Mw4Spot>,
    algo: Algorithm,
    estimate: Estimate,
    secs: f64,
}

fn build_spot(cfg: Mw4SpotConfig, limits: Limits) -> Result<Mw4Spot, String> {
    Mw4Spot::new_with_limit(cfg, Some(limits.max_nodes)).map_err(|why| {
        if why.contains("node budget") {
            format!(
                "Four-player tree exceeds the {} node limit. {SMALLER}",
                limits.max_nodes
            )
        } else {
            why
        }
    })
}

async fn prepare(app: &AppState, req: &SpotRequest, limits: Limits) -> Result<Prepared, ApiError> {
    let algo = algorithm(req.algorithm.as_deref().unwrap_or("dcfr")).map_err(bad_request)?;
    let cfg = req.config().map_err(bad_request)?;
    let live_cap = limits.cap_mb();
    let credit = crate::old_arena_credit_mb(app)
        + crate::multiway_api::arena_credit_mb()
        + arena_credit_mb();
    let cap = (crate::mem_cap_mb().max(0.0) + credit).min(limits.max_mb);
    tokio::task::spawn_blocking(move || {
        let start = Instant::now();
        let spot = Arc::new(build_spot(cfg, limits)?);
        let layout = Layout::new(&spot)?;
        let estimate = Estimate::new(&spot, &layout, algo, live_cap, cap);
        Ok::<_, String>(Prepared {
            spot,
            algo,
            estimate,
            secs: start.elapsed().as_secs_f64(),
        })
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)
}

async fn estimate(
    State(app): State<Arc<AppState>>,
    Extension(limits): Extension<Limits>,
    Json(req): Json<SpotRequest>,
) -> Result<Json<Estimate>, ApiError> {
    let _preparing = PREPARING.lock().await;
    Ok(Json(prepare(&app, &req, limits).await?.estimate))
}

#[derive(Clone, Serialize)]
struct TreeInfo {
    board: String,
    nodes: usize,
    action_nodes: u32,
    entries: u64,
    hands: [usize; NP],
    arena_mb: f64,
    tree_mb: f64,
    storage: Storage,
    build_secs: f64,
    #[serde(flatten)]
    device: engine::Info,
}

/// What the solve takes, without its tree.
fn held_mb(s: &Mw4Solver) -> f64 {
    (s.arena_bytes() + s.kept_bytes()) as f64 / 1e6
}

impl TreeInfo {
    fn new(s: &Mw4Solver, nodes: usize, tree_bytes: u64, build_secs: f64) -> Self {
        let spot = s.spot();
        Self {
            board: spot.config().board.clone(),
            nodes,
            action_nodes: spot.tree().blocks,
            entries: spot.tree().entries,
            hands: spot.hands().each_ref().map(Vec::len),
            arena_mb: held_mb(s),
            tree_mb: tree_bytes as f64 / 1e6,
            storage: s.storage(),
            build_secs,
            device: engine::Info::of(s, s.algo),
        }
    }
}

#[derive(Clone, Default, Serialize)]
struct Status {
    state: &'static str,
    iteration: u32,
    solves: u32,
    // STOP can change the stored strategy without advancing the counter.
    // In that case the last chart point is still historical information,
    // but isn't a measurement of the strategy that would be saved.
    partial_round: bool,
    exploit_pct: f64,
    exploit_chips: f64,
    gaps: [f64; NP],
    evs: [f64; NP],
    elapsed_secs: f64,
    iters_per_sec: f64,
    /// About how many seconds the running solve still takes (`time_left.rs`),
    /// worked out when the status is read. None while nobody can say.
    left_secs: Option<f64>,
    #[serde(skip)]
    run: time_left::Run,
    #[serde(skip)]
    clock: Option<(Instant, u32)>,
    history: Vec<MwHistoryPoint>,
    tree: Option<TreeInfo>,
    spot_request: Option<SpotRequest>,
    algorithm: &'static str,
    lock_count: usize,
    locks_moved: bool,
    #[serde(flatten)]
    device: engine::Info,
    error: String,
    /// The play from before the locks, which Browse can show beside this one.
    without_locks: Option<WithoutLocks>,
    /// The accuracy of the solve whose play the first lock changed: that is not
    /// measured again once it is the one without locks.
    #[serde(skip)]
    unlocked_pct: Option<f64>,
}

impl Status {
    fn set_device(&mut self, device: engine::Info) {
        if let Some(tree) = self.tree.as_mut() {
            tree.device = device.clone();
        }
        self.device = device;
    }

    fn update_time(&mut self) {
        if let Some((start, base)) = self.clock {
            self.elapsed_secs = start.elapsed().as_secs_f64();
            self.iters_per_sec = (self.iteration - base) as f64 / self.elapsed_secs.max(1e-9);
        }
    }

    fn record(&mut self, p: Mw4Progress) {
        self.partial_round = false;
        self.iteration = p.iteration;
        self.exploit_pct = p.exploit_pct_pot;
        self.exploit_chips = p.exploit_chips;
        self.gaps = p.gaps;
        self.evs = p.evs;
        self.history.push(MwHistoryPoint {
            iteration: p.iteration,
            exploit_pct: p.exploit_pct_pot,
            elapsed_secs: self.elapsed_secs,
            at: Instant::now(),
        });
    }

    // A transfer can fail between two store writes. The round counter
    // stays where it was, but the last report is now historical only.
    fn finish(&mut self, result: std::thread::Result<Result<&'static str, String>>) {
        self.error = match result {
            Ok(Ok(state)) => {
                self.state = state;
                return;
            }
            Ok(Err(why)) => why,
            Err(p) => format!("four-player solve failed: {}", panic_msg(&*p)),
        };
        self.partial_round = true;
        self.state = "stopped";
    }

    fn invalidate_accuracy(&mut self) {
        self.partial_round = false;
        self.history.clear();
        self.gaps = [0.; NP];
        self.evs = [0.; NP];
        self.exploit_pct = 0.;
        self.exploit_chips = 0.;
    }

    fn measured_at(&self, iteration: u32) -> bool {
        !self.locks_moved
            && !self.partial_round
            && self
                .history
                .last()
                .is_some_and(|h| h.iteration == iteration)
    }
}

#[test]
fn a_partial_round_does_not_save_a_previous_measurement_at_the_same_iteration() {
    let mut st = Status::default();
    let measured = || Mw4Progress {
        iteration: 7,
        evs: [2.; NP],
        gaps: [1.; NP],
        exploit_chips: 1.,
        exploit_pct_pot: 5.,
        elapsed_secs: 1.,
    };
    st.record(measured());
    assert!(st.measured_at(7));
    assert!(!st.measured_at(8));
    st.finish(Ok(Err("download interrupted".into())));
    assert_eq!(st.error, "download interrupted");
    assert!(st.partial_round);
    assert_eq!(st.state, "stopped");
    assert!(!st.measured_at(7));
    assert_eq!(st.history.len(), 1);
    st.record(measured());
    st.finish(Err(Box::new("interrupted")));
    assert!(!st.measured_at(7));
    assert!(st.error.contains("interrupted"));
    st.record(measured());
    st.finish(Ok(Ok("done")));
    assert!(st.measured_at(7));
    st.locks_moved = true;
    assert!(!st.measured_at(7));
}

struct Game {
    solver: Mw4Solver,
    locks: locks::LockBook,
}

struct Session {
    // FIFO between rounds, so a Browse request cannot starve. Status and
    // STOP never wait behind a tree traversal to read or signal the worker.
    game: tokio::sync::Mutex<Option<Game>>,
    status: Mutex<Status>,
    worker: Mutex<Option<JoinHandle<()>>>,
    stop: Arc<AtomicBool>,
    discard: AtomicBool,
}

static CURRENT: Mutex<Option<Arc<Session>>> = Mutex::new(None);

fn current() -> Result<Arc<Session>, ApiError> {
    lock_unpoisoned(&CURRENT)
        .clone()
        .ok_or_else(|| bad_request("no four-player spot built yet"))
}

fn stale() -> ApiError {
    (
        StatusCode::CONFLICT,
        "the four-player spot was replaced".into(),
    )
}

pub(crate) fn running() -> bool {
    current().is_ok_and(|session| session.running())
}

/// A stopped or interrupted solve with no time for a last check.
#[cfg(test)]
pub(crate) fn left_in_a_round(error: Option<&str>) {
    let session = current().unwrap();
    let mut st = lock_unpoisoned(&session.status);
    if let Some(why) = error {
        st.finish(Ok(Err(why.into())));
    } else {
        st.partial_round = true;
        st.state = "stopped";
    }
}

// Hold the same guard as a Browse query, without depending on CPU speed
// or the size of the query to keep it busy throughout the STOP request.
#[cfg(all(test, feature = "card"))]
pub(crate) async fn while_browsing(work: impl std::future::Future<Output = ()>) {
    let session = current().unwrap();
    let _reader = session.game.lock().await;
    work.await;
}

pub(crate) fn arena_credit_mb() -> f64 {
    current()
        .ok()
        .and_then(|s| {
            lock_unpoisoned(&s.status)
                .tree
                .as_ref()
                .map(|t| crate::credit_mb(t.arena_mb))
        })
        .unwrap_or(0.0)
}

pub(crate) fn drop_session() {
    let old = lock_unpoisoned(&CURRENT).take();
    if let Some(session) = old {
        session.discard.store(true, Ordering::Release);
        session.stop_and_join();
        // Wait out any in-flight readers before spending the arena credit.
        session.game.blocking_lock().take();
    }
}

fn install(
    game: Game,
    tree: TreeInfo,
    req: SpotRequest,
    moved: bool,
    progress: Option<Mw4Progress>,
    in_file: bool,
) -> Status {
    let mut st = Status {
        without_locks: without_locks::opened(&game.solver, in_file),
        state: if game.solver.iteration() == 0 {
            "ready"
        } else {
            "done"
        },
        iteration: game.solver.iteration(),
        device: tree.device.clone(),
        tree: Some(tree),
        spot_request: Some(req),
        algorithm: game.solver.algo.name(),
        lock_count: game.locks.len(),
        locks_moved: moved,
        ..Default::default()
    };
    if let Some(pr) = progress.filter(|_| !moved) {
        st.record(pr);
    }
    *lock_unpoisoned(&CURRENT) = Some(Arc::new(Session {
        game: tokio::sync::Mutex::new(Some(game)),
        worker: Mutex::new(None),
        status: Mutex::new(st.clone()),
        stop: Arc::new(AtomicBool::new(false)),
        discard: AtomicBool::new(false),
    }));
    st
}

async fn build(
    State(app): State<Arc<AppState>>,
    Extension(limits): Extension<Limits>,
    Json(req): Json<SpotRequest>,
) -> Result<Json<TreeInfo>, ApiError> {
    let _preparing = PREPARING.lock().await;
    let Prepared {
        spot,
        algo,
        estimate,
        secs,
    } = prepare(&app, &req, limits).await?;
    estimate.require_fit()?;
    let mut form = SpotRequest::from_spot(&spot, algo, req.seats).map_err(bad_request)?;
    // Preserve the typed size notation so that BUILD followed by SOLVE
    // does not report a changed spot merely because a comma became a space.
    form.sizes = req.sizes.padded();
    replace_postflop(app, move |_, old| {
        drop(old);
        let mut solver = Mw4Solver::new(spot, estimate.recommended_storage);
        solver.algo = algo;
        let tree = TreeInfo::new(&solver, estimate.nodes, estimate.tree_bytes, secs);
        install(
            Game {
                solver,
                locks: locks::LockBook::default(),
            },
            tree.clone(),
            form,
            false,
            None,
            false,
        );
        Ok(tree)
    })
    .await
}

async fn status() -> Json<Status> {
    let mut st = current()
        .map(|s| lock_unpoisoned(&s.status).clone())
        .unwrap_or_else(|_| Status {
            state: "idle",
            device: engine::Info::estimate(0),
            ..Default::default()
        });
    // The first iteration on a turn may take many seconds. Status never
    // waits for the solver mutex, even during the last accuracy check.
    st.update_time();
    if st.state == "running" {
        st.left_secs = crate::multiway_api::time_left(&st.run, st.iteration, &st.history);
    }
    Json(st)
}

impl Session {
    fn running(&self) -> bool {
        lock_unpoisoned(&self.status).state == "running"
    }

    fn require_idle(&self) -> Result<(), ApiError> {
        if self.discard.load(Ordering::Acquire) {
            return Err(stale());
        }
        if self.running() {
            return Err((
                StatusCode::CONFLICT,
                "stop the four-player solve first".into(),
            ));
        }
        Ok(())
    }

    fn stop_and_join(&self) {
        // Also interrupt a start waiting for a previous card user.
        self.stop.store(true, Ordering::Release);
        let mut worker = lock_unpoisoned(&self.worker);
        self.stop.store(true, Ordering::Release);
        if let Some(w) = worker.take() {
            let _ = w.join();
        }
    }

    fn start(
        self: Arc<Self>,
        app: Arc<AppState>,
        req: SolveRequest,
        limits: Limits,
    ) -> Result<(), ApiError> {
        let mut worker = lock_unpoisoned(&self.worker);
        self.require_idle()?;
        if let Some(w) = worker.take() {
            let _ = w.join();
        }
        let engine;
        {
            let mut slot = self.game.blocking_lock();
            let solver = &mut slot.as_mut().ok_or_else(stale)?.solver;
            let algo = req
                .algorithm
                .as_deref()
                .map(algorithm)
                .transpose()
                .map_err(bad_request)?
                .unwrap_or(solver.algo);
            let bytes = arena_bytes(solver.spot(), solver.storage(), algo == Algorithm::PcfrPlus);
            // Once built, switching to PCFR+ can allocate one more store.
            // A manual cap bounds the whole spot, a dynamic one the extra RAM.
            if bytes > solver.arena_bytes() {
                let total = bytes as f64 / 1e6
                    + lock_unpoisoned(&self.status).tree.as_ref().unwrap().tree_mb;
                let extra = (bytes - solver.arena_bytes()) as f64 / 1e6;
                let required = if crate::mem_cap_is_manual() {
                    total
                } else {
                    extra
                };
                if total > limits.max_mb || required > crate::mem_cap_beside_mb() {
                    return Err(bad_request(format!(
                        "PCFR+ needs {:.2} MB more than DCFR, over the RAM cap. Use DCFR or rebuild with fewer sizes.", extra
                    )));
                }
            }
            if self.discard.load(Ordering::Acquire) {
                return Err(stale());
            }
            let engine_name = req.engine.as_deref().unwrap_or("auto");
            engine::Engine::preflight(engine_name, solver, algo, limits.max_gpu_bytes)
                .map_err(bad_request)?;
            self.stop.store(false, Ordering::Release);
            share::make_way(&app);
            let without_locks = {
                let (pct, said, tree_mb) = {
                    let st = lock_unpoisoned(&self.status);
                    let tree_mb = st.tree.as_ref().unwrap().tree_mb;
                    (st.unlocked_pct, st.without_locks.clone(), tree_mb)
                };
                let to_come = bytes.saturating_sub(solver.arena_bytes());
                let room = (
                    solver.arena_bytes() as f64 / 1e6 + tree_mb,
                    to_come as f64 / 1e6,
                );
                without_locks::keep(solver, pct, room, said)
            };
            let device;
            (engine, device) = engine::Engine::prepare(
                engine_name,
                solver,
                algo,
                req.max_iterations,
                &self.stop,
                limits.max_gpu_bytes,
            )
            .map_err(bad_request)?;
            if self.discard.load(Ordering::Acquire) {
                return Err(stale());
            }
            let mut st = lock_unpoisoned(&self.status);
            solver.algo = algo;
            st.without_locks = without_locks;
            st.set_device(device);
            st.state = "running";
            st.algorithm = algo.name();
            if let Some(spot) = &mut st.spot_request {
                spot.algorithm = Some(algo.name().into());
            }
            st.clock = Some((Instant::now(), st.iteration));
            let every = req.check_every.unwrap_or(POSTFLOP_EVERY);
            let target = req.target_exploit_pct;
            st.run = time_left::Run::new(target, req.max_iterations, every, &self.stop);
            st.solves = st.solves.saturating_add(1);
            st.error.clear();
            // The new run has no measurement yet. In particular, a STOP
            // before its first check cannot reuse the previous run's EV.
            st.invalidate_accuracy();
            st.elapsed_secs = 0.0;
            st.iters_per_sec = 0.0;
        }
        let session = self.clone();
        let launch = std::thread::Builder::new()
            .name("four-player".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    session.run(req, engine)
                }));
                let mut st = lock_unpoisoned(&session.status);
                st.update_time();
                st.clock = None;
                st.finish(result);
            });
        *worker = Some(launch.map_err(|e| {
            let mut st = lock_unpoisoned(&self.status);
            st.state = "stopped";
            st.clock = None;
            st.error = e.to_string();
            bad_request(st.error.clone())
        })?);
        Ok(())
    }

    /// The game for the next round, or None once `give_up` says so: Browse
    /// can hold a flop for long, and STOP does not wait for it.
    fn turn(
        &self,
        give_up: impl Fn() -> bool,
    ) -> Option<tokio::sync::MutexGuard<'_, Option<Game>>> {
        loop {
            // fair: this fails while a reader is in the queue
            if let Ok(game) = self.game.try_lock() {
                return Some(game);
            }
            if give_up() {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn run(&self, req: SolveRequest, mut engine: engine::Engine) -> Result<&'static str, String> {
        let base = lock_unpoisoned(&self.status).iteration;
        let end = base.saturating_add(req.max_iterations);
        let mut plan =
            CheckPlan::postflop(base, req.target_exploit_pct).every(base, req.check_every);
        let mut checked = None;
        // STOP leaves a long round where it is, and an accuracy check that
        // cannot be done soon. On a flop either one can take minutes, and
        // whatever is opened next waits for this worker.
        let last_words = LastWords {
            stop: &self.stop,
            discard: &self.discard,
            stopped: Default::default(),
        };
        // How long the last accuracy check took. Before the first one, the
        // last round: a check takes at least as long.
        let mut check = Duration::ZERO;
        loop {
            // A Browse reader already has the last downloaded strategy.
            // Don't hold the card waiting to start another GPU check on STOP.
            let Some(mut slot) = self.turn(|| {
                (engine.is_gpu() && self.stop.load(Ordering::Acquire))
                    || last_words.too_late(Instant::now(), check)
            }) else {
                return Ok("stopped");
            };
            let Some(game) = slot.as_mut() else {
                return Ok("stopped");
            };
            let s = &mut game.solver;
            if self.discard.load(Ordering::Acquire) {
                return Ok("stopped");
            }
            if s.iteration() < end && !self.stop.load(Ordering::Acquire) {
                let began = Instant::now();
                let whole = engine.iterate(s, &|| self.stop.load(Ordering::Relaxed))?;
                let mut st = lock_unpoisoned(&self.status);
                st.update_time();
                st.tree.as_mut().unwrap().arena_mb = held_mb(s);
                st.partial_round = !whole && s.iteration() > 0;
                if whole {
                    st.iteration = s.iteration();
                    st.locks_moved = false;
                    if checked.is_none() {
                        check = began.elapsed();
                    }
                } else {
                    // nothing to measure: not one round, or none since a lock
                    if s.iteration() == 0 || st.locks_moved {
                        return Ok("stopped");
                    }
                    // a part of a round changes the play too
                    checked = None;
                }
            }
            let stopping = self.stop.load(Ordering::Acquire);
            let done = s.iteration() >= end;
            if self.discard.load(Ordering::Acquire) {
                return Ok("stopped");
            }
            if (done || stopping || plan.due(s.iteration())) && checked != Some(s.iteration()) {
                let began = Instant::now();
                // A cancelled GPU pass already copied the decision stores
                // back. Keep the final report for quick spots, but don't
                // start another long sweep when the user has asked to stop.
                let gpu = engine.is_gpu();
                const GPU_FINAL_CHECK: Duration = Duration::from_millis(100);
                let quit = || {
                    last_words.too_late(began, check)
                        || (gpu
                            && self.stop.load(Ordering::Relaxed)
                            && (check >= GPU_FINAL_CHECK || began.elapsed() >= GPU_FINAL_CHECK))
                };
                let Some(pr) = engine.progress(s, &quit)? else {
                    return Ok("stopped");
                };
                check = began.elapsed();
                let reached = pr.exploit_pct_pot <= req.target_exploit_pct;
                checked = Some(pr.iteration);
                plan.measured(pr.iteration, pr.exploit_pct_pot);
                let mut st = lock_unpoisoned(&self.status);
                st.update_time();
                if !st.locks_moved {
                    st.record(pr);
                }
                if reached && !self.stop.load(Ordering::Acquire) {
                    return Ok("done");
                }
            }
            if stopping {
                return Ok("stopped");
            }
            if done {
                return Ok("done");
            }
        }
    }
}

async fn solve(
    State(app): State<Arc<AppState>>,
    Extension(limits): Extension<Limits>,
    Json(req): Json<SolveRequest>,
) -> Result<Json<Value>, ApiError> {
    if !matches!(req.engine.as_deref(), None | Some("cpu" | "auto" | "gpu")) {
        return Err(bad_request("engine must be auto, gpu or cpu"));
    }
    if !req.target_exploit_pct.is_finite() || req.target_exploit_pct < 0.0 {
        return Err(bad_request("target_exploit_pct must be nonnegative"));
    }
    let session = current()?;
    session.require_idle()?;
    tokio::task::spawn_blocking(move || session.start(app, req, limits))
        .await
        .map_err(|e| bad_request(e.to_string()))??;
    Ok(Json(json!({"ok": true})))
}

async fn stop() -> Result<Json<Value>, ApiError> {
    if let Ok(session) = current() {
        tokio::task::spawn_blocking(move || session.stop_and_join())
            .await
            .map_err(|e| bad_request(e.to_string()))?;
    }
    Ok(Json(json!({"ok": true})))
}

/// Read handlers may run between iterations. A write takes the worker gate
/// before the game and rechecks the state, so it cannot race a solve start.
async fn with_game<T: Send + 'static>(
    write: bool,
    f: impl FnOnce(&mut Game, &Session) -> Result<T, String> + Send + 'static,
) -> Result<Json<T>, ApiError> {
    let session = current()?;
    if write {
        session.require_idle()?;
    }
    tokio::task::spawn_blocking(move || {
        let _exclusive = write.then(|| lock_unpoisoned(&session.worker));
        if write {
            session.require_idle()?;
        }
        let mut game = session.game.blocking_lock();
        let game = game.as_mut().ok_or_else(stale)?;
        if session.discard.load(Ordering::Acquire) {
            return Err(stale());
        }
        let result = f(game, &session);
        if session.discard.load(Ordering::Acquire) {
            return Err(stale());
        }
        Ok(Json(result.map_err(bad_request)?))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
}

/// Early on a flop Browse prices the whole tree, as long as a round takes.
/// It lets go of the game as soon as nobody waits for the answer: another
/// spot takes this one's place, or the page hung up to ask for something
/// else, which drops this future.
async fn price<T: Send + 'static>(
    f: impl FnOnce(&mut Mw4Solver, &(dyn Fn() -> bool + Sync)) -> Result<Option<T>, String>
        + Send
        + 'static,
) -> Result<Json<T>, ApiError> {
    struct HungUp(Arc<AtomicBool>);
    impl Drop for HungUp {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let gone = Arc::new(AtomicBool::new(false));
    let _hung_up = HungUp(gone.clone());
    with_game(false, move |game, session| {
        let quit = || gone.load(Ordering::Relaxed) || session.discard.load(Ordering::Relaxed);
        f(&mut game.solver, &quit)?.ok_or_else(|| "nobody waits for this decision".into())
    })
    .await
}

#[derive(Serialize)]
struct NodeReply {
    #[serde(flatten)]
    view: Mw4NodeView,
    /// The same decision before the locks (`also_without_locks`).
    #[serde(skip_serializing_if = "Option::is_none")]
    without_locks: Option<Mw4NodeView>,
    dead: Vec<String>,
    history: Vec<HistoryStep>,
}

async fn node(Json(req): Json<NodeViewRequest>) -> Result<Json<NodeReply>, ApiError> {
    price(move |solver, quit| {
        let history = history(solver.spot(), &req.path)?;
        let (view, before) = both(solver, req.also_without_locks, |s| {
            let mut view = s.node_view_until(&req.path, quit)?;
            if let (Some(view), Some(here)) = (&mut view, history.last()) {
                view.street = here.street;
            }
            Ok(view)
        })?;
        let Some(view) = view else {
            return Ok(None);
        };
        let dead = parse_cards(&solver.spot().config().dead)?
            .into_iter()
            .map(card_to_string)
            .collect();
        Ok(Some(NodeReply {
            view,
            without_locks: before.flatten(),
            history,
            dead,
        }))
    })
    .await
}

async fn exploit(Json(req): Json<ExploitRequest>) -> Result<Json<ExploitView>, ApiError> {
    price(move |solver, quit| solver.exploit_view_until(&req.path, req.exploiter, quit)).await
}

// The solver's view describes the current node. Build Browse's ribbon in
// one topology walk, without re-pricing any ancestor or folding suit twins.
fn history(spot: &Mw4Spot, path: &[PathStep]) -> Result<Vec<HistoryStep>, String> {
    let nodes = &spot.tree().nodes;
    let cfg = &spot.config().tree;
    let mut idx = 0;
    let mut dealt = Vec::new();
    let mut out = Vec::with_capacity(path.len() + 1);
    for i in 0..=path.len() {
        let n = &nodes[idx];
        let pot = n.put.iter().sum();
        let mut step = HistoryStep {
            kind: "terminal".into(),
            player: None,
            stack: 0.0,
            pot,
            street: n.street,
            actions: vec![],
            chosen: None,
            card: None,
        };
        match n.kind {
            Kind::Action(p) => {
                let behind = cfg.root_put() + cfg.stacks[p];
                step.kind = "action".into();
                step.player = Some(p as u8);
                step.stack = behind - n.put[p];
                step.actions = n
                    .actions
                    .iter()
                    .map(|&(a, child)| {
                        let put = nodes[child].put[p];
                        let (kind, amount) = match a {
                            Action::Check => ("check", 0.0),
                            Action::Fold => ("fold", 0.0),
                            Action::Call(_) => ("call", put - n.put[p]),
                            Action::Bet(x) => ("bet", x),
                            Action::Raise(x) => ("raise", x),
                        };
                        ActionView {
                            label: a.label(pot, put + 1e-9 >= behind),
                            kind: kind.into(),
                            amount,
                        }
                    })
                    .collect();
            }
            // The four-seat tree stores the street which just ended.
            // Browse labels a card and its picker by the street it starts.
            Kind::Chance(child) => {
                step.kind = "card".into();
                step.street = nodes[child].street;
            }
            _ => {}
        }
        match (n.kind, path.get(i)) {
            (_, None) => {}
            (Kind::Action(_), Some(PathStep::Action { index })) => {
                idx = n.actions.get(*index).ok_or("invalid action")?.1;
                step.chosen = Some(*index);
            }
            (Kind::Chance(child), Some(PathStep::Card { card })) => {
                let c = card_from_str(card)?;
                dealt.push(c);
                spot.board_id(&dealt)?;
                step.card = Some(card_to_string(c));
                idx = child;
            }
            _ => return Err(format!("invalid path step {i}")),
        }
        out.push(step);
    }
    Ok(out)
}
