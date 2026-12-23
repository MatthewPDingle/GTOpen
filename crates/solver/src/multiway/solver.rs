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
    eval::terminal_cfv,
    game::MwSpot,
    tree::{MwNode, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, NP},
};
use crate::{
    cfr::{regret_match, regret_match_inplace, regret_match_q, Algorithm, Discounts, RunOptions},
    scratch::Buf,
    store::{Storage, Store},
    tree::SENTINEL,
};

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum EvalMode {
    BestResponse,
    Average,
}

pub struct MwSolver {
    pub spot: Arc<MwSpot>,
    pub storage: Storage,
    pub regrets: [Store; NP],
    pub strat: [Store; NP],
    pub preds: Option<Box<[Store; NP]>>,
    pub iteration: u32,
    pub algo: Algorithm,
    pub use_isomorphism: bool,
    /// Fixed strategies by node (na*nh, action-major).
    pub locks: std::collections::HashMap<u32, Vec<f32>>,
    sym_dirty: bool,
}

impl MwSolver {
    pub fn new(spot: Arc<MwSpot>, storage: Storage) -> MwSolver {
        let nn = spot.tree.nodes.len();
        let ds = spot.tree.data_size;
        let signed = |len: u64| match storage {
            Storage::F32 => Store::f32(len),
            Storage::Compressed => Store::i16(len, nn),
        };
        let unsigned = |len: u64| match storage {
            Storage::F32 => Store::f32(len),
            Storage::Compressed => Store::u16(len, nn),
        };
        MwSolver {
            regrets: std::array::from_fn(|p| signed(ds[p])),
            strat: std::array::from_fn(|p| unsigned(ds[p])),
            preds: None,
            spot,
            storage,
            iteration: 0,
            algo: Algorithm::Dcfr,
            use_isomorphism: true,
            locks: Default::default(),
            sym_dirty: false,
        }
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
        let nn = self.spot.tree.nodes.len();
        let ds = self.spot.tree.data_size;
        let mk = |len: u64| match self.storage {
            Storage::F32 => Store::f32(len),
            Storage::Compressed => Store::i16(len, nn),
        };
        self.preds = Some(Box::new(std::array::from_fn(|p| mk(ds[p]))));
    }

    #[inline]
    fn node(&self, idx: u32) -> &MwNode {
        &self.spot.tree.nodes[idx as usize]
    }

