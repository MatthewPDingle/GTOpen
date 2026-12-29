//! CUDA-accelerated CFR: level-synchronous batched traversal of the game
//! tree, with regrets/strategy resident in VRAM.
//!
//! Supports DCFR/CFR+, fixed node locks, suit isomorphism and either CPU
//! storage mode. GPU arithmetic remains f32; a solve too big for the card
//! may keep smaller numbers there (small.rs). Queries and saves use a CPU
//! `Solver`; call `sync_to_cpu` to download its arenas. A `Solver` built
//! without host arenas (`Solver::without_arenas`) instead receives a compact
//! copy of the average strategy at the end (`finish_compact`); such a solve
//! can keep the arenas of some turn groups in host memory (`paging.rs`).

mod arena;
#[cfg(feature = "preflop-research")]
mod continuation;
mod paging;
pub mod plan;
pub(crate) mod seven_deuce;
pub(crate) mod small;
pub(crate) mod wddm;
#[cfg(feature = "preflop-research")]
pub use continuation::{StoredContinuationGpu, StoredWorkspace, SymmetricContinuationGpu};
pub use paging::PageTiming;
#[cfg(feature = "preflop-research")]
mod continuation_capacity;
#[cfg(feature = "preflop-research")]
pub use continuation_capacity::stored_capacity_plan;
#[cfg(feature = "preflop-research")]
mod continuation_paging;
use std::sync::Arc;

use crate::device::driver::{
    sys, CudaContext, CudaFunction, CudaGraph, CudaModule, CudaSlice, CudaStream, DevicePtr,
    LaunchConfig, PushKernelArg,
};
use arena::{ArenaLayout, ZeroCheck};
#[cfg(feature = "preflop-research")]
pub use continuation_paging::{ContinuationWorkspace, PagedContinuationGpu};
use paging::{PageKind, Pager};
pub use plan::RiverMode;
use plan::{GpuPlan, HuLayout, LevelSpan, PlanOptions, SweepSpans};
use rayon::prelude::*;
use small::Small;

use crate::{
    cfr::{Algorithm, Discounts, Solver},
    clusters::{self, Branch, Clusters},
    store::Store,
};

/// VRAM a plan must leave free on top of its buffers (the budget checks).
const HEADROOM: u64 = 512 * 1024 * 1024;

/// Device bytes of the lock-sigma buffer `update_locks` uploads for `solver`
/// (at least one word: device buffers are never empty).
fn lock_payload_bytes(solver: &Solver) -> u64 {
    solver.locks.values().map(Vec::len).sum::<usize>().max(1) as u64 * 4
}

/// Device bytes of the fit buffers `update_fits` uploads for `solver` (one
/// stride plus two index words per fit, at least one fit's worth).
fn fit_payload_bytes(solver: &Solver) -> u64 {
    solver.fit_entries().len().max(1) as u64 * (FIT_STRIDE as u64 + 2) * 4
}

/// Lock and fit payloads together (see [`PAYLOAD_PLACEHOLDER`]).
fn payload_bytes(solver: &Solver) -> u64 {
    lock_payload_bytes(solver) + fit_payload_bytes(solver)
}

/// The part of [`payload_bytes`] that `GpuPlan::table_bytes` already counts:
/// one lock-sigma word, one fit stride and its two index words.
const PAYLOAD_PLACEHOLDER: u64 = (1 + FIT_STRIDE as u64 + 2) * 4;

/// Layout choices for [`GpuSolver::with_options`] and [`estimate_hu_bytes`].
/// `None` fields take the defaults described on each.
#[derive(Clone, Debug, Default)]
pub struct HuGpuOptions {
    /// VRAM budget in bytes. None: the device's free memory
    /// ([`vram_info_mb`]); unlimited when it cannot be queried. The check
    /// counts every device buffer, including the solver's actual lock and fit
    /// payloads, and stays in force after construction: `update_locks`,
    /// `update_fits` and the trust readout's read-reach buffer refuse an
    /// allocation that would exceed it (before allocating anything).
    /// [`GpuSolver::new_with_budget`] keeps the upstream rule instead: checked
    /// once, at construction.
    pub budget_bytes: Option<u64>,
    /// Terminal cfvs in the per-level scratch (plan.rs `PlanOptions`).
    /// None: on unless the game is general-sum (rake / ICM) or "trust the
    /// read" is active, the two cases whose evaluations reuse terminal
    /// values. Forcing it on is always correct: evaluations then recompute
    /// the terminals they would have reused.
    pub terminal_scratch: Option<bool>,
    /// Whole-tree action arenas (direct DMA) instead of the compact packing of
    /// reached nodes. None: full when the host store is f32 and it fits the
    /// budget (the upstream rule); turn-grouped layouts use compact arenas
    /// unless this is Some(true). Some(true) requires f32 host storage.
    pub full_arenas: Option<bool>,
    /// Sweep the subtrees below the first chance layer (turn cards for a flop
    /// root, river cards for a turn root) in groups of at most this many
    /// cards, so that only one group's reach and cfv scratch is on the device
    /// at a time (`GpuPlan::regroup`; same arithmetic, bit for bit). None:
    /// the resident layout when it fits the budget, otherwise the fewest
    /// groups that fit. Some(0): never group (the upstream layout). Turn
    /// groups keep terminal cfvs in the scratch and refuse locks, fits and
    /// "trust the read".
    pub max_cards_per_group: Option<usize>,
    /// Keep the solve in small numbers on the device: 16 bits instead of f32,
    /// and the river as given (a spot that starts there always 16). Needs
    /// [`crate::Storage::Compressed`]. [`GpuSolver::new_auto`] picks it by
    /// itself, and only for solves that do not fit the card whole in f32.
    pub small: Option<RiverMode>,
    /// Solve one card of each group of similar turn and river cards: a smaller
    /// game, only good to start the real one from (`first_pass.rs`).
    pub clusters: Option<Clusters>,
    /// Host paging of turn groups, for trees whose arenas do not fit the
    /// device even one first-layer card at a time (big trees on small-VRAM
    /// GPUs). Only for a solver built with [`Solver::without_arenas`] (a
    /// compact host store, see `finish_compact`); a solver with host arenas
    /// never pages. The arenas of the groups that do not fit live in
    /// page-locked host memory and pass through two device windows while
    /// their sweep runs (`paging.rs`; same arithmetic, bit for bit). None:
    /// only when the groups do not fit (with `max_cards_per_group: None`,
    /// when not even single-card groups fit), with as few paged bytes as the
    /// budget allows. Some(false): never. Some(true): page every group
    /// (tests, transfer measurements). [`estimate_compact_host_layout`]
    /// predicts the choice.
    pub host_paging: Option<bool>,
    /// Page-locked host memory host paging may allocate: the paged groups'
    /// regrets and strategy sums (`PagingInfo::host_pinned_bytes`), checked
    /// before anything is allocated. The strategy-sum half stays pinned
    /// after the solve, in the compact strategy `finish_compact` attaches
    /// (`PagingInfo::host_pinned_after_solve_bytes`). A layout that needs
    /// more is refused with the bytes it needs. Only the page-locked
    /// images count: the resident groups' strategy sums are downloaded to
    /// ordinary host memory by `finish_compact`. None: unlimited.
    pub host_budget_bytes: Option<u64>,
}

impl HuGpuOptions {
    fn small_for(&self, root_street: u8) -> Option<RiverMode> {
        self.small.map(|river| match root_street {
            0 | 1 => river,
            _ => RiverMode::Exact16,
        })
    }
}

/// The host paging of a layout.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct PagingInfo {
    /// Turn groups in sweep order: paged or resident.
    pub paged: Vec<bool>,
    pub paged_groups: usize,
    pub resident_groups: usize,
    /// Device windows (2, or 1 with one paged group).
    pub windows: usize,
    /// Page-locked host memory: regrets + strategy sums of the paged groups.
    pub host_pinned_bytes: u64,
    /// Of it, the strategy sums: still pinned after the solve, in the
    /// compact strategy (`finish_compact`); the regrets are freed.
    pub host_pinned_after_solve_bytes: u64,
    /// Regrets + strategy sums of the resident region (root part + resident
    /// groups) on the device.
    pub resident_arena_bytes: u64,
    /// PCIe bytes per iteration (exact; plus the strategy uploads of an
    /// exploitability check: `eval_h2d_bytes` per player and mode).
    pub h2d_bytes_per_iter: u64,
    pub d2h_bytes_per_iter: u64,
    pub eval_h2d_bytes: u64,
}

impl PagingInfo {
    fn new(paged: Vec<bool>, a: &plan::PagedArenas) -> PagingInfo {
        let (up, down) = a.iteration_bytes();
        let n = paged.iter().filter(|&&x| x).count();
        PagingInfo {
            resident_groups: paged.len() - n,
            paged_groups: n,
            paged,
            windows: a.windows,
            host_pinned_bytes: a.host_bytes(),
            host_pinned_after_solve_bytes: a.strategy_host_bytes(),
            resident_arena_bytes: (a.resident[0] + a.resident[1]) as u64 * 8,
            h2d_bytes_per_iter: up,
            d2h_bytes_per_iter: down,
            eval_h2d_bytes: (a.paged[0] + a.paged[1]) as u64 * 4,
        }
    }
}

/// What [`estimate_hu_layout`] predicts [`GpuSolver::with_options`] does.
#[derive(Clone, Debug, Default)]
pub struct HuGpuEstimate {
    /// Device bytes of the chosen layout; when nothing fits, of the smallest
    /// layout tried (one first-layer card per group, or resident).
    pub bytes: HuGpuBytes,
    /// First-layer card groups of that layout (empty = resident).
    pub groups: Vec<Vec<u8>>,
    /// The budget admits the layout.
    pub fits: bool,
    /// `with_options`' error when it does not.
    pub error: Option<String>,
    /// Host paging of the chosen layout (None: everything on the device).
    pub paging: Option<PagingInfo>,
    /// Host bytes of the plan (`GpuPlan::host_bytes`), held while the device
    /// solver is built.
    pub plan_host_bytes: u64,
}

/// Device bytes of a heads-up GPU solve by buffer class.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct HuGpuBytes {
    /// Regret + strategy arenas (f32).
    pub arenas: u64,
    /// Both players' reach buffers.
    pub reach: u64,
    /// Counterfactual values (resident terminals + per-level scratch).
    pub cfv: u64,
    /// Read-only tables: per-node arrays, work lists, hands, river tables.
    pub tables: u64,
    /// "Trust the read" extras (read reach, free villain arenas); 0 otherwise.
    pub read: u64,
    /// Free memory the budget check keeps on top (512 MiB).
    pub headroom: u64,
}

impl HuGpuBytes {
    pub fn total(&self) -> u64 {
        self.arenas + self.reach + self.cfv + self.tables + self.read + self.headroom
    }
}

fn auto_terminal_scratch(solver: &Solver) -> bool {
    !solver.spot.tree.config.general_sum() && solver.rnr_active().is_none()
}

/// What [`GpuSolver::with_options`] would allocate for `spot` with f32 host
/// storage, no "trust the read" and no locks or fits (CPU only: builds the
/// plan, no CUDA).
/// Budget None: unlimited (so `max_cards_per_group: None` never groups).
pub fn estimate_hu_bytes(spot: &crate::game::Spot, use_iso: bool, o: &HuGpuOptions) -> HuGpuBytes {
    estimate_hu_layout(spot, use_iso, o).bytes
}

/// [`estimate_hu_bytes`] with the chosen first-layer card groups and
/// whether the budget admits the layout (CPU only). For a solver with host
/// arenas ([`Solver::new`], [`Solver::with_storage`]), which never pages:
/// `host_paging: Some(true)` is refused, as by `with_options`.
pub fn estimate_hu_layout(
    spot: &crate::game::Spot,
    use_iso: bool,
    o: &HuGpuOptions,
) -> HuGpuEstimate {
    estimate_layout(spot, use_iso, o, false)
}

/// [`estimate_hu_layout`] for a solver built with [`Solver::without_arenas`]
/// (a compact host store): compact arenas, and host-paged turn groups as
/// `host_paging` allows. Exactly what `with_options` builds for such a
/// solver (CPU only).
pub fn estimate_compact_host_layout(
    spot: &crate::game::Spot,
    use_iso: bool,
    o: &HuGpuOptions,
) -> HuGpuEstimate {
    estimate_layout(spot, use_iso, o, true)
}

fn estimate_layout(
    spot: &crate::game::Spot,
    use_iso: bool,
    o: &HuGpuOptions,
    compact_host: bool,
) -> HuGpuEstimate {
    let terminal_scratch = o
        .terminal_scratch
        .unwrap_or(!spot.tree.config.general_sum());
    let small = o.small_for(spot.tree.root_street);
    let plan = GpuPlan::build_with(
        spot,
        use_iso,
        &PlanOptions {
            terminal_scratch,
            small,
            clusters: o.clusters,
        },
    );
    let plan_host_bytes = plan.host_bytes();
    let (o, paging) = match host_store_options(o, compact_host) {
        Ok(x) => x,
        Err(msg) => {
            return HuGpuEstimate {
                fits: false,
                error: Some(msg),
                plan_host_bytes,
                ..Default::default()
            }
        }
    };
    let blocker = (o.terminal_scratch == Some(false)).then_some("terminal cfvs forced resident");
    let budget = o.budget_bytes.unwrap_or(u64::MAX);
    match choose_layout(
        spot, &plan, &o, budget, true, false, None, blocker, 0, paging,
    ) {
        Ok(c) => HuGpuEstimate {
            bytes: c.bytes,
            groups: c.groups.map(|(_, g)| g).unwrap_or_default(),
            fits: true,
            error: None,
            paging: c.paged.map(|(p, a)| PagingInfo::new(p, &a)),
            plan_host_bytes,
        },
        Err(n) => HuGpuEstimate {
            bytes: n.bytes,
            groups: n.groups,
            fits: false,
            error: Some(n.msg),
            paging: None,
            plan_host_bytes,
        },
    }
}

/// The options `with_options` applies for a host store with arenas or a
/// compact one (`compact_host`), and whether host paging is available.
fn host_store_options(
    o: &HuGpuOptions,
    compact_host: bool,
) -> Result<(HuGpuOptions, bool), String> {
    if !compact_host {
        if o.host_paging == Some(true) {
            return Err("host paging needs a compact host store (Solver::without_arenas)".into());
        }
        return Ok((o.clone(), false));
    }
    if o.full_arenas == Some(true) {
        return Err("full action arenas need host arenas".into());
    }
    if o.small.is_some() {
        return Err("small numbers need host arenas (a compact host store is f32)".into());
    }
    if o.clusters.is_some() {
        return Err("a first pass needs host arenas to hand its regrets to".into());
    }
    let o = HuGpuOptions {
        full_arenas: Some(false),
        ..o.clone()
    };
    let paging = o.host_paging != Some(false);
    Ok((o, paging))
}

/// End of `choose_layout`'s error when not even single-card groups fit.
const ONE_CARD_PER_GROUP: &str = " even with one first-layer card per group";

/// The low-memory layouts [`GpuSolver::new_auto`] falls back to.
fn low_memory_options(
    budget_bytes: Option<u64>,
    max_cards_per_group: Option<usize>,
) -> HuGpuOptions {
    HuGpuOptions {
        budget_bytes,
        terminal_scratch: Some(true),
        full_arenas: None,
        max_cards_per_group,
        // the app's host store keeps its arenas: every arena on the device
        host_paging: Some(false),
        ..Default::default()
    }
}

/// What [`GpuSolver::new_auto`] tries when the normal layout does not fit, in
/// order: the numbers on the device, and the most first-layer cards a group
/// may have. `small`: small numbers hold the solve. `grouped`: it may run in
/// groups.
fn auto_steps(
    small: bool,
    grouped: bool,
) -> impl Iterator<Item = (Option<RiverMode>, Option<usize>)> {
    let whole = Some(0);
    let fewest = if grouped { None } else { whole };
    [
        (true, None, whole),
        (small, Some(RiverMode::Exact16), fewest),
        (grouped, None, fewest),
        (small, Some(RiverMode::I8RegretU16Strat), fewest),
        (small, Some(RiverMode::CompactU8Sqrt), fewest),
    ]
    .into_iter()
    .filter(|step| step.0)
    .map(|step| (step.1, step.2))
}

/// Whether `solver` can be solved in small numbers: its host arenas are the
/// 16-bit ones that go to the card as they are, and no hand starts with more
/// weight than a 16-bit reach holds.
fn small_numbers_hold(solver: &Solver) -> bool {
    solver.storage == crate::store::Storage::Compressed
        && solver.spot.weights.iter().flatten().all(|&w| w <= 1.0)
}

/// The least VRAM [`GpuSolver::new_auto`] can solve `spot` in (its last
/// resort: one first-layer card per group, in the smallest numbers `storage`
/// allows), with the 512 MiB the budget check keeps free. For a solve without
/// node locks, fits or "trust the read". CPU only: builds the plan, no CUDA.
pub fn estimate_low_memory_bytes(
    spot: &crate::game::Spot,
    use_iso: bool,
    storage: crate::store::Storage,
) -> u64 {
    let small = storage == crate::store::Storage::Compressed;
    let o = HuGpuOptions {
        small: small.then_some(RiverMode::CompactU8Sqrt),
        ..low_memory_options(None, Some(1))
    };
    estimate_hu_layout(spot, use_iso, &o).bytes.total()
}

/// [`estimate_low_memory_bytes`] for a solve that starts with play locked in
/// it. That runs whole only, so it takes more. `read`: the player whose free
/// play "trust the read" keeps beside the locked one. The locks themselves are
/// not counted. CPU only: builds the plan, no CUDA.
pub fn estimate_locked_bytes(
    spot: &crate::game::Spot,
    use_iso: bool,
    storage: crate::store::Storage,
    read: Option<usize>,
) -> u64 {
    let f32_store = storage == crate::store::Storage::F32;
    let o = HuGpuOptions {
        small: (!f32_store).then_some(RiverMode::CompactU8Sqrt),
        // taken wherever they fit without the read player's copies
        full_arenas: Some(f32_store && read.is_some()),
        ..low_memory_options(None, Some(0))
    };
    whole_layout(spot, use_iso, &o, f32_store, read).total()
}

/// Device bytes of `spot` in the normal layout once [`GpuSolver::update_locks`]
/// has added what "trust the read" keeps of player `read`. No budget is checked
/// there: it goes into whatever memory is free, so the 512 MiB are not among
/// them. The locks are not counted. CPU only: builds the plan, no CUDA.
pub fn estimate_read_bytes(
    spot: &crate::game::Spot,
    use_iso: bool,
    storage: crate::store::Storage,
    read: usize,
) -> u64 {
    let f32_store = storage == crate::store::Storage::F32;
    let o = HuGpuOptions {
        terminal_scratch: Some(false),
        full_arenas: Some(f32_store),
        max_cards_per_group: Some(0),
        ..Default::default()
    };
    whole_layout(spot, use_iso, &o, f32_store, Some(read)).total() - HEADROOM
}

/// What `spot` takes whole, laid out as `o` says, with the copies of "trust
/// the read" for player `read`.
fn whole_layout(
    spot: &crate::game::Spot,
    use_iso: bool,
    o: &HuGpuOptions,
    f32_store: bool,
    read: Option<usize>,
) -> HuGpuBytes {
    let options = PlanOptions {
        terminal_scratch: o.terminal_scratch == Some(true),
        small: o.small_for(spot.tree.root_street),
        clusters: None,
    };
    let plan = GpuPlan::build_with(spot, use_iso, &options);
    match choose_layout(
        spot,
        &plan,
        o,
        u64::MAX,
        f32_store,
        false,
        read,
        None,
        0,
        false,
    ) {
        Ok(c) => c.bytes,
        Err(n) => n.bytes,
    }
}

/// The smallest budget [`GpuSolver::new_with_budget`] accepts for `spot`. For
/// a solve without node locks, fits or "trust the read". CPU only: builds the
/// plan, no CUDA.
pub fn estimate_resident_bytes(spot: &crate::game::Spot, use_iso: bool) -> u64 {
    let plan = GpuPlan::build_with(
        spot,
        use_iso,
        &PlanOptions {
            terminal_scratch: false,
            small: None,
            ..Default::default()
        },
    );
    resident_bytes(&plan)
}

/// Bytes of the normal layout of a `plan`, with what a solve leaves free on top.
fn resident_bytes(plan: &GpuPlan) -> u64 {
    let compact = (plan.arena_elements[0] + plan.arena_elements[1]) as u64 * 8;
    plan.staging_bytes() + compact + HEADROOM
}

/// The device layout of a resident `plan`: arenas full or compact, and
/// optionally first-layer card groups (the layout and the groups for
/// `GpuPlan::regroup`).
struct LayoutChoice {
    full_arenas: bool,
    groups: Option<(HuLayout, Vec<Vec<u8>>)>,
    /// Host paging: per group (sweep order) paged or not, and the arenas.
    paged: Option<(Vec<bool>, plan::PagedArenas)>,
    bytes: HuGpuBytes,
}

/// No layout fits: the error, and the smallest layout tried.
struct NoFit {
    msg: String,
    bytes: HuGpuBytes,
    groups: Vec<Vec<u8>>,
}

/// Why a paged layout is refused for the host budget.
fn host_nofit_msg(need: u64, kept: u64, budget: u64) -> String {
    format!(
        "host paging needs ~{:.0} MB of page-locked host memory ({:.0} MB of it stays pinned for the strategy after the solve; host budget {:.0} MB)",
        need as f64 / 1e6,
        kept as f64 / 1e6,
        budget as f64 / 1e6
    )
}

fn nofit_msg(need: u64, budget: u64) -> String {
    format!(
        "spot needs ~{:.0} MB VRAM (budget {:.0} MB)",
        need as f64 / 1e6,
        budget as f64 / 1e6
    )
}

/// Pick the layout for `plan` (built resident, with the requested terminal
/// scratch) under `budget`: resident first unless `max_cards_per_group`
/// asks for groups, then the fewest first-layer card groups that fit
/// (greedy over the cards in order; one card per group as the last try).
/// `legacy`: the upstream budget rule (no tables in the check, no groups).
/// `rnr_villain`: "trust the read" extras on the resident layout.
/// `blocker`: why groups are unavailable (locks, fits, trust the read,
/// terminal cfvs forced resident). `paging`: host paging is available (a
/// compact host store, `host_paging` not Some(false)); it is used when no
/// resident layout fits, or for every group with `host_paging: Some(true)`.
#[allow(clippy::too_many_arguments)]
fn choose_layout(
    spot: &crate::game::Spot,
    plan: &GpuPlan,
    o: &HuGpuOptions,
    budget: u64,
    f32_store: bool,
    legacy: bool,
    rnr_villain: Option<usize>,
    blocker: Option<&str>,
    payload: u64,
    paging: bool,
) -> Result<LayoutChoice, NoFit> {
    let nofit = |msg: String, bytes: HuGpuBytes, groups: Vec<Vec<u8>>| NoFit { msg, bytes, groups };
    // `payload`: lock and fit bytes beyond the placeholders in table_bytes()
    let tables = plan.table_bytes() + payload;
    let check_tables = if legacy { 0 } else { tables };
    // small numbers have no full layout, whatever the host store
    let f32_store = f32_store && plan.small.is_none();
    let staging = plan.staging_bytes();
    let ds = spot.tree.data_size;
    let full_bytes = (ds[0] + ds[1]) * 8;
    let arena_of = |p: usize| (plan.arena_words(p, 0) + plan.arena_words(p, 1)) as u64 * 4;
    let compact_bytes = arena_of(0) + arena_of(1);
    if o.full_arenas == Some(true) && !f32_store {
        return Err(nofit(
            "full action arenas need f32 host storage".into(),
            HuGpuBytes::default(),
            Vec::new(),
        ));
    }
    // F32 stores already support cheap direct DMA. Prefer that path if it
    // fits, avoiding inactive host snapshots on warm full-precision solves.
    // Compressed stores benefit from packing and parallel readback anyway;
    // a tight F32 budget can use the same exact compact representation.
    let full = o
        .full_arenas
        .unwrap_or(f32_store && staging + full_bytes + check_tables + HEADROOM <= budget);
    // "trust the read" keeps a second copy of the villain's reach
    // and the free villain's own regret and strategy arenas
    let read = rnr_villain.map_or(0, |v| {
        let arena = if full { ds[v] * 8 } else { arena_of(v) };
        plan.reach_words(v) as u64 * 4 + arena
    });
    let resident = HuGpuBytes {
        arenas: if full { full_bytes } else { compact_bytes },
        reach: (plan.reach_words(0) + plan.reach_words(1)) as u64 * 4,
        cfv: (plan.cfv_blocks * plan.nh_max) as u64 * 4,
        tables,
        read,
        headroom: HEADROOM,
    };
    let resident_need = staging + resident.arenas + read + check_tables + HEADROOM;
    let resident_choice = || {
        if resident_need <= budget {
            Ok(LayoutChoice {
                full_arenas: full,
                groups: None,
                paged: None,
                bytes: resident,
            })
        } else {
            Err(nofit(
                nofit_msg(resident_need, budget),
                resident,
                Vec::new(),
            ))
        }
    };
    let k = o.max_cards_per_group;
    let force_paging = paging && o.host_paging == Some(true);
    if force_paging && (legacy || k == Some(0)) {
        return Err(nofit(
            "host paging needs turn groups".into(),
            resident,
            Vec::new(),
        ));
    }
    if legacy || k == Some(0) || (k.is_none() && resident_need <= budget && !force_paging) {
        return resident_choice();
    }
    if let Some(why) = blocker {
        return if k.is_some() || force_paging {
            Err(nofit(
                format!("turn-grouped GPU sweeps unavailable: {why}"),
                resident,
                Vec::new(),
            ))
        } else {
            resident_choice()
        };
    }
    let layout = HuLayout::from_plan(spot, plan);
    if layout.cards.is_empty() {
        if force_paging {
            return Err(nofit(
                "host paging needs turn groups (no chance layer below the root)".into(),
                resident,
                Vec::new(),
            ));
        }
        return resident_choice(); // no chance layer below the root: nothing to group
    }
    let arenas = if o.full_arenas == Some(true) {
        full_bytes
    } else {
        compact_bytes
    };
    let grouped = |g: &[Vec<u8>]| {
        let (reach, cfv) = layout.grouped_staging(g);
        HuGpuBytes {
            arenas,
            reach,
            cfv,
            tables,
            read: 0,
            headroom: HEADROOM,
        }
    };
    let full_g = o.full_arenas == Some(true);
    let page = |groups: Vec<Vec<u8>>, force: bool| -> Result<LayoutChoice, NoFit> {
        let (reach, cfv) = layout.grouped_staging(&groups);
        let fixed = reach + cfv + tables + HEADROOM;
        match choose_paged(&layout, &groups, budget.saturating_sub(fixed), force) {
            Some((ordered, paged)) => {
                let a = layout.paged_arenas(&ordered, &paged);
                let bytes = HuGpuBytes {
                    arenas: a.device_bytes(),
                    reach,
                    cfv,
                    tables,
                    read: 0,
                    headroom: HEADROOM,
                };
                if bytes.total() > budget {
                    return Err(nofit(
                        format!(
                            "{} with host-paged turn groups",
                            nofit_msg(bytes.total(), budget)
                        ),
                        bytes,
                        ordered,
                    ));
                }
                // the page-locked images, before anything is allocated
                if let Some(host) = o.host_budget_bytes.filter(|&h| a.host_bytes() > h) {
                    return Err(nofit(
                        host_nofit_msg(a.host_bytes(), a.strategy_host_bytes(), host),
                        bytes,
                        ordered,
                    ));
                }
                Ok(LayoutChoice {
                    full_arenas: false,
                    groups: Some((layout.clone(), ordered)),
                    paged: Some((paged, a)),
                    bytes,
                })
            }
            None => {
                // the smallest paged layout: every group paged
                let all = vec![true; groups.len()];
                let a = layout.paged_arenas(&groups, &all);
                let bytes = HuGpuBytes {
                    arenas: a.device_bytes(),
                    reach,
                    cfv,
                    tables,
                    read: 0,
                    headroom: HEADROOM,
                };
                Err(nofit(
                    format!(
                        "{} even with every turn group in host memory",
                        nofit_msg(bytes.total(), budget)
                    ),
                    bytes,
                    groups,
                ))
            }
        }
    };
    if force_paging {
        return page(layout.chunks(k.unwrap_or(1)), true);
    }
    let groups = match k {
        Some(k) => layout.chunks(k),
        None => {
            let fixed = arenas + tables + HEADROOM;
            let singles = layout.chunks(1);
            match budget
                .checked_sub(fixed)
                .and_then(|scratch| layout.group_cards(scratch))
            {
                Some(g) => g,
                // the greedy pass can miss a fit single cards achieve (parity halves of different groups)
                None if grouped(&singles).total() <= budget => singles,
                None if paging => return page(singles, false),
                None => {
                    let b = grouped(&singles);
                    let (b, g) = if b.total() < resident.total() {
                        (b, singles)
                    } else {
                        (resident, Vec::new())
                    };
                    return Err(nofit(
                        format!(
                            "{}{ONE_CARD_PER_GROUP}",
                            nofit_msg(b.total().min(resident_need), budget)
                        ),
                        b,
                        g,
                    ));
                }
            }
        }
    };
    let bytes = grouped(&groups);
    if bytes.total() > budget {
        if paging {
            return page(groups, false);
        }
        return Err(nofit(nofit_msg(bytes.total(), budget), bytes, groups));
    }
    Ok(LayoutChoice {
        full_arenas: full_g,
        groups: Some((layout, groups)),
        paged: None,
        bytes,
    })
}

/// Which groups to page within `capacity` device bytes of arenas (budget
/// minus reach, cfv, tables and headroom), and the sweep order: the fewest
/// paged bytes the greedy finds (for each candidate window = one group's
/// size: the larger groups resident, then the largest others that still
/// fit), paged groups spread evenly between resident ones. `force`: every
/// group paged. None when not even every group paged fits.
fn choose_paged(
    layout: &HuLayout,
    groups: &[Vec<u8>],
    capacity: u64,
    force: bool,
) -> Option<(Vec<Vec<u8>>, Vec<bool>)> {
    let n = groups.len();
    let size = |g: usize| {
        let e = layout.group_elements(&groups[g]);
        e[0] + e[1]
    };
    let fits = |paged: &[bool]| layout.paged_arenas(groups, paged).device_bytes() <= capacity;
    let paged = if force {
        let all = vec![true; n];
        if !fits(&all) {
            return None;
        }
        all
    } else {
        let mut ord: Vec<usize> = (0..n).collect();
        ord.sort_by_key(|&g| std::cmp::Reverse(size(g)));
        let mut best: Option<(usize, Vec<bool>)> = None;
        for t in 0..n {
            // ord[..t] resident, ord[t] paged (the window), the rest paged unless they fit
            let mut paged = vec![false; n];
            for &g in &ord[t..] {
                paged[g] = true;
            }
            if !fits(&paged) {
                continue;
            }
            for &g in &ord[t + 1..] {
                paged[g] = false;
                if !fits(&paged) {
                    paged[g] = true;
                }
            }
            let traffic: usize = (0..n).filter(|&g| paged[g]).map(size).sum();
            if best.as_ref().is_none_or(|(b, _)| traffic < *b) {
                best = Some((traffic, paged));
            }
        }
        best?.1
    };
    // sweep order: resident and paged groups interleaved, each in card order,
    // a paged group closing every stride
    let (res, pag): (Vec<usize>, Vec<usize>) = (0..n).partition(|&g| !paged[g]);
    let m = pag.len();
    let (mut ordered, mut flags) = (Vec::with_capacity(n), Vec::with_capacity(n));
    let (mut ip, mut ir) = (0, 0);
    for slot in 0..n {
        if ip < m && ((ip + 1) * n <= (slot + 1) * m || ir == res.len()) {
            ordered.push(groups[pag[ip]].clone());
            flags.push(true);
            ip += 1;
        } else {
            ordered.push(groups[res[ir]].clone());
            flags.push(false);
            ir += 1;
        }
    }
    Some((ordered, flags))
}

const BLOCK: u32 = 128;
/// Floats per fit in `d_fit` (layout in kernels.cu).
const FIT_STRIDE: usize = 48;
/// Actions a fit node may have on the GPU.
const FIT_NA: usize = 8;

