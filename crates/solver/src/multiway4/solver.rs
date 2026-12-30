//! Alternating vector CFR and exact best responses. One traversal serves
//! training and measurement. In the latter the second row holds BR values,
//! so both profiles share the terminal evaluations and opponent reaches.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock, TryLockError,
    },
    time::Instant,
};

use rayon::prelude::*;
use serde::Serialize;

use super::{
    eval::{self, Reach},
    game::{Board, Mw4Spot},
    tree::{Kind, Node, NP},
};
use crate::{
    cfr::{Algorithm, Discounts, RunOptions},
    exit::Exit,
    scratch::Buf,
    store::{ArenaBuf, Storage, Store},
};

#[derive(Debug, Clone, Serialize)]
pub struct Mw4Progress {
    pub iteration: u32,
    pub evs: [f64; NP],
    pub gaps: [f64; NP],
    /// NashConv / 4 in chips or tournament bb equivalents.
    pub exploit_chips: f64,
    pub exploit_pct_pot: f64,
    pub elapsed_secs: f64,
}

#[derive(Clone, Copy)]
struct Block {
    p: usize,
    id: u32,
    offset: u64,
    len: usize,
    nh: usize,
}

// In PCFR+ even a single positive predicted regret can exceed f32.
// Narrow only the normalized probabilities, never the predicted weights.
// The regret threshold matches the shared CFR regret matcher.
#[inline]
fn normalize<const REGRETS: bool>(sigma: &mut [f32], nh: usize, prediction: Option<&[f32]>) {
    let uniform = 1.0 / (sigma.len() / nh) as f32;
    let threshold = if REGRETS { 1e-12 } else { 0. };
    let weight = |j: usize, x: f32| {
        if REGRETS {
            (f64::from(x.max(0.)) + prediction.map_or(0., |d| f64::from(d[j]))).max(0.)
        } else {
            f64::from(x)
        }
    };
    // Two actions dominate these trees. Read each weight once.
    if sigma.len() == 2 * nh {
        let (left, right) = sigma.split_at_mut(nh);
        for (i, (a, b)) in left.iter_mut().zip(right).enumerate() {
            let x = weight(i, *a);
            let y = weight(i + nh, *b);
            let sum = x + y;
            if sum > threshold {
                let inv = sum.recip();
                *a = (x * inv) as f32;
                *b = (y * inv) as f32;
            } else {
                *a = uniform;
                *b = uniform;
            }
        }
        return;
    }
    // Cache weights for other small decisions.
    // They must stay in f64 until after normalization.
    let na = sigma.len() / nh;
    if na <= 4 {
        for i in 0..nh {
            let mut weights = [0.; 4];
            let mut sum = 0.;
            for (a, w) in weights[..na].iter_mut().enumerate() {
                let j = a * nh + i;
                *w = weight(j, sigma[j]);
                sum += *w;
            }
            let inv = if sum > threshold { sum.recip() } else { 0. };
            for (a, &w) in weights[..na].iter().enumerate() {
                sigma[a * nh + i] = if sum > threshold {
                    (w * inv) as f32
                } else {
                    uniform
                };
            }
        }
        return;
    }
    for i in 0..nh {
        let actions = (i..sigma.len()).step_by(nh);
        let sum: f64 = actions.clone().map(|j| weight(j, sigma[j])).sum();
        if sum > threshold {
            let inv = sum.recip();
            for j in actions {
                sigma[j] = (weight(j, sigma[j]) * inv) as f32;
            }
        } else {
            for j in actions {
                sigma[j] = uniform;
            }
        }
    }
}

// Read-only decoding, outside a training pass. Use the same decoders
// for strategy queries and checkpoint validation.
fn decoded(store: &Store, b: Block) -> Buf {
    let mut out = Buf::for_overwrite(b.len);
    // SAFETY: queries and checkpoint validation have no concurrent writes.
    unsafe { store.read_f32(b.id, b.offset, b.len, &mut out) };
    out
}

const MAX_SHELF_SPARES: usize = 2;
const MAX_SPARE_ROOMS: usize = 32;
const MAX_SPARE_F64S: usize = 65_536;
const MAX_ACTION_FORKS: u8 = 2;

// A stack belongs to one walk, not to a worker. Rayon can start another
// walk on this same worker while a parent waits for its children.
#[repr(align(128))]
#[derive(Default)]
struct Shelf(Mutex<Vec<Spare>>);

#[derive(Default)]
struct Spare {
    rooms: Vec<Room>,
    retained: usize,
}

#[derive(Default)]
struct Room {
    sigma: Vec<f32>,
    regrets: Vec<f32>,
    delta: Vec<f32>,
    strat: Vec<f32>,
    next: Vec<f64>,
    values: Vec<f64>,
}

impl Room {
    fn capacity(&self) -> usize {
        self.next.capacity()
            + self.values.capacity()
            + (self.sigma.capacity()
                + self.regrets.capacity()
                + self.delta.capacity()
                + self.strat.capacity())
            .div_ceil(2)
    }
}

impl Spare {
    fn take(&mut self) -> Room {
        let room = self.rooms.pop().unwrap_or_default();
        self.retained -= room.capacity();
        room
    }

    fn give(&mut self, room: Room) {
        let total = self.retained + room.capacity();
        if self.rooms.len() < MAX_SPARE_ROOMS && total <= MAX_SPARE_F64S {
            self.retained = total;
            self.rooms.push(room);
        }
    }
}

