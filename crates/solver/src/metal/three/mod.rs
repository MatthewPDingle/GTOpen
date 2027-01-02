//! Three-player postflop solving on an Apple silicon GPU: the same rounds as
//! `MwSolver`, level by level over lists of work (`plan`) with tables of hands
//! (`hands`, `showdowns`). What it does not cover or has no room for is refused
//! when a solver is made, so that the caller solves on the CPU; nothing is
//! approximated.
//!
//! A round is a traversal per player. Before each, only the reaches of the
//! player whose decisions changed last are worked out again. Then come all
//! leaves of the traverser, by far the most work, and the values from there up.
//! The work goes to the GPU in command buffers of bounded size: macOS stops one
//! that runs for seconds, the screen is drawn between them, and a round can be
//! given up there.

mod hands;
mod orders;
mod plan;
mod showdowns;

use std::{collections::HashMap, sync::Arc};

use rayon::prelude::*;

use self::{
    hands::{stride, HandTables, Mine},
    orders::{Orders, SIDES},
    plan::{Kind, Plan, Span, BATCH},
    showdowns::{Ones, River, Twos},
};
use super::device::{Buf, Device, Encoder, Kernel, Pending};
use crate::{
    cfr::{Algorithm, Discounts},
    multiway::{
        game::{MwSize, MwSpot},
        solver::{Dealt, MwProgress, MwSolver},
        tree::{KIND_ACTION, KIND_CHANCE, NP},
    },
    store::Store,
};

const SOURCE: &str = concat!(include_str!("kernels.metal"), include_str!("leaves.metal"));

/// With the kernels for prizes, which a solve for chips need not wait for.
const WITH_PRIZES: &str = concat!(
    include_str!("kernels.metal"),
    include_str!("leaves.metal"),
    include_str!("orders.metal")
);

/// Lanes of an Apple simdgroup. The tables of the leaf kernels count on them.
const LANES: usize = 32;

/// Work one command buffer may hold (`Op::cost`): about 7 ms on an M1 Max, four
/// times that on the smallest M1.
const BUFFER_WORK: u64 = 200_000_000;

/// Command buffers in flight before the caller waits for the oldest: what a
/// round given up still has to wait for.
const MAX_PENDING: usize = 8;

/// The least a round has to walk (`walked_entries`) for the GPU to
/// solve it. On an M1 Max a river of 7,000 takes as long on either, and one of
/// 55,000 a quarter of the time (one core of the CPU solves a river). But the
/// first solve of a session waits up to half a second for the kernels to be
/// compiled, more than any of these takes. `metal_three_bench` measures it.
const WORTHWHILE: f64 = 100_000.0;

/// `Tables` in kernels.metal, field for field: GPU addresses, then sizes.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Tables {
    of: [u64; NP],
    rows: [u64; NP],
    row_fours: [u64; NP],
    swaps: [u64; NP],
    weights: [u64; NP],
    holders: [u64; NP],
    holder_fours: [u64; NP],
    mine: [u64; NP],
    crossed: [u64; NP],
    relations: [u64; NP],
    firsts: [u64; NP],
    river_mirror: u64,
    one_at: u64,
    one_rows: u64,
    one_walk: u64,
    one_slots: u64,
    one_lists: u64,
    one_hands: u64,
    two_at: u64,
    two_rows: u64,
    two_places: u64,
    two_moves: u64,
    two_same: u64,
    two_slots: u64,
    two_hands: u64,
    two_holdings: u64,
    order_at: u64,
    order_rows: u64,
    order_walk: u64,
    order_hands: u64,
    order_cards: u64,
    order_ranks: u64,
    order_steps: u64,
    order_holdings: u64,
    order_slots: u64,
    order_mine: u64,
    order_ahead: [[u64; NP]; SIDES + 1],
    acts: [u64; NP],
    falls: [u64; NP],
    sums: [u64; NP],
    deals: [u64; NP],
    leaves: [u64; NP],
    batches: [u64; NP],
    payoffs: u64,
    deal: u64,
    locks: u64,
    reach: [u64; NP],
    regrets: [u64; NP],
    played: [u64; NP],
    values: u64,
    roots: u64,
    hands: [u32; NP],
    pairs: [u32; NP],
    one_room: [[u32; 3]; NP],
    two_room: [[u32; 3]; NP],
    order_room: [[u32; 3]; NP],
    cards: u32,
}