pub const KERNEL_NAMES: [&str; 7] = [
    "copy_root",
    "down_action",
    "down_chance",
    "up_fold",
    "up_show",
    "up_chance",
    "up_action",
];

#[derive(Default)]
pub struct Profile {
    pub ms: [f64; 7],
    pub launches: [u32; 7],
}

fn profq(prof: &Option<&mut Profile>) -> Option<std::time::Instant> {
    prof.as_ref().map(|_| std::time::Instant::now())
}

fn prof_acc(
    stream: &CudaStream,
    prof: &mut Option<&mut Profile>,
    k: usize,
    t0: Option<std::time::Instant>,
) -> Result<(), String> {
    if let (Some(t0), Some(pr)) = (t0, prof.as_deref_mut()) {
        stream.synchronize().map_err(e)?;
        pr.ms[k] += t0.elapsed().as_secs_f64() * 1e3;
        pr.launches[k] += 1;
    }
    Ok(())
}

/// A failed call of the card in words for the user.
pub(crate) fn e(err: impl std::fmt::Debug) -> String {
    let text = format!("{err:?}");
    if text.contains("UNSUPPORTED_PTX_VERSION") {
        // the driver is older than the NVRTC library that compiled the kernels
        return "your NVIDIA driver is too old for GTOpen: install the newest one from \
                nvidia.com/drivers, then restart the computer"
            .into();
    }
    if cfg!(feature = "rocm") {
        // (built for AMD cards too, an error says itself whose it is)
        return text;
    }
    format!("cuda: {text}")
}

/// Raw device pointer of a buffer. Everything in a `GpuSolver` runs on one
/// stream with event tracking off, so the returned guard is inert; raw
/// pointers let the per-sweep helpers borrow the solver immutably while
/// their kernels write reach, cfv and arena buffers.
fn dptr<T>(s: &CudaSlice<T>, stream: &CudaStream) -> u64 {
    s.device_ptr(stream).0
}

/// Buffers of a down sweep: the arenas whose sigma is played (regrets, or
/// strategy sums for evaluation), lock offsets, both reaches, and the hand
/// counts (0 = leave that player's reach untouched).
#[derive(Clone, Copy)]
struct DownArgs {
    arenas: [u64; 2],
    /// The arenas are strategy sums, not regrets (told apart in small numbers only).
    sums: bool,
    locks: u64,
    reach: [u64; 2],
    nh: [i32; 2],
}

/// Buffers of an up sweep for traverser `p`.
#[derive(Clone, Copy)]
struct UpArgs {
    p: usize,
    /// None: the CFR update (`up_action`, fits); Some(mode): evaluation
    /// (`up_action_eval`: 0 best response, 1 average strategy).
    eval: Option<i32>,
    /// Evaluate the terminals (false only when reusing resident terminals).
    terminals: bool,
    /// Traverser's regrets (update, fits; unused in evaluation) and strategy
    /// (update target; the average played in evaluation mode 1).
    regrets: u64,
    strat: u64,
    locks: u64,
    own_reach: u64,
    opp_reach: u64,
}

pub struct GpuSolver {
    _ctx: Arc<CudaContext>,
    stream: Arc<CudaStream>,
    _module: Arc<CudaModule>,
    f_copy_root: CudaFunction,
    f_down_action: CudaFunction,
    f_down_chance: CudaFunction,
    f_up_fold: CudaFunction,
    f_up_show: CudaFunction,
    /// The seven-deuce prize, on spots that have one.
    prize: Option<seven_deuce::PrizeGpu>,
    f_up_chance: CudaFunction,
    f_up_action: CudaFunction,
    f_up_action_eval: CudaFunction,
    f_fit_apply: CudaFunction,
    f_fit_dual: CudaFunction,
    f_rnr_mix: CudaFunction,
    f_restart_strat: CudaFunction,
    /// Set when the arenas and reaches hold small numbers; None normally.
    small: Option<Small>,

    // plan metadata kept host-side
    /// Levels of the first sweep (the whole tree unless grouped).
    num_levels: usize,
    nh: [i32; 2],
    nh_max: i32,
    /// Work-list spans: one sweep (resident), or the root part and then one
    /// sweep per first-layer card group (`GpuPlan::regroup`).
    sweeps: Vec<SweepSpans>,
    /// First-layer card groups (empty when resident).
    groups: Vec<Vec<u8>>,
    riv_max_cnt: [usize; 2],

    // device: work lists
    d_action_nodes: CudaSlice<u32>,
    d_chance_parents: CudaSlice<u32>,
    d_chance_children: CudaSlice<u32>,
    d_chance_cards: CudaSlice<u32>,
    d_chance_nodes: CudaSlice<u32>,
    d_fold_nodes: CudaSlice<u32>,
    d_show_nodes: CudaSlice<u32>,
    // device: per-node
    d_node_player: CudaSlice<i32>,
    d_node_na: CudaSlice<i32>,
    d_node_data_off: CudaSlice<u64>,
    d_node_children_start: CudaSlice<u32>,
    d_node_twin: CudaSlice<f32>,
    d_node_tlose: CudaSlice<f32>,
    d_node_ttie: CudaSlice<f32>,
    /// See GpuPlan::payoff_stride.
    payoff_stride: usize,
    d_node_cdiv: CudaSlice<f32>,
    d_node_river_slot: CudaSlice<i32>,
    d_cc_start: CudaSlice<u32>,
    d_cc_count: CudaSlice<u32>,
    d_cc_card: CudaSlice<u32>,
    d_cc_child: CudaSlice<u32>,
    d_cc_perm: CudaSlice<u32>,
    d_hand_perm: [CudaSlice<u32>; 2],
    /// Orbit folding active: syncs must mark the CPU solver sym-dirty.
    iso_active: bool,
    d_rsrc: [CudaSlice<u32>; 2],
    d_children: CudaSlice<u32>,
    // device: hands
    d_fold_card_off: [CudaSlice<u32>; 2],
    d_fold_card_idx: [CudaSlice<u32>; 2],
    d_hand_c1: [CudaSlice<u32>; 2],
    d_hand_c2: [CudaSlice<u32>; 2],
    d_hand_mask: [CudaSlice<u64>; 2],
    d_same: [CudaSlice<u32>; 2],
    d_weights: [CudaSlice<f32>; 2],
    // device: river tables
    d_riv_off: [CudaSlice<u32>; 2],
    d_riv_cnt: [CudaSlice<u32>; 2],
    d_riv_idx: [CudaSlice<u32>; 2],
    d_riv_rank_bounds: [CudaSlice<u32>; 2],
    d_riv_card_bounds: [CudaSlice<u32>; 2],
    d_riv_card_off: [CudaSlice<u32>; 2],
    d_riv_card_pos: [CudaSlice<u32>; 2],
    // device: locks (rebuilt via update_locks)
    d_lock_off: CudaSlice<i64>,
    d_lock_sigma: CudaSlice<f32>,
    /// `d_lock_off` with the profile (read) locks removed: the free
    /// villain's view under "trust the read" (rnr.rs).
    d_lock_off_free: CudaSlice<i64>,
    /// The dial while it changes the solve (`Solver::rnr_active`).
    rnr: Option<crate::rnr::Trust>,
    /// The read villain's reach (same slot layout as his `d_reach`),
    /// allocated while the dial is active or a readout needs it.
    d_reach_read: Option<CudaSlice<f32>>,
    /// The free villain's own regret and strategy arenas while the dial is
    /// on (`Solver`'s `FreeArenas`; same layout as his main arenas).
    d_free: Option<FreeDev>,
    /// `Solver::average_epoch` this solve's averages belong to.
    average_epoch: u32,
    /// `Solver::regret_epoch` this solve's device regrets belong to.
    regret_epoch: [u32; 2],
    // least-exploitable fits (rebuilt via update_fits; see fit.rs)
    /// Device arena offset per node (u64::MAX = not traversed).
    h_node_data_off: Vec<u64>,
    /// Level of each traversed action node (u32::MAX otherwise).
    h_node_level: Vec<u32>,
    /// Fit nodes in device order.
    fit_nodes: Vec<u32>,
    /// Per player, per level: span of `d_fit_order` holding its fits.
    fit_spans: [Vec<LevelSpan>; 2],
    d_fit: CudaSlice<f32>,
    d_fit_node: CudaSlice<u32>,
    d_fit_order: CudaSlice<u32>,
    // device: solver state + staging
    d_regrets: [CudaSlice<f32>; 2],
    d_strat: [CudaSlice<f32>; 2],
    d_reach: [CudaSlice<f32>; 2],
    d_cfv_slot: CudaSlice<u32>,
    d_cfv: CudaSlice<f32>,
    d_eval_roots: CudaSlice<f32>,
    eval_graphs: [Option<CudaGraph>; 2],
    eval_warmed: [bool; 2],
    d_disc: CudaSlice<f32>,
    /// Captured iteration sweeps (`sweep_list` order); rebuilt if locks change.
    graphs: Option<Vec<CudaGraph>>,
    /// Cached+page-locked host staging for fast arena transfers.
    h_staging: PinnedBuf,
    arena_layout: [ArenaLayout; 2],
    /// Terminal cfvs share the per-level scratch: every evaluation recomputes
    /// terminals instead of reusing them (`eval_up_with`).
    terminal_scratch: bool,
    /// Whole-tree action arenas (vs. the compact packing).
    full_arenas: bool,
    /// Compact host store (the CPU solver was built `without_arenas`): per
    /// tree node, the host layout offset of each reached action node's block
    /// (u64::MAX elsewhere); `finish_compact` downloads the strategy sums in
    /// this layout and attaches them to the solver.
    host_off: Option<Vec<u64>>,
    /// Host-paged turn groups (compact host stores only).
    pager: Option<Pager>,
    /// `with_options`' budget, also enforced after construction by
    /// `update_locks`, `update_fits` and `ensure_reach_read`; None for `new` /
    /// `new_with_budget` (upstream: the budget is checked at construction only).
    budget: Option<u64>,
    /// The branches a solve with `clusters` leaves out (turns, rivers) and
    /// what each of them learns from.
    turn_branches: Vec<Branch>,
    river_branches: Vec<Branch>,
    cluster_rivers: Option<clusters::Rivers>,

    pub iteration: u32,
    /// As `Solver::regrets_ahead`.
    regrets_ahead: u32,
    pub algo: Algorithm,
    /// Board cards the solve starts with (its averaging depends on it).
    board_cards: usize,
    /// Last field: synchronizes after every `CudaSlice` has enqueued
    /// `cuMemFreeAsync` and before the final `Arc<CudaStream>` destroys it.
    _sync_on_drop: SyncStreamOnDrop,
}

/// Trailing RAII guard placed last on GPU solver structs so stream-ordered
/// `cuMemFreeAsync` calls from dropped device slices finish before stream
/// destruction and before outer `CardUse` waiters wake.
pub(crate) struct SyncStreamOnDrop(pub(crate) Arc<CudaStream>);

impl Drop for SyncStreamOnDrop {
    fn drop(&mut self) {
        let _ = self.0.synchronize();
    }
}

/// The free villain's device arenas ("trust the read").
struct FreeDev {
    villain: usize,
    regrets: CudaSlice<f32>,
    strat: CudaSlice<f32>,
}

/// The host's part of [`GpuSolver::new`], worked out before the card is
/// free: a batch of solves prepares the next one while the card is busy.
pub struct GpuReady {
    plan: GpuPlan,
    use_isomorphism: bool,
    /// Whether the solver's regrets and its sums are as
    /// [`Solver::with_storage`] made them: arenas that hold nothing yet are
    /// zeroed on the device instead of being read and sent.
    blank: [bool; 2],
}

impl GpuReady {
    /// `None` for a solver that is not new (iterated, warm started, loaded,
    /// locked): [`GpuSolver::new`] takes those. Also for one without host
    /// arenas, which only [`GpuSolver::with_options`] takes.
    pub fn of_new(solver: &Solver) -> Option<GpuReady> {
        if !Self::is_new(solver) {
            return None;
        }
        Some(GpuReady {
            blank: [true; 2],
            ..Self::of_spot(&solver.spot, solver.use_isomorphism)
        })
    }

    /// For a solver of `spot` whose arenas are being filled meanwhile:
    /// [`GpuSolver::new_auto_from`].
    pub fn of_spot(spot: &crate::game::Spot, use_isomorphism: bool) -> GpuReady {
        let options = PlanOptions {
            terminal_scratch: false,
            ..Default::default()
        };
        GpuReady {
            plan: GpuPlan::build_with(spot, use_isomorphism, &options),
            use_isomorphism,
            blank: [false; 2],
        }
    }

    /// For a solver that has regrets by now but no sums.
    pub(crate) fn without_sums(mut self) -> GpuReady {
        self.blank[1] = true;
        self
    }

    pub(crate) fn is_new(solver: &Solver) -> bool {
        let plain = solver.iteration == 0
            && solver.has_arenas()
            && !solver.carried
            && solver.average_epoch == 0
            && solver.preds.is_none()
            && solver.free_arenas.is_none()
            && solver.locks.is_empty()
            && !solver.has_fits();
        debug_assert!(
            !plain
                || solver
                    .regrets
                    .iter()
                    .chain(&solver.strat)
                    .all(Store::is_blank),
            "a solver at iteration 0 holds a solve"
        );
        plain
    }

    pub(crate) fn usable_for(&self, solver: &Solver) -> bool {
        self.use_isomorphism == solver.use_isomorphism && (!self.blank[0] || Self::is_new(solver))
    }
}

fn checks_with_setup<S, V: Send, F: FnOnce() -> Result<S, String>, C: Fn() -> V + Sync>(
    eligible: bool,
    setup: F,
    checks: C,
) -> Result<(S, V), String> {
    if !eligible {
        let s = setup()?;
        return Ok((s, checks()));
    }
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("gtopen-zero-check".into())
            .spawn_scoped(scope, || checks());
        let s = setup();
        let result = worker.ok().map(|h| h.join());
        let s = s?;
        let values = match result {
            Some(Ok(v)) => v,
            Some(Err(payload)) => std::panic::resume_unwind(payload),
            None => checks(),
        };
        Ok((s, values))
    })
}

impl GpuSolver {
    /// Research-only counterpart of Solver::research_continuation_sweep.
    /// This deliberately uses eager launches until integrated correctness is
    /// established. Its changing root reaches must never be used with the
    /// ordinary exploitability API's fixed-range normalization.
    #[cfg(feature = "preflop-research")]
    pub fn research_continuation_sweep(
        &mut self,
        p: usize,
        t: u32,
        own: &[f32],
        opponent: &[f32],
    ) -> Result<Vec<f32>, String> {
        self.research_continuation_sweep_impl(p, t, own, opponent, false)
    }

    #[cfg(feature = "preflop-research")]
    fn research_continuation_sweep_impl(
        &mut self,
        p: usize,
        t: u32,
        own: &[f32],
        opponent: &[f32],
        allow_iso: bool,
    ) -> Result<Vec<f32>, String> {
        if p > 1 || t == 0 || (self.iso_active && !allow_iso) || self.algo != Algorithm::CfrPlus {
            return Err(
                "research continuation requires p=0/1, t>0, CFR+ and no isomorphism".into(),
            );
        }
        if own.len() != self.nh[p] as usize
            || opponent.len() != self.nh[1 - p] as usize
            || own
                .iter()
                .chain(opponent)
                .any(|x| !x.is_finite() || *x < 0.)
        {
            return Err("invalid continuation reaches".into());
        }
        self.stream
            .memcpy_htod(own, &mut self.d_weights[p])
            .map_err(e)?;
        self.stream
            .memcpy_htod(opponent, &mut self.d_weights[1 - p])
            .map_err(e)?;
        self.iteration = t;
        let disc = Discounts::for_solve(self.algo, self.board_cards, t);
        self.stream
            .memcpy_htod(&[disc.pos, disc.neg, disc.strat], &mut self.d_disc)
            .map_err(e)?;
        self.sweep(p, None)?;
        self.stream
            .clone_dtoh(&self.d_cfv.slice(0..self.nh[p] as usize))
            .map_err(e)
    }

    pub fn new(solver: &Solver) -> Result<GpuSolver, String> {
        Self::new_with_budget(solver, u64::MAX)
    }

    /// Check the configured traversal's compact buffers before device allocation.
    /// Build the plan once and reuse it for both the budget check and upload.
    /// The upstream layout and budget rule: terminal cfvs resident, and the
    /// check counts staging + arenas + read extras + 512 MiB (not the tables).
    /// [`GpuSolver::with_options`] is the general form.
    pub fn new_with_budget(solver: &Solver, budget_bytes: u64) -> Result<GpuSolver, String> {
        Self::normal(solver, budget_bytes, None)
    }

    /// The normal layout: whole, one resident cfv slot per terminal.
    fn normal(
        solver: &Solver,
        budget_bytes: u64,
        ready: Option<GpuReady>,
    ) -> Result<GpuSolver, String> {
        let o = HuGpuOptions {
            budget_bytes: Some(budget_bytes),
            terminal_scratch: Some(false),
            full_arenas: None,
            max_cards_per_group: Some(0),
            host_paging: Some(false),
            ..Default::default()
        };
        Self::construct(solver, &o, true, ready)
    }

    /// [`GpuSolver::new`] with the host's part already done. The device ends
    /// up exactly as `new` leaves it.
    pub fn from_ready(solver: &Solver, ready: GpuReady) -> Result<GpuSolver, String> {
        // touched since it was made ready: start over from what it holds now
        if !GpuReady::is_new(solver) {
            return Self::new(solver);
        }
        Self::normal(solver, u64::MAX, Some(ready))
    }

    /// The small game of a first pass (`first_pass.rs`) for `solver`, a new one.
    pub(crate) fn of_clusters(
        solver: &Solver,
        clusters: Clusters,
        budget_bytes: u64,
    ) -> Result<GpuSolver, String> {
        if !GpuReady::is_new(solver) {
            return Err("a first pass is for a new solver".into());
        }
        let options = PlanOptions {
            terminal_scratch: true,
            clusters: Some(clusters),
            ..Default::default()
        };
        let ready = GpuReady {
            plan: GpuPlan::build_with(&solver.spot, solver.use_isomorphism, &options),
            use_isomorphism: solver.use_isomorphism,
            blank: [true; 2],
        };
        let o = HuGpuOptions {
            budget_bytes: Some(budget_bytes),
            terminal_scratch: Some(true),
            full_arenas: Some(false),
            max_cards_per_group: Some(0),
            clusters: Some(clusters),
            ..Default::default()
        };
        let mut gpu = Self::construct(solver, &o, false, Some(ready))?;
        for layout in &mut gpu.arena_layout {
            layout.leave_the_rest();
        }
        Ok(gpu)
    }

    /// Build with explicit layout options (see [`HuGpuOptions`]); the budget
    /// check counts every device buffer including the tables.
    pub fn with_options(solver: &Solver, o: &HuGpuOptions) -> Result<GpuSolver, String> {
        Self::construct(solver, o, false, None)
    }

    /// The app's constructor, with nothing to configure: the normal layout
    /// whenever it fits `budget_bytes` (exactly [`GpuSolver::new_with_budget`],
    /// so a solve that fits is built, and runs, as it always has). Only when
    /// that is refused does it try, fastest first, what takes less memory:
    ///
    /// 1. f32 whole, with terminal cfvs in the scratch;
    /// 2. 16-bit numbers ([`RiverMode::Exact16`]), whole or in the fewest
    ///    first-layer card groups that fit (each group costs time);
    /// 3. f32 in groups, for what small numbers do not hold (they need less
    ///    memory and time wherever they do);
    /// 4. 8-bit numbers on the river, whole or in groups.
    ///
    /// Solves with node locks, least-exploitable fits or "trust the read" run
    /// whole only. When nothing fits, the error names what the smallest layout
    /// needs. Timings: tests/small_numbers_bench.rs.
    pub fn new_auto(solver: &Solver, budget_bytes: u64) -> Result<GpuSolver, String> {
        Self::new_auto_from(solver, budget_bytes, None)
    }

    /// [`GpuSolver::new_auto`] with the host's part of the normal layout
    /// already done ([`GpuReady::of_spot`] or [`GpuReady::of_new`] of the same spot).
    pub fn new_auto_from(
        solver: &Solver,
        budget_bytes: u64,
        ready: Option<GpuReady>,
    ) -> Result<GpuSolver, String> {
        ensure_cuda()?;
        // (every layout below takes its time to be planned)
        if let Some(why) = crate::device::trouble() {
            return Err(why);
        }
        let ready = ready
            .filter(|r| r.usable_for(solver))
            .or_else(|| GpuReady::of_new(solver));
        Self::auto_beside(solver, left_by_others(budget_bytes), budget_bytes, ready)
    }

    /// `new_auto_from` when other programs leave `left` bytes of the card, if
    /// that is less than the budget.
    fn auto_beside(
        solver: &Solver,
        left: Option<u64>,
        budget_bytes: u64,
        ready: Option<GpuReady>,
    ) -> Result<GpuSolver, String> {
        let Some(left) = left else {
            return Self::auto(solver, budget_bytes, ready);
        };
        // (`ready` is for the normal layout, wherever that fits)
        let fits = ready
            .as_ref()
            .is_some_and(|r| resident_bytes(&r.plan) <= left);
        let (first, second) = if fits { (ready, None) } else { (None, ready) };
        let Ok(mut gpu) = Self::auto(solver, left, first) else {
            return Self::auto(solver, budget_bytes, second);
        };
        // (what comes later, a lock for one, may use the rest)
        gpu.budget = gpu.budget.and(Some(budget_bytes));
        Ok(gpu)
    }

    /// `new_auto_from` within `budget_bytes`, whatever others use.
    fn auto(
        solver: &Solver,
        budget_bytes: u64,
        ready: Option<GpuReady>,
    ) -> Result<GpuSolver, String> {
        if let Ok(gpu) = Self::normal(solver, budget_bytes, ready) {
            return Ok(gpu);
        }
        let grouped =
            solver.locks.is_empty() && !solver.has_fits() && solver.rnr_active().is_none();
        let mut refused = String::new();
        for (small, cards) in auto_steps(small_numbers_hold(solver), grouped) {
            let o = HuGpuOptions {
                small,
                ..low_memory_options(Some(budget_bytes), cards)
            };
            match Self::with_options(solver, &o) {
                Ok(gpu) => return Ok(gpu),
                Err(err) => refused = err,
            }
        }
        // too big even one card at a time: name that need, the one that decided it
        Err(match refused.strip_suffix(ONE_CARD_PER_GROUP) {
            Some(need) => format!("{need} even a part at a time"),
            None => refused,
        })
    }

    fn construct(
        solver: &Solver,
        o: &HuGpuOptions,
        legacy_budget: bool,
        ready: Option<GpuReady>,
    ) -> Result<GpuSolver, String> {
        if solver.algo == Algorithm::PcfrPlus {
            return Err("GPU solver supports dcfr/cfr+ only".into());
        }
        let mut terminal_scratch = o
            .terminal_scratch
            .unwrap_or_else(|| auto_terminal_scratch(solver));
        let budget_bytes = o
            .budget_bytes
            .unwrap_or_else(|| vram_info_mb().map_or(u64::MAX, |(free, _)| free * 1_000_000));
        // A solver without host arenas: fresh device arenas, compact layout,
        // the strategy comes back through `finish_compact`.
        let compact_host = !solver.has_arenas();
        if compact_host {
            if solver.iteration != 0 || legacy_budget {
                return Err(
                    "a compact host store starts a fresh solve (with_options, iteration 0)".into(),
                );
            }
            if !solver.locks.is_empty() || solver.has_fits() || solver.rnr_active().is_some() {
                return Err("node locks, fits and trust the read need host arenas".into());
            }
        }
        let (o, paging) = host_store_options(o, compact_host)?;
        let o = &o;
        // (what is refused above needs no card to be refused)
        ensure_cuda()?;

        let small = o.small_for(solver.spot.tree.root_street);
        if small.is_some() && solver.storage != crate::store::Storage::Compressed {
            return Err("small-number GPU arenas need a compressed host store".into());
        }
        // nothing in the arenas yet: the device's are zeroed, not sent
        let blank = ready.as_ref().map_or([false; 2], |r| r.blank);
        let mut plan = match ready {
            Some(ready) => ready.plan,
            None => GpuPlan::build_with(
                &solver.spot,
                solver.use_isomorphism,
                &PlanOptions {
                    terminal_scratch,
                    small,
                    clusters: o.clusters,
                },
            ),
        };
        let f32_store = solver.storage == crate::store::Storage::F32;
        let blocker = if !solver.locks.is_empty() {
            Some("node locks")
        } else if solver.has_fits() {
            Some("least-exploitable fits")
        } else if solver.rnr_active().is_some() {
            Some("trust the read")
        } else if o.terminal_scratch == Some(false) {
            Some("terminal cfvs forced resident")
        } else {
            None
        };
        let rnr_villain = solver.rnr_active().map(|r| r.villain);
        // the legacy rule leaves the tables out of its check (upstream)
        let payload = if legacy_budget {
            0
        } else {
            payload_bytes(solver) - PAYLOAD_PLACEHOLDER
        };
        let choice = choose_layout(
            &solver.spot,
            &plan,
            o,
            budget_bytes,
            f32_store,
            legacy_budget,
            rnr_villain,
            blocker,
            payload,
            paging,
        )
        .map_err(|n| n.msg)?;
        if choice.full_arenas {
            plan.use_full_action_arenas(&solver.spot);
        }
        let mut host_off = compact_host.then(|| {
            (0..plan.num_nodes)
                .map(|i| {
                    let action = solver.spot.tree.nodes[i].has_data();
                    if action && plan.cfv_slot[i] != u32::MAX {
                        plan.node_data_off[i]
                    } else {
                        u64::MAX
                    }
                })
                .collect::<Vec<u64>>()
        });
        let mut page_layout = None;
        if let Some((layout, groups)) = choice.groups {
            plan.regroup(&solver.spot, &layout, &groups)?;
            terminal_scratch = true;
            if let Some((paged, _)) = &choice.paged {
                let mut pl = plan.page(&solver.spot, &layout, paged)?;
                host_off = Some(std::mem::take(&mut pl.host_off));
                page_layout = Some(pl);
            }
        }
        let full_arenas = choice.full_arenas;
        let (ctx, module) = shared_context_and_module()?;
        let small_module = small.map(|_| small::module(&ctx)).transpose()?;
        let stream = ctx.new_stream().map_err(e)?;

        let stores = [
            &solver.regrets[0],
            &solver.regrets[1],
            &solver.strat[0],
            &solver.strat[1],
        ];
        let q_bytes: usize = stores
            .iter()
            .map(|store| match store {
                Store::I16 { q, .. } => q.len() * 2,
                Store::U16 { q, .. } => q.len() * 2,
                Store::F32(_) => 0,
            })
            .sum();
        let overlap = blank == [false; 2] && q_bytes >= 64 * 1024 * 1024;
        // Only immutable store scans leave this caller. Context, compilation,
        // allocation and every CUDA API stay here; joining precedes all uploads.
        let ((mut h_staging, mut arena_layout), zero_checks) = checks_with_setup(
            overlap,
            || {
                let words = |which| plan.arena_words(0, which).max(plan.arena_words(1, which));
                // a compact host store needs no transfer staging (fresh zero arenas,
                // `finish_compact` downloads directly)
                let (h_staging, arena_layout) = if compact_host {
                    (
                        PinnedBuf::new(&ctx, 1)?,
                        [ArenaLayout::empty(), ArenaLayout::empty()],
                    )
                } else {
                    (
                        PinnedBuf::acquire(&ctx, words(0).max(words(1)))?,
                        [
                            ArenaLayout::new(solver, &plan, 0),
                            ArenaLayout::new(solver, &plan, 1),
                        ],
                    )
                };

                Ok((h_staging, arena_layout))
            },
            || {
                (overlap || blank.contains(&true)).then(|| {
                    let known = |i: usize| ZeroCheck::known(stores[i], blank[i / 2]);
                    [known(0), known(1), known(2), known(3)]
                })
            },
        )?;
        let func = |name: &str| module.load_function(name).map_err(e);
        // the kernels that read or write reaches have a twin for small ones
        let reach_func = |name: &str| match &small_module {
            None => func(name),
            Some(small) => small.load_function(name).map_err(e),
        };

        let up32 = |v: &Vec<u32>| stream.clone_htod(v).map_err(e);
        let upi32 = |v: &Vec<i32>| stream.clone_htod(v).map_err(e);
        let up64 = |v: &Vec<u64>| stream.clone_htod(v).map_err(e);
        let upf = |v: &Vec<f32>| stream.clone_htod(v).map_err(e);

        let zeros = |p: usize| stream.alloc_zeros::<f32>(plan.arena_elements[p]).map_err(e);
        let (d_regrets, d_strat) = if compact_host {
            ([zeros(0)?, zeros(1)?], [zeros(0)?, zeros(1)?])
        } else {
            (
                [
                    arena_layout[0].upload_prechecked(
                        &stream,
                        solver,
                        0,
                        0,
                        h_staging.as_mut_slice(),
                        zero_checks.as_ref().map(|checks| &checks[0]),
                    )?,
                    arena_layout[1].upload_prechecked(
                        &stream,
                        solver,
                        1,
                        0,
                        h_staging.as_mut_slice(),
                        zero_checks.as_ref().map(|checks| &checks[1]),
                    )?,
                ],
                [
                    arena_layout[0].upload_prechecked(
                        &stream,
                        solver,
                        0,
                        1,
                        h_staging.as_mut_slice(),
                        zero_checks.as_ref().map(|checks| &checks[2]),
                    )?,
                    arena_layout[1].upload_prechecked(
                        &stream,
                        solver,
                        1,
                        1,
                        h_staging.as_mut_slice(),
                        zero_checks.as_ref().map(|checks| &checks[3]),
                    )?,
                ],
            )
        };
        let (lock_off, lock_off_free, lock_sigma) = build_lock_tables(solver);
        let rnr = solver.rnr_active();
        let d_reach_read = match rnr {
            Some(r) => Some(
                stream
                    .alloc_zeros::<f32>(plan.reach_words(r.villain))
                    .map_err(e)?,
            ),
            None => None,
        };

        let n = plan.num_nodes;
        let nh = plan.nh;
        let staging = plan.staging_bytes()
            + (0..2)
                .map(|p| (plan.arena_words(p, 0) + plan.arena_words(p, 1)) as u64 * 4)
                .sum::<u64>();
        // not worth a line for a small tree: a job of turn spots solves hundreds of them
        if n >= 20_000 {
            eprintln!(
                "gpu: {} nodes, {} levels, staging+arenas {:.1} MB",
                n,
                plan.num_levels,
                staging as f64 / 1e6
            );
        }

        let mut fold_card_off = [Vec::with_capacity(53), Vec::with_capacity(53)];
        let mut fold_card_idx = [Vec::new(), Vec::new()];
        for p in 0..2 {
            for card in 0..52u8 {
                fold_card_off[p].push(fold_card_idx[p].len() as u32);
                for (i, hand) in solver.spot.hands[p].iter().enumerate() {
                    if hand.mask & (1u64 << card) != 0 {
                        fold_card_idx[p].push(i as u32);
                    }
                }
            }
            fold_card_off[p].push(fold_card_idx[p].len() as u32);
        }

        let reach_words = [plan.reach_words(0), plan.reach_words(1)];
        let mut gpu = GpuSolver {
            f_copy_root: reach_func("copy_root")?,
            f_down_action: func("down_action")?,
            f_down_chance: reach_func("down_chance")?,
            f_up_fold: reach_func("up_fold")?,
            f_up_show: reach_func("up_show")?,
            prize: seven_deuce::PrizeGpu::new(&ctx, &solver.spot, small_module.is_some())?,
            f_up_chance: func("up_chance")?,
            f_up_action: func("up_action")?,
            f_up_action_eval: func("up_action_eval")?,
            f_fit_apply: func("fit_apply")?,
            f_fit_dual: func("fit_dual")?,
            f_rnr_mix: reach_func("rnr_mix")?,
            f_restart_strat: func("restart_strat")?,
            small: match (&small_module, &plan.small) {
                (Some(module), Some(small)) => Some(Small::new(module, &stream, &plan, small)?),
                _ => None,
            },
            h_node_data_off: plan.node_data_off.clone(),
            h_node_level: {
                // fits need single-sweep levels (with_options refuses them on grouped plans)
                let mut lv = vec![u32::MAX; plan.num_nodes];
                if plan.sweeps.len() == 1 {
                    for (l, ls) in plan.sweeps[0].levels.iter().enumerate() {
                        let sp = ls.action;
                        for &nd in
                            &plan.action_nodes[sp.start as usize..(sp.start + sp.count) as usize]
                        {
                            lv[nd as usize] = l as u32;
                        }
                    }
                }
                lv
            },
            fit_nodes: Vec::new(),
            fit_spans: [Vec::new(), Vec::new()],
            d_fit: stream.alloc_zeros::<f32>(FIT_STRIDE).map_err(e)?,
            d_fit_node: stream.alloc_zeros::<u32>(1).map_err(e)?,
            d_fit_order: stream.alloc_zeros::<u32>(1).map_err(e)?,
            num_levels: plan.sweeps[0].levels.len(),
            nh: [nh[0] as i32, nh[1] as i32],
            nh_max: plan.nh_max as i32,
            sweeps: plan.sweeps,
            groups: plan.groups,
            riv_max_cnt: plan.riv_max_cnt,

            d_action_nodes: up32(&plan.action_nodes)?,
            d_chance_parents: up32(&plan.chance_parents)?,
            d_chance_children: up32(&plan.chance_children)?,
            d_chance_cards: up32(&plan.chance_cards)?,
            d_chance_nodes: up32(&plan.chance_nodes)?,
            d_fold_nodes: up32(&plan.fold_nodes)?,
            d_show_nodes: up32(&plan.show_nodes)?,
            d_node_player: upi32(&plan.node_player)?,
            d_node_na: upi32(&plan.node_na)?,
            d_node_data_off: up64(&plan.node_data_off)?,
            d_node_children_start: up32(&plan.node_children_start)?,
            d_node_twin: upf(&plan.node_twin)?,
            d_node_tlose: upf(&plan.node_tlose)?,
            d_node_ttie: upf(&plan.node_ttie)?,
            payoff_stride: plan.payoff_stride,
            d_node_cdiv: upf(&plan.node_cdiv)?,
            d_node_river_slot: upi32(&plan.node_river_slot)?,
            d_cc_start: up32(&plan.cc_start)?,
            d_cc_count: up32(&plan.cc_count)?,
            d_cc_card: up32(&plan.cc_card)?,
            d_cc_child: up32(&plan.cc_child)?,
            d_cc_perm: up32(&plan.cc_perm)?,
            d_hand_perm: [
                up32(&plan.hand_perm_flat[0])?,
                up32(&plan.hand_perm_flat[1])?,
            ],
            iso_active: plan.iso_active,
            d_rsrc: [up32(&plan.reach_slot[0])?, up32(&plan.reach_slot[1])?],
            d_children: up32(&solver.spot.tree.children)?,
            d_fold_card_off: [up32(&fold_card_off[0])?, up32(&fold_card_off[1])?],
            d_fold_card_idx: [up32(&fold_card_idx[0])?, up32(&fold_card_idx[1])?],
            d_hand_c1: [up32(&plan.hand_c1[0])?, up32(&plan.hand_c1[1])?],
            d_hand_c2: [up32(&plan.hand_c2[0])?, up32(&plan.hand_c2[1])?],
            d_hand_mask: [up64(&plan.hand_mask[0])?, up64(&plan.hand_mask[1])?],
            d_same: [up32(&plan.same_combo[0])?, up32(&plan.same_combo[1])?],
            d_weights: [upf(&plan.weights[0])?, upf(&plan.weights[1])?],
            d_riv_off: [up32(&plan.riv_off[0])?, up32(&plan.riv_off[1])?],
            d_riv_cnt: [up32(&plan.riv_cnt[0])?, up32(&plan.riv_cnt[1])?],
            d_riv_idx: [
                up32(&plan.riv_sorted_idx[0])?,
                up32(&plan.riv_sorted_idx[1])?,
            ],
            d_riv_rank_bounds: [
                up32(&plan.riv_rank_bounds[0])?,
                up32(&plan.riv_rank_bounds[1])?,
            ],
            d_riv_card_bounds: [
                up32(&plan.riv_card_bounds[0])?,
                up32(&plan.riv_card_bounds[1])?,
            ],
            d_riv_card_off: [up32(&plan.riv_card_off[0])?, up32(&plan.riv_card_off[1])?],
            d_riv_card_pos: [up32(&plan.riv_card_pos[0])?, up32(&plan.riv_card_pos[1])?],
            d_lock_off: stream.clone_htod(&lock_off).map_err(e)?,
            d_lock_sigma: stream.clone_htod(&lock_sigma).map_err(e)?,
            d_lock_off_free: stream.clone_htod(&lock_off_free).map_err(e)?,
            rnr,
            d_reach_read,
            d_free: None,
            average_epoch: solver.average_epoch,
            regret_epoch: solver.regret_epoch,
            d_regrets,
            d_strat,
            arena_layout,
            d_reach: [
                stream.alloc_zeros::<f32>(reach_words[0]).map_err(e)?,
                stream.alloc_zeros::<f32>(reach_words[1]).map_err(e)?,
            ],
            d_cfv_slot: up32(&plan.cfv_slot)?,
            d_cfv: stream
                .alloc_zeros::<f32>(plan.cfv_blocks * plan.nh_max)
                .map_err(e)?,
            d_disc: stream.alloc_zeros::<f32>(3).map_err(e)?,
            d_eval_roots: stream.alloc_zeros::<f32>(4 * plan.nh_max).map_err(e)?,
            eval_graphs: [None, None],
            eval_warmed: [false; 2],
            graphs: None,
            h_staging,
            terminal_scratch,
            full_arenas,
            host_off,
            pager: None,
            budget: None, // set below, once the initial uploads are done
            turn_branches: plan.turn_branches,
            river_branches: plan.river_branches,
            cluster_rivers: plan.cluster_rivers,
            iteration: solver.iteration,
            regrets_ahead: solver.regrets_ahead,
            algo: solver.algo,
            board_cards: solver.spot.board.len(),
            _ctx: ctx,
            _sync_on_drop: SyncStreamOnDrop(stream.clone()),
            stream,
            _module: module,
        };
        if let Some(pl) = page_layout {
            let sweeps = gpu.sweeps.len();
            let dev = [
                [
                    dptr(&gpu.d_regrets[0], &gpu.stream),
                    dptr(&gpu.d_regrets[1], &gpu.stream),
                ],
                [
                    dptr(&gpu.d_strat[0], &gpu.stream),
                    dptr(&gpu.d_strat[1], &gpu.stream),
                ],
            ];
            gpu.pager = Some(Pager::new(&gpu._ctx, &gpu.stream, pl, sweeps, dev)?);
        }
        // the free villain's arenas: the CPU solver's, or copies of the
        // villain's main arenas when it has none yet
        match (gpu.rnr, solver.free_arenas.as_deref()) {
            (Some(r), Some(f)) if f.villain == r.villain => {
                let v = r.villain;
                let regrets = gpu.arena_layout[v].upload_store(
                    &gpu.stream,
                    solver,
                    v,
                    0,
                    &f.regrets,
                    gpu.h_staging.as_mut_slice(),
                )?;
                let strat = gpu.arena_layout[v].upload_store(
                    &gpu.stream,
                    solver,
                    v,
                    1,
                    &f.strat,
                    gpu.h_staging.as_mut_slice(),
                )?;
                gpu.d_free = Some(FreeDev {
                    villain: v,
                    regrets,
                    strat,
                });
            }
            _ => gpu.sync_free()?,
        }
        if solver.has_fits() {
            gpu.update_fits(solver, &[])?;
        }
        // choose_layout counted the actual lock and fit payloads; from here
        // on, updates are checked against the same budget
        gpu.budget = (!legacy_budget).then_some(budget_bytes);
        Ok(gpu)
    }

