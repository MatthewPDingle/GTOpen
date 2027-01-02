//! Heads-up postflop solving on an Apple silicon GPU (feature `metal`).
//!
//! The same level-synchronous CFR as the CUDA engine, on the same plan
//! (`gpu/plan.rs`), with a smaller host side: 32-bit arenas in memory the CPU
//! and the GPU share, one layout, no captured graphs. What it does not cover
//! (`MetalSolver::unsupported`) is refused when a solver is made, so that the
//! caller solves on the CPU; nothing is approximated.
//!
//! A round is a list of dispatches (`Op`) made once per solve. Work goes to
//! the GPU in command buffers of bounded size: macOS stops a command buffer
//! that runs for seconds, and the screen is drawn between them.

mod device;
pub(crate) use device::untouched_bytes;
// Shared with the CUDA engine, which has uses for all of it.
#[allow(dead_code, clippy::needless_range_loop)]
#[path = "../gpu/plan.rs"]
pub(crate) mod plan;

use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use rayon::prelude::*;

use self::{
    device::{Buf, Device, Kernel, Pending},
    plan::{GpuPlan, PlanOptions},
};
use crate::{
    cfr::{Algorithm, Discounts, Solver},
    game::Spot,
    seven_deuce::HandPrize,
    store::Store,
    tree::{KIND_ACTION, NO_DATA},
};

/// Threads that share one node. A multiple of the 32 lanes of an Apple
/// simdgroup; `Device::kernel` rounds it to what the pipeline reports.
/// 128 or 256 are the fastest on flops (M1 Max), 256 on turns.
const GROUP: usize = 128;

/// The same for chance nodes: few, and each hand reads up to 48 children.
/// Turn rounds take 30% less time than with 128.
const CHANCE_GROUP: usize = 512;

/// Hands times nodes one command buffer may hold, weighted by kernel
/// (`Which::cost`).
const BUFFER_WORK: u64 = 60_000_000;

/// Command buffers in flight before the caller waits for the oldest.
const MAX_PENDING: usize = 16;

/// Share of the memory that macOS can still give this program that a solve may
/// take, as for the CPU's solves (`mem_cap_of` in the server).
const SHARE: f64 = 0.8;

/// The least `tree_work` that goes to the GPU. On an M1 Max (2026-12-30) a river
/// of 210,000 had nothing to gain (0.44 ms a round against 0.59, and more than
/// 20 ms to start), a turn of 850,000 took about half the time.
/// `tools/metal_bench.sh` measures it.
const WORTHWHILE: u64 = 500_000;

/// Field for field `Tables` in kernels.metal: GPU addresses, then sizes.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Tables {
    action_nodes: u64,
    edge_parents: u64,
    edge_children: u64,
    edge_cards: u64,
    chance_nodes: u64,
    fold_nodes: u64,
    show_nodes: u64,
    node_player: u64,
    node_na: u64,
    node_data_off: u64,
    children_start: u64,
    children: u64,
    twin: [u64; 2],
    tlose: [u64; 2],
    ttie: [u64; 2],
    lock_off: u64,
    lock_sigma: u64,
    cdiv: u64,
    river_slot: u64,
    cc_start: u64,
    cc_count: u64,
    cc_card: u64,
    cc_child: u64,
    cc_perm: u64,
    hand_perm: [u64; 2],
    rsrc: [u64; 2],
    c1: [u64; 2],
    c2: [u64; 2],
    mask: [u64; 2],
    same: [u64; 2],
    fold_off: [u64; 2],
    fold_idx: [u64; 2],
    weights: [u64; 2],
    riv_cnt: [u64; 2],
    riv_idx: [u64; 2],
    riv_rank: [u64; 2],
    riv_bounds: [u64; 2],
    riv_card_off: [u64; 2],
    riv_card_hand: [u64; 2],
    cfv_slot: u64,
    cfv: u64,
    reach: [u64; 2],
    regrets: [u64; 2],
    strat: [u64; 2],
    roots: u64,
    nh: [u32; 2],
    nh_max: u32,
    pad: u32,
    /// Only with the seven-deuce prize: `PrizeTables`, and what is paid.
    sevens: [u64; 2],
    fold_sevens: [u64; 2],
    show_sevens: [u64; 2],
    gain: f32,
    pay: f32,
}

/// `Args` in kernels.metal.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Args {
    start: u32,
    p: u32,
    mode: u32,
    out: u32,
    pos: f32,
    neg: f32,
    strat: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Which {
    CopyRoot,
    CopyOut,
    DownAction,
    DownChance,
    Fold,
    Show,
    Chance,
    Sum,
    Learn,
    Eval,
}