/// `Args` in kernels.metal.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
struct Args {
    start: u32,
    p: u32,
    mode: u32,
    side: u32,
    out: u32,
    pos: f32,
    neg: f32,
    strat: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Which {
    CopyRoot,
    DownAct,
    DownFall,
    Mass,
    HeadsUp,
    OnePot,
    Table,
    SideInOrder,
    AllInOrder,
    Deal,
    Sum,
    Learn,
    Eval,
    CopyOut,
}

impl Which {
    fn name(self) -> &'static str {
        match self {
            Which::CopyRoot => "copy_root",
            Which::DownAct => "down_act",
            Which::DownFall => "down_fall",
            Which::Mass => "mass",
            Which::HeadsUp => "heads_up",
            Which::OnePot => "one_pot",
            Which::Table => "payoff_table",
            Which::SideInOrder => "side_in_order",
            Which::AllInOrder => "all_in_order",
            Which::Deal => "up_deal",
            Which::Sum => "up_sum",
            Which::Learn => "up_learn",
            Which::Eval => "up_eval",
            Which::CopyOut => "copy_out",
        }
    }

    /// Threads that share an entry of a list, or the leaves of a threadgroup.
    fn group(self) -> usize {
        match self {
            Which::Mass => 128,
            Which::HeadsUp => 192,
            Which::OnePot | Which::Table | Which::SideInOrder | Which::AllInOrder => 256,
            Which::Deal => 512,
            _ => 128,
        }
    }

    /// Rough cost of a hand in an entry of a list, only to cut command buffers.
    fn cost(self) -> u64 {
        let leaves = BATCH as u64;
        match self {
            Which::Mass => leaves,
            Which::HeadsUp => 3 * leaves,
            Which::OnePot => 5 * leaves,
            Which::Table => 12 * leaves,
            Which::SideInOrder | Which::AllInOrder => 6 * leaves,
            Which::Learn => 4,
            Which::Deal => 25,
            _ => 1,
        }
    }
}

/// One dispatch: `count` entries of a list from `args.start`.
#[derive(Clone, Copy, Debug)]
struct Op {
    /// Which of `MwMetalSolver::kernels`.
    kernel: usize,
    args: Args,
    count: u32,
    /// Threadgroups an entry takes, and their memory in bytes.
    groups: u32,
    shared: usize,
    /// Of an entry.
    cost: u64,
    /// What comes after may read what this one (and those before) wrote.
    barrier: bool,
}

pub struct MwMetalSolver {
    spot: Arc<MwSpot>,
    device: Device,
    kernels: Vec<Kernel>,
    /// The tables, kept alive for the addresses in `tables`.
    fixed: Vec<Buf>,
    regrets: [Buf; NP],
    played: [Buf; NP],
    /// By player the reaches, then the values.
    work: Vec<Buf>,
    roots: Buf,
    tables: Tables,
    /// The decisions walked, by player: node, and where its entries start.
    decisions: [Vec<(u32, u64)>; NP],
    /// The reaches of all players, and of the one whose decisions change last
    /// in a round.
    fresh: Arc<[Op]>,
    last: Arc<[Op]>,
    round: Arc<[Op]>,
    evaluation: Arc<[Op]>,
    /// The reaches are those a round leaves: only the last player's are old.
    current: bool,
    pending: Vec<Pending>,
    /// A command buffer failed: what the arenas hold is not a solve any more.
    failed: Option<String>,
    pub iteration: u32,
    regrets_ahead: u32,
    algo: Algorithm,
    mirrored: bool,
    bytes: u64,
}

/// Asked now and then whether to leave what is being worked out.
type Quit<'a> = &'a (dyn Fn() -> bool + Sync);

/// Every player's value and best-response gain in chips.
type Worth = ([f64; NP], [f64; NP]);

/// How big a round of this solve is: strategy entries (a hand and an action),
/// without the turns and rivers that are only suit twins of others.
pub fn walked_entries(spot: &MwSpot) -> f64 {
    let entries: u64 = spot.tree.data_size.iter().sum();
    entries as f64 * walked_share(spot, 5 - spot.board.len())
}

/// The share of the ways to deal this many cards that a round walks.
fn walked_share(spot: &MwSpot, cards: usize) -> f64 {
    let left = 52 - spot.board.len();
    let all: usize = (left - cards + 1..=left).product();
    walked_deals(spot, cards).len() as f64 / all as f64
}

/// The ways to deal this many cards that a round walks: the others are suit
/// twins of these.
fn walked_deals(spot: &MwSpot, cards: usize) -> Vec<Dealt> {
    let mut deals = vec![Dealt::default()];
    for _ in 0..cards {
        let more = |dealt: &Dealt| {
            let (dealt, valid) = (*dealt, spot.perms_fixing(dealt.as_slice()));
            (0..52u8)
                .filter(|&c| spot.board_mask & (1 << c) == 0 && !dealt.contains(c))
                .filter(|&c| spot.card_rep(c, &valid).0 == c)
                .map(|c| dealt.push(c))
                .collect::<Vec<_>>()
        };
        deals = deals.iter().flat_map(more).collect();
    }
    deals
}

/// Whether a tree is big enough for the GPU to be the faster engine.
pub fn worthwhile(spot: &MwSpot) -> bool {
    walked_entries(spot) >= WORTHWHILE
}