    fn cfg(blocks: u32, shared: u32) -> LaunchConfig {
        LaunchConfig {
            grid_dim: (blocks, 1, 1),
            block_dim: (BLOCK, 1, 1),
            shared_mem_bytes: shared,
        }
    }

    pub fn iterate(&mut self) -> Result<(), String> {
        self.settle_paging()?;
        self.iteration += 1;
        let disc = Discounts::for_solve(self.algo, self.board_cards, self.iteration).regrets_ahead(
            self.algo,
            self.iteration,
            self.regrets_ahead,
        );
        self.stream
            .memcpy_htod(&[disc.pos, disc.neg, disc.strat], &mut self.d_disc)
            .map_err(e)?;
        if let Some(small) = &mut self.small {
            small.set_iteration(&self.stream, self.iteration)?;
        }
        let _ = &disc;
        let sweeps = self.sweep_list();
        if self.graphs.is_none() && self.iteration > 1 {
            // First iteration ran eagerly (JIT warm); capture the sweeps
            // into CUDA graphs. Kernels read discounts from d_disc, so the
            // captured graphs stay valid for every later iteration.
            let mut captured = Vec::with_capacity(sweeps.len());
            for &(p, reuse, free_pass) in &sweeps {
                self.stream
                    .begin_capture(sys::CUstreamCaptureMode::CU_STREAM_CAPTURE_MODE_THREAD_LOCAL)
                    .map_err(e)?;
                let res = self.paired_sweep(p, None, reuse, free_pass);
                let graph = self.stream.end_capture(
                    sys::CUgraphInstantiate_flags::CUDA_GRAPH_INSTANTIATE_FLAG_AUTO_FREE_ON_LAUNCH,
                );
                // Surface sweep errors only after capture mode is exited, but
                // before its own: ending the capture of a paged sweep that
                // stopped half way fails too (its copy streams never joined).
                res?;
                let graph = graph.map_err(e)?;
                captured.push(graph.ok_or_else(|| "graph capture failed".to_string())?);
            }
            self.graphs = Some(captured);
        }
        if let Some(graphs) = &self.graphs {
            for g in graphs {
                g.launch().map_err(e)?;
            }
        } else {
            for (p, reuse, free_pass) in sweeps {
                self.paired_sweep(p, None, reuse, free_pass)?;
            }
        }
        Ok(())
    }

    /// One iteration's sweeps as (traverser, reuse player 1's reach, free
    /// villain pass). Plain: player 0 then player 1, the second reusing
    /// reach1. "Trust the read" mirrors `Solver::iterate`: the hero's sweep
    /// against the mixture, and the villain's read then free sweeps.
    fn sweep_list(&self) -> Vec<(usize, bool, bool)> {
        match self.rnr {
            None => vec![(0, false, false), (1, true, false)],
            Some(r) => {
                let mut v = Vec::with_capacity(3);
                for p in 0..2 {
                    v.push((p, false, false));
                    if p == r.villain {
                        v.push((p, false, true));
                    }
                }
                v
            }
        }
    }

    /// One iteration with a stream sync after every launch, accumulating wall
    /// time per kernel kind. Sync overhead distorts absolute numbers, but the
    /// proportions show where the time goes.
    pub fn iterate_profiled(&mut self) -> Result<Profile, String> {
        self.settle_paging()?;
        self.iteration += 1;
        let disc = Discounts::for_solve(self.algo, self.board_cards, self.iteration).regrets_ahead(
            self.algo,
            self.iteration,
            self.regrets_ahead,
        );
        self.stream
            .memcpy_htod(&[disc.pos, disc.neg, disc.strat], &mut self.d_disc)
            .map_err(e)?;
        if let Some(small) = &mut self.small {
            small.set_iteration(&self.stream, self.iteration)?;
        }
        let mut prof = Profile::default();
        for (p, reuse, free_pass) in self.sweep_list() {
            self.paired_sweep(p, Some(&mut prof), reuse, free_pass)?;
        }
        Ok(prof)
    }

    /// One iteration issued eagerly (no CUDA graph) with timing events:
    /// wall time on the compute stream and, with host-paged groups, the time
    /// it waited for transfers and the copy engines' busy time and bytes per
    /// direction (same arithmetic as `iterate`).
    pub fn iterate_timed(&mut self) -> Result<PageTiming, String> {
        self.settle_paging()?;
        self.iteration += 1;
        let disc = Discounts::for_solve(self.algo, self.board_cards, self.iteration).regrets_ahead(
            self.algo,
            self.iteration,
            self.regrets_ahead,
        );
        self.stream
            .memcpy_htod(&[disc.pos, disc.neg, disc.strat], &mut self.d_disc)
            .map_err(e)?;
        if let Some(small) = &mut self.small {
            small.set_iteration(&self.stream, self.iteration)?;
        }
        // without paging there is one stream: the clock says it
        let start = match &self.pager {
            Some(pg) => {
                pg.start_timer()?;
                None
            }
            None => {
                self.stream.synchronize().map_err(e)?;
                Some(std::time::Instant::now())
            }
        };
        for (p, reuse, free_pass) in self.sweep_list() {
            self.paired_sweep(p, None, reuse, free_pass)?;
        }
        match (&self.pager, start) {
            (Some(pg), _) => pg.stop_timer(),
            (None, Some(start)) => {
                self.stream.synchronize().map_err(e)?;
                let ms = start.elapsed().as_secs_f64() * 1e3;
                Ok(PageTiming {
                    iter_ms: ms,
                    compute_ms: ms,
                    ..Default::default()
                })
            }
            (None, None) => unreachable!(),
        }
    }

    /// Exploitability of the current average strategy, computed entirely on
    /// the GPU (best-response and, with rake, average-EV sweeps). Mirrors
    /// `Solver::exploitability`.
    pub fn exploitability(&mut self, solver: &Solver) -> Result<f64, String> {
        self.settle_paging()?;
        if let Some(r) = self.rnr {
            // "trust the read": convergence of the trust game (rnr.rs)
            let c = self.rnr_root_cfvs(r, false)?;
            return Ok(solver.rnr_exploitability_from(&r, &c));
        }
        let denom = solver.pair_weight_sum();
        if denom <= 0.0 {
            return Ok(f64::NAN);
        }
        let dot = |cfv: &[f32], p: usize| -> f64 {
            solver.spot.weights[p]
                .iter()
                .zip(cfv.iter())
                .map(|(&w, &v)| w as f64 * v as f64)
                .sum::<f64>()
                / denom
        };
        let raked = solver.spot.tree.config.general_sum();
        let key = raked as usize;
        // Warm kernels eagerly once, then capture the fixed evaluation work.
        // Root copies remain on device until a single host download. Dot products
        // below retain the original f64 order and normalization exactly.
        let roots = if !self.eval_warmed[key] {
            // Preserve the original first-check path: very short solves should
            // not pay for device-to-device copy setup or graph instantiation.
            self.eval_down()?;
            let mut roots = vec![0f32; 4 * self.nh_max as usize];
            for p in 0..2 {
                for mode in 0..if raked { 2 } else { 1 } {
                    let cfv = self.eval_root_cfv(p, mode, mode == 0)?;
                    let off = (2 * p + mode as usize) * self.nh_max as usize;
                    roots[off..off + cfv.len()].copy_from_slice(&cfv);
                }
            }
            self.eval_warmed[key] = true;
            roots
        } else {
            if self.eval_graphs[key].is_none() {
                self.stream
                    .begin_capture(sys::CUstreamCaptureMode::CU_STREAM_CAPTURE_MODE_THREAD_LOCAL)
                    .map_err(e)?;
                let result = self.queue_evaluation(raked);
                let graph = self.stream.end_capture(
                    sys::CUgraphInstantiate_flags::CUDA_GRAPH_INSTANTIATE_FLAG_AUTO_FREE_ON_LAUNCH,
                );
                result?;
                let graph = graph.map_err(e)?;
                self.eval_graphs[key] =
                    Some(graph.ok_or_else(|| "evaluation graph capture failed".to_string())?);
            }
            self.eval_graphs[key]
                .as_ref()
                .unwrap()
                .launch()
                .map_err(e)?;
            self.stream.clone_dtoh(&self.d_eval_roots).map_err(e)?
        };
        let mut br = [0f64; 2];
        let mut v = [0f64; 2];
        for p in 0..2 {
            let off = 2 * p * self.nh_max as usize;
            br[p] = dot(&roots[off..off + self.nh[p] as usize], p);
            if raked {
                let off = off + self.nh_max as usize;
                v[p] = dot(&roots[off..off + self.nh[p] as usize], p);
            }
        }
        if solver.spot.tree.config.general_sum() {
            // With rake the game is not zero-sum: compare against actual EVs.
            Ok(((br[0] - v[0]) + (br[1] - v[1])) / 2.0)
        } else {
            Ok((br[0] + br[1]) / 2.0)
        }
    }

    fn queue_evaluation(&mut self, raked: bool) -> Result<(), String> {
        self.eval_down()?;
        for p in 0..2 {
            for mode in 0..if raked { 2 } else { 1 } {
                self.eval_up(p, mode, mode == 0)?;
                let off = (2 * p + mode as usize) * self.nh_max as usize;
                let len = self.nh[p] as usize;
                let root = self.d_cfv.slice(0..len);
                let mut dst = self.d_eval_roots.slice_mut(off..off + len);
                self.stream.memcpy_dtod(&root, &mut dst).map_err(e)?;
            }
        }
        Ok(())
    }

    /// Evaluate using the existing reaches. Terminals can be reused only
    /// between modes for the SAME player, with no intervening solve update.
    fn eval_root_cfv(&mut self, p: usize, mode: i32, terminals: bool) -> Result<Vec<f32>, String> {
        self.eval_up(p, mode, terminals)?;
        // The root already occupies the first CFV span; no staging kernel.
        let root = self.d_cfv.slice(0..self.nh[p] as usize);
        self.stream.clone_dtoh(&root).map_err(e)
    }

    fn eval_down(&mut self) -> Result<(), String> {
        self.eval_down_with(false)
    }

    /// Group reaches survive between sweeps only when there is at most one
    /// group (multiway `groups_resident`); otherwise every group's down
    /// sweep is repeated before its up sweep.
    fn groups_resident(&self) -> bool {
        self.sweeps.len() <= 2
    }

    /// Evaluations redo each group's down sweep right before its up sweep:
    /// with several groups (reaches are scratch), and whenever groups are
    /// host-paged (a group's arenas are on the device only inside its turn).
    fn regroup_eval(&self) -> bool {
        !self.groups_resident() || self.pager.is_some()
    }

    /// Average-strategy down sweep buffers. `free`: play the free villain
    /// (profile locks off; "trust the read").
    fn eval_down_args(&self, free: bool) -> DownArgs {
        let st = &self.stream;
        let locks = if free {
            &self.d_lock_off_free
        } else {
            &self.d_lock_off
        };
        let free_dev = self.d_free.as_ref().filter(|_| free);
        let strat = |q: usize| match free_dev {
            Some(f) if f.villain == q => dptr(&f.strat, st),
            _ => dptr(&self.d_strat[q], st),
        };
        DownArgs {
            arenas: [strat(0), strat(1)],
            sums: true,
            locks: dptr(locks, st),
            reach: [dptr(&self.d_reach[0], st), dptr(&self.d_reach[1], st)],
            nh: self.nh,
        }
    }

    /// `free`: play the free villain (profile locks off; "trust the read").
    /// Grouped plans with several groups only sweep the root part here;
    /// `eval_up_with` re-derives each group's reaches before its up sweep.
    fn eval_down_with(&mut self, free: bool) -> Result<(), String> {
        let a = self.eval_down_args(free);
        self.copy_root(a.reach, a.nh, &mut None)?;
        let sweeps = if self.regroup_eval() {
            1
        } else {
            self.sweeps.len()
        };
        for s in 0..sweeps {
            self.down_sweep(s, &a, &mut None)?;
        }
        Ok(())
    }

    fn eval_up(&mut self, p: usize, mode: i32, terminals: bool) -> Result<(), String> {
        self.eval_up_with(p, mode, terminals, false, false)
    }

    /// `opp_read`: the opponent reach is `d_reach_read` (the read, or the
    /// read/free mixture after `rnr_mix`). `free`: the traverser's own
    /// profile locks don't bind (the free villain's best response).
    fn eval_up_with(
        &mut self,
        p: usize,
        mode: i32,
        terminals: bool,
        opp_read: bool,
        free: bool,
    ) -> Result<(), String> {
        // Scratch terminals do not survive their parent level: never reuse them.
        let terminals = terminals || self.terminal_scratch;
        let regroup = self.regroup_eval();
        if regroup && (opp_read || free) {
            return Err("trust the read is not supported with turn-grouped GPU sweeps".into());
        }
        let st = &self.stream;
        let locks = if free {
            &self.d_lock_off_free
        } else {
            &self.d_lock_off
        };
        let own_strat = match self.d_free.as_ref() {
            Some(f) if free && f.villain == p => &f.strat,
            _ => &self.d_strat[p],
        };
        let opp_reach = match (&self.d_reach_read, opp_read) {
            (Some(read), true) => read,
            (None, true) => return Err("trust the read: reach buffer missing".into()),
            _ => &self.d_reach[1 - p],
        };
        let up = UpArgs {
            p,
            eval: Some(mode),
            terminals,
            regrets: 0,
            strat: dptr(own_strat, st),
            locks: dptr(locks, st),
            own_reach: dptr(&self.d_reach[p], st),
            opp_reach: dptr(opp_reach, st),
        };
        let down = self.eval_down_args(false);
        let pager = self.pager.as_ref();
        if let Some(pg) = pager {
            pg.begin(PageKind::Eval)?;
        }
        for s in 1..self.sweeps.len() {
            if let Some(pg) = pager {
                pg.before(s)?;
            }
            if regroup {
                self.down_sweep(s, &down, &mut None)?;
            }
            self.up_sweep(s, &up, &mut None)?;
            if let Some(pg) = pager {
                pg.after(s, PageKind::Eval)?;
            }
        }
        self.up_sweep(0, &up, &mut None)?;
        if let Some(pg) = pager {
            pg.end()?;
        }
        Ok(())
    }

    /// Root reaches = the range weights (`nh[p] == 0`: player p untouched).
    fn copy_root(
        &self,
        reach: [u64; 2],
        nh: [i32; 2],
        prof: &mut Option<&mut Profile>,
    ) -> Result<(), String> {
        let t0 = profq(prof);
        unsafe {
            self.stream
                .launch_builder(&self.f_copy_root)
                .arg(&self.d_weights[0])
                .arg(&self.d_weights[1])
                .arg(&reach[0])
                .arg(&reach[1])
                .arg(&nh[0])
                .arg(&nh[1])
                .launch(Self::cfg(4, 0))
                .map_err(e)?;
        }
        prof_acc(&self.stream, prof, 0, t0)
    }

    /// Chance edges `sp`: child reach = parent reach without the hands that
    /// hold the dealt card (both players).
    fn down_edges(
        &self,
        sp: LevelSpan,
        a: &DownArgs,
        prof: &mut Option<&mut Profile>,
    ) -> Result<(), String> {
        if sp.count == 0 {
            return Ok(());
        }
        let start = sp.start as i32;
        let count = sp.count as i32;
        let t0 = profq(prof);
        unsafe {
            self.stream
                .launch_builder(&self.f_down_chance)
                .arg(&self.d_chance_parents)
                .arg(&self.d_chance_children)
                .arg(&self.d_chance_cards)
                .arg(&start)
                .arg(&count)
                .arg(&self.d_rsrc[0])
                .arg(&self.d_rsrc[1])
                .arg(&self.d_hand_mask[0])
                .arg(&self.d_hand_mask[1])
                .arg(&a.reach[0])
                .arg(&a.reach[1])
                .arg(&a.nh[0])
                .arg(&a.nh[1])
                .launch(Self::cfg(sp.count, 0))
                .map_err(e)?;
        }
        prof_acc(&self.stream, prof, 2, t0)
    }

    /// Down sweep of sweep `s`: its entry chance edges, then level by level
    /// the action nodes (children's actor reach) and the chance edges.
    fn down_sweep(
        &self,
        s: usize,
        a: &DownArgs,
        prof: &mut Option<&mut Profile>,
    ) -> Result<(), String> {
        let sw = &self.sweeps[s];
        self.down_edges(sw.entry, a, prof)?;
        for ls in &sw.levels {
            let sp = ls.action;
            if sp.count > 0 {
                let start = sp.start as i32;
                let count = sp.count as i32;
                let t0 = profq(prof);
                if let Some(small) = &self.small {
                    self.small_down_action(small, a, sp)?;
                } else {
                    unsafe {
                        self.stream
                            .launch_builder(&self.f_down_action)
                            .arg(&self.d_action_nodes)
                            .arg(&start)
                            .arg(&count)
                            .arg(&self.d_node_player)
                            .arg(&self.d_node_na)
                            .arg(&self.d_node_data_off)
                            .arg(&self.d_node_children_start)
                            .arg(&self.d_children)
                            .arg(&self.d_rsrc[0])
                            .arg(&self.d_rsrc[1])
                            .arg(&a.arenas[0])
                            .arg(&a.arenas[1])
                            .arg(&a.locks)
                            .arg(&self.d_lock_sigma)
                            .arg(&a.reach[0])
                            .arg(&a.reach[1])
                            .arg(&a.nh[0])
                            .arg(&a.nh[1])
                            .launch(Self::cfg(sp.count, 0))
                            .map_err(e)?;
                    }
                }
                prof_acc(&self.stream, prof, 1, t0)?;
            }
            self.down_edges(ls.edge, a, prof)?;
        }
        Ok(())
    }

    /// Up sweep of sweep `s` for traverser `a.p`, deepest level first:
    /// terminals, chance averages, then action nodes (the CFR update, or an
    /// evaluation mode). Group roots write resident cfv slots that the root
    /// part's chance nodes read afterwards.
    fn up_sweep(
        &self,
        s: usize,
        a: &UpArgs,
        prof: &mut Option<&mut Profile>,
    ) -> Result<(), String> {
        let p = a.p;
        let st = &self.stream;
        let (reach0, reach1) = if p == 0 {
            (a.own_reach, a.opp_reach)
        } else {
            (a.opp_reach, a.own_reach)
        };
        let cfv = dptr(&self.d_cfv, st);
        let nh_p = self.nh[p];
        let nh_o = self.nh[1 - p];
        let nh_max = self.nh_max;
        let pi = p as i32;
        let show_shared = (self.riv_max_cnt[1 - p] * 16 + nh_o as usize * 4) as u32;
        // fits exist only on single-sweep plans (with_options refuses them otherwise)
        let fits = a.eval.is_none() && self.sweeps.len() == 1;
        for (l, ls) in self.sweeps[s].levels.iter().enumerate().rev() {
            let sp = ls.fold;
            if a.terminals && sp.count > 0 {
                let start = sp.start as i32;
                let count = sp.count as i32;
                let t0 = profq(prof);
                unsafe {
                    self.stream
                        .launch_builder(&self.f_up_fold)
                        .arg(&self.d_fold_nodes)
                        .arg(&start)
                        .arg(&count)
                        .arg(&pi)
                        .arg(&self.d_node_player)
                        .arg(&self.d_node_twin.slice(p * self.payoff_stride..))
                        .arg(&self.d_node_tlose.slice(p * self.payoff_stride..))
                        .arg(&self.d_rsrc[0])
                        .arg(&self.d_rsrc[1])
                        .arg(&reach0)
                        .arg(&reach1)
                        .arg(&self.d_hand_c1[p])
                        .arg(&self.d_hand_c2[p])
                        .arg(&self.d_fold_card_off[1 - p])
                        .arg(&self.d_fold_card_idx[1 - p])
                        .arg(&self.d_same[p])
                        .arg(&self.d_cfv_slot)
                        .arg(&cfv)
                        .arg(&nh_p)
                        .arg(&nh_o)
                        .arg(&nh_max)
                        .launch(Self::cfg(sp.count, nh_o as u32 * 4))
                        .map_err(e)?;
                }
                self.add_prize(a, sp, false)?;
                prof_acc(st, prof, 3, t0)?;
            }
            let sp = ls.show;
            if a.terminals && sp.count > 0 {
                let start = sp.start as i32;
                let count = sp.count as i32;
                let t0 = profq(prof);
                unsafe {
                    self.stream
                        .launch_builder(&self.f_up_show)
                        .arg(&self.d_show_nodes)
                        .arg(&start)
                        .arg(&count)
                        .arg(&self.d_node_twin.slice(p * self.payoff_stride..))
                        .arg(&self.d_node_tlose.slice(p * self.payoff_stride..))
                        .arg(&self.d_node_ttie.slice(p * self.payoff_stride..))
                        .arg(&self.d_node_river_slot)
                        .arg(&self.d_rsrc[1 - p])
                        .arg(&a.opp_reach)
                        .arg(&self.d_riv_off[p])
                        .arg(&self.d_riv_cnt[p])
                        .arg(&self.d_riv_idx[p])
                        .arg(&self.d_riv_rank_bounds[p])
                        .arg(&self.d_riv_card_bounds[p])
                        .arg(&self.d_riv_off[1 - p])
                        .arg(&self.d_riv_cnt[1 - p])
                        .arg(&self.d_riv_idx[1 - p])
                        .arg(&self.d_riv_card_off[1 - p])
                        .arg(&self.d_riv_card_pos[1 - p])
                        .arg(&self.d_same[p])
                        .arg(&self.d_hand_c1[p])
                        .arg(&self.d_hand_c2[p])
                        .arg(&self.d_cfv_slot)
                        .arg(&cfv)
                        .arg(&nh_p)
                        .arg(&nh_o)
                        .arg(&nh_max)
                        .launch(Self::cfg(sp.count, show_shared))
                        .map_err(e)?;
                }
                self.add_prize(a, sp, true)?;
                prof_acc(st, prof, 4, t0)?;
            }
            let sp = ls.chance;
            if sp.count > 0 {
                let start = sp.start as i32;
                let count = sp.count as i32;
                let t0 = profq(prof);
                unsafe {
                    self.stream
                        .launch_builder(&self.f_up_chance)
                        .arg(&self.d_chance_nodes)
                        .arg(&start)
                        .arg(&count)
                        .arg(&self.d_cc_start)
                        .arg(&self.d_cc_count)
                        .arg(&self.d_cc_card)
                        .arg(&self.d_cc_child)
                        .arg(&self.d_cc_perm)
                        .arg(&self.d_node_cdiv)
                        .arg(&self.d_hand_mask[p])
                        .arg(&self.d_hand_perm[p])
                        .arg(&self.d_cfv_slot)
                        .arg(&cfv)
                        .arg(&nh_p)
                        .arg(&nh_max)
                        .launch(Self::cfg(sp.count, 0))
                        .map_err(e)?;
                }
                prof_acc(st, prof, 5, t0)?;
            }
            if let Some(fsp) = self.fit_spans[p]
                .get(l)
                .copied()
                .filter(|f| fits && f.count > 0)
            {
                let start = fsp.start as i32;
                let count = fsp.count as i32;
                let fit = dptr(&self.d_fit, st);
                if let Some(small) = &self.small {
                    self.small_fit_apply(small, a, fsp)?;
                } else {
                    unsafe {
                        self.stream
                            .launch_builder(&self.f_fit_apply)
                            .arg(&self.d_fit_order)
                            .arg(&start)
                            .arg(&count)
                            .arg(&self.d_fit_node)
                            .arg(&fit)
                            .arg(&self.d_node_na)
                            .arg(&self.d_node_data_off)
                            .arg(&self.d_node_children_start)
                            .arg(&self.d_children)
                            .arg(&a.regrets)
                            .arg(&self.d_rsrc[p])
                            .arg(&a.own_reach)
                            .arg(&self.d_cfv_slot)
                            .arg(&cfv)
                            .arg(&nh_p)
                            .arg(&nh_max)
                            .launch(Self::cfg(fsp.count, 0))
                            .map_err(e)?;
                    }
                }
            }
            let sp = ls.action;
            if sp.count > 0 {
                let start = sp.start as i32;
                let count = sp.count as i32;
                let t0 = profq(prof);
                match (&self.small, a.eval) {
                    (Some(small), _) => self.small_up_action(small, a, sp)?,
                    (None, None) => unsafe {
                        self.stream
                            .launch_builder(&self.f_up_action)
                            .arg(&self.d_action_nodes)
                            .arg(&start)
                            .arg(&count)
                            .arg(&pi)
                            .arg(&self.d_node_player)
                            .arg(&self.d_node_na)
                            .arg(&self.d_node_data_off)
                            .arg(&self.d_node_children_start)
                            .arg(&self.d_children)
                            .arg(&a.regrets)
                            .arg(&a.strat)
                            .arg(&self.d_rsrc[p])
                            .arg(&a.own_reach)
                            .arg(&a.locks)
                            .arg(&self.d_lock_sigma)
                            .arg(&self.d_cfv_slot)
                            .arg(&cfv)
                            .arg(&self.d_disc)
                            .arg(&nh_p)
                            .arg(&nh_max)
                            .launch(Self::cfg(sp.count, 0))
                            .map_err(e)?;
                    },
                    (None, Some(mode)) => unsafe {
                        self.stream
                            .launch_builder(&self.f_up_action_eval)
                            .arg(&self.d_action_nodes)
                            .arg(&start)
                            .arg(&count)
                            .arg(&pi)
                            .arg(&mode)
                            .arg(&self.d_node_player)
                            .arg(&self.d_node_na)
                            .arg(&self.d_node_data_off)
                            .arg(&self.d_node_children_start)
                            .arg(&self.d_children)
                            .arg(&a.strat)
                            .arg(&a.locks)
                            .arg(&self.d_lock_sigma)
                            .arg(&self.d_cfv_slot)
                            .arg(&cfv)
                            .arg(&nh_p)
                            .arg(&nh_max)
                            .launch(Self::cfg(sp.count, 0))
                            .map_err(e)?;
                    },
                }
                prof_acc(st, prof, 6, t0)?;
            }
        }
        Ok(())
    }

