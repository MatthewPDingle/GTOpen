//! Alternating vector CFR and exact best responses. One traversal serves
//! training and measurement. In the latter the second row holds BR values,
//! so both profiles share the terminal evaluations and opponent reaches.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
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
    store::{decode_i16, decode_u16, Storage, Store},
    tree::Action,
    without_locks::Kept,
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
    let start = b.offset as usize;
    let range = start..start + b.len;
    let mut out = Buf::for_overwrite(b.len);
    match store {
        Store::F32(v) => out.copy_from_slice(&v.as_slice()[range]),
        Store::I16 { q, scale } => decode_i16(
            &q.as_slice()[range],
            scale.as_slice()[b.id as usize],
            &mut out,
        ),
        Store::U16 { q, scale } => decode_u16(
            &q.as_slice()[range],
            scale.as_slice()[b.id as usize],
            &mut out,
        ),
    }
    out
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
    /// The last round played locks.
    pub(super) solved_with_locks: bool,
    /// The play of the last solve without locks, while this one has some
    /// (`crate::without_locks`).
    pub(super) unlocked: Option<Box<Kept<super::without_locks::Play>>>,
    iso: bool,
    pub(super) dirty: bool,
}

impl Mw4Solver {
    pub fn new(spot: Arc<Mw4Spot>, storage: Storage) -> Self {
        let (regrets, strat) = Self::arenas(&spot, storage);
        Self {
            spot,
            storage,
            iteration: 0,
            algo: Algorithm::Dcfr,
            regrets,
            strat,
            pred: None,
            locks: HashMap::new(),
            solved_with_locks: false,
            unlocked: None,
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

    /// Every decision on every runout: node, board, and where its numbers are
    /// (block, offset).
    pub(super) fn decisions(&self) -> impl ParallelIterator<Item = (usize, usize, u32, u64)> + '_ {
        let boards = self.spot.boards.par_iter().enumerate();
        boards.flat_map_iter(move |(b, board)| {
            let street = self.spot.board.len() + board.dealt.len();
            let nodes = self.spot.tree.nodes.iter().enumerate();
            nodes
                .filter(move |(_, n)| {
                    matches!(n.kind, Kind::Action(_)) && n.street as usize + 3 == street
                })
                .map(move |(idx, n)| {
                    let at = self.block(n, board);
                    (idx, b, at.id, at.offset)
                })
        })
    }

    pub(super) fn lock_id(&self, idx: usize, board: usize) -> u32 {
        self.spot.tree.nodes[idx].block + self.spot.boards[board].ordinal
    }

    // Only the private training walk calls this and update(). A training
    // pass holds exclusive access to the solver. Each decision/runout has
    // its own immutable allocation range and is visited at most once in
    // the pass; parallel chance siblings have distinct runout ordinals.
    fn current(&self, b: Block) -> Buf {
        let mut sigma = Buf::for_overwrite(b.len);
        unsafe {
            self.regrets.read_f32(b.id, b.offset, b.len, &mut sigma);
        }
        if let Some(pred) = &self.pred {
            let mut prediction = Buf::for_overwrite(b.len);
            unsafe {
                pred.read_f32(b.id, b.offset, b.len, &mut prediction);
            }
            normalize::<true>(&mut sigma, b.nh, Some(&prediction));
        } else {
            normalize::<true>(&mut sigma, b.nh, None);
        }
        sigma
    }

    fn update(
        &self,
        b: Block,
        disc: Discounts,
        sigma: &[f32],
        reach: &[f64],
        values: &[f64],
        ev: &[f64],
    ) {
        let mut r = Buf::for_overwrite(b.len);
        let mut s = Buf::for_overwrite(b.len);
        let mut delta = Buf::for_overwrite(b.len);
        // SAFETY: disjoint blocks, see current().
        unsafe {
            self.regrets.read_f32(b.id, b.offset, b.len, &mut r);
            self.strat.read_f32(b.id, b.offset, b.len, &mut s);
        }
        // A fixed factor per hand cancels in regret matching. Divide by
        // compatible ROOT mass before narrowing to f32, so tiny priors
        // still learn and opponent reach along this line is preserved.
        let inv_mass = &self.spot.inv_mass[b.p];
        // Leave one ulp of headroom: (f32::MAX / 32767) * 32767
        // overflows when decoding a full-scale compressed regret.
        // Scale a hand's regrets and predictions together if any action would
        // overflow f32, preserving regret-matching proportions across actions.
        const LIMIT: f32 = f32::MAX.next_down();
        const LIMIT64: f64 = LIMIT as f64;
        for i in 0..b.nh {
            let mut peak = 0.0f64;
            for a in (0..b.len).step_by(b.nh) {
                let j = a + i;
                let d = (values[j] - ev[i]) * inv_mass[i];
                let old = f64::from(r[j]) * f64::from(if r[j] > 0.0 { disc.pos } else { disc.neg });
                peak = peak.max(d.abs()).max((old + d).abs());
            }
            let scale = if peak > LIMIT64 { LIMIT64 / peak } else { 1.0 };
            for a in (0..b.len).step_by(b.nh) {
                let j = a + i;
                let d = (values[j] - ev[i]) * inv_mass[i];
                let old = f64::from(r[j]) * f64::from(if r[j] > 0.0 { disc.pos } else { disc.neg });
                delta[j] = ((d * scale) as f32).clamp(-LIMIT, LIMIT);
                r[j] = (((old + d) * scale) as f32).clamp(-LIMIT, LIMIT);
                s[j] = s[j] * disc.strat + (reach[i] * f64::from(sigma[j])) as f32;
            }
        }
        // Deterministic rounding preserves the stabilizer of the board.
        unsafe {
            self.regrets.write_f32(b.id, b.offset, b.len, &r);
            self.strat.write_f32(b.id, b.offset, b.len, &s);
            if let Some(pred) = &self.pred {
                pred.write_f32(b.id, b.offset, b.len, &delta);
            }
        }
    }

    /// The solved (unlocked) strategy, including at a suit twin whose
    /// blocks have not been materialized yet. Safe for concurrent readers.
    pub(super) fn solved(&self, idx: usize, board: usize) -> Buf {
        let node = &self.spot.tree.nodes[idx];
        let Kind::Action(p) = node.kind else {
            unreachable!()
        };
        let (src, k) = if self.iso {
            self.spot.boards[board].canonical
        } else {
            (board, 0)
        };
        let b = self.block(node, &self.spot.boards[src]);
        let mut sigma = decoded(&self.strat, b);
        normalize::<false>(&mut sigma, b.nh, None);
        if src != board {
            let mut mapped = Buf::for_overwrite(b.len);
            for (row, to) in sigma.chunks_exact(b.nh).zip(mapped.chunks_exact_mut(b.nh)) {
                for (v, &j) in to.iter_mut().zip(&self.spot.group[k].hands[p]) {
                    *v = row[j];
                }
            }
            return mapped;
        }
        sigma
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
        let disc = Discounts::multiway(self.algo, NP, self.spot.board.len(), next, 0);
        for p in 0..NP {
            // Average conditional on holding each hand. Its prior cancels
            // as well, leaving only this player's action probabilities.
            let mut reach = self.spot.reach();
            reach[p] = &[1.0; crate::cards::NUM_COMBOS][..reach[p].len()];
            self.walk(0, 0, p, reach, Pass::Train(disc), &exit);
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
        }
        self.iteration = next;
        self.solved_with_locks = !self.locks.is_empty();
        true
    }

    // In a cash game these are values from here on: chips received less
    // FUTURE costs. Subtract every bet at its decision, saving a mass
    // evaluation at every showdown and making a fold worth exactly zero.
    // In a tournament every value is a prize delta from the root.
    //
    // Once `exit` was taken the values are not whole: nothing is learned
    // from them and the caller throws them away.
    fn walk(
        &self,
        idx: usize,
        board: usize,
        p: usize,
        reach: Reach<'_>,
        pass: Pass,
        exit: &Exit<'_>,
    ) -> Vec<f64> {
        let spot = &self.spot;
        let node = &spot.tree.nodes[idx];
        let b = &spot.boards[board];
        let nh = spot.hands[p].len();
        let n = if matches!(pass, Pass::Measure) {
            2 * nh
        } else {
            nh
        };
        let cash = spot.config.tree.icm.is_none();
        let mut out = vec![0.0; n];
        if cash && node.live & (1 << p) == 0 {
            return out;
        }
        match node.kind {
            Kind::Fold | Kind::Showdown => {
                if cash {
                    eval::gross(spot, idx, board, p, reach, &mut out[..nh]);
                } else {
                    eval::terminal_cfv_unchecked(spot, idx, board, p, reach, &mut out[..nh]);
                }
                if n > nh {
                    out.copy_within(..nh, nh);
                }
            }
            Kind::Chance(child) => {
                // Consecutive deals have no intervening decisions. Only
                // all-in flops can take this shortcut in a betting tree.
                let (child, all_in) = match spot.tree.nodes[child].kind {
                    Kind::Chance(river) => (river, true),
                    _ => (child, false),
                };
                let (deals, denom) = spot.deals(board, all_in);
                let results: Vec<_> = deals
                    .par_iter()
                    .enumerate()
                    .map(|(i, d)| {
                        if (self.iso && d.rep != i) || exit.now() {
                            return None;
                        }
                        // Every terminal and mass uses this board's filtered
                        // hands, so no blocked opponent can enter a payout.
                        Some(self.walk(child, d.board, p, reach, pass, exit))
                    })
                    .collect();
                if exit.left() {
                    return out;
                }
                for (i, d) in deals.iter().enumerate() {
                    let rep = if self.iso { d.rep } else { i };
                    let values = results[rep].as_ref().unwrap();
                    for (dst, src) in out.chunks_exact_mut(nh).zip(values.chunks_exact(nh)) {
                        if rep == i {
                            for (v, x) in dst.iter_mut().zip(src) {
                                *v += x;
                            }
                        } else {
                            for (v, &j) in dst.iter_mut().zip(&spot.group[d.perm].hands[p]) {
                                *v += src[j];
                            }
                        }
                    }
                }
                for v in &mut out {
                    *v /= denom;
                }
            }
            Kind::Action(actor) => {
                if node.actions.len() == 1 {
                    return self.walk(node.actions[0].1, board, p, reach, pass, exit);
                }
                let block = self.block(node, b);
                let free = !self.locks.contains_key(&block.id);
                let sigma = match pass {
                    Pass::Train(_) if free => self.current(block),
                    _ => self.average(idx, board),
                };
                let updating = actor == p && free && matches!(pass, Pass::Train(_));
                let mut values = Vec::with_capacity(if updating { block.len } else { 0 });
                if actor == p && free {
                    out[nh..].fill(f64::NEG_INFINITY);
                }
                let mass = (cash && actor == p).then(|| {
                    let mut mass = eval::compatible_mass_unchecked(spot, board, p, reach);
                    if let Some(m) = b.mirrors.as_ref().filter(|_| self.iso) {
                        for (i, &j) in m[p].iter().enumerate() {
                            mass[i] = mass[j];
                        }
                    }
                    mass
                });
                let line = |((_, child), sig): (&(Action, usize), &[f32])| {
                    let next = times(reach[actor], sig);
                    if actor != p && next.iter().all(|&x| x == 0.0) {
                        if let Pass::Train(disc) = pass {
                            self.fade(*child, board, p, reach[p], disc, exit);
                        }
                        return vec![0.0; n];
                    }
                    let mut r = reach;
                    r[actor] = &next;
                    self.walk(*child, board, p, r, pass, exit)
                };
                // The cards still to come keep the threads busy on later
                // streets. A river has none, and a turn has few to share.
                let lines: Vec<_> = if node.street as usize + 3 == spot.board.len() {
                    let sigma = sigma.par_chunks_exact(block.nh);
                    node.actions.par_iter().zip(sigma).map(line).collect()
                } else {
                    let sigma = sigma.chunks_exact(block.nh);
                    node.actions.iter().zip(sigma).map(line).collect()
                };
                if exit.left() {
                    return out;
                }
                let sigmas = sigma.chunks_exact(block.nh);
                for ((&(_, child), sig), mut v) in node.actions.iter().zip(sigmas).zip(lines) {
                    if actor != p {
                        for (dst, x) in out.iter_mut().zip(v) {
                            *dst += x;
                        }
                        continue;
                    }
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
                        if free {
                            out[i] = out[i].max(v[i]);
                        } else {
                            out[i] += sig[i - nh] as f64 * v[i];
                        }
                    }
                    if updating {
                        values.extend_from_slice(&v[..nh]);
                    }
                }
                if actor == p && free {
                    if let Pass::Train(disc) = pass {
                        let own = self.unblocked(p, b, reach[p]);
                        self.update(block, disc, &sigma, &own, &values, &out);
                    }
                }
            }
        }
        // Roundoff at a near-indifference must not split suit twins.
        if self.iso {
            if let Some(m) = &b.mirrors {
                for row in out.chunks_exact_mut(nh) {
                    for (i, &j) in m[p].iter().enumerate() {
                        row[i] = row[j];
                    }
                }
            }
        }
        out
    }