/// Whether there is room for a solve of this spot now or in a moment, `copy`
/// bytes of the CPU's solver still to be written beside it.
pub fn fits(spot: &MwSpot, copy: u64) -> bool {
    let need = estimate(spot);
    super::room_beside(copy, need).is_some_and(|room| need <= room)
}

/// What can be said of `fits` before the spot is built, from its size: whether
/// there is room for the numbers of the hands alone and the CPU's copy of them.
pub fn may_fit(size: &MwSize) -> bool {
    let need = 8 * size.swept;
    super::room_beside(4 * size.entries, need).is_some_and(|room| need <= room)
}

/// About how many bytes of GPU buffers a solve of this spot takes (`bytes`),
/// told before anything is made for it.
pub fn estimate(spot: &MwSpot) -> u64 {
    let n = by_player(|p| stride(spot.hands[p].len()) as f64);
    // the share of the nodes that is walked, by how many cards were dealt
    let runouts = 5 - spot.board.len();
    let share: Vec<f64> = (0..=runouts).map(|n| walked_share(spot, n)).collect();
    let (mut entries, mut reach, mut rows) = (0.0, 0.0, [0.0; NP]);
    for node in &spot.tree.nodes {
        let cards = (node.street - spot.tree.root_street) as usize;
        let kids = match node.kind {
            KIND_ACTION => node.num_children as f64 * share[cards],
            KIND_CHANCE => (52 - spot.board.len() - (cards - 1)) as f64 * share[cards],
            _ => continue,
        };
        if node.kind == KIND_ACTION {
            entries += kids * n[node.player as usize];
            reach += kids * n[node.player as usize];
        } else {
            reach += kids * n.iter().sum::<f64>();
        }
        for (p, rows) in rows.iter_mut().enumerate() {
            if node.live & (1 << p) != 0 || spot.icm.is_some() {
                *rows += kids;
            }
        }
    }
    let values = (0..NP).map(|p| rows[p] * n[p]).fold(0.0, f64::max);
    let lists = 24.0 * rows.iter().sum::<f64>();
    // any river's tables are about as long as any other's
    let mut boards: Vec<usize> = (walked_deals(spot, runouts).iter())
        .map(|dealt| spot.river.key(dealt.as_slice()))
        .collect();
    boards.sort_unstable();
    boards.dedup();
    let hands = HandTables::new(spot);
    let mine = by_player(|p| hands.mine(spot, p, &None));
    let dealt: Vec<u8> = hands.live[..runouts].to_vec();
    let river = River::new(spot, &hands, spot.river.get(&dealt), &mine);
    let tables = boards.len() as f64 * river.bytes() as f64;
    (4.0 * (2.0 * entries + reach + values) + lists + tables) as u64
}