    /// Down sweep of the read villain's reach into `d_reach_read`: every
    /// lock binds (the read plays the profile); elsewhere he plays the
    /// shared current strategy (regrets) or, for evaluation, the average.
    /// Only used on single-sweep plans (trust the read refuses groups).
    fn read_down(&mut self, villain: usize, use_strat: bool) -> Result<(), String> {
        let st = &self.stream;
        let mut nh = [0i32; 2];
        nh[villain] = self.nh[villain];
        let read = dptr(
            self.d_reach_read
                .as_ref()
                .ok_or("trust the read: reach buffer missing")?,
            st,
        );
        // the hero's buffer is passed with zero hands: never touched
        let reach = if villain == 0 {
            [read, dptr(&self.d_reach[1], st)]
        } else {
            [dptr(&self.d_reach[0], st), read]
        };
        let arenas = if use_strat {
            &self.d_strat
        } else {
            &self.d_regrets
        };
        let a = DownArgs {
            arenas: [dptr(&arenas[0], st), dptr(&arenas[1], st)],
            sums: use_strat,
            locks: dptr(&self.d_lock_off, st),
            reach,
            nh,
        };
        self.copy_root(reach, nh, &mut None)?;
        for s in 0..self.sweeps.len() {
            self.down_sweep(s, &a, &mut None)?;
        }
        Ok(())
    }

    /// free = trust * read + (1 - trust) * free, over the villain's whole
    /// reach buffer `d_reach[villain]` (both share one slot layout): the
    /// reach the hero faces. `d_reach_read` keeps the read's.
    fn rnr_mix(&mut self, r: crate::rnr::Trust) -> Result<(), String> {
        let read = self
            .d_reach_read
            .as_ref()
            .ok_or("trust the read: reach buffer missing")?;
        // a word of small reaches holds two
        let n = read.len() as i64 * if self.small.is_some() { 2 } else { 1 };
        let blocks = (n as u64).div_ceil(BLOCK as u64).clamp(1, 65_535) as u32;
        unsafe {
            self.stream
                .launch_builder(&self.f_rnr_mix)
                .arg(&mut self.d_reach[r.villain])
                .arg(read)
                .arg(&r.trust)
                .arg(&n)
                .launch(Self::cfg(blocks, 0))
                .map_err(e)?;
        }
        Ok(())
    }

    /// Root values of the trust game under average strategies (mirrors
    /// `Solver::rnr_root_cfvs`), evaluated eagerly. The free villain's down
    /// sweep comes last: the hero's mixture reuses it.
    fn rnr_root_cfvs(
        &mut self,
        r: crate::rnr::Trust,
        with_read: bool,
    ) -> Result<crate::rnr::RnrCfvs, String> {
        let (v, h) = (r.villain, 1 - r.villain);
        self.ensure_reach_read(v)?;
        let root = |gpu: &mut GpuSolver, p: usize| -> Result<Vec<f32>, String> {
            let span = gpu.d_cfv.slice(0..gpu.nh[p] as usize);
            gpu.stream.clone_dtoh(&span).map_err(e)
        };
        // the read villain: locks bind, main arenas
        self.eval_down_with(false)?;
        self.eval_up_with(v, 0, true, false, false)?;
        let br_read = root(self, v)?;
        self.eval_up_with(v, 1, false, false, false)?;
        let ev_read = root(self, v)?;
        // the free villain: profile locks off, his own arenas
        self.eval_down_with(true)?;
        self.eval_up_with(v, 0, true, false, true)?;
        let br_villain = root(self, v)?;
        self.eval_up_with(v, 1, false, false, true)?;
        let ev_villain = root(self, v)?;
        self.read_down(v, true)?;
        let ev_hero_vs_read = if with_read {
            self.eval_up_with(h, 1, true, true, false)?;
            root(self, h)?
        } else {
            Vec::new()
        };
        self.rnr_mix(r)?;
        self.eval_up_with(h, 0, true, false, false)?;
        let br_hero = root(self, h)?;
        self.eval_up_with(h, 1, false, false, false)?;
        let ev_hero = root(self, h)?;
        Ok(crate::rnr::RnrCfvs {
            br_hero,
            ev_hero,
            br_villain,
            ev_villain,
            br_read,
            ev_read,
            ev_hero_vs_read,
        })
    }

    /// `Solver::trust_readout` on the GPU (current device strategies).
    pub fn trust_readout(&mut self, solver: &Solver) -> Result<crate::rnr::TrustReadout, String> {
        let r = solver.readout_trust()?;
        let c = self.rnr_root_cfvs(r, true)?;
        let exploit = if self.rnr.is_some() {
            solver.rnr_exploitability_from(&r, &c)
        } else {
            if self.d_reach_read.is_some() && solver.rnr_active().is_none() {
                self.d_reach_read = None; // only needed while the dial is on
            }
            self.exploitability(solver)?
        };
        solver.readout_from(&r, &c, exploit)
    }

    // Standalone/continuation calls may follow changed roots or a workspace
    // swap, so even p=1 must refresh both players' reaches.
    fn sweep(&mut self, p: usize, prof: Option<&mut Profile>) -> Result<(), String> {
        self.paired_sweep(p, prof, false, false)
    }

    /// One traverser sweep. `free_pass`: the free villain's sweep under
    /// "trust the read" (profile locks off, his own arenas). Grouped plans:
    /// root part down, then per group {entry, down, up}, then root part up.
    fn paired_sweep(
        &mut self,
        p: usize,
        mut prof: Option<&mut Profile>,
        reuse_player1_reach: bool,
        free_pass: bool,
    ) -> Result<(), String> {
        debug_assert!(!reuse_player1_reach || p == 1);
        let nh0 = self.nh[0];
        let nh1 = self.nh[1];
        // Only the second sweep of an uninterrupted pair can reuse reach1:
        // p0 up updates player0 learning state and never writes either reach.
        // Every first sweep stays full, including after evaluation or resume.
        let mut down_nh = [nh0, if reuse_player1_reach { 0 } else { nh1 }];
        // "trust the read": the hero's and the free villain's sweeps play the
        // free villain down (profile locks off, his own arenas), and the
        // hero's up sweep then faces the read/free mixture; the read
        // villain's sweep is an ordinary locked sweep in the main arenas.
        let rnr = self.rnr;
        let hero_vs_mix = matches!(rnr, Some(r) if r.villain != p);
        let free_pass = free_pass && matches!(rnr, Some(r) if r.villain == p);
        let free_view = hero_vs_mix || free_pass;
        // The villain's two sweeps share the reaches: the hero's does not
        // change between them, the read villain's own reach is still the one
        // the hero's sweep computed (`d_reach_read`; when the villain goes
        // first, his read sweep computes it), and the free villain's sweep
        // only refreshes the free reach.
        let read_pass = matches!(rnr, Some(r) if r.villain == p) && !free_pass;
        if let Some(r) = rnr.filter(|_| read_pass || free_pass) {
            let skip = if read_pass { r.villain } else { 1 - r.villain };
            down_nh[skip] = 0;
        }

        let st = &self.stream;
        let reach = [dptr(&self.d_reach[0], st), dptr(&self.d_reach[1], st)];
        let root = {
            let locks = if free_view {
                &self.d_lock_off_free
            } else {
                &self.d_lock_off
            };
            let free_dev = self.d_free.as_ref().filter(|_| free_view);
            let regrets = |q: usize| match free_dev {
                Some(f) if f.villain == q => dptr(&f.regrets, st),
                _ => dptr(&self.d_regrets[q], st),
            };
            DownArgs {
                arenas: [regrets(0), regrets(1)],
                sums: false,
                locks: dptr(locks, st),
                reach,
                nh: down_nh,
            }
        };
        // A group's reaches outlive the group's sweep only when it is the
        // only group: otherwise each group recomputes both players' reaches.
        let group = if self.groups_resident() {
            root
        } else {
            DownArgs {
                nh: [nh0, nh1],
                ..root
            }
        };
        if let Some(pg) = &self.pager {
            pg.begin(PageKind::Iterate(p))?;
        }
        self.copy_root(reach, down_nh, &mut prof)?;
        self.down_sweep(0, &root, &mut prof)?;

        if let Some(r) = rnr.filter(|_| hero_vs_mix) {
            // the read's reach, then d_reach[villain] = p * read + (1 - p) * free
            self.read_down(r.villain, false)?;
            self.rnr_mix(r)?;
        } else if read_pass && p == 0 {
            // the villain sweeps first: no hero sweep has computed it yet
            self.read_down(p, false)?;
        }
        let st = &self.stream;
        let up_locks = if free_pass {
            &self.d_lock_off_free
        } else {
            &self.d_lock_off
        };
        let (up_regrets, up_strat) = match self.d_free.as_ref().filter(|_| free_pass) {
            Some(f) => (&f.regrets, &f.strat),
            None => (&self.d_regrets[p], &self.d_strat[p]),
        };
        // the traverser's own reach (the read villain's is d_reach_read) and
        // the opponent's (for the hero: the mixture, in d_reach[villain])
        let own_reach = match (&self.d_reach_read, read_pass) {
            (Some(read), true) => dptr(read, st),
            _ => reach[p],
        };
        let up = UpArgs {
            p,
            eval: None,
            terminals: true,
            regrets: dptr(up_regrets, st),
            strat: dptr(up_strat, st),
            locks: dptr(up_locks, st),
            own_reach,
            opp_reach: reach[1 - p],
        };
        let pager = self.pager.as_ref();
        for s in 1..self.sweeps.len() {
            if let Some(pg) = pager {
                pg.before(s)?;
            }
            self.down_sweep(s, &group, &mut prof)?;
            self.up_sweep(s, &up, &mut prof)?;
            if let Some(pg) = pager {
                pg.after(s, PageKind::Iterate(p))?;
            }
        }
        self.up_sweep(0, &up, &mut prof)?;
        if let Some(pg) = pager {
            pg.end()?;
        }
        // once per iteration, after its last sweep
        let last_sweep = p == 1 && !(matches!(rnr, Some(r) if r.villain == 1) && !free_pass);
        if last_sweep && !self.fit_nodes.is_empty() {
            let count = self.fit_nodes.len() as i32;
            unsafe {
                self.stream
                    .launch_builder(&self.f_fit_dual)
                    .arg(&mut self.d_fit)
                    .arg(&self.d_fit_node)
                    .arg(&self.d_node_na)
                    .arg(&count)
                    .launch(LaunchConfig {
                        grid_dim: ((count as u32).div_ceil(BLOCK), 1, 1),
                        block_dim: (BLOCK, 1, 1),
                        shared_mem_bytes: 0,
                    })
                    .map_err(e)?;
            }
        }
        Ok(())
    }

    /// Upload the solver's running fits (targets and dual state) and
    /// restart the device average strategy at `fresh` nodes (those whose CPU
    /// average `Solver::prepare_fits` just restarted). Call after
    /// `update_locks` whenever fits change; captured graphs are rebuilt.
    pub fn update_fits(&mut self, solver: &Solver, fresh: &[u32]) -> Result<(), String> {
        let entries = solver.fit_entries();
        if self.host_off.is_some() && !entries.is_empty() {
            return Err("least-exploitable fits need host arenas (compact host store)".into());
        }
        if !self.groups.is_empty() && !entries.is_empty() {
            return Err(
                "this tree only fits the GPU a part at a time, which cannot take least-exploitable fits"
                    .into(),
            );
        }
        self.check_update_budget(solver, "fits", fit_payload_bytes(solver), false)?;
        let nn = self.h_node_level.len();
        let mut rows: Vec<(usize, u32, u32)> = Vec::new(); // (player, level, k)
        let mut nodes = Vec::with_capacity(entries.len());
        let mut data = vec![0f32; entries.len().max(1) * FIT_STRIDE];
        for (k, (idx, fit)) in entries.iter().enumerate() {
            let i = *idx as usize;
            let na = fit.target.len();
            if i >= nn || self.h_node_level[i] == u32::MAX || self.h_node_data_off[i] == u64::MAX {
                return Err("the GPU plan does not traverse this fit's node".into());
            }
            if na > FIT_NA {
                return Err(format!(
                    "least-exploitable fits support up to {FIT_NA} actions"
                ));
            }
            let f = &mut data[k * FIT_STRIDE..(k + 1) * FIT_STRIDE];
            for a in 0..na {
                f[a] = fit.target[a];
                f[8 + a] = fit.bounty[a] as f32;
                f[16 + a] = fit.push_state()[a] as f32;
                f[33 + a] = fit.last_freq[a] as f32;
            }
            f[41] = fit.pot as f32;
            f[42] = fit.steps as f32;
            f[43] = fit.mass as f32;
            nodes.push(*idx);
            rows.push((fit.player, self.h_node_level[i], k as u32));
        }
        rows.sort();
        let mut spans = [
            vec![LevelSpan::default(); self.num_levels],
            vec![LevelSpan::default(); self.num_levels],
        ];
        let mut order = Vec::with_capacity(rows.len().max(1));
        for &(p, l, k) in &rows {
            let sp = &mut spans[p][l as usize];
            if sp.count == 0 {
                sp.start = order.len() as u32;
            }
            sp.count += 1;
            order.push(k);
        }
        if order.is_empty() {
            order.push(0);
        }
        let mut node_buf = nodes.clone();
        if node_buf.is_empty() {
            node_buf.push(0);
        }
        self.d_fit = self.stream.clone_htod(&data).map_err(e)?;
        self.d_fit_node = self.stream.clone_htod(&node_buf).map_err(e)?;
        self.d_fit_order = self.stream.clone_htod(&order).map_err(e)?;
        self.fit_spans = spans;
        self.fit_nodes = nodes;
        for &idx in fresh {
            let node = &solver.spot.tree.nodes[idx as usize];
            let p = node.player as usize;
            let off = self.h_node_data_off[idx as usize];
            if off == u64::MAX {
                continue;
            }
            let len = node.num_children as usize * self.nh[p] as usize;
            if let Some(small) = self.arena_layout[p].small() {
                let (d_strat, node) = (&mut self.d_strat[p], (idx, node));
                small.clear_node(&self.stream, d_strat, 1, node, off as usize, len)?;
                continue;
            }
            let mut view = self.d_strat[p].slice_mut(off as usize..off as usize + len);
            self.stream.memset_zeros(&mut view).map_err(e)?;
        }
        // captured graphs hold pointers to the old fit buffers
        self.graphs = None;
        self.eval_graphs = [None, None];
        Ok(())
    }

    /// Copy the fits' dual state (bounty, push, last frequency, steps) back
    /// into the CPU solver.
    pub fn download_fits(&mut self, solver: &mut Solver) -> Result<(), String> {
        if self.fit_nodes.is_empty() {
            return Ok(());
        }
        let data = self.stream.clone_dtoh(&self.d_fit).map_err(e)?;
        for (k, &idx) in self.fit_nodes.iter().enumerate() {
            let f = &data[k * FIT_STRIDE..(k + 1) * FIT_STRIDE];
            let na = solver.spot.tree.nodes[idx as usize].num_children as usize;
            let g = |o: usize| (0..na).map(|a| f[o + a] as f64).collect::<Vec<f64>>();
            solver.set_fit_state(idx, &g(8), &g(16), &g(33), f[42] as u32);
        }
        Ok(())
    }

    /// Copy regrets and average strategy of every action node on each fit's
    /// line (the nodes the fit readout walks) into the CPU solver. A few KB
    /// per node, so a running fit's readout stays fresh between full syncs.
    pub fn sync_fit_lines(&mut self, solver: &mut Solver) -> Result<(), String> {
        self.require_host_arenas()?;
        let nodes = solver.fit_line_nodes();
        self.stream.synchronize().map_err(e)?;
        for idx in nodes {
            let node = &solver.spot.tree.nodes[idx as usize];
            let p = node.player as usize;
            let off = self.h_node_data_off[idx as usize];
            if off == u64::MAX {
                continue;
            }
            let len = node.num_children as usize * self.nh[p] as usize;
            if let Some(small) = self.arena_layout[p].small() {
                for (which, dev, store) in [
                    (0, &self.d_regrets[p], &solver.regrets[p]),
                    (1, &self.d_strat[p], &solver.strat[p]),
                ] {
                    let (st, node) = (&self.stream, (idx, node));
                    small.download_node(st, dev, store, which, node, off as usize, len)?;
                }
                continue;
            }
            let r = self
                .stream
                .clone_dtoh(&self.d_regrets[p].slice(off as usize..off as usize + len))
                .map_err(e)?;
            let st = self
                .stream
                .clone_dtoh(&self.d_strat[p].slice(off as usize..off as usize + len))
                .map_err(e)?;
            unsafe {
                solver.regrets[p].write_f32(idx, node.data_offset, len, &r);
                solver.strat[p].write_f32(idx, node.data_offset, len, &st);
            }
        }
        Ok(())
    }

    /// Only representative branches get fresh data from the device; queries
    /// and saves fill their siblings again (`Solver::ensure_symmetric`). Said
    /// before the first write, so that it also holds for a copy that fails
    /// half way.
    fn stale_siblings(&self, solver: &mut Solver) {
        if self.iso_active {
            solver.mark_sym_dirty();
        }
    }

    /// Copy GPU arenas back into the CPU solver (for queries/BR/saves).
    /// Works for both f32 and compressed CPU storage (encodes per node).
    /// If it fails half way, `solver` holds some arrays of this round beside
    /// others of the last copy, whose `iteration` it keeps. That is a start to
    /// solve on from, and its accuracy has to be measured again.
    pub fn sync_to_cpu(&mut self, solver: &mut Solver) -> Result<(), String> {
        self.require_host_arenas()?;
        self.stream.synchronize().map_err(e)?;
        self.stale_siblings(solver);
        for p in 0..2 {
            let len = self.d_regrets[p].len();
            self.stream
                .memcpy_dtoh(
                    &self.d_regrets[p],
                    &mut self.h_staging.as_mut_slice()[..len],
                )
                .map_err(e)?;
            self.stream.synchronize().map_err(e)?;
            self.arena_layout[p].write(solver, p, 0, &self.h_staging.as_slice()[..len]);
            // in small numbers the two arenas differ in length
            let len = self.d_strat[p].len();
            self.stream
                .memcpy_dtoh(&self.d_strat[p], &mut self.h_staging.as_mut_slice()[..len])
                .map_err(e)?;
            self.stream.synchronize().map_err(e)?;
            self.arena_layout[p].write(solver, p, 1, &self.h_staging.as_slice()[..len]);
        }
        self.sync_free_to_cpu(solver, true)?;
        solver.iteration = self.iteration;
        Ok(())
    }

    /// Copy only the cumulative strategy back — all that exploitability
    /// checks and strategy queries need; half the PCIe traffic.
    pub fn sync_strategy(&mut self, solver: &mut Solver) -> Result<(), String> {
        self.require_host_arenas()?;
        self.stream.synchronize().map_err(e)?;
        self.stale_siblings(solver);
        for p in 0..2 {
            let len = self.d_strat[p].len();
            self.stream
                .memcpy_dtoh(&self.d_strat[p], &mut self.h_staging.as_mut_slice()[..len])
                .map_err(e)?;
            self.stream.synchronize().map_err(e)?;
            self.arena_layout[p].write(solver, p, 1, &self.h_staging.as_slice()[..len]);
        }
        self.sync_free_to_cpu(solver, false)?;
        solver.iteration = self.iteration;
        Ok(())
    }

    /// Copy only the cumulative regrets back without touching `solver.strat`
    /// or `solver.iteration` (half the PCIe traffic; used when falling back
    /// after an in-place lock update or for regret-only warm-start handoffs).
    pub fn sync_regrets(&mut self, solver: &mut Solver) -> Result<(), String> {
        self.require_host_arenas()?;
        self.stream.synchronize().map_err(e)?;
        self.stale_siblings(solver);
        for p in 0..2 {
            // Regrets the host cleared since (a restart after a profile lock,
            // before an in-place GPU update failed) stay cleared: the device
            // still has the ones from before.
            if solver.regret_epoch[p] != self.regret_epoch[p] {
                continue;
            }
            let len = self.d_regrets[p].len();
            self.stream
                .memcpy_dtoh(
                    &self.d_regrets[p],
                    &mut self.h_staging.as_mut_slice()[..len],
                )
                .map_err(e)?;
            self.stream.synchronize().map_err(e)?;
            self.arena_layout[p].write(solver, p, 0, &self.h_staging.as_slice()[..len]);
        }
        // after a first pass: the turn and river cards it left out
        clusters::hand_over(
            solver,
            &self.river_branches,
            &self.turn_branches,
            self.cluster_rivers.as_ref(),
        );
        if self.d_free.is_some() {
            self.sync_free_to_cpu(solver, true)?;
        } else if let Some(r) = solver.rnr_active() {
            // Re-seed host free_arenas from the freshly restored villain regrets
            // if set_trust ran before GPU adaptation fell back to CPU.
            solver.free_arenas = None;
            solver.sync_free_arenas(Some(r));
        }
        Ok(())
    }

    /// Current average-restart epoch on the device (mirrors `Solver::average_epoch`).
    pub fn average_epoch(&self) -> u32 {
        self.average_epoch
    }

    fn require_host_arenas(&self) -> Result<(), String> {
        match self.host_off {
            Some(_) => {
                Err("compact host store: the strategy comes back through finish_compact".into())
            }
            None => Ok(()),
        }
    }

    /// Whether this solve keeps a compact host store (the CPU solver was
    /// built `without_arenas`).
    pub fn compact_host(&self) -> bool {
        self.host_off.is_some()
    }

    /// End a compact-host solve: download the cumulative strategy of the
    /// reached action nodes in the device's compact layout and attach it to
    /// `solver` (`Solver::attach_compact`), which then answers strategy reads
    /// and traversals exactly as a full f32 store after `ensure_symmetric`
    /// would. The device buffers are freed. Regrets are not kept.
    pub fn finish_compact(mut self, solver: &mut Solver) -> Result<(), String> {
        let host_off = self
            .host_off
            .take()
            .ok_or("not a compact host solve (finish_compact)")?;
        self.stream.synchronize().map_err(e)?;
        let iteration = self.iteration;
        let use_iso = solver.use_isomorphism;
        let mut parts: crate::compact::CompactParts = [Vec::new(), Vec::new()];
        match self.pager.take() {
            Some(mut pg) => {
                // the paged groups' strategy sums are already in the pinned images
                pg.drain()?;
                pg.drop_regrets()?;
                for p in 0..2 {
                    let res = pg.layout.arenas.resident[p];
                    if res > 0 {
                        let host = self
                            .stream
                            .clone_dtoh(&self.d_strat[p].slice(0..res))
                            .map_err(e)?;
                        parts[p].push(crate::compact::ArenaPart {
                            start: 0,
                            data: Box::new(host),
                        });
                    }
                    parts[p].push(crate::compact::ArenaPart {
                        start: res as u64,
                        data: Box::new(pg.take_strategy(p)?),
                    });
                }
            }
            None => {
                for p in 0..2 {
                    let host = self.stream.clone_dtoh(&self.d_strat[p]).map_err(e)?;
                    parts[p].push(crate::compact::ArenaPart {
                        start: 0,
                        data: Box::new(host),
                    });
                }
            }
        }
        drop(self);
        let c = crate::compact::CompactStrategy::new(&solver.spot, use_iso, &host_off, parts)?;
        solver.attach_compact(c);
        solver.iteration = iteration;
        Ok(())
    }

    /// Host paging: before issuing paged work, wait out the copies of a
    /// sweep that stopped on an error (`Pager::settle`). Outside any graph
    /// capture, so the wait never lands in one.
    fn settle_paging(&self) -> Result<(), String> {
        match &self.pager {
            Some(pg) => pg.settle(),
            None => Ok(()),
        }
    }

    /// Block until all queued GPU work is done (for timing).
    pub fn synchronize(&self) -> Result<(), String> {
        if let Some(pg) = &self.pager {
            pg.synchronize()?;
        }
        self.stream.synchronize().map_err(e)
    }

    /// Device bytes currently allocated, by class (from the live buffers).
    pub fn device_bytes(&self) -> HuGpuBytes {
        let b = |n: usize| n as u64;
        let arenas = (0..2)
            .map(|p| b(self.d_regrets[p].num_bytes() + self.d_strat[p].num_bytes()))
            .sum();
        let reach = b(self.d_reach[0].num_bytes() + self.d_reach[1].num_bytes());
        let mut read = self.d_reach_read.as_ref().map_or(0, |r| b(r.num_bytes()));
        if let Some(f) = &self.d_free {
            read += b(f.regrets.num_bytes() + f.strat.num_bytes());
        }
        let pair = |x: &[CudaSlice<u32>; 2]| b(x[0].num_bytes() + x[1].num_bytes());
        let tables = b(self.d_action_nodes.num_bytes()
            + self.d_chance_parents.num_bytes()
            + self.d_chance_children.num_bytes()
            + self.d_chance_cards.num_bytes()
            + self.d_chance_nodes.num_bytes()
            + self.d_fold_nodes.num_bytes()
            + self.d_show_nodes.num_bytes()
            + self.d_node_player.num_bytes()
            + self.d_node_na.num_bytes()
            + self.d_node_data_off.num_bytes()
            + self.d_node_children_start.num_bytes()
            + self.d_node_twin.num_bytes()
            + self.d_node_tlose.num_bytes()
            + self.d_node_ttie.num_bytes()
            + self.d_node_cdiv.num_bytes()
            + self.d_node_river_slot.num_bytes()
            + self.d_cc_start.num_bytes()
            + self.d_cc_count.num_bytes()
            + self.d_cc_card.num_bytes()
            + self.d_cc_child.num_bytes()
            + self.d_cc_perm.num_bytes()
            + self.d_children.num_bytes()
            + self.d_cfv_slot.num_bytes()
            + self.d_lock_off.num_bytes()
            + self.d_lock_off_free.num_bytes()
            + self.d_lock_sigma.num_bytes()
            + self.d_fit.num_bytes()
            + self.d_fit_node.num_bytes()
            + self.d_fit_order.num_bytes()
            + self.d_disc.num_bytes()
            + self.d_eval_roots.num_bytes())
            + pair(&self.d_hand_perm)
            + pair(&self.d_rsrc)
            + pair(&self.d_fold_card_off)
            + pair(&self.d_fold_card_idx)
            + pair(&self.d_hand_c1)
            + pair(&self.d_hand_c2)
            + b(self.d_hand_mask[0].num_bytes() + self.d_hand_mask[1].num_bytes())
            + pair(&self.d_same)
            + b(self.d_weights[0].num_bytes() + self.d_weights[1].num_bytes())
            + pair(&self.d_riv_off)
            + pair(&self.d_riv_cnt)
            + pair(&self.d_riv_idx)
            + pair(&self.d_riv_rank_bounds)
            + pair(&self.d_riv_card_bounds)
            + pair(&self.d_riv_card_off)
            + pair(&self.d_riv_card_pos);
        let small = self.small.as_ref().map_or(0, |s| b(s.num_bytes()));
        HuGpuBytes {
            arenas,
            reach,
            cfv: b(self.d_cfv.num_bytes()),
            tables: tables + small,
            read,
            headroom: HEADROOM,
        }
    }

    /// One-line layout summary, e.g. "f32 compact arenas, terminal cfv in
    /// scratch, 5.95 GB on device".
    pub fn describe(&self) -> String {
        let total = self.device_bytes().total() - HEADROOM;
        let mut groups = match self.groups.len() {
            0 => String::new(),
            n => format!(
                ", {n} turn group{} (<= {} cards)",
                if n == 1 { "" } else { "s" },
                self.max_group_cards()
            ),
        };
        let numbers = match self.small_numbers() {
            None => "f32",
            Some(RiverMode::Exact16) => "16-bit",
            Some(RiverMode::I8RegretU16Strat) => "16-bit (8-bit river regrets)",
            Some(RiverMode::CompactU8Sqrt) => "16-bit (8-bit river)",
        };
        if let Some(pi) = self.paging() {
            groups += &format!(
                ", {} host-paged ({:.2} GB pinned, {:.2} GB/iter over PCIe)",
                pi.paged_groups,
                pi.host_pinned_bytes as f64 / 1e9,
                (pi.h2d_bytes_per_iter + pi.d2h_bytes_per_iter) as f64 / 1e9
            );
        }
        format!(
            "{numbers} {} arenas, terminal cfv {}{groups}, {:.2} GB on device",
            if self.full_arenas { "full" } else { "compact" },
            if self.terminal_scratch {
                "in scratch"
            } else {
                "resident"
            },
            total as f64 / 1e9
        )
    }

    /// The small numbers this solve runs in (None = f32, as whenever it fits).
    pub fn small_numbers(&self) -> Option<RiverMode> {
        self.small.as_ref().map(Small::river)
    }

    /// First-layer card groups swept one at a time (empty = resident).
    pub fn groups(&self) -> &[Vec<u8>] {
        &self.groups
    }

    /// Host paging of the layout (None: everything on the device).
    pub fn paging(&self) -> Option<PagingInfo> {
        let pg = self.pager.as_ref()?;
        let paged: Vec<bool> = (1..self.sweeps.len())
            .map(|s| pg.layout.groups.iter().any(|g| g.sweep == s))
            .collect();
        Some(PagingInfo::new(paged, &pg.layout.arenas))
    }

    /// Player p's arena (which: 0 regrets, 1 strategy sums) of a compact
    /// host solve, in the node order of the reached action nodes
    /// (`compact::compact_layout`), wherever its blocks live (device,
    /// paged host images): compares layouts bit for bit.
    pub fn arena_image(&self, solver: &Solver, which: usize, p: usize) -> Result<Vec<f32>, String> {
        let host_off = self
            .host_off
            .as_ref()
            .ok_or("arena_image needs a compact host solve")?;
        self.stream.synchronize().map_err(e)?;
        // drained (paged runs): the images are complete
        let paged = self
            .pager
            .as_ref()
            .map(|pg| pg.image(which, p))
            .transpose()?;
        let dev = self
            .stream
            .clone_dtoh(if which == 0 {
                &self.d_regrets[p]
            } else {
                &self.d_strat[p]
            })
            .map_err(e)?;
        let nh = self.nh[p] as usize;
        let mut out = Vec::new();
        for (i, node) in solver.spot.tree.nodes.iter().enumerate() {
            if host_off[i] == u64::MAX || node.player as usize != p {
                continue;
            }
            let len = node.num_children as usize * nh;
            match (&self.pager, paged) {
                (Some(pg), Some(image)) if host_off[i] as usize >= pg.layout.arenas.resident[p] => {
                    let at = host_off[i] as usize - pg.layout.arenas.resident[p];
                    out.extend_from_slice(&image[at..at + len]);
                }
                _ => {
                    let at = self.h_node_data_off[i] as usize;
                    out.extend_from_slice(&dev[at..at + len]);
                }
            }
        }
        Ok(out)
    }