    /// `reach` without the hands that the board blocks.
    fn unblocked(&self, p: usize, board: &Board, reach: &[f64]) -> Vec<f64> {
        let hands = self.spot.hands[p].iter().zip(reach);
        hands
            .map(|(h, &w)| if h.mask & board.mask == 0 { w } else { 0.0 })
            .collect()
    }

    /// `walk` in training where an opponent never comes. Every value there
    /// is zero, but the old regrets still fade and our own average adds up.
    fn fade(
        &self,
        idx: usize,
        board: usize,
        p: usize,
        reach: &[f64],
        disc: Discounts,
        exit: &Exit<'_>,
    ) {
        let node = &self.spot.tree.nodes[idx];
        if node.live & (1 << p) == 0 {
            return;
        }
        match node.kind {
            Kind::Fold | Kind::Showdown => {}
            // After an all-in only cards are left, no decision. The one before it may
            // have no other card behind it, and must not be learned after a stop.
            Kind::Chance(child) if self.spot.tree.nodes[child].actions.is_empty() => {
                exit.now();
            }
            Kind::Chance(child) => {
                let (deals, _) = self.spot.deals(board, false);
                deals.par_iter().enumerate().for_each(|(i, d)| {
                    if (!self.iso || d.rep == i) && !exit.now() {
                        self.fade(child, d.board, p, reach, disc, exit);
                    }
                });
            }
            Kind::Action(actor) if actor != p || node.actions.len() == 1 => {
                for &(_, child) in &node.actions {
                    self.fade(child, board, p, reach, disc, exit);
                }
            }
            Kind::Action(_) => {
                let b = &self.spot.boards[board];
                let block = self.block(node, b);
                let free = !self.locks.contains_key(&block.id);
                let sigma = if free {
                    self.current(block)
                } else {
                    self.average(idx, board)
                };
                for (&(_, child), sig) in node.actions.iter().zip(sigma.chunks_exact(block.nh)) {
                    self.fade(child, board, p, &times(reach, sig), disc, exit);
                }
                if free && !exit.left() {
                    let zeros = vec![0.0; block.len];
                    let own = self.unblocked(p, b, reach);
                    self.update(block, disc, &sigma, &own, &zeros, &zeros);
                }
            }
        }
    }