impl MwMetalSolver {
    /// Why this solve needs the CPU engine, if it does. (`new` may still find
    /// that the ranges are too wide.)
    pub fn unsupported(solver: &MwSolver) -> Option<&'static str> {
        (solver.algo == Algorithm::PcfrPlus).then_some("pcfr+ runs on the CPU only")
    }

    pub fn new(solver: &MwSolver) -> Result<MwMetalSolver, String> {
        MwMetalSolver::with_budget(solver, u64::MAX)
    }

    /// The solver of a solve in the app: as `new`, within the memory that is
    /// free now or in a moment (`MetalSolver::for_solve`).
    pub fn for_solve(solver: &MwSolver) -> Result<MwMetalSolver, String> {
        let copy = super::copy_to_come(&solver.regrets, &solver.strat);
        MwMetalSolver::within(solver, |need| super::room_beside(copy, need))
    }

    /// Refuses a solve that needs more than `budget` bytes of GPU buffers, or
    /// more than macOS recommends for this machine.
    pub fn with_budget(solver: &MwSolver, budget: u64) -> Result<MwMetalSolver, String> {
        MwMetalSolver::within(solver, |_| Some(budget))
    }

    /// `room`: how many bytes the solve may take, given how many it needs.
    fn within(
        solver: &MwSolver,
        room: impl FnOnce(u64) -> Option<u64>,
    ) -> Result<MwMetalSolver, String> {
        if let Some(why) = MwMetalSolver::unsupported(solver) {
            return Err(why.into());
        }
        let spot = &*solver.spot;
        let source = if spot.icm.is_some() {
            WITH_PRIZES
        } else {
            SOURCE
        };
        let device = Device::open(source)?;
        let hands = HandTables::new(spot);
        let (mut lock_at, mut locks) = (HashMap::new(), Vec::new());
        for (&node, sigma) in &solver.locks {
            lock_at.insert(node, locks.len() as u32);
            let p = spot.tree.nodes[node as usize].player as usize;
            for row in sigma.chunks_exact(spot.hands[p].len()) {
                locks.extend(row);
                locks.resize(locks.len().next_multiple_of(4), 0f32);
            }
        }
        let plan = Plan::new(spot, solver.use_isomorphism, &lock_at, &hands);
        let lookup = Lookup::new(spot, &hands, &plan);

        let n = by_player(|p| stride(spot.hands[p].len()));
        let most = n.into_iter().max().unwrap();
        let reach = by_player(|p| plan.reach_rows[p] * n[p]);
        let values = by_player(|p| plan.value_rows[p] * n[p]);
        let values = values.into_iter().max().unwrap();
        let roots = 2 * NP * most;
        let entries: usize = plan.entries.iter().sum();
        let numbers = 2 * entries + reach.iter().sum::<usize>() + values + roots;
        let mut bytes = 4 * numbers as u64;
        // once to see how much there is, once to do it
        lookup.lay_out(spot, &hands, &plan, &locks, &mut |data| {
            bytes += data.len() as u64;
            Ok(0)
        })?;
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
        let mut fixed: Vec<Buf> = Vec::new();
        let mut t = lookup.lay_out(spot, &hands, &plan, &locks, &mut |data| {
            let buf = device.upload(data)?;
            let address = buf.address();
            fixed.push(buf);
            Ok(address)
        })?;

        let arenas = |stores: &[Store; NP]| -> Result<[Buf; NP], String> {
            let arena = |p: usize| {
                let buf = device.zeroed::<f32>(plan.entries[p])?;
                read_arena(spot, &stores[p], p, &plan.decisions[p], &buf);
                Ok::<Buf, String>(buf)
            };
            Ok([arena(0)?, arena(1)?, arena(2)?])
        };
        let regrets = arenas(&solver.regrets)?;
        let played = arenas(&solver.strat)?;
        let mut work = Vec::new();
        for len in reach.into_iter().chain([values]) {
            work.push(device.zeroed::<f32>(len)?);
        }
        let roots = device.zeroed::<f32>(roots)?;
        t.regrets = by_player(|p| regrets[p].address());
        t.played = by_player(|p| played[p].address());
        t.reach = by_player(|p| work[p].address());
        t.values = work[NP].address();
        t.roots = roots.address();

        let mut ops = Ops {
            device: &device,
            plan: &plan,
            tables: &t,
            kernels: Vec::new(),
            made: HashMap::new(),
        };
        // (a player who is out before the tree begins learns nothing in it)
        let players: Vec<usize> = (0..NP)
            .filter(|&p| spot.tree.nodes[0].live & (1 << p) != 0)
            .collect();
        let mut round = Vec::new();
        for (i, &p) in players.iter().enumerate() {
            if i > 0 {
                ops.down(&mut round, &[players[i - 1]], 0)?;
            }
            ops.leaves(&mut round, p)?;
            ops.up(&mut round, p, None)?;
        }
        let mut evaluation = Vec::new();
        ops.down(&mut evaluation, &[0, 1, 2], 1)?;
        for p in 0..NP {
            ops.leaves(&mut evaluation, p)?;
            for mode in 0..2 {
                ops.up(&mut evaluation, p, Some(mode))?;
                ops.list(&mut evaluation, Which::CopyOut, (0, 1), p, 0)?;
                let copy = evaluation.last_mut().unwrap();
                copy.args.out = ((2 * p + mode as usize) * most) as u32;
                copy.barrier = true;
            }
        }
        let (mut fresh, mut last) = (Vec::new(), Vec::new());
        ops.down(&mut fresh, &[0, 1, 2], 0)?;
        ops.down(&mut last, &players[players.len() - 1..], 0)?;

        let kernels = ops.kernels;
        let mirrored = solver.use_isomorphism && spot.suit_perms.len() > 1;
        let decisions = plan.decisions;
        Ok(MwMetalSolver {
            spot: solver.spot.clone(),
            device,
            kernels,
            fixed,
            regrets,
            played,
            work,
            roots,
            tables: t,
            decisions,
            fresh: fresh.into(),
            last: last.into(),
            round: round.into(),
            evaluation: evaluation.into(),
            current: false,
            pending: Vec::new(),
            failed: None,
            iteration: solver.iteration,
            regrets_ahead: solver.regrets_ahead,
            algo: solver.algo,
            mirrored,
            bytes,
        })
    }

    /// Bytes of GPU buffers the solve holds.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Queue one round (every player's update).
    pub fn iterate(&mut self) -> Result<(), String> {
        self.iterate_until(&|| false).map(|_| ())
    }

    /// `iterate`, given up as soon as `quit` says so: false when it was. Such a
    /// round is not counted (`MwSolver::iterate_until`).
    pub fn iterate_until(&mut self, quit: Quit) -> Result<bool, String> {
        let round = self.iteration + 1;
        let ahead = self.regrets_ahead;
        let d = Discounts::multiway(self.algo, NP, self.spot.board.len(), round, ahead);
        let down = if self.current {
            self.last.clone()
        } else {
            self.fresh.clone()
        };
        self.current = false;
        let ops = self.round.clone();
        if !(self.submit(&down, d, quit)? && self.submit(&ops, d, quit)?) {
            return Ok(false);
        }
        self.current = true;
        self.iteration = round;
        Ok(true)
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

    /// A command buffer that may use everything there is.
    fn encoder(&self) -> Result<Encoder, String> {
        let written: Vec<&Buf> = (self.regrets.iter())
            .chain(&self.played)
            .chain(&self.work)
            .chain([&self.roots])
            .collect();
        let fixed: Vec<&Buf> = self.fixed.iter().collect();
        self.device.encoder(&self.tables, &fixed, &written)
    }

    /// Queue `ops`, asking `quit` before each command buffer: false when it
    /// said so, and then the rest is left out.
    fn submit(&mut self, ops: &[Op], d: Discounts, quit: Quit) -> Result<bool, String> {
        let mut i = 0;
        let mut done = 0u32; // entries of ops[i] already sent
        while i < ops.len() {
            if quit() {
                return Ok(false);
            }
            let mut left = BUFFER_WORK;
            let mut enc = self.encoder()?;
            while i < ops.len() && left > 0 {
                let op = &ops[i];
                let fit = (left / op.cost).clamp(1, u32::MAX as u64) as u32;
                let count = (op.count - done).min(fit);
                let mut args = op.args;
                args.start += done;
                (args.pos, args.neg, args.strat) = (d.pos, d.neg, d.strat);
                let shared: &[usize] = match op.shared {
                    0 => &[],
                    _ => &[op.shared],
                };
                let groups = count as usize * op.groups as usize;
                enc.dispatch(&self.kernels[op.kernel], &args, groups, shared);
                left = left.saturating_sub(count as u64 * op.cost);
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
            self.wait_for(MAX_PENDING)?;
        }
        Ok(true)
    }

    /// The accuracy of the average strategies, as `MwSolver::exploitability`
    /// measures it.
    pub fn exploitability(&mut self) -> Result<Worth, String> {
        Ok(self.exploitability_until(&|| false)?.unwrap())
    }

    /// `exploitability`, or None when `quit` said so on the way.
    fn exploitability_until(&mut self, quit: Quit) -> Result<Option<Worth>, String> {
        let none = Discounts {
            pos: 0.0,
            neg: 0.0,
            strat: 0.0,
        };
        self.current = false;
        if !self.submit(&self.evaluation.clone(), none, quit)? {
            return Ok(None);
        }
        self.synchronize()?;
        // SAFETY: nothing is queued any more.
        let roots = unsafe { self.roots.slice::<f32>() };
        let most = roots.len() / (2 * NP);
        let denom = self.spot.root_triple_mass();
        let value = |p: usize, mode: usize| -> f64 {
            let row = &roots[(2 * p + mode) * most..];
            let each = self.spot.weights[p].iter().zip(row);
            each.map(|(&w, &v)| w as f64 * v as f64).sum::<f64>() / denom
        };
        let evs = by_player(|p| value(p, 1));
        let gaps = by_player(|p| (value(p, 0) - value(p, 1)).max(0.0));
        Ok(Some((evs, gaps)))
    }

    pub fn progress(&mut self, elapsed: f64) -> Result<MwProgress, String> {
        Ok(self.progress_until(elapsed, &|| false)?.unwrap())
    }

    /// `progress`, given up when `quit` says so (None then).
    pub fn progress_until(
        &mut self,
        elapsed: f64,
        quit: Quit,
    ) -> Result<Option<MwProgress>, String> {
        let measured = self.exploitability_until(quit)?;
        let pot = self.spot.tree.config.starting_pot;
        Ok(measured.map(|(evs, gaps)| MwProgress::new(self.iteration, evs, gaps, pot, elapsed)))
    }

    /// Copy regrets and averages into the CPU solver.
    pub fn sync_to_cpu(&mut self, solver: &mut MwSolver) -> Result<(), String> {
        self.synchronize()?;
        for p in 0..NP {
            let nh = self.spot.hands[p].len();
            for (store, buf) in [
                (&solver.regrets[p], &self.regrets[p]),
                (&solver.strat[p], &self.played[p]),
            ] {
                // SAFETY: nothing is queued any more.
                let data = unsafe { buf.slice::<f32>() };
                let copy = |all: &mut Vec<f32>, &(n, at): &(u32, u64)| {
                    let node = &self.spot.tree.nodes[n as usize];
                    let rows = data[at as usize..].chunks(stride(nh));
                    all.clear();
                    for row in rows.take(node.num_children as usize) {
                        all.extend(&row[..nh]);
                    }
                    // SAFETY: every node has entries of its own.
                    unsafe { store.write_f32(n, node.data_offset, all.len(), all) };
                };
                self.decisions[p].par_iter().for_each_init(Vec::new, copy);
            }
        }
        if self.iteration > solver.iteration {
            // the rounds since played what is locked now
            solver.accept_locks();
        }
        solver.iteration = self.iteration;
        if self.mirrored {
            solver.mark_sym_dirty();
        }
        Ok(())
    }
}

impl Drop for MwMetalSolver {
    fn drop(&mut self) {
        // (after a round given up: its buffers are in use until then)
        self.synchronize().ok();
        super::gone();
    }
}

fn by_player<T>(f: impl FnMut(usize) -> T) -> [T; NP] {
    std::array::from_fn(f)
}

/// Fill a GPU arena from the CPU solver's store.
fn read_arena(spot: &MwSpot, store: &Store, p: usize, decisions: &[(u32, u64)], to: &Buf) {
    if store.is_blank() {
        return;
    }
    let nh = spot.hands[p].len();
    let copy = |all: &mut Vec<f32>, &(n, at): &(u32, u64)| {
        let node = &spot.tree.nodes[n as usize];
        all.resize(node.num_children as usize * nh, 0.0);
        // SAFETY: every node has entries of its own in both.
        unsafe {
            store.read_f32(n, node.data_offset, all.len(), all);
            for (a, row) in all.chunks_exact(nh).enumerate() {
                to.part::<f32>(at as usize + a * stride(nh), nh)
                    .copy_from_slice(row);
            }
        }
    };
    decisions.par_iter().for_each_init(Vec::new, copy);
}

/// What the kernels look up that depends on the river or the mirror images.
struct Lookup {
    /// Per set of mirror images (`Plan::mirrors`), by traverser.
    mine: Vec<[Vec<Mine>; NP]>,
    /// By river, its mirror images.
    river_mirror: Vec<u32>,
    ones: Ones,
    twos: Twos,
    relations: [Vec<u16>; NP],
    orders: Orders,
    ahead: [[Vec<u8>; NP]; SIDES + 1],
}

impl Lookup {
    fn new(spot: &MwSpot, hands: &HandTables, plan: &Plan) -> Lookup {
        let mine: Vec<[Vec<Mine>; NP]> = (plan.mirrors.iter())
            .map(|first| by_player(|p| hands.mine(spot, p, first)))
            .collect();
        let rivers: Vec<River> = (plan.rivers.par_iter())
            .map(|&(eval, mirror)| River::new(spot, hands, eval, &mine[mirror as usize]))
            .collect();
        let mut me = Lookup {
            mine,
            river_mirror: plan.rivers.iter().map(|r| r.1).collect(),
            ones: Ones::default(),
            twos: Twos::default(),
            relations: Default::default(),
            orders: Orders::default(),
            ahead: Default::default(),
        };
        for river in rivers {
            for (p, one) in river.ones {
                me.ones.add(p, one);
            }
            for (p, two) in river.twos.into_iter().enumerate() {
                me.twos.add(p, two);
            }
            for (all, more) in me.relations.iter_mut().zip(river.relations) {
                all.extend(more);
            }
            for (p, order) in river.orders {
                me.orders.add(p, order);
            }
            let ahead = me.ahead.iter_mut().flatten();
            for (all, more) in ahead.zip(river.ahead.into_iter().flatten()) {
                all.extend(more);
            }
        }
        me
    }

    /// Hands every table to `put`, which says where it is on the GPU.
    fn lay_out(
        &self,
        spot: &MwSpot,
        hands: &HandTables,
        plan: &Plan,
        locks: &[f32],
        put: &mut dyn FnMut(&[u8]) -> Result<u64, String>,
    ) -> Result<Tables, String> {
        let mut t = Tables {
            river_mirror: put(bytes_of(&self.river_mirror))?,
            one_at: put(bytes_of(&self.ones.at))?,
            one_rows: put(bytes_of(&self.ones.all.rows))?,
            one_walk: put(bytes_of(&self.ones.all.walk))?,
            one_slots: put(bytes_of(&self.ones.all.slots))?,
            one_lists: put(bytes_of(&self.ones.all.lists))?,
            one_hands: put(bytes_of(&self.ones.all.hands))?,
            two_at: put(bytes_of(&self.twos.at))?,
            two_rows: put(bytes_of(&self.twos.all.rows))?,
            two_places: put(bytes_of(&self.twos.all.places))?,
            two_moves: put(bytes_of(&self.twos.all.moves))?,
            two_same: put(bytes_of(&self.twos.all.same))?,
            two_slots: put(bytes_of(&self.twos.all.slots))?,
            two_hands: put(bytes_of(&self.twos.all.hands))?,
            two_holdings: put(bytes_of(&self.twos.all.holdings))?,
            order_at: put(bytes_of(&self.orders.at))?,
            order_rows: put(bytes_of(&self.orders.all.rows))?,
            order_walk: put(bytes_of(&self.orders.all.walk))?,
            order_hands: put(bytes_of(&self.orders.all.hands))?,
            order_cards: put(bytes_of(&self.orders.all.cards))?,
            order_ranks: put(bytes_of(&self.orders.all.ranks))?,
            order_steps: put(bytes_of(&self.orders.all.steps))?,
            order_holdings: put(bytes_of(&self.orders.all.holdings))?,
            order_slots: put(bytes_of(&self.orders.all.slots))?,
            order_mine: put(bytes_of(&self.orders.all.mine))?,
            payoffs: put(bytes_of(&plan.payoffs))?,
            deal: put(bytes_of(&plan.cards))?,
            locks: put(bytes_of(locks))?,
            one_room: self.ones.room,
            two_room: self.twos.room,
            order_room: self.orders.room,
            cards: hands.cards() as u32,
            ..Tables::default()
        };
        for p in 0..NP {
            let nh = spot.hands[p].len();
            // numbers by hand, rounded up to four
            let mut swaps = Vec::new();
            for swap in &spot.hand_perm[p] {
                swaps.extend(swap);
                swaps.resize(swaps.len().next_multiple_of(4), 0u16);
            }
            let mut weights = spot.weights[p].to_vec();
            weights.resize(stride(nh), 0.0);
            let mut firsts = Vec::new();
            for first in &plan.mirrors {
                match first {
                    Some(first) => firsts.extend(first[p]),
                    None => firsts.extend(0..nh as u16),
                }
                firsts.resize(firsts.len().next_multiple_of(4), 0);
            }
            let mine: Vec<Mine> = self.mine.iter().flat_map(|m| &m[p]).copied().collect();
            t.hands[p] = stride(nh) as u32;
            t.pairs[p] = (hands.crossed[p].len() / 4) as u32;
            t.of[p] = put(bytes_of(&hands.of[p]))?;
            t.rows[p] = put(bytes_of(&hands.rows[p]))?;
            t.row_fours[p] = put(bytes_of(&hands.row_fours[p]))?;
            t.swaps[p] = put(bytes_of(&swaps))?;
            t.weights[p] = put(bytes_of(&weights))?;
            t.holders[p] = put(bytes_of(&hands.holders[p]))?;
            t.holder_fours[p] = put(bytes_of(&hands.holder_fours[p]))?;
            t.mine[p] = put(bytes_of(&mine))?;
            t.crossed[p] = put(bytes_of(&hands.crossed[p]))?;
            t.relations[p] = put(bytes_of(&self.relations[p]))?;
            t.firsts[p] = put(bytes_of(&firsts))?;
            t.acts[p] = put(bytes_of(&plan.acts[p]))?;
            t.falls[p] = put(bytes_of(&plan.falls[p]))?;
            t.sums[p] = put(bytes_of(&plan.sums[p]))?;
            t.deals[p] = put(bytes_of(&plan.deals[p]))?;
            t.leaves[p] = put(bytes_of(&plan.leaves[p]))?;
            t.batches[p] = put(bytes_of(&plan.batches[p]))?;
            for (to, ahead) in t.order_ahead.iter_mut().zip(&self.ahead) {
                to[p] = put(&ahead[p])?;
            }
        }
        Ok(t)
    }
}

/// Plain numbers as bytes, for the GPU.
fn bytes_of<T: Plain>(data: &[T]) -> &[u8] {
    // SAFETY: `Plain` has no padding.
    unsafe { std::slice::from_raw_parts(data.as_ptr().cast(), size_of_val(data)) }
}

/// # Safety
/// No bytes between the fields.
unsafe trait Plain: Copy {}
unsafe impl Plain for u8 {}
unsafe impl Plain for u16 {}
unsafe impl Plain for u32 {}
unsafe impl Plain for f32 {}
unsafe impl<T: Plain, const N: usize> Plain for [T; N] {}
unsafe impl Plain for plan::Act {}
unsafe impl Plain for plan::Fall {}
unsafe impl Plain for plan::Sum {}
unsafe impl Plain for plan::Deal {}
unsafe impl Plain for plan::Leaf {}
unsafe impl Plain for plan::Batch {}

/// Makes the lists of dispatches, and the kernels they need.
struct Ops<'a> {
    device: &'a Device,
    plan: &'a Plan<'a>,
    tables: &'a Tables,
    kernels: Vec<Kernel>,
    /// By kernel and how many leaves it values at a time (0: it has none).
    made: HashMap<(Which, usize), usize>,
}