impl Which {
    const ALL: [Which; 10] = [
        Which::CopyRoot,
        Which::CopyOut,
        Which::DownAction,
        Which::DownChance,
        Which::Fold,
        Which::Show,
        Which::Chance,
        Which::Sum,
        Which::Learn,
        Which::Eval,
    ];

    /// `prize`: for a spot with the seven-deuce prize.
    fn name(self, prize: bool) -> &'static str {
        match self {
            Which::CopyRoot => "copy_root",
            Which::CopyOut => "copy_out",
            Which::DownAction => "down_action",
            Which::DownChance => "down_chance",
            Which::Fold if prize => "up_fold_prize",
            Which::Fold => "up_fold",
            Which::Show if prize => "up_show_prize",
            Which::Show => "up_show",
            Which::Chance => "up_chance",
            Which::Sum => "up_sum",
            Which::Learn => "up_learn",
            Which::Eval => "up_eval",
        }
    }

    fn group(self) -> usize {
        match self {
            Which::Chance => CHANCE_GROUP,
            _ => GROUP,
        }
    }

    /// Rough cost of a hand at a node, only to cut command buffers.
    fn cost(self) -> u64 {
        match self {
            Which::Show | Which::Learn => 3,
            Which::Chance => 16,
            _ => 1,
        }
    }
}

/// One dispatch: `count` nodes from entry `args.start` of a work list.
#[derive(Clone, Copy)]
struct Op {
    which: Which,
    args: Args,
    count: u32,
    /// What comes after may read what this one (and those before) wrote.
    barrier: bool,
}

/// Work list spans of one level, action nodes by actor.
struct Level {
    action: [(u32, u32); 2],
    edge: (u32, u32),
    chance: (u32, u32),
    fold: (u32, u32),
    show: (u32, u32),
}

/// GPU memory a solve may take now, in bytes: what macOS recommends for the
/// GPU, and no more than a share of what this program can still have (`sysmem`).
/// None without an Apple silicon GPU.
pub fn budget() -> Option<u64> {
    static WORKING_SET: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    let most = (*WORKING_SET.get_or_init(|| Device::open().ok().map(|d| d.working_set())))?;
    let free = crate::sysmem::avail_mem_beside_mb();
    Some(free.map_or(most, |mb| most.min((mb * SHARE * 1024.0 * 1024.0) as u64)))
}

/// What the CPU's copy of a solve will still take of the memory that is free, in
/// bytes: arenas that nobody has read or written yet. The strategies come back
/// into them, in the same memory. The count of rounds does not tell: a solve
/// that starts anew after a lock has its arenas there already, and so has a new
/// solver that got the memory of the one before it, cleared.
pub fn copy_to_come(solver: &Solver) -> u64 {
    let arenas = solver.regrets.iter().chain(&solver.strat);
    arenas.map(Store::untouched_bytes).sum()
}

/// When the last solver here was dropped.
static GONE: Mutex<Option<Instant>> = Mutex::new(None);

/// How long macOS may count a dropped solver's memory as used: 1.5 seconds
/// were seen with 3 GB.
const SETTLED: Duration = Duration::from_secs(3);