    pub(super) fn measure(
        &self,
        idx: usize,
        board: usize,
        p: usize,
        reach: Reach<'_>,
        exit: &Exit<'_>,
    ) -> Vec<f64> {
        self.walk(idx, board, p, reach, Pass::Measure, exit)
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
        let mut root = 0;
        while let [(_, child)] = spot.tree.nodes[root].actions.as_slice() {
            root = *child;
        }
        let seat = |p: usize| {
            let w = &spot.weights[p];
            let dot = |row: &[f64]| {
                row.iter().zip(w).map(|(v, &w)| v * w).sum::<f64>() / spot.root_mass()
            };
            // With no decision before showdown, price net chips directly.
            // A guaranteed chop then stays exactly zero through averaging.
            if spot.tree.nodes[root].kind == Kind::Showdown {
                let mut net = vec![0.; w.len()];
                eval::terminal_cfv_unchecked(spot, root, 0, p, spot.reach(), &mut net);
                return (dot(&net), 0.0);
            }
            let v = self.walk(root, 0, p, spot.reach(), Pass::Measure, &exit);
            let ev = dot(&v[..w.len()]);
            let gap = (dot(&v[w.len()..]) - ev).max(0.0);
            if spot.config.tree.icm.is_none() {
                (ev - spot.config.tree.root_put(), gap)
            } else {
                (ev, gap)
            }
        };
        let seats: Vec<_> = (0..NP).into_par_iter().map(seat).collect();
        let evs = std::array::from_fn(|p| seats[p].0);
        let gaps = std::array::from_fn(|p| seats[p].1);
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
        // A failed device download can mark even an unreduced tree dirty.
        // Its suit-related boards are independent (e.g. asymmetric locks).
        if !self.iso {
            self.dirty = false;
            return;
        }
        if !self.dirty {
            return;
        }
        for (i, b) in self.spot.boards.iter().enumerate() {
            let (src, k) = b.canonical;
            if src == i {
                continue;
            }
            for n in &self.spot.tree.nodes {
                let Kind::Action(p) = n.kind else { continue };
                if n.street as usize + 3 != self.spot.board.len() + b.dealt.len() {
                    continue;
                }
                let from = self.block(n, &self.spot.boards[src]);
                let to = self.block(n, b);
                let map = &self.spot.group[k].hands[p];
                for store in [&mut self.regrets, &mut self.strat]
                    .into_iter()
                    .chain(self.pred.iter_mut())
                {
                    copy_block(store, from, to, map);
                }
            }
        }
        self.dirty = false;
    }
}