impl Ops<'_> {
    /// The kernel's place in `kernels`.
    fn kernel(&mut self, which: Which, leaves: usize) -> Result<usize, String> {
        if let Some(&i) = self.made.get(&(which, leaves)) {
            return Ok(i);
        }
        let name = match leaves {
            0 => which.name().into(),
            _ => format!("{}_{leaves}", which.name()),
        };
        let kernel = self.device.kernel(&name, which.group())?;
        if leaves > 0 && (kernel.lanes() != LANES || kernel.group() < 2 * LANES) {
            return Err(format!(
                "Metal kernel {name}: this GPU has other simdgroups"
            ));
        }
        self.kernels.push(kernel);
        self.made.insert((which, leaves), self.kernels.len() - 1);
        Ok(self.kernels.len() - 1)
    }

    fn list(
        &mut self,
        ops: &mut Vec<Op>,
        which: Which,
        span: Span,
        p: usize,
        mode: u32,
    ) -> Result<(), String> {
        if span.1 > 0 {
            ops.push(Op {
                kernel: self.kernel(which, 0)?,
                args: Args {
                    start: span.0,
                    p: p as u32,
                    mode,
                    ..Args::default()
                },
                count: span.1,
                groups: 1,
                shared: 0,
                cost: which.cost() * self.tables.hands[p] as u64,
                barrier: false,
            });
        }
        Ok(())
    }

    fn end(&self, ops: &mut [Op]) {
        if let Some(last) = ops.last_mut() {
            last.barrier = true;
        }
    }

    /// The reaches of `who` from the root down. `mode` 1 plays the average
    /// strategies, 0 the current ones.
    fn down(&mut self, ops: &mut Vec<Op>, who: &[usize], mode: u32) -> Result<(), String> {
        for &p in who {
            self.list(ops, Which::CopyRoot, (0, 1), p, 0)?;
        }
        self.end(ops);
        for level in &self.plan.levels {
            for &p in who {
                self.list(ops, Which::DownAct, level.acts[p], p, mode)?;
                self.list(ops, Which::DownFall, level.falls[p], p, 0)?;
            }
            self.end(ops);
        }
        Ok(())
    }

    /// Numbers a threadgroup keeps per leaf, as the kernel divides them up.
    fn room(&self, which: Which, p: usize, simdgroups: usize) -> usize {
        let t = self.tables;
        let hands = t.hands.iter().sum::<u32>() - t.hands[p] + 2;
        let cards = t.cards;
        let part = simdgroups as u32;
        let more = match which {
            Which::Mass => 3 * cards + 3 * part,
            Which::HeadsUp => {
                let [states, strengths, slots] = t.one_room[p];
                cards + part + states + 2 * strengths + slots
            }
            Which::SideInOrder => {
                let [sums, strengths, slots] = t.order_room[p];
                hands + sums + 3 * strengths + slots
            }
            Which::AllInOrder => {
                let [sums, strengths, _] = t.order_room[p];
                hands + sums + 2 * strengths + cards + part
            }
            _ => {
                let [sums, strengths, slots] = t.two_room[p];
                sums + 6 * strengths + slots + 6 * part
            }
        };
        (hands + more) as usize
    }

    /// All leaves of a traverser. Each has a row of values of its own, to which
    /// what depends on the opponents' order is added afterwards: a side at a time,
    /// since a leaf may have both.
    fn leaves(&mut self, ops: &mut Vec<Op>, p: usize) -> Result<(), String> {
        for (kind, &(start, count)) in Kind::ALL.iter().zip(&self.plan.kinds[p]) {
            if matches!(kind, Kind::SideInOrder(_)) {
                self.end(ops);
            }
            if count == 0 {
                continue;
            }
            let (which, side) = match kind {
                Kind::Mass => (Which::Mass, 0),
                Kind::HeadsUp(k) => (Which::HeadsUp, *k as u32),
                Kind::OnePot => (Which::OnePot, 0),
                Kind::Table => (Which::Table, 0),
                Kind::SideInOrder(k) => (Which::SideInOrder, *k as u32),
                Kind::AllInOrder => (Which::AllInOrder, 0),
            };
            // as many leaves at a time as fit
            let numbers = self.room(which, p, which.group() / LANES);
            let most = self.device.group_memory() / 4 / numbers;
            let leaves = [4, 2, 1].into_iter().find(|&l| l <= most);
            let leaves =
                leaves.ok_or("hand ranges this wide do not fit next to the GPU's cores")?;
            ops.push(Op {
                kernel: self.kernel(which, leaves)?,
                args: Args {
                    start,
                    p: p as u32,
                    side,
                    ..Args::default()
                },
                count,
                groups: (BATCH / leaves) as u32,
                shared: numbers * leaves * 4,
                cost: which.cost() * self.tables.hands.iter().sum::<u32>() as u64,
                barrier: false,
            });
        }
        self.end(ops);
        Ok(())
    }

    /// Values from there up: a CFR update, or evaluation `eval` (0 best
    /// response, 1 average).
    fn up(&mut self, ops: &mut Vec<Op>, p: usize, eval: Option<u32>) -> Result<(), String> {
        for level in self.plan.levels.iter().rev() {
            self.list(ops, Which::Deal, level.deals[p], p, 0)?;
            self.list(ops, Which::Sum, level.sums[p], p, 0)?;
            match eval {
                None => self.list(ops, Which::Learn, level.acts[p], p, 0)?,
                Some(mode) => self.list(ops, Which::Eval, level.acts[p], p, mode)?,
            }
            self.end(ops);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