// Work in hand visits, counting a chance subtree once for each public
// card. Parents precede all their children in the betting topology.
const MIN_WORK: u32 = 512;
fn subtree_work(spot: &Mw4Spot) -> Vec<u32> {
    let nodes = &spot.tree.nodes;
    let mut work = vec![0u32; nodes.len()];
    let hands = spot.hands.iter().map(Vec::len).max().unwrap() as u32;
    for (idx, node) in nodes.iter().enumerate().rev() {
        work[idx] = match node.kind {
            Kind::Chance(child) => {
                let dealt = node.street as usize + 3 - spot.board.len();
                work[child].saturating_mul((spot.boards[0].next.len() - dealt) as u32)
            }
            _ => node
                .actions
                .iter()
                .fold(hands, |sum, &(_, child)| sum.saturating_add(work[child])),
        };
    }
    work
}

// On machines with many cores, waking the whole pool for small trees
// costs more than sharing the work between a few workers. Respect a
// caller's own pool, including a deliberately single-threaded one.
static FEW: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();

enum Branch {
    Action(u32),
    Chance(u32),
}

#[derive(Clone, Copy)]
struct Walk<'a> {
    solver: &'a Mw4Solver,
    p: usize,
    pass: Pass,
    exit: &'a Exit<'a>,
    forks: u8,
    chance_forked: bool,
    threads: usize,
}

#[derive(Clone, Copy)]
enum Pass {
    Train(Discounts),
    Measure,
}

pub struct Mw4Solver {
    pub(super) spot: Arc<Mw4Spot>,
    pub(super) storage: Storage,
    pub(super) iteration: u32,
    pub algo: Algorithm,
    pub(super) regrets: Store,
    pub(super) strat: Store,
    pub(super) pred: Option<Store>,
    pub(super) locks: HashMap<u32, Vec<f32>>,
    iso: bool,
    dirty: bool,
    shelves: Box<[Shelf]>,
    work: Vec<u32>,
}

impl Mw4Solver {
    pub fn new(spot: Arc<Mw4Spot>, storage: Storage) -> Self {
        let (regrets, strat) = Self::arenas(&spot, storage);
        Self {
            work: subtree_work(&spot),
            shelves: (0..64).map(|_| Shelf::default()).collect(),
            spot,
            storage,
            iteration: 0,
            algo: Algorithm::Dcfr,
            regrets,
            strat,
            pred: None,
            locks: HashMap::new(),
            iso: true,
            dirty: false,
        }
    }

    fn arenas(spot: &Mw4Spot, storage: Storage) -> (Store, Store) {
        // Tree::build has checked all backing allocations, including
        // the optional third store, before constructing this immutable spot.
        let t = &spot.tree;
        match storage {
            Storage::F32 => (Store::f32(t.entries), Store::f32(t.entries)),
            Storage::Compressed => (
                Store::i16(t.entries, t.blocks as usize),
                Store::u16(t.entries, t.blocks as usize),
            ),
        }
    }

    pub fn spot(&self) -> &Mw4Spot {
        &self.spot
    }

    pub fn storage(&self) -> Storage {
        self.storage
    }

    pub fn iteration(&self) -> u32 {
        self.iteration
    }

    pub fn arena_bytes(&self) -> u64 {
        self.regrets.bytes() + self.strat.bytes() + self.pred.as_ref().map_or(0, Store::bytes)
    }

    fn block(&self, node: &Node, board: &Board) -> Block {
        let Kind::Action(p) = node.kind else {
            unreachable!()
        };
        let nh = self.spot.hands[p].len();
        let len = nh * node.actions.len();
        debug_assert_eq!(
            node.street as usize + 3,
            self.spot.board.len() + board.dealt.len()
        );
        Block {
            p,
            id: node.block + board.ordinal,
            offset: node.offset + board.ordinal as u64 * len as u64,
            len,
            nh,
        }
    }

    pub(super) fn lock_id(&self, idx: usize, board: usize) -> u32 {
        self.spot.tree.nodes[idx].block + self.spot.boards[board].ordinal
    }

    fn with_spare<T>(&self, f: impl FnOnce(&mut Spare) -> T) -> T {
        let shelf = &self.shelves[rayon::current_thread_index().unwrap_or(0) % 64].0;
        let mut spare = shelf
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop()
            .unwrap_or_default();
        let result = f(&mut spare);
        let mut stack = match shelf.try_lock() {
            Ok(stack) => stack,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => return result,
        };
        if stack.len() < MAX_SHELF_SPARES {
            stack.push(spare);
        }
        result
    }

    fn in_pool<T: Send>(&self, idx: usize, f: impl FnOnce() -> T + Send) -> T {
        if self.work[idx] >= MIN_WORK
            && self.work[idx] < 1_000_000
            && rayon::current_thread_index().is_none()
            && rayon::current_num_threads() > 8
        {
            if let Some(pool) = FEW.get_or_init(|| {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(4)
                    .stack_size(8 * 1024 * 1024)
                    .build()
                    .ok()
            }) {
                return pool.install(f);
            }
        }
        f()
    }

    fn forks(&self) -> u8 {
        MAX_ACTION_FORKS + u8::from(self.spot.board.len() == 5)
    }

    // SAFETY for training here and in update: the pass has exclusive
    // access. Action siblings own disjoint node IDs, chance siblings own
    // disjoint board ordinals. A block and its scale are visited once.
    fn current(&self, b: Block, room: &mut Room, updating: bool) {
        // Keep the unnormalized regrets only for the seat being trained.
        let dst = if updating {
            room.regrets.resize(b.len, 0.);
            &mut room.regrets
        } else {
            &mut room.sigma
        };
        unsafe { self.regrets.read_f32(b.id, b.offset, b.len, dst) };
        if updating {
            room.sigma.copy_from_slice(&room.regrets);
        }
        let prediction = self.pred.as_ref().map(|pred| {
            room.delta.resize(b.len, 0.);
            unsafe { pred.read_f32(b.id, b.offset, b.len, &mut room.delta) };
            &room.delta[..]
        });
        normalize::<true>(&mut room.sigma, b.nh, prediction);
    }