fn times(reach: &[f64], sigma: &[f32]) -> Vec<f64> {
    let each = reach.iter().zip(sigma);
    each.map(|(w, &s)| w * f64::from(s)).collect()
}

pub(super) fn valid_strategy(sigma: &[f32], nh: usize) -> bool {
    sigma.iter().all(|x| (0.0..=1.0).contains(x))
        && (0..nh).all(|i| {
            let sum: f64 = sigma[i..].iter().step_by(nh).map(|&v| f64::from(v)).sum();
            (sum - 1.0).abs() <= 1e-5
        })
}

fn copy_block(store: &mut Store, from: Block, to: Block, map: &[usize]) {
    fn copy<T: Copy>(v: &mut [T], from: Block, to: Block, map: &[usize]) {
        for a in (0..from.len).step_by(from.nh) {
            for (i, &j) in map.iter().enumerate() {
                v[to.offset as usize + a + i] = v[from.offset as usize + a + j];
            }
        }
    }
    match store {
        Store::F32(v) => copy(v.as_mut_slice(), from, to, map),
        Store::I16 { q, scale } => {
            copy(q.as_mut_slice(), from, to, map);
            scale.as_mut_slice()[to.id as usize] = scale.as_slice()[from.id as usize];
        }
        Store::U16 { q, scale } => {
            copy(q.as_mut_slice(), from, to, map);
            scale.as_mut_slice()[to.id as usize] = scale.as_slice()[from.id as usize];
        }
    }
}
