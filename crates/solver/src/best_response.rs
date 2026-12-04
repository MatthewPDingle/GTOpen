//! Best-response and average-strategy traversals: exploitability measurement
//! and EV evaluation under the current average strategy profile.

use std::{collections::HashMap, sync::Mutex};

use crate::{
    cfr::Solver,
    game::{fold_cfv, showdown_cfv, sweep_buckets, Dealt},
    scratch::Buf,
    tree::{KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, SENTINEL},
};

/// A best reply written down: for each of the player's decision nodes the
/// best-response traversal visited, the action every hand takes there. Fixed
/// like this, the reply's value is linear in the opponent's reach again, so
/// it can be evaluated against one piece of the opponent's range at a time
/// (`Solver::traverse_reply`). Nodes the traversal did not decide at (locked
/// nodes, nodes no opponent hand reaches) are not in it.
#[derive(Default)]
pub struct ReplyPolicy {
    nodes: HashMap<u32, Box<[u8]>>,
}

impl ReplyPolicy {
    /// Decision nodes written down.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

/// The policy while a (parallel) best-response traversal fills it in.
type Recorder = Mutex<HashMap<u32, Box<[u8]>>>;

impl Solver {
    /// Counterfactual values for player `p` when `p` plays a best response
    /// and the opponent plays the average strategy.
    pub fn traverse_br(&self, node_idx: u32, p: usize, reach_o: &[f32], dealt: Dealt) -> Vec<f32> {
        self.traverse_br_view(node_idx, p, reach_o, dealt, false)
    }

    /// `traverse_br` under a lock view: `free` = the free villain's view
    /// under "trust the read" (profile locks do not bind; see `rnr.rs`).
    pub fn traverse_br_view(
        &self,
        node_idx: u32,
        p: usize,
        reach_o: &[f32],
        dealt: Dealt,
        free: bool,
    ) -> Vec<f32> {
        let mut out = vec![0f32; self.spot.hands[p].len()];
        self.br_into(node_idx, p, reach_o, dealt, free, None, &mut out);
        out
    }

    /// The best reply of `p` from each of `roots` on (opponent reach per
    /// root in `reaches`, the opponent playing the average strategy), written
    /// down as a `ReplyPolicy`.
    pub fn best_reply_policy(
        &self,
        roots: &[u32],
        p: usize,
        reaches: &[&[f32]],
        dealt: Dealt,
    ) -> ReplyPolicy {
        let rec = Recorder::default();
        let mut out = vec![0f32; self.spot.hands[p].len()];
        for (&root, reach_o) in roots.iter().zip(reaches) {
            out.fill(0.0);
            self.br_into(root, p, reach_o, dealt, false, Some(&rec), &mut out);
        }
        ReplyPolicy {
            nodes: rec.into_inner().unwrap_or_else(|e| e.into_inner()),
        }
    }

    /// Counterfactual values for `p` when `p` follows `policy` (and the
    /// average strategy at any of its nodes the policy does not hold) and
    /// the opponent plays the average strategy. Linear in `reach_o`.
    pub fn traverse_reply(
        &self,
        node_idx: u32,
        p: usize,
        reach_o: &[f32],
        dealt: Dealt,
        policy: &ReplyPolicy,
    ) -> Vec<f32> {
        let mut out = vec![0f32; self.spot.hands[p].len()];
        self.avg_into(node_idx, p, reach_o, dealt, false, Some(policy), &mut out);
        out
    }