    fn update(
        &self,
        b: Block,
        disc: Discounts,
        room: &mut Room,
        reach: &[f64],
        board: &Board,
        ev: Option<&[f64]>,
    ) {
        let Room {
            sigma,
            regrets: r,
            strat: s,
            delta,
            values,
            ..
        } = room;
        s.resize(b.len, 0.);
        unsafe { self.strat.read_f32(b.id, b.offset, b.len, s) };
        // Divide by compatible root mass before narrowing. Leave one
        // ulp of headroom for decoding a full-scale compressed regret.
        const LIMIT: f32 = f32::MAX.next_down();
        const LIMIT64: f64 = LIMIT as f64;
        let inv_mass = &self.spot.inv_mass[b.p];
        let discounted =
            |x: f32| f64::from(x) * f64::from(if x > 0. { disc.pos } else { disc.neg });
        let mut overflow = false;
        for a in (0..b.len).step_by(b.nh) {
            for i in 0..b.nh {
                let j = a + i;
                let d = ev.map_or(0., |v| (values[j] - v[i]) * inv_mass[i]);
                let new = discounted(r[j]) + d;
                overflow |= (d.abs() > LIMIT64) | (new.abs() > LIMIT64);
                r[j] = new as f32;
                if self.pred.is_some() {
                    delta[j] = d as f32;
                }
                let w = if self.spot.hands[b.p][i].mask & board.mask == 0 {
                    reach[i]
                } else {
                    0.
                };
                s[j] = s[j] * disc.strat + (w * f64::from(sigma[j])) as f32;
            }
        }
        if overflow {
            // Only extreme priors/payouts need a second pass. The store
            // still holds the old regrets. Scale all actions of one hand
            // together, including PCFR+ predictions.
            unsafe { self.regrets.read_f32(b.id, b.offset, b.len, r) };
            for i in 0..b.nh {
                let change = |j: usize| ev.map_or(0., |v| (values[j] - v[i]) * inv_mass[i]);
                let mut peak = 0.0f64;
                for j in (i..b.len).step_by(b.nh) {
                    let d = change(j);
                    peak = peak.max(d.abs()).max((discounted(r[j]) + d).abs());
                }
                let scale = if peak > LIMIT64 { LIMIT64 / peak } else { 1. };
                for j in (i..b.len).step_by(b.nh) {
                    let d = change(j);
                    if self.pred.is_some() {
                        delta[j] = ((d * scale) as f32).clamp(-LIMIT, LIMIT);
                    }
                    r[j] = (((discounted(r[j]) + d) * scale) as f32).clamp(-LIMIT, LIMIT);
                }
            }
        }
        // Deterministic rounding preserves the stabilizer of the board.
        unsafe {
            self.regrets.write_f32(b.id, b.offset, b.len, r);
            self.strat.write_f32(b.id, b.offset, b.len, s);
            if let Some(pred) = &self.pred {
                pred.write_f32(b.id, b.offset, b.len, delta);
            }
        }
    }

    /// The solved (unlocked) strategy, including at a suit twin whose
    /// blocks have not been materialized yet. Safe for concurrent readers.
    pub(super) fn solved(&self, idx: usize, board: usize) -> Buf {
        let node = &self.spot.tree.nodes[idx];
        let mut sigma = Buf::for_overwrite(self.block(node, &self.spot.boards[board]).len);
        self.solved_into(node, board, &mut sigma, &mut Vec::new());
        sigma
    }

    fn solved_into(&self, node: &Node, board: usize, out: &mut [f32], tmp: &mut Vec<f32>) {
        let (src, k) = if self.iso {
            self.spot.boards[board].canonical
        } else {
            (board, 0)
        };
        let b = self.block(node, &self.spot.boards[src]);
        let sigma = if src == board {
            &mut *out
        } else {
            tmp.resize(b.len, 0.);
            &mut tmp[..]
        };
        // SAFETY: no training while measuring or querying.
        unsafe { self.strat.read_f32(b.id, b.offset, b.len, sigma) };
        normalize::<false>(sigma, b.nh, None);
        if src != board {
            for (row, to) in tmp.chunks_exact(b.nh).zip(out.chunks_exact_mut(b.nh)) {
                for (v, &j) in to.iter_mut().zip(&self.spot.group[k].hands[b.p]) {
                    *v = row[j];
                }
            }
        }
    }

    pub(super) fn average(&self, idx: usize, board: usize) -> Buf {
        if let Some(lock) = self.locks.get(&self.lock_id(idx, board)) {
            let mut s = Buf::for_overwrite(lock.len());
            s.copy_from_slice(lock);
            s
        } else {
            self.solved(idx, board)
        }
    }

    /// Returns false without modifying the solver at the u32 iteration limit.
    pub fn iterate(&mut self) -> bool {
        self.iterate_until(&|| false)
    }