    /// Cards in the largest group (0 = resident).
    pub fn max_group_cards(&self) -> usize {
        self.groups.iter().map(Vec::len).max().unwrap_or(0)
    }

    /// Whether terminal cfvs share the per-level scratch.
    pub fn terminal_scratch(&self) -> bool {
        self.terminal_scratch
    }

    /// `Solver::sync_free_arenas` on the device: the free villain gets copies
    /// of the villain's arenas when the dial turns on, and loses them when
    /// it turns off.
    fn sync_free(&mut self) -> Result<(), String> {
        match self.rnr {
            Some(r) if self.d_free.as_ref().is_none_or(|f| f.villain != r.villain) => {
                let v = r.villain;
                let mut regrets = self
                    .stream
                    .alloc_zeros::<f32>(self.d_regrets[v].len())
                    .map_err(e)?;
                let mut strat = self
                    .stream
                    .alloc_zeros::<f32>(self.d_strat[v].len())
                    .map_err(e)?;
                self.stream
                    .memcpy_dtod(&self.d_regrets[v], &mut regrets)
                    .map_err(e)?;
                self.stream
                    .memcpy_dtod(&self.d_strat[v], &mut strat)
                    .map_err(e)?;
                self.d_free = Some(FreeDev {
                    villain: v,
                    regrets,
                    strat,
                });
            }
            Some(_) => {}
            None => self.d_free = None,
        }
        Ok(())
    }

    /// Download the free villain's arenas into the CPU solver's.
    fn sync_free_to_cpu(&mut self, solver: &mut Solver, regrets_too: bool) -> Result<(), String> {
        solver.sync_free_arenas(self.rnr);
        let (Some(f), Some(host)) = (self.d_free.as_ref(), solver.free_arenas.as_deref()) else {
            return Ok(());
        };
        let v = f.villain;
        for (which, dev, store) in [(0, &f.regrets, &host.regrets), (1, &f.strat, &host.strat)] {
            if which == 0 && !regrets_too {
                continue;
            }
            let len = dev.len();
            self.stream
                .memcpy_dtoh(dev, &mut self.h_staging.as_mut_slice()[..len])
                .map_err(e)?;
            self.stream.synchronize().map_err(e)?;
            self.arena_layout[v].write_store(
                solver,
                v,
                which,
                store,
                &self.h_staging.as_slice()[..len],
            );
        }
        Ok(())
    }

    /// Allocate the read villain's reach buffer if it is missing. Every
    /// caller goes through here: `update_locks` (dial on) and the trust-game
    /// root values (`trust_readout`, which also runs with the dial off and
    /// drops the buffer again). For `with_options` solvers the retained budget
    /// is checked first, counting the new buffer on top of the current device
    /// bytes (a replaced buffer is freed only after its replacement exists);
    /// a refusal allocates nothing and leaves the solver unchanged.
    fn ensure_reach_read(&mut self, villain: usize) -> Result<(), String> {
        let len = self.d_reach[villain].len();
        if self.d_reach_read.as_ref().is_none_or(|b| b.len() != len) {
            if let Some(budget) = self.budget {
                let need = self.device_bytes().total() + self.d_reach[villain].num_bytes() as u64;
                if need > budget {
                    return Err(format!(
                        "{} with the read villain's reach buffer; the GPU solver is unchanged",
                        nofit_msg(need, budget)
                    ));
                }
            }
            self.d_reach_read = Some(self.stream.alloc_zeros::<f32>(len).map_err(e)?);
        }
        Ok(())
    }

    /// `with_options`' budget after construction. An update must fit with
    /// the buffers it allocates (`new_bytes`, plus the trust dial's copies when
    /// `trust` and the dial turns on) counted on top of the current ones: each
    /// replacement is allocated before the buffer it replaces is freed.
    /// Checked before anything is allocated, so a refused update leaves the
    /// solver as it was.
    fn check_update_budget(
        &self,
        solver: &Solver,
        what: &str,
        new_bytes: u64,
        trust: bool,
    ) -> Result<(), String> {
        let Some(budget) = self.budget else {
            return Ok(());
        };
        let mut need = self.device_bytes().total() + new_bytes;
        if let Some(r) = solver.rnr_active().filter(|_| trust) {
            let v = r.villain;
            if self.d_free.as_ref().is_none_or(|f| f.villain != v) {
                need += (self.d_regrets[v].num_bytes() + self.d_strat[v].num_bytes()) as u64;
            }
            if self
                .d_reach_read
                .as_ref()
                .is_none_or(|b| b.len() != self.d_reach[v].len())
            {
                need += self.d_reach[v].num_bytes() as u64;
            }
        }
        if need > budget {
            return Err(format!(
                "{} with the new {what}; the GPU solver is unchanged",
                nofit_msg(need, budget)
            ));
        }
        Ok(())
    }

    /// Re-upload the lock table after `solver.locks` changed, or after
    /// `Solver::set_trust` (the "trust the read" dial).
    pub fn update_locks(&mut self, solver: &Solver) -> Result<(), String> {
        if self.host_off.is_some() && (!solver.locks.is_empty() || solver.rnr_active().is_some()) {
            return Err(
                "node locks and trust the read need host arenas (compact host store)".into(),
            );
        }
        if self.host_off.is_some() && solver.average_epoch != self.average_epoch {
            return Err("a restart needs host arenas (compact host store)".into());
        }
        if !self.groups.is_empty() && (!solver.locks.is_empty() || solver.rnr_active().is_some()) {
            return Err(
                "this tree only fits the GPU a part at a time, which cannot take node locks or trust the read"
                    .into(),
            );
        }
        let offsets = solver.spot.tree.nodes.len() as u64 * 16;
        self.check_update_budget(solver, "locks", offsets + lock_payload_bytes(solver), true)?;
        // Drain in-flight kernels before the assignments below drop (free) the
        // old device buffers. The server's mutex ordering already prevents an
        // overlap, but the safety of a device free shouldn't depend on it.
        self.stream.synchronize().map_err(e)?;
        let (lock_off, lock_off_free, lock_sigma) = build_lock_tables(solver);
        self.d_lock_off = self.stream.clone_htod(&lock_off).map_err(e)?;
        self.d_lock_off_free = self.stream.clone_htod(&lock_off_free).map_err(e)?;
        self.d_lock_sigma = self.stream.clone_htod(&lock_sigma).map_err(e)?;
        // Sync any host-cleared regrets BEFORE `sync_free()` so a profile
        // switch onto `p` cannot copy stale pre-clear regrets into `d_free`.
        for p in 0..2 {
            if solver.regret_epoch[p] != self.regret_epoch[p] {
                self.stream
                    .memset_zeros(&mut self.d_regrets[p])
                    .map_err(e)?;
                self.regret_epoch[p] = solver.regret_epoch[p];
            }
        }
        // the dial can change with the locks or on its own (set_trust)
        self.rnr = solver.rnr_active();
        self.sync_free()?;
        if solver.average_epoch != self.average_epoch {
            // `Solver::restart` (a new trust level, locks that changed): the
            // same restart here. One this solve missed is followed by a later
            // one: then no average is kept, which is right after any restart.
            let missed = solver.average_epoch != self.average_epoch.wrapping_add(1);
            let keep = if missed { 0.0 } else { solver.kept.averages };
            let count = self.d_action_nodes.len() as i32;
            for p in 0..2 {
                if let Some(small) = &self.small {
                    self.small_restart_strat(small, p, keep)?;
                    continue;
                }
                let (pi, nh) = (p as i32, self.nh[p]);
                unsafe {
                    self.stream
                        .launch_builder(&self.f_restart_strat)
                        .arg(&self.d_action_nodes)
                        .arg(&count)
                        .arg(&pi)
                        .arg(&self.d_node_player)
                        .arg(&self.d_node_na)
                        .arg(&self.d_node_data_off)
                        .arg(&self.d_lock_off)
                        .arg(&mut self.d_strat[p])
                        .arg(&nh)
                        .arg(&keep)
                        .launch(Self::cfg((count.max(1) as u32).min(65_535), 0))
                        .map_err(e)?;
                }
            }
            if let Some(f) = self.d_free.as_mut() {
                self.stream.memset_zeros(&mut f.strat).map_err(e)?;
            }
            self.iteration = solver.iteration;
            self.regrets_ahead = solver.regrets_ahead;
            self.average_epoch = solver.average_epoch;
        }
        match self.rnr {
            Some(r) => self.ensure_reach_read(r.villain)?,
            None => self.d_reach_read = None,
        }
        // captured graphs hold pointers to the old lock buffers
        self.graphs = None;
        self.eval_graphs = [None, None];
        self.eval_warmed = [false; 2];
        Ok(())
    }
}

impl Drop for GpuSolver {
    fn drop(&mut self) {
        // Host paging's copies run on their own streams, and the device
        // arenas' frees are not ordered against them (event tracking is
        // off): wait for every queued copy before a window or a pinned
        // image is released — also after a sweep that stopped on an error.
        if let Some(pg) = &self.pager {
            let _ = pg.drain();
        }
        let _ = self.stream.synchronize();
    }
}

#[cfg(feature = "gpu")]
pub mod programs;

#[cfg(all(feature = "gpu", windows))]
const NVRTC_MISSING_ERR: &str = concat!(
    "CUDA NVRTC library (nvrtc64_120_0.dll) not found; ",
    "install nvidia-cuda-nvrtc-cu12 into .cuda-nvrtc",
);
#[cfg(all(feature = "gpu", not(windows)))]
const NVRTC_MISSING_ERR: &str = concat!(
    "CUDA NVRTC library (libnvrtc.so.12) not found; ",
    "install nvidia-cuda-nvrtc-cu12 into ~/.local/cuda-nvrtc",
);

/// Whether the CUDA NVRTC runtime compiler library can be loaded.
/// Caches `true` once found; `false` is re-checked on later calls.
#[cfg(feature = "gpu")]
pub fn nvrtc_available() -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    static AVAILABLE: AtomicBool = AtomicBool::new(false);
    if AVAILABLE.load(Ordering::Relaxed) {
        return true;
    }
    // SAFETY: probes whether `libnvrtc` / `nvrtc64_*.dll` can be dynamically loaded.
    if unsafe { cudarc::nvrtc::sys::is_culib_present() } {
        AVAILABLE.store(true, Ordering::Relaxed);
        return true;
    }
    false
}

/// What every use of the card starts with: cudarc panics when it has to load a
/// library that is not there. `Err` says in the app's words what is missing.
/// (For an AMD card `hip/` says that itself.)
pub fn ensure_cuda() -> Result<(), String> {
    #[cfg(feature = "gpu")]
    if !crate::device::is_amd() {
        if !cuda_driver_available() {
            return Err("no NVIDIA GPU found".into());
        }
        if !programs::available() && !nvrtc_available() {
            return Err(programs::missing().into());
        }
    }
    Ok(())
}

/// What the user of an installed GTOpen can do when its card programs are
/// missing or damaged. (A copy built from the source needs NVRTC instead.)
pub const INSTALL_AGAIN: &str = "GTOpen's files for this NVIDIA card are missing or damaged: \
     installing GTOpen again repairs them (cards older than the GTX 750 cannot be used)";

/// The card cannot be used only because nothing makes its programs: NVIDIA's
/// driver is there. What the app then tells the user to do.
pub fn only_nvrtc_missing() -> bool {
    #[cfg(feature = "gpu")]
    return !programs::available() && !nvrtc_available() && cuda_driver_available();
    #[cfg(not(feature = "gpu"))]
    false
}

#[cfg(feature = "gpu")]
fn cuda_driver_available() -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    static AVAILABLE: AtomicBool = AtomicBool::new(false);
    if AVAILABLE.load(Ordering::Relaxed) {
        return true;
    }
    // SAFETY: probes whether `nvcuda.dll` / `libcuda.so` can be dynamically loaded.
    if unsafe { cudarc::driver::sys::is_culib_present() } {
        AVAILABLE.store(true, Ordering::Relaxed);
        return true;
    }
    false
}

/// Shared CUDA context and compiled postflop module, kept for the life of
/// the process once they exist, so repeated report/sweep solves skip
/// PTX->SASS module loading. A failure is not kept: the card can be full
/// (another program holds it) or away for a moment, and the next solve must
/// be free to try again, as it was when every solve made its own context.
fn shared_context_and_module() -> Result<(Arc<CudaContext>, Arc<CudaModule>), String> {
    type Shared = (Arc<CudaContext>, Arc<CudaModule>);
    // an AMD card shows first that it computes what the CPU does
    #[cfg(feature = "rocm")]
    crate::hip::check::passed(crate::hip::check::Kernels::Normal)?;
    static SHARED: std::sync::Mutex<Option<Shared>> = std::sync::Mutex::new(None);
    let mut slot = SHARED.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(shared) = slot.as_ref() {
        return Ok(shared.clone());
    }
    ensure_cuda()?;
    let ctx = CudaContext::new(0).map_err(e)?;
    // Everything in a GpuSolver runs on one stream (host paging's copy
    // streams order themselves against it with their own events, paging.rs),
    // so cudarc's cross-stream event tracking is unnecessary — and the
    // events it records would invalidate CUDA graph capture.
    unsafe { ctx.disable_event_tracking() };
    // Compile the PTX for the device we actually found: hardcoded
    // compute_86 refuses to load on an A100 (8.0) and makes newer cards
    // JIT from stale PTX. (&'static is what cudarc's CompileOptions
    // wants; one tiny leak per process is fine.)
    static PTX: std::sync::OnceLock<Result<crate::device::nvrtc::Ptx, String>> =
        std::sync::OnceLock::new();
    let ptx = PTX
        .get_or_init(|| {
            let (cc_maj, cc_min) = ctx.compute_capability().map_err(e)?;
            let arch: &'static str =
                Box::leak(format!("compute_{cc_maj}{cc_min}").into_boxed_str());
            crate::device::nvrtc::compile_ptx_with_opts(
                include_str!("kernels.cu"),
                crate::device::nvrtc::CompileOptions {
                    arch: Some(arch),
                    ..Default::default()
                },
            )
            .map_err(e)
        })
        .clone()?;
    let module = ctx.load_module(ptx).map_err(e)?;
    let shared = (ctx, module);
    *slot = Some(shared.clone());
    Ok(shared)
}

/// Cap pooled host staging memory at 256 MB (64M floats) so ordinary report
/// and sweep boards reuse pinned memory without holding an occasional huge
/// tree's staging buffer pinned indefinitely.
const STAGING_POOL_MAX_FLOATS: usize = 64 * 1024 * 1024;
static STAGING_POOL: std::sync::Mutex<Option<PinnedBuf>> = std::sync::Mutex::new(None);
/// Batches that keep the staging buffer whatever its size ([`KeepStaging`]).
static STAGING_KEEPERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// While one of these lives, the pinned staging buffer goes from solve to
/// solve whatever its size: a report's flops need several hundred MB each,
/// and pinning and freeing that much takes the card's time on every flop.
/// The last one dropped gives back a buffer over the usual cap.
pub struct KeepStaging(());

impl KeepStaging {
    #[allow(clippy::new_without_default)] // it does something: not a value to default to
    pub fn new() -> KeepStaging {
        STAGING_KEEPERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        KeepStaging(())
    }
}

impl Drop for KeepStaging {
    fn drop(&mut self) {
        if STAGING_KEEPERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) > 1 {
            return;
        }
        let big = STAGING_POOL
            .lock()
            .ok()
            .and_then(|mut slot| slot.take_if(|b| b.len > STAGING_POOL_MAX_FLOATS));
        // its `pooled` is false: this frees it
        drop(big);
    }
}

/// Whether a staging buffer of `len` floats goes back to the pool.
fn staging_pooled(len: usize) -> bool {
    len <= STAGING_POOL_MAX_FLOATS || STAGING_KEEPERS.load(std::sync::atomic::Ordering::SeqCst) > 0
}

/// Cached (not write-combined) page-locked host memory: fast DMA in both
/// directions and normal-speed CPU reads for the encode step.
pub(crate) struct PinnedBuf {
    ctx: Arc<CudaContext>,
    ptr: *mut f32,
    len: usize,
    pooled: bool,
}

unsafe impl Send for PinnedBuf {}
unsafe impl Sync for PinnedBuf {}

impl PinnedBuf {
    pub(crate) fn new(ctx: &Arc<CudaContext>, len: usize) -> Result<PinnedBuf, String> {
        Self::alloc(ctx, len, false)
    }

    /// Acquire a pooled staging buffer of at least `min_len` floats, reusing
    /// the last returned buffer to avoid repeated Windows WDDM page-locking
    /// (`cuMemHostAlloc`/`cuMemFreeHost`) across report and sweep solves.
    pub(crate) fn acquire(ctx: &Arc<CudaContext>, min_len: usize) -> Result<PinnedBuf, String> {
        ctx.bind_to_thread().map_err(e)?;
        let need = min_len.max(1);
        let pooled = staging_pooled(need);
        if pooled {
            let cached = STAGING_POOL.lock().ok().and_then(|mut slot| slot.take());
            if let Some(mut buf) = cached {
                if buf.len >= need {
                    buf.pooled = true;
                    return Ok(buf);
                }
                // Too small: release before allocating the larger replacement.
                buf.pooled = false;
                drop(buf);
            }
        }
        Self::alloc(ctx, need, pooled)
    }

    fn alloc(ctx: &Arc<CudaContext>, len: usize, pooled: bool) -> Result<PinnedBuf, String> {
        ctx.bind_to_thread().map_err(e)?;
        let alloc_len = len.max(1);
        let ptr =
            unsafe { crate::device::driver::result::malloc_host(alloc_len * 4, 0) }.map_err(e)?;
        Ok(PinnedBuf {
            ctx: ctx.clone(),
            ptr: ptr as *mut f32,
            len: alloc_len,
            pooled,
        })
    }

    pub(crate) fn as_slice(&self) -> &[f32] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
    pub(crate) fn as_mut_slice(&mut self) -> &mut [f32] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
    /// Pointer to `len` floats at `start` for the copy engine to write,
    /// taken from the allocation this buffer owns (no slice of it is
    /// formed). Bounds-checked. The caller keeps host reads of the range
    /// until the copy is known complete.
    pub(crate) fn write_ptr(&self, start: usize, len: usize) -> *mut f32 {
        self.range_ptr(start, len)
    }
    /// Pointer to `len` floats at `start` for the copy engine to read
    /// (bounds-checked, no slice formed): other ranges of the buffer may be
    /// written by a copy at the same time.
    pub(crate) fn read_ptr(&self, start: usize, len: usize) -> *const f32 {
        self.range_ptr(start, len)
    }
    fn range_ptr(&self, start: usize, len: usize) -> *mut f32 {
        assert!(
            start.checked_add(len).is_some_and(|end| end <= self.len),
            "pinned range {start}+{len} outside {}",
            self.len
        );
        // SAFETY: in bounds of the allocation (checked above)
        unsafe { self.ptr.add(start) }
    }
}

impl Drop for PinnedBuf {
    fn drop(&mut self) {
        if self.ptr.is_null() {
            return;
        }
        if self.pooled && staging_pooled(self.len) {
            if let Ok(mut slot) = STAGING_POOL.lock() {
                let keep = slot.as_ref().is_none_or(|b| self.len >= b.len);
                if keep {
                    if let Some(mut old) = slot.replace(PinnedBuf {
                        ctx: self.ctx.clone(),
                        ptr: self.ptr,
                        len: self.len,
                        pooled: false,
                    }) {
                        old.pooled = false;
                        drop(old);
                    }
                    self.ptr = std::ptr::null_mut();
                    return;
                }
            }
        }
        let _ = self.ctx.bind_to_thread();
        unsafe {
            crate::device::driver::result::free_host(self.ptr as _).ok();
        }
    }
}

/// Rough VRAM requirement for solving this spot on the GPU (staging buffers,
/// f32 arenas, river tables and slack). The formula lives on `Spot` so the
/// server can show the estimate without the `gpu` feature.
pub fn estimate_vram(spot: &crate::game::Spot) -> u64 {
    spot.vram_estimate_bytes()
}

/// The budget to plan a solve with before `budget`: what other programs leave
/// of the card now, if that is less.
///
/// Windows gives a program what it asks for even when others use the card, and
/// moves what does not fit to the computer's own memory. A solve is much slower
/// then: a two-player flop took 373 ms a round instead of 49 when a program held
/// 13 of 17 GB, and a big flop of three players 2.7 s instead of 0.9 in less
/// memory. What does not fit into the rest is still solved with `budget`, since
/// Windows takes memory back from programs nobody looks at.
pub(crate) fn left_by_others(budget: u64) -> Option<u64> {
    let left = crate::device::left_now()?.saturating_sub(HEADROOM);
    (left < budget).then_some(left)
}

/// What other programs hold of the card now (MB), where [`vram_info_mb`] calls
/// that free: a solve that wants to fit beside them takes it off itself.
pub fn others_mb() -> Option<f64> {
    crate::device::others_now().map(|bytes| bytes as f64 / 1e6)
}

/// (free, total) device VRAM in MB for GPU 0, or None if it can't be queried
/// (no device / driver / NVRTC). Caches the primary-context handle once
/// acquired (transient init errors are not cached); always reads live free memory.
pub fn vram_info_mb() -> Option<(u64, u64)> {
    ensure_cuda().ok()?;
    #[cfg(feature = "rocm")]
    if crate::hip::check::hopeless() {
        return None;
    }
    static MEM_CTX: std::sync::Mutex<Option<Arc<CudaContext>>> = std::sync::Mutex::new(None);
    let ctx = {
        let mut slot = MEM_CTX.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(ctx) = slot.as_ref() {
            ctx.clone()
        } else {
            // Without a CUDA runtime on the machine cudarc panics while loading it;
            // that is "no device" here, not a crash of the caller.
            let ctx = std::panic::catch_unwind(|| CudaContext::new(0).ok())
                .ok()
                .flatten()?;
            *slot = Some(ctx.clone());
            ctx
        }
    };
    let (free, total) = crate::device::memory(&ctx)?;
    Some((free / 1_000_000, total / 1_000_000))
}

/// Copy engines of GPU 0 (`CU_DEVICE_ATTRIBUTE_ASYNC_ENGINE_COUNT`): 2 or
/// more lets host paging upload and download at the same time; None if it
/// can't be queried.
pub fn copy_engines() -> Option<i32> {
    #[cfg(feature = "gpu")]
    if !crate::device::is_amd() {
        use cudarc::driver::{sys::CUdevice_attribute, CudaContext};
        if !cuda_driver_available() {
            return None;
        }
        return CudaContext::new(0)
            .ok()?
            .attribute(CUdevice_attribute::CU_DEVICE_ATTRIBUTE_ASYNC_ENGINE_COUNT)
            .ok();
    }
    None
}

/// Per-node offsets (-1 = unlocked) for every lock and for the free
/// villain's view (profile locks removed; see rnr.rs), plus the
/// concatenated locked sigmas they index.
fn build_lock_tables(solver: &Solver) -> (Vec<i64>, Vec<i64>, Vec<f32>) {
    let (off, sigma) = build_lock_table(solver);
    let mut off_free = off.clone();
    for &node_idx in solver.locks.keys() {
        if solver.is_read_lock(node_idx) {
            off_free[node_idx as usize] = -1;
        }
    }
    // a running fit at a profile node can't exist (a lock replaces it)
    (off, off_free, sigma)
}

/// Per-node offset (-1 = unlocked) plus concatenated locked sigmas.
fn build_lock_table(solver: &Solver) -> (Vec<i64>, Vec<f32>) {
    let n = solver.spot.tree.nodes.len();
    let mut off = vec![-1i64; n];
    let mut sigma = Vec::new();
    for (&node_idx, lock) in &solver.locks {
        off[node_idx as usize] = sigma.len() as i64;
        sigma.extend_from_slice(lock);
    }
    // running fits: -2 = learning, but fixed to its average for the best
    // responder (see up_action_eval)
    for (node_idx, _) in solver.fit_entries() {
        if off[node_idx as usize] == -1 {
            off[node_idx as usize] = -2;
        }
    }
    if sigma.is_empty() {
        sigma.push(0.0); // avoid zero-length device buffer
    }
    (off, sigma)
}

