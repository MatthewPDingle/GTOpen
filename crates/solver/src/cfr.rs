//! Discounted CFR engine with alternating updates, vectorized over hands and
//! parallelized over chance-node branches.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    game::{fold_cfv, showdown_cfv, Dealt, Spot},
    scratch::Buf,
    store::{Storage, Store},
    tree::{Node, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, SENTINEL},
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Algorithm {
    /// Discounted CFR (Brown & Sandholm): alpha=1.5, beta=0, gamma=4 (the
    /// paper's 2 needs about a tenth more iterations here, see `Discounts`).
    Dcfr,
    /// CFR+ style: regrets floored at zero, quadratic strategy averaging.
    CfrPlus,
    /// Predictive CFR+ (Farina, Kroer & Sandholm): CFR+ regret flooring, with
    /// the last instantaneous regret added as a prediction when computing the
    /// current strategy.
    PcfrPlus,
}

impl Algorithm {
    /// Canonical tag for save headers; [`Algorithm::parse`] accepts it back.
    pub fn name(self) -> &'static str {
        match self {
            Algorithm::Dcfr => "dcfr",
            Algorithm::CfrPlus => "cfr+",
            Algorithm::PcfrPlus => "pcfr+",
        }
    }

    pub fn parse(s: &str) -> Result<Algorithm, String> {
        match s.to_ascii_lowercase().replace(['-', '_', '+'], "").as_str() {
            "dcfr" => Ok(Algorithm::Dcfr),
            "cfr" | "cfrplus" => Ok(Algorithm::CfrPlus),
            "pcfr" | "pcfrplus" => Ok(Algorithm::PcfrPlus),
            _ => Err(format!("unknown algorithm {s:?} (use dcfr, cfr+ or pcfr+)")),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Discounts {
    pub pos: f32,
    pub neg: f32,
    pub strat: f32,
}

impl Discounts {
    /// Iteration `t` of a solve that starts with `board_cards` cards dealt.
    /// One that starts on the river counts iteration t as t^2, as the paper
    /// does. A few kinds of hands against bluff catchers there trade the same
    /// mistakes back and forth, and an average that leans on the latest
    /// iterations keeps more of them: with t^4 such rivers took up to four
    /// times the iterations, and ordinary rivers, solved in a moment, only
    /// gained a tenth. Turns and flops with such ranges break even.
    pub fn for_solve(algo: Algorithm, board_cards: usize, t: u32) -> Discounts {
        let mut d = Self::for_iteration(algo, t);
        if algo == Algorithm::Dcfr && board_cards == 5 {
            let t = t as f64;
            d.strat = (t / (t + 1.0)).powi(2) as f32;
        }
        d
    }

    /// Iteration `t` of a solve from the flop or the turn. The engines go
    /// through `for_solve`.
    pub fn for_iteration(algo: Algorithm, t: u32) -> Discounts {
        let t = t as f64;
        match algo {
            Algorithm::Dcfr => {
                let ta = t.powf(1.5);
                Discounts {
                    pos: (ta / (ta + 1.0)) as f32,
                    neg: 0.5,
                    // Iteration t counts t^4 in the average strategy. Measured
                    // against t^2 (2026-12-23, issue #78): 7 to 15% fewer
                    // iterations to 0.3% of the pot on flops and turns, two
                    // and three players, and hand EVs no further from a long
                    // solve's; t^3 gains a little less, t^6 no more.
                    strat: (t / (t + 1.0)).powi(4) as f32,
                }
            }
            // RM+ flooring: multiplying a negative cumulative regret by 0
            // before adding the new delta equals max(R + r, 0) over time.
            Algorithm::CfrPlus | Algorithm::PcfrPlus => Discounts {
                pos: 1.0,
                neg: 0.0,
                strat: (t / (t + 1.0)).powi(2) as f32,
            },
        }
    }
}

pub struct Solver {
    pub spot: Arc<Spot>,
    /// Arena storage mode (f32 or 16-bit compressed with per-node scaling).
    pub storage: Storage,
    /// Cumulative regrets per player (indexed by node data_offset).
    pub regrets: [Store; 2],
    /// Cumulative (weighted) strategy per player.
    pub strat: [Store; 2],
    /// PCFR+ prediction arenas (last instantaneous regrets), lazily allocated
    /// on the first PCFR+ iteration.
    pub preds: Option<Box<[Store; 2]>>,
    pub iteration: u32,
    pub algo: Algorithm,
    /// Locked strategies: node index -> fixed sigma (na*nh). Locked nodes are
    /// excluded from regret/strategy updates and play the fixed strategy.
    pub locks: std::collections::HashMap<u32, Vec<f32>>,
    /// Display labels for locked nodes (path descriptions), node index keyed.
    pub lock_labels: std::collections::HashMap<u32, String>,
    /// The two players' position names, first to act first (e.g. BB, BTN).
    /// Labels only: nothing in the solve reads them. Kept in saves.
    pub positions: Option<[String; 2]>,
    /// Undo/redo history of lock edits (session only, never saved).
    pub(crate) lock_history: crate::lock_history::LockHistory,
    /// Running least-exploitable fits (node index keyed; session only).
    /// A fitted node keeps learning, steered by a bounty; see `fit.rs`.
    pub(crate) fits: std::collections::HashMap<u32, crate::fit::FitConstraint>,
    /// "Trust the read" (Restricted Nash Response, see `rnr.rs`): with
    /// probability `trust` the profiled villain plays his profile locks,
    /// otherwise he plays freely. `None` (or 1.0) = today's full exploit.
    pub(crate) trust: Option<f32>,
    /// The free villain's own arenas while the dial is on (`rnr.rs`); the
    /// main arenas stay the read villain's (today's locked solve).
    pub(crate) free_arenas: Option<Box<crate::rnr::FreeArenas>>,
    /// Bumped by every restart (`restart_averages`, `restart_after_locks`), so
    /// a GPU solve holding its own arenas can restart too
    /// (`GpuSolver::update_locks`).
    pub average_epoch: u32,
    /// What the latest restart left of the solve.
    pub(crate) kept: crate::rnr::Kept,
    /// A lock was set, changed or removed since the last solve step: what the
    /// averages hold answers another game (`warm.rs`).
    pub(crate) locks_moved: bool,
    /// The regrets of this unsolved solver come from another solve
    /// (`carry_regrets`); `begin_carried` starts the clock to match.
    pub(crate) carried: bool,
    /// Exploit suit symmetries by traversing one chance branch per orbit.
    pub use_isomorphism: bool,
    /// Non-representative branches hold stale data until symmetrize() runs.
    sym_dirty: bool,
    #[cfg(test)]
    traversal_visits: std::sync::atomic::AtomicUsize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub iteration: u32,
    pub exploit_chips: f64,
    pub exploit_pct_pot: f64,
    pub elapsed_secs: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RunOptions {
    pub max_iterations: u32,
    /// Target exploitability as a percentage of the starting pot (e.g. 0.3).
    pub target_exploit_pct: f64,
    /// How often (in iterations) to measure exploitability.
    pub check_every: u32,
}

impl Default for RunOptions {
    fn default() -> Self {
        RunOptions {
            max_iterations: 1000,
            target_exploit_pct: 0.3,
            check_every: 25,
        }
    }
}

impl Solver {
    /// One externally reached continuation sweep for an integrated research game.
    /// Returns unnormalized counterfactual values BEFORE this player's updates.
    /// The caller owns alternating-player order, iteration numbers, chance
    /// weights and the conversion from the postflop half-pot utility convention.
    /// No per-leaf range normalization is performed. Disable suit isomorphism:
    /// arbitrary external reaches need not preserve the original suit orbits.
    #[cfg(feature = "preflop-research")]
    pub fn research_continuation_sweep(
        &mut self,
        p: usize,
        t: u32,
        own: &[f32],
        opponent: &[f32],
    ) -> Result<Vec<f32>, String> {
        if p > 1 || t == 0 || self.use_isomorphism || self.algo != Algorithm::CfrPlus {
            return Err(
                "research continuation requires p=0/1, t>0, CFR+ and no isomorphism".into(),
            );
        }
        if own.len() != self.spot.hands[p].len()
            || opponent.len() != self.spot.hands[1 - p].len()
            || own
                .iter()
                .chain(opponent)
                .any(|x| !x.is_finite() || *x < 0.)
        {
            return Err("invalid continuation reaches".into());
        }
        self.iteration = t;
        let mut out = vec![0.; own.len()];
        self.cfr(
            0,
            p,
            own,
            opponent,
            Dealt::default(),
            &Discounts::for_solve(self.algo, self.spot.board.len(), t),
            false,
            &mut out,
        );
        Ok(out)
    }

    pub fn new(spot: Arc<Spot>) -> Solver {
        Solver::with_storage(spot, Storage::F32)
    }

    pub fn with_storage(spot: Arc<Spot>, storage: Storage) -> Solver {
        let num_nodes = spot.tree.nodes.len();
        let ds = spot.tree.data_size;
        let signed = |len: u64| match storage {
            Storage::F32 => Store::f32(len),
            Storage::Compressed => Store::i16(len, num_nodes),
        };
        let unsigned = |len: u64| match storage {
            Storage::F32 => Store::f32(len),
            Storage::Compressed => Store::u16(len, num_nodes),
        };
        Solver {
            spot,
            storage,
            regrets: [signed(ds[0]), signed(ds[1])],
            strat: [unsigned(ds[0]), unsigned(ds[1])],
            preds: None,
            iteration: 0,
            algo: Algorithm::Dcfr,
            locks: std::collections::HashMap::new(),
            lock_labels: std::collections::HashMap::new(),
            positions: None,
            lock_history: Default::default(),
            fits: std::collections::HashMap::new(),
            trust: None,
            free_arenas: None,
            average_epoch: 0,
            kept: Default::default(),
            locks_moved: false,
            carried: false,
            use_isomorphism: true,
            sym_dirty: false,
            #[cfg(test)]
            traversal_visits: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// A private copy of the solve: the same tree (shared), arenas, iteration
    /// and locks, with no edit history. What is done to the copy (a lock, more
    /// iterations) leaves this solver as it is. Refused while a fit is being
    /// steered or the "trust the read" dial is on: those keep state of their
    /// own that a copy would not carry.
    pub fn fork(&self) -> Result<Solver, String> {
        if !self.fits.is_empty() {
            return Err("a least-exploitable fit is still being steered".to_string());
        }
        if self.trust.is_some() || self.free_arenas.is_some() {
            return Err("the \"trust the read\" dial is on".to_string());
        }
        Ok(Solver {
            spot: self.spot.clone(),
            storage: self.storage,
            regrets: [self.regrets[0].duplicate(), self.regrets[1].duplicate()],
            strat: [self.strat[0].duplicate(), self.strat[1].duplicate()],
            preds: self
                .preds
                .as_ref()
                .map(|p| Box::new([p[0].duplicate(), p[1].duplicate()])),
            iteration: self.iteration,
            algo: self.algo,
            locks: self.locks.clone(),
            lock_labels: self.lock_labels.clone(),
            positions: self.positions.clone(),
            lock_history: Default::default(),
            fits: std::collections::HashMap::new(),
            trust: None,
            free_arenas: None,
            average_epoch: self.average_epoch,
            kept: self.kept,
            locks_moved: self.locks_moved,
            carried: self.carried,
            use_isomorphism: self.use_isomorphism,
            sym_dirty: self.sym_dirty,
            #[cfg(test)]
            traversal_visits: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// Forget what was learned at every decision from `node_idx` down (the
    /// sums behind the average strategies, and with `regrets` the regrets
    /// too), as if those decisions had never been visited. Locked decisions
    /// keep their lock. For a line that was hardly ever played: what little
    /// was gathered there answers play that is no longer made, and left in
    /// the sums it would weigh on the average for hundreds of rounds.
    pub fn forget_below(&mut self, node_idx: u32, regrets: bool) {
        let spot = self.spot.clone();
        let mut todo = vec![node_idx];
        while let Some(idx) = todo.pop() {
            let node = &spot.tree.nodes[idx as usize];
            let slots = match node.kind {
                KIND_ACTION => node.num_children as usize,
                KIND_CHANCE => 52,
                _ => continue,
            };
            let first = node.children_start as usize;
            todo.extend(
                spot.tree.children[first..first + slots]
                    .iter()
                    .filter(|&&c| c != crate::tree::SENTINEL),
            );
            if node.kind != KIND_ACTION || self.locks.contains_key(&idx) {
                continue;
            }
            let p = node.player as usize;
            let n = node.num_children as usize * spot.hands[p].len();
            let zero = vec![0f32; n];
            unsafe {
                self.strat[p].write_f32(idx, node.data_offset, n, &zero);
                if regrets {
                    self.regrets[p].write_f32(idx, node.data_offset, n, &zero);
                    if let Some(preds) = &self.preds {
                        preds[p].write_f32(idx, node.data_offset, n, &zero);
                    }
                }
            }
        }
        self.mark_sym_dirty();
    }

    /// Actual bytes held by the solver data arenas.
    pub fn arena_bytes(&self) -> u64 {
        let mut total: u64 = self
            .regrets
            .iter()
            .chain(self.strat.iter())
            .map(Store::bytes)
            .sum();
        if let Some(preds) = &self.preds {
            total += preds.iter().map(Store::bytes).sum::<u64>();
        }
        if let Some(f) = &self.free_arenas {
            total += f.bytes();
        }
        total
    }

    /// True once the PCFR+ prediction arenas exist (they are allocated
    /// lazily on the first PCFR+ iteration — the server re-checks its RAM
    /// cap before switching an already-built spot to PCFR+).
    pub fn has_preds(&self) -> bool {
        self.preds.is_some()
    }

    fn ensure_preds(&mut self) {
        if self.preds.is_some() {
            return;
        }
        let num_nodes = self.spot.tree.nodes.len();
        let ds = self.spot.tree.data_size;
        let mk = |len: u64| match self.storage {
            Storage::F32 => Store::f32(len),
            Storage::Compressed => Store::i16(len, num_nodes),
        };
        self.preds = Some(Box::new([mk(ds[0]), mk(ds[1])]));
    }

    pub fn iterate(&mut self) {
        if self.algo == Algorithm::PcfrPlus && self.preds.is_none() {
            self.ensure_preds();
        }
        if !self.fits.is_empty() {
            self.prepare_fits();
        }
        self.sym_dirty = true;
        self.locks_moved = false;
        self.iteration += 1;
        let disc = Discounts::for_solve(self.algo, self.spot.board.len(), self.iteration);
        let rnr = self.rnr_active();
        self.sync_free_arenas(rnr);
        for p in 0..2usize {
            let nh = self.spot.hands[p].len();
            let mut out = Buf::zeroed(nh);
            match rnr {
                // the hero best-responds to the read/free mixture
                Some(r) if p != r.villain => self.cfr_rnr_hero(&r, &disc, &mut out),
                // the read villain (locks bind, main arenas), then the free
                // villain (profile locks off, his own arenas)
                Some(_) => {
                    for free in [false, true] {
                        out.fill(0.0);
                        self.cfr(
                            0,
                            p,
                            &self.spot.weights[p],
                            &self.spot.weights[1 - p],
                            Dealt::default(),
                            &disc,
                            free,
                            &mut out,
                        );
                    }
                }
                None => self.cfr(
                    0,
                    p,
                    &self.spot.weights[p],
                    &self.spot.weights[1 - p],
                    Dealt::default(),
                    &disc,
                    false,
                    &mut out,
                ),
            }
        }
        if !self.fits.is_empty() {
            self.fit_dual_step();
        }
    }

    /// Run until convergence or stop. The callback receives progress after each
    /// exploitability check; returning `false` stops the run.
    pub fn run(
        &mut self,
        opts: &RunOptions,
        stop: &AtomicBool,
        mut on_progress: impl FnMut(&Progress),
    ) -> Progress {
        let start = std::time::Instant::now();
        let mut last = Progress {
            iteration: self.iteration,
            exploit_chips: f64::NAN,
            exploit_pct_pot: f64::NAN,
            elapsed_secs: 0.0,
        };
        while self.iteration < opts.max_iterations && !stop.load(Ordering::Relaxed) {
            self.iterate();
            let check = self.iteration.is_multiple_of(opts.check_every.max(1))
                || self.iteration >= opts.max_iterations;
            if check {
                let e = self.exploitability();
                last = Progress {
                    iteration: self.iteration,
                    exploit_chips: e,
                    exploit_pct_pot: e / self.spot.tree.config.starting_pot * 100.0,
                    elapsed_secs: start.elapsed().as_secs_f64(),
                };
                on_progress(&last);
                if last.exploit_pct_pot <= opts.target_exploit_pct {
                    break;
                }
            }
        }
        last
    }

    #[inline]
    fn node(&self, idx: u32) -> &Node {
        &self.spot.tree.nodes[idx as usize]
    }

    #[inline]
    fn child_of(&self, node: &Node, i: usize) -> u32 {
        self.spot.tree.children[node.children_start as usize + i]
    }

    /// The lock in force at a node. `free` = the free villain's view under
    /// "trust the read": profile locks (the read) do not bind him; manual
    /// point locks still do.
    #[inline]
    pub(crate) fn lock_view(&self, node_idx: u32, free: bool) -> Option<&Vec<f32>> {
        let lock = self.locks.get(&node_idx)?;
        if free && self.is_read_lock(node_idx) {
            None
        } else {
            Some(lock)
        }
    }

    /// The (regret, strategy, prediction) arenas player `p` learns in: the
    /// free villain's own arenas under the free view while the dial is on,
    /// otherwise the main arenas.
    #[inline]
    pub(crate) fn arenas(&self, p: usize, free: bool) -> (&Store, &Store, Option<&Store>) {
        if free {
            if let Some(f) = self.free_arenas.as_deref().filter(|f| f.villain == p) {
                return (&f.regrets, &f.strat, f.preds.as_ref());
            }
        }
        (
            &self.regrets[p],
            &self.strat[p],
            self.preds.as_deref().map(|b| &b[p]),
        )
    }

    /// Current strategy from regret matching (or the locked strategy),
    /// written into `sigma` (na*nh). `free`: see `lock_view`.
    pub(crate) fn current_strategy(
        &self,
        node_idx: u32,
        node: &Node,
        sigma: &mut [f32],
        free: bool,
    ) {
        if let Some(lock) = self.lock_view(node_idx, free) {
            sigma.copy_from_slice(lock);
            return;
        }
        let p = node.player as usize;
        let nh = self.spot.hands[p].len();
        let na = node.num_children as usize;
        let n = na * nh;
        let off = node.data_offset;
        let (regrets, _, preds) = self.arenas(p, free);
        let preds = if self.algo == Algorithm::PcfrPlus {
            preds
        } else {
            None
        };
        match (regrets, preds) {
            (Store::F32(rb), None) => {
                regret_match(unsafe { rb.slice(off, n) }, na, nh, sigma);
            }
            (Store::F32(rb), Some(pred)) => {
                let r = unsafe { rb.slice(off, n) };
                let pr = match pred {
                    Store::F32(pb) => unsafe { pb.slice(off, n) },
                    _ => unreachable!("prediction store mismatch"),
                };
                for i in 0..n {
                    sigma[i] = r[i].max(0.0) + pr[i];
                }
                regret_match_inplace(sigma, na, nh);
            }
            (Store::I16 { q, .. }, None) => {
                // Regret matching normalizes per hand, so the scale cancels:
                // match directly on the quantized values.
                regret_match_q(unsafe { q.slice(off, n) }, na, nh, sigma);
            }
            (Store::I16 { q, scale }, Some(pred)) => {
                let qr = unsafe { q.slice(off, n) };
                let kr = unsafe { scale.read_at(node_idx as usize) } / 32767.0;
                let (qp, kp) = match pred {
                    Store::I16 { q, scale } => (
                        unsafe { q.slice(off, n) },
                        unsafe { scale.read_at(node_idx as usize) } / 32767.0,
                    ),
                    _ => unreachable!("prediction store mismatch"),
                };
                for i in 0..n {
                    sigma[i] = qr[i].max(0) as f32 * kr + qp[i] as f32 * kp;
                }
                regret_match_inplace(sigma, na, nh);
            }
            _ => unreachable!("regret store mismatch"),
        }
    }

    /// Apply the regret/strategy (and PCFR+ prediction) update at an action
    /// node owned by traverser `p`. `out` holds the sigma-weighted node value.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update_node(
        &self,
        node_idx: u32,
        node: &Node,
        p: usize,
        sigma: &[f32],
        vals: &[f32],
        out: &[f32],
        reach_p: &[f32],
        disc: &Discounts,
        free: bool,
    ) {
        let nh = self.spot.hands[p].len();
        let na = node.num_children as usize;
        let n = na * nh;
        let off = node.data_offset;
        let (regret_store, strat_store, preds) = self.arenas(p, free);
        let preds = if self.algo == Algorithm::PcfrPlus {
            preds
        } else {
            None
        };
        match self.storage {
            Storage::F32 => {
                let regrets = match regret_store {
                    Store::F32(b) => unsafe { b.slice(off, n) },
                    _ => unreachable!(),
                };
                let strat = match strat_store {
                    Store::F32(b) => unsafe { b.slice(off, n) },
                    _ => unreachable!(),
                };
                for a in 0..na {
                    let base = a * nh;
                    for i in 0..nh {
                        let r = regrets[base + i];
                        let d = if r > 0.0 { disc.pos } else { disc.neg };
                        regrets[base + i] = r * d + (vals[base + i] - out[i]);
                        strat[base + i] =
                            strat[base + i] * disc.strat + reach_p[i] * sigma[base + i];
                    }
                }
                if let Some(preds) = preds {
                    let pr = match preds {
                        Store::F32(b) => unsafe { b.slice(off, n) },
                        _ => unreachable!(),
                    };
                    for a in 0..na {
                        let base = a * nh;
                        for i in 0..nh {
                            pr[base + i] = vals[base + i] - out[i];
                        }
                    }
                }
            }
            Storage::Compressed => {
                // Fused decode+update+max pass, then one quantize pass.
                let (rq, rscale) = match regret_store {
                    Store::I16 { q, scale } => (unsafe { q.slice(off, n) }, scale),
                    _ => unreachable!(),
                };
                let (sq, sscale) = match strat_store {
                    Store::U16 { q, scale } => (unsafe { q.slice(off, n) }, scale),
                    _ => unreachable!(),
                };
                let kr = unsafe { rscale.read_at(node_idx as usize) } / 32767.0;
                // Fold the strategy discount into the decode constant.
                let kss = unsafe { sscale.read_at(node_idx as usize) } / 65535.0 * disc.strat;
                let mut rbuf = Buf::for_overwrite(n);
                let mut sbuf = Buf::for_overwrite(n);
                let mut rmax = 0f32;
                let mut smax = 0f32;
                for a in 0..na {
                    let base = a * nh;
                    for i in 0..nh {
                        let qv = rq[base + i];
                        let d = if qv > 0 { disc.pos } else { disc.neg };
                        let nr = qv as f32 * kr * d + (vals[base + i] - out[i]);
                        rbuf[base + i] = nr;
                        rmax = rmax.max(nr.abs());
                    }
                    for i in 0..nh {
                        let s = sq[base + i] as f32 * kss + reach_p[i] * sigma[base + i];
                        sbuf[base + i] = s;
                        smax = smax.max(s);
                    }
                }
                unsafe {
                    let seed = ((self.iteration as u64) << 32) | node_idx as u64;
                    rscale.write_at(
                        node_idx as usize,
                        crate::store::quantize_i16_unbiased(&rbuf, rmax, rq, seed),
                    );
                    sscale.write_at(
                        node_idx as usize,
                        crate::store::quantize_u16_unbiased(
                            &sbuf,
                            smax,
                            sq,
                            seed ^ 0xD1B54A32D192ED03,
                        ),
                    );
                }
                if let Some(preds) = preds {
                    let mut pmax = 0f32;
                    for a in 0..na {
                        let base = a * nh;
                        for i in 0..nh {
                            let delta = vals[base + i] - out[i];
                            rbuf[base + i] = delta;
                            pmax = pmax.max(delta.abs());
                        }
                    }
                    let (pq, pscale) = match preds {
                        Store::I16 { q, scale } => (unsafe { q.slice(off, n) }, scale),
                        _ => unreachable!(),
                    };
                    unsafe {
                        pscale.write_at(
                            node_idx as usize,
                            crate::store::quantize_i16(&rbuf, pmax, pq),
                        );
                    }
                }
            }
        }
    }

    /// Vector-form CFR traversal for traverser `p`.
    /// `out` must be zeroed on entry; receives counterfactual values for p's hands.
    #[allow(clippy::too_many_arguments)]
    fn cfr(
        &self,
        node_idx: u32,
        p: usize,
        reach_p: &[f32],
        reach_o: &[f32],
        dealt: Dealt,
        disc: &Discounts,
        free: bool,
        out: &mut [f32],
    ) {
        #[cfg(test)]
        self.traversal_visits.fetch_add(1, Ordering::Relaxed);
        // Zero opponent reach makes counterfactual values zero, but NOT the
        // traverser's own realization-weighted average-strategy update.
        // Visiting these branches also applies their regret discounts. Skipping
        // them leaves stale averages and can prevent deep all-in convergence.
        let node = self.node(node_idx);
        // Leaves and action-free all-in runouts have no learning state.
        if matches!(node.kind, KIND_TERM_FOLD | KIND_TERM_SHOWDOWN | KIND_CHANCE)
            && reach_o.iter().all(|&r| r <= 0.0)
            && (node.kind != KIND_CHANCE || self.action_free_runout(node))
        {
            return;
        }
        let spot = &*self.spot;
        match node.kind {
            KIND_TERM_FOLD => {
                let amount = spot.fold_payoff(node_idx, node, p);
                fold_cfv(
                    &spot.hands[p],
                    &spot.hands[1 - p],
                    reach_o,
                    &spot.same_combo[p],
                    amount,
                    out,
                );
            }
            KIND_TERM_SHOWDOWN => {
                let eval = spot.river.get(&dealt);
                let (t_win, t_lose, t_tie) = spot.showdown_payoffs(node_idx, node, p);
                showdown_cfv(
                    eval,
                    p,
                    &spot.hands[p],
                    &spot.hands[1 - p],
                    reach_o,
                    &spot.same_combo[p],
                    t_win,
                    t_lose,
                    t_tie,
                    out,
                );
            }
            KIND_CHANCE => {
                self.chance_node(
                    node,
                    p,
                    reach_p,
                    reach_o,
                    dealt,
                    out,
                    |s, c, rp, ro, d, o| s.cfr(c, p, rp, ro, d, disc, free, o),
                );
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                if node.player as usize == p {
                    let nh = spot.hands[p].len();
                    let locked = self.lock_view(node_idx, free).is_some();
                    let mut sigma = Buf::for_overwrite(na * nh);
                    self.current_strategy(node_idx, node, &mut sigma, free);
                    let mut vals = Buf::zeroed(na * nh);
                    let mut reach_buf = Buf::for_overwrite(nh);
                    for a in 0..na {
                        let sig = &sigma[a * nh..(a + 1) * nh];
                        for i in 0..nh {
                            reach_buf[i] = reach_p[i] * sig[i];
                        }
                        self.cfr(
                            self.child_of(node, a),
                            p,
                            &reach_buf,
                            reach_o,
                            dealt,
                            disc,
                            free,
                            &mut vals[a * nh..(a + 1) * nh],
                        );
                    }
                    if !self.fits.is_empty() {
                        if let Some(fit) = self.fits.get(&node_idx) {
                            fit.apply(&sigma, reach_p, &mut vals, na, nh);
                        }
                    }
                    for a in 0..na {
                        let sig = &sigma[a * nh..(a + 1) * nh];
                        let val = &vals[a * nh..(a + 1) * nh];
                        for i in 0..nh {
                            out[i] += sig[i] * val[i];
                        }
                    }
                    if !locked {
                        self.update_node(
                            node_idx, node, p, &sigma, &vals, out, reach_p, disc, free,
                        );
                    }
                } else {
                    let o = 1 - p;
                    let nh_o = spot.hands[o].len();
                    let mut sigma = Buf::for_overwrite(na * nh_o);
                    self.current_strategy(node_idx, node, &mut sigma, free);
                    let nh = spot.hands[p].len();
                    let mut reach_buf = Buf::for_overwrite(nh_o);
                    let mut child_out = Buf::for_overwrite(nh);
                    for a in 0..na {
                        let sig = &sigma[a * nh_o..(a + 1) * nh_o];
                        for j in 0..nh_o {
                            reach_buf[j] = reach_o[j] * sig[j];
                        }
                        child_out.fill(0.0);
                        self.cfr(
                            self.child_of(node, a),
                            p,
                            reach_p,
                            &reach_buf,
                            dealt,
                            disc,
                            free,
                            &mut child_out,
                        );
                        for i in 0..nh {
                            out[i] += child_out[i];
                        }
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    /// TreeBuilder gives ordinary chance nodes action-node children; all-in
    /// runouts have homogeneous chance/terminal chains instead. One path thus
    /// distinguishes the two, with at most two streets and no per-node cache.
    /// Tests compare this classification with every descendant in built trees.
    #[inline]
    pub(crate) fn action_free_runout(&self, node: &Node) -> bool {
        if node.kind != KIND_CHANCE {
            return false;
        }
        let mut current = node;
        loop {
            match current.kind {
                KIND_CHANCE => {
                    let start = current.children_start as usize;
                    let children =
                        &self.spot.tree.children[start..start + current.num_children as usize];
                    let Some(&child) = children.iter().find(|&&c| c != SENTINEL) else {
                        return false;
                    };
                    let next = self.node(child);
                    if next.kind == KIND_CHANCE && next.street <= current.street {
                        return false;
                    }
                    current = next;
                }
                KIND_TERM_FOLD | KIND_TERM_SHOWDOWN => return true,
                _ => return false,
            }
        }
    }

    /// Shared chance-node logic for all traversal kinds. `recurse` is called
    /// per valid card with fresh reach vectors and a zeroed output buffer.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn chance_node<F>(
        &self,
        node: &Node,
        p: usize,
        reach_p: &[f32],
        reach_o: &[f32],
        dealt: Dealt,
        out: &mut [f32],
        recurse: F,
    ) where
        F: Fn(&Self, u32, &[f32], &[f32], Dealt, &mut [f32]) + Sync,
    {
        let spot = &*self.spot;
        let nh = spot.hands[p].len();
        let nh_o = spot.hands[1 - p].len();
        let divisor = (46 - node.street as i32) as f32; // turn: 45, river: 44

        let mut cards_arr = [0u8; 52];
        let mut ncards = 0usize;
        for c in 0..52u8 {
            if spot.tree.children[node.children_start as usize + c as usize] != SENTINEL
                && !dealt.contains(c)
            {
                cards_arr[ncards] = c;
                ncards += 1;
            }
        }
        let cards = &cards_arr[..ncards];

        // Suit isomorphism: group cards into orbits under the suit symmetries
        // that fix the board and dealt cards; traverse one representative per
        // orbit and synthesize the others via hand-index permutation
        // (cfv_c[h] == cfv_rep[sigma(h)] exactly, because orbit branches share
        // their strategy by construction).
        let mut rep_of = [255u8; 52];
        let mut perm_of = [0usize; 52];
        if self.use_isomorphism && spot.suit_perms.len() > 1 {
            let valid = spot.perms_fixing(&dealt);
            for &c in cards {
                let mut rep = c;
                let mut k_rep = 0usize;
                for &k in &valid {
                    let pc = crate::cards::permute_card(c, &spot.suit_perms[k]);
                    if pc < rep {
                        rep = pc;
                        k_rep = k;
                    }
                }
                rep_of[c as usize] = rep;
                perm_of[c as usize] = k_rep;
            }
        } else {
            for &c in cards {
                rep_of[c as usize] = c;
            }
        }
        let mut reps_arr = [0u8; 52];
        let mut nreps = 0usize;
        for &c in cards {
            if rep_of[c as usize] == c {
                reps_arr[nreps] = c;
                nreps += 1;
            }
        }
        let reps = &reps_arr[..nreps];

        // Parallelize when children start betting rounds (not bare runouts).
        let parallel = cards
            .first()
            .map(|&c| {
                let child = self.spot.tree.children[node.children_start as usize + c as usize];
                self.node(child).kind == KIND_ACTION
            })
            .unwrap_or(false);

        let run_child = |c: u8| -> (u8, Buf) {
            let child = self.spot.tree.children[node.children_start as usize + c as usize];
            let cm = 1u64 << c;
            let mut rp = Buf::for_overwrite(nh);
            for (i, h) in spot.hands[p].iter().enumerate() {
                rp[i] = if h.mask & cm != 0 { 0.0 } else { reach_p[i] };
            }
            // `reach_o` may hold several stacked opponent reach blocks
            // (the read and free villains under "trust the read").
            let mut ro = Buf::for_overwrite(reach_o.len());
            if nh_o > 0 {
                for (dst, src) in ro.chunks_mut(nh_o).zip(reach_o.chunks(nh_o)) {
                    for (j, h) in spot.hands[1 - p].iter().enumerate() {
                        dst[j] = if h.mask & cm != 0 { 0.0 } else { src[j] };
                    }
                }
            }
            let mut child_out = Buf::zeroed(nh);
            recurse(self, child, &rp, &ro, dealt.push(c), &mut child_out);
            (c, child_out)
        };

        let results: Vec<(u8, Buf)> = if parallel {
            reps.par_iter().map(|&c| run_child(c)).collect()
        } else {
            reps.iter().map(|&c| run_child(c)).collect()
        };

        let mut by_card: [Option<&[f32]>; 52] = [None; 52];
        for (c, v) in &results {
            by_card[*c as usize] = Some(&v[..]);
        }
        for &c in cards {
            let rep = rep_of[c as usize];
            let child_out = by_card[rep as usize].expect("orbit rep traversed");
            let cm = 1u64 << c;
            if c == rep {
                for (i, h) in spot.hands[p].iter().enumerate() {
                    if h.mask & cm == 0 {
                        out[i] += child_out[i];
                    }
                }
            } else {
                let tbl = &spot.hand_perm[p][perm_of[c as usize]];
                for (i, h) in spot.hands[p].iter().enumerate() {
                    if h.mask & cm == 0 {
                        out[i] += child_out[tbl[i] as usize];
                    }
                }
            }
        }
        let inv = 1.0 / divisor;
        for x in out.iter_mut() {
            *x *= inv;
        }
    }

    /// Average strategy (normalized cumulative strategy) for a node, written
    /// into `sigma` (na*nh). Locked nodes return the locked strategy.
    pub fn average_strategy_into(&self, node_idx: u32, node: &Node, sigma: &mut [f32]) {
        self.average_strategy_view(node_idx, node, sigma, false)
    }

    /// `average_strategy_into` under a lock view (see `lock_view`).
    pub(crate) fn average_strategy_view(
        &self,
        node_idx: u32,
        node: &Node,
        sigma: &mut [f32],
        free: bool,
    ) {
        if let Some(lock) = self.lock_view(node_idx, free) {
            sigma.copy_from_slice(lock);
            return;
        }
        let p = node.player as usize;
        self.strategy_from(self.arenas(p, free).1, node, sigma);
    }

    /// Average strategy from the accumulated strategy arena, IGNORING any lock
    /// on the node. This is the stable base for (re)computing a lock, so
    /// re-locking never compounds onto an already-locked strategy.
    pub fn solved_strategy_into(&self, node: &Node, sigma: &mut [f32]) {
        self.strategy_from(&self.strat[node.player as usize], node, sigma)
    }

    /// Normalized cumulative strategy of `node` from the strategy arena `store`.
    fn strategy_from(&self, store: &Store, node: &Node, sigma: &mut [f32]) {
        let p = node.player as usize;
        let nh = self.spot.hands[p].len();
        let na = node.num_children as usize;
        match store {
            Store::F32(b) => {
                let strat = unsafe { b.slice(node.data_offset, na * nh) };
                for i in 0..nh {
                    let mut sum = 0f64;
                    for a in 0..na {
                        sum += strat[a * nh + i].max(0.0) as f64;
                    }
                    if sum > 1e-12 {
                        for a in 0..na {
                            sigma[a * nh + i] = (strat[a * nh + i].max(0.0) as f64 / sum) as f32;
                        }
                    } else {
                        let u = 1.0 / na as f32;
                        for a in 0..na {
                            sigma[a * nh + i] = u;
                        }
                    }
                }
            }
            // Normalization cancels the scale: average directly on quants.
            Store::U16 { q, .. } => {
                let qs = unsafe { q.slice(node.data_offset, na * nh) };
                for i in 0..nh {
                    let mut sum = 0u32;
                    for a in 0..na {
                        sum += qs[a * nh + i] as u32;
                    }
                    if sum > 0 {
                        let inv = 1.0 / sum as f32;
                        for a in 0..na {
                            sigma[a * nh + i] = qs[a * nh + i] as f32 * inv;
                        }
                    } else {
                        let u = 1.0 / na as f32;
                        for a in 0..na {
                            sigma[a * nh + i] = u;
                        }
                    }
                }
            }
            _ => unreachable!("strategy store mismatch"),
        }
    }

    /// Average strategy as a fresh Vec (see `average_strategy_into`).
    pub fn average_strategy(&self, node_idx: u32, node: &Node) -> Vec<f32> {
        let p = node.player as usize;
        let nh = self.spot.hands[p].len();
        let na = node.num_children as usize;
        let mut sigma = vec![0f32; na * nh];
        self.average_strategy_into(node_idx, node, &mut sigma);
        sigma
    }
}

impl Solver {
    /// Mark sibling chance branches as stale (e.g. after the GPU wrote fresh
    /// data into the representative branches only).
    /// Whether branches left out by suit symmetry are out of date.
    pub(crate) fn is_sym_dirty(&self) -> bool {
        self.sym_dirty
    }

    pub fn mark_sym_dirty(&mut self) {
        self.sym_dirty = true;
    }

    /// Copy solved data from representative chance branches into their
    /// isomorphic siblings (suit-permuted), so queries and saves see a fully
    /// populated tree. Cheap no-op when nothing changed or no symmetry exists.
    pub fn ensure_symmetric(&mut self) {
        if !self.sym_dirty || !self.use_isomorphism || self.spot.suit_perms.len() < 2 {
            self.sym_dirty = false;
            return;
        }
        self.symmetrize_node(0, Dealt::default());
        self.sym_dirty = false;
    }

    fn symmetrize_node(&self, node_idx: u32, dealt: Dealt) {
        let spot = &*self.spot;
        let node = &spot.tree.nodes[node_idx as usize];
        match node.kind {
            KIND_ACTION => {
                for a in 0..node.num_children as usize {
                    let child = spot.tree.children[node.children_start as usize + a];
                    self.symmetrize_node(child, dealt);
                }
            }
            KIND_CHANCE => {
                let valid = spot.perms_fixing(&dealt);
                let mut cards = [0u8; 52];
                let mut ncards = 0usize;
                for c in 0..52u8 {
                    if spot.tree.children[node.children_start as usize + c as usize] != SENTINEL
                        && !dealt.contains(c)
                    {
                        cards[ncards] = c;
                        ncards += 1;
                    }
                }
                let mut reps = Vec::with_capacity(ncards);
                let mut copies = Vec::with_capacity(ncards);
                for &c in &cards[..ncards] {
                    let mut rep = c;
                    let mut k_rep = 0usize;
                    for &k in &valid {
                        let pc = crate::cards::permute_card(c, &spot.suit_perms[k]);
                        if pc < rep {
                            rep = pc;
                            k_rep = k;
                        }
                    }
                    if c == rep {
                        reps.push(c);
                    } else {
                        copies.push((c, rep, k_rep));
                    }
                }
                // First finish the representatives' own subtrees (disjoint
                // branches; parallel across turn/river reps)...
                let parallel = reps.len() > 1 && dealt.len == 0;
                if parallel {
                    reps.par_iter().for_each(|&c| {
                        let child = spot.tree.children[node.children_start as usize + c as usize];
                        self.symmetrize_node(child, dealt.push(c));
                    });
                } else {
                    for &c in &reps {
                        let child = spot.tree.children[node.children_start as usize + c as usize];
                        self.symmetrize_node(child, dealt.push(c));
                    }
                }
                // ...then transport them onto the other orbit members. Each
                // destination branch owns disjoint node indices and arena ranges.
                if parallel && copies.len() > 1 {
                    copies.par_iter().for_each(|&(c, rep, k)| {
                        let src = spot.tree.children[node.children_start as usize + rep as usize];
                        let dst = spot.tree.children[node.children_start as usize + c as usize];
                        self.copy_branch(src, dst, k);
                    });
                } else {
                    for &(c, rep, k) in &copies {
                        let src = spot.tree.children[node.children_start as usize + rep as usize];
                        let dst = spot.tree.children[node.children_start as usize + c as usize];
                        self.copy_branch(src, dst, k);
                    }
                }
            }
            _ => {}
        }
    }

    /// Permute one arena block directly in its native storage representation
    /// (zero decode/re-encode for compressed stores: permuting hands preserves
    /// the node's exact scale).
    #[inline]
    #[allow(clippy::too_many_arguments)]
    unsafe fn permute_store(
        store: &Store,
        src_idx: u32,
        src_off: u64,
        dst_idx: u32,
        dst_off: u64,
        na: usize,
        nh: usize,
        tbl: &[u16],
    ) {
        let n = na * nh;
        match store {
            Store::F32(b) => {
                let s = b.slice(src_off, n);
                let d = b.slice(dst_off, n);
                for a in 0..na {
                    let sb = &s[a * nh..(a + 1) * nh];
                    let db = &mut d[a * nh..(a + 1) * nh];
                    for i in 0..nh {
                        db[i] = sb[tbl[i] as usize];
                    }
                }
            }
            Store::I16 { q, scale } => {
                let s = q.slice(src_off, n);
                let d = q.slice(dst_off, n);
                for a in 0..na {
                    let sb = &s[a * nh..(a + 1) * nh];
                    let db = &mut d[a * nh..(a + 1) * nh];
                    for i in 0..nh {
                        db[i] = sb[tbl[i] as usize];
                    }
                }
                scale.write_at(dst_idx as usize, scale.read_at(src_idx as usize));
            }
            Store::U16 { q, scale } => {
                let s = q.slice(src_off, n);
                let d = q.slice(dst_off, n);
                for a in 0..na {
                    let sb = &s[a * nh..(a + 1) * nh];
                    let db = &mut d[a * nh..(a + 1) * nh];
                    for i in 0..nh {
                        db[i] = sb[tbl[i] as usize];
                    }
                }
                scale.write_at(dst_idx as usize, scale.read_at(src_idx as usize));
            }
        }
    }

    /// Copy all solver data below `src` onto the structurally identical
    /// branch below `dst`, permuting hands (and cards) by suit_perms[k].
    /// PCFR+ predictions are not copied: CFR only ever traverses orbit
    /// representatives, so sibling predictions are never read.
    fn copy_branch(&self, src_idx: u32, dst_idx: u32, k: usize) {
        self.copy_branch_arenas(src_idx, dst_idx, k, true, true);
    }

    /// Copy solved arena data below `src_idx` onto the structurally identical
    /// branch below `dst_idx`, permuting hands (and cards) by `suit_perms[k]`.
    pub(crate) fn copy_branch_arenas(
        &self,
        src_idx: u32,
        dst_idx: u32,
        k: usize,
        copy_regrets: bool,
        copy_strat: bool,
    ) {
        let spot = &*self.spot;
        let src = &spot.tree.nodes[src_idx as usize];
        let dst = &spot.tree.nodes[dst_idx as usize];
        debug_assert_eq!(src.kind, dst.kind);
        match src.kind {
            KIND_ACTION => {
                let p = src.player as usize;
                let nh = spot.hands[p].len();
                let na = src.num_children as usize;
                let n = na * nh;
                let tbl = &spot.hand_perm[p][k];
                let lock = self.locks.get(&src_idx);
                unsafe {
                    if copy_regrets {
                        Self::permute_store(
                            &self.regrets[p],
                            src_idx,
                            src.data_offset,
                            dst_idx,
                            dst.data_offset,
                            na,
                            nh,
                            tbl,
                        );
                    }
                    if copy_strat {
                        if let Some(l) = lock {
                            // locked source: materialize the locked sigma so
                            // average_strategy() on the copy matches it
                            let mut dst_s = Buf::for_overwrite(n);
                            for a in 0..na {
                                for i in 0..nh {
                                    dst_s[a * nh + i] = l[a * nh + tbl[i] as usize];
                                }
                            }
                            self.strat[p].write_f32(dst_idx, dst.data_offset, n, &dst_s);
                        } else {
                            Self::permute_store(
                                &self.strat[p],
                                src_idx,
                                src.data_offset,
                                dst_idx,
                                dst.data_offset,
                                na,
                                nh,
                                tbl,
                            );
                        }
                    }
                }
                // the free villain's own arenas ("trust the read"): same
                // transport, materializing only the locks that bind him
                if let Some(f) = self.free_arenas.as_deref().filter(|f| f.villain == p) {
                    let free_lock = self.lock_view(src_idx, true);
                    unsafe {
                        if copy_regrets {
                            Self::permute_store(
                                &f.regrets,
                                src_idx,
                                src.data_offset,
                                dst_idx,
                                dst.data_offset,
                                na,
                                nh,
                                tbl,
                            );
                        }
                        if copy_strat {
                            if let Some(l) = free_lock {
                                let mut dst_s = Buf::for_overwrite(n);
                                for a in 0..na {
                                    for i in 0..nh {
                                        dst_s[a * nh + i] = l[a * nh + tbl[i] as usize];
                                    }
                                }
                                f.strat.write_f32(dst_idx, dst.data_offset, n, &dst_s);
                            } else {
                                Self::permute_store(
                                    &f.strat,
                                    src_idx,
                                    src.data_offset,
                                    dst_idx,
                                    dst.data_offset,
                                    na,
                                    nh,
                                    tbl,
                                );
                            }
                        }
                    }
                }
                for a in 0..na {
                    let sc = spot.tree.children[src.children_start as usize + a];
                    let dc = spot.tree.children[dst.children_start as usize + a];
                    self.copy_branch_arenas(sc, dc, k, copy_regrets, copy_strat);
                }
            }
            KIND_CHANCE => {
                for x in 0..52u8 {
                    let dc = spot.tree.children[dst.children_start as usize + x as usize];
                    if dc == SENTINEL {
                        continue;
                    }
                    let sx = crate::cards::permute_card(x, &spot.suit_perms[k]);
                    let sc = spot.tree.children[src.children_start as usize + sx as usize];
                    self.copy_branch_arenas(sc, dc, k, copy_regrets, copy_strat);
                }
            }
            _ => {}
        }
    }

    /// Expand clustered river subtrees (first) and clustered turn subtrees (second)
    /// onto the host solver using cached river and turn expected-equity remapping.
    ///
    /// Each tuple is `(src_child, dst_child, perm_k, src_dealt, dst_dealt, exact_iso)`.
    #[cfg(feature = "gpu")]
    pub(crate) fn expand_clusters_equity_remapped(
        &self,
        river_copies: &[(u32, u32, usize, Dealt, Dealt, bool)],
        turn_copies: &[(u32, u32, usize, Dealt, Dealt, bool)],
        copy_regrets: bool,
        copy_strat: bool,
    ) {
        if river_copies.is_empty() && turn_copies.is_empty() {
            return;
        }
        use std::collections::{HashMap, HashSet};

        #[derive(Clone, Copy)]
        enum HandRemap {
            Blocked,
            Direct(u16),
            Window { pos: u16, lo: u16, hi: u16 },
            Neighbors2D { pos: u16, hands: [u16; 4], len: u8 },
        }

        let spot = &*self.spot;
        let board_key = |d: Dealt| (d.len, d.cards);

        let compute_river_eq = |my_sorted: &[(u32, u16)], opp_sorted: &[(u32, u16)]| -> Vec<f32> {
            let m_o = opp_sorted.len();
            let inv = if m_o > 0 { 1.0 / m_o as f32 } else { 0.0 };
            let mut eq = Vec::with_capacity(my_sorted.len());
            let (mut lower, mut upper) = (0usize, 0usize);
            for &(stren, _) in my_sorted {
                while lower < m_o && opp_sorted[lower].0 < stren {
                    lower += 1;
                }
                upper = upper.max(lower);
                while upper < m_o && opp_sorted[upper].0 <= stren {
                    upper += 1;
                }
                eq.push((lower as f32 + 0.5 * (upper - lower) as f32) * inv);
            }
            eq
        };

        let closest_in = |slice: &[f32], lo: usize, hi: usize, target: f32| -> usize {
            let sub = &slice[lo..hi];
            let rel = sub.partition_point(|&e| e < target);
            if rel == 0 {
                lo
            } else if rel >= sub.len() {
                hi - 1
            } else if (target - sub[rel - 1]) <= (sub[rel] - target) {
                lo + rel - 1
            } else {
                lo + rel
            }
        };

        let build_river_maps = |src_dealt: Dealt,
                                dst_dealt: Dealt,
                                perm_k: usize,
                                board_eq: &HashMap<(u8, [u8; 2]), [Vec<f32>; 2]>|
         -> [Vec<HandRemap>; 2] {
            let src_eval = spot.river.get(&src_dealt);
            let dst_eval = spot.river.get(&dst_dealt);
            let src_eqs = &board_eq[&board_key(src_dealt)];
            let dst_eqs = &board_eq[&board_key(dst_dealt)];
            let mut maps: [Vec<HandRemap>; 2] = [Vec::new(), Vec::new()];
            for p in 0..2 {
                let nh = spot.hands[p].len();
                let src_s = &src_eval.sorted[p];
                let dst_s = &dst_eval.sorted[p];
                let src_eq = &src_eqs[p];
                let dst_eq = &dst_eqs[p];
                let src_cat: Vec<u32> = src_s.iter().map(|&(st, _)| st >> 20).collect();

                let mut src_pos_of = vec![usize::MAX; nh];
                let mut cat_range = [(usize::MAX, 0usize); 9];
                for (pos, &(_, h)) in src_s.iter().enumerate() {
                    src_pos_of[h as usize] = pos;
                    let c = (src_cat[pos] as usize).min(8);
                    if cat_range[c].0 == usize::MAX {
                        cat_range[c].0 = pos;
                    }
                    cat_range[c].1 = pos + 1;
                }

                let tbl = &spot.hand_perm[p][perm_k];
                let mut map = vec![HandRemap::Blocked; nh];
                if !src_s.is_empty() {
                    for (dpos, &(dst_stren, h_u16)) in dst_s.iter().enumerate() {
                        let i = h_u16 as usize;
                        let eq_d = dst_eq[dpos];
                        let cat_d = dst_stren >> 20;
                        let j_same = tbl[i] as usize;
                        let sp_same = src_pos_of[j_same];
                        if sp_same != usize::MAX
                            && src_cat[sp_same] == cat_d
                            && (src_eq[sp_same] - eq_d).abs() <= 0.03
                        {
                            map[i] = HandRemap::Direct(j_same as u16);
                            continue;
                        }
                        let g_pos = closest_in(src_eq, 0, src_s.len(), eq_d);
                        let (clo, chi) = cat_range[(cat_d as usize).min(8)];
                        let pos = if clo != usize::MAX {
                            let c_pos = closest_in(src_eq, clo, chi, eq_d);
                            if (src_eq[c_pos] - eq_d).abs() <= 0.10 {
                                c_pos
                            } else {
                                g_pos
                            }
                        } else {
                            g_pos
                        };
                        let pcat = src_cat[pos];
                        let mut lo = pos;
                        while lo > 0
                            && pos - lo < 4
                            && src_cat[lo - 1] == pcat
                            && (src_eq[lo - 1] - eq_d).abs() <= 0.04
                        {
                            lo -= 1;
                        }
                        let mut hi = pos + 1;
                        while hi < src_s.len()
                            && hi - pos <= 4
                            && src_cat[hi] == pcat
                            && (src_eq[hi] - eq_d).abs() <= 0.04
                        {
                            hi += 1;
                        }
                        map[i] = HandRemap::Window {
                            pos: pos as u16,
                            lo: lo as u16,
                            hi: hi as u16,
                        };
                    }
                }
                maps[p] = map;
            }
            maps
        };

        let remap_action_node = |s_idx: u32,
                                 d_idx: u32,
                                 maps: &[Vec<HandRemap>; 2],
                                 src_order: &[&[u16]; 2],
                                 src_buf: &mut Vec<f32>,
                                 dst_buf: &mut Vec<f32>| {
            let src = &spot.tree.nodes[s_idx as usize];
            let dst = &spot.tree.nodes[d_idx as usize];
            let p = src.player as usize;
            let nh = spot.hands[p].len();
            let na = src.num_children as usize;
            let n = na * nh;
            let map = &maps[p];
            let order = src_order[p];

            let remap_store =
                |store: &Store, is_strat: bool, src_buf: &mut Vec<f32>, dst_buf: &mut Vec<f32>| {
                    src_buf.resize(n, 0.0);
                    dst_buf.clear();
                    dst_buf.resize(n, 0.0);
                    unsafe {
                        store.read_f32(s_idx, src.data_offset, n, src_buf);
                    }
                    for i in 0..nh {
                        match map[i] {
                            HandRemap::Blocked => {}
                            HandRemap::Direct(j) => {
                                let ju = j as usize;
                                for a in 0..na {
                                    dst_buf[a * nh + i] = src_buf[a * nh + ju];
                                }
                            }
                            HandRemap::Neighbors2D { pos, hands, len } => {
                                let cnt = len as usize;
                                let inv = 1.0 / cnt as f32;
                                let mut tot = 0.0f32;
                                for a in 0..na {
                                    let mut acc = 0.0f32;
                                    for &hu in &hands[..cnt] {
                                        acc += src_buf[a * nh + hu as usize];
                                    }
                                    let v = acc * inv;
                                    dst_buf[a * nh + i] = v;
                                    tot += v;
                                }
                                if is_strat && tot <= 0.0 && !order.is_empty() {
                                    let p0 = pos as usize;
                                    for d in 1..=24usize {
                                        let mut found = false;
                                        for cand in [
                                            p0.checked_sub(d),
                                            (p0 + d < order.len()).then_some(p0 + d),
                                        ]
                                        .into_iter()
                                        .flatten()
                                        {
                                            let ju = order[cand] as usize;
                                            let mut ssum = 0.0f32;
                                            for a in 0..na {
                                                ssum += src_buf[a * nh + ju];
                                            }
                                            if ssum > 0.0 {
                                                for a in 0..na {
                                                    dst_buf[a * nh + i] += src_buf[a * nh + ju];
                                                }
                                                found = true;
                                            }
                                        }
                                        if found {
                                            break;
                                        }
                                    }
                                }
                            }
                            HandRemap::Window { pos, lo, hi } => {
                                let (lo, hi) = (lo as usize, hi as usize);
                                let inv = 1.0 / (hi - lo) as f32;
                                let mut tot = 0.0f32;
                                for a in 0..na {
                                    let mut acc = 0.0f32;
                                    for m in lo..hi {
                                        let ju = order[m] as usize;
                                        acc += src_buf[a * nh + ju];
                                    }
                                    let v = acc * inv;
                                    dst_buf[a * nh + i] = v;
                                    tot += v;
                                }
                                if is_strat && tot <= 0.0 && !order.is_empty() {
                                    let p0 = pos as usize;
                                    for d in 1..=24usize {
                                        let mut found = false;
                                        for cand in [
                                            p0.checked_sub(d),
                                            (p0 + d < order.len()).then_some(p0 + d),
                                        ]
                                        .into_iter()
                                        .flatten()
                                        {
                                            let ju = order[cand] as usize;
                                            let mut ssum = 0.0f32;
                                            for a in 0..na {
                                                ssum += src_buf[a * nh + ju];
                                            }
                                            if ssum > 0.0 {
                                                for a in 0..na {
                                                    dst_buf[a * nh + i] += src_buf[a * nh + ju];
                                                }
                                                found = true;
                                            }
                                        }
                                        if found {
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    unsafe {
                        store.write_f32(d_idx, dst.data_offset, n, dst_buf);
                    }
                };

            if copy_regrets {
                remap_store(&self.regrets[p], false, src_buf, dst_buf);
            }
            if copy_strat {
                remap_store(&self.strat[p], true, src_buf, dst_buf);
            }
            if let Some(f) = self.free_arenas.as_deref().filter(|f| f.villain == p) {
                if copy_regrets {
                    remap_store(&f.regrets, false, src_buf, dst_buf);
                }
                if copy_strat {
                    remap_store(&f.strat, true, src_buf, dst_buf);
                }
            }
        };

        // Precompute river equities for all needed river boards.
        let mut unique_boards: Vec<Dealt> = Vec::new();
        let mut seen_boards: HashSet<(u8, [u8; 2])> = HashSet::new();
        for &(_, _, _, sd, dd, exact_iso) in river_copies {
            if !exact_iso {
                if seen_boards.insert(board_key(sd)) {
                    unique_boards.push(sd);
                }
                if seen_boards.insert(board_key(dd)) {
                    unique_boards.push(dd);
                }
            }
        }
        let has_non_iso_turns = turn_copies.iter().any(|c| !c.5);
        if has_non_iso_turns {
            let rem: Vec<u8> = (0..52u8)
                .filter(|&c| (spot.board_mask & (1u64 << c)) == 0)
                .collect();
            for (i, &a) in rem.iter().enumerate() {
                for &b in &rem[i + 1..] {
                    let d1 = Dealt::default().push(a).push(b);
                    if seen_boards.insert(board_key(d1)) {
                        unique_boards.push(d1);
                    }
                    let d2 = Dealt::default().push(b).push(a);
                    if seen_boards.insert(board_key(d2)) {
                        unique_boards.push(d2);
                    }
                }
            }
        }
        let board_eq: HashMap<(u8, [u8; 2]), [Vec<f32>; 2]> = unique_boards
            .par_iter()
            .map(|&d| {
                let eval = spot.river.get(&d);
                let eq0 = compute_river_eq(&eval.sorted[0], &eval.sorted[1]);
                let eq1 = compute_river_eq(&eval.sorted[1], &eval.sorted[0]);
                (board_key(d), [eq0, eq1])
            })
            .collect();
        let board_hands: HashMap<(u8, [u8; 2]), [Vec<u16>; 2]> = unique_boards
            .par_iter()
            .map(|&d| {
                let eval = spot.river.get(&d);
                let h0: Vec<u16> = eval.sorted[0].iter().map(|&(_, h)| h).collect();
                let h1: Vec<u16> = eval.sorted[1].iter().map(|&(_, h)| h).collect();
                (board_key(d), [h0, h1])
            })
            .collect();

        // Step A: Expand clustered rivers inside traversed (medoid) turn branches.
        if !river_copies.is_empty() {
            let mut unique_rpairs: Vec<(Dealt, Dealt, usize)> = Vec::new();
            let mut seen_rpairs = HashSet::new();
            for &(_, _, pk, sd, dd, exact_iso) in river_copies {
                if !exact_iso && seen_rpairs.insert((board_key(sd), board_key(dd), pk)) {
                    unique_rpairs.push((sd, dd, pk));
                }
            }
            let rpair_maps: HashMap<((u8, [u8; 2]), (u8, [u8; 2]), usize), [Vec<HandRemap>; 2]> =
                unique_rpairs
                    .par_iter()
                    .map(|&(sd, dd, pk)| {
                        (
                            (board_key(sd), board_key(dd), pk),
                            build_river_maps(sd, dd, pk, &board_eq),
                        )
                    })
                    .collect();

            river_copies.par_iter().for_each(
                |&(src_child, dst_child, perm_k, src_dealt, dst_dealt, exact_iso)| {
                    if exact_iso {
                        self.copy_branch_arenas(
                            src_child,
                            dst_child,
                            perm_k,
                            copy_regrets,
                            copy_strat,
                        );
                        return;
                    }
                    let bh = &board_hands[&board_key(src_dealt)];
                    let orders = [bh[0].as_slice(), bh[1].as_slice()];
                    let maps = &rpair_maps[&(board_key(src_dealt), board_key(dst_dealt), perm_k)];
                    let mut src_buf = Vec::new();
                    let mut dst_buf = Vec::new();
                    let mut stack = vec![(src_child, dst_child)];
                    while let Some((s_idx, d_idx)) = stack.pop() {
                        let src = &spot.tree.nodes[s_idx as usize];
                        let dst = &spot.tree.nodes[d_idx as usize];
                        if src.kind != KIND_ACTION {
                            continue;
                        }
                        remap_action_node(s_idx, d_idx, maps, &orders, &mut src_buf, &mut dst_buf);
                        for a in 0..src.num_children as usize {
                            let sc = spot.tree.children[src.children_start as usize + a];
                            let dc = spot.tree.children[dst.children_start as usize + a];
                            stack.push((sc, dc));
                        }
                    }
                },
            );
        }

        // Step B: Expand clustered turns from now-complete medoid turn branches.
        if !turn_copies.is_empty() {
            const BINS: usize = 32;
            let rem: Vec<u8> = (0..52u8)
                .filter(|&c| (spot.board_mask & (1u64 << c)) == 0)
                .collect();

            let board_cdf: HashMap<(u8, [u8; 2]), [[f32; BINS]; 2]> = unique_boards
                .par_iter()
                .map(|&d| {
                    let eval = spot.river.get(&d);
                    let eqs = &board_eq[&board_key(d)];
                    let mut cdfs = [[0.0f32; BINS]; 2];
                    for p in 0..2 {
                        let wp = &spot.weights[p];
                        let mut hist = [0.0f32; BINS];
                        let mut tot_w = 0.0f32;
                        for (pos, &(_, h_u16)) in eval.sorted[p].iter().enumerate() {
                            let w = wp[h_u16 as usize];
                            if w > 0.0 {
                                let bin = ((eqs[p][pos] * BINS as f32) as usize).min(BINS - 1);
                                hist[bin] += w;
                                tot_w += w;
                            }
                        }
                        if tot_w > 0.0 {
                            let inv_w = 1.0 / tot_w;
                            let mut acc = 0.0f32;
                            for bin in 0..BINS {
                                acc += hist[bin] * inv_w;
                                cdfs[p][bin] = acc;
                            }
                        }
                    }
                    (board_key(d), cdfs)
                })
                .collect();

            let mut unique_turns: Vec<u8> = Vec::new();
            let mut seen_turns = HashSet::new();
            let mut unique_tpairs: Vec<(u8, u8, usize)> = Vec::new();
            let mut seen_tpairs = HashSet::new();
            for &(_, _, pk, sd, dd, exact_iso) in turn_copies {
                if exact_iso {
                    continue;
                }
                let st = sd.cards[0];
                let dt = dd.cards[0];
                if seen_turns.insert(st) {
                    unique_turns.push(st);
                }
                if seen_turns.insert(dt) {
                    unique_turns.push(dt);
                }
                if seen_tpairs.insert((st, dt, pk)) {
                    unique_tpairs.push((st, dt, pk));
                }
            }

            let tr_river_map: HashMap<(u8, u8, usize), [u8; 52]> = unique_tpairs
                .par_iter()
                .map(|&(st, dt, pk)| {
                    let pm = &spot.suit_perms[pk];
                    let iso_t = crate::cards::permute_card(dt, pm);
                    let mut map = [0u8; 52];
                    let inv_bins = 0.5 / BINS as f32;
                    for &r_dst in &rem {
                        if r_dst == dt {
                            continue;
                        }
                        let r_perm = crate::cards::permute_card(r_dst, pm);
                        let r_def = if r_perm != st { r_perm } else { iso_t };
                        let dr = Dealt::default().push(dt).push(r_dst);
                        let dst_cdf = &board_cdf[&board_key(dr)];
                        let mut best_r = r_def;
                        let mut best_d = f32::INFINITY;
                        for &r_cand in &rem {
                            if r_cand == st {
                                continue;
                            }
                            let sr = Dealt::default().push(st).push(r_cand);
                            let src_cdf = &board_cdf[&board_key(sr)];
                            let mut emd = 0.0f32;
                            for p in 0..2 {
                                for bin in 0..BINS {
                                    emd += (src_cdf[p][bin] - dst_cdf[p][bin]).abs();
                                }
                            }
                            let mut score = emd * inv_bins;
                            if r_cand == r_def {
                                score -= 0.015;
                            }
                            if score < best_d {
                                best_d = score;
                                best_r = r_cand;
                            }
                        }
                        map[r_dst as usize] = best_r;
                    }
                    ((st, dt, pk), map)
                })
                .collect();

            let mut unique_trpairs: Vec<(Dealt, Dealt, usize)> = Vec::new();
            let mut seen_trpairs = HashSet::new();
            for &(st, dt, pk) in &unique_tpairs {
                let rmap = &tr_river_map[&(st, dt, pk)];
                for &r_dst in &rem {
                    if r_dst == dt {
                        continue;
                    }
                    let r_src = rmap[r_dst as usize];
                    let sr = Dealt::default().push(st).push(r_src);
                    let dr = Dealt::default().push(dt).push(r_dst);
                    if seen_trpairs.insert((board_key(sr), board_key(dr), pk)) {
                        unique_trpairs.push((sr, dr, pk));
                    }
                }
            }

            type TurnOrder = [(Vec<u16>, Vec<f32>, Vec<f32>, Vec<usize>); 2];
            let turn_orders: HashMap<u8, TurnOrder> = unique_turns
                .par_iter()
                .map(|&t| {
                    let mut out: TurnOrder = Default::default();
                    for p in 0..2 {
                        let nh = spot.hands[p].len();
                        let mut sum = vec![0.0f32; nh];
                        let mut sq_sum = vec![0.0f32; nh];
                        let mut cnt = vec![0u16; nh];
                        for &r in &rem {
                            if r == t {
                                continue;
                            }
                            let d = Dealt::default().push(t).push(r);
                            let eval = spot.river.get(&d);
                            let eqs = &board_eq[&board_key(d)][p];
                            for (pos, &(_, h)) in eval.sorted[p].iter().enumerate() {
                                let e = eqs[pos];
                                let hi = h as usize;
                                sum[hi] += e;
                                sq_sum[hi] += e * e;
                                cnt[hi] += 1;
                            }
                        }
                        let mut rows: Vec<(f32, f32, u16)> = (0..nh)
                            .filter_map(|h| {
                                (cnt[h] > 0).then(|| {
                                    let inv_c = 1.0 / cnt[h] as f32;
                                    let mu = sum[h] * inv_c;
                                    let sd = (sq_sum[h] * inv_c - mu * mu).max(0.0).sqrt();
                                    (mu, sd, h as u16)
                                })
                            })
                            .collect();
                        rows.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
                        let mut pos_of = vec![usize::MAX; nh];
                        let mut hands = Vec::with_capacity(rows.len());
                        let mut eqs = Vec::with_capacity(rows.len());
                        let mut sds = Vec::with_capacity(rows.len());
                        for (pos, (mu, sd, h)) in rows.into_iter().enumerate() {
                            pos_of[h as usize] = pos;
                            hands.push(h);
                            eqs.push(mu);
                            sds.push(sd);
                        }
                        out[p] = (hands, eqs, sds, pos_of);
                    }
                    (t, out)
                })
                .collect();

            let tpair_maps: HashMap<(u8, u8, usize), [Vec<HandRemap>; 2]> = unique_tpairs
                .par_iter()
                .map(|&(st, dt, pk)| {
                    let src_ord = &turn_orders[&st];
                    let dst_ord = &turn_orders[&dt];
                    let mut maps: [Vec<HandRemap>; 2] = [Vec::new(), Vec::new()];
                    for p in 0..2 {
                        let nh = spot.hands[p].len();
                        let (ref src_h, ref src_eq, ref src_sd, ref src_pos_of) = src_ord[p];
                        let (ref dst_h, ref dst_eq, ref dst_sd, _) = dst_ord[p];
                        let tbl = &spot.hand_perm[p][pk];
                        let mut map = vec![HandRemap::Blocked; nh];
                        if !src_h.is_empty() {
                            for (dpos, &h_u16) in dst_h.iter().enumerate() {
                                let i = h_u16 as usize;
                                let mu_d = dst_eq[dpos];
                                let sd_d = dst_sd[dpos];
                                let j_same = tbl[i] as usize;
                                let sp_same = src_pos_of[j_same];
                                if sp_same != usize::MAX
                                    && (src_eq[sp_same] - mu_d).abs() <= 0.03
                                    && (src_sd[sp_same] - sd_d).abs() <= 0.04
                                {
                                    map[i] = HandRemap::Direct(j_same as u16);
                                    continue;
                                }
                                let mut top_d = [f32::INFINITY; 4];
                                let mut top_h = [0u16; 4];
                                let mut top_p = [0usize; 4];
                                for (spos, &sh) in src_h.iter().enumerate() {
                                    let d = (src_eq[spos] - mu_d).abs()
                                        + 1.5 * (src_sd[spos] - sd_d).abs();
                                    if d < top_d[3] {
                                        let mut ins = 3;
                                        while ins > 0 && d < top_d[ins - 1] {
                                            top_d[ins] = top_d[ins - 1];
                                            top_h[ins] = top_h[ins - 1];
                                            top_p[ins] = top_p[ins - 1];
                                            ins -= 1;
                                        }
                                        top_d[ins] = d;
                                        top_h[ins] = sh;
                                        top_p[ins] = spos;
                                    }
                                }
                                let thresh = (top_d[0] + 0.03).min(0.08);
                                let mut len = 1u8;
                                for k in 1..4 {
                                    if top_d[k] <= thresh {
                                        len += 1;
                                    } else {
                                        break;
                                    }
                                }
                                map[i] = HandRemap::Neighbors2D {
                                    pos: top_p[0] as u16,
                                    hands: top_h,
                                    len,
                                };
                            }
                        }
                        maps[p] = map;
                    }
                    ((st, dt, pk), maps)
                })
                .collect();

            let trpair_maps: HashMap<((u8, [u8; 2]), (u8, [u8; 2]), usize), [Vec<HandRemap>; 2]> =
                unique_trpairs
                    .par_iter()
                    .map(|&(sd, dd, pk)| {
                        (
                            (board_key(sd), board_key(dd), pk),
                            build_river_maps(sd, dd, pk, &board_eq),
                        )
                    })
                    .collect();

            turn_copies.par_iter().for_each(
                |&(src_child, dst_child, perm_k, src_dealt, dst_dealt, exact_iso)| {
                    if exact_iso {
                        self.copy_branch_arenas(
                            src_child,
                            dst_child,
                            perm_k,
                            copy_regrets,
                            copy_strat,
                        );
                        return;
                    }
                    let st = src_dealt.cards[0];
                    let dt = dst_dealt.cards[0];
                    let rmap = &tr_river_map[&(st, dt, perm_k)];
                    let t_ord = &turn_orders[&st];
                    let t_orders = [t_ord[0].0.as_slice(), t_ord[1].0.as_slice()];
                    let t_maps = &tpair_maps[&(st, dt, perm_k)];
                    let mut src_buf = Vec::new();
                    let mut dst_buf = Vec::new();
                    let mut tstack = vec![(src_child, dst_child)];
                    while let Some((s_idx, d_idx)) = tstack.pop() {
                        let src = &spot.tree.nodes[s_idx as usize];
                        let dst = &spot.tree.nodes[d_idx as usize];
                        match src.kind {
                            KIND_ACTION => {
                                remap_action_node(
                                    s_idx,
                                    d_idx,
                                    t_maps,
                                    &t_orders,
                                    &mut src_buf,
                                    &mut dst_buf,
                                );
                                for a in 0..src.num_children as usize {
                                    let sc = spot.tree.children[src.children_start as usize + a];
                                    let dc = spot.tree.children[dst.children_start as usize + a];
                                    tstack.push((sc, dc));
                                }
                            }
                            KIND_CHANCE => {
                                for r_dst in 0..52u8 {
                                    if r_dst == dt || (spot.board_mask & (1u64 << r_dst)) != 0 {
                                        continue;
                                    }
                                    let dc = spot.tree.children
                                        [dst.children_start as usize + r_dst as usize];
                                    if dc == SENTINEL {
                                        continue;
                                    }
                                    let r_src = rmap[r_dst as usize];
                                    let sc = spot.tree.children
                                        [src.children_start as usize + r_src as usize];
                                    if sc == SENTINEL
                                        || spot.tree.nodes[sc as usize].kind != KIND_ACTION
                                    {
                                        continue;
                                    }
                                    let sr = Dealt::default().push(st).push(r_src);
                                    let dr = Dealt::default().push(dt).push(r_dst);
                                    let bh = &board_hands[&board_key(sr)];
                                    let r_orders = [bh[0].as_slice(), bh[1].as_slice()];
                                    let r_maps =
                                        &trpair_maps[&(board_key(sr), board_key(dr), perm_k)];
                                    let mut rstack = vec![(sc, dc)];
                                    while let Some((rs, rd)) = rstack.pop() {
                                        let rsn = &spot.tree.nodes[rs as usize];
                                        let rdn = &spot.tree.nodes[rd as usize];
                                        if rsn.kind != KIND_ACTION {
                                            continue;
                                        }
                                        remap_action_node(
                                            rs,
                                            rd,
                                            r_maps,
                                            &r_orders,
                                            &mut src_buf,
                                            &mut dst_buf,
                                        );
                                        for a in 0..rsn.num_children as usize {
                                            rstack.push((
                                                spot.tree.children[rsn.children_start as usize + a],
                                                spot.tree.children[rdn.children_start as usize + a],
                                            ));
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                },
            );
        }
    }
}

/// Regret matching: sigma[a][i] = max(r,0)/sum, uniform when all non-positive.
pub fn regret_match(regrets: &[f32], na: usize, nh: usize, sigma: &mut [f32]) {
    debug_assert_eq!(regrets.len(), na * nh);
    debug_assert_eq!(sigma.len(), na * nh);
    for i in 0..nh {
        let mut sum = 0f32;
        for a in 0..na {
            sum += regrets[a * nh + i].max(0.0);
        }
        if sum > 1e-12 {
            let inv = 1.0 / sum;
            for a in 0..na {
                sigma[a * nh + i] = regrets[a * nh + i].max(0.0) * inv;
            }
        } else {
            let u = 1.0 / na as f32;
            for a in 0..na {
                sigma[a * nh + i] = u;
            }
        }
    }
}

/// Regret matching directly on quantized regrets (the per-node scale cancels
/// in the normalization, so it never needs to be applied).
pub fn regret_match_q(q: &[i16], na: usize, nh: usize, sigma: &mut [f32]) {
    debug_assert_eq!(q.len(), na * nh);
    debug_assert_eq!(sigma.len(), na * nh);
    for i in 0..nh {
        let mut sum = 0i32;
        for a in 0..na {
            sum += q[a * nh + i].max(0) as i32;
        }
        if sum > 0 {
            let inv = 1.0 / sum as f32;
            for a in 0..na {
                sigma[a * nh + i] = q[a * nh + i].max(0) as f32 * inv;
            }
        } else {
            let u = 1.0 / na as f32;
            for a in 0..na {
                sigma[a * nh + i] = u;
            }
        }
    }
}

/// Regret matching where `sigma` already holds the (possibly predicted)
/// regret values; normalized in place.
pub fn regret_match_inplace(sigma: &mut [f32], na: usize, nh: usize) {
    debug_assert_eq!(sigma.len(), na * nh);
    for i in 0..nh {
        let mut sum = 0f32;
        for a in 0..na {
            sum += sigma[a * nh + i].max(0.0);
        }
        if sum > 1e-12 {
            let inv = 1.0 / sum;
            for a in 0..na {
                sigma[a * nh + i] = sigma[a * nh + i].max(0.0) * inv;
            }
        } else {
            let u = 1.0 / na as f32;
            for a in 0..na {
                sigma[a * nh + i] = u;
            }
        }
    }
}

#[cfg(test)]
mod runout_tests;

#[cfg(test)]
mod discount_tests {
    use super::*;

    #[test]
    fn the_average_leans_on_later_rounds_except_from_the_river() {
        let kept = |algo, cards| Discounts::for_solve(algo, cards, 9).strat;
        let power = |g: i32| 0.9f64.powi(g) as f32;
        assert_eq!(kept(Algorithm::Dcfr, 3), power(4));
        assert_eq!(kept(Algorithm::Dcfr, 4), power(4));
        assert_eq!(kept(Algorithm::Dcfr, 5), power(2));
        for cards in 3..=5 {
            assert_eq!(kept(Algorithm::CfrPlus, cards), power(2));
            assert_eq!(kept(Algorithm::PcfrPlus, cards), power(2));
        }
    }
}