    /// One iteration that is left as soon as `quit` says so. Returns whether
    /// it was completed. The decisions it had finished keep what they learned
    /// and the others stay as they were, which a later iteration evens out,
    /// so the iteration count does not move. A first iteration that is left
    /// goes back to the untouched spot: it has nothing worth showing yet.
    pub fn iterate_until(&mut self, quit: &(dyn Fn() -> bool + Sync)) -> bool {
        let Some(next) = self.iteration.checked_add(1) else {
            return false;
        };
        let exit = Exit::when(quit);
        if self.algo == Algorithm::PcfrPlus {
            self.pred.get_or_insert_with(|| match self.storage {
                Storage::F32 => Store::f32(self.spot.tree.entries),
                Storage::Compressed => {
                    Store::i16(self.spot.tree.entries, self.spot.tree.blocks as usize)
                }
            });
        } else {
            self.pred = None;
        }
        self.dirty = self.iso && self.spot.group.len() > 1;
        let disc = Discounts::multiway(self.algo, self.spot.board.len(), next, 0);
        self.in_pool(0, || {
            let threads = rayon::current_num_threads();
            self.with_spare(|spare| {
                let mut out = Vec::new();
                for p in 0..NP {
                    // Average conditional on holding each hand. Its prior cancels.
                    let mut reach = self.spot.reach();
                    reach[p] = &[1.0; crate::cards::NUM_COMBOS][..reach[p].len()];
                    out.resize(reach[p].len(), 0.);
                    let walk = Walk {
                        solver: self,
                        p,
                        pass: Pass::Train(disc),
                        exit: &exit,
                        threads,
                        forks: self.forks(),
                        chance_forked: false,
                    };
                    walk.walk(0, 0, reach, &mut out, spare);
                    if exit.left() {
                        break;
                    }
                }
            });
        });
        if exit.left() {
            if self.iteration == 0 {
                // Free the old arenas before asking for clean ones.
                self.pred = None;
                (self.regrets, self.strat) = (Store::f32(0), Store::f32(0));
                (self.regrets, self.strat) = Self::arenas(&self.spot, self.storage);
                self.dirty = false;
            }
            return false;
        }
        self.iteration = next;
        true
    }

    pub(super) fn measure(
        &self,
        idx: usize,
        board: usize,
        p: usize,
        reach: Reach<'_>,
        exit: &Exit<'_>,
    ) -> Vec<f64> {
        self.in_pool(idx, || {
            let walk = Walk {
                solver: self,
                p,
                pass: Pass::Measure,
                exit,
                threads: rayon::current_num_threads(),
                forks: self.forks(),
                chance_forked: false,
            };
            let mut out = vec![0.; 2 * self.spot.hands[p].len()];
            self.with_spare(|spare| walk.walk(idx, board, reach, &mut out, spare));
            out
        })
    }

    /// Net average utilities and each seat's gain from a unilateral best
    /// response, conditioned on a legal four-hand deal. Locks bind the BR.
    pub fn exploitability(&self) -> ([f64; NP], [f64; NP]) {
        self.exploitability_until(&|| false).unwrap()
    }

    fn exploitability_until(
        &self,
        quit: &(dyn Fn() -> bool + Sync),
    ) -> Option<([f64; NP], [f64; NP])> {
        let exit = Exit::when(quit);
        let spot = &self.spot;
        let mut evs = [0.0; NP];
        let mut gaps = [0.0; NP];
        let mut root = 0;
        while let [(_, child)] = spot.tree.nodes[root].actions.as_slice() {
            root = *child;
        }
        self.in_pool(root, || {
            let threads = rayon::current_num_threads();
            let parallel = self.work[root] >= MIN_WORK && threads > 1;
            let seat = |p: usize, ev: &mut f64, gap: &mut f64| {
                if exit.left() {
                    return;
                }
                let w = &spot.weights[p];
                let dot = |row: &[f64]| {
                    row.iter().zip(w).map(|(v, &w)| v * w).sum::<f64>() / spot.root_mass()
                };
                // With no decision before showdown, price net chips directly.
                // A guaranteed chop then stays exactly zero through averaging.
                if spot.tree.nodes[root].kind == Kind::Showdown {
                    let mut net = vec![0.; w.len()];
                    eval::terminal_cfv_unchecked(spot, root, 0, p, spot.reach(), &mut net);
                    *ev = dot(&net);
                    return;
                }
                let walk = Walk {
                    solver: self,
                    p,
                    pass: Pass::Measure,
                    exit: &exit,
                    threads,
                    forks: self.forks() - u8::from(parallel),
                    chance_forked: false,
                };
                let mut v = vec![0.; w.len() * 2];
                self.with_spare(|spare| walk.walk(root, 0, spot.reach(), &mut v, spare));
                if !exit.left() {
                    let gross = dot(&v[..w.len()]);
                    *gap = (dot(&v[w.len()..]) - gross).max(0.0);
                    *ev = if spot.config.tree.icm.is_none() {
                        gross - spot.config.tree.root_put()
                    } else {
                        gross
                    };
                }
            };
            if parallel {
                evs.par_iter_mut()
                    .zip(&mut gaps)
                    .enumerate()
                    .for_each(|(p, (ev, gap))| seat(p, ev, gap));
            } else {
                for p in 0..NP {
                    seat(p, &mut evs[p], &mut gaps[p]);
                }
            }
        });
        (!exit.left()).then_some((evs, gaps))
    }

    pub fn progress(&self) -> Mw4Progress {
        self.progress_until(&|| false).unwrap()
    }

    /// `progress`, or None when `quit` said so before it was done.
    pub fn progress_until(&self, quit: &(dyn Fn() -> bool + Sync)) -> Option<Mw4Progress> {
        let (evs, gaps) = self.exploitability_until(quit)?;
        let exploit_chips = gaps.iter().sum::<f64>() / NP as f64;
        Some(Mw4Progress {
            iteration: self.iteration,
            evs,
            gaps,
            exploit_chips,
            exploit_pct_pot: 100.0 * exploit_chips / self.spot.config.tree.starting_pot,
            elapsed_secs: 0.0,
        })
    }