/// The room for `need` bytes, as `room` says. Where the solver before this one
/// has only just gone (a lock that changed, the next board of a report), its
/// memory is waited for: without that the same tree would be sent to the CPU.
fn room_for(
    need: u64,
    gone: Option<Instant>,
    mut room: impl FnMut() -> Option<u64>,
) -> Option<u64> {
    loop {
        let now = room()?;
        if now >= need || gone.is_none_or(|t| t.elapsed() > SETTLED) {
            return Some(now);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// GPU memory a solve that needs `need` bytes may take: what is free now
/// (`budget`), or in a moment (`room_for`), less what the CPU's copy will still
/// take of it.
pub fn room_to_solve(solver: &Solver, need: u64) -> Option<u64> {
    let copy = copy_to_come(solver);
    let gone = *GONE.lock().unwrap_or_else(|p| p.into_inner());
    Some(room_for(need + copy, gone, budget)?.saturating_sub(copy))
}

/// Whether a tree is big enough for the GPU to be the faster engine.
pub fn worthwhile(spot: &Spot) -> bool {
    tree_work(spot) >= WORTHWHILE
}

/// Hands a round looks at: nodes times both ranges.
pub fn tree_work(spot: &Spot) -> u64 {
    spot.tree.nodes.len() as u64 * (spot.hands[0].len() + spot.hands[1].len()) as u64
}

pub struct MetalSolver {
    device: Device,
    kernels: Vec<Kernel>,
    /// The tables, kept alive for the addresses in `tables`.
    fixed: Vec<Buf>,
    /// Written by the kernels: reaches, values, regrets, sums, root values.
    regrets: [Buf; 2],
    strat: [Buf; 2],
    work: Vec<Buf>,
    roots: Buf,
    tables: Tables,
    data_off: Vec<u64>,
    /// Action nodes the plan visits (the suit twins' are filled in later).
    active: Vec<u32>,
    round: Vec<Op>,
    evaluation: Vec<Op>,
    general_sum: bool,
    iso_active: bool,
    pending: Vec<Pending>,
    /// A command buffer failed: what the arenas hold is not a solve any more.
    failed: Option<String>,
    pub iteration: u32,
    regrets_ahead: u32,
    algo: Algorithm,
    board_cards: usize,
    bytes: u64,
}

impl MetalSolver {
    /// Why this solve needs the CPU engine, if it does.
    pub fn unsupported(solver: &Solver) -> Option<&'static str> {
        if solver.algo == Algorithm::PcfrPlus {
            Some("pcfr+ runs on the CPU only")
        } else if solver.has_fits() {
            Some("least-exploitable locks are worked out on the CPU")
        } else if solver.rnr_active().is_some() {
            Some("trust in a player model below 100% runs on the CPU")
        } else {
            None
        }
    }

    pub fn new(solver: &Solver) -> Result<MetalSolver, String> {
        MetalSolver::with_budget(solver, u64::MAX)
    }

    /// The solver of a solve in the app: as `new`, within `room_to_solve`.
    pub fn for_solve(solver: &Solver) -> Result<MetalSolver, String> {
        MetalSolver::within(solver, |need| room_to_solve(solver, need))
    }

    /// The bytes of GPU buffers a solve of this tree holds (`bytes`). This lays
    /// the whole solve out to count them: `Spot::vram_estimate_bytes` is the
    /// quick guess, on the high side.
    pub fn need(solver: &Solver) -> u64 {
        let iso = solver.use_isomorphism;
        let plan = GpuPlan::build_with(&solver.spot, iso, &PlanOptions::default());
        buffer_bytes(&plan, solver)
    }

    /// Refuses a solve that needs more than `budget` bytes of GPU buffers, or
    /// more than macOS recommends for this machine.
    pub fn with_budget(solver: &Solver, budget: u64) -> Result<MetalSolver, String> {
        MetalSolver::within(solver, |_| Some(budget))
    }

    /// `room`: how many bytes the solve may take, given how many it needs.
    fn within(
        solver: &Solver,
        room: impl FnOnce(u64) -> Option<u64>,
    ) -> Result<MetalSolver, String> {
        if let Some(why) = MetalSolver::unsupported(solver) {
            return Err(why.into());
        }
        let device = Device::open()?;
        let spot = &*solver.spot;
        let plan = GpuPlan::build_with(spot, solver.use_isomorphism, &PlanOptions::default());
        let bytes = buffer_bytes(&plan, solver);
        let room = room(bytes)
            .ok_or("no Apple silicon GPU")?
            .min(device.working_set());
        if bytes > room {
            return Err(format!(
                "the tree needs {} MB of GPU memory, {} MB may be used",
                bytes / 1_000_000,
                room / 1_000_000
            ));
        }
        let prize = spot.prize.as_ref().filter(|z| z.in_play());
        let kernels = Which::ALL
            .iter()
            .map(|w| device.kernel(w.name(prize.is_some()), w.group()))
            .collect::<Result<Vec<_>, _>>()?;

        let nh = plan.nh;
        let mut fixed: Vec<Buf> = Vec::new();
        let mut put = |b: Result<Buf, String>| -> Result<u64, String> {
            let b = b?;
            let address = b.address();
            fixed.push(b);
            Ok(address)
        };

        // a level's action nodes, player 0's first
        let mut action_nodes = plan.action_nodes.clone();
        let mut levels = Vec::with_capacity(plan.num_levels);
        for l in 0..plan.num_levels {
            let sp = plan.action_spans[l];
            let nodes = &mut action_nodes[sp.start as usize..(sp.start + sp.count) as usize];
            nodes.sort_by_key(|&n| plan.node_player[n as usize]);
            let first = nodes.partition_point(|&n| plan.node_player[n as usize] == 0) as u32;
            let of = |s: plan::LevelSpan| (s.start, s.count);
            levels.push(Level {
                action: [(sp.start, first), (sp.start + first, sp.count - first)],
                edge: of(plan.chance_spans[l]),
                chance: of(plan.chance_node_spans[l]),
                fold: of(plan.fold_spans[l]),
                show: of(plan.show_spans[l]),
            });
        }

        let mut t = Tables {
            action_nodes: put(device.upload(&action_nodes))?,
            edge_parents: put(device.upload(&plan.chance_parents))?,
            edge_children: put(device.upload(&plan.chance_children))?,
            edge_cards: put(device.upload(&plan.chance_cards))?,
            chance_nodes: put(device.upload(&plan.chance_nodes))?,
            fold_nodes: put(device.upload(&plan.fold_nodes))?,
            show_nodes: put(device.upload(&plan.show_nodes))?,
            node_player: put(device.upload(&plan.node_player))?,
            node_na: put(device.upload(&plan.node_na))?,
            node_data_off: put(device.upload(&plan.node_data_off))?,
            children_start: put(device.upload(&plan.node_children_start))?,
            children: put(device.upload(&spot.tree.children))?,
            cdiv: put(device.upload(&plan.node_cdiv))?,
            river_slot: put(device.upload(&plan.node_river_slot))?,
            cc_start: put(device.upload(&plan.cc_start))?,
            cc_count: put(device.upload(&plan.cc_count))?,
            cc_card: put(device.upload(&plan.cc_card))?,
            cc_child: put(device.upload(&plan.cc_child))?,
            cc_perm: put(device.upload(&plan.cc_perm))?,
            cfv_slot: put(device.upload(&plan.cfv_slot))?,
            nh: [nh[0] as u32, nh[1] as u32],
            nh_max: plan.nh_max as u32,
            ..Tables::default()
        };
        let mut lock_off = vec![-1i64; plan.num_nodes];
        let mut lock_sigma: Vec<f32> = Vec::new();
        for (&node, sigma) in &solver.locks {
            lock_off[node as usize] = lock_sigma.len() as i64;
            lock_sigma.extend_from_slice(sigma);
        }
        t.lock_off = put(device.upload(&lock_off))?;
        t.lock_sigma = put(device.upload(&lock_sigma))?;
        let win = put(device.upload(&plan.node_twin))?;
        let lose = put(device.upload(&plan.node_tlose))?;
        let tie = put(device.upload(&plan.node_ttie))?;
        for p in 0..2 {
            // with payouts (ICM) each player has a block of his own
            let block = (p * plan.payoff_stride * 4) as u64;
            t.twin[p] = win + block;
            t.tlose[p] = lose + block;
            t.ttie[p] = tie + block;
            t.hand_perm[p] = put(device.upload(&plan.hand_perm_flat[p]))?;
            t.rsrc[p] = put(device.upload(&plan.reach_slot[p]))?;
            t.c1[p] = put(device.upload(&plan.hand_c1[p]))?;
            t.c2[p] = put(device.upload(&plan.hand_c2[p]))?;
            t.mask[p] = put(device.upload(&plan.hand_mask[p]))?;
            t.same[p] = put(device.upload(&plan.same_combo[p]))?;
            t.weights[p] = put(device.upload(&plan.weights[p]))?;
            let (off, idx) = hands_by_card(&plan.hand_mask[p]);
            t.fold_off[p] = put(device.upload(&off))?;
            t.fold_idx[p] = put(device.upload(&idx))?;
            let r = RiverTables::new(&plan, p);
            t.riv_cnt[p] = put(device.upload(&plan.riv_cnt[p]))?;
            t.riv_idx[p] = put(device.upload(&r.idx))?;
            t.riv_rank[p] = put(device.upload(&r.rank))?;
            t.riv_bounds[p] = put(device.upload(&r.bounds))?;
            t.riv_card_off[p] = put(device.upload(&r.card_off))?;
            t.riv_card_hand[p] = put(device.upload(&r.card_hand))?;
            if let Some(prize) = prize {
                let z = PrizeTables::new(&plan, prize, p);
                t.sevens[p] = put(device.upload(&z.sevens))?;
                t.fold_sevens[p] = put(device.upload(&z.fold))?;
                t.show_sevens[p] = put(device.upload(&z.show))?;
                (t.gain, t.pay) = (prize.gain as f32, prize.pay as f32);
            }
        }

        // a decision with one action has no entries in the arenas
        let active: Vec<u32> = plan
            .action_nodes
            .iter()
            .copied()
            .filter(|&n| plan.node_data_off[n as usize] != NO_DATA)
            .collect();
        let arena = |p: usize, stores: &[Store; 2]| -> Result<Buf, String> {
            let buf = device.zeroed::<f32>(plan.arena_elements[p])?;
            read_arena(solver, &stores[p], p, &active, &plan.node_data_off, &buf);
            Ok(buf)
        };
        let regrets = [arena(0, &solver.regrets)?, arena(1, &solver.regrets)?];
        let strat = [arena(0, &solver.strat)?, arena(1, &solver.strat)?];
        let mut work = Vec::new();
        for p in 0..2 {
            t.regrets[p] = regrets[p].address();
            t.strat[p] = strat[p].address();
            let reach = device.zeroed::<f32>(plan.reach_blocks[p] * nh[p])?;
            t.reach[p] = reach.address();
            work.push(reach);
        }
        let cfv = device.zeroed::<f32>(plan.cfv_blocks * plan.nh_max)?;
        t.cfv = cfv.address();
        work.push(cfv);
        let roots = device.zeroed::<f32>(4 * plan.nh_max)?;
        t.roots = roots.address();

        let general_sum = spot.tree.config.general_sum();
        let mut round = Vec::new();
        push_down(&mut round, &levels, [true, true], 0);
        push_up(&mut round, &levels, 0, None);
        // player 0's update moved only his strategy: player 1's reaches stand
        push_down(&mut round, &levels, [true, false], 0);
        push_up(&mut round, &levels, 1, None);
        let mut evaluation = Vec::new();
        push_down(&mut evaluation, &levels, [true, true], 1);
        for p in 0..2 {
            for mode in 0..if general_sum { 2 } else { 1 } {
                push_up(&mut evaluation, &levels, p, Some(mode));
                evaluation.push(Op {
                    which: Which::CopyOut,
                    args: Args {
                        p: p as u32,
                        out: ((2 * p + mode as usize) * plan.nh_max) as u32,
                        ..Args::default()
                    },
                    count: 1,
                    barrier: true,
                });
            }
        }

        Ok(MetalSolver {
            device,
            kernels,
            fixed,
            regrets,
            strat,
            work,
            roots,
            tables: t,
            data_off: plan.node_data_off,
            active,
            round,
            evaluation,
            general_sum,
            iso_active: plan.iso_active,
            pending: Vec::new(),
            failed: None,
            iteration: solver.iteration,
            regrets_ahead: solver.regrets_ahead,
            algo: solver.algo,
            board_cards: spot.board.len(),
            bytes,
        })
    }

    /// Bytes of GPU buffers the solve holds.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Queue one round (both players' updates).
    pub fn iterate(&mut self) -> Result<(), String> {
        self.iteration += 1;
        let d = Discounts::for_solve(self.algo, self.board_cards, self.iteration).regrets_ahead(
            self.algo,
            self.iteration,
            self.regrets_ahead,
        );
        self.submit(false, d)
    }

    /// Wait for everything queued.
    pub fn synchronize(&mut self) -> Result<(), String> {
        self.wait_for(0)
    }

    /// Wait until `left` command buffers are in flight. After a failure every
    /// later call fails too, so no half round ever reaches the CPU solver.
    fn wait_for(&mut self, left: usize) -> Result<(), String> {
        while self.pending.len() > left {
            if let Err(e) = self.pending.remove(0).wait() {
                self.failed.get_or_insert(e);
            }
        }
        self.failed.clone().map_or(Ok(()), Err)
    }

    fn submit(&mut self, evaluation: bool, d: Discounts) -> Result<(), String> {
        let ops = if evaluation {
            &self.evaluation
        } else {
            &self.round
        };
        let nh = self.tables.nh;
        let written: Vec<&Buf> = self
            .regrets
            .iter()
            .chain(&self.strat)
            .chain(&self.work)
            .chain([&self.roots])
            .collect();
        let fixed: Vec<&Buf> = self.fixed.iter().collect();
        let mut i = 0;
        let mut done = 0u32; // nodes of ops[i] already sent
        while i < ops.len() {
            let mut left = BUFFER_WORK;
            let mut enc = self.device.encoder(&self.tables, &fixed, &written)?;
            while i < ops.len() && left > 0 {
                let op = &ops[i];
                let hands = nh[0].max(nh[1]) as u64;
                let each = (op.which.cost() * hands).max(1);
                let fit = (left / each).clamp(1, u32::MAX as u64) as u32;
                let count = (op.count - done).min(fit);
                let kernel = &self.kernels[op.which as usize];
                let mut args = op.args;
                args.start += done;
                (args.pos, args.neg, args.strat) = (d.pos, d.neg, d.strat);
                let shared = shared_memory(op.which, nh[1 - op.args.p as usize] as usize);
                enc.dispatch(kernel, &args, count as usize, &shared);
                left = left.saturating_sub(count as u64 * each);
                done += count;
                if done == op.count {
                    if op.barrier {
                        enc.barrier();
                    }
                    i += 1;
                    done = 0;
                }
            }
            self.pending.push(enc.commit());
        }
        self.wait_for(MAX_PENDING)
    }

    /// Exploitability of the average strategy in chips, as
    /// `Solver::exploitability` measures it.
    pub fn exploitability(&mut self, solver: &Solver) -> Result<f64, String> {
        let denom = solver.pair_weight_sum();
        if denom <= 0.0 {
            return Ok(f64::NAN);
        }
        let none = Discounts {
            pos: 0.0,
            neg: 0.0,
            strat: 0.0,
        };
        self.submit(true, none)?;
        self.synchronize()?;
        // SAFETY: nothing is queued any more.
        let roots = unsafe { self.roots.slice::<f32>() };
        let value = |p: usize, mode: usize| -> f64 {
            let off = (2 * p + mode) * self.tables.nh_max as usize;
            let w = &solver.spot.weights[p];
            w.iter()
                .zip(&roots[off..])
                .map(|(&w, &v)| w as f64 * v as f64)
                .sum::<f64>()
                / denom
        };
        let gain = if self.general_sum {
            ((value(0, 0) - value(0, 1)) + (value(1, 0) - value(1, 1))) / 2.0
        } else {
            (value(0, 0) + value(1, 0)) / 2.0
        };
        // Rounding can make a hair less than nothing of a play that nobody can
        // improve on, and the server says "stopped" with a number under zero.
        Ok(if gain < 0.0 { 0.0 } else { gain })
    }

    /// Copy regrets and averages into the CPU solver.
    pub fn sync_to_cpu(&mut self, solver: &mut Solver) -> Result<(), String> {
        self.synchronize()?;
        for p in 0..2 {
            for (store, buf) in [
                (&solver.regrets[p], &self.regrets[p]),
                (&solver.strat[p], &self.strat[p]),
            ] {
                // SAFETY: nothing is queued any more.
                let data = unsafe { buf.slice::<f32>() };
                let nh = solver.spot.hands[p].len();
                self.active.par_iter().for_each(|&n| {
                    let node = &solver.spot.tree.nodes[n as usize];
                    if node.player as usize != p {
                        return;
                    }
                    let len = node.num_children as usize * nh;
                    let from = self.data_off[n as usize] as usize;
                    // SAFETY: every node in `active` has entries of its own.
                    unsafe { store.write_f32(n, node.data_offset, len, &data[from..from + len]) };
                });
            }
        }
        solver.iteration = self.iteration;
        if self.iso_active {
            solver.mark_sym_dirty();
        }
        Ok(())
    }
}

/// Bytes of threadgroup memory a kernel wants, by index. At most 14 KB: a
/// river leaves 1081 hands.
fn shared_memory(which: Which, nh_o: usize) -> Vec<usize> {
    match which {
        Which::Fold => vec![52 * 4],
        Which::Show => vec![nh_o * 4, nh_o * 8, 52 * 4, GROUP * 4],
        _ => Vec::new(),
    }
}

fn list(ops: &mut Vec<Op>, which: Which, span: (u32, u32), p: usize, mode: u32) {
    if span.1 > 0 {
        ops.push(Op {
            which,
            args: Args {
                start: span.0,
                p: p as u32,
                mode,
                ..Args::default()
            },
            count: span.1,
            barrier: false,
        });
    }
}

fn end_level(ops: &mut [Op]) {
    if let Some(last) = ops.last_mut() {
        last.barrier = true;
    }
}

/// Reaches from the root down, for the players in `who`. `mode` 1 plays the
/// average strategies, 0 the current ones.
fn push_down(ops: &mut Vec<Op>, levels: &[Level], who: [bool; 2], mode: u32) {
    let players = || (0..2).filter(|&p| who[p]);
    for p in players() {
        list(ops, Which::CopyRoot, (0, 1), p, 0);
    }
    end_level(ops);
    for level in levels {
        for p in players() {
            list(ops, Which::DownAction, level.action[p], p, mode);
            list(ops, Which::DownChance, level.edge, p, 0);
        }
        end_level(ops);
    }
}

/// Values from the leaves up for traverser `p`: a CFR update, or evaluation
/// `eval` (0 best response, 1 average). Every leaf has a value slot of its
/// own, so all of them go first, whatever their level.
fn push_up(ops: &mut Vec<Op>, levels: &[Level], p: usize, eval: Option<u32>) {
    if eval != Some(1) {
        // (the average follows the best response and reads the same leaves)
        for level in levels {
            list(ops, Which::Show, level.show, p, 0);
            list(ops, Which::Fold, level.fold, p, 0);
        }
        end_level(ops);
    }
    for level in levels.iter().rev() {
        list(ops, Which::Chance, level.chance, p, 0);
        list(ops, Which::Sum, level.action[1 - p], p, 0);
        match eval {
            None => list(ops, Which::Learn, level.action[p], p, 0),
            Some(mode) => list(ops, Which::Eval, level.action[p], p, mode),
        }
        end_level(ops);
    }
}

/// For each card the hands that hold it: 53 offsets and the hands.
fn hands_by_card(masks: &[u64]) -> (Vec<u32>, Vec<u32>) {
    let (mut off, mut idx) = (vec![0u32], Vec::new());
    for card in 0..52 {
        idx.extend((0..masks.len() as u32).filter(|&i| masks[i as usize] >> card & 1 == 1));
        off.push(idx.len() as u32);
    }
    (off, idx)
}

/// Bytes of GPU buffers a solve laid out as `plan` holds.
fn buffer_bytes(plan: &GpuPlan, solver: &Solver) -> u64 {
    let arenas = 2 * (plan.arena_elements[0] + plan.arena_elements[1]) as u64 * 4;
    let locks: u64 = solver.locks.values().map(|s| s.len() as u64 * 4).sum();
    let prize = solver.spot.prize.as_ref().filter(|z| z.in_play());
    let prizes = prize.map_or(0, |_| prize_bytes(plan));
    arenas + plan.staging_bytes() + river_bytes(plan) + plan.table_bytes() + locks + prizes
}

/// Bytes of the padded river tables beyond what `GpuPlan::table_bytes` counts.
fn river_bytes(plan: &GpuPlan) -> u64 {
    let padded = |p: usize| (plan.num_slots * plan.nh[p] * 5) as u64 * 4;
    padded(0) + padded(1)
}

impl Drop for MetalSolver {
    fn drop(&mut self) {
        *GONE.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
    }
}

/// The plan's river tables with one stride per river.
struct RiverTables {
    /// nh per river: the sorted hands, then those the board blocks.
    idx: Vec<u32>,
    rank: Vec<u32>,
    bounds: Vec<u32>,
    /// 53 per river, counted from the river's own start.
    card_off: Vec<u32>,
    /// 2 * nh per river: each card's hands (not positions), weakest first.
    card_hand: Vec<u32>,
}

impl RiverTables {
    fn new(plan: &GpuPlan, p: usize) -> RiverTables {
        let nh = plan.nh[p];
        let slots = plan.num_slots;
        let mut r = RiverTables {
            idx: Vec::with_capacity(slots * nh),
            rank: vec![0; slots * nh],
            bounds: vec![0; slots * nh],
            card_off: Vec::with_capacity(slots * 53),
            card_hand: vec![0; slots * 2 * nh],
        };
        for s in 0..slots {
            let (off, cnt) = (plan.riv_off[p][s] as usize, plan.riv_cnt[p][s] as usize);
            let sorted = &plan.riv_sorted_idx[p][off..off + cnt];
            let mut blocked = vec![true; nh];
            for &i in sorted {
                blocked[i as usize] = false;
            }
            r.idx.extend(sorted);
            r.idx
                .extend((0..nh as u32).filter(|&i| blocked[i as usize]));
            r.rank[s * nh..][..cnt].copy_from_slice(&plan.riv_rank_bounds[p][off..off + cnt]);
            r.bounds[s * nh..][..cnt].copy_from_slice(&plan.riv_card_bounds[p][off..off + cnt]);
            let cards = &plan.riv_card_off[p][s * 53..(s + 1) * 53];
            r.card_off.extend(cards.iter().map(|&c| c - cards[0]));
            let pos = &plan.riv_card_pos[p][cards[0] as usize..cards[52] as usize];
            for (to, &k) in r.card_hand[s * 2 * nh..].iter_mut().zip(pos) {
                *to = sorted[k as usize];
            }
        }
        r
    }
}

/// Who wins the seven-deuce prize from whom: a word for each hand of a player,
/// with a bit for each 7-2 of the other player that beats it, and `OWN` when the
/// hand wins the prize itself.
struct PrizeTables {
    /// The other player's 7-2s in the order of their bits, then zeros up to 16.
    sevens: Vec<u32>,
    /// nh, for a fold: every 7-2 that can be out there beside the hand.
    fold: Vec<u32>,
    /// nh per river, in the order of `RiverTables::idx`: those that are better.
    show: Vec<u32>,
}

/// As in kernels.metal.
const OWN: u32 = 1 << 16;

impl PrizeTables {
    fn new(plan: &GpuPlan, prize: &HandPrize, p: usize) -> PrizeTables {
        let (o, nh) = (1 - p, plan.nh[p]);
        let mut sevens: Vec<u32> = prize.hands[o].iter().map(|&j| j as u32).collect();
        let fold: Vec<u32> = (0..nh)
            .map(|i| {
                let mut word = if prize.wins[p][i] { OWN } else { 0 };
                for (bit, &j) in sevens.iter().enumerate() {
                    if plan.hand_mask[p][i] & plan.hand_mask[o][j as usize] == 0 {
                        word |= 1 << bit;
                    }
                }
                word
            })
            .collect();
        let mut show = vec![0; plan.num_slots * nh];
        for (s, words) in show.chunks_mut(nh).enumerate() {
            let sorted = |p: usize| {
                let (off, cnt) = (plan.riv_off[p][s] as usize, plan.riv_cnt[p][s] as usize);
                off..off + cnt
            };
            let theirs = &plan.riv_sorted_idx[o][sorted(o)];
            for (bit, seven) in sevens.iter().enumerate() {
                // (it is not among them when the board has one of its cards)
                if let Some(at) = theirs.iter().position(|j| j == seven) {
                    let weaker = plan.riv_rank_bounds[o][sorted(o)][at] & 0xffff;
                    for word in &mut words[..weaker as usize] {
                        *word |= 1 << bit;
                    }
                }
            }
            for (word, &i) in words.iter_mut().zip(&plan.riv_sorted_idx[p][sorted(p)]) {
                *word = (*word | OWN) & fold[i as usize];
            }
        }
        sevens.resize(16, 0);
        PrizeTables { sevens, fold, show }
    }
}

/// Bytes of the `PrizeTables` of both players.
fn prize_bytes(plan: &GpuPlan) -> u64 {
    let words = |p: usize| 16 + plan.nh[p] * (1 + plan.num_slots);
    (words(0) + words(1)) as u64 * 4
}

/// Fill a GPU arena from the CPU solver's store.
fn read_arena(solver: &Solver, store: &Store, p: usize, nodes: &[u32], off: &[u64], to: &Buf) {
    if store.is_blank() {
        return;
    }
    let nh = solver.spot.hands[p].len();
    nodes.par_iter().for_each(|&n| {
        let node = &solver.spot.tree.nodes[n as usize];
        debug_assert_eq!(node.kind, KIND_ACTION);
        if node.player as usize != p {
            return;
        }
        let len = node.num_children as usize * nh;
        // SAFETY: every node in `nodes` has entries of its own in both.
        unsafe {
            let out = to.part::<f32>(off[n as usize] as usize, len);
            store.read_f32(n, node.data_offset, len, out);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Room that grows by one with every look.
    fn growing() -> impl FnMut() -> Option<u64> {
        let mut n = 0;
        move || {
            n += 1;
            Some(n)
        }
    }

    /// The CPU's copy counts only until it is in memory. After a lock a solve
    /// begins again at round `WARM_CLOCK`, as young as one that has just been
    /// made, and has its arenas there.
    #[test]
    fn a_solve_that_starts_anew_has_its_memory_already() {
        let any = "22+,A2+,K2+,Q2+,J2+,T2+,92+,82+,72+,62+,52+,42+,32";
        let config = crate::SpotConfig {
            board: "Ks7h2d9c".into(),
            range_oop: any.into(),
            range_ip: any.into(),
            tree: crate::TreeConfig {
                starting_pot: 60.0,
                effective_stack: 200.0,
                add_allin: true,
                ..Default::default()
            },
        };
        let mut s = Solver::new(std::sync::Arc::new(Spot::new(config).unwrap()));
        assert!(s.arena_bytes() > 1 << 20);
        // the first thing a GPU's solver does with them (`read_arena`)
        assert!(s.regrets.iter().chain(&s.strat).all(Store::is_blank));
        assert_eq!(copy_to_come(&s), 0);
        for _ in 0..=crate::warm::WARM_CLOCK {
            s.iterate();
        }
        let freeze = crate::LockMode::Freeze;
        s.lock_node(&[], freeze, "root".into()).unwrap();
        s.restart_after_locks(s.iteration);
        assert_eq!(s.iteration, crate::warm::WARM_CLOCK);
        assert_eq!(copy_to_come(&s), 0);
    }

    #[test]
    fn the_memory_of_the_solver_before_is_waited_for() {
        let now = Some(Instant::now());
        assert_eq!(room_for(3, now, growing()), Some(3));
        // nothing to wait for: what there is counts
        assert_eq!(room_for(3, None, growing()), Some(1));
        let long_ago = Instant::now().checked_sub(SETTLED * 2);
        assert_eq!(room_for(3, long_ago, growing()), Some(1));
        assert_eq!(room_for(3, now, || None), None);
        // it ends when the memory does not come back
        let t = Instant::now();
        assert_eq!(room_for(3, now, || Some(2)), Some(2));
        assert!(t.elapsed() < SETTLED * 2);
    }
}