    pub fn iterate(&mut self) {
        if self.algo == Algorithm::PcfrPlus {
            self.ensure_preds();
        }
        self.sym_dirty = true;
        self.iteration += 1;
        let disc = Discounts::for_solve(self.algo, self.spot.board.len(), self.iteration);
        for p in 0..NP {
            let mut out = Buf::zeroed(self.spot.hands[p].len());
            let w = &self.spot.weights;
            self.cfr(
                0,
                p,
                [&w[0], &w[1], &w[2]],
                Dealt::default(),
                &disc,
                &mut out,
            );
        }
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

    /// Vector CFR traversal for traverser `p`; `out` must be zeroed.
    #[allow(clippy::too_many_arguments)]
    fn cfr(
        &self,
        node_idx: u32,
        p: usize,
        reach: [&[f32]; NP],
        dealt: Dealt,
        disc: &Discounts,
        out: &mut [f32],
    ) {
        let node = self.node(node_idx);
        let spot = &*self.spot;
        match node.kind {
            KIND_TERM_FOLD | KIND_TERM_SHOWDOWN => {
                if opponents_dead(p, &reach) {
                    return;
                }
                terminal_cfv(spot, node, dealt.as_slice(), p, reach, out);
            }
            KIND_CHANCE => {
                self.chance_node(node, p, reach, dealt, out, &|s, c, r, d, o| {
                    s.cfr(c, p, r, d, disc, o)
                });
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
                    for a in 0..na {
                        let sig = &sigma[a * nh..(a + 1) * nh];
                        for i in 0..nh {
                            rbuf[i] = reach[p][i] * sig[i];
                        }
                        let mut r = reach;
                        r[p] = &rbuf;
                        self.cfr(
                            spot.tree.child(node, a),
                            p,
                            r,
                            dealt,
                            disc,
                            &mut vals[a * nh..(a + 1) * nh],
                        );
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
                        self.cfr(spot.tree.child(node, a), p, r, dealt, disc, &mut child_out);
                        for i in 0..nh {
                            out[i] += child_out[i];
                        }
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    /// Chance node shared by all traversals: zero hands holding the dealt
    /// card, recurse once per suit orbit, synthesize the rest by permuting
    /// hand indices, then divide by the number of possible cards.
    #[allow(clippy::type_complexity)]
    fn chance_node(
        &self,
        node: &MwNode,
        p: usize,
        reach: [&[f32]; NP],
        dealt: Dealt,
        out: &mut [f32],
        recurse: &(dyn Fn(&Self, u32, [&[f32]; NP], Dealt, &mut [f32]) + Sync),
    ) {
        let spot = &*self.spot;
        let nh = spot.hands[p].len();
        // 52 - board - 6 hole cards: turn 43, river 42.
        let divisor = (44 - node.street as i32) as f32;
        let cards: Vec<u8> = (0..52u8)
            .filter(|&c| {
                spot.tree.children[node.children_start as usize + c as usize] != SENTINEL
                    && !dealt.contains(c)
            })
            .collect();
        let mut rep_of = [255u8; 52];
        let mut perm_of = [0usize; 52];
        if self.use_isomorphism && spot.suit_perms.len() > 1 {
            let valid = spot.perms_fixing(dealt.as_slice());
            for &c in &cards {
                (rep_of[c as usize], perm_of[c as usize]) = spot.card_rep(c, &valid);
            }
        } else {
            for &c in &cards {
                rep_of[c as usize] = c;
            }
        }
        let reps: Vec<u8> = cards
            .iter()
            .copied()
            .filter(|&c| rep_of[c as usize] == c)
            .collect();
        let run = |c: u8| -> (u8, Buf) {
            let child = spot.tree.children[node.children_start as usize + c as usize];
            let cm = 1u64 << c;
            let bufs: [Buf; NP] = std::array::from_fn(|o| {
                let mut b = Buf::for_overwrite(spot.hands[o].len());
                for (j, h) in spot.hands[o].iter().enumerate() {
                    b[j] = if h.mask & cm != 0 { 0.0 } else { reach[o][j] };
                }
                b
            });
            let mut co = Buf::zeroed(nh);
            recurse(
                self,
                child,
                [&bufs[0], &bufs[1], &bufs[2]],
                dealt.push(c),
                &mut co,
            );
            (c, co)
        };
        let results: Vec<(u8, Buf)> = reps.par_iter().map(|&c| run(c)).collect();
        let mut by_card: [Option<&[f32]>; 52] = [None; 52];
        for (c, v) in &results {
            by_card[*c as usize] = Some(&v[..]);
        }
        for &c in &cards {
            let rep = rep_of[c as usize];
            let co = by_card[rep as usize].expect("orbit representative traversed");
            let cm = 1u64 << c;
            if c == rep {
                for (i, h) in spot.hands[p].iter().enumerate() {
                    if h.mask & cm == 0 {
                        out[i] += co[i];
                    }
                }
            } else {
                let tbl = &spot.hand_perm[p][perm_of[c as usize]];
                for (i, h) in spot.hands[p].iter().enumerate() {
                    if h.mask & cm == 0 {
                        out[i] += co[tbl[i] as usize];
                    }
                }
            }
        }
        let inv = 1.0 / divisor;
        for x in out.iter_mut() {
            *x *= inv;
        }
    }

    /// Normalized cumulative strategy (or the lock) for an action node.
    pub fn average_strategy_into(&self, node_idx: u32, node: &MwNode, sigma: &mut [f32]) {
        if let Some(lock) = self.locks.get(&node_idx) {
            sigma.copy_from_slice(lock);
            return;
        }
        let p = node.player as usize;
        let nh = self.spot.hands[p].len();
        let na = node.num_children as usize;
        unsafe { self.strat[p].read_f32(node_idx, node.data_offset, na * nh, sigma) };
        for i in 0..nh {
            let s: f32 = (0..na).map(|a| sigma[a * nh + i]).sum();
            if s > 0.0 {
                for a in 0..na {
                    sigma[a * nh + i] /= s;
                }
            } else {
                let u = 1.0 / na as f32;
                for a in 0..na {
                    sigma[a * nh + i] = u;
                }
            }
        }
    }

    pub fn average_strategy(&self, node_idx: u32) -> Vec<f32> {
        let node = self.node(node_idx);
        let n = node.num_children as usize * self.spot.hands[node.player as usize].len();
        let mut v = vec![0f32; n];
        self.average_strategy_into(node_idx, node, &mut v);
        v
    }

    /// Read-only traversal: player `p` plays a best response (or the
    /// average strategy); the others play their average strategies.
    fn eval_into(
        &self,
        node_idx: u32,
        p: usize,
        reach: [&[f32]; NP],
        dealt: Dealt,
        mode: EvalMode,
        out: &mut [f32],
    ) {
        if opponents_dead(p, &reach) {
            return;
        }
        let node = self.node(node_idx);
        let spot = &*self.spot;
        match node.kind {
            KIND_TERM_FOLD | KIND_TERM_SHOWDOWN => {
                terminal_cfv(spot, node, dealt.as_slice(), p, reach, out)
            }
            KIND_CHANCE => self.chance_node(node, p, reach, dealt, out, &|s, c, r, d, o| {
                s.eval_into(c, p, r, d, mode, o)
            }),
            KIND_ACTION => {
                let na = node.num_children as usize;
                let actor = node.player as usize;
                let nh_a = spot.hands[actor].len();
                let nh = spot.hands[p].len();
                let mut sigma = Buf::for_overwrite(na * nh_a);
                self.average_strategy_into(node_idx, node, &mut sigma);
                let mut vals = Buf::for_overwrite(nh);
                if actor == p {
                    let free =
                        mode == EvalMode::BestResponse && !self.locks.contains_key(&node_idx);
                    for a in 0..na {
                        vals.fill(0.0);
                        self.eval_into(spot.tree.child(node, a), p, reach, dealt, mode, &mut vals);
                        if free {
                            if a == 0 {
                                out.copy_from_slice(&vals);
                            } else {
                                for i in 0..nh {
                                    out[i] = out[i].max(vals[i]);
                                }
                            }
                        } else {
                            let sig = &sigma[a * nh..(a + 1) * nh];
                            for i in 0..nh {
                                out[i] += sig[i] * vals[i];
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
                        self.eval_into(spot.tree.child(node, a), p, r, dealt, mode, &mut vals);
                        for i in 0..nh {
                            out[i] += vals[i];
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
        self.eval_into(node_idx, p, reach, dealt, mode, &mut out);
        out
    }

    /// Root EVs and best-response gaps for all three players, in chips.
    pub fn exploitability(&self) -> ([f64; NP], [f64; NP]) {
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
            let br = dot(&self.node_values(0, p, reach, Dealt::default(), true));
            let ev = dot(&self.node_values(0, p, reach, Dealt::default(), false));
            evs[p] = ev;
            gaps[p] = (br - ev).max(0.0);
        }
        (evs, gaps)
    }

    pub fn progress(&self, elapsed: f64) -> MwProgress {
        let (evs, gaps) = self.exploitability();
        let mean = gaps.iter().sum::<f64>() / NP as f64;
        MwProgress {
            iteration: self.iteration,
            gaps,
            evs,
            exploit_chips: mean,
            exploit_pct_pot: mean / self.spot.tree.config.starting_pot * 100.0,
            elapsed_secs: elapsed,
        }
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

    /// Expand clustered representative river and/or turn subtrees onto their
    /// folded non-representative sibling subtrees by aligning hands across
    /// boards using 3-player equity (+ hand category on rivers).
    #[cfg(feature = "gpu")]
    pub(crate) fn expand_clusters_equity_remapped(
        &self,
        river_copies: &[(u32, u32, Dealt, Dealt)],
        turn_copies: &[(u32, u32, Dealt, Dealt)],
        copy_regrets: bool,
        copy_strat: bool,
        copy_preds: bool,
    ) {
        if river_copies.is_empty() && turn_copies.is_empty() {
            return;
        }
        #[derive(Clone, Copy)]
        enum HandRemap {
            Blocked,
            Direct(u16),
            Window { pos: u16, lo: u16, hi: u16 },
            Neighbors2D { pos: u16, hands: [u16; 4], len: u8 },
        }

        let spot = &*self.spot;
        let board_key = |d: Dealt| -> (u8, [u8; 2]) {
            if d.len == 2 && d.cards[0] > d.cards[1] {
                (2, [d.cards[1], d.cards[0]])
            } else {
                (d.len, d.cards)
            }
        };

        let build_river_pair_map =
            |src_dealt: Dealt,
             dst_dealt: Dealt,
             board_eq: &std::collections::HashMap<(u8, [u8; 2]), [Vec<f32>; NP]>|
             -> [Vec<HandRemap>; NP] {
                let src_eval = spot.river.get(src_dealt.as_slice());
                let dst_eval = spot.river.get(dst_dealt.as_slice());
                let src_eqs = &board_eq[&board_key(src_dealt)];
                let dst_eqs = &board_eq[&board_key(dst_dealt)];
                let same_board = board_key(src_dealt) == board_key(dst_dealt);
                let mut maps: [Vec<HandRemap>; NP] = Default::default();
                for p in 0..NP {
                    let nh = spot.hands[p].len();
                    let src_s = &src_eval.sorted[p];
                    let dst_s = &dst_eval.sorted[p];
                    if same_board {
                        let mut map = vec![HandRemap::Blocked; nh];
                        for &(_, h_u16) in dst_s {
                            map[h_u16 as usize] = HandRemap::Direct(h_u16);
                        }
                        maps[p] = map;
                        continue;
                    }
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

                    let closest_in = |lo: usize, hi: usize, target: f32| -> usize {
                        let slice = &src_eq[lo..hi];
                        let rel = slice.partition_point(|&e| e < target);
                        if rel == 0 {
                            lo
                        } else if rel >= slice.len() {
                            hi - 1
                        } else if (target - slice[rel - 1]) <= (slice[rel] - target) {
                            lo + rel - 1
                        } else {
                            lo + rel
                        }
                    };

                    let mut map = vec![HandRemap::Blocked; nh];
                    if !src_s.is_empty() {
                        for (dpos, &(dst_stren, h_u16)) in dst_s.iter().enumerate() {
                            let i = h_u16 as usize;
                            let eq_d = dst_eq[dpos];
                            let cat_d = dst_stren >> 20;
                            let sp_same = src_pos_of[i];
                            if sp_same != usize::MAX
                                && src_cat[sp_same] == cat_d
                                && (src_eq[sp_same] - eq_d).abs() <= 0.03
                            {
                                map[i] = HandRemap::Direct(i as u16);
                                continue;
                            }
                            let g_pos = closest_in(0, src_s.len(), eq_d);
                            let (clo, chi) = cat_range[(cat_d as usize).min(8)];
                            let pos = if clo != usize::MAX {
                                let c_pos = closest_in(clo, chi, eq_d);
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

        let remap_node_store = |store: &Store,
                                s_idx: u32,
                                d_idx: u32,
                                src_off: u64,
                                dst_off: u64,
                                na: usize,
                                nh: usize,
                                src_hands: &[u16],
                                map: &[HandRemap],
                                is_strat: bool,
                                src_buf: &mut Vec<f32>,
                                dst_buf: &mut Vec<f32>| {
            let n = na * nh;
            src_buf.resize(n, 0.0);
            dst_buf.clear();
            dst_buf.resize(n, 0.0);
            unsafe {
                store.read_f32(s_idx, src_off, n, src_buf);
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
                        if is_strat && tot <= 0.0 && !src_hands.is_empty() {
                            let p0 = pos as usize;
                            let max_d = 24usize;
                            for d in 1..=max_d {
                                let mut found = false;
                                for cand in [
                                    p0.checked_sub(d),
                                    (p0 + d < src_hands.len()).then_some(p0 + d),
                                ]
                                .into_iter()
                                .flatten()
                                {
                                    let ju = src_hands[cand] as usize;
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
                                let ju = src_hands[m] as usize;
                                acc += src_buf[a * nh + ju];
                            }
                            let v = acc * inv;
                            dst_buf[a * nh + i] = v;
                            tot += v;
                        }
                        if is_strat && tot <= 0.0 && !src_hands.is_empty() {
                            let p0 = pos as usize;
                            let max_d = 24usize;
                            for d in 1..=max_d {
                                let mut found = false;
                                for cand in [
                                    p0.checked_sub(d),
                                    (p0 + d < src_hands.len()).then_some(p0 + d),
                                ]
                                .into_iter()
                                .flatten()
                                {
                                    let ju = src_hands[cand] as usize;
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
                store.write_f32(d_idx, dst_off, n, dst_buf);
            }
        };

        let valid_flop_cards: Vec<u8> = if !turn_copies.is_empty() {
            (0..52u8)
                .filter(|&c| (spot.board_mask & (1u64 << c)) == 0)
                .collect()
        } else {
            Vec::new()
        };
        let mut unique_boards: Vec<Dealt> = Vec::new();
        {
            let mut seen = std::collections::HashSet::new();
            for &(_, _, sd, dd) in river_copies {
                if seen.insert(board_key(sd)) {
                    unique_boards.push(sd);
                }
                if seen.insert(board_key(dd)) {
                    unique_boards.push(dd);
                }
            }
            if !turn_copies.is_empty() {
                for i in 0..valid_flop_cards.len() {
                    for j in (i + 1)..valid_flop_cards.len() {
                        let d = Dealt {
                            cards: [valid_flop_cards[i], valid_flop_cards[j]],
                            len: 2,
                        };
                        if seen.insert(board_key(d)) {
                            unique_boards.push(d);
                        }
                    }
                }
            }
        }
        let board_eq_and_hands: std::collections::HashMap<
            (u8, [u8; 2]),
            ([Vec<f32>; NP], [Vec<u16>; NP]),
        > = unique_boards
            .par_iter()
            .map(|&d| {
                let eval = spot.river.get(d.as_slice());
                let eqs = std::array::from_fn(|p| river_equity_3p(eval, &spot.weights, p));
                let hands =
                    std::array::from_fn(|p| eval.sorted[p].iter().map(|&(_, h)| h).collect());
                (board_key(d), (eqs, hands))
            })
            .collect();
        let board_eq: std::collections::HashMap<(u8, [u8; 2]), [Vec<f32>; NP]> = board_eq_and_hands
            .iter()
            .map(|(&k, (eqs, _))| (k, eqs.clone()))
            .collect();

        // Step A: expand river_copies onto folded river subtrees inside medoid turns.
        if !river_copies.is_empty() {
            let mut unique_pairs: Vec<(Dealt, Dealt)> = Vec::new();
            {
                let mut seen = std::collections::HashSet::new();
                for &(_, _, sd, dd) in river_copies {
                    if seen.insert((board_key(sd), board_key(dd))) {
                        unique_pairs.push((sd, dd));
                    }
                }
            }
            let pair_maps: std::collections::HashMap<
                ((u8, [u8; 2]), (u8, [u8; 2])),
                [Vec<HandRemap>; NP],
            > = unique_pairs
                .par_iter()
                .map(|&(sd, dd)| {
                    (
                        (board_key(sd), board_key(dd)),
                        build_river_pair_map(sd, dd, &board_eq),
                    )
                })
                .collect();

            river_copies
                .par_iter()
                .for_each(|&(src_child, dst_child, src_dealt, dst_dealt)| {
                    let src_hands = &board_eq_and_hands[&board_key(src_dealt)].1;
                    let maps = &pair_maps[&(board_key(src_dealt), board_key(dst_dealt))];
                    let mut src_buf: Vec<f32> = Vec::new();
                    let mut dst_buf: Vec<f32> = Vec::new();
                    let mut stack: Vec<(u32, u32)> = vec![(src_child, dst_child)];
                    while let Some((s_idx, d_idx)) = stack.pop() {
                        let src = &spot.tree.nodes[s_idx as usize];
                        let dst = &spot.tree.nodes[d_idx as usize];
                        debug_assert_eq!(src.kind, dst.kind);
                        if src.kind != KIND_ACTION {
                            continue;
                        }
                        let p = src.player as usize;
                        let nh = spot.hands[p].len();
                        let na = src.num_children as usize;
                        if copy_regrets {
                            remap_node_store(
                                &self.regrets[p],
                                s_idx,
                                d_idx,
                                src.data_offset,
                                dst.data_offset,
                                na,
                                nh,
                                &src_hands[p],
                                &maps[p],
                                false,
                                &mut src_buf,
                                &mut dst_buf,
                            );
                        }
                        if copy_strat {
                            remap_node_store(
                                &self.strat[p],
                                s_idx,
                                d_idx,
                                src.data_offset,
                                dst.data_offset,
                                na,
                                nh,
                                &src_hands[p],
                                &maps[p],
                                true,
                                &mut src_buf,
                                &mut dst_buf,
                            );
                        }
                        if copy_preds {
                            if let Some(preds) = self.preds.as_deref() {
                                remap_node_store(
                                    &preds[p],
                                    s_idx,
                                    d_idx,
                                    src.data_offset,
                                    dst.data_offset,
                                    na,
                                    nh,
                                    &src_hands[p],
                                    &maps[p],
                                    false,
                                    &mut src_buf,
                                    &mut dst_buf,
                                );
                            }
                        }
                        for a in 0..na {
                            stack.push((spot.tree.child(src, a), spot.tree.child(dst, a)));
                        }
                    }
                });
        }

        // Step B: expand turn_copies onto folded turn subtrees (and their 48 river children).
        if turn_copies.is_empty() {
            return;
        }
        const BINS: usize = 32;
        let board_cdf: std::collections::HashMap<(u8, [u8; 2]), [[f32; BINS]; NP]> = unique_boards
            .par_iter()
            .map(|&d| {
                let eval = spot.river.get(d.as_slice());
                let eqs = &board_eq[&board_key(d)];
                let mut cdfs = [[0.0f32; BINS]; NP];
                for p in 0..NP {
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

        let mut unique_turn_pairs: Vec<(u8, u8)> = Vec::new();
        {
            let mut seen = std::collections::HashSet::new();
            for &(_, _, sd, dd) in turn_copies {
                let st = sd.cards[0];
                let dt = dd.cards[0];
                if seen.insert((st, dt)) {
                    unique_turn_pairs.push((st, dt));
                }
            }
        }

        type MwTurnInfo = ([Vec<f32>; NP], [Vec<f32>; NP], [Vec<(f32, f32, u16)>; NP]);
        let turn_info: std::collections::HashMap<u8, MwTurnInfo> = valid_flop_cards
            .par_iter()
            .map(|&t| {
                let t_bit = 1u64 << t;
                let mut eq_sum: [Vec<f32>; NP] =
                    std::array::from_fn(|p| vec![0.0f32; spot.hands[p].len()]);
                let mut eq_sq_sum: [Vec<f32>; NP] =
                    std::array::from_fn(|p| vec![0.0f32; spot.hands[p].len()]);
                let mut eq_cnt: [Vec<u16>; NP] =
                    std::array::from_fn(|p| vec![0u16; spot.hands[p].len()]);
                for &r in &valid_flop_cards {
                    if r == t {
                        continue;
                    }
                    let d = Dealt {
                        cards: [t.min(r), t.max(r)],
                        len: 2,
                    };
                    let eval = spot.river.get(d.as_slice());
                    let eqs = &board_eq[&(2, [t.min(r), t.max(r)])];
                    for p in 0..NP {
                        let my_s = &eval.sorted[p];
                        let my_eq = &eqs[p];
                        for (pos, &(_, h_u16)) in my_s.iter().enumerate() {
                            let h = h_u16 as usize;
                            let e = my_eq[pos];
                            eq_sum[p][h] += e;
                            eq_sq_sum[p][h] += e * e;
                            eq_cnt[p][h] += 1;
                        }
                    }
                }
                let mut mean_eq: [Vec<f32>; NP] = Default::default();
                let mut std_eq: [Vec<f32>; NP] = Default::default();
                let mut sorted: [Vec<(f32, f32, u16)>; NP] = Default::default();
                for p in 0..NP {
                    let nh = spot.hands[p].len();
                    let mut m = vec![-1.0f32; nh];
                    let mut sd = vec![-1.0f32; nh];
                    let mut s = Vec::with_capacity(nh);
                    for h in 0..nh {
                        if (spot.hands[p][h].mask & t_bit) == 0 && eq_cnt[p][h] > 0 {
                            let inv_c = 1.0 / eq_cnt[p][h] as f32;
                            let mu = eq_sum[p][h] * inv_c;
                            let stdev = (eq_sq_sum[p][h] * inv_c - mu * mu).max(0.0).sqrt();
                            m[h] = mu;
                            sd[h] = stdev;
                            s.push((mu, stdev, h as u16));
                        }
                    }
                    s.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
                    mean_eq[p] = m;
                    std_eq[p] = sd;
                    sorted[p] = s;
                }
                (t, (mean_eq, std_eq, sorted))
            })
            .collect();

        let turn_pair_maps: std::collections::HashMap<
            (u8, u8),
            ([Vec<HandRemap>; NP], [Vec<u16>; NP]),
        > = unique_turn_pairs
            .par_iter()
            .map(|&(st, dt)| {
                let (src_eqs, src_sds, src_sorted) = &turn_info[&st];
                let (_, _, dst_sorted) = &turn_info[&dt];
                let mut maps: [Vec<HandRemap>; NP] = Default::default();
                let mut src_hands: [Vec<u16>; NP] = Default::default();
                for p in 0..NP {
                    let nh = spot.hands[p].len();
                    let src_s = &src_sorted[p];
                    let dst_s = &dst_sorted[p];
                    src_hands[p] = src_s.iter().map(|&(_, _, h)| h).collect();
                    let mut map = vec![HandRemap::Blocked; nh];
                    if !src_s.is_empty() {
                        for &(mu_d, sd_d, h_u16) in dst_s {
                            let i = h_u16 as usize;
                            let se = src_eqs[p][i];
                            let ss = src_sds[p][i];
                            if se >= 0.0 && (se - mu_d).abs() <= 0.03 && (ss - sd_d).abs() <= 0.04 {
                                map[i] = HandRemap::Direct(h_u16);
                                continue;
                            }
                            let mut top_d = [f32::INFINITY; 4];
                            let mut top_h = [0u16; 4];
                            let mut top_p = [0usize; 4];
                            for (spos, &(s_mu, s_sd, sh)) in src_s.iter().enumerate() {
                                let d = (s_mu - mu_d).abs() + 1.5 * (s_sd - sd_d).abs();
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
                ((st, dt), (maps, src_hands))
            })
            .collect();

        let tr_river_map: std::collections::HashMap<(u8, u8), [u8; 52]> = unique_turn_pairs
            .par_iter()
            .map(|&(st, dt)| {
                let mut map = [0u8; 52];
                let inv_bins = 1.0 / (NP * BINS) as f32;
                for &r_dst in &valid_flop_cards {
                    if r_dst == dt {
                        continue;
                    }
                    let r_def = if r_dst != st { r_dst } else { dt };
                    let dd = Dealt {
                        cards: [dt, r_dst],
                        len: 2,
                    };
                    let dst_cdf = &board_cdf[&board_key(dd)];
                    let mut best_r = r_def;
                    let mut best_d = f32::INFINITY;
                    for &r_cand in &valid_flop_cards {
                        if r_cand == st {
                            continue;
                        }
                        let sd = Dealt {
                            cards: [st, r_cand],
                            len: 2,
                        };
                        let src_cdf = &board_cdf[&board_key(sd)];
                        let mut emd = 0.0f32;
                        for p in 0..NP {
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
                ((st, dt), map)
            })
            .collect();

        let mut unique_tr_pairs: Vec<(Dealt, Dealt)> = Vec::new();
        {
            let mut seen = std::collections::HashSet::new();
            for &(st, dt) in &unique_turn_pairs {
                let rmap = &tr_river_map[&(st, dt)];
                for &r_dst in &valid_flop_cards {
                    if r_dst == dt {
                        continue;
                    }
                    let r_src = rmap[r_dst as usize];
                    let sd = Dealt {
                        cards: [st, r_src],
                        len: 2,
                    };
                    let dd = Dealt {
                        cards: [dt, r_dst],
                        len: 2,
                    };
                    if seen.insert((board_key(sd), board_key(dd))) {
                        unique_tr_pairs.push((sd, dd));
                    }
                }
            }
        }
        let tr_pair_maps: std::collections::HashMap<
            ((u8, [u8; 2]), (u8, [u8; 2])),
            [Vec<HandRemap>; NP],
        > = unique_tr_pairs
            .par_iter()
            .map(|&(sd, dd)| {
                (
                    (board_key(sd), board_key(dd)),
                    build_river_pair_map(sd, dd, &board_eq),
                )
            })
            .collect();

        turn_copies
            .par_iter()
            .for_each(|&(src_child, dst_child, src_dealt, dst_dealt)| {
                let st = src_dealt.cards[0];
                let dt = dst_dealt.cards[0];
                let rmap = &tr_river_map[&(st, dt)];
                let (t_maps, t_src_hands) = &turn_pair_maps[&(st, dt)];
                let mut src_buf: Vec<f32> = Vec::new();
                let mut dst_buf: Vec<f32> = Vec::new();
                let mut turn_stack: Vec<(u32, u32)> = vec![(src_child, dst_child)];
                let mut riv_stack: Vec<(u32, u32)> = Vec::new();

                while let Some((s_idx, d_idx)) = turn_stack.pop() {
                    let src = &spot.tree.nodes[s_idx as usize];
                    let dst = &spot.tree.nodes[d_idx as usize];
                    debug_assert_eq!(src.kind, dst.kind);
                    match src.kind {
                        KIND_ACTION => {
                            let p = src.player as usize;
                            let nh = spot.hands[p].len();
                            let na = src.num_children as usize;
                            if copy_regrets {
                                remap_node_store(
                                    &self.regrets[p],
                                    s_idx,
                                    d_idx,
                                    src.data_offset,
                                    dst.data_offset,
                                    na,
                                    nh,
                                    &t_src_hands[p],
                                    &t_maps[p],
                                    false,
                                    &mut src_buf,
                                    &mut dst_buf,
                                );
                            }
                            if copy_strat {
                                remap_node_store(
                                    &self.strat[p],
                                    s_idx,
                                    d_idx,
                                    src.data_offset,
                                    dst.data_offset,
                                    na,
                                    nh,
                                    &t_src_hands[p],
                                    &t_maps[p],
                                    true,
                                    &mut src_buf,
                                    &mut dst_buf,
                                );
                            }
                            if copy_preds {
                                if let Some(preds) = self.preds.as_deref() {
                                    remap_node_store(
                                        &preds[p],
                                        s_idx,
                                        d_idx,
                                        src.data_offset,
                                        dst.data_offset,
                                        na,
                                        nh,
                                        &t_src_hands[p],
                                        &t_maps[p],
                                        false,
                                        &mut src_buf,
                                        &mut dst_buf,
                                    );
                                }
                            }
                            for a in 0..na {
                                turn_stack.push((spot.tree.child(src, a), spot.tree.child(dst, a)));
                            }
                        }
                        KIND_CHANCE => {
                            let scs = src.children_start as usize;
                            let dcs = dst.children_start as usize;
                            for r_dst in 0..52u8 {
                                if r_dst == dt || (spot.board_mask & (1u64 << r_dst)) != 0 {
                                    continue;
                                }
                                let dc = spot.tree.children[dcs + r_dst as usize];
                                if dc == SENTINEL {
                                    continue;
                                }
                                let r_src = rmap[r_dst as usize];
                                let sc = spot.tree.children[scs + r_src as usize];
                                if sc == SENTINEL {
                                    continue;
                                }
                                let sd = Dealt {
                                    cards: [st, r_src],
                                    len: 2,
                                };
                                let dd = Dealt {
                                    cards: [dt, r_dst],
                                    len: 2,
                                };
                                let r_src_hands = &board_eq_and_hands[&board_key(sd)].1;
                                let r_maps = &tr_pair_maps[&(board_key(sd), board_key(dd))];
                                riv_stack.clear();
                                riv_stack.push((sc, dc));
                                while let Some((rs_idx, rd_idx)) = riv_stack.pop() {
                                    let rsrc = &spot.tree.nodes[rs_idx as usize];
                                    let rdst = &spot.tree.nodes[rd_idx as usize];
                                    debug_assert_eq!(rsrc.kind, rdst.kind);
                                    if rsrc.kind != KIND_ACTION {
                                        continue;
                                    }
                                    let p = rsrc.player as usize;
                                    let nh = spot.hands[p].len();
                                    let na = rsrc.num_children as usize;
                                    if copy_regrets {
                                        remap_node_store(
                                            &self.regrets[p],
                                            rs_idx,
                                            rd_idx,
                                            rsrc.data_offset,
                                            rdst.data_offset,
                                            na,
                                            nh,
                                            &r_src_hands[p],
                                            &r_maps[p],
                                            false,
                                            &mut src_buf,
                                            &mut dst_buf,
                                        );
                                    }
                                    if copy_strat {
                                        remap_node_store(
                                            &self.strat[p],
                                            rs_idx,
                                            rd_idx,
                                            rsrc.data_offset,
                                            rdst.data_offset,
                                            na,
                                            nh,
                                            &r_src_hands[p],
                                            &r_maps[p],
                                            true,
                                            &mut src_buf,
                                            &mut dst_buf,
                                        );
                                    }
                                    if copy_preds {
                                        if let Some(preds) = self.preds.as_deref() {
                                            remap_node_store(
                                                &preds[p],
                                                rs_idx,
                                                rd_idx,
                                                rsrc.data_offset,
                                                rdst.data_offset,
                                                na,
                                                nh,
                                                &r_src_hands[p],
                                                &r_maps[p],
                                                false,
                                                &mut src_buf,
                                                &mut dst_buf,
                                            );
                                        }
                                    }
                                    for a in 0..na {
                                        riv_stack.push((
                                            spot.tree.child(rsrc, a),
                                            spot.tree.child(rdst, a),
                                        ));
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            });
    }
}

/// Range-weighted 3-player river equity for player `p`'s valid hands on `eval`,
/// ordered identically to `eval.sorted[p]`.
#[cfg(feature = "gpu")]
pub(crate) fn river_equity_3p(
    eval: &super::game::MwRiverEval,
    weights: &[Vec<f32>; NP],
    p: usize,
) -> Vec<f32> {
    let (q, r) = super::tree::others(p);
    let my_s = &eval.sorted[p];
    let q_s = &eval.sorted[q];
    let r_s = &eval.sorted[r];
    let wq = &weights[q];
    let wr = &weights[r];

    let tot_q: f32 = q_s.iter().map(|&(_, h)| wq[h as usize]).sum();
    let tot_r: f32 = r_s.iter().map(|&(_, h)| wr[h as usize]).sum();
    let inv_q = if tot_q > 0.0 { 1.0 / tot_q } else { 0.0 };
    let inv_r = if tot_r > 0.0 { 1.0 / tot_r } else { 0.0 };

    let mut eq = Vec::with_capacity(my_s.len());
    let (mut lo_q, mut hi_q) = (0usize, 0usize);
    let (mut below_q, mut upto_q) = (0.0f32, 0.0f32);
    let (mut lo_r, mut hi_r) = (0usize, 0usize);
    let (mut below_r, mut upto_r) = (0.0f32, 0.0f32);

    for &(stren, _) in my_s {
        while lo_q < q_s.len() && q_s[lo_q].0 < stren {
            below_q += wq[q_s[lo_q].1 as usize];
            lo_q += 1;
        }
        if hi_q < lo_q {
            hi_q = lo_q;
            upto_q = below_q;
        }
        while hi_q < q_s.len() && q_s[hi_q].0 <= stren {
            upto_q += wq[q_s[hi_q].1 as usize];
            hi_q += 1;
        }

        while lo_r < r_s.len() && r_s[lo_r].0 < stren {
            below_r += wr[r_s[lo_r].1 as usize];
            lo_r += 1;
        }
        if hi_r < lo_r {
            hi_r = lo_r;
            upto_r = below_r;
        }
        while hi_r < r_s.len() && r_s[hi_r].0 <= stren {
            upto_r += wr[r_s[hi_r].1 as usize];
            hi_r += 1;
        }

        let eq_q = ((below_q + 0.5 * (upto_q - below_q)) * inv_q).clamp(0.0, 1.0);
        let eq_r = ((below_r + 0.5 * (upto_r - below_r)) * inv_r).clamp(0.0, 1.0);
        let e = (0.5 * (eq_q * eq_r) + 0.25 * (eq_q + eq_r)).clamp(0.0, 1.0);
        eq.push(e);
    }
    eq
}

#[inline]
fn opponents_dead(p: usize, reach: &[&[f32]; NP]) -> bool {
    (0..NP).any(|o| o != p && reach[o].iter().all(|&x| x <= 0.0))
}