    pub fn run(
        &mut self,
        opts: &RunOptions,
        stop: &AtomicBool,
        mut report: impl FnMut(&Mw4Progress),
    ) -> Mw4Progress {
        let start = Instant::now();
        loop {
            let finished = self.iteration >= opts.max_iterations || stop.load(Ordering::Relaxed);
            if !finished {
                self.iterate();
                if !self.iteration.is_multiple_of(opts.check_every.max(1))
                    && self.iteration < opts.max_iterations
                {
                    continue;
                }
            }
            let mut pr = self.progress();
            pr.elapsed_secs = start.elapsed().as_secs_f64();
            report(&pr);
            if finished
                || self.iteration >= opts.max_iterations
                || stop.load(Ordering::Relaxed)
                || pr.exploit_pct_pot <= opts.target_exploit_pct
            {
                return pr;
            }
        }
    }
}

impl Mw4Solver {
    pub fn uses_isomorphism(&self) -> bool {
        self.iso
    }

    /// Disabling expands every representative, including PCFR+ predictions.
    /// Once distinct paths have learned independently they cannot be merged.
    pub fn set_use_isomorphism(&mut self, enabled: bool) -> Result<(), String> {
        if enabled
            && !self.iso
            && (self.iteration > 0
                || !self.locks.is_empty()
                || !self.strat.is_blank()
                || !self.regrets.is_blank()
                || self.pred.as_ref().is_some_and(|p| !p.is_blank()))
        {
            return Err("cannot merge independently solved or locked branches".into());
        }
        if !enabled {
            self.ensure_symmetric();
        }
        self.iso = enabled;
        Ok(())
    }

    pub(super) fn validate_checkpoint(&mut self) -> Result<(), String> {
        for (i, board) in self.spot.boards.iter().enumerate() {
            let representative = self.iso && board.canonical.0 == i;
            for node in &self.spot.tree.nodes {
                let Kind::Action(p) = node.kind else { continue };
                if node.street as usize + 3 != self.spot.board.len() + board.dealt.len() {
                    continue;
                }
                let b = self.block(node, board);
                let mut sigma = decoded(&self.strat, b);
                let regrets = decoded(&self.regrets, b);
                let pred = self.pred.as_ref().map(|store| decoded(store, b));
                // Finite decoded regrets and predictions always sum in f64.
                for values in [&*sigma, &*regrets].into_iter().chain(pred.as_deref()) {
                    if values.iter().any(|x| !x.is_finite()) {
                        return Err("non-finite decoded arena value".into());
                    }
                    // A permutation fixing this ordered board must also
                    // fix every action row, including PCFR+ predictions.
                    if let Some(m) = board.mirrors.as_ref().filter(|_| representative) {
                        for row in values.chunks_exact(b.nh) {
                            if m[p].iter().enumerate().any(|(i, &j)| row[i] != row[j]) {
                                return Err(
                                    "asymmetric representative in isomorphic checkpoint".into()
                                );
                            }
                        }
                    }
                }
                if sigma.iter().any(|&v| v < 0.)
                    || (0..b.nh).any(|i| {
                        sigma[i..]
                            .iter()
                            .step_by(b.nh)
                            .map(|&v| f64::from(v))
                            .sum::<f64>()
                            > f64::from(f32::MAX)
                    })
                {
                    return Err("invalid accumulated strategy".into());
                }
                normalize::<false>(&mut sigma, b.nh, None);
                if !valid_strategy(&sigma, b.nh) {
                    return Err("invalid normalized strategy".into());
                }
            }
        }
        // Representatives are authoritative. Rebuild twins with their
        // raw scales, even when the file claimed they were in sync.
        self.dirty = self.iso && self.spot.group.len() > 1;
        self.ensure_symmetric();
        Ok(())
    }

    /// Materialize all ordered runouts without requantizing compressed blocks.
    /// Queries can read through the suit maps even before this call.
    pub fn ensure_symmetric(&mut self) {
        if !self.dirty {
            return;
        }
        let boards = &self.spot.boards;
        let expand = |(i, b): (usize, &Board)| {
            let (src, k) = b.canonical;
            if src == i {
                return;
            }
            for n in &self.spot.tree.nodes {
                let Kind::Action(p) = n.kind else { continue };
                if n.street as usize + 3 != self.spot.board.len() + b.dealt.len() {
                    continue;
                }
                let from = self.block(n, &boards[src]);
                let to = self.block(n, b);
                let map = &self.spot.group[k].hands[p];
                for store in [&self.regrets, &self.strat]
                    .into_iter()
                    .chain(self.pred.iter())
                {
                    // SAFETY: only nonrepresentatives are written, once
                    // per (node, ordinal). Sources are always representatives.
                    unsafe {
                        copy_block(store, from, to, map);
                    }
                }
            }
        };
        if boards.len() > 1 && self.spot.tree.entries >= 32_768 && rayon::current_num_threads() > 1
        {
            boards.par_iter().enumerate().for_each(expand);
        } else {
            boards.iter().enumerate().for_each(expand);
        }
        self.dirty = false;
    }
}