    /// Best-response traversal writing into `out` (must be zeroed on entry).
    /// With `rec`, the action each hand picks at each of `p`'s free decision
    /// nodes is written down.
    #[allow(clippy::too_many_arguments)]
    fn br_into(
        &self,
        node_idx: u32,
        p: usize,
        reach_o: &[f32],
        dealt: Dealt,
        free: bool,
        rec: Option<&Recorder>,
        out: &mut [f32],
    ) {
        // Exact for this read-only traversal: zero opponent reach gives zero CFVs.
        if reach_o.iter().all(|&r| r <= 0.0) {
            return;
        }
        let node = &self.spot.tree.nodes[node_idx as usize];
        let spot = &*self.spot;
        let nh = spot.hands[p].len();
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
                let (t_win, t_lose, t_tie) = spot.showdown_payoffs(node_idx, node, p);
                showdown_cfv(
                    spot.river.get(&dealt),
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
                let reach_p_dummy = Buf::filled(nh, 1.0);
                self.chance_node(
                    node,
                    p,
                    &reach_p_dummy,
                    reach_o,
                    dealt,
                    out,
                    |s, c, _rp, ro, d, o| s.br_into(c, p, ro, d, free, rec, o),
                );
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                if node.player as usize == p {
                    let mut vals = Buf::for_overwrite(nh);
                    // A running fit is the lock it will become: its average
                    // strategy, fixed for the best responder.
                    let fitted = if !self.fits.is_empty() && self.fits.contains_key(&node_idx) {
                        let mut s = vec![0f32; na * nh];
                        self.solved_strategy_into(node, &mut s);
                        Some(s)
                    } else {
                        None
                    };
                    if let Some(lock) = self.lock_view(node_idx, free).or(fitted.as_ref()) {
                        // Locked nodes are constraints: the best responder
                        // cannot deviate there.
                        for a in 0..na {
                            let child = spot.tree.children[node.children_start as usize + a];
                            vals.fill(0.0);
                            self.br_into(child, p, reach_o, dealt, free, rec, &mut vals);
                            let sig = &lock[a * nh..(a + 1) * nh];
                            for i in 0..nh {
                                out[i] += sig[i] * vals[i];
                            }
                        }
                    } else {
                        let mut picked = rec.map(|_| vec![0u8; nh].into_boxed_slice());
                        for a in 0..na {
                            let child = spot.tree.children[node.children_start as usize + a];
                            vals.fill(0.0);
                            self.br_into(child, p, reach_o, dealt, free, rec, &mut vals);
                            if a == 0 {
                                out.copy_from_slice(&vals);
                            } else {
                                for i in 0..nh {
                                    if vals[i] > out[i] {
                                        out[i] = vals[i];
                                        if let Some(pk) = picked.as_mut() {
                                            pk[i] = a as u8;
                                        }
                                    }
                                }
                            }
                        }
                        if let (Some(rec), Some(pk)) = (rec, picked) {
                            rec.lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .insert(node_idx, pk);
                        }
                    }
                } else {
                    let o_pl = 1 - p;
                    let nh_o = spot.hands[o_pl].len();
                    let mut sigma = Buf::for_overwrite(na * nh_o);
                    self.average_strategy_view(node_idx, node, &mut sigma, free);
                    let mut reach_buf = Buf::for_overwrite(nh_o);
                    let mut vals = Buf::for_overwrite(nh);
                    for a in 0..na {
                        let sig = &sigma[a * nh_o..(a + 1) * nh_o];
                        for j in 0..nh_o {
                            reach_buf[j] = reach_o[j] * sig[j];
                        }
                        let child = spot.tree.children[node.children_start as usize + a];
                        vals.fill(0.0);
                        self.br_into(child, p, &reach_buf, dealt, free, rec, &mut vals);
                        for i in 0..nh {
                            out[i] += vals[i];
                        }
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    /// Counterfactual values for player `p` when BOTH players play the
    /// average strategy.
    pub fn traverse_avg(&self, node_idx: u32, p: usize, reach_o: &[f32], dealt: Dealt) -> Vec<f32> {
        self.traverse_avg_view(node_idx, p, reach_o, dealt, false)
    }

    /// `traverse_avg` under a lock view (see `traverse_br_view`).
    pub fn traverse_avg_view(
        &self,
        node_idx: u32,
        p: usize,
        reach_o: &[f32],
        dealt: Dealt,
        free: bool,
    ) -> Vec<f32> {
        let mut out = vec![0f32; self.spot.hands[p].len()];
        self.avg_into(node_idx, p, reach_o, dealt, free, None, &mut out);
        out
    }

    /// Average-strategy traversal writing into `out` (must be zeroed on entry).
    /// With `policy`, `p` plays it at the nodes it holds.
    #[allow(clippy::too_many_arguments)]
    fn avg_into(
        &self,
        node_idx: u32,
        p: usize,
        reach_o: &[f32],
        dealt: Dealt,
        free: bool,
        policy: Option<&ReplyPolicy>,
        out: &mut [f32],
    ) {
        // Exact for this read-only traversal: zero opponent reach gives zero CFVs.
        if reach_o.iter().all(|&r| r <= 0.0) {
            return;
        }
        let node = &self.spot.tree.nodes[node_idx as usize];
        let spot = &*self.spot;
        let nh = spot.hands[p].len();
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
                let (t_win, t_lose, t_tie) = spot.showdown_payoffs(node_idx, node, p);
                showdown_cfv(
                    spot.river.get(&dealt),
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
                let reach_p_dummy = Buf::filled(nh, 1.0);
                self.chance_node(
                    node,
                    p,
                    &reach_p_dummy,
                    reach_o,
                    dealt,
                    out,
                    |s, c, _rp, ro, d, o| s.avg_into(c, p, ro, d, free, policy, o),
                );
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                if node.player as usize == p {
                    let mut vals = Buf::for_overwrite(nh);
                    if let Some(picked) = policy.and_then(|pol| pol.nodes.get(&node_idx)) {
                        // every hand takes its one written-down action; an
                        // action no hand takes is not walked
                        for a in 0..na {
                            if !picked.iter().any(|&x| x as usize == a) {
                                continue;
                            }
                            let child = spot.tree.children[node.children_start as usize + a];
                            vals.fill(0.0);
                            self.avg_into(child, p, reach_o, dealt, free, policy, &mut vals);
                            for i in 0..nh {
                                if picked[i] as usize == a {
                                    out[i] = vals[i];
                                }
                            }
                        }
                        return;
                    }
                    let mut sigma = Buf::for_overwrite(na * nh);
                    self.average_strategy_view(node_idx, node, &mut sigma, free);
                    for a in 0..na {
                        let child = spot.tree.children[node.children_start as usize + a];
                        vals.fill(0.0);
                        self.avg_into(child, p, reach_o, dealt, free, policy, &mut vals);
                        let sig = &sigma[a * nh..(a + 1) * nh];
                        for i in 0..nh {
                            out[i] += sig[i] * vals[i];
                        }
                    }
                } else {
                    let o_pl = 1 - p;
                    let nh_o = spot.hands[o_pl].len();
                    let mut sigma = Buf::for_overwrite(na * nh_o);
                    self.average_strategy_view(node_idx, node, &mut sigma, free);
                    let mut reach_buf = Buf::for_overwrite(nh_o);
                    let mut vals = Buf::for_overwrite(nh);
                    for a in 0..na {
                        let sig = &sigma[a * nh_o..(a + 1) * nh_o];
                        for j in 0..nh_o {
                            reach_buf[j] = reach_o[j] * sig[j];
                        }
                        let child = spot.tree.children[node.children_start as usize + a];
                        vals.fill(0.0);
                        self.avg_into(child, p, &reach_buf, dealt, free, policy, &mut vals);
                        for i in 0..nh {
                            out[i] += vals[i];
                        }
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    /// Sum over compatible (i, j) pairs of w_p[i] * w_o[j]: the normalization
    /// constant for converting reach-weighted values to per-hand averages.
    pub fn pair_weight_sum(&self) -> f64 {
        let spot = &*self.spot;
        let hands0 = &spot.hands[0];
        let hands1 = &spot.hands[1];
        let mut t = 0f64;
        let mut s = [0f64; 52];
        for h in hands1.iter() {
            let r = h.weight as f64;
            t += r;
            s[h.c1 as usize] += r;
            s[h.c2 as usize] += r;
        }
        let mut total = 0f64;
        for (i, h) in hands0.iter().enumerate() {
            let same = spot.same_combo[0][i];
            let same_r = if same != SENTINEL {
                hands1[same as usize].weight as f64
            } else {
                0.0
            };
            let valid = t - s[h.c1 as usize] - s[h.c2 as usize] + same_r;
            total += h.weight as f64 * valid;
        }
        total
    }

    /// Exploitability of the current average strategy profile, in chips
    /// (average of both players' best-response gains).
    pub fn exploitability(&self) -> f64 {
        if let Some(r) = self.rnr_active() {
            // "trust the read": convergence of the trust game (rnr.rs)
            return self.rnr_exploitability(&r);
        }
        let spot = &*self.spot;
        let denom = self.pair_weight_sum();
        if denom <= 0.0 {
            return f64::NAN;
        }
        let mut br = [0f64; 2];
        for p in 0..2 {
            let cfv = self.traverse_br(0, p, &spot.weights[1 - p], Dealt::default());
            br[p] = spot.weights[p]
                .iter()
                .zip(cfv.iter())
                .map(|(&w, &v)| w as f64 * v as f64)
                .sum::<f64>()
                / denom;
        }
        if spot.tree.config.general_sum() {
            // With rake the game is not zero-sum: compare against actual EVs.
            let mut v = [0f64; 2];
            for p in 0..2 {
                let cfv = self.traverse_avg(0, p, &spot.weights[1 - p], Dealt::default());
                v[p] = spot.weights[p]
                    .iter()
                    .zip(cfv.iter())
                    .map(|(&w, &val)| w as f64 * val as f64)
                    .sum::<f64>()
                    / denom;
            }
            ((br[0] - v[0]) + (br[1] - v[1])) / 2.0
        } else {
            (br[0] + br[1]) / 2.0
        }
    }

    /// Equity (win + tie/2 share against the opponent's reach distribution)
    /// for each of player p's hands, enumerating remaining board runouts.
    /// Returns NaN for hands with no compatible opponent holdings/runouts.
    pub fn equity(&self, p: usize, reach_o: &[f32], dealt: Dealt) -> Vec<f32> {
        equity_for_spot(&self.spot, p, reach_o, dealt)
    }
}

/// Showdown equity depends on cards and opposing reach, not strategy arenas.
/// Shared by Solver and research storage callers; summation order is unchanged.
pub fn equity_for_spot(
    spot: &crate::game::Spot,
    p: usize,
    reach_o: &[f32],
    dealt: Dealt,
) -> Vec<f32> {
    let nh = spot.hands[p].len();
    let mut win = vec![0f64; nh];
    let mut tie = vec![0f64; nh];
    let mut valid = vec![0f64; nh];
    let board_len = spot.board.len() + dealt.len as usize;
    match board_len {
        5 => {
            sweep_buckets(
                spot.river.get(&dealt),
                p,
                &spot.hands[p],
                &spot.hands[1 - p],
                reach_o,
                &spot.same_combo[p],
                &mut win,
                &mut tie,
                &mut valid,
            );
        }
        4 => {
            for c in 0..52u8 {
                if spot.board_mask & (1 << c) != 0 || dealt.contains(c) {
                    continue;
                }
                let mut ro = reach_o.to_vec();
                let cm = 1u64 << c;
                for (j, h) in spot.hands[1 - p].iter().enumerate() {
                    if h.mask & cm != 0 {
                        ro[j] = 0.0;
                    }
                }
                sweep_buckets(
                    spot.river.get(&dealt.push(c)),
                    p,
                    &spot.hands[p],
                    &spot.hands[1 - p],
                    &ro,
                    &spot.same_combo[p],
                    &mut win,
                    &mut tie,
                    &mut valid,
                );
            }
        }
        _ => {
            for t in 0..52u8 {
                if spot.board_mask & (1 << t) != 0 {
                    continue;
                }
                let tm = 1u64 << t;
                let mut ro_t = reach_o.to_vec();
                for (j, h) in spot.hands[1 - p].iter().enumerate() {
                    if h.mask & tm != 0 {
                        ro_t[j] = 0.0;
                    }
                }
                for r in (t + 1)..52 {
                    if spot.board_mask & (1 << r) != 0 {
                        continue;
                    }
                    let rm = 1u64 << r;
                    let mut ro = ro_t.clone();
                    for (j, h) in spot.hands[1 - p].iter().enumerate() {
                        if h.mask & rm != 0 {
                            ro[j] = 0.0;
                        }
                    }
                    sweep_buckets(
                        spot.river.get(&Dealt::default().push(t).push(r)),
                        p,
                        &spot.hands[p],
                        &spot.hands[1 - p],
                        &ro,
                        &spot.same_combo[p],
                        &mut win,
                        &mut tie,
                        &mut valid,
                    );
                }
            }
        }
    }
    (0..nh)
        .map(|i| {
            if valid[i] > 1e-12 {
                ((win[i] + 0.5 * tie[i]) / valid[i]) as f32
            } else {
                f32::NAN
            }
        })
        .collect()
}
