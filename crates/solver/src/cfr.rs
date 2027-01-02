//! Discounted CFR engine with alternating updates, vectorized over hands and
//! parallelized over chance-node branches.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    game::{Dealt, Spot},
    river::{self, River},
    scratch::{Buf, Sweep},
    store::{Storage, Store},
    tree::{Node, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, SENTINEL},
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Algorithm {
    /// Discounted CFR (Brown & Sandholm) with beta=0, an alpha that grows from
    /// 1.1 to 1.6 and gamma=4 (the paper's 1.5 and 2 need more iterations here,
    /// see `Discounts`).
    Dcfr,
    /// `Dcfr` with the published alpha of 1.5 in every iteration, see
    /// `published`.
    DcfrPublished,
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
            Algorithm::DcfrPublished => "dcfr-published",
            Algorithm::CfrPlus => "cfr+",
            Algorithm::PcfrPlus => "pcfr+",
        }
    }

    pub fn parse(s: &str) -> Result<Algorithm, String> {
        match s.to_ascii_lowercase().replace(['-', '_', '+'], "").as_str() {
            "dcfr" => Ok(Algorithm::Dcfr),
            "dcfrpublished" => Ok(Algorithm::DcfrPublished),
            "cfr" | "cfrplus" => Ok(Algorithm::CfrPlus),
            "pcfr" | "pcfrplus" => Ok(Algorithm::PcfrPlus),
            _ => Err(format!("unknown algorithm {s:?} (use dcfr, cfr+ or pcfr+)")),
        }
    }

    /// The same with the published alpha: for most solves of more than two players
    /// (`Discounts::multiway`), and for one whose play after a number of
    /// iterations is compared between versions.
    pub fn published(self) -> Algorithm {
        match self {
            Algorithm::Dcfr => Algorithm::DcfrPublished,
            other => other,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Discounts {
    pub pos: f32,
    pub neg: f32,
    pub strat: f32,
}

/// What is left of a positive regret after iteration `t`: t^a / (t^a + 1).
fn kept(t: f64, a: f64) -> f32 {
    let ta = t.powf(a);
    (ta / (ta + 1.0)) as f32
}

impl Discounts {
    /// Iteration `t` of a solve that starts with `board_cards` cards dealt.
    /// One that starts on the river counts iteration t as t^2, as the paper
    /// does. A few kinds of hands against bluff catchers there trade the same
    /// mistakes back and forth, and an average that leans on the latest
    /// iterations keeps more of them: with t^4 such rivers took up to four
    /// times the iterations, and ordinary rivers, solved in a moment, only
    /// gained a tenth. Turns and flops with such ranges break even.
    ///
    /// Its regrets keep the published alpha of 1.5 as well: the growing one of
    /// `for_iteration` saved a river 6% on average and cost some a third more.
    pub fn for_solve(algo: Algorithm, board_cards: usize, t: u32) -> Discounts {
        let mut d = Self::for_iteration(algo, t);
        if matches!(algo, Algorithm::Dcfr | Algorithm::DcfrPublished) && board_cards == 5 {
            let t = t as f64;
            d.pos = kept(t, 1.5);
            d.strat = (t / (t + 1.0)).powi(2) as f32;
        }
        d
    }

    /// The same when the regrets have `ahead` more iterations behind them than
    /// the average (after a first pass, `first_pass.rs`): they keep fading at
    /// the pace they had. Set back to the average's clock they lose a percent
    /// an iteration, more than a solve near its end adds, and the smaller they
    /// get the further each iteration moves the strategy. Then the play of a
    /// line can start to swing, a little more every iteration: 6 of 16 flops
    /// slipped back after 60 to 170 iterations, to as much as three times the
    /// gap they had reached (5090, 2026-12-23).
    pub fn regrets_ahead(mut self, algo: Algorithm, t: u32, ahead: u32) -> Discounts {
        if ahead > 0 {
            self.pos = Self::for_iteration(algo, t + ahead).pos;
        }
        self
    }

    /// The two for `players` players, three or four. Three who start on the flop
    /// take the growing alpha of `for_iteration`: on seven flops 6 and 13% fewer
    /// iterations to 0.3 and 0.1% of the pot, 14 and 13% fewer when they follow a
    /// first pass, and 5% fewer to 0.3% after a lock (28 locks; RX 9070 XT,
    /// 2026-12-28).
    ///
    /// The others keep the published one. On seven turns of three players the
    /// growing one took as many iterations (655 against 630 to 0.3%, 1,080 against
    /// 1,120 to 0.1%), and after a lock it took more (1,205 against 1,090 over 16
    /// locks on four turns). On seven turns of four players it took 14, 6 and 11%
    /// more to 0.5, 0.3 and 0.1%.
    pub fn multiway(
        algo: Algorithm,
        players: usize,
        board_cards: usize,
        t: u32,
        ahead: u32,
    ) -> Discounts {
        let algo = match (players, board_cards) {
            (3, 3) => algo,
            _ => algo.published(),
        };
        Self::for_solve(algo, board_cards, t).regrets_ahead(algo, t, ahead)
    }

    /// Iteration `t` of a solve from the flop or the turn. The engines go
    /// through `for_solve` and `multiway`.
    pub fn for_iteration(algo: Algorithm, t: u32) -> Discounts {
        let t = t as f64;
        match algo {
            Algorithm::Dcfr | Algorithm::DcfrPublished => {
                // A small a forgets the play of the first iterations sooner.
                // Regrets that shrink as fast as new ones come in let the play
                // of a line swing later on, so a grows from 1.1 to 1.6 over 80
                // iterations. Against the published 1.5 (2026-12-28), to 0.3%
                // of the pot: 22% fewer iterations on 12 turns and 13% on 3
                // flops of single-raised pots with deep stacks, 9% on 4 turns
                // and 2% on 2 flops of 3-bet pots, 7% on 3 flops with short
                // stacks. To 0.1%: 25% fewer on the 12 turns, 3% more on the
                // 4. Narrow ranges (13 spots, 4-bet pots and the like,
                // 2026-12-25): 2 and 3% fewer to 0.3 and 0.1%.
                let a = match algo {
                    Algorithm::DcfrPublished => 1.5,
                    _ => 1.1 + 0.5 * (t / 80.0).min(1.0),
                };
                Discounts {
                    pos: kept(t, a),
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
    /// The read that produced the profile locks. The locks alone cannot
    /// tell us how this player would answer a bet of a different size.
    pub(crate) model: Option<Arc<crate::query::PlayerModel>>,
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
    /// Per-player counter bumped whenever `Solver::restart` clears that
    /// player's regrets, so a GPU solve that misses an intermediate restart
    /// still zeroes `d_regrets[p]` in `GpuSolver::update_locks`.
    pub(crate) regret_epoch: [u32; 2],
    /// What the latest restart left of the solve.
    pub(crate) kept: crate::rnr::Kept,
    /// A lock was set, changed or removed since the last solve step: what the
    /// averages hold answers another game (`warm.rs`).
    pub(crate) locks_moved: bool,
    /// The last solve step played locks (`took_in_locks`).
    pub(crate) solved_with_locks: bool,
    /// The play of the last solve without locks, while this one has some
    /// (`without_locks.rs`).
    pub(crate) unlocked: Option<Box<crate::without_locks::Kept<crate::without_locks::Play>>>,
    /// The regrets of this unsolved solver come from another solve
    /// (`carry_regrets`); `begin_carried` starts the clock to match.
    pub(crate) carried: bool,
    /// Iterations the regrets have behind them beyond `iteration`
    /// (`Discounts::regrets_ahead`).
    pub(crate) regrets_ahead: u32,
    /// Exploit suit symmetries by traversing one chance branch per orbit.
    pub use_isomorphism: bool,
    /// How many nodes of a river go at once (`river::MOST`; tests try others).
    pub(crate) river_most: u32,
    /// Non-representative branches hold stale data until symmetrize() runs.
    pub(crate) sym_dirty: bool,
    #[cfg(test)]
    traversal_visits: Option<std::sync::atomic::AtomicUsize>,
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

/// A new array of player `p`: regrets or predictions (`signed`), or sums.
fn new_store(spot: &Spot, storage: Storage, p: usize, signed: bool) -> Store {
    let len = spot.tree.data_size[p];
    match storage {
        Storage::F32 => Store::f32(len),
        Storage::Compressed if signed => Store::i16(len, spot.tree.nodes.len()),
        Storage::Compressed => Store::u16(len, spot.tree.nodes.len()),
    }
}

/// Where the numbers of player `p`'s decisions are: node, offset, length.
pub(crate) fn blocks(
    spot: &Spot,
    p: usize,
) -> impl ParallelIterator<Item = (u32, u64, usize)> + '_ {
    let nodes = spot.tree.nodes.par_iter().enumerate();
    nodes
        .filter(move |(_, n)| n.has_data() && n.player as usize == p)
        .map(move |(i, n)| {
            let len = n.num_children as usize * spot.hands[p].len();
            (i as u32, n.data_offset, len)
        })
}

/// What `store`, an array of player `p`, holds, kept in `storage`.
fn converted(spot: &Spot, store: &Store, storage: Storage, p: usize, signed: bool) -> Store {
    let new = new_store(spot, storage, p, signed);
    new.take_over(store, blocks(spot, p));
    new
}

/// The arrays of a solve: regrets and sums of both players.
pub struct Arenas {
    storage: Storage,
    regrets: [Store; 2],
    strat: [Store; 2],
}

impl Arenas {
    fn new(spot: &Spot, storage: Storage) -> Arenas {
        let new = |p, signed| new_store(spot, storage, p, signed);
        Arenas {
            storage,
            regrets: [new(0, true), new(1, true)],
            strat: [new(0, false), new(1, false)],
        }
    }

    /// New ones whose memory is there to be written: else the system hands it
    /// out page by page as they are filled, and that takes longer.
    pub fn ready(spot: &Spot, storage: Storage) -> Arenas {
        let mut new = Arenas::new(spot, storage);
        let all = new.regrets.par_iter_mut().chain(&mut new.strat);
        all.for_each(Store::touch);
        new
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
        let new = Arenas::new(&spot, storage);
        Solver {
            regrets: new.regrets,
            strat: new.strat,
            spot,
            storage,
            preds: None,
            iteration: 0,
            algo: Algorithm::Dcfr,
            locks: std::collections::HashMap::new(),
            lock_labels: std::collections::HashMap::new(),
            model: None,
            positions: None,
            lock_history: Default::default(),
            fits: std::collections::HashMap::new(),
            trust: None,
            free_arenas: None,
            average_epoch: 0,
            regret_epoch: [0; 2],
            kept: Default::default(),
            locks_moved: false,
            solved_with_locks: false,
            unlocked: None,
            carried: false,
            regrets_ahead: 0,
            use_isomorphism: true,
            river_most: river::MOST,
            sym_dirty: false,
            #[cfg(test)]
            traversal_visits: None,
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
            model: self.model.clone(),
            positions: self.positions.clone(),
            lock_history: Default::default(),
            fits: std::collections::HashMap::new(),
            trust: None,
            free_arenas: None,
            average_epoch: self.average_epoch,
            regret_epoch: self.regret_epoch,
            kept: self.kept,
            locks_moved: self.locks_moved,
            solved_with_locks: self.solved_with_locks,
            unlocked: None,
            carried: self.carried,
            regrets_ahead: self.regrets_ahead,
            use_isomorphism: self.use_isomorphism,
            river_most: self.river_most,
            sym_dirty: self.sym_dirty,
            #[cfg(test)]
            traversal_visits: None,
        })
    }

    /// Reset a fresh solve back to iteration 0 (e.g. if a first-pass warm
    /// start cannot be uploaded to the card and the solve must fall back to
    /// starting from nothing).
    pub fn reset_cold(&mut self) {
        self.regrets[0].clear();
        self.regrets[1].clear();
        self.strat[0].clear();
        self.strat[1].clear();
        if let Some(p) = &mut self.preds {
            for s in p.iter_mut() {
                s.clear();
            }
        }
        self.free_arenas = None;
        self.iteration = 0;
        self.carried = false;
        self.regrets_ahead = 0;
        self.sym_dirty = false;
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
            if !node.has_data() || self.locks.contains_key(&idx) {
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
        let new = |p| new_store(&self.spot, self.storage, p, true);
        self.preds = Some(Box::new([new(0), new(1)]));
    }

    /// Goes on from here with its numbers kept in `storage`, with all it has
    /// learned (16 bits round it). What it had comes back, for `swap_arenas`:
    /// both are held until that is dropped. None: they were kept so already.
    pub fn keep_in(&mut self, storage: Storage) -> Option<Arenas> {
        if storage == self.storage {
            return None;
        }
        let new = |store, p, signed| converted(&self.spot, store, storage, p, signed);
        let [r0, r1] = &self.regrets;
        let [s0, s1] = &self.strat;
        Some(self.swap_arenas(Arenas {
            storage,
            regrets: [new(r0, 0, true), new(r1, 1, true)],
            strat: [new(s0, 0, false), new(s1, 1, false)],
        }))
    }

    /// Puts `arenas`, made for this spot, in the place of its own, which come
    /// back. What it has learned is in those: the caller fills the new ones.
    pub fn swap_arenas(&mut self, arenas: Arenas) -> Arenas {
        let (spot, storage) = (self.spot.clone(), arenas.storage);
        // (what else it keeps goes over with its numbers)
        let change = |store: &mut Store, p: usize, signed: bool| {
            *store = converted(&spot, store, storage, p, signed);
        };
        if let Some(preds) = self.preds.as_deref_mut() {
            for (p, preds) in preds.iter_mut().enumerate() {
                change(preds, p, true);
            }
        }
        if let Some(free) = self.free_arenas.as_deref_mut() {
            change(&mut free.regrets, free.villain, true);
            change(&mut free.strat, free.villain, false);
            if let Some(preds) = &mut free.preds {
                change(preds, free.villain, true);
            }
        }
        Arenas {
            storage: std::mem::replace(&mut self.storage, storage),
            regrets: std::mem::replace(&mut self.regrets, arenas.regrets),
            strat: std::mem::replace(&mut self.strat, arenas.strat),
        }
    }

    /// Use the number of hand/action entries across both players to
    /// estimate the work on a turn, independently of storage mode.
    fn turn_sweep(&self) -> Sweep {
        let [oop, ip] = self.spot.tree.data_size;
        match oop + ip {
            0..=8192 => Sweep::Local,
            8193..=65536 => Sweep::SmallTurn,
            _ => Sweep::Turn,
        }
    }

    pub(crate) fn sweep_at(&self, node_idx: u32) -> Sweep {
        let node = self.node(node_idx);
        // A chance node names the street it deals into.
        match node.street - u8::from(node.kind == KIND_CHANCE) {
            2 => Sweep::Local,
            1 => self.turn_sweep(),
            _ => Sweep::Flop,
        }
    }

    pub fn iterate(&mut self) {
        self.sweep_at(0).run(|| self.iterate_inner());
    }

    fn iterate_inner(&mut self) {
        if self.algo == Algorithm::PcfrPlus && self.preds.is_none() {
            self.ensure_preds();
        }
        if !self.fits.is_empty() {
            self.prepare_fits();
        }
        self.sym_dirty = true;
        self.took_in_locks();
        self.iteration += 1;
        let disc = Discounts::for_solve(self.algo, self.spot.board.len(), self.iteration)
            .regrets_ahead(self.algo, self.iteration, self.regrets_ahead);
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
        if node.num_children == 1 || !node.has_data() {
            sigma.fill(1.0);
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
        if !node.has_data() {
            return;
        }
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
        let out = &out[..nh];
        let reach_p = &reach_p[..nh];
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
                    let r = &mut regrets[base..][..nh];
                    let s = &mut strat[base..][..nh];
                    let val = &vals[base..][..nh];
                    let sig = &sigma[base..][..nh];
                    for i in 0..nh {
                        let d = if r[i] > 0.0 { disc.pos } else { disc.neg };
                        r[i] = r[i] * d + (val[i] - out[i]);
                        s[i] = s[i] * disc.strat + reach_p[i] * sig[i];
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
                // Keep maxima out of the update loop so it can vectorize.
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
                let mut buf = Buf::for_overwrite(2 * n);
                let (rbuf, sbuf) = buf.split_at_mut(n);
                for a in 0..na {
                    let base = a * nh;
                    let r = &mut rbuf[base..][..nh];
                    let s = &mut sbuf[base..][..nh];
                    let qr = &rq[base..][..nh];
                    let qs = &sq[base..][..nh];
                    let val = &vals[base..][..nh];
                    let sig = &sigma[base..][..nh];
                    for i in 0..nh {
                        let d = if qr[i] > 0 { disc.pos } else { disc.neg };
                        r[i] = qr[i] as f32 * kr * d + (val[i] - out[i]);
                        s[i] = qs[i] as f32 * kss + reach_p[i] * sig[i];
                    }
                }
                let rmax = block_max(rbuf, f32::abs);
                let smax = block_max(sbuf, std::convert::identity);
                unsafe {
                    let seed = ((self.iteration as u64) << 32) | node_idx as u64;
                    rscale.write_at(
                        node_idx as usize,
                        crate::store::quantize_i16_unbiased(rbuf, rmax, rq, seed),
                    );
                    sscale.write_at(
                        node_idx as usize,
                        crate::store::quantize_u16_unbiased(
                            sbuf,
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
                            crate::store::quantize_i16(rbuf, pmax, pq),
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
        if let Some(visits) = &self.traversal_visits {
            visits.fetch_add(1, Ordering::Relaxed);
        }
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
                spot.fold_values(node_idx, node, p, reach_o, out);
            }
            KIND_TERM_SHOWDOWN => {
                spot.showdown_values(node_idx, node, &dealt, p, reach_o, out);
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
            KIND_ACTION if self.river_at_once(node_idx) => {
                let way = self.way(node_idx, p, reach_o, true, |at, node, sigma| {
                    self.current_strategy(at, node, sigma, free)
                });
                let river = way.pays(spot, p, &dealt);
                self.river_cfr(node_idx, p, reach_p, &river, disc, free, out);
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                if na == 1
                    && self.lock_view(node_idx, free).is_none()
                    && (self.fits.is_empty() || !self.fits.contains_key(&node_idx))
                {
                    self.cfr(
                        self.child_of(node, 0),
                        p,
                        reach_p,
                        reach_o,
                        dealt,
                        disc,
                        free,
                        out,
                    );
                    return;
                }
                let actor = node.player as usize;
                let nh = spot.hands[p].len();
                let nh_a = spot.hands[actor].len();
                let n = na * nh_a;
                // On a turn, independent actions can keep workers busy
                // between deals. A flop already splits at the outer deal.
                let split = node.street == 1
                    && dealt.len == 0
                    && na > 1
                    && self.turn_sweep() != Sweep::Local
                    && rayon::current_num_threads() > 1;
                let own = actor == p;
                // A serial opponent needs only one value row, reused
                // across actions. The traverser retains all rows to learn.
                let rows = if own || split { na } else { 1 };
                let mut scratch = Buf::for_overwrite(n + rows * nh + nh_a);
                let (sigma, rest) = scratch.split_at_mut(n);
                let (vals, next) = rest.split_at_mut(rows * nh);
                self.current_strategy(node_idx, node, sigma, free);
                let visit = |a: usize, val: &mut [f32], next: &mut [f32]| {
                    let child = self.child_of(node, a);
                    val.fill(0.0);
                    // Terminal payoffs use only the opponent's reach.
                    if own && matches!(self.node(child).kind, KIND_TERM_FOLD | KIND_TERM_SHOWDOWN) {
                        self.cfr(child, p, reach_p, reach_o, dealt, disc, free, val);
                        return;
                    }
                    let sig = &sigma[a * nh_a..][..nh_a];
                    let reach = if own { reach_p } else { reach_o };
                    for i in 0..nh_a {
                        next[i] = reach[i] * sig[i];
                    }
                    let (rp, ro) = if own {
                        (&*next, reach_o)
                    } else {
                        (reach_p, &*next)
                    };
                    self.cfr(child, p, rp, ro, dealt, disc, free, val);
                };
                if split {
                    vals.par_chunks_mut(nh).enumerate().for_each(|(a, val)| {
                        visit(a, val, &mut Buf::for_overwrite(nh_a));
                    });
                } else if own {
                    for (a, val) in vals.chunks_mut(nh).enumerate() {
                        visit(a, val, next);
                    }
                } else {
                    for a in 0..na {
                        visit(a, vals, next);
                        for i in 0..nh {
                            out[i] += vals[i];
                        }
                    }
                    return;
                }
                // Always reduce siblings in action order.
                if own {
                    self.learn(node_idx, p, sigma, vals, out, reach_p, disc, free);
                } else {
                    for child in vals.chunks_exact(nh) {
                        for i in 0..nh {
                            out[i] += child[i];
                        }
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    /// `cfr` below a decision on the river, whose endings are worked out. `out`
    /// is written over.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn river_cfr(
        &self,
        node_idx: u32,
        p: usize,
        reach_p: &[f32],
        river: &River,
        disc: &Discounts,
        free: bool,
        out: &mut [f32],
    ) {
        let node = self.node(node_idx);
        if node.kind != KIND_ACTION {
            return river.ending(out);
        }
        let children = self.spot.tree.children_of(node);
        if node.player as usize != p {
            return river.theirs(children, out, |child, out| {
                self.river_cfr(child, p, reach_p, river, disc, free, out)
            });
        }
        let nh = self.spot.hands[p].len();
        let n = children.len() * nh;
        let mut scratch = Buf::for_overwrite(2 * n + nh);
        let (sigma, rest) = scratch.split_at_mut(n);
        let (vals, next) = rest.split_at_mut(n);
        self.current_strategy(node_idx, node, sigma, free);
        for (a, (&child, val)) in children.iter().zip(vals.chunks_mut(nh)).enumerate() {
            // An ending pays by the opponent's reach alone.
            if self.node(child).kind != KIND_ACTION {
                river.ending(val);
                continue;
            }
            let sig = &sigma[a * nh..][..nh];
            for i in 0..nh {
                next[i] = reach_p[i] * sig[i];
            }
            self.river_cfr(child, p, next, river, disc, free, val);
        }
        self.learn(node_idx, p, sigma, vals, out, reach_p, disc, free);
    }

    /// The end of a visit to a decision of the traverser `p`, where the hands
    /// play `sigma` and each action is worth `vals` to them: `out` is written
    /// over with what they are worth, and the decision learns from it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn learn(
        &self,
        node_idx: u32,
        p: usize,
        sigma: &[f32],
        vals: &mut [f32],
        out: &mut [f32],
        reach_p: &[f32],
        disc: &Discounts,
        free: bool,
    ) {
        let node = self.node(node_idx);
        let nh = self.spot.hands[p].len();
        let na = node.num_children as usize;
        if !self.fits.is_empty() {
            if let Some(fit) = self.fits.get(&node_idx) {
                fit.apply(sigma, reach_p, vals, na, nh);
            }
        }
        out.fill(0.0);
        for a in 0..na {
            let sig = &sigma[a * nh..(a + 1) * nh];
            let val = &vals[a * nh..(a + 1) * nh];
            for i in 0..nh {
                out[i] += sig[i] * val[i];
            }
        }
        if self.lock_view(node_idx, free).is_none() {
            self.update_node(node_idx, node, p, sigma, vals, out, reach_p, disc, free);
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
    /// per representative with a zeroed output. Mask dealt cards here
    /// unless the final-board showdown lists already perform that filtering.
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
        let nh_o = spot.hands[1 - p].len();
        let divisor = (46 - node.street as i32) as f32; // turn: 45, river: 44

        // Suit permutations fix ranks. The smallest card in an orbit is
        // its representative and is always in the same output block.
        let valid =
            (self.use_isomorphism && spot.suit_perms.len() > 1).then(|| spot.perms_fixing(&dealt));
        let mut rep_of = [u8::MAX; 52];
        let mut perm_of = [0usize; 52];
        for c in 0..52u8 {
            if self.child_of(node, c as usize) == SENTINEL || dealt.contains(c) {
                continue;
            }
            let rep = &mut rep_of[c as usize];
            *rep = c;
            if let Some(valid) = &valid {
                for &k in valid {
                    let pc = crate::cards::permute_card(c, &spot.suit_perms[k]);
                    if pc < *rep {
                        *rep = pc;
                        perm_of[c as usize] = k;
                    }
                }
            }
        }
        // An outer flop deal already has ample parallel work. Coarsen
        // nested river splits and keep its bare runouts local.
        let showdown = node.street == 2 && self.action_free_runout(node);
        let grain = if node.street == 1 {
            1
        } else if dealt.len > 0 {
            if showdown {
                52
            } else {
                8
            }
        } else if self.turn_sweep() == Sweep::Local {
            52
        } else {
            4
        };
        let blocked = spot.blocked_hands();
        crate::scratch::deal_rows(
            &rep_of,
            &perm_of,
            &spot.hand_perm[p],
            grain,
            out,
            |c, dst| {
                let child = self.child_of(node, c as usize);
                // Sorted final-board lists omit blocked hands on both sides.
                if showdown {
                    recurse(self, child, reach_p, reach_o, dealt.push(c), dst);
                    return;
                }
                // Read-only traversals pass an empty reach_p. RNR passes two
                // opponent ranges back to back.
                let mut buf = Buf::for_overwrite(reach_p.len() + reach_o.len());
                let (rp, ro) = buf.split_at_mut(reach_p.len());
                let mine = &blocked[p][c as usize];
                if !rp.is_empty() {
                    rp.copy_from_slice(reach_p);
                    for &i in mine {
                        rp[i as usize] = 0.0;
                    }
                }
                ro.copy_from_slice(reach_o);
                let other = &blocked[1 - p][c as usize];
                for block in ro.chunks_mut(nh_o) {
                    for &i in other {
                        block[i as usize] = 0.0;
                    }
                }
                recurse(self, child, rp, ro, dealt.push(c), dst);
                for &i in mine {
                    dst[i as usize] = 0.0;
                }
            },
        );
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
            let nh = lock.len() / node.num_children as usize;
            let rows = sigma.chunks_exact_mut(sigma.len() / node.num_children as usize);
            for (row, lock) in rows.zip(lock.chunks_exact(nh)) {
                row[..nh].copy_from_slice(lock);
            }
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

    /// Normalized cumulative strategy of `node` from the strategy arena `store`,
    /// a row per action. A row of `sigma` may be longer than the hands: what is
    /// past them means nothing. (Action by action, so the processor takes many
    /// hands of a row at a time.)
    pub(crate) fn strategy_from(&self, store: &Store, node: &Node, sigma: &mut [f32]) {
        if node.num_children == 1 || !node.has_data() {
            sigma.fill(1.0);
            return;
        }
        let nh = self.spot.hands[node.player as usize].len();
        let na = node.num_children as usize;
        let even = 1.0 / na as f32;
        match store {
            Store::F32(b) => {
                let sums = unsafe { b.slice(node.data_offset, na * nh) };
                if na == 2 && sigma.len() == 2 * nh {
                    let (a, b) = sums.split_at(nh);
                    let (sa, sb) = sigma.split_at_mut(nh);
                    let sb = &mut sb[..nh];
                    let b = &b[..nh];
                    for i in 0..nh {
                        let x = a[i].max(0.0) as f64;
                        let y = b[i].max(0.0) as f64;
                        let sum = x + y;
                        sa[i] = if sum > 1e-12 { (x / sum) as f32 } else { 0.5 };
                        sb[i] = if sum > 1e-12 { (y / sum) as f32 } else { 0.5 };
                    }
                    return;
                }
                let mut all = vec![0f64; nh];
                for sums in sums.chunks_exact(nh) {
                    for (all, x) in all.iter_mut().zip(sums) {
                        *all += x.max(0.0) as f64;
                    }
                }
                let rows = sigma.chunks_exact_mut(sigma.len() / na);
                for (row, sums) in rows.zip(sums.chunks_exact(nh)) {
                    for ((out, x), &all) in row.iter_mut().zip(sums).zip(&all) {
                        let share = (x.max(0.0) as f64 / all) as f32;
                        *out = if all > 1e-12 { share } else { even };
                    }
                }
            }
            // Normalization cancels the scale: average directly on quants.
            Store::U16 { q, .. } => {
                let sums = unsafe { q.slice(node.data_offset, na * nh) };
                if na == 2 && sigma.len() == 2 * nh {
                    return match_two(sums, nh, sigma, 0.0);
                }
                let mut all = vec![0i32; nh];
                for sums in sums.chunks_exact(nh) {
                    for (all, &x) in all.iter_mut().zip(sums) {
                        *all += x as i32;
                    }
                }
                let rows = sigma.chunks_exact_mut(sigma.len() / na);
                for (row, sums) in rows.zip(sums.chunks_exact(nh)) {
                    for ((out, &x), &all) in row.iter_mut().zip(sums).zip(&all) {
                        let share = x as f32 * (1.0 / all as f32);
                        *out = if all > 0 { share } else { even };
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
    /// Whether branches left out by suit symmetry are out of date.
    pub(crate) fn is_sym_dirty(&self) -> bool {
        self.sym_dirty
    }

    /// Mark sibling chance branches as stale (e.g. before the GPU writes fresh
    /// data into the representative branches only).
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
        let spot = &*self.spot;
        let src = &spot.tree.nodes[src_idx as usize];
        let dst = &spot.tree.nodes[dst_idx as usize];
        debug_assert_eq!(src.kind, dst.kind);
        match src.kind {
            KIND_ACTION => {
                let na = src.num_children as usize;
                if src.has_data() {
                    let p = src.player as usize;
                    let nh = spot.hands[p].len();
                    let n = na * nh;
                    let tbl = &spot.hand_perm[p][k];
                    let lock = self.locks.get(&src_idx);
                    unsafe {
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
                    // the free villain's own arenas ("trust the read"): same
                    // transport, materializing only the locks that bind him
                    if let Some(f) = self.free_arenas.as_deref().filter(|f| f.villain == p) {
                        let free_lock = self.lock_view(src_idx, true);
                        unsafe {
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
                    self.copy_branch(sc, dc, k);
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
                    self.copy_branch(sc, dc, k);
                }
            }
            _ => {}
        }
    }
}

/// Independent lanes remove the loop-carried dependency from a scalar max.
/// Only maxima are regrouped. Sums always use the original order.
#[inline]
fn block_max(values: &[f32], measure: impl Fn(f32) -> f32) -> f32 {
    let mut peaks = [0f32; 8];
    let (blocks, tail) = values.as_chunks::<8>();
    for block in blocks {
        for i in 0..8 {
            peaks[i] = peaks[i].max(measure(block[i]));
        }
    }
    let top = peaks.into_iter().fold(0.0, f32::max);
    tail.iter().copied().map(measure).fold(top, f32::max)
}

/// Two actions need no scratch or tail block. The two positive i16s sum
/// exactly in f32; both stores still multiply by the rounded reciprocal.
#[inline]
fn match_two<T: Copy + Into<f32>>(src: &[T], nh: usize, sigma: &mut [f32], least: f32) {
    let (a, b) = src.split_at(nh);
    let (sa, sb) = sigma.split_at_mut(nh);
    let b = &b[..nh];
    let sb = &mut sb[..nh];
    for i in 0..nh {
        let x = a[i].into().max(0.0);
        let y = b[i].into().max(0.0);
        let sum = x + y;
        let inv = 1.0 / sum;
        sa[i] = if sum > least { x * inv } else { 0.5 };
        sb[i] = if sum > least { y * inv } else { 0.5 };
    }
}

/// Hands regret matching works on at a time. It goes action by action over a
/// block of hands, which compiles to vector code; hand by hand it does not.
/// Each hand's sum still adds its actions in order, so no bit changes.
const MATCH_BLOCK: usize = 64;

/// Regret matching: sigma proportional to positive regrets, uniform when all
/// regrets are non-positive.
pub fn regret_match(regrets: &[f32], na: usize, nh: usize, sigma: &mut [f32]) {
    debug_assert_eq!(regrets.len(), na * nh);
    debug_assert_eq!(sigma.len(), na * nh);
    if na == 2 {
        return match_two(regrets, nh, sigma, 1e-12);
    }
    let u = 1.0 / na as f32;
    for start in (0..nh).step_by(MATCH_BLOCK) {
        let w = MATCH_BLOCK.min(nh - start);
        let mut sum = [0f32; MATCH_BLOCK];
        for a in 0..na {
            let row = &regrets[a * nh + start..][..w];
            for (s, &r) in sum.iter_mut().zip(row) {
                *s += r.max(0.0);
            }
        }
        let inv = sum.map(|s| 1.0 / s);
        for a in 0..na {
            let row = &regrets[a * nh + start..][..w];
            let out = &mut sigma[a * nh + start..][..w];
            for i in 0..w {
                let share = row[i].max(0.0) * inv[i];
                out[i] = if sum[i] > 1e-12 { share } else { u };
            }
        }
    }
}

/// Regret matching directly on quantized regrets (the per-node scale cancels
/// in the normalization, so it never needs to be applied).
pub fn regret_match_q(q: &[i16], na: usize, nh: usize, sigma: &mut [f32]) {
    debug_assert_eq!(q.len(), na * nh);
    debug_assert_eq!(sigma.len(), na * nh);
    if na == 2 {
        return match_two(q, nh, sigma, 0.0);
    }
    let u = 1.0 / na as f32;
    for start in (0..nh).step_by(MATCH_BLOCK) {
        let w = MATCH_BLOCK.min(nh - start);
        let mut sum = [0i32; MATCH_BLOCK];
        for a in 0..na {
            let row = &q[a * nh + start..][..w];
            for (s, &v) in sum.iter_mut().zip(row) {
                *s += v.max(0) as i32;
            }
        }
        let inv = sum.map(|s| 1.0 / s as f32);
        for a in 0..na {
            let row = &q[a * nh + start..][..w];
            let out = &mut sigma[a * nh + start..][..w];
            for i in 0..w {
                let share = row[i].max(0) as f32 * inv[i];
                out[i] = if sum[i] > 0 { share } else { u };
            }
        }
    }
}

/// Regret matching where `sigma` already holds the (possibly predicted)
/// regret values; normalized in place.
pub fn regret_match_inplace(sigma: &mut [f32], na: usize, nh: usize) {
    debug_assert_eq!(sigma.len(), na * nh);
    let u = 1.0 / na as f32;
    for start in (0..nh).step_by(MATCH_BLOCK) {
        let w = MATCH_BLOCK.min(nh - start);
        let mut sum = [0f32; MATCH_BLOCK];
        for a in 0..na {
            let row = &sigma[a * nh + start..][..w];
            for (s, &r) in sum.iter_mut().zip(row) {
                *s += r.max(0.0);
            }
        }
        let inv = sum.map(|s| 1.0 / s);
        for a in 0..na {
            let row = &mut sigma[a * nh + start..][..w];
            for i in 0..w {
                let share = row[i].max(0.0) * inv[i];
                row[i] = if sum[i] > 1e-12 { share } else { u };
            }
        }
    }
}

#[cfg(test)]
mod regret_match_tests {
    use super::*;

    /// Regret matching hand by hand, as it was written before.
    fn by_hand(regrets: &[f32], na: usize, nh: usize, least: f32) -> Vec<u32> {
        let mut sigma = vec![0u32; na * nh];
        for i in 0..nh {
            let mut sum = 0f32;
            for a in 0..na {
                sum += regrets[a * nh + i].max(0.0);
            }
            for a in 0..na {
                let v = if sum > least {
                    let inv = 1.0 / sum;
                    regrets[a * nh + i].max(0.0) * inv
                } else {
                    1.0 / na as f32
                };
                sigma[a * nh + i] = v.to_bits();
            }
        }
        sigma
    }

    #[test]
    fn blocks_of_hands_match_as_one_hand_does_to_the_bit() {
        let mut k = 7u32;
        let mut next = move || {
            k = k.wrapping_mul(1664525).wrapping_add(1013904223);
            k >> 8
        };
        let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        for na in 1..=6 {
            for nh in [1, 2, 7, 63, 64, 65, 128, 257, 1326] {
                // a third of the hands have no positive regret
                let q: Vec<i16> = (0..na * nh)
                    .map(|k| match next() {
                        v if (k % nh) % 3 == 0 => -((v % 32768) as i16),
                        v if v % 5 == 0 => 0,
                        v => (v % 65535) as u16 as i16,
                    })
                    .collect();
                // ties, both zeros and sums on either side of the threshold
                let r: Vec<f32> = q
                    .iter()
                    .map(|&v| match next() % 8 {
                        0 => 0.0,
                        1 => -0.0,
                        2 => v as f32 * 1e-17,
                        _ => v as f32 * 0.0137,
                    })
                    .collect();
                let mut got = vec![9.0; na * nh];
                regret_match_q(&q, na, nh, &mut got);
                // the integer sums are exact in f32 only below 2^24, which
                // six actions of at most 32767 stay under
                let as_f32: Vec<f32> = q.iter().map(|&v| v as f32).collect();
                assert_eq!(bits(&got), by_hand(&as_f32, na, nh, 0.0), "{na} x {nh}");
                let want = by_hand(&r, na, nh, 1e-12);
                regret_match(&r, na, nh, &mut got);
                assert_eq!(bits(&got), want, "{na} x {nh}");
                got.copy_from_slice(&r);
                regret_match_inplace(&mut got, na, nh);
                assert_eq!(bits(&got), want, "{na} x {nh}");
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

    /// What three players from the turn on, four players and the data pool's check
    /// count on: t^1.5 / (t^1.5 + 1) from the first iteration on, everything else as
    /// in `Dcfr`.
    #[test]
    fn the_published_pace_keeps_one_alpha() {
        let published = Algorithm::Dcfr.published();
        for (cards, t) in [(3, 1), (3, 9), (4, 25), (3, 400), (5, 9)] {
            let d = Discounts::for_solve(published, cards, t);
            let ta = (t as f64).powf(1.5);
            assert_eq!(d.pos, (ta / (ta + 1.0)) as f32);
            let ours = Discounts::for_solve(Algorithm::Dcfr, cards, t);
            assert_eq!((d.neg, d.strat), (ours.neg, ours.strat));
        }
        assert_eq!(Algorithm::parse(published.name()), Ok(published));
        assert_eq!(Algorithm::CfrPlus.published(), Algorithm::CfrPlus);
    }

    /// Three players on the flop forget their first iterations as two do. From the
    /// turn on, with four players, and where somebody asks for it the published
    /// pace stays.
    #[test]
    fn three_players_on_the_flop_take_the_pace_of_two() {
        let (ours, theirs) = (Algorithm::Dcfr, Algorithm::DcfrPublished);
        for (players, cards, algo) in [
            (3, 3, ours),
            (3, 4, theirs),
            (3, 5, theirs),
            (4, 3, theirs),
            (4, 4, theirs),
        ] {
            for (t, ahead) in [(5, 0), (21, 0), (21, 80)] {
                let d = Discounts::multiway(ours, players, cards, t, ahead);
                let want = Discounts::for_solve(algo, cards, t).regrets_ahead(algo, t, ahead);
                let all = |d: &Discounts| (d.pos, d.neg, d.strat);
                assert_eq!(all(&d), all(&want), "{players} players, {cards} cards");
                let asked = Discounts::multiway(theirs, players, cards, t, ahead);
                let old = Discounts::for_solve(theirs, cards, t).regrets_ahead(theirs, t, ahead);
                assert_eq!(all(&asked), all(&old));
            }
        }
    }

    /// After a first pass the average starts young and the regrets do not.
    #[test]
    fn regrets_ahead_of_the_average_fade_at_their_own_pace() {
        let dcfr = Algorithm::Dcfr;
        let plain = Discounts::for_solve(dcfr, 3, 21);
        let ahead = plain.regrets_ahead(dcfr, 21, 30);
        assert_eq!(ahead.pos, Discounts::for_solve(dcfr, 3, 51).pos);
        assert_eq!((ahead.neg, ahead.strat), (plain.neg, plain.strat));
        assert_eq!(plain.regrets_ahead(dcfr, 21, 0).pos, plain.pos);
    }
}