impl Walk<'_> {
    // Only split real work. Even a Rayon iterator that won't split adds
    // bridge frames to each recursive call on a small Windows stack.
    fn children(
        &self,
        rows: &mut [f64],
        width: usize,
        branch: Branch,
        spare: &mut Spare,
        visit: impl Fn(&Self, usize, &mut [f64], &mut Spare) + Sync,
    ) {
        let len = rows.len() / width;
        let (chunk, forks, chance_forked) = match branch {
            Branch::Action(work) if self.forks > 0 && work >= MIN_WORK => {
                (1, self.forks - 1, self.chance_forked)
            }
            Branch::Action(_) => (len, 0, self.chance_forked),
            Branch::Chance(work) if !self.chance_forked && work >= MIN_WORK => {
                ((len / (4 * self.threads)).max(1), 0, true)
            }
            Branch::Chance(_) => (len, 0, self.chance_forked),
        };
        if self.threads > 1 && len > 1 && chunk <= len / 2 {
            // A chance fan-out already exposes all runouts. Don't fork
            // actions or inner deals again below it. A sibling can steal a whole chunk.
            let child = Self {
                forks,
                chance_forked,
                ..*self
            };
            rows.par_chunks_mut(chunk * width)
                .enumerate()
                .for_each(|(start, batch)| {
                    self.solver.with_spare(|s| {
                        for (i, row) in batch.chunks_exact_mut(width).enumerate() {
                            visit(&child, start * chunk + i, row, s);
                        }
                    });
                });
        } else {
            for (i, row) in rows.chunks_exact_mut(width).enumerate() {
                visit(self, i, row, spare);
            }
        }
    }

    // Cash values are receipts less future costs, charged once at the
    // decision. Tournament values are prize deltas from the root.
    fn walk(&self, idx: usize, board: usize, reach: Reach<'_>, out: &mut [f64], spare: &mut Spare) {
        let s = self.solver;
        let spot = &s.spot;
        let node = &spot.tree.nodes[idx];
        let b = &spot.boards[board];
        let p = self.p;
        let nh = spot.hands[p].len();
        let cash = spot.config.tree.icm.is_none();
        out.fill(0.);
        if self.exit.left() || (cash && node.live & (1 << p) == 0) {
            return;
        }
        match node.kind {
            Kind::Fold | Kind::Showdown => {
                if cash {
                    eval::gross(spot, idx, board, p, reach, &mut out[..nh]);
                } else {
                    eval::terminal_cfv_unchecked(spot, idx, board, p, reach, &mut out[..nh]);
                }
                if out.len() > nh {
                    out.copy_within(..nh, nh);
                }
            }
            Kind::Chance(child) => {
                // Consecutive deals have no intervening decisions.
                let (child, all_in) = match spot.tree.nodes[child].kind {
                    Kind::Chance(river) => (river, true),
                    _ => (child, false),
                };
                let (deals, denom) = spot.deals(board, all_in);
                let n = out.len();
                let mut reps = Vec::with_capacity(deals.len());
                let mut slot_of = vec![0usize; deals.len()];
                for (i, d) in deals.iter().enumerate() {
                    if !s.iso || d.rep == i {
                        slot_of[i] = reps.len();
                        reps.push(i);
                    }
                }
                let mut values = vec![0.; n * reps.len()];
                self.children(
                    &mut values,
                    n,
                    Branch::Chance(s.work[idx]),
                    spare,
                    |walk, slot, row, spare| {
                        let d = &deals[reps[slot]];
                        if !self.exit.now() {
                            walk.walk(child, d.board, reach, row, spare);
                        }
                    },
                );
                if !self.exit.left() {
                    // Even with suit twins, add in the original deal order.
                    for (i, d) in deals.iter().enumerate() {
                        let rep = if s.iso { d.rep } else { i };
                        let row = &values[slot_of[rep] * n..][..n];
                        if rep == i {
                            for (v, x) in out.iter_mut().zip(row) {
                                *v += x;
                            }
                        } else {
                            for (dst, src) in out.chunks_exact_mut(nh).zip(row.chunks_exact(nh)) {
                                for (v, &j) in dst.iter_mut().zip(&spot.group[d.perm].hands[p]) {
                                    *v += src[j];
                                }
                            }
                        }
                    }
                    for v in &mut *out {
                        *v /= denom;
                    }
                }
            }
            Kind::Action(_) => {
                if let [(_, child)] = node.actions.as_slice() {
                    return self.walk(*child, board, reach, out, spare);
                }
                self.action(idx, board, reach, out, spare);
            }
        }
        // Roundoff at a near-indifference must not split suit twins.
        if s.iso {
            if let Some(m) = &b.mirrors {
                for row in out.chunks_exact_mut(nh) {
                    for (i, &j) in m[p].iter().enumerate() {
                        row[i] = row[j];
                    }
                }
            }
        }
    }

    fn action(
        &self,
        idx: usize,
        board: usize,
        reach: Reach<'_>,
        out: &mut [f64],
        spare: &mut Spare,
    ) {
        let s = self.solver;
        let spot = &s.spot;
        let node = &spot.tree.nodes[idx];
        let b = &spot.boards[board];
        let block = s.block(node, b);
        let actor = block.p;
        let p = self.p;
        let n = out.len();
        let nh = spot.hands[p].len();
        let mut room = spare.take();
        let lock = s.locks.get(&block.id);
        let sigma = if let Some(lock) = lock {
            &lock[..]
        } else {
            room.sigma.resize(block.len, 0.);
            match self.pass {
                Pass::Train(_) => s.current(block, &mut room, actor == p),
                Pass::Measure => s.solved_into(node, board, &mut room.sigma, &mut room.regrets),
            }
            &room.sigma[..]
        };
        let will_fork =
            self.threads > 1 && node.actions.len() > 1 && self.forks > 0 && s.work[idx] >= MIN_WORK;
        let updating = actor == p && lock.is_none() && matches!(self.pass, Pass::Train(_));
        if !will_fork && !updating {
            room.next.resize(block.nh, 0.);
            room.values.resize(n, 0.);
            let mass = (actor == p && spot.config.tree.icm.is_none()).then(|| {
                let mut mass = eval::compatible_mass_unchecked(spot, board, p, reach);
                if let Some(m) = b.mirrors.as_ref().filter(|_| s.iso) {
                    for (i, &j) in m[p].iter().enumerate() {
                        mass[i] = mass[j];
                    }
                }
                mass
            });
            if actor == p && lock.is_none() {
                out[nh..].fill(f64::NEG_INFINITY);
            }
            for (&(_, child), sig) in node.actions.iter().zip(sigma.chunks_exact(block.nh)) {
                for ((x, w), &prob) in room.next.iter_mut().zip(reach[actor]).zip(sig) {
                    *x = w * f64::from(prob);
                }
                if actor != p && room.next.iter().all(|&x| x == 0.) {
                    if let Pass::Train(disc) = self.pass {
                        self.fade(child, board, reach[p], disc, spare);
                    }
                    if self.exit.left() {
                        break;
                    }
                    continue;
                }
                let mut r = reach;
                r[actor] = &room.next;
                self.walk(child, board, r, &mut room.values, spare);
                if self.exit.left() {
                    break;
                }
                if actor != p {
                    for (dst, x) in out.iter_mut().zip(&room.values) {
                        *dst += x;
                    }
                } else {
                    if let Some(m) = &mass {
                        let cost = spot.tree.nodes[child].put[p] - node.put[p];
                        for row in room.values.chunks_exact_mut(nh) {
                            for (x, w) in row.iter_mut().zip(m) {
                                *x -= cost * w;
                            }
                        }
                    }
                    for i in 0..nh {
                        out[i] += sig[i] as f64 * room.values[i];
                    }
                    for i in nh..n {
                        if lock.is_none() {
                            out[i] = out[i].max(room.values[i]);
                        } else {
                            out[i] += sig[i - nh] as f64 * room.values[i];
                        }
                    }
                }
            }
            spare.give(room);
            return;
        }
        if will_fork {
            room.next.resize(block.len, 0.);
            for (row, sig) in room
                .next
                .chunks_exact_mut(block.nh)
                .zip(sigma.chunks_exact(block.nh))
            {
                for ((x, w), &prob) in row.iter_mut().zip(reach[actor]).zip(sig) {
                    *x = w * f64::from(prob);
                }
            }
            room.values.resize(n * node.actions.len(), 0.);
            self.children(
                &mut room.values,
                n,
                Branch::Action(s.work[idx]),
                spare,
                |walk, i, row, spare| {
                    let next = &room.next[i * block.nh..][..block.nh];
                    let child = node.actions[i].1;
                    if actor != p && next.iter().all(|&x| x == 0.) {
                        row.fill(0.);
                        if let Pass::Train(disc) = self.pass {
                            walk.fade(child, board, reach[p], disc, spare);
                        }
                    } else {
                        let mut r = reach;
                        r[actor] = next;
                        walk.walk(child, board, r, row, spare);
                    }
                },
            );
        } else {
            // Serial updating node (`actor == p`, `Pass::Train`, `n == nh`):
            // reuse one `next` row while keeping all action values for `update`.
            room.next.resize(block.nh, 0.);
            room.values.resize(block.len, 0.);
            for ((&(_, child), sig), row) in node
                .actions
                .iter()
                .zip(sigma.chunks_exact(block.nh))
                .zip(room.values.chunks_exact_mut(nh))
            {
                for ((x, w), &prob) in room.next.iter_mut().zip(reach[actor]).zip(sig) {
                    *x = w * f64::from(prob);
                }
                let mut r = reach;
                r[actor] = &room.next;
                self.walk(child, board, r, row, spare);
                if self.exit.left() {
                    break;
                }
            }
        }
        if !self.exit.left() {
            if actor != p {
                for row in room.values.chunks_exact(n) {
                    for (dst, x) in out.iter_mut().zip(row) {
                        *dst += x;
                    }
                }
            } else {
                let mass = spot.config.tree.icm.is_none().then(|| {
                    let mut mass = eval::compatible_mass_unchecked(spot, board, p, reach);
                    if let Some(m) = b.mirrors.as_ref().filter(|_| s.iso) {
                        for (i, &j) in m[p].iter().enumerate() {
                            mass[i] = mass[j];
                        }
                    }
                    mass
                });
                if lock.is_none() {
                    out[nh..].fill(f64::NEG_INFINITY);
                }
                for ((&(_, child), sig), v) in node
                    .actions
                    .iter()
                    .zip(sigma.chunks_exact(nh))
                    .zip(room.values.chunks_exact_mut(n))
                {
                    if let Some(m) = &mass {
                        let cost = spot.tree.nodes[child].put[p] - node.put[p];
                        for row in v.chunks_exact_mut(nh) {
                            for (x, w) in row.iter_mut().zip(m) {
                                *x -= cost * w;
                            }
                        }
                    }
                    for i in 0..nh {
                        out[i] += sig[i] as f64 * v[i];
                    }
                    for i in nh..n {
                        if lock.is_none() {
                            out[i] = out[i].max(v[i]);
                        } else {
                            out[i] += sig[i - nh] as f64 * v[i];
                        }
                    }
                }
                if let (None, Pass::Train(disc)) = (lock, self.pass) {
                    s.update(block, disc, &mut room, reach[p], b, Some(out));
                }
            }
        }
        spare.give(room);
    }

    // One opponent has zero reach, even if folded. Every value and
    // regret increment below is zero. Only our own reach can still
    // affect learning. In particular, a zero own reach does NOT prune.
    fn fade(&self, idx: usize, board: usize, reach: &[f64], disc: Discounts, spare: &mut Spare) {
        let s = self.solver;
        let spot = &s.spot;
        let node = &spot.tree.nodes[idx];
        if self.exit.left() || node.live & (1 << self.p) == 0 {
            return; // a folded player has no further decisions, even in ICM
        }
        match node.kind {
            Kind::Fold | Kind::Showdown => {}
            Kind::Chance(child) => {
                let (child, all_in) = match spot.tree.nodes[child].kind {
                    Kind::Chance(river) => (river, true),
                    _ => (child, false),
                };
                for (i, d) in spot.deals(board, all_in).0.iter().enumerate() {
                    if s.iso && d.rep != i {
                        continue;
                    }
                    if self.exit.now() {
                        break;
                    }
                    self.fade(child, d.board, reach, disc, spare);
                }
            }
            Kind::Action(actor) if actor != self.p || node.actions.len() == 1 => {
                for &(_, child) in &node.actions {
                    self.fade(child, board, reach, disc, spare);
                }
            }
            Kind::Action(_) => {
                let b = &spot.boards[board];
                let block = s.block(node, b);
                let mut room = spare.take();
                let lock = s.locks.get(&block.id);
                let sigma = if let Some(lock) = lock {
                    &lock[..]
                } else {
                    room.sigma.resize(block.len, 0.);
                    s.current(block, &mut room, true);
                    &room.sigma[..]
                };
                room.next.resize(block.nh, 0.);
                for (&(_, child), sig) in node.actions.iter().zip(sigma.chunks_exact(block.nh)) {
                    for ((x, w), &prob) in room.next.iter_mut().zip(reach).zip(sig) {
                        *x = w * f64::from(prob);
                    }
                    self.fade(child, board, &room.next, disc, spare);
                }
                if lock.is_none() && !self.exit.left() {
                    s.update(block, disc, &mut room, reach, b, None);
                }
                spare.give(room);
            }
        }
    }
}

