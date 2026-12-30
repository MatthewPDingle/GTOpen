//! Vectorized CFR for three-player postflop trees (CPU).
//!
//! Alternating updates: each iteration runs one traversal per player. A
//! traversal carries the traverser's reach and both opponents' reaches;
//! terminals use the exact three-player evaluators in `eval`. Chance nodes
//! parallelize over cards and fold suit-isomorphic cards onto one
//! representative, as the heads-up solver does.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use rayon::prelude::*;
use serde::Serialize;

use super::{
    eval::{folded_cfv, terminal_cfv, Precision},
    game::MwSpot,
    tree::{MwNode, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, NP},
};
use crate::{
    cfr::{regret_match, regret_match_inplace, regret_match_q, Algorithm, Discounts, RunOptions},
    exit::Exit,
    scratch::Buf,
    store::{Storage, Store},
    tree::SENTINEL,
};

/// The three players' reaches, once or several times over: a walk gives a row
/// of values for each (`EvalMode::Both` gives two rows for one).
pub(super) type Reaches<'a> = &'a [[&'a [f32]; NP]];
/// The player model put on each of the three, if any.
pub(super) type Models = [Option<Arc<crate::query::PlayerModel>>; NP];
/// The walk that goes on below a dealt card.
type Below<'a> = &'a (dyn Fn(&MwSolver, u32, Reaches, Dealt, &mut [f32]) + Sync);

/// A card a chance node can deal: the card that stands for its suit twins,
/// and the suit swap (index into `suit_perms`) that leads to it.
#[derive(Clone, Copy)]
pub(super) struct NextCard {
    pub card: u8,
    pub stands: u8,
    pub swap: usize,
}

/// Cards dealt below the root board.
#[derive(Debug, Copy, Clone, Default)]
pub struct Dealt {
    pub cards: [u8; 2],
    pub len: u8,
}

impl Dealt {
    pub fn push(mut self, c: u8) -> Self {
        self.cards[self.len as usize] = c;
        self.len += 1;
        self
    }
    pub fn contains(&self, c: u8) -> bool {
        self.as_slice().contains(&c)
    }
    pub fn as_slice(&self) -> &[u8] {
        &self.cards[..self.len as usize]
    }
}

impl From<Dealt> for crate::game::Dealt {
    fn from(d: Dealt) -> Self {
        crate::game::Dealt {
            cards: d.cards,
            len: d.len,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MwProgress {
    pub iteration: u32,
    /// Each player's best-response gain over its current EV, in chips.
    pub gaps: [f64; NP],
    /// Each player's EV under the average profile, in chips.
    pub evs: [f64; NP],
    /// Mean gap (NashConv / 3), in chips and in % of the starting pot.
    pub exploit_chips: f64,
    pub exploit_pct_pot: f64,
    pub elapsed_secs: f64,
}

/// What a player's hands play in a read-only traversal.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EvalMode {
    BestResponse,
    Average,
    /// One row of values for each of the two, in this order. The others play
    /// the same against both, so a terminal is priced once.
    Both,
}

impl EvalMode {
    fn rows(self) -> usize {
        1 + (self == EvalMode::Both) as usize
    }
}

pub struct MwSolver {
    pub spot: Arc<MwSpot>,
    pub storage: Storage,
    pub regrets: [Store; NP],
    pub strat: [Store; NP],
    pub preds: Option<Box<[Store; NP]>>,
    pub iteration: u32,
    /// Iterations the regrets have behind them beyond `iteration`
    /// (`Discounts::regrets_ahead`); not saved.
    pub(crate) regrets_ahead: u32,
    pub algo: Algorithm,
    pub use_isomorphism: bool,
    /// Fixed strategies by node (na*nh, action-major).
    pub locks: std::collections::HashMap<u32, Vec<f32>>,
    /// Human-readable label per locked node (shown in the Browse lock list).
    pub lock_labels: std::collections::HashMap<u32, String>,
    /// The model put on each player, read through `MwSolver::model_of`.
    pub(super) models: Models,
    /// Undo/redo journal for UI/API lock edits (session-only, not saved).
    pub(crate) lock_history: crate::lock_history::LockHistory<Models>,
    /// A lock was set, changed or removed since the last solve step: what the
    /// averages hold answers another game (`restart_after_locks`).
    pub(crate) locks_moved: bool,
    sym_dirty: bool,
    /// Loaded from a `no_rivers` small save: flop/turn strategies and river-entry
    /// CFVs are present, and individual rivers are solved on demand when browsed.
    pub(super) no_rivers: bool,
    /// Saved river-chance CFVs for instant flop & turn EV queries on `no_rivers` saves.
    pub(super) river_cfvs: Option<Arc<super::save::MwRiverCfvs>>,
    /// Canonical river-root node indices already solved on demand in this session.
    pub(super) solved_rivers: std::collections::HashSet<u32>,
}

/// A new array of player `p`: regrets or predictions (`signed`), or sums.
fn new_store(spot: &MwSpot, storage: Storage, p: usize, signed: bool) -> Store {
    let len = spot.tree.data_size[p];
    match storage {
        Storage::F32 => Store::f32(len),
        Storage::Compressed if signed => Store::i16(len, spot.tree.nodes.len()),
        Storage::Compressed => Store::u16(len, spot.tree.nodes.len()),
    }
}

impl MwSolver {
    pub fn new(spot: Arc<MwSpot>, storage: Storage) -> MwSolver {
        let new = |signed| std::array::from_fn(|p| new_store(&spot, storage, p, signed));
        MwSolver {
            regrets: new(true),
            strat: new(false),
            preds: None,
            spot,
            storage,
            iteration: 0,
            regrets_ahead: 0,
            algo: Algorithm::Dcfr,
            use_isomorphism: true,
            locks: Default::default(),
            lock_labels: Default::default(),
            models: Default::default(),
            lock_history: Default::default(),
            locks_moved: false,
            sym_dirty: false,
            no_rivers: false,
            river_cfvs: None,
            solved_rivers: std::collections::HashSet::new(),
        }
    }

    /// Whether this solver was loaded from a `no_rivers` small save.
    pub fn is_no_rivers(&self) -> bool {
        self.no_rivers
    }

    /// Drop `no_rivers` state when a full solve or lock edit invalidates the
    /// saved river-entry CFVs.
    pub(crate) fn clear_no_rivers(&mut self) {
        self.no_rivers = false;
        self.river_cfvs = None;
        self.solved_rivers.clear();
    }

    /// Average-strategy CFVs at `node_idx` for player `p` (f64 precision).
    pub(super) fn eval_avg(
        &self,
        node_idx: u32,
        p: usize,
        reach: [&[f32]; NP],
        dealt: Dealt,
    ) -> Vec<f32> {
        let mut out = vec![0f32; self.spot.hands[p].len()];
        let never = || false;
        self.eval_into::<f64>(
            node_idx,
            p,
            reach,
            dealt,
            EvalMode::Average,
            &Exit::when(&never),
            &mut out,
        );
        out
    }

    /// If this solver was loaded from a `no_rivers` small save and `path`
    /// enters a river card that hasn't been solved yet, solve that single
    /// river subtree in-place on CPU (~50–250 ms) and cache it in the arenas.
    pub fn ensure_river_solved(&mut self, path: &[crate::query::PathStep]) -> Result<(), String> {
        if !self.no_rivers {
            return Ok(());
        }
        let need_cards = 5usize.saturating_sub(self.spot.board.len());
        if need_cards == 0 {
            return Ok(());
        }
        let mut dealt = 0usize;
        let mut river_prefix_len = None;
        for (i, step) in path.iter().enumerate() {
            if matches!(step, crate::query::PathStep::Card { .. }) {
                dealt += 1;
                if dealt == need_cards {
                    river_prefix_len = Some(i + 1);
                    break;
                }
            }
        }
        let Some(prefix_len) = river_prefix_len else {
            return Ok(());
        };
        let prefix = &path[..prefix_len];
        let (canon, _) = self.canonical_path_with_perm(prefix);
        let walk = super::query::walk_for_view(self, &canon)?;
        let root = walk.idx;
        if self.solved_rivers.contains(&root) {
            return Ok(());
        }
        if self.node(root).kind != KIND_ACTION {
            self.solved_rivers.insert(root);
            return Ok(());
        }
        let rr = [&walk.reach[0][..], &walk.reach[1][..], &walk.reach[2][..]];
        let never = || false;
        let exit = Exit::when(&never);
        for t in 1..=150u32 {
            let disc = Discounts::multiway(Algorithm::Dcfr, 5, t, 0);
            for p in 0..NP {
                let mut out = vec![0f32; self.spot.hands[p].len()];
                self.cfr(root, p, rr, walk.dealt, &disc, &exit, &mut out);
            }
        }
        self.mark_sym_dirty();
        self.ensure_symmetric();
        self.solved_rivers.insert(root);
        Ok(())
    }

    pub fn arena_bytes(&self) -> u64 {
        let mut t: u64 = self
            .regrets
            .iter()
            .chain(self.strat.iter())
            .map(Store::bytes)
            .sum();
        if let Some(p) = &self.preds {
            t += p.iter().map(Store::bytes).sum::<u64>();
        }
        t
    }

    fn ensure_preds(&mut self) {
        if self.preds.is_some() {
            return;
        }
        let new = |p| new_store(&self.spot, self.storage, p, true);
        self.preds = Some(Box::new(std::array::from_fn(new)));
    }

    #[inline]
    pub(super) fn node(&self, idx: u32) -> &MwNode {
        &self.spot.tree.nodes[idx as usize]
    }

    /// Player `p` has folded and nothing below `node` changes what that cost.
    pub(super) fn is_out(&self, node: &MwNode, p: usize) -> bool {
        node.live & (1 << p) == 0 && self.spot.icm.is_none()
    }

    pub fn iterate(&mut self) {
        self.iterate_until(&|| false);
    }

    /// One round that is left as soon as `quit` says so. Returns whether it
    /// was completed. The decisions it had finished keep what they learned
    /// and the others stay as they were, which a later round evens out, so it
    /// does not count as a round. A first round that is left goes back to the
    /// untouched spot: it has nothing worth showing yet.
    pub fn iterate_until(&mut self, quit: &(dyn Fn() -> bool + Sync)) -> bool {
        self.clear_no_rivers();
        let exit = Exit::when(quit);
        if self.algo == Algorithm::PcfrPlus {
            self.ensure_preds();
        }
        self.sym_dirty = true;
        let moved = std::mem::take(&mut self.locks_moved);
        self.iteration += 1;
        let ahead = self.regrets_ahead;
        let disc = Discounts::multiway(self.algo, self.spot.board.len(), self.iteration, ahead);
        for p in 0..NP {
            let mut out = Buf::zeroed(self.spot.hands[p].len());
            let w = &self.spot.weights;
            self.cfr(
                0,
                p,
                [&w[0], &w[1], &w[2]],
                Dealt::default(),
                &disc,
                &exit,
                &mut out,
            );
            if exit.left() {
                self.iteration -= 1;
                self.locks_moved = moved;
                if self.iteration == 0 {
                    self.reset_arenas();
                }
                return false;
            }
        }
        true
    }

    /// The part of a round in which player p learns, and nobody else.
    #[cfg(all(test, feature = "card"))]
    pub(super) fn learn(&mut self, p: usize) {
        self.sym_dirty = true;
        self.iteration += 1;
        let ahead = self.regrets_ahead;
        let disc = Discounts::multiway(self.algo, self.spot.board.len(), self.iteration, ahead);
        let mut out = Buf::zeroed(self.spot.hands[p].len());
        let w = &self.spot.weights;
        let (reach, exit) = ([&w[0][..], &w[1], &w[2]], Exit::when(&|| false));
        self.cfr(0, p, reach, Dealt::default(), &disc, &exit, &mut out);
    }

    pub fn current_strategy(&self, node_idx: u32, node: &MwNode, sigma: &mut [f32]) {
        if let Some(lock) = self.locks.get(&node_idx) {
            sigma.copy_from_slice(lock);
            return;
        }
        let p = node.player as usize;
        let nh = self.spot.hands[p].len();
        let na = node.num_children as usize;
        let n = na * nh;
        let off = node.data_offset;
        let preds = if self.algo == Algorithm::PcfrPlus {
            self.preds.as_deref()
        } else {
            None
        };
        match (&self.regrets[p], preds) {
            (Store::F32(rb), None) => regret_match(unsafe { rb.slice(off, n) }, na, nh, sigma),
            (Store::F32(rb), Some(pr)) => {
                let r = unsafe { rb.slice(off, n) };
                let Store::F32(pb) = &pr[p] else {
                    unreachable!()
                };
                let pv = unsafe { pb.slice(off, n) };
                for i in 0..n {
                    sigma[i] = r[i].max(0.0) + pv[i];
                }
                regret_match_inplace(sigma, na, nh);
            }
            (Store::I16 { q, .. }, None) => {
                regret_match_q(unsafe { q.slice(off, n) }, na, nh, sigma)
            }
            (Store::I16 { q, scale }, Some(pr)) => {
                let qr = unsafe { q.slice(off, n) };
                let kr = unsafe { scale.read_at(node_idx as usize) } / 32767.0;
                let Store::I16 { q: pq, scale: ps } = &pr[p] else {
                    unreachable!()
                };
                let qp = unsafe { pq.slice(off, n) };
                let kp = unsafe { ps.read_at(node_idx as usize) } / 32767.0;
                for i in 0..n {
                    sigma[i] = qr[i].max(0) as f32 * kr + qp[i] as f32 * kp;
                }
                regret_match_inplace(sigma, na, nh);
            }
            _ => unreachable!("regret store mismatch"),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn update_node(
        &self,
        node_idx: u32,
        node: &MwNode,
        p: usize,
        sigma: &[f32],
        vals: &[f32],
        out: &[f32],
        reach_p: &[f32],
        disc: &Discounts,
    ) {
        let nh = self.spot.hands[p].len();
        let na = node.num_children as usize;
        let n = na * nh;
        let off = node.data_offset;
        let preds = if self.algo == Algorithm::PcfrPlus {
            self.preds.as_deref()
        } else {
            None
        };
        match self.storage {
            Storage::F32 => {
                let Store::F32(rb) = &self.regrets[p] else {
                    unreachable!()
                };
                let Store::F32(sb) = &self.strat[p] else {
                    unreachable!()
                };
                let regrets = unsafe { rb.slice(off, n) };
                let strat = unsafe { sb.slice(off, n) };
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
                if let Some(pr) = preds {
                    let Store::F32(pb) = &pr[p] else {
                        unreachable!()
                    };
                    let pv = unsafe { pb.slice(off, n) };
                    for a in 0..na {
                        for i in 0..nh {
                            pv[a * nh + i] = vals[a * nh + i] - out[i];
                        }
                    }
                }
            }
            Storage::Compressed => {
                let Store::I16 {
                    q: rq,
                    scale: rscale,
                } = &self.regrets[p]
                else {
                    unreachable!()
                };
                let Store::U16 {
                    q: sq,
                    scale: sscale,
                } = &self.strat[p]
                else {
                    unreachable!()
                };
                let rq = unsafe { rq.slice(off, n) };
                let sq = unsafe { sq.slice(off, n) };
                let kr = unsafe { rscale.read_at(node_idx as usize) } / 32767.0;
                let kss = unsafe { sscale.read_at(node_idx as usize) } / 65535.0 * disc.strat;
                let mut rbuf = Buf::for_overwrite(n);
                let mut sbuf = Buf::for_overwrite(n);
                let (mut rmax, mut smax) = (0f32, 0f32);
                for a in 0..na {
                    let base = a * nh;
                    for i in 0..nh {
                        let qv = rq[base + i];
                        let d = if qv > 0 { disc.pos } else { disc.neg };
                        let nr = qv as f32 * kr * d + (vals[base + i] - out[i]);
                        rbuf[base + i] = nr;
                        rmax = rmax.max(nr.abs());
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
                            seed ^ 0xD1B5_4A32_D192_ED03,
                        ),
                    );
                }
                if let Some(pr) = preds {
                    let mut pmax = 0f32;
                    for a in 0..na {
                        for i in 0..nh {
                            let d = vals[a * nh + i] - out[i];
                            rbuf[a * nh + i] = d;
                            pmax = pmax.max(d.abs());
                        }
                    }
                    let Store::I16 { q: pq, scale: ps } = &pr[p] else {
                        unreachable!()
                    };
                    unsafe {
                        ps.write_at(
                            node_idx as usize,
                            crate::store::quantize_i16(&rbuf, pmax, pq.slice(off, n)),
                        );
                    }
                }
            }
        }
    }

    /// Vector CFR traversal for traverser `p`; `out` must be zeroed. Once
    /// `exit` was taken `out` is not whole: nothing is learned from it and the
    /// caller throws it away.
    #[allow(clippy::too_many_arguments)]
    fn cfr(
        &self,
        node_idx: u32,
        p: usize,
        reach: [&[f32]; NP],
        dealt: Dealt,
        disc: &Discounts,
        exit: &Exit<'_>,
        out: &mut [f32],
    ) {
        let node = self.node(node_idx);
        let spot = &*self.spot;
        // Mirror images of a hand get its very numbers. Added up in another
        // order theirs could end in another digit, and where two actions win
        // as much, regret matching makes a whole decision out of that.
        let mirrors = spot.mirrors(p, dealt.as_slice());
        let mirrors = mirrors.filter(|_| self.use_isomorphism);
        let mirror = |out: &mut [f32]| {
            for (h, &first) in mirrors.into_iter().flatten().enumerate() {
                out[h] = out[first as usize];
            }
        };
        if self.is_out(node, p) {
            folded_cfv::<f32>(spot, node, p, reach, out);
            return mirror(out);
        }
        match node.kind {
            KIND_TERM_FOLD | KIND_TERM_SHOWDOWN => {
                if opponents_dead(p, &reach) {
                    return;
                }
                terminal_cfv::<f32>(spot, node, dealt.as_slice(), p, reach, out, None);
                mirror(out);
            }
            KIND_CHANCE => {
                self.chance_node(node, p, &[reach], dealt, exit, out, &|s, c, r, d, o| {
                    s.cfr(c, p, r[0], d, disc, exit, o)
                });
                mirror(out);
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                let actor = node.player as usize;
                let nh_a = spot.hands[actor].len();
                let mut sigma = Buf::for_overwrite(na * nh_a);
                self.current_strategy(node_idx, node, &mut sigma);
                let mut rbuf = Buf::for_overwrite(nh_a);
                if actor == p {
                    let nh = nh_a;
                    let mut vals = Buf::zeroed(na * nh);
                    // A fold costs the chips put in times what the others can
                    // hold. A showdown right after this decision finds that
                    // weight on its way, so the fold (action 0) comes last.
                    let mut mass: Option<Buf> = None;
                    for a in (0..na).rev() {
                        let child_idx = spot.tree.child(node, a);
                        let child = self.node(child_idx);
                        let vals = &mut vals[a * nh..(a + 1) * nh];
                        if let Some(mass) = mass.as_ref().filter(|_| self.is_out(child, p)) {
                            let lost = -child.put[p];
                            vals.iter_mut()
                                .zip(&**mass)
                                .for_each(|(v, m)| *v = lost * m);
                            continue;
                        }
                        if child.kind == KIND_TERM_SHOWDOWN && mass.is_none() {
                            if !opponents_dead(p, &reach) {
                                let m = mass.insert(Buf::for_overwrite(nh));
                                let dealt = dealt.as_slice();
                                terminal_cfv::<f32>(spot, child, dealt, p, reach, vals, Some(m));
                                mirror(vals);
                                mirror(m);
                            }
                            continue;
                        }
                        let sig = &sigma[a * nh..(a + 1) * nh];
                        for i in 0..nh {
                            rbuf[i] = reach[p][i] * sig[i];
                        }
                        let mut r = reach;
                        r[p] = &rbuf;
                        self.cfr(child_idx, p, r, dealt, disc, exit, vals);
                        if exit.left() {
                            return;
                        }
                    }
                    for a in 0..na {
                        let sig = &sigma[a * nh..(a + 1) * nh];
                        let v = &vals[a * nh..(a + 1) * nh];
                        for i in 0..nh {
                            out[i] += sig[i] * v[i];
                        }
                    }
                    if !self.locks.contains_key(&node_idx) {
                        self.update_node(node_idx, node, p, &sigma, &vals, out, reach[p], disc);
                    }
                } else {
                    let nh = spot.hands[p].len();
                    let mut child_out = Buf::for_overwrite(nh);
                    for a in 0..na {
                        let sig = &sigma[a * nh_a..(a + 1) * nh_a];
                        for j in 0..nh_a {
                            rbuf[j] = reach[actor][j] * sig[j];
                        }
                        let mut r = reach;
                        r[actor] = &rbuf;
                        child_out.fill(0.0);
                        let child = spot.tree.child(node, a);
                        self.cfr(child, p, r, dealt, disc, exit, &mut child_out);
                        if exit.left() {
                            return;
                        }
                        for i in 0..nh {
                            out[i] += child_out[i];
                        }
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    /// The cards `node` can deal.
    pub(super) fn next_cards(&self, node: &MwNode, dealt: Dealt) -> Vec<NextCard> {
        let spot = &*self.spot;
        let valid = if self.use_isomorphism && spot.suit_perms.len() > 1 {
            spot.perms_fixing(dealt.as_slice())
        } else {
            Vec::new()
        };
        (0..52u8)
            .filter(|&c| {
                spot.tree.children[node.children_start as usize + c as usize] != SENTINEL
                    && !dealt.contains(c)
            })
            .map(|card| {
                let (stands, swap) = spot.card_rep(card, &valid);
                NextCard { card, stands, swap }
            })
            .collect()
    }

    /// The values below one card of a chance node, with the hands that hold
    /// it out of the reaches. `len`: how many numbers that is.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn card_values(
        &self,
        node: &MwNode,
        p: usize,
        reach: Reaches,
        dealt: Dealt,
        c: u8,
        len: usize,
        below: Below,
    ) -> Buf {
        debug_assert_eq!(len % self.spot.hands[p].len(), 0);
        let spot = &*self.spot;
        let cm = 1u64 << c;
        let without = |r: &[&[f32]; NP]| -> [Buf; NP] {
            std::array::from_fn(|o| {
                let mut b = Buf::for_overwrite(spot.hands[o].len());
                for (j, h) in spot.hands[o].iter().enumerate() {
                    b[j] = if h.mask & cm != 0 { 0.0 } else { r[o][j] };
                }
                b
            })
        };
        let bufs: Vec<[Buf; NP]> = reach.iter().map(without).collect();
        let rows: Vec<[&[f32]; NP]> = bufs.iter().map(|b| [&b[0][..], &b[1], &b[2]]).collect();
        let mut co = Buf::zeroed(len);
        let child = spot.tree.children[node.children_start as usize + c as usize];
        below(self, child, &rows, dealt.push(c), &mut co);
        co
    }

    /// Adds to `out` what a card brings, read off `co`, the values of the
    /// card that stands for it.
    pub(super) fn add_card(&self, p: usize, next: &NextCard, co: &[f32], out: &mut [f32]) {
        let spot = &*self.spot;
        let cm = 1u64 << next.card;
        if next.card == next.stands {
            for (i, h) in spot.hands[p].iter().enumerate() {
                if h.mask & cm == 0 {
                    out[i] += co[i];
                }
            }
        } else {
            let tbl = &spot.hand_perm[p][next.swap];
            for (i, h) in spot.hands[p].iter().enumerate() {
                if h.mask & cm == 0 {
                    out[i] += co[tbl[i] as usize];
                }
            }
        }
    }

    /// Chance node shared by all traversals: zero hands holding the dealt
    /// card, recurse once per suit orbit, synthesize the rest by permuting
    /// hand indices, then divide by the number of possible cards. `out` may
    /// hold several rows of values, and stays as it is once `exit` was taken.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn chance_node(
        &self,
        node: &MwNode,
        p: usize,
        reach: Reaches,
        dealt: Dealt,
        exit: &Exit<'_>,
        out: &mut [f32],
        below: Below,
    ) {
        let cards = self.next_cards(node, dealt);
        let reps: Vec<u8> = cards
            .iter()
            .filter(|n| n.card == n.stands)
            .map(|n| n.card)
            .collect();
        let len = out.len();
        let run = |c: u8| (c, self.card_values(node, p, reach, dealt, c, len, below));
        let results: Vec<Option<(u8, Buf)>> = reps
            .par_iter()
            .map(|&c| (!exit.now()).then(|| run(c)))
            .collect();
        if exit.left() {
            return;
        }
        let mut by_card: [Option<&[f32]>; 52] = [None; 52];
        for (c, v) in results.iter().flatten() {
            by_card[*c as usize] = Some(&v[..]);
        }
        let nh = self.spot.hands[p].len();
        for next in &cards {
            let co = by_card[next.stands as usize].expect("orbit representative traversed");
            for (co, out) in co.chunks_exact(nh).zip(out.chunks_exact_mut(nh)) {
                self.add_card(p, next, co, out);
            }
        }
        let inv = 1.0 / possible_cards(node);
        for x in out.iter_mut() {
            *x *= inv;
        }
    }

    /// Normalized cumulative strategy from the strategy arena, IGNORING any
    /// lock on the node. Internal helper taking a verified node index from
    /// this solver's tree so external offsets cannot reach unsafe reads.
    pub(super) fn solved_strategy_into(&self, node_idx: u32, sigma: &mut [f32]) {
        let node = self.node(node_idx);
        assert_eq!(
            node.kind, KIND_ACTION,
            "solved_strategy_into on non-action node"
        );
        let p = node.player as usize;
        let nh = self.spot.hands[p].len();
        let na = node.num_children as usize;
        assert_eq!(sigma.len(), na * nh, "sigma length mismatch");
        unsafe { self.strat[p].read_f32(node_idx, node.data_offset, na * nh, sigma) };
        for i in 0..nh {
            let s: f32 = (0..na).map(|a| sigma[a * nh + i].max(0.0)).sum();
            if s > 0.0 {
                for a in 0..na {
                    sigma[a * nh + i] = sigma[a * nh + i].max(0.0) / s;
                }
            } else {
                let u = 1.0 / na as f32;
                for a in 0..na {
                    sigma[a * nh + i] = u;
                }
            }
        }
    }

    /// Normalized cumulative strategy (or the lock) for an action node.
    pub fn average_strategy_into(&self, node_idx: u32, _node: &MwNode, sigma: &mut [f32]) {
        if let Some(lock) = self.locks.get(&node_idx) {
            sigma.copy_from_slice(lock);
            return;
        }
        self.solved_strategy_into(node_idx, sigma);
    }

    pub fn average_strategy(&self, node_idx: u32) -> Vec<f32> {
        let node = self.node(node_idx);
        let n = node.num_children as usize * self.spot.hands[node.player as usize].len();
        let mut v = vec![0f32; n];
        self.average_strategy_into(node_idx, node, &mut v);
        v
    }

    /// Read-only traversal: player `p` plays as `mode` says, the others play
    /// their average strategies. `out` holds a row of values per
    /// `EvalMode::rows` and must be zeroed; once `exit` was taken they are not
    /// whole.
    #[allow(clippy::too_many_arguments)]
    fn eval_into<R: Precision>(
        &self,
        node_idx: u32,
        p: usize,
        reach: [&[f32]; NP],
        dealt: Dealt,
        mode: EvalMode,
        exit: &Exit<'_>,
        out: &mut [f32],
    ) {
        if opponents_dead(p, &reach) {
            return;
        }
        let node = self.node(node_idx);
        let spot = &*self.spot;
        let nh = spot.hands[p].len();
        let over = self.is_out(node, p);
        if over || matches!(node.kind, KIND_TERM_FOLD | KIND_TERM_SHOWDOWN) {
            let (first, rest) = out.split_at_mut(nh);
            if over {
                folded_cfv::<R>(spot, node, p, reach, first);
            } else {
                terminal_cfv::<R>(spot, node, dealt.as_slice(), p, reach, first, None);
            }
            rest.chunks_exact_mut(nh)
                .for_each(|row| row.copy_from_slice(first));
            return;
        }
        match node.kind {
            KIND_CHANCE => {
                if mode == EvalMode::Average
                    && !self.locks_moved
                    && spot.board.len() + dealt.len as usize == 4
                {
                    if let Some(cached) = self.river_cfvs.as_deref().and_then(|c| c.get(node_idx)) {
                        out.copy_from_slice(&cached[p]);
                        return;
                    }
                }
                self.chance_node(node, p, &[reach], dealt, exit, out, &|s, c, r, d, o| {
                    s.eval_into::<R>(c, p, r[0], d, mode, exit, o)
                })
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                let actor = node.player as usize;
                let nh_a = spot.hands[actor].len();
                let mut sigma = Buf::for_overwrite(na * nh_a);
                self.average_strategy_into(node_idx, node, &mut sigma);
                let mut vals = Buf::for_overwrite(out.len());
                if actor == p {
                    let free = !self.locks.contains_key(&node_idx);
                    for a in 0..na {
                        vals.fill(0.0);
                        self.eval_into::<R>(
                            spot.tree.child(node, a),
                            p,
                            reach,
                            dealt,
                            mode,
                            exit,
                            &mut vals,
                        );
                        if exit.left() {
                            return;
                        }
                        let sig = &sigma[a * nh..(a + 1) * nh];
                        let rows = out.chunks_exact_mut(nh).zip(vals.chunks_exact(nh));
                        for (k, (out, vals)) in rows.enumerate() {
                            if free && mode != EvalMode::Average && k == 0 {
                                if a == 0 {
                                    out.copy_from_slice(vals);
                                } else {
                                    for i in 0..nh {
                                        out[i] = out[i].max(vals[i]);
                                    }
                                }
                            } else {
                                for i in 0..nh {
                                    out[i] += sig[i] * vals[i];
                                }
                            }
                        }
                    }
                } else {
                    let mut rbuf = Buf::for_overwrite(nh_a);
                    for a in 0..na {
                        let sig = &sigma[a * nh_a..(a + 1) * nh_a];
                        for j in 0..nh_a {
                            rbuf[j] = reach[actor][j] * sig[j];
                        }
                        let mut r = reach;
                        r[actor] = &rbuf;
                        vals.fill(0.0);
                        let child = spot.tree.child(node, a);
                        self.eval_into::<R>(child, p, r, dealt, mode, exit, &mut vals);
                        if exit.left() {
                            return;
                        }
                        for (o, v) in out.iter_mut().zip(&*vals) {
                            *o += v;
                        }
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    /// Per-hand counterfactual values for `p` from `node_idx` given reaches.
    pub fn node_values(
        &self,
        node_idx: u32,
        p: usize,
        reach: [&[f32]; NP],
        dealt: Dealt,
        best_response: bool,
    ) -> Vec<f32> {
        let mut out = vec![0f32; self.spot.hands[p].len()];
        let mode = if best_response {
            EvalMode::BestResponse
        } else {
            EvalMode::Average
        };
        let exit = Exit::when(&|| false);
        self.eval_into::<f64>(node_idx, p, reach, dealt, mode, &exit, &mut out);
        out
    }

    /// `node_values` of `p`'s best response and of its average strategy, in one
    /// walk.
    pub(super) fn best_and_solved_values(
        &self,
        node_idx: u32,
        p: usize,
        reach: [&[f32]; NP],
        dealt: Dealt,
    ) -> [Vec<f32>; 2] {
        let nh = self.spot.hands[p].len();
        let mut best = vec![0f32; EvalMode::Both.rows() * nh];
        let exit = Exit::when(&|| false);
        self.eval_into::<f64>(node_idx, p, reach, dealt, EvalMode::Both, &exit, &mut best);
        let solved = best.split_off(nh);
        [best, solved]
    }

    /// Root EVs and best-response gaps for all three players, in chips.
    pub fn exploitability(&self) -> ([f64; NP], [f64; NP]) {
        self.exploitability_until(&|| false).unwrap()
    }

    fn exploitability_until(
        &self,
        quit: &(dyn Fn() -> bool + Sync),
    ) -> Option<([f64; NP], [f64; NP])> {
        let exit = Exit::when(quit);
        let w = &self.spot.weights;
        let reach = [&w[0][..], &w[1][..], &w[2][..]];
        let denom = self.spot.root_triple_mass();
        let mut evs = [0f64; NP];
        let mut gaps = [0f64; NP];
        for p in 0..NP {
            let dot = |v: &[f32]| {
                w[p].iter()
                    .zip(v)
                    .map(|(&a, &b)| a as f64 * b as f64)
                    .sum::<f64>()
                    / denom
            };
            let nh = w[p].len();
            let mut vals = vec![0f32; EvalMode::Both.rows() * nh];
            let (dealt, mode) = (Dealt::default(), EvalMode::Both);
            self.eval_into::<f32>(0, p, reach, dealt, mode, &exit, &mut vals);
            if exit.left() {
                return None;
            }
            let (br, ev) = (dot(&vals[..nh]), dot(&vals[nh..]));
            evs[p] = ev;
            gaps[p] = (br - ev).max(0.0);
        }
        Some((evs, gaps))
    }

    pub fn progress(&self, elapsed: f64) -> MwProgress {
        self.progress_until(elapsed, &|| false).unwrap()
    }

    /// `progress`, or None when `quit` said so before it was done.
    pub fn progress_until(
        &self,
        elapsed: f64,
        quit: &(dyn Fn() -> bool + Sync),
    ) -> Option<MwProgress> {
        let (evs, gaps) = self.exploitability_until(quit)?;
        let mean = gaps.iter().sum::<f64>() / NP as f64;
        Some(MwProgress {
            iteration: self.iteration,
            gaps,
            evs,
            exploit_chips: mean,
            exploit_pct_pot: mean / self.spot.tree.config.starting_pot * 100.0,
            elapsed_secs: elapsed,
        })
    }

    pub fn run(
        &mut self,
        opts: &RunOptions,
        stop: &AtomicBool,
        mut on_progress: impl FnMut(&MwProgress),
    ) -> Option<MwProgress> {
        let start = std::time::Instant::now();
        let mut last = None;
        while self.iteration < opts.max_iterations && !stop.load(Ordering::Relaxed) {
            self.iterate();
            if self.iteration.is_multiple_of(opts.check_every.max(1))
                || self.iteration >= opts.max_iterations
            {
                let pr = self.progress(start.elapsed().as_secs_f64());
                on_progress(&pr);
                let done = pr.exploit_pct_pot <= opts.target_exploit_pct;
                last = Some(pr);
                if done {
                    break;
                }
            }
        }
        last
    }

    /// Copy representative branches onto their suit-isomorphic siblings so
    /// every node holds its own data (needed before queries and saves).
    pub fn ensure_symmetric(&mut self) {
        if !self.sym_dirty || !self.use_isomorphism || self.spot.suit_perms.len() <= 1 {
            self.sym_dirty = false;
            return;
        }
        self.symmetrize(0, Dealt::default());
        self.sym_dirty = false;
    }

    pub fn mark_sym_dirty(&mut self) {
        self.sym_dirty = true;
    }

    /// Multiply the sums behind every average strategy by `k` (> 0): the
    /// averages stay as they are, later rounds outweigh them sooner.
    pub fn scale_averages(&mut self, k: f32) {
        for store in &mut self.strat {
            store.scale_by(k);
        }
    }

    /// Whether a lock was set, changed or removed since the last solve step.
    pub fn locks_moved(&self) -> bool {
        self.locks_moved
    }

    /// The change of the locks needs no restart: the solve goes on as it is.
    pub fn accept_locks(&mut self) {
        self.locks_moved = false;
    }

    /// Mark locks as pending a restart.
    pub fn mark_locks_moved(&mut self) {
        self.locks_moved = true;
    }

    /// Go on after locks changed: the regrets stay, the averages are scaled so
    /// that the old answer counts as `WARM_CLOCK` rounds, and the discount clock
    /// goes back to there (as heads-up `Solver::restart_after_locks`).
    /// Leaves `locks_moved` set until the first adapted iteration completes
    /// (`iterate()`), so an interrupted restart never prematurely clears the
    /// stale-solve state. Returns true if the solve restarted.
    pub fn restart_after_locks(&mut self, rounds: u32) -> bool {
        if rounds > crate::warm::WARM_CLOCK && self.algo == Algorithm::Dcfr {
            self.scale_averages(crate::warm::WARM_CLOCK as f32 / rounds as f32);
            self.iteration = crate::warm::WARM_CLOCK;
            self.regrets_ahead = 0;
            self.mark_sym_dirty();
            true
        } else {
            false
        }
    }

    /// Replace solve arenas and counters from a freshly downloaded GPU solver
    /// of the SAME spot. Preserves session `lock_labels` and `lock_history`
    /// when both hold the same active lock set; if the GPU solved a different
    /// lock set, adopts the GPU's locks and clears stale edit history so
    /// arenas and lock rules stay coherent.
    pub fn adopt_from_gpu(&mut self, fresh: MwSolver) -> Result<(), String> {
        if !Arc::ptr_eq(&self.spot, &fresh.spot) {
            return Err("cannot adopt GPU solve from a different spot".into());
        }
        self.storage = fresh.storage;
        self.regrets = fresh.regrets;
        self.strat = fresh.strat;
        self.preds = fresh.preds;
        self.iteration = fresh.iteration;
        self.regrets_ahead = fresh.regrets_ahead;
        self.algo = fresh.algo;
        self.locks_moved = fresh.locks_moved;
        self.adopt_locks(
            &fresh.locks,
            &fresh.lock_labels,
            &fresh.models,
            fresh.use_isomorphism,
        );
        if fresh.sym_dirty || !self.locks.is_empty() {
            self.sym_dirty = true;
        }
        Ok(())
    }

    /// Take over the locks and the symmetry mode the card solved with. Labels,
    /// player models and edit history stay where they still fit.
    pub(super) fn adopt_locks(
        &mut self,
        locks: &std::collections::HashMap<u32, Vec<f32>>,
        labels: &std::collections::HashMap<u32, String>,
        models: &Models,
        use_isomorphism: bool,
    ) {
        if self.locks != *locks {
            self.locks = locks.clone();
            self.lock_labels = labels.clone();
            self.models = models.clone();
            self.lock_history.clear();
        } else if self.use_isomorphism != use_isomorphism {
            // Undo/redo entries store canonical node indices for the previous
            // symmetry mode and cannot safely replay under a different mode.
            self.lock_history.clear();
        }
        self.use_isomorphism = use_isomorphism;
    }

    /// Goes on from here with its numbers kept in `storage`, with all it has
    /// learned (16 bits round it). One array after the other: only one is there
    /// twice at a time.
    pub fn keep_in(&mut self, storage: Storage) {
        if storage == self.storage {
            return;
        }
        let spot = self.spot.clone();
        let change = |stores: &mut [Store; NP], signed: bool| {
            for (p, store) in stores.iter_mut().enumerate() {
                let new = new_store(&spot, storage, p, signed);
                let nodes = spot.tree.nodes.par_iter().enumerate();
                let blocks = nodes
                    .filter(|(_, n)| n.kind == KIND_ACTION && n.player as usize == p)
                    .map(|(i, n)| {
                        let len = n.num_children as usize * spot.hands[p].len();
                        (i as u32, n.data_offset, len)
                    });
                new.take_over(store, blocks);
                *store = new;
            }
        };
        change(&mut self.regrets, true);
        change(&mut self.strat, false);
        if let Some(preds) = &mut self.preds {
            change(preds, true);
        }
        self.storage = storage;
    }

    /// Clear learned arenas back to iteration 0 while preserving session locks
    /// and history (used when an interrupted warm start produces zero rounds).
    pub fn reset_arenas(&mut self) {
        for s in self.regrets.iter_mut().chain(self.strat.iter_mut()) {
            s.clear();
        }
        if let Some(p) = &mut self.preds {
            for s in p.iter_mut() {
                s.clear();
            }
        }
        self.iteration = 0;
        self.regrets_ahead = 0;
        self.sym_dirty = !self.locks.is_empty();
    }

    fn symmetrize(&self, node_idx: u32, dealt: Dealt) {
        let spot = &*self.spot;
        let node = &spot.tree.nodes[node_idx as usize];
        match node.kind {
            KIND_ACTION => {
                for a in 0..node.num_children as usize {
                    self.symmetrize(spot.tree.child(node, a), dealt);
                }
            }
            KIND_CHANCE => {
                let valid = spot.perms_fixing(dealt.as_slice());
                let child = |c: u8| spot.tree.children[node.children_start as usize + c as usize];
                let (mut reps, mut copies) = (Vec::new(), Vec::new());
                for c in 0..52u8 {
                    if child(c) == SENTINEL || dealt.contains(c) {
                        continue;
                    }
                    let (rep, k) = spot.card_rep(c, &valid);
                    if c == rep {
                        reps.push(c);
                    } else {
                        copies.push((c, rep, k));
                    }
                }
                // First finish the representatives' own subtrees, then copy
                // them onto their twins. Branches below different cards share
                // no node and no arena range, so either step runs in parallel.
                reps.par_iter()
                    .for_each(|&c| self.symmetrize(child(c), dealt.push(c)));
                copies
                    .par_iter()
                    .for_each(|&(c, rep, k)| self.copy_branch(child(rep), child(c), k));
            }
            _ => {}
        }
    }

    /// Permutes one node's block in its own storage: permuting hands keeps
    /// the node's scale, so compressed blocks move without re-encoding.
    ///
    /// # Safety
    /// Source and destination are different nodes, and no other thread
    /// touches either (see `ArenaBuf`).
    unsafe fn permute_store(
        store: &Store,
        (src_idx, src_off): (u32, u64),
        (dst_idx, dst_off): (u32, u64),
        n: usize,
        tbl: &[u16],
    ) {
        fn permute<T: Copy>(src: &[T], dst: &mut [T], tbl: &[u16]) {
            let nh = tbl.len();
            for (s, d) in src.chunks_exact(nh).zip(dst.chunks_exact_mut(nh)) {
                for (x, &j) in d.iter_mut().zip(tbl) {
                    *x = s[j as usize];
                }
            }
        }
        match store {
            Store::F32(b) => permute(b.slice(src_off, n), b.slice(dst_off, n), tbl),
            Store::I16 { q, scale } => {
                permute(q.slice(src_off, n), q.slice(dst_off, n), tbl);
                scale.write_at(dst_idx as usize, scale.read_at(src_idx as usize));
            }
            Store::U16 { q, scale } => {
                permute(q.slice(src_off, n), q.slice(dst_off, n), tbl);
                scale.write_at(dst_idx as usize, scale.read_at(src_idx as usize));
            }
        }
    }

    fn copy_branch(&self, src_idx: u32, dst_idx: u32, k: usize) {
        let spot = &*self.spot;
        let src = &spot.tree.nodes[src_idx as usize];
        let dst = &spot.tree.nodes[dst_idx as usize];
        match src.kind {
            KIND_ACTION => {
                let p = src.player as usize;
                let na = src.num_children as usize;
                let tbl = &spot.hand_perm[p][k];
                let nh = tbl.len();
                let n = na * nh;
                let (from, to) = ((src_idx, src.data_offset), (dst_idx, dst.data_offset));
                unsafe {
                    Self::permute_store(&self.regrets[p], from, to, n, tbl);
                    match self.locks.get(&src_idx) {
                        // A locked source holds no sums of its own: write
                        // the lock, so the twin's average reads the same.
                        Some(l) => {
                            let mut ds = Buf::for_overwrite(n);
                            for a in 0..na {
                                for i in 0..nh {
                                    ds[a * nh + i] = l[a * nh + tbl[i] as usize];
                                }
                            }
                            self.strat[p].write_f32(dst_idx, dst.data_offset, n, &ds);
                        }
                        None => Self::permute_store(&self.strat[p], from, to, n, tbl),
                    }
                }
                for a in 0..na {
                    self.copy_branch(spot.tree.child(src, a), spot.tree.child(dst, a), k);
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
                    if sc != SENTINEL {
                        self.copy_branch(sc, dc, k);
                    }
                }
            }
            _ => {}
        }
    }
}

/// How many cards can come at a chance node once three hands are out: 52
/// less the board and six hole cards, 43 for the turn and 42 for the river.
pub(super) fn possible_cards(node: &MwNode) -> f32 {
    (44 - node.street as i32) as f32
}

#[inline]
pub(super) fn opponents_dead(p: usize, reach: &[&[f32]; NP]) -> bool {
    (0..NP).any(|o| o != p && reach[o].iter().all(|&x| x <= 0.0))
}