/// Write an f32 arena image into a CPU store (encoding if compressed).
fn write_arena(solver: &Solver, store: &Store, p: usize, data: &[f32]) {
    match store {
        Store::F32(b) => unsafe { b.slice(0, data.len()) }.copy_from_slice(data),
        _ => {
            let nh = solver.spot.hands[p].len();
            // Every node owns disjoint entries and its own scale factor.
            solver
                .spot
                .tree
                .nodes
                .par_iter()
                .enumerate()
                .for_each(|(idx, node)| {
                    if node.has_data() && node.player as usize == p {
                        let cnt = node.num_children as usize * nh;
                        let off = node.data_offset as usize;
                        unsafe {
                            store.write_f32(
                                idx as u32,
                                node.data_offset,
                                cnt,
                                &data[off..off + cnt],
                            );
                        }
                    }
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_sizes, LockMode, PathStep, Spot, SpotConfig, StreetSizing, TreeConfig};

    fn reach_reuse_solver(
        storage: crate::store::Storage,
        algo: Algorithm,
        compact: bool,
        menu: &str,
    ) -> Solver {
        let sizing = || StreetSizing {
            bet: parse_sizes(menu).unwrap(),
            raise: vec![],
            donk: vec![],
        };
        let mut s = Solver::with_storage(
            Arc::new(
                Spot::new(SpotConfig {
                    board: "KsQs2dJd".into(),
                    range_oop: "AA,KK,QQ,JJ,AKs,AQs,AKo".into(),
                    range_ip: "AA,QQ,TT,77,AQs,KQs,AQo".into(),
                    tree: TreeConfig {
                        starting_pot: 10.0,
                        effective_stack: 20.0,
                        rake_pct: 0.05,
                        rake_cap: 1.0,
                        allin_threshold: 1.0,
                        oop: [sizing(), sizing(), sizing()],
                        ip: [sizing(), sizing(), sizing()],
                        ..Default::default()
                    },
                })
                .unwrap(),
            ),
            storage,
        );
        s.algo = algo;
        s.use_isomorphism = compact;
        s
    }

    fn reach_reuse_gpu(s: &Solver, compact: bool) -> GpuSolver {
        let plan = GpuPlan::build(&s.spot, s.use_isomorphism);
        let budget = if compact {
            plan.staging_bytes()
                + (plan.arena_elements[0] + plan.arena_elements[1]) as u64 * 8
                + 512 * 1024 * 1024
        } else {
            u64::MAX
        };
        let gpu = GpuSolver::new_with_budget(s, budget).expect("test requires CUDA");
        for p in 0..2 {
            if compact {
                assert!(
                    gpu.d_regrets[p].len() < s.spot.tree.data_size[p] as usize,
                    "fixture must actually exercise compact action arenas"
                );
            } else {
                assert_eq!(gpu.d_regrets[p].len(), s.spot.tree.data_size[p] as usize);
            }
        }
        gpu
    }

    fn device_bits(gpu: &GpuSolver, data: &CudaSlice<f32>) -> Vec<u32> {
        gpu.stream
            .clone_dtoh(data)
            .unwrap()
            .into_iter()
            .map(f32::to_bits)
            .collect()
    }

    fn assert_device_bits(a: &[u32], b: &[u32], label: &str) {
        assert_eq!(a.len(), b.len(), "{label}: length");
        if let Some(i) = a.iter().zip(b).position(|(a, b)| a != b) {
            panic!(
                "{label}: first mismatch at {i}: {:08x} != {:08x}",
                a[i], b[i]
            );
        }
    }

    fn assert_reach_reuse_state(candidate: &GpuSolver, reference: &GpuSolver, stage: &str) {
        assert_eq!(candidate.iteration, reference.iteration, "{stage}");
        for p in 0..2 {
            for (name, a, b) in [
                ("regrets", &candidate.d_regrets[p], &reference.d_regrets[p]),
                ("strategy", &candidate.d_strat[p], &reference.d_strat[p]),
                ("reach", &candidate.d_reach[p], &reference.d_reach[p]),
            ] {
                assert_device_bits(
                    &device_bits(candidate, a),
                    &device_bits(reference, b),
                    &format!("{stage}/{name}/{p}"),
                );
            }
        }
        // CFV storage is reused scratch; no comparison of inactive/unwritten slots.
    }

    fn legacy_iteration(gpu: &mut GpuSolver) {
        gpu.iteration += 1;
        let d = Discounts::for_solve(gpu.algo, gpu.board_cards, gpu.iteration);
        gpu.stream
            .memcpy_htod(&[d.pos, d.neg, d.strat], &mut gpu.d_disc)
            .unwrap();
        gpu.sweep(0, None).unwrap();
        gpu.sweep(1, None).unwrap();
    }

    // Test-only copy of the original full-down dispatch. This deliberately
    // does not call paired_sweep or share its hand-count override.
    fn legacy_down(gpu: &mut GpuSolver) {
        let [reach0, reach1] = &mut gpu.d_reach;
        let nh0 = gpu.nh[0];
        let nh1 = gpu.nh[1];
        unsafe {
            gpu.stream
                .launch_builder(&gpu.f_copy_root)
                .arg(&gpu.d_weights[0])
                .arg(&gpu.d_weights[1])
                .arg(&mut *reach0)
                .arg(&mut *reach1)
                .arg(&nh0)
                .arg(&nh1)
                .launch(GpuSolver::cfg(4, 0))
                .unwrap();
        }
        for l in 0..gpu.num_levels {
            let sp = gpu.sweeps[0].levels[l].action;
            if sp.count > 0 {
                let start = sp.start as i32;
                let count = sp.count as i32;
                unsafe {
                    gpu.stream
                        .launch_builder(&gpu.f_down_action)
                        .arg(&gpu.d_action_nodes)
                        .arg(&start)
                        .arg(&count)
                        .arg(&gpu.d_node_player)
                        .arg(&gpu.d_node_na)
                        .arg(&gpu.d_node_data_off)
                        .arg(&gpu.d_node_children_start)
                        .arg(&gpu.d_children)
                        .arg(&gpu.d_rsrc[0])
                        .arg(&gpu.d_rsrc[1])
                        .arg(&gpu.d_regrets[0])
                        .arg(&gpu.d_regrets[1])
                        .arg(&gpu.d_lock_off)
                        .arg(&gpu.d_lock_sigma)
                        .arg(&mut *reach0)
                        .arg(&mut *reach1)
                        .arg(&nh0)
                        .arg(&nh1)
                        .launch(GpuSolver::cfg(sp.count, 0))
                        .unwrap();
                }
            }
            let sp = gpu.sweeps[0].levels[l].edge;
            if sp.count > 0 {
                let start = sp.start as i32;
                let count = sp.count as i32;
                unsafe {
                    gpu.stream
                        .launch_builder(&gpu.f_down_chance)
                        .arg(&gpu.d_chance_parents)
                        .arg(&gpu.d_chance_children)
                        .arg(&gpu.d_chance_cards)
                        .arg(&start)
                        .arg(&count)
                        .arg(&gpu.d_rsrc[0])
                        .arg(&gpu.d_rsrc[1])
                        .arg(&gpu.d_hand_mask[0])
                        .arg(&gpu.d_hand_mask[1])
                        .arg(&mut *reach0)
                        .arg(&mut *reach1)
                        .arg(&nh0)
                        .arg(&nh1)
                        .launch(GpuSolver::cfg(sp.count, 0))
                        .unwrap();
                }
            }
        }
    }

    #[test]
    fn paired_reach_reuse_matches_full_sweeps_across_lifecycle() {
        use crate::store::Storage;
        let mut arities = std::collections::BTreeSet::new();
        for (ai, algo) in [Algorithm::Dcfr, Algorithm::CfrPlus]
            .into_iter()
            .enumerate()
        {
            for (si, storage) in [Storage::F32, Storage::Compressed].into_iter().enumerate() {
                for compact in [false, true] {
                    let menu = ["50", "25,75", "25,50,75", "20,40,60,80"][ai * 2 + si];
                    let mut s = reach_reuse_solver(storage, algo, compact, menu);
                    arities.extend(
                        s.spot
                            .tree
                            .nodes
                            .iter()
                            .filter(|n| n.kind == crate::tree::KIND_ACTION)
                            .map(|n| n.num_children),
                    );
                    let mut candidate = reach_reuse_gpu(&s, compact);
                    let mut reference = reach_reuse_gpu(&s, compact);
                    let case = format!("{algo:?}/{storage:?}/compact={compact}");
                    for step in 1..=3 {
                        candidate.iterate().unwrap();
                        legacy_iteration(&mut reference);
                        assert_eq!(candidate.graphs.is_some(), step > 1);
                        assert!(reference.graphs.is_none());
                        assert_reach_reuse_state(
                            &candidate,
                            &reference,
                            &format!("{case}/iteration{step}"),
                        );
                    }
                    assert!(device_bits(&candidate, &candidate.d_strat[1])
                        .iter()
                        .any(|&b| b != 0));
                    // Evaluation overwrites reaches with average-strategy values.
                    // The following p0 sweep must refresh both before any reuse.
                    for _ in 0..2 {
                        assert_eq!(
                            candidate.exploitability(&s).unwrap().to_bits(),
                            reference.exploitability(&s).unwrap().to_bits(),
                            "{case}/evaluation"
                        );
                    }
                    assert_reach_reuse_state(&candidate, &reference, &format!("{case}/evaluated"));
                    candidate.iterate().unwrap();
                    legacy_iteration(&mut reference);
                    assert_reach_reuse_state(
                        &candidate,
                        &reference,
                        &format!("{case}/after-evaluation"),
                    );
                    let profile = candidate.iterate_profiled().unwrap();
                    assert_eq!(profile.launches[0], 2);
                    legacy_iteration(&mut reference);
                    assert_reach_reuse_state(&candidate, &reference, &format!("{case}/profiled"));
                    candidate.sync_to_cpu(&mut s).unwrap();
                    // Lock both actors, invalidate the captured pair, then recapture.
                    s.lock_node(&[], LockMode::Freeze, "reach reuse OOP".into())
                        .unwrap();
                    s.lock_node(
                        &[PathStep::Action { index: 0 }],
                        LockMode::Freeze,
                        "reach reuse IP".into(),
                    )
                    .unwrap();
                    candidate.update_locks(&s).unwrap();
                    reference.update_locks(&s).unwrap();
                    assert!(candidate.graphs.is_none());
                    for _ in 0..2 {
                        candidate.iterate().unwrap();
                        legacy_iteration(&mut reference);
                        assert!(candidate.graphs.is_some());
                        assert_reach_reuse_state(&candidate, &reference, &format!("{case}/locked"));
                    }
                    candidate.sync_to_cpu(&mut s).unwrap();
                    assert!(s.iteration > 0);
                    drop(candidate);
                    drop(reference);
                    // Both start from the same warm CPU image (including compressed
                    // re-encoding), with fresh zeroed reaches and no captured graph.
                    let mut resumed = reach_reuse_gpu(&s, compact);
                    let mut resumed_reference = reach_reuse_gpu(&s, compact);
                    for _ in 0..2 {
                        resumed.iterate().unwrap();
                        legacy_iteration(&mut resumed_reference);
                        assert!(resumed.graphs.is_some(), "warm first call must capture");
                        assert_reach_reuse_state(
                            &resumed,
                            &resumed_reference,
                            &format!("{case}/warm"),
                        );
                    }
                }
            }
        }
        for arity in [1, 2, 3, 4, 5] {
            assert!(arities.contains(&arity), "missing action arity {arity}");
        }
    }

    #[test]
    fn paired_reach_reuse_preserves_raw_player1_and_standalone_refresh() {
        for compact in [false, true] {
            let s = reach_reuse_solver(
                crate::store::Storage::F32,
                Algorithm::CfrPlus,
                compact,
                "25,50,75,100",
            );
            let mut gpu = reach_reuse_gpu(&s, compact);
            for _ in 0..3 {
                legacy_iteration(&mut gpu);
            }
            // Independent original down, then p0's full sweep/up, then the old
            // p1 down: all three complete reach1 images must match bit for bit.
            legacy_down(&mut gpu);
            let before_up0 = device_bits(&gpu, &gpu.d_reach[1]);
            gpu.sweep(0, None).unwrap();
            let after_up0 = device_bits(&gpu, &gpu.d_reach[1]);
            assert_device_bits(&before_up0, &after_up0, "p0 up preserves reach1");
            legacy_down(&mut gpu);
            assert_device_bits(
                &after_up0,
                &device_bits(&gpu, &gpu.d_reach[1]),
                "legacy p1 down repeats reach1 exactly",
            );

            // Simulate externally changed roots/workspace contents without a p0
            // predecessor. Arbitrary weights need not respect suit isomorphism:
            // this checks dispatch refresh, not an isomorphic game solution.
            for p in 0..2 {
                let weights: Vec<f32> = (0..gpu.nh[p] as usize)
                    .map(|i| {
                        if i % 7 == 0 {
                            -0.0
                        } else {
                            (i % 11 + 1) as f32 / 16.0
                        }
                    })
                    .collect();
                gpu.stream
                    .memcpy_htod(&weights, &mut gpu.d_weights[p])
                    .unwrap();
            }
            let poison = f32::from_bits(0x7fc1_2345);
            let poison_reaches = |gpu: &mut GpuSolver| {
                for p in 0..2 {
                    let values = vec![poison; gpu.d_reach[p].len()];
                    gpu.stream
                        .memcpy_htod(&values, &mut gpu.d_reach[p])
                        .unwrap();
                }
            };
            poison_reaches(&mut gpu);
            legacy_down(&mut gpu);
            let expected = [
                device_bits(&gpu, &gpu.d_reach[0]),
                device_bits(&gpu, &gpu.d_reach[1]),
            ];
            for p in 0..2 {
                assert!(expected[p].iter().any(|&b| b != poison.to_bits()));
            }
            poison_reaches(&mut gpu);
            // Same generic entrypoint used by continuation, including isolated p1.
            gpu.sweep(1, None).unwrap();
            for p in 0..2 {
                assert_device_bits(
                    &expected[p],
                    &device_bits(&gpu, &gpu.d_reach[p]),
                    &format!("standalone p1 refreshes player{p}"),
                );
            }
        }
    }

    fn arenas(s: &Solver) -> Vec<Vec<f32>> {
        s.regrets
            .iter()
            .chain(&s.strat)
            .map(|arena| match arena {
                Store::F32(data) => data.as_slice().to_vec(),
                _ => unreachable!(),
            })
            .collect()
    }

    fn assert_shared_evaluation(gpu: &mut GpuSolver, s: &mut Solver) {
        gpu.sync_to_cpu(s).unwrap();
        let before = arenas(s);
        let iteration = s.iteration;
        let denom = s.pair_weight_sum();
        let mut br = [0.0; 2];
        let mut avg = [0.0; 2];
        for p in 0..2 {
            let dot = |v: Vec<f32>| -> f64 {
                s.spot.weights[p]
                    .iter()
                    .zip(v)
                    .map(|(&w, v)| w as f64 * v as f64)
                    .sum::<f64>()
                    / denom
            };
            // Independent full traversals, with no reach or terminal reuse.
            gpu.eval_down().unwrap();
            br[p] = dot(gpu.eval_root_cfv(p, 0, true).unwrap());
            gpu.eval_down().unwrap();
            avg[p] = dot(gpu.eval_root_cfv(p, 1, true).unwrap());
        }
        let expected = if s.spot.tree.config.general_sum() {
            ((br[0] - avg[0]) + (br[1] - avg[1])) / 2.0
        } else {
            (br[0] + br[1]) / 2.0
        };
        for _ in 0..2 {
            let actual = gpu.exploitability(s).unwrap();
            // Fixed-order fold reductions make independent evaluations
            // reproducible, including when terminal values are reused.
            assert_eq!(
                actual.to_bits(),
                expected.to_bits(),
                "{actual} vs {expected}"
            );
        }
        gpu.sync_to_cpu(s).unwrap();
        assert_eq!(iteration, s.iteration);
        assert_eq!(
            before,
            arenas(s),
            "evaluation must not change learning state"
        );
    }

    #[test]
    fn shared_evaluation_matches_independent_sweeps() {
        for (board, iso) in [("KsQs2d", true), ("Qs7h2dKh", false), ("AsKsQsJsTs", true)] {
            for rake in [0.0, 0.05] {
                let sizing = || StreetSizing {
                    bet: parse_sizes("50").unwrap(),
                    raise: vec![],
                    donk: vec![],
                };
                let mut s = Solver::new(Arc::new(
                    Spot::new(SpotConfig {
                        board: board.into(),
                        range_oop: "AA,KK,QQ,JJ,TT,99,AKs,AQs,JTs,87s,AKo".into(),
                        range_ip: "AA,QQ,TT,77,55,AQs,KQs,QJs,98s,AQo".into(),
                        tree: TreeConfig {
                            starting_pot: 10.0,
                            effective_stack: 20.0,
                            rake_pct: rake,
                            rake_cap: 1.0,
                            oop: [sizing(), sizing(), sizing()],
                            ip: [sizing(), sizing(), sizing()],
                            ..Default::default()
                        },
                    })
                    .unwrap(),
                ));
                s.use_isomorphism = iso;
                let plan = GpuPlan::build(&s.spot, s.use_isomorphism);
                let budget = plan.staging_bytes()
                    + (plan.arena_elements[0] + plan.arena_elements[1]) as u64 * 8
                    + 512 * 1024 * 1024;
                assert!(GpuSolver::new_with_budget(&s, budget - 1).is_err());
                if plan.cfv_blocks < plan.num_nodes {
                    assert!(
                        budget < s.spot.vram_estimate_bytes(),
                        "compact plan should admit trees the conservative estimate rejected"
                    );
                }
                let mut gpu = GpuSolver::new_with_budget(&s, budget).expect("test requires CUDA");
                for _ in 0..40 {
                    gpu.iterate().unwrap();
                }
                let mut repeat = GpuSolver::new(&s).unwrap();
                for _ in 0..40 {
                    repeat.iterate().unwrap();
                }
                repeat.sync_to_cpu(&mut s).unwrap();
                let repeated_arenas = arenas(&s);
                drop(repeat);
                assert_shared_evaluation(&mut gpu, &mut s);
                assert_eq!(arenas(&s), repeated_arenas, "learning must be reproducible");
                s.lock_node(
                    &[PathStep::Action { index: 0 }],
                    LockMode::Freeze,
                    "test lock".into(),
                )
                .unwrap();
                gpu.update_locks(&s).unwrap();
                for _ in 0..20 {
                    gpu.iterate().unwrap();
                }
                assert_shared_evaluation(&mut gpu, &mut s);
            }
        }
    }

    #[test]
    fn tight_f32_budget_preserves_warm_and_queried_inactive_state() {
        for warm in [false, true] {
            let sizing = || StreetSizing {
                bet: parse_sizes("50").unwrap(),
                raise: vec![],
                donk: vec![],
            };
            let mut s = Solver::new(Arc::new(
                Spot::new(SpotConfig {
                    board: "KsQs2dJd".into(),
                    range_oop: "AA,KK,QQ,JJ,AKs,AQs,AKo".into(),
                    range_ip: "AA,QQ,TT,77,AQs,KQs,AQo".into(),
                    tree: TreeConfig {
                        starting_pot: 10.0,
                        effective_stack: 20.0,
                        oop: [sizing(), sizing(), sizing()],
                        ip: [sizing(), sizing(), sizing()],
                        ..Default::default()
                    },
                })
                .unwrap(),
            ));
            s.use_isomorphism = false;
            if warm {
                for _ in 0..4 {
                    s.iterate();
                }
            }
            s.use_isomorphism = true;
            let plan = GpuPlan::build(&s.spot, true);
            for (i, node) in s.spot.tree.nodes.iter().enumerate() {
                if node.has_data() && plan.node_data_off[i] == u64::MAX {
                    if let Store::F32(b) = &s.regrets[node.player as usize] {
                        unsafe {
                            b.write_at(node.data_offset as usize, -0.0);
                        }
                    }
                }
            }
            let budget = plan.staging_bytes()
                + (plan.arena_elements[0] + plan.arena_elements[1]) as u64 * 8
                + 512 * 1024 * 1024;
            let mut compact = GpuSolver::new_with_budget(&s, budget).unwrap();
            let mut full = GpuSolver::new(&s).unwrap();
            assert!(compact.d_regrets[0].len() < full.d_regrets[0].len());
            for _ in 0..20 {
                compact.iterate().unwrap();
                full.iterate().unwrap();
            }
            full.sync_to_cpu(&mut s).unwrap();
            let expected = arenas(&s);
            s.ensure_symmetric();
            compact.sync_to_cpu(&mut s).unwrap();
            assert_eq!(arenas(&s), expected);
            assert_eq!(
                compact.exploitability(&s).unwrap().to_bits(),
                full.exploitability(&s).unwrap().to_bits()
            );
        }
    }

    fn scratch_solver(board: &str, rake: f64) -> Solver {
        let sizing = || StreetSizing {
            bet: parse_sizes("50").unwrap(),
            raise: parse_sizes("2.5x").unwrap(),
            donk: vec![],
        };
        Solver::new(Arc::new(
            Spot::new(SpotConfig {
                board: board.into(),
                range_oop: "AA,KK,QQ,JJ,TT,99,AKs,AQs,JTs,87s,AKo".into(),
                range_ip: "AA,QQ,TT,77,55,AQs,KQs,QJs,98s,AQo".into(),
                tree: TreeConfig {
                    starting_pot: 10.0,
                    effective_stack: 40.0,
                    rake_pct: rake,
                    rake_cap: 1.0,
                    oop: [sizing(), sizing(), sizing()],
                    ip: [sizing(), sizing(), sizing()],
                    ..Default::default()
                },
            })
            .unwrap(),
        ))
    }

    fn assert_same_exploitability(
        a: &mut GpuSolver,
        b: &mut GpuSolver,
        s: &Solver,
        iterations: u32,
        label: &str,
    ) {
        for i in 1..=iterations {
            a.iterate().unwrap();
            b.iterate().unwrap();
            if i % 10 == 0 {
                assert_eq!(
                    a.exploitability(s).unwrap().to_bits(),
                    b.exploitability(s).unwrap().to_bits(),
                    "{label}: exploitability at iteration {i}"
                );
            }
        }
    }

    fn resident(budget: Option<u64>) -> HuGpuOptions {
        HuGpuOptions {
            budget_bytes: budget,
            terminal_scratch: None,
            full_arenas: Some(false),
            max_cards_per_group: Some(0),
            ..Default::default()
        }
    }

    /// Uniform target frequencies for the action node at `path` (root or one
    /// action below it).
    fn uniform_at(s: &Solver, path: &[PathStep]) -> Vec<f32> {
        let tree = &s.spot.tree;
        let mut idx = 0usize;
        if let Some(PathStep::Action { index }) = path.first() {
            idx = tree.children[tree.nodes[0].children_start as usize + *index as usize] as usize;
        }
        let na = tree.nodes[idx].num_children as usize;
        vec![1.0 / na as f32; na]
    }

    /// `with_options`' resident budget counts the actual lock and fit
    /// payloads, not only the one-entry placeholders of the plan's table
    /// bytes: the allocated size is the boundary, one byte less is refused
    /// before any allocation.
    #[test]
    fn resident_budget_counts_lock_and_fit_payloads() {
        let after_check = [PathStep::Action { index: 0 }];
        let plain = scratch_solver("KsQs2d", 0.0);
        let base = GpuSolver::with_options(&plain, &resident(None))
            .expect("test requires CUDA")
            .device_bytes()
            .total();
        let mut locked = scratch_solver("KsQs2d", 0.0);
        locked
            .lock_node(&[], LockMode::Freeze, "root".into())
            .unwrap();
        locked
            .lock_node(&after_check, LockMode::Freeze, "after check".into())
            .unwrap();
        let mut fitted = scratch_solver("KsQs2d", 0.0);
        let (t0, t1) = (uniform_at(&fitted, &[]), uniform_at(&fitted, &after_check));
        fitted.add_fit(&[], &t0, "root".into()).unwrap();
        fitted
            .add_fit(&after_check, &t1, "after check".into())
            .unwrap();
        fitted.prepare_fits();
        for (label, s, payload) in [
            ("locks", &locked, lock_payload_bytes(&locked) - 4),
            (
                "fits",
                &fitted,
                fit_payload_bytes(&fitted) - (FIT_STRIDE as u64 + 2) * 4,
            ),
        ] {
            assert!(payload > 0, "{label}");
            let need = GpuSolver::with_options(s, &resident(None))
                .unwrap()
                .device_bytes()
                .total();
            assert_eq!(
                need,
                base + payload,
                "{label}: device bytes = plain + payload beyond the placeholders"
            );
            let exact = GpuSolver::with_options(s, &resident(Some(need))).expect(label);
            assert_eq!(exact.device_bytes().total(), need, "{label}");
            let err = GpuSolver::with_options(s, &resident(Some(need - 1)))
                .err()
                .expect(label);
            assert!(err.contains("spot needs"), "{label}: {err}");
        }
    }

    /// `estimate_resident_bytes` is the exact edge of the budget rule of
    /// `new_with_budget` (no CUDA: the rule runs before the card is touched).
    #[test]
    fn resident_estimate_is_the_least_budget_admitted() {
        for board in ["KsQs2d", "7c7dAh", "KsQs2d9h", "KsQs2d9h3c"] {
            let s = scratch_solver(board, 0.05);
            let need = estimate_resident_bytes(&s.spot, true);
            let o = HuGpuOptions {
                terminal_scratch: Some(false),
                max_cards_per_group: Some(0),
                ..Default::default()
            };
            let plan = GpuPlan::build_with(
                &s.spot,
                true,
                &PlanOptions {
                    terminal_scratch: false,
                    small: None,
                    ..Default::default()
                },
            );
            for f32_store in [true, false] {
                let fits = |budget| {
                    choose_layout(
                        &s.spot, &plan, &o, budget, f32_store, true, None, None, 0, false,
                    )
                    .is_ok()
                };
                assert!(fits(need), "{board}");
                assert!(!fits(need - 1), "{board}");
            }
        }
    }

    /// A few rounds, then a player model for the second player. What its locks
    /// take on the card is returned.
    fn lock_model(s: &mut Solver) -> u64 {
        let folder = crate::query::PostflopStats {
            contextual_betting: None,
            cbet: [60.0, 55.0, 50.0],
            fold_to_bet: [70.0, 70.0, 75.0],
            fold_to_pot: None,
            raise_bet: 0.0,
            donk: 30.0,
            lead: None,
            stab: None,
            bet_size: "min".into(),
            bet_pct: None,
        };
        s.iterate();
        s.iterate();
        s.lock_profile(1, &folder, None).unwrap();
        payload_bytes(s) - PAYLOAD_PLACEHOLDER
    }

    /// Whether `new_auto` finds room for `s` in `budget` once the normal
    /// layout was refused: the checks of `with_options`, without the card.
    fn low_memory_admits(s: &Solver, budget: u64) -> bool {
        let locked = !s.locks.is_empty();
        auto_steps(small_numbers_hold(s), !locked).any(|(small, cards)| {
            let o = HuGpuOptions {
                small,
                ..low_memory_options(Some(budget), cards)
            };
            let options = PlanOptions {
                terminal_scratch: true,
                small: o.small_for(s.spot.tree.root_street),
                clusters: None,
            };
            choose_layout(
                &s.spot,
                &GpuPlan::build_with(&s.spot, s.use_isomorphism, &options),
                &o,
                budget,
                s.storage == crate::store::Storage::F32,
                false,
                s.rnr_active().map(|r| r.villain),
                locked.then_some("node locks"),
                payload_bytes(s) - PAYLOAD_PLACEHOLDER,
                false,
            )
            .is_ok()
        })
    }

    /// `estimate_low_memory_bytes` and `estimate_locked_bytes` are the edge of
    /// what `new_auto` takes, the second one without the locks (no CUDA: the
    /// checks run before the card is touched).
    #[test]
    fn low_memory_estimates_are_the_least_budget_admitted() {
        use crate::store::Storage;
        for (board, storage) in [
            ("KsQs2d", Storage::Compressed),
            ("KsQs2dJd", Storage::Compressed),
            ("KsQs2d", Storage::F32),
        ] {
            let spot = scratch_solver(board, 0.05).spot.clone();
            let mut s = Solver::with_storage(spot.clone(), storage);
            let edge = |s: &Solver, need: u64, what: &str| {
                assert!(low_memory_admits(s, need), "{board} {storage:?} {what}");
                let less = low_memory_admits(s, need - 1);
                assert!(!less, "{board} {storage:?} {what}");
            };
            edge(&s, estimate_low_memory_bytes(&spot, true, storage), "free");
            let need = |read| estimate_locked_bytes(&spot, true, storage, read);
            let locks = lock_model(&mut s);
            edge(&s, need(None) + locks, "a player model");
            s.set_trust(Some(0.5)).unwrap();
            edge(&s, need(Some(1)) + locks, "trust the read");
        }
    }

    /// `estimate_read_bytes`: the normal layout, and the copies `update_locks`
    /// makes of the read player's arenas and reaches.
    #[test]
    fn read_estimate_counts_the_copies_of_the_read_player() {
        use crate::store::Storage;
        let spot = scratch_solver("KsQs2d", 0.0).spot.clone();
        for (storage, full) in [(Storage::F32, true), (Storage::Compressed, false)] {
            let normal = HuGpuOptions {
                terminal_scratch: Some(false),
                full_arenas: Some(full),
                ..Default::default()
            };
            let alone = estimate_hu_bytes(&spot, true, &normal).total() - HEADROOM;
            let options = PlanOptions::default();
            assert!(!options.terminal_scratch);
            let mut plan = GpuPlan::build_with(&spot, true, &options);
            if full {
                plan.use_full_action_arenas(&spot);
            }
            let copies = plan.arena_words(1, 0) + plan.arena_words(1, 1) + plan.reach_words(1);
            let need = estimate_read_bytes(&spot, true, storage, 1);
            assert_eq!(need, alone + copies as u64 * 4, "{storage:?}");
        }
    }

    /// The same on the card: what a normal solve holds after `update_locks`.
    #[test]
    fn read_estimate_matches_allocation() {
        use crate::store::Storage;
        let spot = scratch_solver("KsQs2d", 0.0).spot.clone();
        for storage in [Storage::F32, Storage::Compressed] {
            let mut s = Solver::with_storage(spot.clone(), storage);
            let mut g = GpuSolver::new_with_budget(&s, u64::MAX).expect("test requires CUDA");
            let locks = lock_model(&mut s);
            s.set_trust(Some(0.5)).unwrap();
            g.update_locks(&s).unwrap();
            let held = g.device_bytes().total() - HEADROOM;
            let need = estimate_read_bytes(&spot, true, storage, 1);
            assert_eq!(held, need + locks, "{storage:?}");
        }
    }

    /// The budget stays in force after construction: `update_locks` and
    /// `update_fits` refuse buffers that would not fit (counted on top of the
    /// current ones) before allocating, and the solver keeps working as it
    /// was. The legacy constructors keep the upstream rule (construction only).
    #[test]
    fn budget_enforced_on_lock_and_fit_updates() {
        let mut s = scratch_solver("KsQs2d", 0.0);
        let base = GpuSolver::with_options(&s, &resident(None))
            .expect("test requires CUDA")
            .device_bytes()
            .total();
        let offsets = s.spot.tree.nodes.len() as u64 * 16;
        // room for re-uploading the (empty) lock tables, nothing more
        let mut g = GpuSolver::with_options(&s, &resident(Some(base + offsets + 4))).unwrap();
        g.update_locks(&s).unwrap();
        g.iterate().unwrap();
        s.lock_node(&[], LockMode::Freeze, "root".into()).unwrap();
        let before = g.device_bytes();
        let err = g.update_locks(&s).unwrap_err();
        assert!(
            err.contains("with the new locks") && err.contains("unchanged"),
            "{err}"
        );
        assert_eq!(g.device_bytes(), before);
        g.iterate().unwrap();
        let mut legacy =
            GpuSolver::new_with_budget(&scratch_solver("KsQs2d", 0.0), u64::MAX).unwrap();
        legacy.update_locks(&s).unwrap();

        // fits: room for one fit's buffers on top of the current ones
        let mut f = scratch_solver("KsQs2d", 0.0);
        let one_fit = (FIT_STRIDE as u64 + 2) * 4;
        let mut g = GpuSolver::with_options(&f, &resident(Some(base + one_fit))).unwrap();
        let after_check = [PathStep::Action { index: 0 }];
        let (t0, t1) = (uniform_at(&f, &[]), uniform_at(&f, &after_check));
        f.add_fit(&[], &t0, "root".into()).unwrap();
        f.add_fit(&after_check, &t1, "after check".into()).unwrap();
        let fresh = f.prepare_fits();
        let before = g.device_bytes();
        let err = g.update_fits(&f, &fresh).unwrap_err();
        assert!(
            err.contains("with the new fits") && err.contains("unchanged"),
            "{err}"
        );
        assert_eq!(g.device_bytes(), before);
        g.iterate().unwrap();
    }

    /// A read profile with the trust dial off: `trust_readout` needs the read
    /// villain's reach buffer for the duration of the readout. With one byte
    /// too little budget it is refused before allocation (the solver is
    /// unchanged and keeps iterating); with room for exactly that buffer the
    /// readout succeeds and drops it again. The legacy constructor keeps the
    /// upstream behaviour (no retained budget).
    #[test]
    fn readout_reach_buffer_respects_the_budget() {
        let folder = crate::query::PostflopStats {
            contextual_betting: None,
            cbet: [60.0, 55.0, 50.0],
            fold_to_bet: [70.0, 70.0, 75.0],
            fold_to_pot: None,
            raise_bet: 0.0,
            donk: 30.0,
            lead: None,
            stab: None,
            bet_size: "min".into(),
            bet_pct: None,
        };
        let mut s = scratch_solver("KsQs2d", 0.0);
        for _ in 0..20 {
            s.iterate();
        }
        s.lock_profile(1, &folder, None).unwrap();
        let v = s.readout_trust().unwrap().villain;
        assert!(s.rnr_active().is_none(), "the dial is off");
        let probe = GpuSolver::with_options(&s, &resident(None)).expect("test requires CUDA");
        assert!(probe.d_reach_read.is_none());
        let (base, reach) = (
            probe.device_bytes().total(),
            probe.d_reach[v].num_bytes() as u64,
        );
        drop(probe);

        let mut tight = GpuSolver::with_options(&s, &resident(Some(base + reach - 1))).unwrap();
        tight.iterate().unwrap();
        let before = tight.device_bytes();
        let err = tight.trust_readout(&s).unwrap_err();
        assert!(
            err.contains("reach buffer") && err.contains("unchanged"),
            "{err}"
        );
        assert_eq!(tight.device_bytes(), before);
        assert!(tight.d_reach_read.is_none());
        tight.iterate().unwrap();

        let mut fits = GpuSolver::with_options(&s, &resident(Some(base + reach))).unwrap();
        fits.iterate().unwrap();
        let readout = fits.trust_readout(&s).unwrap();
        assert_eq!(readout.trust, 1.0);
        assert!(
            fits.d_reach_read.is_none(),
            "dropped again with the dial off"
        );
        fits.iterate().unwrap();

        let mut legacy = GpuSolver::new_with_budget(&s, u64::MAX).unwrap();
        legacy.iterate().unwrap();
        legacy.trust_readout(&s).unwrap();
    }

    /// A card that is lost in the middle of a copy: the play of the first
    /// player has arrived, the rest never does. The suits that mirror another
    /// one must not keep the play from before.
    #[test]
    fn a_copy_that_breaks_off_leaves_no_old_suits() {
        let copies: [(&str, fn(&mut GpuSolver, &mut Solver) -> Result<(), String>); 2] = [
            ("everything", GpuSolver::sync_to_cpu),
            ("the strategy", GpuSolver::sync_strategy),
        ];
        for (what, copy) in copies {
            let mut host =
                reach_reuse_solver(crate::store::Storage::F32, Algorithm::Dcfr, true, "50");
            for _ in 0..3 {
                host.iterate();
            }
            host.ensure_symmetric(); // somebody looked at it
            let mut gpu = GpuSolver::new(&host).expect("test requires CUDA");
            assert!(gpu.iso_active);
            for _ in 0..20 {
                gpu.iterate().unwrap();
            }
            let before = host.exploitability();
            // too long for the buffer it is copied through
            let len = gpu.h_staging.as_slice().len() + 1;
            gpu.d_strat[1] = gpu.stream.alloc_zeros::<f32>(len).unwrap();
            let broken = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                copy(&mut gpu, &mut host)
            }));
            assert!(
                !matches!(broken, Ok(Ok(()))),
                "{what}: the copy went through"
            );
            assert_eq!(host.iteration, 3, "{what}");
            host.ensure_symmetric();
            let told = host.exploitability();
            assert_ne!(told, before, "{what}: nothing was copied");
            host.use_isomorphism = false;
            let all_suits = host.exploitability();
            assert!(
                (told - all_suits).abs() < 1e-3,
                "{what}: {told} chips by the suits that were copied, {all_suits} by all"
            );
        }
    }

    #[test]
    fn gpu_terminal_scratch_matches_resident() {
        let opts = |ts: bool, full: bool| HuGpuOptions {
            budget_bytes: None,
            terminal_scratch: Some(ts),
            full_arenas: Some(full),
            max_cards_per_group: None,
            ..Default::default()
        };
        for (board, iso) in [("KsQs2dJd", true), ("KsQs2d", true), ("Qs7h2d", false)] {
            for full in [false, true] {
                let mut s = scratch_solver(board, 0.0);
                s.use_isomorphism = iso;
                let mut resident =
                    GpuSolver::with_options(&s, &opts(false, full)).expect("test requires CUDA");
                let mut scratch = GpuSolver::with_options(&s, &opts(true, full)).unwrap();
                assert!(!resident.terminal_scratch() && scratch.terminal_scratch());
                let (rb, sb) = (resident.device_bytes(), scratch.device_bytes());
                assert!(
                    sb.cfv < rb.cfv,
                    "{board}: scratch cfv {} vs resident {}",
                    sb.cfv,
                    rb.cfv
                );
                assert_eq!(
                    (sb.arenas, sb.reach, sb.tables),
                    (rb.arenas, rb.reach, rb.tables)
                );
                let label = format!("{board} iso={iso} full={full}");
                assert_same_exploitability(&mut resident, &mut scratch, &s, 30, &label);
                for p in 0..2 {
                    assert_device_bits(
                        &device_bits(&resident, &resident.d_regrets[p]),
                        &device_bits(&scratch, &scratch.d_regrets[p]),
                        &format!("{label} regrets {p}"),
                    );
                    assert_device_bits(
                        &device_bits(&resident, &resident.d_strat[p]),
                        &device_bits(&scratch, &scratch.d_strat[p]),
                        &format!("{label} strat {p}"),
                    );
                }
            }
        }
        // Rake: the default keeps terminals resident; forcing the scratch makes
        // mode 1 recompute the terminals it would reuse, bit for bit.
        let s = scratch_solver("KsQs2d", 0.05);
        assert!(!GpuSolver::with_options(&s, &HuGpuOptions::default())
            .unwrap()
            .terminal_scratch());
        let mut resident = GpuSolver::with_options(&s, &opts(false, true)).unwrap();
        let mut scratch = GpuSolver::with_options(&s, &opts(true, true)).unwrap();
        assert_same_exploitability(&mut resident, &mut scratch, &s, 20, "rake");
        // Rake-free default turns it on; the legacy constructors keep the upstream layout.
        let s = scratch_solver("KsQs2d", 0.0);
        assert!(GpuSolver::with_options(&s, &HuGpuOptions::default())
            .unwrap()
            .terminal_scratch());
        assert!(!GpuSolver::new(&s).unwrap().terminal_scratch());
        assert!(!GpuSolver::new_with_budget(&s, u64::MAX)
            .unwrap()
            .terminal_scratch());
    }

    #[test]
    fn estimate_hu_bytes_matches_allocation() {
        for (board, rake) in [("KsQs2dJd", 0.0), ("KsQs2d", 0.0), ("KsQs2d", 0.05)] {
            let s = scratch_solver(board, rake);
            for full_arenas in [None, Some(false), Some(true)] {
                for terminal_scratch in [None, Some(false), Some(true)] {
                    let o = HuGpuOptions {
                        budget_bytes: None,
                        terminal_scratch,
                        full_arenas,
                        max_cards_per_group: None,
                        ..Default::default()
                    };
                    let gpu = GpuSolver::with_options(&s, &o).expect("test requires CUDA");
                    let est = estimate_hu_bytes(&s.spot, s.use_isomorphism, &o);
                    assert_eq!(est, gpu.device_bytes(), "{board} rake {rake} {o:?}");
                    assert!(gpu.describe().contains(if gpu.full_arenas {
                        "full"
                    } else {
                        "compact"
                    }));
                }
            }
            // a budget below the estimate is refused before any allocation
            let o = HuGpuOptions::default();
            let need = estimate_hu_bytes(
                &s.spot,
                s.use_isomorphism,
                &HuGpuOptions {
                    full_arenas: Some(false),
                    ..o.clone()
                },
            )
            .total();
            let tight = HuGpuOptions {
                budget_bytes: Some(need - 1),
                full_arenas: Some(false),
                max_cards_per_group: Some(0),
                ..o
            };
            assert!(GpuSolver::with_options(&s, &tight).is_err());
        }
    }

    fn grouped(k: Option<usize>) -> HuGpuOptions {
        HuGpuOptions {
            budget_bytes: None,
            terminal_scratch: Some(true),
            full_arenas: Some(false),
            max_cards_per_group: k,
            ..Default::default()
        }
    }

    /// A 3-bet-pot-like flop: narrower ranges, SPR 4.5, two flop sizes.
    fn threebet_solver() -> Solver {
        let street = |bet: &str| StreetSizing {
            bet: parse_sizes(bet).unwrap(),
            raise: parse_sizes("2.5x").unwrap(),
            donk: vec![],
        };
        Solver::new(Arc::new(
            Spot::new(SpotConfig {
                board: "Td9d6h".into(),
                range_oop: "QQ+,JJ,TT,99,AKs,AQs,AJs,KQs,QJs,JTs,T9s,98s,AKo,AQo".into(),
                range_ip: "QQ+,JJ,TT,99,88,AKs,AQs,ATs,KJs,QJs,JTs,T9s,87s,AKo".into(),
                tree: TreeConfig {
                    starting_pot: 20.0,
                    effective_stack: 90.0,
                    oop: [street("33,75"), street("75"), street("75")],
                    ip: [street("33,75"), street("75"), street("75")],
                    ..Default::default()
                },
            })
            .unwrap(),
        ))
    }

    fn assert_same_arenas(a: &GpuSolver, b: &GpuSolver, label: &str) {
        for p in 0..2 {
            assert_device_bits(
                &device_bits(a, &a.d_regrets[p]),
                &device_bits(b, &b.d_regrets[p]),
                &format!("{label} regrets {p}"),
            );
            assert_device_bits(
                &device_bits(a, &a.d_strat[p]),
                &device_bits(b, &b.d_strat[p]),
                &format!("{label} strat {p}"),
            );
        }
    }

    /// Turn-grouped sweeps do exactly the resident arithmetic: regrets and
    /// strategy sums bit for bit after the first iteration and after 50
    /// (eager, then captured graphs, then a profiled iteration), and the
    /// device exploitability bit for bit at every 10th iteration. Resident
    /// reference: compact arenas, terminal cfvs in the scratch (grouping
    /// always keeps terminals there).
    #[test]
    fn gpu_groups_match_resident_hu() {
        let mut cases: Vec<(String, Solver)> = Vec::new();
        for (board, iso, rake) in [
            ("KsQs2dJd", true, 0.0),
            ("KsQs2d", true, 0.0),
            ("Qs7h2d", false, 0.0),
            ("KsQs2d", true, 0.05),
            // swaps that move board cards: a pair's two suits, trips' three,
            // and both pairs of a two-pair turn
            ("7c7dAh", true, 0.0),
            ("7c7d7h", true, 0.0),
            ("7c7dAhAs", true, 0.0),
        ] {
            let mut s = scratch_solver(board, rake);
            if board.starts_with("7c7d") {
                assert!(s.spot.symmetry_moves_board(), "{board}");
            }
            s.use_isomorphism = iso;
            cases.push((format!("{board} iso={iso} rake={rake}"), s));
        }
        cases.push(("3bp Td9d6h".into(), threebet_solver()));
        for (case, s) in &cases {
            for k in [1, 3, 52] {
                let mut resident =
                    GpuSolver::with_options(s, &grouped(Some(0))).expect("test requires CUDA");
                assert!(resident.groups().is_empty());
                let mut g = GpuSolver::with_options(s, &grouped(Some(k))).unwrap();
                let n = g.groups().len();
                let label = format!("{case} k={k} ({n} groups)");
                assert!(n >= 1 && g.max_group_cards() <= k, "{label}");
                assert_eq!(k == 52, n == 1, "{label}");
                assert!(g.describe().contains("turn group"), "{label}");
                let (gb, rb) = (g.device_bytes(), resident.device_bytes());
                assert_eq!((gb.arenas, gb.tables), (rb.arenas, rb.tables), "{label}");
                if k == 1 {
                    assert!(
                        gb.reach < rb.reach,
                        "{label}: one card's reach {} vs resident {}",
                        gb.reach,
                        rb.reach
                    );
                }
                resident.iterate().unwrap();
                g.iterate().unwrap();
                assert_same_arenas(&resident, &g, &format!("{label} iteration 1"));
                for i in 2..=50u32 {
                    resident.iterate().unwrap();
                    g.iterate().unwrap();
                    if i % 10 == 0 {
                        // evaluation in the middle of a solve (the next sweep refreshes the reaches)
                        assert_eq!(
                            g.exploitability(s).unwrap().to_bits(),
                            resident.exploitability(s).unwrap().to_bits(),
                            "{label}: exploitability at {i}"
                        );
                    }
                }
                assert_same_arenas(&resident, &g, &format!("{label} iteration 50"));
                // a repeated evaluation (captured graph), then a profiled iteration
                assert_eq!(
                    g.exploitability(s).unwrap().to_bits(),
                    resident.exploitability(s).unwrap().to_bits(),
                    "{label}"
                );
                let pg = g.iterate_profiled().unwrap();
                let pr = resident.iterate_profiled().unwrap();
                assert_eq!(pg.launches[0], 2);
                assert!(pg.launches[1] >= pr.launches[1]);
                g.iterate().unwrap();
                resident.iterate().unwrap();
                assert_same_arenas(&resident, &g, &format!("{label} after profiling"));
                assert_eq!(
                    g.exploitability(s).unwrap().to_bits(),
                    resident.exploitability(s).unwrap().to_bits(),
                    "{label} at 52"
                );
            }
        }
    }

    /// Bit-pattern digest (FNV-1a over the words) and nonzero count of a
    /// device buffer, read in chunks.
    fn device_digest(gpu: &GpuSolver, d: &CudaSlice<f32>) -> (u64, usize) {
        let (mut h, mut nonzero) = (0xcbf2_9ce4_8422_2325u64, 0usize);
        let mut i = 0;
        while i < d.len() {
            let j = (i + (1 << 24)).min(d.len());
            for x in gpu.stream.clone_dtoh(&d.slice(i..j)).unwrap() {
                let b = x.to_bits();
                nonzero += (b != 0) as usize;
                h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
            }
            i = j;
        }
        (h, nonzero)
    }

    fn arena_digests(gpu: &GpuSolver) -> Vec<(u64, usize)> {
        (0..2)
            .flat_map(|p| {
                [
                    device_digest(gpu, &gpu.d_regrets[p]),
                    device_digest(gpu, &gpu.d_strat[p]),
                ]
            })
            .collect()
    }

    /// The same on GTOpen's bench_spot (100bb SRP Ks7h2d, 1.35M nodes, 5.4 GB
    /// resident): too big for two solvers on an 8 GB card, so one at a time
    /// with digests of the device arenas (host store i16: only the device
    /// arithmetic is compared, and it is f32 in every layout).
    #[test]
    fn gpu_groups_match_resident_bench_spot() {
        let cfg: SpotConfig = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../bench_spot.json"
        )))
        .unwrap();
        let s = Solver::with_storage(
            Arc::new(Spot::new(cfg).unwrap()),
            crate::store::Storage::Compressed,
        );
        let run = |k: usize| {
            let mut g = GpuSolver::with_options(&s, &grouped(Some(k))).expect("test requires CUDA");
            let groups = g.groups().len();
            g.iterate().unwrap();
            let first = arena_digests(&g);
            for _ in 1..50 {
                g.iterate().unwrap();
            }
            let e = g.exploitability(&s).unwrap();
            (
                groups,
                first,
                arena_digests(&g),
                e.to_bits(),
                g.device_bytes(),
            )
        };
        let (_, first, last, expl, bytes) = run(0);
        assert!(first.iter().chain(&last).all(|&(_, nz)| nz > 0));
        for k in [1, 3, 52] {
            let (groups, f, l, e, b) = run(k);
            println!("bench_spot k={k}: {groups} groups, reach {:.2} GB + cfv {:.2} GB vs resident {:.2} + {:.2}",
                b.reach as f64 / 1e9, b.cfv as f64 / 1e9, bytes.reach as f64 / 1e9, bytes.cfv as f64 / 1e9);
            assert_eq!(f, first, "bench_spot k={k}: first iteration");
            assert_eq!(l, last, "bench_spot k={k}: 50 iterations");
            assert_eq!(e, expl, "bench_spot k={k}: exploitability");
        }
    }

    /// `new_auto`, the app's constructor: the normal layout whenever it fits
    /// (the very solver `new_with_budget` builds), what takes less memory
    /// only when it does not, in the documented order, and the smallest
    /// layout's need when nothing fits. Host storage is compressed, as in the
    /// app: the normal layout then has one form (compact arenas).
    #[test]
    fn new_auto_is_normal_when_it_fits_and_groups_only_when_it_must() {
        let compressed =
            |s: Solver| Solver::with_storage(s.spot.clone(), crate::store::Storage::Compressed);
        let s = compressed(scratch_solver("KsQs2d", 0.0));
        // what the normal layout's budget rule asks for: staging + arenas + 512 MiB
        let normal_need = {
            let b = GpuSolver::new(&s)
                .expect("test requires CUDA")
                .device_bytes();
            b.arenas + b.reach + b.cfv + b.headroom
        };
        let mut normal = GpuSolver::new_with_budget(&s, normal_need).unwrap();
        let mut auto = GpuSolver::new_auto(&s, normal_need).unwrap();
        assert!(auto.groups().is_empty() && !auto.terminal_scratch());
        assert_eq!(auto.device_bytes(), normal.device_bytes());
        assert_same_exploitability(&mut normal, &mut auto, &s, 30, "auto, fits");
        assert_same_arenas(&normal, &auto, "auto, fits");
        drop((normal, auto));

        // one byte short: the normal layout is refused, and here a scratch
        // for the terminal values would save less than the tables take, which
        // only the low-memory layouts count. So 16 bits, whole while that fits
        assert!(GpuSolver::new_with_budget(&s, normal_need - 1).is_err());
        let est = |s: &Solver, small, cards: usize| {
            let o = HuGpuOptions {
                small,
                full_arenas: Some(false),
                ..low_memory_options(None, Some(cards))
            };
            let layout = estimate_hu_layout(&s.spot, s.use_isomorphism, &o);
            layout.bytes.total() + payload_bytes(s) - PAYLOAD_PLACEHOLDER
        };
        let sixteen = Some(RiverMode::Exact16);
        for budget in [normal_need - 1, est(&s, sixteen, 0)] {
            let whole = GpuSolver::new_auto(&s, budget).unwrap();
            assert_eq!(whole.small_numbers(), sixteen);
            assert!(whole.groups().is_empty());
        }

        // in no more groups than needed
        let three = est(&s, sixteen, 3);
        let lean = GpuSolver::new_auto(&s, three).unwrap();
        assert_eq!(lean.small_numbers(), sixteen);
        assert!(lean.max_group_cards() >= 3, "no more groups than needed");
        assert!(lean.device_bytes().total() <= three);
        drop(lean);

        // down to one card a group, then 8 bits
        let one = est(&s, sixteen, 1);
        let last = GpuSolver::new_auto(&s, one).unwrap();
        assert!(last.small_numbers() == sixteen && !last.groups().is_empty());
        let next = GpuSolver::new_auto(&s, one - 1).unwrap();
        assert!(next.small_numbers().unwrap().is_compact());
        assert!(next.device_bytes().total() < one);
        drop((last, next));

        // at the floor it solves, one card at a time in the smallest numbers;
        // a byte under it nothing fits, and the error names the floor, not
        // the normal layout's need
        let floor = estimate_low_memory_bytes(&s.spot, s.use_isomorphism, s.storage);
        assert!(floor < one);
        let last = GpuSolver::new_auto(&s, floor).unwrap();
        assert_eq!(last.small_numbers(), Some(RiverMode::CompactU8Sqrt));
        assert!(!last.groups().is_empty() && last.device_bytes().total() <= floor);
        drop(last);
        let none = GpuSolver::new_auto(&s, floor - 1).err().unwrap();
        assert_eq!(
            none,
            format!("{} even a part at a time", nofit_msg(floor, floor - 1))
        );

        // with wide ranges the scratch saves more: first the same arithmetic
        // in it, then 16 bits. A node lock rules groups out, and changes
        // nothing here
        let wide = |lock: bool| {
            let mut config = scratch_solver("KsQs2dJd", 0.0).spot.config.clone();
            config.range_oop = "22+,A2s+,K2s+,Q2s+,J5s+,T6s+,96s+,85s+,A2o+,K7o+,Q9o+".into();
            config.range_ip = config.range_oop.clone();
            let mut s = compressed(Solver::new(Arc::new(Spot::new(config).unwrap())));
            if lock {
                s.lock_node(&[], LockMode::Freeze, "root".into()).unwrap();
            }
            s
        };
        for lock in [false, true] {
            let s = wide(lock);
            let scratch = est(&s, None, 0);
            assert!(GpuSolver::new_with_budget(&s, scratch).is_err());
            let mut normal = GpuSolver::new(&s).unwrap();
            let mut lean = GpuSolver::new_auto(&s, scratch).unwrap();
            assert!(lean.small_numbers().is_none() && lean.groups().is_empty());
            assert!(lean.terminal_scratch() && !normal.terminal_scratch());
            assert_same_exploitability(&mut normal, &mut lean, &s, 30, "auto, scratch");
            assert_same_arenas(&normal, &lean, "auto, scratch");
            drop((normal, lean));
            let small = GpuSolver::new_auto(&s, scratch - 1).unwrap();
            assert_eq!(small.small_numbers(), sixteen);
            assert!(small.groups().is_empty());
        }

        // f32 host storage: the normal layout has a second, compact form a
        // little under the first, and that is still the normal layout
        let f = scratch_solver("KsQs2d", 0.0);
        let full_need = {
            let b = GpuSolver::new(&f).unwrap().device_bytes();
            b.arenas + b.reach + b.cfv + b.headroom
        };
        let compact = GpuSolver::new_auto(&f, full_need - 1).unwrap();
        assert!(compact.groups().is_empty() && !compact.terminal_scratch());
        drop(compact);
        // small numbers start from a 16-bit host: here f32 goes on in groups
        let three = est(&f, None, 3);
        let mut lean = GpuSolver::new_auto(&f, three).unwrap();
        assert!(lean.small_numbers().is_none() && lean.max_group_cards() >= 3);
        assert!(lean.device_bytes().total() <= three);
        let mut reference = GpuSolver::with_options(&f, &resident(None)).unwrap();
        assert_same_exploitability(&mut reference, &mut lean, &f, 30, "auto, groups");
    }

    /// What other programs leave of the card is tried first, and the whole
    /// budget only when nothing fits in there.
    #[test]
    fn new_auto_goes_by_what_others_leave_of_the_card() {
        let s = scratch_solver("KsQs2d", 0.0);
        let s = Solver::with_storage(s.spot.clone(), crate::store::Storage::Compressed);
        let need = resident_bytes(&GpuReady::of_new(&s).unwrap().plan);
        for (left, whole) in [
            (None, true),
            (Some(need), true),
            (Some(need - 1), false),
            (Some(1), true),
        ] {
            let ready = GpuReady::of_new(&s);
            let gpu = GpuSolver::auto_beside(&s, left, need, ready).expect("test requires CUDA");
            assert_eq!(gpu.small_numbers().is_none(), whole, "{left:?} of {need}");
            // (a lock that comes later may use the whole budget)
            assert_eq!(gpu.budget, (!whole).then_some(need));
        }
    }

    fn small_options(river: RiverMode, cards: usize) -> HuGpuOptions {
        HuGpuOptions {
            small: Some(river),
            ..low_memory_options(None, Some(cards))
        }
    }

    /// Small numbers, whole and in groups: the estimate is what is allocated,
    /// grouping changes no bit, and the device's exploitability is the CPU's
    /// on the downloaded arenas. A solve taken up again from the download
    /// starts with the same strategy.
    #[test]
    fn small_numbers_match_the_cpu() {
        let compressed =
            |s: Solver| Solver::with_storage(s.spot.clone(), crate::store::Storage::Compressed);
        for (board, iso) in [("KsQs2d", true), ("Qs7h2d", false), ("KsQs2dJd", true)] {
            let mut s = compressed(scratch_solver(board, 0.0));
            s.use_isomorphism = iso;
            let pot = s.spot.tree.config.starting_pot;
            for river in RiverMode::ALL {
                let mut whole: Option<Vec<_>> = None;
                for cards in [0, 1, 5] {
                    let o = small_options(river, cards);
                    let label = format!("{board} {river:?} {cards} cards");
                    let mut g = GpuSolver::with_options(&s, &o).expect("test requires CUDA");
                    let est = estimate_hu_layout(&s.spot, iso, &o);
                    assert_eq!(est.bytes, g.device_bytes(), "{label}");
                    for _ in 0..40 {
                        g.iterate().unwrap();
                    }
                    let digests = arena_digests(&g);
                    assert_eq!(whole.get_or_insert(digests.clone()), &digests, "{label}");
                    let mut host = compressed(scratch_solver(board, 0.0));
                    host.use_isomorphism = iso;
                    let e = g.exploitability(&host).unwrap();
                    g.sync_to_cpu(&mut host).unwrap();
                    let mut again = GpuSolver::with_options(&host, &o).unwrap();
                    assert_eq!(arena_digests(&again), digests, "{label} again");
                    let back = again.exploitability(&host).unwrap();
                    assert!((back - e).abs() <= 1e-6 * pot, "{label}: {back} for {e}");
                    host.ensure_symmetric();
                    let cpu = host.exploitability();
                    assert!((e - cpu).abs() <= 2e-4 * pot, "{label}: gpu {e} cpu {cpu}");
                }
            }
        }
    }

    /// The seven-deuce prize in every layout: grouping changes no bit, and the
    /// device's exploitability is the CPU's on the downloaded arenas.
    #[test]
    fn seven_deuce_in_every_layout() {
        let start = || {
            let mut config = scratch_solver("7s7h2d", 0.05).spot.config.clone();
            config.range_oop += ",72o,72s:0.5";
            config.range_ip += ",72o:0.6,72s";
            config.tree.seven_deuce = Some(crate::seven_deuce::SevenDeucePrize {
                gain: 15.0,
                pay: 5.0,
                suited: true,
            });
            let spot = Arc::new(Spot::new(config).unwrap());
            Solver::with_storage(spot, crate::store::Storage::Compressed)
        };
        let s = start();
        assert!(s.spot.prize.as_ref().unwrap().in_play());
        let pot = s.spot.tree.config.starting_pot;
        for small in std::iter::once(None).chain(RiverMode::ALL.map(Some)) {
            let mut whole: Option<Vec<_>> = None;
            for cards in [0, 1, 5] {
                let o = HuGpuOptions {
                    small,
                    ..low_memory_options(None, Some(cards))
                };
                let label = format!("{small:?} {cards} cards");
                let mut g = GpuSolver::with_options(&s, &o).expect("test requires CUDA");
                for _ in 0..60 {
                    g.iterate().unwrap();
                }
                let digests = arena_digests(&g);
                assert_eq!(whole.get_or_insert(digests.clone()), &digests, "{label}");
                let mut host = start();
                let e = g.exploitability(&host).unwrap();
                g.sync_to_cpu(&mut host).unwrap();
                host.ensure_symmetric();
                let cpu = host.exploitability();
                println!("{label}: {:.4}% pot", e / pot * 100.0);
                assert!((e - cpu).abs() <= 3e-4 * pot, "{label}: gpu {e} cpu {cpu}");
            }
        }
    }

    /// What has no low-memory layout in f32 runs in small numbers, whole: node
    /// locks, a least-exploitable fit and "trust the read", set before the
    /// solve and changed in the middle of it. Each ends about as close as f32.
    #[test]
    fn small_numbers_hold_locks_fits_and_trust() {
        let folder = crate::query::PostflopStats {
            contextual_betting: None,
            cbet: [60.0, 55.0, 50.0],
            fold_to_bet: [70.0, 70.0, 75.0],
            fold_to_pot: None,
            raise_bet: 0.0,
            donk: 30.0,
            lead: None,
            stab: None,
            bet_size: "min".into(),
            bet_pct: None,
        };
        let after_check = [PathStep::Action { index: 0 }];
        let build = |case: &str| {
            let s = scratch_solver("KsQs2d", 0.0);
            let mut s = Solver::with_storage(s.spot.clone(), crate::store::Storage::Compressed);
            for _ in 0..20 {
                s.iterate();
            }
            match case {
                "lock" => s.lock_node(&[], LockMode::Freeze, "root".into()).unwrap(),
                "fit" => drop(s.add_fit(&[], &[0.6, 0.4], "root".into()).unwrap()),
                _ => {
                    s.lock_profile(1, &folder, None).unwrap();
                    s.set_trust(Some(0.5)).unwrap();
                }
            }
            s.prepare_fits();
            s
        };
        let run = |case: &str, small: Option<RiverMode>| {
            let mut s = build(case);
            let o = match small {
                Some(river) => small_options(river, 0),
                None => resident(None),
            };
            let pot = s.spot.tree.config.starting_pot;
            let mut g = GpuSolver::with_options(&s, &o).expect("test requires CUDA");
            let label = format!("{case} {small:?}");
            let mut rounds = |g: &mut GpuSolver, s: &mut Solver, n: usize| {
                for _ in 0..n {
                    g.iterate().unwrap();
                }
                let e = g.exploitability(s).unwrap() / pot * 100.0;
                g.sync_to_cpu(s).unwrap();
                g.download_fits(s).unwrap();
                s.ensure_symmetric();
                let cpu = s.exploitability() / pot * 100.0;
                assert!((e - cpu).abs() < 0.03, "{label}: gpu {e} cpu {cpu}");
                e
            };
            let first = rounds(&mut g, &mut s, 100);
            match case {
                "lock" => s
                    .lock_node(&after_check, LockMode::Freeze, "after check".into())
                    .unwrap(),
                "fit" => {
                    s.add_fit(&after_check, &[0.7, 0.3], "after check".into())
                        .unwrap();
                }
                _ => s.set_trust(Some(0.2)).unwrap(),
            }
            // as the server does
            let fresh = s.prepare_fits();
            g.update_locks(&s).unwrap();
            g.update_fits(&s, &fresh).unwrap();
            (first, rounds(&mut g, &mut s, 150))
        };
        for case in ["lock", "fit", "trust"] {
            let today = run(case, None);
            println!("{case}: f32 {today:.4?}% pot");
            for river in RiverMode::ALL {
                let small = run(case, Some(river));
                let slack = if river.is_compact() { 3.0 } else { 1.5 };
                println!("{case}: {river:?} {small:.4?}% pot");
                for (e, today) in [(small.0, today.0), (small.1, today.1)] {
                    assert!(
                        e < today * slack + 0.05,
                        "{case} {river:?}: {e} for {today}"
                    );
                }
            }
        }
    }

    /// Small numbers converge like f32 to the accuracies people solve to
    /// (120 rounds: about 0.3% of the pot). Far below them, 8-bit river
    /// regrets fall behind now and then (see `RiverMode`).
    #[test]
    fn small_numbers_converge() {
        let s = threebet_solver();
        let s = Solver::with_storage(s.spot.clone(), crate::store::Storage::Compressed);
        let pot = s.spot.tree.config.starting_pot;
        let run = |o: &HuGpuOptions| {
            let mut g = GpuSolver::with_options(&s, o).expect("test requires CUDA");
            [120, 300].map(|rounds| {
                while g.iteration < rounds {
                    g.iterate().unwrap();
                }
                let e = g.exploitability(&s).unwrap() / pot * 100.0;
                println!("{}: {e:.4}% pot after {rounds}", g.describe());
                e
            })
        };
        let today = run(&resident(None));
        for river in RiverMode::ALL {
            let e = run(&small_options(river, 7));
            let late = if river.is_compact() { 4.0 } else { 1.1 };
            for ((e, today), slack) in e.into_iter().zip(today).zip([1.1, late]) {
                assert!(e < today * slack + 0.01, "{river:?}: {e}% against {today}%");
            }
        }
    }

    /// Single-card groups converge like any layout, and the device's
    /// exploitability agrees with the CPU best response on the downloaded
    /// strategy.
    #[test]
    fn gpu_grouped_converges() {
        let mut s = threebet_solver();
        let mut g = GpuSolver::with_options(&s, &grouped(Some(1))).expect("test requires CUDA");
        assert!(g.groups().len() > 1);
        for _ in 0..200 {
            g.iterate().unwrap();
        }
        let pot = s.spot.tree.config.starting_pot;
        let e = g.exploitability(&s).unwrap();
        assert!(
            e / pot * 100.0 < 0.5,
            "grouped exploitability {:.3}% pot after 200",
            e / pot * 100.0
        );
        g.sync_strategy(&mut s).unwrap();
        drop(g);
        s.ensure_symmetric();
        let cpu = s.exploitability();
        assert!((e - cpu).abs() <= 1e-4 * pot, "gpu {e} vs cpu {cpu}");
    }

    /// Grouped estimates are exact, the automatic choice groups only when the
    /// resident layout does not fit, and refusals happen before allocation.
    #[test]
    fn estimate_hu_layout_matches_grouped_allocation() {
        for (board, iso) in [("KsQs2d", true), ("Qs7h2d", false), ("KsQs2dJd", true)] {
            let mut s = scratch_solver(board, 0.0);
            s.use_isomorphism = iso;
            for k in [1, 3, 52] {
                let o = grouped(Some(k));
                let est = estimate_hu_layout(&s.spot, iso, &o);
                let gpu = GpuSolver::with_options(&s, &o).expect("test requires CUDA");
                assert!(est.fits);
                assert_eq!(est.bytes, gpu.device_bytes(), "{board} k={k}");
                assert_eq!(est.groups, gpu.groups(), "{board} k={k}");
            }
            let auto = HuGpuOptions {
                full_arenas: Some(false),
                ..HuGpuOptions::default()
            };
            let resident = estimate_hu_layout(&s.spot, iso, &auto);
            assert!(
                resident.fits && resident.groups.is_empty(),
                "unlimited budget: resident"
            );
            let single = estimate_hu_layout(
                &s.spot,
                iso,
                &HuGpuOptions {
                    max_cards_per_group: Some(1),
                    ..auto.clone()
                },
            );
            assert!(single.bytes.total() < resident.bytes.total(), "{board}");
            // a budget just below the resident need: grouped, within the budget, exactly as estimated
            let tight = HuGpuOptions {
                budget_bytes: Some(resident.bytes.total() - 1),
                ..auto.clone()
            };
            let est = estimate_hu_layout(&s.spot, iso, &tight);
            assert!(
                est.fits && !est.groups.is_empty() && est.bytes.total() < resident.bytes.total(),
                "{board}"
            );
            let gpu = GpuSolver::with_options(&s, &tight).unwrap();
            assert_eq!(
                (gpu.device_bytes(), gpu.groups()),
                (est.bytes, est.groups.as_slice()),
                "{board} auto"
            );
            drop(gpu);
            // below one card per group: refused, with the smallest need in the message
            let none = HuGpuOptions {
                budget_bytes: Some(single.bytes.total() - 1),
                ..auto.clone()
            };
            let err = GpuSolver::with_options(&s, &none)
                .err()
                .expect("must not fit");
            assert!(
                err.contains("spot needs ~") && err.contains("one first-layer card per group"),
                "{err}"
            );
            assert!(!estimate_hu_layout(&s.spot, iso, &none).fits);
            assert!(GpuSolver::with_options(
                &s,
                &HuGpuOptions {
                    budget_bytes: Some(single.bytes.total()),
                    ..auto.clone()
                }
            )
            .is_ok());
            // Some(0) never groups; terminal cfvs forced resident cannot group
            let never = HuGpuOptions {
                max_cards_per_group: Some(0),
                ..tight.clone()
            };
            assert!(GpuSolver::with_options(&s, &never).is_err());
            let resident_terms = HuGpuOptions {
                terminal_scratch: Some(false),
                max_cards_per_group: Some(3),
                ..auto.clone()
            };
            assert!(GpuSolver::with_options(&s, &resident_terms).is_err());
            // locks: refused when grouping is needed, and on a grouped solver
            let mut g = GpuSolver::with_options(&s, &grouped(Some(3))).unwrap();
            s.lock_node(
                &[PathStep::Action { index: 0 }],
                LockMode::Freeze,
                "group lock".into(),
            )
            .unwrap();
            assert!(g.update_locks(&s).is_err());
            assert!(GpuSolver::with_options(&s, &grouped(Some(3))).is_err());
            assert!(GpuSolver::with_options(&s, &tight).is_err());
            assert!(
                GpuSolver::with_options(&s, &HuGpuOptions::default()).is_ok(),
                "resident still takes locks"
            );
        }
        // a river root has no chance layer: always resident
        let s = scratch_solver("KsQs2dJd7c", 0.0);
        let g = GpuSolver::with_options(&s, &grouped(Some(1))).unwrap();
        assert!(g.groups().is_empty());
    }

    /// Every chance child of the tree (turn and river roots, orbit members
    /// included) with its dealt cards, plus the root.
    fn traversal_roots(spot: &Spot) -> Vec<(u32, crate::game::Dealt)> {
        use crate::tree::{KIND_ACTION, KIND_CHANCE, SENTINEL};
        let mut out = vec![(0u32, crate::game::Dealt::default())];
        let mut stack = vec![(0u32, crate::game::Dealt::default())];
        while let Some((ni, dealt)) = stack.pop() {
            let node = &spot.tree.nodes[ni as usize];
            match node.kind {
                KIND_ACTION => {
                    for a in 0..node.num_children as usize {
                        stack.push((spot.tree.children[node.children_start as usize + a], dealt));
                    }
                }
                KIND_CHANCE => {
                    for c in 0..52u8 {
                        let child = spot.tree.children[node.children_start as usize + c as usize];
                        if child != SENTINEL && !dealt.contains(c) {
                            out.push((child, dealt.push(c)));
                            stack.push((child, dealt.push(c)));
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// Strategy reads of two host solvers agree bit for bit: every action
    /// node's average strategy, average-strategy traversals from the root
    /// and every turn / river root, and the CPU exploitability.
    pub(super) fn assert_same_host_strategy(a: &Solver, b: &Solver, label: &str) {
        let sp = &a.spot;
        for (i, n) in sp.tree.nodes.iter().enumerate() {
            if n.kind == crate::tree::KIND_ACTION {
                let x = a.average_strategy(i as u32, n);
                let y = b.average_strategy(i as u32, n);
                assert!(
                    x.iter().zip(&y).all(|(u, v)| u.to_bits() == v.to_bits()),
                    "{label}: strategy at node {i}"
                );
            }
        }
        for (ni, dealt) in traversal_roots(sp) {
            let mask = dealt.cards[..dealt.len as usize]
                .iter()
                .fold(0u64, |m, &c| m | 1u64 << c);
            for p in 0..2 {
                let reach: Vec<f32> = sp.hands[1 - p]
                    .iter()
                    .zip(&sp.weights[1 - p])
                    .map(|(h, &w)| if h.mask & mask != 0 { 0.0 } else { w })
                    .collect();
                let x = a.traverse_avg(ni, p, &reach, dealt);
                let y = b.traverse_avg(ni, p, &reach, dealt);
                assert!(
                    x.iter().zip(&y).all(|(u, v)| u.to_bits() == v.to_bits()),
                    "{label}: traverse_avg at {ni} for {p}"
                );
            }
        }
        assert_eq!(
            a.exploitability().to_bits(),
            b.exploitability().to_bits(),
            "{label}: CPU exploitability"
        );
    }

    /// A compact host store (`Solver::without_arenas` + `finish_compact`)
    /// reads exactly like the full f32 store after `ensure_symmetric`, for
    /// resident and turn-grouped layouts, with and without isomorphism; it
    /// refuses warm starts, locks and the legacy constructors.
    #[test]
    fn compact_host_matches_full_store() {
        let mut cases: Vec<(String, Solver)> = Vec::new();
        // a paired board: setwise isomorphism (the paired suits swap)
        for (board, iso) in [
            ("KsQs2d", true),
            ("Qs7h2d", false),
            ("7c7dAh", true),
            ("KsQs2dJd", true),
        ] {
            let mut s = scratch_solver(board, 0.0);
            s.use_isomorphism = iso;
            cases.push((format!("{board} iso={iso}"), s));
        }
        cases.push(("3bp Td9d6h".into(), threebet_solver()));
        for (case, s) in &mut cases {
            for k in [0, 3] {
                let label = format!("{case} k={k}");
                let o = grouped(Some(k));
                let mut full = GpuSolver::with_options(s, &o).expect("test requires CUDA");
                assert!(!full.compact_host());
                let mut c = Solver::without_arenas(s.spot.clone());
                c.use_isomorphism = s.use_isomorphism;
                let mut g = GpuSolver::with_options(&c, &o).unwrap();
                assert!(g.compact_host());
                assert_eq!(g.device_bytes(), full.device_bytes(), "{label}");
                assert_eq!(g.groups(), full.groups(), "{label}");
                for i in 1..=30 {
                    full.iterate().unwrap();
                    g.iterate().unwrap();
                    if i % 10 == 0 {
                        assert_eq!(
                            g.exploitability(&c).unwrap().to_bits(),
                            full.exploitability(s).unwrap().to_bits(),
                            "{label}: {i}"
                        );
                    }
                }
                assert!(
                    g.sync_strategy(&mut c).is_err(),
                    "{label}: compact solves finish through finish_compact"
                );
                full.sync_strategy(s).unwrap();
                drop(full);
                s.ensure_symmetric();
                g.finish_compact(&mut c).unwrap();
                assert_eq!(c.iteration, 30);
                let cs = c.compact_strategy().unwrap();
                assert!(cs.bytes() > 0);
                assert_same_host_strategy(s, &c, &label);
                // fresh state for the next layout
                *s = {
                    let mut t = Solver::new(s.spot.clone());
                    t.use_isomorphism = s.use_isomorphism;
                    t
                };
            }
        }
        // refusals: a warm compact solver, legacy constructors, locks
        let s = scratch_solver("KsQs2d", 0.0);
        let mut c = Solver::without_arenas(s.spot.clone());
        assert!(GpuSolver::new(&c).is_err());
        assert!(GpuSolver::with_options(
            &c,
            &HuGpuOptions {
                full_arenas: Some(true),
                ..Default::default()
            }
        )
        .is_err());
        c.iteration = 3;
        assert!(GpuSolver::with_options(&c, &HuGpuOptions::default()).is_err());
        let c = Solver::without_arenas(s.spot.clone());
        let mut g = GpuSolver::with_options(&c, &HuGpuOptions::default()).unwrap();
        let mut locked = Solver::new(s.spot.clone());
        locked
            .lock_node(
                &[PathStep::Action { index: 0 }],
                LockMode::Freeze,
                "compact lock".into(),
            )
            .unwrap();
        assert!(g.update_locks(&locked).is_err());
    }

    fn compact_solver(s: &Solver) -> Solver {
        let mut c = Solver::without_arenas(s.spot.clone());
        c.use_isomorphism = s.use_isomorphism;
        c
    }

    fn assert_same_images(a: &GpuSolver, sa: &Solver, b: &GpuSolver, sb: &Solver, label: &str) {
        for which in 0..2 {
            for p in 0..2 {
                let x = a.arena_image(sa, which, p).unwrap();
                let y = b.arena_image(sb, which, p).unwrap();
                assert_eq!(x.len(), y.len(), "{label}: image length");
                if let Some(i) = x
                    .iter()
                    .zip(&y)
                    .position(|(u, v)| u.to_bits() != v.to_bits())
                {
                    panic!(
                        "{label}: {} {p} first mismatch at {i}: {} != {}",
                        ["regrets", "strategy"][which],
                        x[i],
                        y[i]
                    );
                }
            }
        }
    }

    /// Host paging's layout choice, without a device: every group paged
    /// needs less than every group resident; a budget between the two pages
    /// some groups (and keeps some resident with single cards) where a store
    /// with arenas does not fit; one byte below the all-paged need is
    /// refused; a compact host store that does not page is laid out like a
    /// store with arenas.
    #[test]
    fn estimate_compact_host_layout_pages() {
        for (board, iso) in [
            ("KsQs2d", true),
            ("Qs7h2d", false),
            ("7c7dAh", true),
            ("KsQs2dJd", true),
        ] {
            let spot = scratch_solver(board, 0.0).spot;
            let est = |o: &HuGpuOptions| estimate_compact_host_layout(&spot, iso, o);
            for k in [1, 3] {
                let label = format!("{board} iso={iso} k={k}");
                let base = grouped(Some(k));
                let res = est(&HuGpuOptions {
                    host_paging: Some(false),
                    ..base.clone()
                });
                let host = estimate_hu_layout(&spot, iso, &base);
                assert!(res.fits && host.fits, "{label}");
                assert_eq!(res.bytes, host.bytes, "{label}");
                assert_eq!(res.groups, host.groups, "{label}");
                assert!(res.paging.is_none() && host.paging.is_none(), "{label}");
                let all = est(&HuGpuOptions {
                    host_paging: Some(true),
                    ..base.clone()
                });
                assert!(all.fits, "{label}: {:?}", all.error);
                let pa = all.paging.clone().unwrap();
                assert_eq!(pa.paged, vec![true; all.groups.len()], "{label}");
                assert_eq!((pa.paged_groups, pa.resident_groups), (all.groups.len(), 0));
                assert_eq!(pa.windows, all.groups.len().min(2), "{label}");
                assert!(
                    all.bytes.total() < res.bytes.total(),
                    "{label}: paging saves device memory"
                );
                let mid = all.bytes.total() + (res.bytes.total() - all.bytes.total()) / 2;
                let mixed_o = HuGpuOptions {
                    budget_bytes: Some(mid),
                    host_paging: None,
                    ..base.clone()
                };
                let mixed = est(&mixed_o);
                assert!(mixed.fits, "{label}: {:?}", mixed.error);
                assert!(mixed.bytes.total() <= mid, "{label}");
                let pm = mixed.paging.unwrap();
                assert!(pm.paged_groups >= 1, "{label}: the mixed layout pages");
                if k == 1 {
                    assert!(
                        pm.resident_groups >= 1,
                        "{label}: the mixed layout keeps some groups resident"
                    );
                }
                let mut sorted = mixed.groups.clone();
                sorted.sort();
                let mut want = all.groups.clone();
                want.sort();
                assert_eq!(sorted, want, "{label}: the same groups, in sweep order");
                let host_mid = estimate_hu_layout(&spot, iso, &mixed_o);
                assert!(
                    !host_mid.fits && host_mid.paging.is_none(),
                    "{label}: a store with arenas never pages"
                );
                // the page-locked budget (every group paged, and auto): one
                // byte short is refused with what it needs and what stays
                // pinned after the solve; exactly enough fits unchanged
                assert_eq!(pa.host_pinned_after_solve_bytes * 2, pa.host_pinned_bytes);
                let all_o = HuGpuOptions {
                    host_paging: Some(true),
                    ..base.clone()
                };
                for (what, o, p) in [("all paged", all_o, &pa), ("auto", mixed_o.clone(), &pm)] {
                    let need = p.host_pinned_bytes;
                    let short = est(&HuGpuOptions {
                        host_budget_bytes: Some(need - 1),
                        ..o.clone()
                    });
                    assert!(!short.fits, "{label} {what}");
                    let err = short.error.unwrap();
                    assert_eq!(
                        err,
                        host_nofit_msg(need, p.host_pinned_after_solve_bytes, need - 1),
                        "{label} {what}"
                    );
                    let ok = est(&HuGpuOptions {
                        host_budget_bytes: Some(need),
                        ..o
                    });
                    assert!(ok.fits, "{label} {what}: {:?}", ok.error);
                    assert_eq!(ok.paging.as_ref(), Some(p), "{label} {what}");
                }
                if k == 1 {
                    let tight = est(&HuGpuOptions {
                        budget_bytes: Some(all.bytes.total() - 1),
                        host_paging: None,
                        ..grouped(None)
                    });
                    assert!(!tight.fits, "{label}");
                    let err = tight.error.unwrap();
                    assert!(
                        err.contains("even with every turn group in host memory"),
                        "{label}: {err}"
                    );
                    let ok = est(&HuGpuOptions {
                        budget_bytes: Some(all.bytes.total()),
                        host_paging: None,
                        ..grouped(None)
                    });
                    assert!(ok.fits, "{label}: {:?}", ok.error);
                    assert_eq!(ok.paging.unwrap().resident_groups, 0, "{label}");
                }
            }
        }
        // refusals
        let spot = scratch_solver("KsQs2d", 0.0).spot;
        let paged = |k: Option<usize>| HuGpuOptions {
            host_paging: Some(true),
            ..grouped(k)
        };
        let refused = |e: HuGpuEstimate, why: &str| {
            assert!(!e.fits, "{why}");
            let err = e.error.unwrap();
            assert!(err.contains(why), "{err}");
        };
        refused(
            estimate_hu_layout(&spot, true, &paged(Some(1))),
            "needs a compact host store",
        );
        refused(
            estimate_compact_host_layout(&spot, true, &paged(Some(0))),
            "needs turn groups",
        );
        refused(
            estimate_compact_host_layout(
                &spot,
                true,
                &HuGpuOptions {
                    terminal_scratch: Some(false),
                    ..paged(None)
                },
            ),
            "turn-grouped GPU sweeps unavailable",
        );
        refused(
            estimate_compact_host_layout(
                &spot,
                true,
                &HuGpuOptions {
                    full_arenas: Some(true),
                    ..paged(Some(1))
                },
            ),
            "full action arenas need host arenas",
        );
        let river = scratch_solver("KsQs2dJd7c", 0.0).spot;
        refused(
            estimate_compact_host_layout(&river, true, &paged(Some(1))),
            "needs turn groups",
        );
    }

    /// What came with small numbers and first passes does not go with a compact
    /// host store: refused in the estimate and before anything is allocated.
    /// A first pass leaves branches out that `finish_compact` would miss after
    /// the solve, and the paged account is one of f32 arenas.
    #[test]
    fn compact_host_refuses_small_numbers_and_first_passes() {
        let spot = scratch_solver("KsQs2d", 0.0).spot;
        let small = HuGpuOptions {
            small: Some(RiverMode::Exact16),
            ..grouped(Some(1))
        };
        let pass = HuGpuOptions {
            clusters: Some(Clusters {
                turns: 8,
                rivers: 8,
            }),
            ..grouped(Some(0))
        };
        let compact = Solver::without_arenas(spot.clone());
        for (o, why) in [(small, "small numbers"), (pass, "first pass")] {
            for host_paging in [None, Some(false), Some(true)] {
                let o = HuGpuOptions {
                    host_paging,
                    ..o.clone()
                };
                let est = estimate_compact_host_layout(&spot, true, &o);
                assert!(!est.fits, "{why}");
                assert!(est.error.unwrap().contains(why), "{why}");
                let err = GpuSolver::with_options(&compact, &o).err().unwrap();
                assert!(err.contains(why), "{err}");
            }
        }
        let clusters = Clusters {
            turns: 8,
            rivers: 8,
        };
        assert!(GpuSolver::of_clusters(&compact, clusters, u64::MAX).is_err());
        // the app's own constructors: the normal layout, the prepared start
        assert!(GpuReady::of_new(&compact).is_none());
        assert!(GpuSolver::new(&compact).is_err());
    }

    /// The paging schedule played on the host, with a CPU solve's arenas for
    /// data: whatever sweep runs, every node the kernels read there is on the
    /// device at the plan's offset, whether it is resident or came through a
    /// window; and what the sweeps write comes back to the right place in the
    /// host images, which then read as the whole solve does.
    #[test]
    fn paged_layout_moves_every_block_to_where_the_plan_reads_it() {
        for (board, iso) in [
            ("KsQs2d", true),
            ("Qs8s3s", true),
            ("Qs7h2d", false),
            ("7c7dAh", true),
            ("KsQs2dJd", true),
        ] {
            let mut full = scratch_solver(board, 0.0);
            full.use_isomorphism = iso;
            full.iterate();
            full.iterate();
            let spot = full.spot.clone();
            let mut cases = Vec::new();
            for k in [1, 3] {
                let all = HuGpuOptions {
                    host_paging: Some(true),
                    ..grouped(Some(k))
                };
                let resident = HuGpuOptions {
                    host_paging: Some(false),
                    ..grouped(Some(k))
                };
                let need = |o| estimate_compact_host_layout(&spot, iso, o).bytes.total();
                let mixed = HuGpuOptions {
                    budget_bytes: Some((need(&all) + need(&resident)) / 2),
                    ..grouped(Some(k))
                };
                cases.extend([(k, "all", all), (k, "mixed", mixed)]);
            }
            for (k, what, o) in cases {
                let label = format!("{board} iso={iso} k={k} {what}");
                let options = PlanOptions {
                    terminal_scratch: true,
                    ..Default::default()
                };
                let mut plan = GpuPlan::build_with(&spot, iso, &options);
                let (o, paging) = host_store_options(&o, true).unwrap();
                let budget = o.budget_bytes.unwrap_or(u64::MAX);
                let choice =
                    choose_layout(&spot, &plan, &o, budget, true, false, None, None, 0, paging)
                        .map_err(|n| n.msg)
                        .unwrap();
                let (layout, groups) = choice.groups.unwrap();
                plan.regroup(&spot, &layout, &groups).unwrap();
                let pl = plan.page(&spot, &layout, &choice.paged.unwrap().0).unwrap();
                let a = pl.arenas;

                // the sums as the compact host layout holds them
                let block = |ni: usize| {
                    let node = &spot.tree.nodes[ni];
                    let p = node.player as usize;
                    let len = node.num_children as usize * plan.nh[p];
                    let mut data = vec![0f32; len];
                    unsafe { full.strat[p].read_f32(ni as u32, node.data_offset, len, &mut data) };
                    (p, data)
                };
                let mut host = [0, 1].map(|p| vec![f32::NAN; a.resident[p] + a.paged[p]]);
                for (ni, &at) in pl.host_off.iter().enumerate() {
                    if at != u64::MAX {
                        let (p, data) = block(ni);
                        host[p][at as usize..][..data.len()].copy_from_slice(&data);
                    }
                }
                let mut dev = [0, 1].map(|p| vec![f32::NAN; plan.arena_elements[p]]);
                for p in 0..2 {
                    dev[p][..a.resident[p]].copy_from_slice(&host[p][..a.resident[p]]);
                }
                // (`Pager::upload`, `begin` and `after`)
                let spans = |j: usize, p: usize| {
                    let g = &pl.groups[j];
                    let window = a.resident[p] + g.window * a.window[p];
                    let image = a.resident[p] + g.host_start[p];
                    (window..window + g.len[p], image..image + g.len[p])
                };
                let upload = |j: usize, dev: &mut [Vec<f32>; 2], host: &[Vec<f32>; 2]| {
                    for p in 0..2 {
                        let (window, image) = spans(j, p);
                        dev[p][window].copy_from_slice(&host[p][image]);
                    }
                };
                for j in 0..pl.groups.len().min(2) {
                    upload(j, &mut dev, &host);
                }
                let mut read = 0;
                for (s, sweep) in plan.sweeps.iter().enumerate() {
                    for level in &sweep.levels {
                        let sp = level.action;
                        for &ni in &plan.action_nodes[sp.start as usize..][..sp.count as usize] {
                            if !spot.tree.nodes[ni as usize].has_data() {
                                continue;
                            }
                            let (p, data) = block(ni as usize);
                            let at = plan.node_data_off[ni as usize] as usize;
                            let there = &mut dev[p][at..at + data.len()];
                            assert_eq!(there, data.as_slice(), "{label}: sweep {s} node {ni}");
                            // the sweep writes: twice the sums, the same play
                            there.iter_mut().for_each(|x| *x *= 2.0);
                            read += 1;
                        }
                    }
                    if let Some(j) = pl.groups.iter().position(|g| g.sweep == s) {
                        for p in 0..2 {
                            let (window, image) = spans(j, p);
                            host[p][image].copy_from_slice(&dev[p][window]);
                        }
                        if j + 2 < pl.groups.len() {
                            upload(j + 2, &mut dev, &host);
                        }
                    }
                }
                let held = pl.host_off.iter().filter(|&&at| at != u64::MAX).count();
                assert_eq!(read, held, "{label}: every block once");

                // `finish_compact`: the resident part, then the images
                let parts = [0, 1].map(|p| {
                    let part = |start: usize, data: &[f32]| crate::compact::ArenaPart {
                        start: start as u64,
                        data: Box::new(data.to_vec()),
                    };
                    vec![
                        part(0, &dev[p][..a.resident[p]]),
                        part(a.resident[p], &host[p][a.resident[p]..]),
                    ]
                });
                let c =
                    crate::compact::CompactStrategy::new(&spot, iso, &pl.host_off, parts).unwrap();
                let mut compact = compact_solver(&full);
                compact.attach_compact(c);
                let mut whole = full.fork().unwrap();
                whole.ensure_symmetric();
                for (i, n) in spot.tree.nodes.iter().enumerate() {
                    if n.kind == crate::tree::KIND_ACTION {
                        assert_eq!(
                            whole.average_strategy(i as u32, n),
                            compact.average_strategy(i as u32, n),
                            "{label}: node {i}"
                        );
                    }
                }
            }
        }
    }

    /// A paged sweep left open (copy streams forked, uploads queued, never
    /// joined: the state an error inside a sweep leaves behind) is settled
    /// by the next entry point, before the first iteration, between eager
    /// iterations, with captured graphs and before an evaluation, and no
    /// sweep is left open after each; regrets, strategy sums and
    /// exploitability then match the resident layout bit for bit. The sweep
    /// is abandoned before any kernel reads its windows, so this covers the
    /// bookkeeping, not a half-finished iteration (which an error leaves
    /// invalid). Dropping the solver with a sweep open drains it first.
    #[test]
    fn gpu_paged_abandoned_sweep_recovers() {
        if crate::device::is_amd() {
            return;
        }
        let s = scratch_solver("KsQs2d", 0.0);
        let resident_o = HuGpuOptions {
            host_paging: Some(false),
            ..grouped(Some(1))
        };
        let all_o = HuGpuOptions {
            host_paging: Some(true),
            ..grouped(Some(1))
        };
        let (sr, sp) = (compact_solver(&s), compact_solver(&s));
        let mut r = GpuSolver::with_options(&sr, &resident_o).expect("test requires CUDA");
        let mut pg = GpuSolver::with_options(&sp, &all_o).unwrap();
        let abandon = |g: &GpuSolver, p: usize| {
            let pager = g.pager.as_ref().unwrap();
            pager.begin(PageKind::Iterate(p)).unwrap();
            pager.before(1).unwrap();
            assert!(pager.sweep_open());
        };
        abandon(&pg, 0);
        for i in 1..=12u32 {
            for g in [&mut r, &mut pg] {
                g.iterate().unwrap();
            }
            assert!(!pg.pager.as_ref().unwrap().sweep_open());
            if i == 1 || i == 6 {
                // eager (the next iteration captures), then with graphs
                abandon(&pg, i as usize % 2);
            }
        }
        assert!(pg.graphs.is_some(), "paged sweeps were captured");
        assert_same_images(&r, &sr, &pg, &sp, "after abandoned sweeps");
        abandon(&pg, 1);
        assert_eq!(
            pg.exploitability(&sp).unwrap().to_bits(),
            r.exploitability(&sr).unwrap().to_bits(),
            "exploitability after an abandoned sweep"
        );
        abandon(&pg, 0);
        drop(pg);
    }

    /// Host-paged turn groups do exactly the resident
    /// arithmetic: every group paged, and a budget that keeps some groups
    /// resident and pages the rest, against the turn-grouped resident layout
    /// with the same groups: regrets and strategy sums (device and pinned
    /// images, in node order) bit for bit after the first (eager) iteration,
    /// after 50 (captured graphs), after a timed and a profiled iteration;
    /// device exploitability bit for bit at every 10th iteration; the compact
    /// host stores read identically after `finish_compact`.
    #[test]
    fn gpu_paged_groups_match_resident() {
        if crate::device::is_amd() {
            return;
        }
        let mut cases: Vec<(String, Solver)> = Vec::new();
        // a paired board: setwise isomorphism (the paired suits swap)
        for (board, iso) in [
            ("KsQs2d", true),
            ("Qs7h2d", false),
            ("7c7dAh", true),
            ("KsQs2dJd", true),
        ] {
            let mut s = scratch_solver(board, 0.0);
            s.use_isomorphism = iso;
            cases.push((format!("{board} iso={iso}"), s));
        }
        cases.push(("3bp Td9d6h".into(), threebet_solver()));
        for (case, s) in &cases {
            for k in [1, 3] {
                let base = grouped(Some(k));
                let resident_o = HuGpuOptions {
                    host_paging: Some(false),
                    ..base.clone()
                };
                let all_o = HuGpuOptions {
                    host_paging: Some(true),
                    ..base.clone()
                };
                let e_res = estimate_compact_host_layout(&s.spot, s.use_isomorphism, &resident_o);
                let e_all = estimate_compact_host_layout(&s.spot, s.use_isomorphism, &all_o);
                assert!(
                    e_all.bytes.total() < e_res.bytes.total(),
                    "{case}: paging saves device memory"
                );
                let budget = e_all.bytes.total() + (e_res.bytes.total() - e_all.bytes.total()) / 2;
                let mixed_o = HuGpuOptions {
                    budget_bytes: Some(budget),
                    host_paging: None,
                    ..base.clone()
                };
                let e_mix = estimate_compact_host_layout(&s.spot, s.use_isomorphism, &mixed_o);
                let (sr, sp, sm) = (compact_solver(s), compact_solver(s), compact_solver(s));
                let mut r = GpuSolver::with_options(&sr, &resident_o).expect("test requires CUDA");
                let mut pg = GpuSolver::with_options(&sp, &all_o).unwrap();
                let mut mx = GpuSolver::with_options(&sm, &mixed_o).unwrap();
                let n = r.groups().len();
                let label = format!("{case} k={k} ({n} groups)");
                assert!(r.paging().is_none());
                let (pa, pm) = (pg.paging().unwrap(), mx.paging().unwrap());
                assert_eq!((pa.paged_groups, pa.resident_groups), (n, 0), "{label}");
                assert!(pm.paged_groups >= 1, "{label}: mixed layout pages");
                if k == 1 {
                    assert!(
                        pm.resident_groups >= 1,
                        "{label}: mixed layout keeps some groups resident"
                    );
                }
                eprintln!(
                    "{label}: mixed {} resident + {} paged, device {:.1} / {:.1} / {:.1} MB",
                    pm.resident_groups,
                    pm.paged_groups,
                    r.device_bytes().total() as f64 / 1e6,
                    mx.device_bytes().total() as f64 / 1e6,
                    pg.device_bytes().total() as f64 / 1e6
                );
                // exact estimates (bytes, sweep order, paging)
                for (g, e) in [(&pg, &e_all), (&mx, &e_mix), (&r, &e_res)] {
                    assert_eq!(g.device_bytes(), e.bytes, "{label}");
                    assert_eq!(g.groups(), e.groups.as_slice(), "{label}");
                    assert_eq!(g.paging(), e.paging, "{label}");
                }
                assert!(mx.device_bytes().total() <= budget);
                assert!(pg.describe().contains("host-paged"), "{}", pg.describe());
                let sorted = |g: &GpuSolver| {
                    let mut v: Vec<Vec<u8>> = g.groups().to_vec();
                    v.sort();
                    v
                };
                assert_eq!(sorted(&pg), sorted(&r), "{label}: same groups, any order");
                assert_eq!(sorted(&mx), sorted(&r), "{label}");
                for g in [&mut r, &mut pg, &mut mx] {
                    g.iterate().unwrap();
                }
                assert_same_images(
                    &r,
                    &sr,
                    &pg,
                    &sp,
                    &format!("{label} all paged, iteration 1"),
                );
                assert_same_images(&r, &sr, &mx, &sm, &format!("{label} mixed, iteration 1"));
                for i in 2..=50u32 {
                    for g in [&mut r, &mut pg, &mut mx] {
                        g.iterate().unwrap();
                    }
                    if i % 10 == 0 {
                        let e = r.exploitability(&sr).unwrap().to_bits();
                        assert_eq!(
                            pg.exploitability(&sp).unwrap().to_bits(),
                            e,
                            "{label}: all paged, exploitability at {i}"
                        );
                        assert_eq!(
                            mx.exploitability(&sm).unwrap().to_bits(),
                            e,
                            "{label}: mixed, exploitability at {i}"
                        );
                    }
                }
                assert!(
                    pg.graphs.is_some(),
                    "{label}: paged sweeps are captured into graphs"
                );
                assert_same_images(
                    &r,
                    &sr,
                    &pg,
                    &sp,
                    &format!("{label} all paged, iteration 50"),
                );
                assert_same_images(&r, &sr, &mx, &sm, &format!("{label} mixed, iteration 50"));
                // a timed (eager) iteration: the bytes moved are the layout's
                let tr = r.iterate_timed().unwrap();
                let tp = pg.iterate_timed().unwrap();
                let tm = mx.iterate_timed().unwrap();
                assert!(tr.iter_ms > 0.0 && tr.h2d_bytes == 0);
                assert_eq!(
                    (tp.h2d_bytes, tp.d2h_bytes),
                    (pa.h2d_bytes_per_iter, pa.d2h_bytes_per_iter),
                    "{label}"
                );
                assert_eq!(
                    (tm.h2d_bytes, tm.d2h_bytes),
                    (pm.h2d_bytes_per_iter, pm.d2h_bytes_per_iter),
                    "{label}"
                );
                assert!(
                    tp.h2d_ms > 0.0
                        && tp.d2h_ms > 0.0
                        && tp.compute_ms > 0.0
                        && tp.compute_ms <= tp.iter_ms,
                    "{tp:?}"
                );
                assert_same_images(
                    &r,
                    &sr,
                    &pg,
                    &sp,
                    &format!("{label} after a timed iteration"),
                );
                let _ = r.iterate_profiled().unwrap();
                let _ = pg.iterate_profiled().unwrap();
                let _ = mx.iterate_profiled().unwrap();
                for g in [&mut r, &mut pg, &mut mx] {
                    g.iterate().unwrap();
                }
                assert_same_images(&r, &sr, &pg, &sp, &format!("{label} after profiling"));
                assert_same_images(
                    &r,
                    &sr,
                    &mx,
                    &sm,
                    &format!("{label} mixed, after profiling"),
                );
                let e = r.exploitability(&sr).unwrap().to_bits();
                assert_eq!(
                    pg.exploitability(&sp).unwrap().to_bits(),
                    e,
                    "{label} at 53"
                );
                assert_eq!(
                    mx.exploitability(&sm).unwrap().to_bits(),
                    e,
                    "{label} mixed at 53"
                );
                let (mut sr, mut sp, mut sm) = (sr, sp, sm);
                r.finish_compact(&mut sr).unwrap();
                pg.finish_compact(&mut sp).unwrap();
                mx.finish_compact(&mut sm).unwrap();
                assert_same_host_strategy(&sr, &sp, &format!("{label} all paged, host store"));
                assert_same_host_strategy(&sr, &sm, &format!("{label} mixed, host store"));
            }
        }
        // paging needs a compact host store and turn groups
        let s = scratch_solver("KsQs2d", 0.0);
        assert!(GpuSolver::with_options(
            &s,
            &HuGpuOptions {
                host_paging: Some(true),
                ..grouped(Some(1))
            }
        )
        .is_err());
        let c = compact_solver(&s);
        assert!(GpuSolver::with_options(
            &c,
            &HuGpuOptions {
                host_paging: Some(true),
                ..grouped(Some(0))
            }
        )
        .is_err());
        let river = compact_solver(&scratch_solver("KsQs2dJd7c", 0.0));
        assert!(GpuSolver::with_options(
            &river,
            &HuGpuOptions {
                host_paging: Some(true),
                ..grouped(Some(1))
            }
        )
        .is_err());
        // below the all-paged need: refused before allocation, with that need in the message
        let all = estimate_compact_host_layout(
            &s.spot,
            true,
            &HuGpuOptions {
                host_paging: Some(true),
                ..grouped(Some(1))
            },
        );
        let tight = HuGpuOptions {
            budget_bytes: Some(all.bytes.total() - 1),
            host_paging: None,
            ..grouped(None)
        };
        let err = GpuSolver::with_options(&c, &tight)
            .err()
            .expect("must not fit");
        assert!(
            err.contains("even with every turn group in host memory"),
            "{err}"
        );
        let ok = HuGpuOptions {
            budget_bytes: Some(all.bytes.total()),
            ..tight
        };
        let g = GpuSolver::with_options(&c, &ok).unwrap();
        assert_eq!(g.paging().unwrap().resident_groups, 0);
        // a full host store never pages: same budget, no fit
        assert!(GpuSolver::with_options(&s, &ok).is_err());
    }

    #[test]
    fn zero_check_setup_preserves_caller_error_priority_and_joined_cleanup() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Mock(Arc<AtomicUsize>);
        impl Drop for Mock {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let mut lifecycle = 0;
        let caller = std::thread::current().id();
        for eligible in [false, true] {
            for setupmode in [0, 1, 2] {
                for checkmode in [0, 1] {
                    let calls = Arc::new(AtomicUsize::new(0));
                    let drops = Arc::new(AtomicUsize::new(0));
                    let c = calls.clone();
                    let d = drops.clone();
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        checks_with_setup(
                            eligible,
                            || {
                                assert_eq!(std::thread::current().id(), caller);
                                match setupmode {
                                    0 => Ok(7usize),
                                    1 => Err("setup".into()),
                                    _ => panic!("setup mock"),
                                }
                            },
                            || {
                                c.fetch_add(1, Ordering::SeqCst);
                                assert_eq!(std::thread::current().id() == caller, !eligible);
                                if checkmode == 1 {
                                    panic!("check mock");
                                }
                                Mock(d.clone())
                            },
                        )
                    }));
                    let expected = if eligible || setupmode == 0 { 1 } else { 0 };
                    assert_eq!(calls.load(Ordering::SeqCst), expected);
                    match (setupmode, checkmode, outcome) {
                        (1, _, Ok(Err(x))) => assert_eq!(x, "setup"),
                        (2, _, Err(_)) => {}
                        (0, 0, Ok(Ok((s, v)))) => {
                            assert_eq!(s, 7);
                            drop(v);
                        }
                        (0, 1, Err(_)) => {}
                        _ => panic!("incorrect lifecycle"),
                    }
                    assert_eq!(
                        drops.load(Ordering::SeqCst),
                        if checkmode == 0 { expected } else { 0 }
                    );
                    lifecycle += 1;
                }
            }
        }

        assert_eq!(lifecycle, 12);
    }

    #[test]
    fn gpu_ready_of_new_is_reused_only_while_solver_is_new() {
        let mut s = scratch_solver("KsQs2d", 0.0);
        let ready = GpuReady::of_new(&s).expect("fresh solver yields GpuReady");
        assert!(ready.usable_for(&s));

        s.use_isomorphism = !s.use_isomorphism;
        assert!(!ready.usable_for(&s));
        s.use_isomorphism = !s.use_isomorphism;

        s.iteration = 1;
        assert!(!ready.usable_for(&s));

        let spot_ready = GpuReady::of_spot(&s.spot, s.use_isomorphism);
        assert!(spot_ready.usable_for(&s));
    }
}