pub(super) fn valid_strategy(sigma: &[f32], nh: usize) -> bool {
    sigma.iter().all(|x| (0.0..=1.0).contains(x))
        && (0..nh).all(|i| {
            let sum: f64 = sigma[i..].iter().step_by(nh).map(|&v| f64::from(v)).sum();
            (sum - 1.0).abs() <= 1e-5
        })
}

// SAFETY: no concurrent writes to the source, exclusive destination
// (both data and scale). Never borrow the whole arena while writing.
unsafe fn copy_block(store: &Store, from: Block, to: Block, map: &[usize]) {
    unsafe fn copy<T: Copy + Default>(v: &ArenaBuf<T>, from: Block, to: Block, map: &[usize]) {
        let src = v.read_slice(from.offset, from.len);
        let dst = v.slice(to.offset, to.len);
        for (row, out) in src.chunks_exact(from.nh).zip(dst.chunks_exact_mut(from.nh)) {
            for (x, &j) in out.iter_mut().zip(map) {
                *x = row[j];
            }
        }
    }
    match store {
        Store::F32(v) => copy(v, from, to, map),
        Store::I16 { q, scale } => {
            copy(q, from, to, map);
            scale.write_at(to.id as usize, scale.read_at(from.id as usize));
        }
        Store::U16 { q, scale } => {
            copy(q, from, to, map);
            scale.write_at(to.id as usize, scale.read_at(from.id as usize));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        multiway4::{Mw4SpotConfig, Mw4TreeConfig},
        parse_sizes,
    };

    // The integration test compares checkpoints, which always materialize
    // twins. Check the private, partially filled stores here as well.
    fn arenas(s: &Mw4Solver) -> Vec<u32> {
        let mut raw = Vec::new();
        for store in [&s.regrets, &s.strat].into_iter().chain(s.pred.iter()) {
            let floats = match store {
                Store::F32(v) => v,
                Store::I16 { q, scale } => {
                    raw.extend(q.as_slice().iter().map(|&x| x as u32));
                    scale
                }
                Store::U16 { q, scale } => {
                    raw.extend(q.as_slice().iter().map(|&x| u32::from(x)));
                    scale
                }
            };
            raw.extend(floats.as_slice().iter().map(|x| x.to_bits()));
        }
        raw
    }

    #[test]
    fn unexpanded_and_expanded_arenas_match_across_pools() {
        let cfg = Mw4SpotConfig::new(
            "Ks9s4s2s",
            ["AA,76s", "QQ,JTs", "JJ,87s", "TT,65s"],
            Mw4TreeConfig::uniform(20., 10., &parse_sizes("a").unwrap(), &[]),
        );
        let spot = Arc::new(Mw4Spot::new(cfg).unwrap());
        for storage in [Storage::F32, Storage::Compressed] {
            let run = || {
                let mut s = Mw4Solver::new(spot.clone(), storage);
                s.algo = Algorithm::PcfrPlus;
                assert!(s.iterate() && s.iterate());
                let before = arenas(&s);
                s.ensure_symmetric();
                let after = arenas(&s);
                assert!(before != after);
                (before, after)
            };
            let expected = run();
            for threads in [1, 4, 8] {
                let pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .unwrap();
                assert!(
                    pool.install(run) == expected,
                    "{storage:?}, {threads} threads"
                );
            }
        }
    }

    #[test]
    fn scratch_limits_count_capacity_even_after_shrinking() {
        let mut spare = Spare::default();
        let mut room = Room::default();
        room.values.reserve(MAX_SPARE_F64S);
        room.sigma.push(0.);
        room.sigma.clear();
        spare.give(room);
        assert!(spare.rooms.is_empty());
        for _ in 0..=MAX_SPARE_ROOMS {
            spare.give(Room::default());
        }
        assert_eq!(spare.rooms.len(), MAX_SPARE_ROOMS);
    }
}
