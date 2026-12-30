//! Node inspection for the strategy browser: walk a path of actions/cards
//! from the root, then report per-hand strategies, EVs and equities.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

pub use crate::contextual_postflop::{
    BettingKind, ContextualBetCell, ContextualBetting, PostflopPotType, ProfileRootEvidence,
};
use crate::{
    cards::*,
    cfr::Solver,
    contextual_postflop::{adjust_betting, BettingHistory},
    game::Dealt,
    tree::{Action, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, SENTINEL},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum PathStep {
    #[serde(rename = "action")]
    Action { index: usize },
    #[serde(rename = "card")]
    Card { card: String },
}

/// How to build a node lock. See `Solver::lock_node`.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum LockMode {
    /// Freeze the solved (GTO) strategy as-is.
    Freeze,
    /// Target overall (reach-weighted) action frequencies for the whole range.
    Range { freqs: Vec<f32> },
    /// Set exact frequencies for specific combos; other hands keep current.
    Hands { edits: Vec<HandEdit> },
    /// Target overall frequencies like `Range`, but move the hands that lose
    /// the least EV by switching instead of scaling every hand (the quick
    /// least-exploitable fit, see `fit.rs`). Only this node changes.
    Fit { freqs: Vec<f32> },
}

#[derive(Debug, Clone, Deserialize)]
pub struct HandEdit {
    pub combo: String,
    pub freqs: Vec<f32>,
}

/// Validate and normalize a per-action frequency vector to sum 1.
pub(crate) fn normalize_freqs(freqs: &[f32], na: usize) -> Result<Vec<f32>, String> {
    if freqs.len() != na {
        return Err(format!(
            "expected {na} action frequencies, got {}",
            freqs.len()
        ));
    }
    if freqs.iter().any(|&x| x < 0.0 || !x.is_finite()) {
        return Err("frequencies must be finite and >= 0".to_string());
    }
    // Accumulate in f64: per-element checks pass for values near f32::MAX,
    // but their f32 SUM overflows to infinity and "normalizing" by it used
    // to zero the whole vector silently. Absurd magnitudes are input errors,
    // not scales to normalize away.
    let sum: f64 = freqs.iter().map(|&x| x as f64).sum();
    if !sum.is_finite() || sum > 1e9 {
        return Err(format!(
            "frequencies sum to {sum:e} — not a frequency vector (use values on a 0..1 scale)"
        ));
    }
    if sum <= 1e-9 {
        return Err("at least one frequency must be positive".to_string());
    }
    Ok(freqs.iter().map(|&x| (x as f64 / sum) as f32).collect())
}

/// Rake per-action multipliers (iterative proportional fitting) so that, after
/// scaling each hand's strategy and renormalizing, the reach-weighted aggregate
/// frequency of each action matches `target`. Actions with a zero target are
/// driven out; actions the solved strategy never uses can't be forced up
/// (no probability mass to scale) — those stay near zero (use per-hand edits).
pub(crate) fn rake_to_target(
    sigma: &mut [f32],
    na: usize,
    nh: usize,
    reach: &[f32],
    target: &[f32],
) {
    let aimed: Vec<usize> = (0..na).filter(|&a| target[a] > 1e-9).collect();
    if let [only] = aimed[..] {
        // one action to aim at takes every hand whole, whatever arrives
        sigma[..na * nh].fill(0.0);
        sigma[only * nh..(only + 1) * nh].fill(1.0);
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2")
        && std::is_x86_feature_detected!("fma")
        && aimed.iter().all(|&a| {
            target[a].is_finite()
                && sigma[a * nh..(a + 1) * nh]
                    .iter()
                    .all(|&x| x >= 0.0 && x.is_finite())
        })
    {
        // SAFETY: the processor has AVX2 and FMA
        match aimed[..] {
            [a, b] => {
                return unsafe { rake_wide::rake(sigma, na, nh, reach, target, [a, b]) };
            }
            [a, b, c] => {
                return unsafe { rake_wide::rake(sigma, na, nh, reach, target, [a, b, c]) };
            }
            [a, b, c, d] => {
                return unsafe { rake_wide::rake(sigma, na, nh, reach, target, [a, b, c, d]) };
            }
            _ => {}
        }
    }
    rake_plain(sigma, na, nh, reach, target)
}

/// `rake_to_target` hand by hand: for processors without AVX2 and for more
/// aimed actions than `rake_wide` takes.
fn rake_plain(sigma: &mut [f32], na: usize, nh: usize, reach: &[f32], target: &[f32]) {
    // Most poker nodes have two or three choices. Constant action counts
    // let the compiler unroll their independent arithmetic without changing
    // the accumulation order for any hand or action.
    match na {
        2 => rake_to_target_impl::<2>(sigma, na, nh, reach, target),
        3 => rake_to_target_impl::<3>(sigma, na, nh, reach, target),
        4 => rake_to_target_impl::<4>(sigma, na, nh, reach, target),
        _ => rake_to_target_impl::<0>(sigma, na, nh, reach, target),
    }
}

fn rake_to_target_impl<const N: usize>(
    sigma: &mut [f32],
    na: usize,
    nh: usize,
    reach: &[f32],
    target: &[f32],
) {
    let na = if N == 0 { na } else { N };
    let mut m = vec![0f64; na];
    for a in 0..na {
        if target[a] > 1e-9 {
            m[a] = 1.0;
        }
    }
    // Hands with no mass on any targeted action can't be raked: assign them
    // the target distribution itself, so zero-target actions stay at zero
    // (uniform-over-everything would leak forbidden actions back in).
    for i in 0..nh {
        let mut mass = 0f64;
        for a in 0..na {
            if target[a] > 1e-9 {
                mass += sigma[a * nh + i] as f64;
            }
        }
        if mass <= 1e-12 {
            for a in 0..na {
                sigma[a * nh + i] = target[a];
            }
        }
    }
    const MIN_MULT: f64 = 1e-100;
    let mut agg = vec![0f64; na];
    let mut prev_m = vec![0f64; na];
    for _ in 0..400 {
        agg.fill(0.0);
        let mut total = 0f64;
        for i in 0..nh {
            let w = reach[i] as f64;
            if w <= 0.0 {
                continue;
            }
            let mut denom = 0f64;
            for a in 0..na {
                denom += m[a] * sigma[a * nh + i] as f64;
            }
            if denom <= 0.0 {
                continue;
            }
            total += w;
            for a in 0..na {
                agg[a] += w * m[a] * sigma[a * nh + i] as f64 / denom;
            }
        }
        if total <= 1e-12 {
            break;
        }
        prev_m.copy_from_slice(&m);
        let mut max_err = 0f64;
        for a in 0..na {
            if target[a] <= 1e-9 {
                continue;
            }
            let f = agg[a] / total;
            max_err = max_err.max((f - target[a] as f64).abs());
            if f > 1e-9 {
                m[a] *= target[a] as f64 / f;
            }
        }
        // keep multipliers bounded away from underflow so pure hands on
        // infeasible targets are never evicted
        let msum: f64 = m.iter().sum();
        if msum > 0.0 {
            let scale = na as f64 / msum;
            for (a, x) in m.iter_mut().enumerate() {
                if target[a] > 1e-9 {
                    *x = (*x * scale).max(MIN_MULT);
                }
            }
        }
        if max_err < 1e-4 {
            break;
        }
        if m.iter()
            .zip(&prev_m)
            .all(|(&cur, &old)| (cur - old).abs() <= 1e-12 * old.max(MIN_MULT))
        {
            break;
        }
    }
    for i in 0..nh {
        let mut s = 0f64;
        for a in 0..na {
            s += m[a] * sigma[a * nh + i] as f64;
        }
        if s > 0.0 {
            for a in 0..na {
                let v = m[a] * sigma[a * nh + i] as f64;
                sigma[a * nh + i] = (v / s) as f32;
            }
        } else {
            // unreachable after the pre-pass above, but keep the fallback
            // consistent: distribute by target, never onto zeroed actions
            for a in 0..na {
                sigma[a * nh + i] = target[a];
            }
        }
    }
}

/// `rake_to_target` four hands at a time, for two to four aimed actions (the
/// ones with a target). The numbers are those of `rake_plain` to the bit: a
/// sum takes the same terms in the same order, and what it leaves out adds
/// nothing to it. Those are the hands that do not arrive and the actions with
/// no target, whose multiplier is zero from the start.
#[cfg(target_arch = "x86_64")]
mod rake_wide {
    use std::arch::x86_64::*;

    /// Four hands that arrive: with how much, and how they play each aimed
    /// action.
    #[derive(Clone, Copy)]
    pub(super) struct Four<const K: usize> {
        pub reach: [f64; 4],
        pub plays: [[f64; 4]; K],
    }

    #[inline]
    #[target_feature(enable = "avx2,fma")]
    fn load(x: &[f64; 4]) -> __m256d {
        _mm256_setr_pd(x[0], x[1], x[2], x[3])
    }

    /// `x / d` as the processor's division rounds it, given `y = 1 / d`: one
    /// division then serves all the actions of a hand. The first step brings
    /// the quotient within one unit in the last place. From there the second
    /// rounds correctly, because `y` is itself correctly rounded and both
    /// remainders are taken without rounding (Markstein's theorem). Nothing
    /// here comes near the ends of the f64 range: the multipliers stay between
    /// 1e-100 and the number of actions.
    #[inline]
    #[target_feature(enable = "avx2,fma")]
    fn quotient(x: __m256d, d: __m256d, y: __m256d) -> __m256d {
        let q = _mm256_mul_pd(x, y);
        let q = _mm256_fmadd_pd(_mm256_fnmadd_pd(q, d, x), y, q);
        _mm256_fmadd_pd(_mm256_fnmadd_pd(q, d, x), y, q)
    }

    /// What each aimed action gets of the hands under the multipliers `m`.
    #[inline]
    #[target_feature(enable = "avx2,fma")]
    pub(super) fn shares<const K: usize>(hands: &[Four<K>], m: &[f64; K]) -> [f64; K] {
        let none = _mm256_setzero_pd();
        let mut by = [none; K];
        for (by, &m) in by.iter_mut().zip(m) {
            *by = _mm256_set1_pd(m);
        }
        let mut sums = none;
        for four in hands {
            let reach = load(&four.reach);
            let mut plays = [none; K];
            for (v, p) in plays.iter_mut().zip(&four.plays) {
                *v = load(p);
            }
            let mut denom = _mm256_mul_pd(by[0], plays[0]);
            for k in 1..K {
                denom = _mm256_add_pd(denom, _mm256_mul_pd(by[k], plays[k]));
            }
            let y = _mm256_div_pd(_mm256_set1_pd(1.0), denom);
            let mut q = [none; 4];
            for k in 0..K {
                let x = _mm256_mul_pd(_mm256_mul_pd(reach, by[k]), plays[k]);
                q[k] = quotient(x, denom, y);
            }
            // Turned over, a row is one hand with its actions side by side.
            // Hand after hand goes in, as in the plain sums.
            let (a, b) = (
                _mm256_unpacklo_pd(q[0], q[1]),
                _mm256_unpackhi_pd(q[0], q[1]),
            );
            let (c, d) = (
                _mm256_unpacklo_pd(q[2], q[3]),
                _mm256_unpackhi_pd(q[2], q[3]),
            );
            sums = _mm256_add_pd(sums, _mm256_permute2f128_pd::<0x20>(a, c));
            sums = _mm256_add_pd(sums, _mm256_permute2f128_pd::<0x20>(b, d));
            sums = _mm256_add_pd(sums, _mm256_permute2f128_pd::<0x31>(a, c));
            sums = _mm256_add_pd(sums, _mm256_permute2f128_pd::<0x31>(b, d));
        }
        let (lo, hi) = (
            _mm256_castpd256_pd128(sums),
            _mm256_extractf128_pd::<1>(sums),
        );
        let sums = [
            _mm_cvtsd_f64(lo),
            _mm_cvtsd_f64(_mm_unpackhi_pd(lo, lo)),
            _mm_cvtsd_f64(hi),
            _mm_cvtsd_f64(_mm_unpackhi_pd(hi, hi)),
        ];
        std::array::from_fn(|k| sums[k])
    }

    #[target_feature(enable = "avx2,fma")]
    pub(super) fn rake<const K: usize>(
        sigma: &mut [f32],
        na: usize,
        nh: usize,
        reach: &[f32],
        target: &[f32],
        aimed: [usize; K],
    ) {
        let want = aimed.map(|a| target[a] as f64);
        // Places that stay empty at the end hold a hand of no reach.
        let empty = Four {
            reach: [0.0; 4],
            plays: [[1.0; 4]; K],
        };
        let mut hands = vec![empty; nh.div_ceil(4)];
        let (mut n, mut total) = (0, 0f64);
        for i in 0..nh {
            let mut plays = aimed.map(|a| sigma[a * nh + i] as f64);
            let mut mass = 0f64;
            for p in plays {
                mass += p;
            }
            if mass <= 1e-12 {
                // no mass on any aimed action: see `rake_plain`
                for a in 0..na {
                    sigma[a * nh + i] = target[a];
                }
                plays = want;
            }
            let w = reach[i] as f64;
            if w <= 0.0 {
                continue;
            }
            total += w;
            let four = &mut hands[n / 4];
            four.reach[n % 4] = w;
            for k in 0..K {
                four.plays[k][n % 4] = plays[k];
            }
            n += 1;
        }
        hands.truncate(n.div_ceil(4));

        const MIN_MULT: f64 = 1e-100;
        let mut m = [1f64; K];
        let rounds = if total <= 1e-12 { 0 } else { 400 };
        for _ in 0..rounds {
            let got = shares(&hands, &m);
            let before = m;
            let mut max_err = 0f64;
            for k in 0..K {
                let f = got[k] / total;
                max_err = max_err.max((f - want[k]).abs());
                if f > 1e-9 {
                    m[k] *= want[k] / f;
                }
            }
            let msum: f64 = m.iter().sum();
            if msum > 0.0 {
                let scale = na as f64 / msum;
                for x in &mut m {
                    *x = (*x * scale).max(MIN_MULT);
                }
            }
            if max_err < 1e-4 {
                break;
            }
            if m.iter()
                .zip(&before)
                .all(|(&cur, &old)| (cur - old).abs() <= 1e-12 * old.max(MIN_MULT))
            {
                break;
            }
        }

        for a in (0..na).filter(|a| !aimed.contains(a)) {
            sigma[a * nh..(a + 1) * nh].fill(0.0);
        }
        for at in (0..nh).step_by(4) {
            let n = (nh - at).min(4);
            let mut v = [[0f64; 4]; K];
            let mut s = [0f64; 4];
            for k in 0..K {
                let row = &sigma[aimed[k] * nh + at..][..n];
                for (v, &x) in v[k].iter_mut().zip(row) {
                    *v = m[k] * x as f64;
                }
                for (s, &v) in s.iter_mut().zip(&v[k]) {
                    *s += v;
                }
            }
            for k in 0..K {
                let row = &mut sigma[aimed[k] * nh + at..][..n];
                for (i, x) in row.iter_mut().enumerate() {
                    *x = if s[i] > 0.0 {
                        (v[k][i] / s[i]) as f32
                    } else {
                        target[aimed[k]]
                    };
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ActionView {
    pub label: String,
    pub kind: String,
    pub amount: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct HandView {
    pub combo: String,
    pub c1: u8,
    pub c2: u8,
    /// Range weight at the root.
    pub weight: f32,
    /// Reach probability product (range weight x strategy path).
    pub reach: f32,
    /// Card-removal-adjusted opponent reach mass (the per-hand EV normalizer).
    /// Range-average EVs must weight by reach x valid, or the invariant
    /// EV_OOP + EV_IP = pot breaks.
    pub valid: f32,
    /// Equity vs opponent reach range (NaN -> null in JSON).
    pub eq: Option<f32>,
    /// EV over giving up this pot, in bb (prize-equivalent bb for ICM).
    /// With three players the fold can depend on the hand. Without a
    /// fold decision the other live players are equally likely winners.
    pub ev: Option<f32>,
    /// Acting player only: average strategy per action.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strategy: Option<Vec<f32>>,
    /// Acting player only: EV per action.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evs: Option<Vec<Option<f32>>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlayerView {
    pub hands: Vec<HandView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeView {
    pub node_type: String,
    pub street: u8,
    pub board: Vec<String>,
    pub pot: f64,
    pub put: [f64; 2],
    pub player: Option<u8>,
    pub actions: Vec<ActionView>,
    /// Chance nodes: cards that can come next.
    pub available_cards: Option<Vec<String>>,
    pub players: [PlayerView; 2],
    pub locked: bool,
    /// A least-exploitable fit running at this node (target, progress).
    pub fit: Option<crate::fit::FitView>,
    /// One entry per node along the path, plus the current node (chosen=None).
    pub history: Vec<HistoryStep>,
}

/// Per-hand best-response data for the exploit ("max exploit") view.
#[derive(Debug, Clone, Serialize)]
pub struct ExploitHandView {
    pub combo: String,
    pub c1: u8,
    pub c2: u8,
    pub weight: f32,
    pub reach: f32,
    /// Card-removal-adjusted opponent reach mass (the per-hand EV normalizer).
    /// Aggregates of br_ev/cur_ev/gain/evs must weight by reach x valid, same
    /// convention as `HandView::valid`.
    pub valid: f32,
    /// EV of best-responding from here on, on the same basis as `HandView::ev`.
    pub br_ev: Option<f32>,
    /// EV of the current average strategy (same convention).
    pub cur_ev: Option<f32>,
    /// br_ev - cur_ev: what this hand gains by max-exploiting.
    pub gain: Option<f32>,
    /// Exploiter-to-act nodes only: the best response (one-hot, ties split;
    /// the lock itself at locked nodes, where deviating is not allowed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub br_strategy: Option<Vec<f32>>,
    /// Exploiter-to-act nodes only: EV per action under BR continuation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evs: Option<Vec<Option<f32>>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExploitView {
    pub node_type: String,
    pub exploiter: u8,
    /// Actor at this node (action nodes only).
    pub player: Option<u8>,
    pub actions: Vec<ActionView>,
    pub locked: bool,
    pub hands: Vec<ExploitHandView>,
    /// Reach x valid weighted average EV under best response / current
    /// strategy, and the difference — the headline "how exploitable
    /// is this node". Same weighting as every other range-average EV, so the
    /// levels line up with the strategy-mode EVs at the same node.
    pub avg_br_ev: Option<f32>,
    pub avg_cur_ev: Option<f32>,
    pub avg_gain: Option<f32>,
}

/// One stop along the walked line, for the action-history bar.
#[derive(Debug, Clone, Serialize)]
pub struct HistoryStep {
    /// "action" | "card" | "terminal"
    pub kind: String,
    pub player: Option<u8>,
    /// Actor's remaining stack when this node is reached.
    pub stack: f64,
    pub pot: f64,
    pub street: u8,
    pub actions: Vec<ActionView>,
    /// Index of the action taken from here (None for the current node).
    pub chosen: Option<usize>,
    /// Card dealt at this step (card steps only; None = not yet picked).
    pub card: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunoutRow {
    pub card: String,
    /// Action frequencies at the action node following this card (empty for
    /// all-in runouts with no further action).
    pub freqs: Vec<f32>,
    /// Average equity for [OOP, IP] on this runout.
    pub eq: [Option<f32>; 2],
    /// Reach × valid weighted EV for [OOP, IP], as in `HandView::ev`.
    pub ev: [Option<f32>; 2],
}

#[derive(Debug, Clone, Serialize)]
pub struct RunoutsReport {
    pub actions: Vec<ActionView>,
    pub player: Option<u8>,
    /// Chip pot at the runout nodes, the same for every card.
    /// Only a denominator for EQR in a chip EV game.
    pub pot: f64,
    pub rows: Vec<RunoutRow>,
}

/// `combo_to_string` without its helper strings: a view names hundreds of
/// hands.
fn combo_name(c1: Card, c2: Card) -> String {
    // the higher card number is the higher rank, or the higher suit of a pair
    let mut name = String::with_capacity(4);
    for c in [c1.max(c2), c1.min(c2)] {
        name.push(RANK_CHARS[rank(c) as usize]);
        name.push(SUIT_CHARS[suit(c) as usize]);
    }
    name
}

pub struct Walk {
    pub node_idx: u32,
    pub reach: [Vec<f32>; 2],
    pub dealt: Dealt,
}

impl Solver {
    /// What p ends with on giving up the pot, in the same units as the CFVs.
    /// The loss depends only on p's contribution, even when p cannot fold.
    /// A seven-deuce prize comes on top, hand by hand: `Spot::prize_given_up`.
    pub(crate) fn given_up(&self, idx: u32, p: usize) -> f64 {
        let i = idx as usize;
        match &self.spot.icm {
            Some(pay) => pay.lose[p][i] as f64, // includes side games
            None => -self.spot.tree.nodes[i].put[p],
        }
    }

    /// Convert a CFV to EV over giving up. Match `fold_cfv`'s f32 rounding
    /// before subtracting so Fold is exactly +0 even for fractional ranges.
    /// The result takes hand i's CFV for `reach_o`, i, and i's mass there.
    pub(crate) fn display_ev(
        &self,
        idx: u32,
        p: usize,
        reach_o: &[f32],
    ) -> impl Fn(f32, usize, f64) -> f64 {
        let loss = self.given_up(idx, p);
        let priced = self.spot.icm.is_some();
        let prize = self.spot.prize_given_up(p, reach_o);
        move |cfv, i, mass| match &prize {
            // the pot's part in f32, as the terminal has it
            Some(prize) => {
                let pot = (loss as f32 as f64 * mass) as f32;
                (cfv as f64 - (pot + prize[i]) as f64) / mass
            }
            None if priced => (cfv as f64 - (loss * mass) as f32 as f64) / mass,
            None => cfv as f64 / mass - loss,
        }
    }

    /// Walk a path from the root, multiplying strategy reach along the way.
    pub fn walk_path(&self, path: &[PathStep]) -> Result<Walk, String> {
        let spot = &*self.spot;
        let mut node_idx = 0u32;
        let mut reach = [spot.weights[0].clone(), spot.weights[1].clone()];
        let mut dealt = Dealt::default();
        for step in path {
            let node = &spot.tree.nodes[node_idx as usize];
            match (node.kind, step) {
                (KIND_ACTION, PathStep::Action { index }) => {
                    let na = node.num_children as usize;
                    if *index >= na {
                        return Err(format!("action index {index} out of range"));
                    }
                    let p = node.player as usize;
                    let nh = spot.hands[p].len();
                    let sigma = self.average_strategy(node_idx, node);
                    for i in 0..nh {
                        reach[p][i] *= sigma[index * nh + i];
                    }
                    node_idx = spot.tree.children[node.children_start as usize + index];
                }
                (KIND_CHANCE, PathStep::Card { card }) => {
                    let c = card_from_str(card)?;
                    let child = spot.tree.children[node.children_start as usize + c as usize];
                    if child == SENTINEL || dealt.contains(c) {
                        return Err(format!("card {card} not available here"));
                    }
                    let cm = card_mask(c);
                    for p in 0..2 {
                        for (i, h) in spot.hands[p].iter().enumerate() {
                            if h.mask & cm != 0 {
                                reach[p][i] = 0.0;
                            }
                        }
                    }
                    dealt = dealt.push(c);
                    node_idx = child;
                }
                _ => return Err("path step does not match node type".to_string()),
            }
        }
        Ok(Walk {
            node_idx,
            reach,
            dealt,
        })
    }

    /// The node a path leads to: `walk_path` without the reaches.
    fn node_at(&self, path: &[PathStep]) -> Option<u32> {
        let tree = &self.spot.tree;
        let mut dealt = Dealt::default();
        path.iter().try_fold(0u32, |at, step| {
            let node = &tree.nodes[at as usize];
            let slot = match (node.kind, step) {
                (KIND_ACTION, PathStep::Action { index })
                    if *index < node.num_children as usize =>
                {
                    *index
                }
                (KIND_CHANCE, PathStep::Card { card }) => {
                    let c = card_from_str(card).ok().filter(|&c| !dealt.contains(c))?;
                    dealt = dealt.push(c);
                    c as usize
                }
                _ => return None,
            };
            let child = tree.children[node.children_start as usize + slot];
            (child != SENTINEL).then_some(child)
        })
    }

    /// Labeled views of an action node's actions (empty for other node kinds).
    pub(crate) fn action_views(&self, node_idx: u32) -> Vec<ActionView> {
        let node = &self.spot.tree.nodes[node_idx as usize];
        if node.kind != KIND_ACTION {
            return Vec::new();
        }
        (0..node.num_children as usize)
            .map(|a| self.action_view(node, a))
            .collect()
    }

    /// Action `a` of the decision `node`.
    pub(crate) fn action_view(&self, node: &crate::tree::Node, a: usize) -> ActionView {
        let spot = &*self.spot;
        let pot = node.put[0] + node.put[1];
        let me = node.player as usize;
        let action = spot.tree.actions[node.actions_start as usize + a];
        // An aggressive action is all-in iff the child node leaves the
        // actor with no stack behind.
        let all_in = match action {
            Action::Bet(_) | Action::Raise(_) => {
                let child_idx = spot.tree.children[node.children_start as usize + a];
                let child = &spot.tree.nodes[child_idx as usize];
                let stack_after = spot.tree.config.effective_stack
                    - (child.put[me] - spot.tree.config.starting_pot / 2.0);
                stack_after.abs() < 1e-6
            }
            _ => false,
        };
        ActionView {
            label: action.label(pot, all_in),
            kind: match action {
                Action::Fold => "fold",
                Action::Check => "check",
                Action::Call(_) => "call",
                Action::Bet(_) => "bet",
                Action::Raise(_) => "raise",
            }
            .to_string(),
            amount: match action {
                Action::Call(x) | Action::Bet(x) | Action::Raise(x) => x,
                _ => 0.0,
            },
        }
    }

    /// One HistoryStep per node along the path, plus the current node.
    pub(crate) fn build_history(&self, path: &[PathStep]) -> Result<Vec<HistoryStep>, String> {
        let spot = &*self.spot;
        let config = &spot.tree.config;
        let stack_of = |node: &crate::tree::Node, p: usize| {
            config.effective_stack - (node.put[p] - config.starting_pot / 2.0)
        };
        let mut history = Vec::with_capacity(path.len() + 1);
        let mut idx = 0u32;
        for step in path {
            let node = &spot.tree.nodes[idx as usize];
            match (node.kind, step) {
                (KIND_ACTION, PathStep::Action { index }) => {
                    history.push(HistoryStep {
                        kind: "action".to_string(),
                        player: Some(node.player),
                        stack: stack_of(node, node.player as usize),
                        pot: node.put[0] + node.put[1],
                        street: node.street,
                        actions: self.action_views(idx),
                        chosen: Some(*index),
                        card: None,
                    });
                    idx = spot.tree.children[node.children_start as usize + *index];
                }
                (KIND_CHANCE, PathStep::Card { card }) => {
                    let c = card_from_str(card)?;
                    history.push(HistoryStep {
                        kind: "card".to_string(),
                        player: None,
                        stack: 0.0,
                        pot: node.put[0] + node.put[1],
                        street: node.street,
                        actions: Vec::new(),
                        chosen: None,
                        card: Some(card_to_string(c)),
                    });
                    idx = spot.tree.children[node.children_start as usize + c as usize];
                }
                _ => return Err("path step does not match node type".to_string()),
            }
        }
        let node = &spot.tree.nodes[idx as usize];
        history.push(HistoryStep {
            kind: match node.kind {
                KIND_ACTION => "action",
                KIND_CHANCE => "card",
                _ => "terminal",
            }
            .to_string(),
            player: if node.kind == KIND_ACTION {
                Some(node.player)
            } else {
                None
            },
            stack: if node.kind == KIND_ACTION {
                stack_of(node, node.player as usize)
            } else {
                0.0
            },
            pot: node.put[0] + node.put[1],
            street: node.street,
            actions: self.action_views(idx),
            chosen: None,
            card: None,
        });
        Ok(history)
    }

    /// Compatible opponent reach sum for each of p's hands (normalizer for EVs).
    pub(crate) fn valid_opp_sum(&self, p: usize, reach_o: &[f32]) -> Vec<f64> {
        let spot = &*self.spot;
        let mut t = 0f64;
        let mut s = [0f64; 52];
        for (j, h) in spot.hands[1 - p].iter().enumerate() {
            let r = reach_o[j] as f64;
            t += r;
            s[h.c1 as usize] += r;
            s[h.c2 as usize] += r;
        }
        spot.hands[p]
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let same = spot.same_combo[p][i];
                let same_r = if same != SENTINEL {
                    reach_o[same as usize] as f64
                } else {
                    0.0
                };
                t - s[h.c1 as usize] - s[h.c2 as usize] + same_r
            })
            .collect()
    }

    pub fn node_view(&self, path: &[PathStep]) -> Result<NodeView, String> {
        let spot = &*self.spot;
        let walk = self.walk_path(path)?;
        let node = &spot.tree.nodes[walk.node_idx as usize];
        let mut board: Vec<String> = spot.board.iter().map(|&c| card_to_string(c)).collect();
        for &c in walk.dealt.cards.iter().take(walk.dealt.len as usize) {
            board.push(card_to_string(c));
        }
        let pot = node.put[0] + node.put[1];

        let node_type = match node.kind {
            KIND_ACTION => "action",
            KIND_CHANCE => "chance",
            KIND_TERM_FOLD => "terminal_fold",
            KIND_TERM_SHOWDOWN => "terminal_showdown",
            _ => "?",
        }
        .to_string();

        let actions = self.action_views(walk.node_idx);

        let available_cards = if node.kind == KIND_CHANCE {
            let mut v = Vec::new();
            for c in 0..52u8 {
                let child = spot.tree.children[node.children_start as usize + c as usize];
                if child != SENTINEL && !walk.dealt.contains(c) {
                    v.push(card_to_string(c));
                }
            }
            Some(v)
        } else {
            None
        };

        // Per-player hand data. The values come from the average-strategy walk
        // below this node: the actor's for each action, the other player's
        // for all of them together.
        let actor = (node.kind == KIND_ACTION).then_some(node.player as usize);
        let sigma = actor.map(|_| self.average_strategy(walk.node_idx, node));
        let next: Vec<(u32, [Vec<f32>; 2])> = match (actor, &sigma) {
            (Some(x), Some(sigma)) => sigma
                .chunks(spot.hands[x].len())
                .enumerate()
                .map(|(a, plays)| {
                    let mut reach = walk.reach.clone();
                    for (r, s) in reach[x].iter_mut().zip(plays) {
                        *r *= s;
                    }
                    let child = spot.tree.children[node.children_start as usize + a];
                    (child, reach)
                })
                .collect(),
            _ => vec![(walk.node_idx, walk.reach.clone())],
        };
        let lines: Vec<values::Line> = next
            .iter()
            .map(|(node, [oop, ip])| values::Line {
                node: *node,
                reach: [oop, ip],
                want: [true; 2],
            })
            .collect();
        let value = || self.values(&lines, None, walk.dealt);
        let equity = |p: usize| self.equity(p, &walk.reach[1 - p], walk.dealt);
        let (values, eq) = if spot.board.len() + (walk.dealt.len as usize) < 5 {
            let (values, eq) = rayon::join(value, || rayon::join(|| equity(0), || equity(1)));
            (values, [eq.0, eq.1])
        } else {
            (value(), [equity(0), equity(1)]) // quicker than calling for help
        };

        let locked_here = self.locks.contains_key(&walk.node_idx);
        let mut players: Vec<PlayerView> = Vec::with_capacity(2);
        for (p, eq) in eq.iter().enumerate() {
            let nh = spot.hands[p].len();
            let reach_o = &walk.reach[1 - p];
            let valid = self.valid_opp_sum(p, reach_o);
            let display = self.display_ev(walk.node_idx, p, reach_o);
            // what several actions are worth to the other player adds up, one
            // alone hands its value on, as in `traverse_avg`
            let cfv = |i: usize| match &values[..] {
                [value] if !locked_here => value[p][i],
                _ => values.iter().fold(0f32, |sum, value| sum + value[p][i]),
            };
            let hands = (0..nh)
                .map(|i| {
                    let h = &spot.hands[p][i];
                    let met = valid[i] > 1e-9;
                    let ev_of = |cfv: f32| display(cfv, i, valid[i]);
                    let (ev, strategy, evs) = match &sigma {
                        Some(sigma) if actor == Some(p) => {
                            let strategy: Vec<f32> =
                                sigma.iter().skip(i).step_by(nh).copied().collect();
                            let mut total = 0f64;
                            let evs = values.iter().zip(&strategy).map(|(cfv, &s)| {
                                met.then(|| {
                                    let ev = ev_of(cfv[p][i]);
                                    total += s as f64 * ev;
                                    ev as f32
                                })
                            });
                            let evs: Vec<Option<f32>> = evs.collect();
                            (met.then_some(total as f32), Some(strategy), Some(evs))
                        }
                        _ => (met.then(|| ev_of(cfv(i)) as f32), None, None),
                    };
                    HandView {
                        combo: combo_name(h.c1, h.c2),
                        c1: h.c1,
                        c2: h.c2,
                        weight: h.weight,
                        reach: walk.reach[p][i],
                        valid: valid[i] as f32,
                        eq: if eq[i].is_nan() { None } else { Some(eq[i]) },
                        ev,
                        strategy,
                        evs,
                    }
                })
                .collect();
            players.push(PlayerView { hands });
        }

        let players: [PlayerView; 2] = players.try_into().map_err(|_| "internal".to_string())?;
        // locks and fits live on the orbit representative's node
        let solved_at = || {
            let canon = self.canonical_path(path);
            self.node_at(&canon).unwrap_or(walk.node_idx)
        };

        Ok(NodeView {
            node_type,
            street: node.street,
            board,
            pot,
            put: node.put,
            player: if node.kind == KIND_ACTION {
                Some(node.player)
            } else {
                None
            },
            actions,
            available_cards,
            players,
            locked: !self.locks.is_empty() && self.locks.contains_key(&solved_at()),
            fit: if self.has_fits() {
                self.fit_view_at(solved_at())
            } else {
                None
            },
            history: self.build_history(path)?,
        })
    }

    /// How the player to act at `path` splits the range they bring there
    /// between their actions, by reach, counting only the hands that hold
    /// none of the `dead` cards: what a player who is looking at those cards
    /// can expect of the other. The node's actions and one share per action;
    /// empty where nobody acts, or where no hand is left. The walk and one
    /// read of the strategy, no values: cheap beside `node_view`.
    pub fn action_shares(
        &self,
        path: &[PathStep],
        dead: &[u8],
    ) -> Result<(Vec<ActionView>, Vec<f64>), String> {
        let spot = &*self.spot;
        let walk = self.walk_path(path)?;
        let node = &spot.tree.nodes[walk.node_idx as usize];
        if node.kind != KIND_ACTION {
            return Ok((Vec::new(), Vec::new()));
        }
        let (p, na) = (node.player as usize, node.num_children as usize);
        let nh = spot.hands[p].len();
        let dead = dead.iter().fold(0u64, |m, &c| m | card_mask(c));
        let sigma = self.average_strategy(walk.node_idx, node);
        let (mut sums, mut all) = (vec![0f64; na], 0f64);
        for (i, h) in spot.hands[p].iter().enumerate() {
            let r = walk.reach[p][i] as f64;
            if h.mask & dead != 0 || r <= 0.0 {
                continue;
            }
            all += r;
            for (a, sum) in sums.iter_mut().enumerate() {
                *sum += r * sigma[a * nh + i] as f64;
            }
        }
        if all <= 1e-12 {
            return Ok((Vec::new(), Vec::new()));
        }
        for sum in &mut sums {
            *sum /= all;
        }
        Ok((self.action_views(walk.node_idx), sums))
    }

    /// Map every card step to its suit-isomorphism orbit representative, so
    /// operations land on the branch CFR actually traverses.
    pub fn canonical_path(&self, path: &[PathStep]) -> Vec<PathStep> {
        self.canonical_path_with_perm(path).0
    }

    /// Canonicalize card steps to orbit representatives, tracking the COMPOSED
    /// suit permutation that maps the browsed branch onto the canonical one.
    /// Later steps must canonicalize the already-permuted card (not the
    /// original), mirroring exactly how `symmetrize` nests `copy_branch` per
    /// street; the greedy strictly-less scan below matches its tie-breaking.
    /// The returned suit map lets callers translate hand identities between
    /// the browsed branch and the canonical one (identity when nothing moved).
    pub fn canonical_path_with_perm(&self, path: &[PathStep]) -> (Vec<PathStep>, [u8; 4]) {
        let mut composed: [u8; 4] = [0, 1, 2, 3];
        if !self.use_isomorphism || self.spot.suit_perms.len() < 2 {
            return (path.to_vec(), composed);
        }
        let mut dealt = Dealt::default();
        let out = path
            .iter()
            .map(|s| match s {
                PathStep::Card { card } => match card_from_str(card) {
                    // a third card step cannot be canonicalized (Dealt holds
                    // turn + river only) — leave it for walk_path to reject
                    // instead of indexing past the 2-slot buffer
                    Ok(_) if dealt.len as usize >= dealt.cards.len() => s.clone(),
                    Ok(c) => {
                        // the card as CFR sees it on the canonical branch so far
                        let cm = crate::cards::permute_card(c, &composed);
                        let valid = self.spot.perms_fixing(&dealt);
                        let mut rep = cm;
                        let mut k_rep = None;
                        for &k in &valid {
                            let pc = crate::cards::permute_card(cm, &self.spot.suit_perms[k]);
                            if pc < rep {
                                rep = pc;
                                k_rep = Some(k);
                            }
                        }
                        if let Some(k) = k_rep {
                            let pm = &self.spot.suit_perms[k];
                            for s in composed.iter_mut() {
                                *s = pm[*s as usize];
                            }
                        }
                        dealt = dealt.push(rep);
                        PathStep::Card {
                            card: card_to_string(rep),
                        }
                    }
                    Err(_) => s.clone(),
                },
                a => a.clone(),
            })
            .collect();
        (out, composed)
    }

    /// Lock a node's strategy. Each mode recomputes the locked strategy from a
    /// stable base, so re-applying with new values never compounds.
    pub fn lock_node(
        &mut self,
        path: &[PathStep],
        mode: LockMode,
        label: String,
    ) -> Result<(), String> {
        // lock the orbit representative: that's the branch the solver visits,
        // and the lock then applies to all isomorphic runouts at once
        let (canon, perm) = self.canonical_path_with_perm(path);
        let walk = self.walk_path(&canon)?;
        let node = &self.spot.tree.nodes[walk.node_idx as usize];
        if node.kind != KIND_ACTION {
            return Err("only action nodes can be locked".to_string());
        }
        let na = node.num_children as usize;
        let p = node.player as usize;
        let nh = self.spot.hands[p].len();

        let sigma = match mode {
            // Lock the solved (GTO) strategy exactly.
            LockMode::Freeze => {
                let mut s = vec![0f32; na * nh];
                self.solved_strategy_into(node, &mut s);
                s
            }
            // Rake the SOLVED strategy so the reach-weighted aggregate action
            // frequencies match the targets (must sum to ~1). Always from the
            // solved base, so re-locking is idempotent.
            LockMode::Range { freqs } => {
                let target = normalize_freqs(&freqs, na)?;
                let mut s = vec![0f32; na * nh];
                self.solved_strategy_into(node, &mut s);
                rake_to_target(&mut s, na, nh, &walk.reach[p], &target);
                s
            }
            // Least EV loss onto the targets, from the solved base and the
            // current per-hand action EVs; idempotent like Range.
            LockMode::Fit { freqs } => {
                let target = normalize_freqs(&freqs, na)?;
                self.quick_fit(&walk, &target).0
            }
            // Override specific hands' frequencies on top of the CURRENT
            // strategy (the lock if one exists, else solved). Absolute
            // assignment, so successive per-hand edits accumulate cleanly.
            LockMode::Hands { edits } => {
                let mut s = self.average_strategy(walk.node_idx, node);
                let mut placed: Vec<(crate::cards::Card, crate::cards::Card, Vec<f32>)> =
                    Vec::new();
                for edit in &edits {
                    let target = normalize_freqs(&edit.freqs, na)?;
                    let combo = parse_cards(&edit.combo)?;
                    if combo.len() != 2 {
                        return Err(format!("expected a 2-card combo, got {:?}", edit.combo));
                    }
                    // the combo named by the user lives on the browsed branch;
                    // on the canonical branch it is the suit-permuted combo
                    let c1 = crate::cards::permute_card(combo[0], &perm);
                    let c2 = crate::cards::permute_card(combo[1], &perm);
                    let idx = self.spot.hands[p]
                        .iter()
                        .position(|h| (h.c1 == c1 && h.c2 == c2) || (h.c1 == c2 && h.c2 == c1))
                        .ok_or_else(|| {
                            format!(
                                "{} is not in {}'s range here",
                                edit.combo,
                                if p == 0 { "OOP" } else { "IP" }
                            )
                        })?;
                    for a in 0..na {
                        s[a * nh + idx] = target[a];
                    }
                    placed.push((c1, c2, target.clone()));
                }
                // Per-combo edits must respect the suit symmetry the traversal
                // exploits: chance_node visits one runout per suit orbit and
                // synthesizes its mirrors from it, which is exact only if the
                // reach arriving there is invariant under the board's suit
                // permutations. An asymmetric lock (AcJc always bets, AhJh
                // doesn't, on a c<->h symmetric board) would silently corrupt
                // every mirrored branch's regrets, EVs and exploitability —
                // refuse it and name the missing mirror.
                if self.use_isomorphism && self.spot.suit_perms.len() > 1 {
                    let mut inv = [0u8; 4];
                    for (i, &q) in perm.iter().enumerate() {
                        inv[q as usize] = i as u8;
                    }
                    let shown = |c1: crate::cards::Card, c2: crate::cards::Card| {
                        format!(
                            "{}{}",
                            card_to_string(crate::cards::permute_card(c1, &inv)),
                            card_to_string(crate::cards::permute_card(c2, &inv))
                        )
                    };
                    for &k in &self.spot.perms_fixing(&walk.dealt) {
                        let pm = &self.spot.suit_perms[k];
                        if *pm == [0, 1, 2, 3] {
                            continue;
                        }
                        for (c1, c2, freqs) in &placed {
                            let m1 = crate::cards::permute_card(*c1, pm);
                            let m2 = crate::cards::permute_card(*c2, pm);
                            if (m1 == *c1 && m2 == *c2) || (m1 == *c2 && m2 == *c1) {
                                continue; // the combo is its own mirror
                            }
                            let covered = placed.iter().any(|(d1, d2, f)| {
                                ((*d1 == m1 && *d2 == m2) || (*d1 == m2 && *d2 == m1))
                                    && f.iter().zip(freqs).all(|(a, b)| (a - b).abs() < 1e-4)
                            });
                            if !covered {
                                return Err(format!(
                                    "per-hand lock breaks the suit symmetry the solver uses on this board: \
                                     {} is mirrored by {} — lock the mirror to the same frequencies too \
                                     (or solve with isomorphism off, SOLVER_ISO=0)",
                                    shown(*c1, *c2),
                                    shown(m1, m2)
                                ));
                            }
                        }
                    }
                }
                s
            }
        };

        self.put_lock(walk.node_idx, sigma, label);
        if self.model.is_some() && self.read_villain().is_none() {
            self.model = None;
        }
        // locks live outside the arenas: isomorphic siblings only see them
        // once ensure_symmetric re-materializes the branch copies
        self.mark_sym_dirty();
        Ok(())
    }

    pub fn unlock_node(&mut self, path: &[PathStep]) -> Result<bool, String> {
        let path = &self.canonical_path(path);
        let walk = self.walk_path(path)?;
        let removed = self.take_lock(walk.node_idx) | self.fits.remove(&walk.node_idx).is_some();
        if removed {
            if self.model.is_some() && self.read_villain().is_none() {
                self.model = None;
            }
            self.mark_sym_dirty();
        }
        Ok(removed)
    }

    pub fn clear_locks(&mut self) {
        self.model = None;
        self.fits.clear();
        if !self.locks.is_empty() {
            self.mark_sym_dirty();
        }
        let mut keys: Vec<u32> = self
            .locks
            .keys()
            .chain(self.lock_labels.keys())
            .copied()
            .collect();
        keys.sort_unstable();
        keys.dedup();
        for k in keys {
            self.take_lock(k);
        }
    }

    pub fn list_locks(&self) -> Vec<String> {
        let mut v: Vec<String> = self.lock_labels.values().cloned().collect();
        v.sort();
        v
    }

    /// Best-response ("max exploit") view at a node: what each of the
    /// exploiter's hands gains by deviating to a true best response against
    /// the opponent's CURRENT strategy — locks included, which is the point:
    /// lock villain to a pool tendency, then read off what beats it. The
    /// exploiter's own locked nodes are constraints the best responder cannot
    /// deviate at (mirroring `br_into`). The path is canonicalized and the
    /// per-hand results mapped back through the suit permutation, so browsing
    /// an isomorphic runout reports the browsed branch's own combos.
    pub fn exploit_view(&self, path: &[PathStep], p: usize) -> Result<ExploitView, String> {
        if p > 1 {
            return Err("exploiter must be 0 (OOP) or 1 (IP)".to_string());
        }
        let spot = &*self.spot;
        let (canon, perm) = self.canonical_path_with_perm(path);
        let walk = self.walk_path(&canon)?;
        let node = &spot.tree.nodes[walk.node_idx as usize];
        let nh = spot.hands[p].len();
        let reach_o = &walk.reach[1 - p];
        let valid = self.valid_opp_sum(p, reach_o);

        // canonical-branch hand index for each browsed-branch hand
        // (identity table when the path needed no remapping)
        let k = spot
            .suit_perms
            .iter()
            .position(|pm| *pm == perm)
            .unwrap_or(0);
        let tbl = &spot.hand_perm[p][k];

        let is_actor = node.kind == KIND_ACTION && node.player as usize == p;
        let na = if node.kind == KIND_ACTION {
            node.num_children as usize
        } else {
            0
        };
        let fitted = if is_actor && !self.fits.is_empty() && self.fits.contains_key(&walk.node_idx)
        {
            let mut s = vec![0f32; na * nh];
            self.solved_strategy_into(node, &mut s);
            Some(s)
        } else {
            None
        };
        let lock = self.locks.get(&walk.node_idx).or(fitted.as_ref());

        // Per-action BR continuation values at actor nodes, then the per-hand
        // BR value here (argmax, or the lock-weighted sum when constrained).
        let line = |node: u32| values::Line {
            node,
            reach: [&walk.reach[0], &walk.reach[1]],
            want: [p == 0, p == 1],
        };
        let next: Vec<values::Line> = if is_actor {
            let children = &spot.tree.children[node.children_start as usize..][..na];
            children.iter().map(|&child| line(child)).collect()
        } else {
            vec![line(walk.node_idx)]
        };
        let mut acfv: Vec<Vec<f32>> = self
            .values(&next, Some(p), walk.dealt)
            .into_iter()
            .map(|mut value| std::mem::take(&mut value[p]))
            .collect();
        let br_cfv: Vec<f32> = if is_actor {
            (0..nh)
                .map(|i| match lock {
                    Some(l) => (0..na).map(|a| l[a * nh + i] * acfv[a][i]).sum(),
                    None => (0..na)
                        .map(|a| acfv[a][i])
                        .fold(f32::NEG_INFINITY, f32::max),
                })
                .collect()
        } else {
            acfv.swap_remove(0)
        };
        let cur = self.values(&[line(walk.node_idx)], None, walk.dealt);
        let cur_cfv = &cur[0][p];

        let display = self.display_ev(walk.node_idx, p, reach_o);
        let ev_of =
            |cfv: f32, i: usize| (valid[i] > 1e-9).then(|| display(cfv, i, valid[i]) as f32);

        let hands: Vec<ExploitHandView> = (0..nh)
            .map(|i| {
                let h = &spot.hands[p][i];
                let j = tbl[i] as usize;
                let br_ev = ev_of(br_cfv[j], j);
                let cur_ev = ev_of(cur_cfv[j], j);
                let gain = match (br_ev, cur_ev) {
                    (Some(b), Some(c)) => Some(b - c),
                    _ => None,
                };
                let (br_strategy, evs) = if is_actor {
                    let strat: Vec<f32> = match lock {
                        Some(l) => (0..na).map(|a| l[a * nh + j]).collect(),
                        None => {
                            let m = (0..na)
                                .map(|a| acfv[a][j])
                                .fold(f32::NEG_INFINITY, f32::max);
                            let eps = (m.abs() * 1e-5).max(1e-5);
                            let win: Vec<bool> = (0..na).map(|a| m - acfv[a][j] <= eps).collect();
                            let w = win.iter().filter(|&&x| x).count().max(1) as f32;
                            (0..na)
                                .map(|a| if win[a] { 1.0 / w } else { 0.0 })
                                .collect()
                        }
                    };
                    let evs = (0..na).map(|a| ev_of(acfv[a][j], j)).collect();
                    (Some(strat), Some(evs))
                } else {
                    (None, None)
                };
                ExploitHandView {
                    combo: combo_name(h.c1, h.c2),
                    c1: h.c1,
                    c2: h.c2,
                    weight: h.weight,
                    reach: walk.reach[p][j],
                    valid: valid[j] as f32,
                    br_ev,
                    cur_ev,
                    gain,
                    br_strategy,
                    evs,
                }
            })
            .collect();

        // Banner averages weight by reach x valid: per-hand EVs are
        // normalized by valid, so only this weighting aggregates them back to
        // a true range EV (the reach x valid convention used everywhere else).
        let mut wsum = 0f64;
        let (mut b, mut c) = (0f64, 0f64);
        for h in &hands {
            if let (Some(be), Some(ce)) = (h.br_ev, h.cur_ev) {
                let w = h.reach as f64 * h.valid as f64;
                if w > 0.0 {
                    wsum += w;
                    b += w * be as f64;
                    c += w * ce as f64;
                }
            }
        }
        let (avg_br_ev, avg_cur_ev, avg_gain) = if wsum > 1e-12 {
            (
                Some((b / wsum) as f32),
                Some((c / wsum) as f32),
                Some(((b - c) / wsum) as f32),
            )
        } else {
            (None, None, None)
        };

        Ok(ExploitView {
            node_type: match node.kind {
                KIND_ACTION => "action",
                KIND_CHANCE => "chance",
                KIND_TERM_FOLD => "terminal_fold",
                KIND_TERM_SHOWDOWN => "terminal_showdown",
                _ => "?",
            }
            .to_string(),
            exploiter: p as u8,
            player: if node.kind == KIND_ACTION {
                Some(node.player)
            } else {
                None
            },
            actions: self.action_views(walk.node_idx),
            locked: self.locks.contains_key(&walk.node_idx)
                || self.fits.contains_key(&walk.node_idx),
            hands,
            avg_br_ev,
            avg_cur_ev,
            avg_gain,
        })
    }

    /// Per-card strategy/equity overview at a chance node.
    pub fn runouts(&self, path: &[PathStep]) -> Result<RunoutsReport, String> {
        let spot = &*self.spot;
        let walk = self.walk_path(path)?;
        let node = &spot.tree.nodes[walk.node_idx as usize];
        if node.kind != KIND_CHANCE {
            return Err("runouts report requires a chance (card) node".to_string());
        }
        let child = |c: u8| spot.tree.children[node.children_start as usize + c as usize];
        let cards: Vec<u8> = (0..52u8)
            .rev()
            .filter(|&c| child(c) != SENTINEL && !walk.dealt.contains(c))
            .collect();
        // the next decision, if one follows, is the same whatever the card
        let next = |&c: &u8| &spot.tree.nodes[child(c) as usize];
        let acts = |c: &u8| next(c).kind == KIND_ACTION;
        let first = cards.iter().find(|c| acts(c));
        let actions = first.map_or_else(Vec::new, |&c| self.action_views(child(c)));
        let player = first.map(|c| next(c).player);
        let pot = cards
            .first()
            .map_or(0.0, |c| next(c).put[0] + next(c).put[1]);

        let row = |c: u8| {
            let child_idx = child(c);
            let child = &spot.tree.nodes[child_idx as usize];
            let dealt2 = walk.dealt.push(c);
            let cm = card_mask(c);
            // filter reach for both players
            let mut reach = [walk.reach[0].clone(), walk.reach[1].clone()];
            for p in 0..2 {
                for (i, h) in spot.hands[p].iter().enumerate() {
                    if h.mask & cm != 0 {
                        reach[p][i] = 0.0;
                    }
                }
            }
            let mut freqs: Vec<f32> = Vec::new();
            if child.kind == KIND_ACTION {
                let p = child.player as usize;
                let na = child.num_children as usize;
                let nh = spot.hands[p].len();
                let sigma = self.average_strategy(child_idx, child);
                let mut total = 0f64;
                let mut sums = vec![0f64; na];
                for i in 0..nh {
                    let r = reach[p][i] as f64;
                    total += r;
                    for a in 0..na {
                        sums[a] += r * sigma[a * nh + i] as f64;
                    }
                }
                freqs = sums
                    .iter()
                    .map(|&s| {
                        if total > 1e-12 {
                            (s / total) as f32
                        } else {
                            0.0
                        }
                    })
                    .collect();
            }
            let line = values::Line {
                node: child_idx,
                reach: [&reach[0], &reach[1]],
                want: [true; 2],
            };
            let cfv = &self.values(&[line], None, dealt2)[0];
            // As in node_view, average over the mass of compatible pairs.
            let mut eq_avg: [Option<f32>; 2] = [None, None];
            let mut ev_avg: [Option<f32>; 2] = [None, None];
            for p in 0..2 {
                let valid = self.valid_opp_sum(p, &reach[1 - p]);
                let eq = self.equity(p, &reach[1 - p], dealt2);
                let mut n = 0f64;
                let mut d = 0f64;
                for (i, &e) in eq.iter().enumerate() {
                    if !e.is_nan() {
                        let w = reach[p][i] as f64 * valid[i];
                        n += w * e as f64;
                        d += w;
                    }
                }
                eq_avg[p] = if d > 1e-12 {
                    Some((n / d) as f32)
                } else {
                    None
                };
                let display = self.display_ev(child_idx, p, &reach[1 - p]);
                let (mut n, mut d) = (0f64, 0f64);
                for i in 0..spot.hands[p].len() {
                    if valid[i] > 1e-9 && reach[p][i] > 0.0 {
                        let ev = display(cfv[p][i], i, valid[i]);
                        let w = reach[p][i] as f64 * valid[i];
                        n += w * ev;
                        d += w;
                    }
                }
                ev_avg[p] = if d > 1e-12 {
                    Some((n / d) as f32)
                } else {
                    None
                };
            }
            RunoutRow {
                card: card_to_string(c),
                freqs,
                eq: eq_avg,
                ev: ev_avg,
            }
        };
        let rows: Vec<RunoutRow> = cards.into_par_iter().map(row).collect();
        Ok(RunoutsReport {
            actions,
            player,
            pot,
            rows,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::{Spot, SpotConfig},
        icm::postflop::PostflopIcm,
        seven_deuce::SevenDeucePrize,
        store::Storage,
        tree::{parse_sizes, StreetSizing, TreeConfig},
    };
    use std::sync::Arc;

    fn steps(path: &str) -> Vec<PathStep> {
        (path.split_whitespace())
            .map(|s| match s.parse() {
                Ok(index) => PathStep::Action { index },
                Err(_) => PathStep::Card { card: s.into() },
            })
            .collect()
    }

    /// `Solver::values` gives what the walks of `best_response.rs` give for
    /// one node and one player at a time, to the bit: whatever the pots pay,
    /// with locks, a fit, ranges that never get there and suits that are alike.
    #[test]
    fn values_are_those_of_the_single_walks() {
        type Change = fn(&mut TreeConfig);
        let icm: Change = |t| {
            t.icm = Some(PostflopIcm {
                payouts: vec![50.0, 30.0, 20.0],
                behind: Some(vec![16.0, 23.0]),
                others: vec![12.0, 25.0],
                field_groups: vec![],
                bounties: None,
            })
        };
        let side: Change = |t| t.side_gains = Some(vec![vec![4.0, -1.0], vec![-2.0, 0.5]]);
        let prize: Change = |t| {
            t.seven_deuce = Some(SevenDeucePrize {
                gain: 5.0,
                pay: 2.0,
                suited: true,
            })
        };
        let rake_and_rows: Change = |t| {
            (t.rake_pct, t.rake_cap) = (0.05, 1.5);
            t.single_action_rows = Some(true);
            t.oop[1].bet = Vec::new();
        };
        let spots: [(&str, Storage, Change); 5] = [
            ("Ks8h4d", Storage::Compressed, rake_and_rows),
            ("Kh9h5h", Storage::F32, icm),
            ("Ks8h4d2c", Storage::F32, prize),
            ("KsTs7s2s", Storage::Compressed, side),
            ("Ks8h4d2c7s", Storage::F32, icm),
        ];
        for (board, storage, change) in spots {
            let menu = || StreetSizing {
                bet: parse_sizes("50,a").unwrap(),
                raise: parse_sizes("60").unwrap(),
                ..Default::default()
            };
            let mut tree = TreeConfig {
                starting_pot: 10.0,
                effective_stack: 16.0,
                oop: [menu(), menu(), menu()],
                ip: [menu(), menu(), menu()],
                ..Default::default()
            };
            change(&mut tree);
            let spot = Spot::new(SpotConfig {
                board: board.into(),
                range_oop: "KK,AKs,KQ:0.4,88,A8s,72s".into(),
                range_ip: "AA,KQs,KJ:0.5,77,44:0.7,72o:0.3".into(),
                tree,
            });
            let mut s = Solver::with_storage(Arc::new(spot.unwrap()), storage);
            for _ in 0..3 {
                s.iterate();
            }
            // up to the river, whose card is on none of the boards
            let root = s.spot.board.len();
            let river = ["0 0 Jd 0 0 3s", "0 0 3s", ""][root - 3];
            // the first player always checks the river, a check is always bet,
            // and a bet of half the pot is on its way to a frequency
            let at = |more: &str| steps(&format!("{river} {more}"));
            let range = |freqs: &[f32]| LockMode::Range {
                freqs: freqs.to_vec(),
            };
            (s.lock_node(&at(""), range(&[1.0, 0.0, 0.0]), String::new())).unwrap();
            (s.lock_node(&at("0"), range(&[0.0, 0.3, 0.7]), String::new())).unwrap();
            s.lock_node(&at("0 1"), LockMode::Freeze, String::new())
                .unwrap();
            (s.add_fit(&at("1"), &[0.5, 0.3, 0.2], String::new())).unwrap();
            s.ensure_symmetric();

            let mut checked = 0;
            let mut seen = Vec::new();
            for path in ["", "0", "1", "1 1", "0 0", "0 0 3s", "0 0 Jd", river] {
                for more in ["", "0", "1", "1 0", "0 2 1"] {
                    let Ok(walk) = s.walk_path(&steps(&format!("{path} {more}"))) else {
                        continue;
                    };
                    if seen.contains(&walk.node_idx) {
                        continue;
                    }
                    seen.push(walk.node_idx);
                    let node = &s.spot.tree.nodes[walk.node_idx as usize];
                    let kids = &s.spot.tree.children[node.children_start as usize..];
                    let kids = match node.kind {
                        KIND_ACTION => &kids[..node.num_children as usize],
                        _ => &[],
                    };
                    let none = vec![0f32; walk.reach[1].len()];
                    let [oop, ip] = [&walk.reach[0][..], &walk.reach[1]];
                    let line = |node, ip, want| values::Line {
                        node,
                        reach: [oop, ip],
                        want,
                    };
                    let mut lines = vec![
                        line(walk.node_idx, ip, [true; 2]),
                        line(walk.node_idx, &none, [true; 2]),
                        line(walk.node_idx, ip, [false, true]),
                        line(walk.node_idx, ip, [true, false]),
                    ];
                    lines.extend(kids.iter().map(|&kid| line(kid, ip, [true; 2])));
                    for best in [None, Some(0), Some(1)] {
                        let got = s.values(&lines, best, walk.dealt);
                        for (line, got) in lines.iter().zip(&got) {
                            for p in (0..2).filter(|&p| line.want[p] && best.is_none_or(|b| b == p))
                            {
                                let (node, reach) = (line.node, line.reach[1 - p]);
                                let want = match best {
                                    Some(_) => s.traverse_br(node, p, reach, walk.dealt),
                                    None => s.traverse_avg(node, p, reach, walk.dealt),
                                };
                                assert!(want.iter().all(|x| x.is_finite()));
                                let same = |(a, b): (&f32, &f32)| a.to_bits() == b.to_bits();
                                assert!(
                                    got[p].len() == want.len()
                                        && got[p].iter().zip(&want).all(same),
                                    "{board} {path} {more} {best:?} {p}"
                                );
                                checked += 1;
                            }
                        }
                    }
                }
            }
            assert!(checked > 100, "{board}: only {checked} checked");
        }
    }

    /// The rake that takes four hands at a time gives the bits of the plain one.
    #[test]
    fn rake_is_the_plain_one_to_the_bit() {
        let mut seed = 1u64;
        let mut draw = |n: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        let mut different = 0;
        for round in 0..4000 {
            let (na, nh) = (1 + draw(6) as usize, 1 + draw(40) as usize);
            // a share: nothing, all, next to nothing or something between
            let share = |draw: &mut dyn FnMut(u64) -> u64| match draw(6) {
                0 => 0.0,
                1 => 1.0,
                2 => 1e-7 * draw(1000) as f32,
                _ => draw(65536) as f32 / 65535.0,
            };
            let mut sigma = vec![0f32; na * nh];
            for h in 0..nh {
                let plays: Vec<f32> = (0..na).map(|_| share(&mut draw)).collect();
                let all: f32 = plays.iter().sum();
                for (a, x) in plays.iter().enumerate() {
                    sigma[a * nh + h] = if all > 0.0 { x / all } else { 1.0 / na as f32 };
                }
            }
            let nobody = round % 50 == 0;
            let reach: Vec<f32> = (0..nh)
                .map(|_| if nobody { 0.0 } else { share(&mut draw) })
                .collect();
            let mut target: Vec<f32> = (0..na).map(|_| share(&mut draw)).collect();
            target[draw(na as u64) as usize] += 0.1;
            let all: f32 = target.iter().sum();
            target.iter_mut().for_each(|t| *t /= all);

            let mut plain = sigma.clone();
            rake_plain(&mut plain, na, nh, &reach, &target);
            different += usize::from(plain != sigma);
            rake_to_target(&mut sigma, na, nh, &reach, &target);
            assert!(sigma.iter().all(|x| x.is_finite()));
            let bits = |x: &[f32]| x.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
            assert_eq!(
                bits(&sigma),
                bits(&plain),
                "{na} actions, {nh} hands, to {target:?}"
            );
        }
        assert!(different > 3000, "only {different} rakes moved anything");
    }

    /// So do the sums it takes in every round, for shares and multipliers of
    /// all sizes: the last bits of those rarely show in what comes out.
    #[test]
    #[cfg(target_arch = "x86_64")]
    fn rake_sums_are_the_plain_ones_to_the_bit() {
        if !(std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma")) {
            return;
        }
        fn check<const K: usize>(draw: &mut dyn FnMut() -> f64) {
            let mut upto1 = |least: f64| 10f64.powf(least * draw());
            let hands: Vec<rake_wide::Four<K>> = (0..5)
                .map(|_| rake_wide::Four {
                    reach: [-6.0; 4].map(|least| upto1(least) as f32 as f64),
                    plays: [[-9.0; 4]; K].map(|p| p.map(|least| upto1(least) as f32 as f64)),
                })
                .collect();
            let m = [-100.0; K].map(&mut upto1);
            let mut plain = [0f64; K];
            for four in &hands {
                for h in 0..4 {
                    let plays = four.plays.map(|p| p[h]);
                    let all = (0..K).fold(0.0, |all, k| all + m[k] * plays[k]);
                    for k in 0..K {
                        plain[k] += four.reach[h] * m[k] * plays[k] / all;
                    }
                }
            }
            // SAFETY: the processor has AVX2 and FMA
            let wide = unsafe { rake_wide::shares(&hands, &m) };
            assert_eq!(wide.map(f64::to_bits), plain.map(f64::to_bits), "{m:?}");
        }
        let mut seed = 1u64;
        let mut draw = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        for _ in 0..3000 {
            check::<2>(&mut draw);
            check::<3>(&mut draw);
            check::<4>(&mut draw);
        }
    }

    /// A hand whose entire solved mass sits on zero-target actions can't be
    /// raked; it must be assigned the target distribution — never uniform
    /// over all actions, which would leak forbidden actions into the lock.
    #[test]
    fn rake_assigns_target_to_unrakeable_hands() {
        // 2 actions x 3 hands; hand 2 is pure on action 1 (the forbidden one)
        let mut sigma = vec![
            0.6, 0.3, 0.0, // action 0
            0.4, 0.7, 1.0, // action 1
        ];
        let reach = [1.0f32, 1.0, 1.0];
        let target = [1.0f32, 0.0];
        rake_to_target(&mut sigma, 2, 3, &reach, &target);
        for i in 0..3 {
            assert!(
                (sigma[i] - 1.0).abs() < 1e-6,
                "hand {i} action0 should be 1.0, got {}",
                sigma[i]
            );
            assert!(
                sigma[3 + i].abs() < 1e-6,
                "hand {i} action1 should be 0.0, got {}",
                sigma[3 + i]
            );
        }
    }

    /// Pure hands on an infeasible target (where non-pure mass cannot reach
    /// `target`) must stay pure: IPF multipliers must not underflow and
    /// overwrite pure hands with `target`.
    #[test]
    fn rake_preserves_pure_hands_on_infeasible_target() {
        for target in [[0.8f32, 0.2], [0.2, 0.8]] {
            // 2 actions (0 = Fold, 1 = Call) x 2 pure hands:
            // hand 0 is pure Fold [1, 0], hand 1 is pure Call [0, 1].
            let mut sigma = vec![
                1.0, 0.0, // action 0 (Fold)
                0.0, 1.0, // action 1 (Call)
            ];
            let reach = [1.0f32, 1.0];
            rake_to_target(&mut sigma, 2, 2, &reach, &target);
            assert!(
                (sigma[0] - 1.0).abs() < 1e-6 && sigma[2].abs() < 1e-6,
                "target {target:?}: pure Fold must never Call, got [{}, {}]",
                sigma[0],
                sigma[2]
            );
            assert!(
                sigma[1].abs() < 1e-6 && (sigma[3] - 1.0).abs() < 1e-6,
                "target {target:?}: pure Call must never Fold, got [{}, {}]",
                sigma[1],
                sigma[3]
            );

            // With a mixed hand whose mass still cannot satisfy 0.8:
            // pure hands stay pure while the mixed hand shifts toward target.
            let mut sigma3 = vec![
                1.0, 0.5, 0.0, // action 0
                0.0, 0.5, 1.0, // action 1
            ];
            let reach3 = [1.0f32, 1.0, 1.0];
            rake_to_target(&mut sigma3, 2, 3, &reach3, &target);
            assert!(
                (sigma3[0] - 1.0).abs() < 1e-6 && sigma3[3].abs() < 1e-6,
                "target {target:?}: pure hand 0 corrupted to [{}, {}]",
                sigma3[0],
                sigma3[3]
            );
            assert!(
                sigma3[2].abs() < 1e-6 && (sigma3[5] - 1.0).abs() < 1e-6,
                "target {target:?}: pure hand 2 corrupted to [{}, {}]",
                sigma3[2],
                sigma3[5]
            );
            if target[0] > target[1] {
                assert!(
                    sigma3[1] > 0.99,
                    "target {target:?}: mixed hand should shift to action 0, got {}",
                    sigma3[1]
                );
            } else {
                assert!(
                    sigma3[4] > 0.99,
                    "target {target:?}: mixed hand should shift to action 1, got {}",
                    sigma3[4]
                );
            }
        }

        // Tiny surviving mass on a pushed-down action must normalize cleanly in
        // f64 instead of underflowing to target or zeroing via f32 truncation.
        let mut sigma = vec![1.0, 0.0, 0.0, 1e-5, 0.0, 1.0 - 1e-5];
        let reach = [1.0f32, 1.0];
        let target = [0.8f32, 0.2, 0.0];
        rake_to_target(&mut sigma, 3, 2, &reach, &target);
        assert!(
            (sigma[0] - 1.0).abs() < 1e-6 && sigma[2].abs() < 1e-6 && sigma[4].abs() < 1e-6,
            "hand 0 should stay pure on action 0, got [{}, {}, {}]",
            sigma[0],
            sigma[2],
            sigma[4]
        );
        assert!(
            sigma[1].abs() < 1e-6 && (sigma[3] - 1.0).abs() < 1e-6 && sigma[5].abs() < 1e-6,
            "hand 1 should stay pure on action 1, got [{}, {}, {}]",
            sigma[1],
            sigma[3],
            sigma[5]
        );
    }

    /// A feasible target starting from a tiny (1e-8) action probability needs
    /// a ~1e10 multiplier ratio and must still converge instead of hitting an
    /// overly high multiplier floor.
    #[test]
    fn rake_converges_on_feasible_small_probability_target() {
        let mut sigma = vec![1e-8f32, 1.0 - 1e-8];
        let reach = [1.0f32];
        let target = [0.99f32, 0.01];
        rake_to_target(&mut sigma, 2, 1, &reach, &target);
        assert!(
            (sigma[0] - 0.99).abs() < 1e-3 && (sigma[1] - 0.01).abs() < 1e-3,
            "expected [0.99, 0.01], got {sigma:?}"
        );
    }

    /// When a feasible target requires ramping a tiny-mass mixed hand past
    /// dominant pure hands, `max_err` barely changes during early multiplier
    /// growth; stopping only when normalized `m` stops moving lets IPF reach
    /// the feasible target instead of aborting early.
    #[test]
    fn rake_converges_on_feasible_ramping_target_without_stalling() {
        // 2 actions x 3 hands: pure [1, 0] (0.5), pure [0, 1] (0.4), mixed [1e-7, 1-1e-7] (0.1).
        let mut sigma = vec![1.0f32, 0.0, 1e-7, 0.0, 1.0, 1.0 - 1e-7];
        let reach = [0.5f32, 0.4, 0.1];
        let target = [0.55f32, 0.45];
        rake_to_target(&mut sigma, 2, 3, &reach, &target);
        assert!(
            (sigma[0] - 1.0).abs() < 1e-6 && sigma[3].abs() < 1e-6,
            "pure hand 0 must stay [1, 0], got [{}, {}]",
            sigma[0],
            sigma[3]
        );
        assert!(
            sigma[1].abs() < 1e-6 && (sigma[4] - 1.0).abs() < 1e-6,
            "pure hand 1 must stay [0, 1], got [{}, {}]",
            sigma[1],
            sigma[4]
        );
        let agg0: f64 = (0..3).map(|i| reach[i] as f64 * sigma[i] as f64).sum();
        let agg1: f64 = (0..3).map(|i| reach[i] as f64 * sigma[3 + i] as f64).sum();
        assert!(
            (agg0 - 0.55).abs() < 1e-3 && (agg1 - 0.45).abs() < 1e-3,
            "expected aggregate [0.55, 0.45], got [{agg0:.5}, {agg1:.5}] (mixed hand [{}, {}])",
            sigma[2],
            sigma[5]
        );
    }
}

// ===================== both players' values in one walk ====================

/// What [`Solver::traverse_avg`] gives (for a best responder
/// [`Solver::traverse_br`]), to the bit, but for several nodes and both
/// players in one walk of the tree.
///
/// - A decision's strategy is read once. Both players' values need it.
/// - The pots that end on one board are priced eight side by side. Every pot
///   still adds up the same reaches in the same order, in a lane of its own,
///   so no bit depends on the lanes.
/// - What cannot count is not walked: the values of a player against a range
///   that is empty, and those below an action that none of his hands takes.
///
/// A street is walked down to its ends first, then its pots are priced and its
/// cards dealt, then the values go back up. The streets below a card are
/// walked the same way, the lines of a turn together where the river comes:
/// their pots end on the same board and fill the lanes.
mod values {
    use std::sync::Mutex;

    use rayon::prelude::*;

    use crate::{
        cards::permute_card,
        cfr::Solver,
        game::{Dealt, RiverBoardEval},
        store::Store,
        tree::{Node, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, SENTINEL},
    };

    /// Pots priced side by side.
    const LANES: usize = 8;
    /// Lines that are dealt the same river card together. More of them fill
    /// the lanes better but no longer fit into the memory close to a core.
    const LINES: usize = 8;
    /// No row, no stop.
    const NONE: u32 = u32::MAX;

    /// A node to value.
    #[derive(Clone, Copy)]
    pub(super) struct Line<'a> {
        pub node: u32,
        /// What of each player's range gets there.
        pub reach: [&'a [f32]; 2],
        /// Whose values are asked for.
        pub want: [bool; 2],
    }

    /// A node on the street being walked.
    #[derive(Clone, Copy)]
    struct Stop {
        node: u32,
        /// Whose values are needed.
        need: [bool; 2],
        /// Rows of `plays`: what of each player gets here.
        reach: [u32; 2],
        /// Rows of `worth`: the values of each player.
        worth: [u32; 2],
        /// At a decision, the row of `plays` with the strategy of its first
        /// action and the stop which that action leads to. The other actions
        /// follow.
        sigma: u32,
        kids: u32,
    }

    /// A pot that ends, seen by one of the players.
    #[derive(Clone, Copy)]
    struct Pot {
        node: u32,
        /// The opponent's row of `plays`, the player's row of `worth`.
        reach: u32,
        worth: u32,
        /// Win, lose, split. A fold pays the first.
        pays: [f32; 3],
    }

    /// The working memory of one street. A row holds a number for each hand
    /// of a player, filled up with zeros to whole vectors.
    #[derive(Default)]
    struct Room {
        stops: Vec<Stop>,
        /// Stops not looked at yet, the next one last.
        todo: Vec<u32>,
        /// Rows of reaches and strategies.
        plays: Vec<f32>,
        /// Rows of values.
        worth: Vec<f32>,
        /// Whose pots, folded or shown down.
        pots: [[Vec<Pot>; 2]; 2],
        /// The stops where a card comes, and the values below it.
        deals: Vec<Stop>,
        below: Vec<f32>,
        weights: Weights,
        table: Table,
    }

    /// Per hand: all of its strategy weight, for `solved`.
    #[derive(Default)]
    pub(super) struct Weights {
        sums: Vec<f64>,
        counts: Vec<i32>,
        shares: Vec<f32>,
    }

    /// Eight pots laid out hand by hand.
    #[derive(Default)]
    struct Table {
        reach: Vec<[f32; LANES]>,
        value: Vec<[f32; LANES]>,
        lower: Vec<Lanes>,
    }

    /// Rooms nobody uses, so that the next question finds its memory warm:
    /// on a river, getting it fresh takes as long as a fifth of the answer.
    static ROOMS: Mutex<Vec<Room>> = Mutex::new(Vec::new());
    /// At most this many rooms are kept, and none bigger than this in bytes
    /// across all of its buffers (hard ceiling: 32 MiB process-wide).
    const KEPT: usize = 16;
    const KEPT_BYTES: usize = 2 << 20;

    impl Room {
        fn bytes(&self) -> usize {
            fn cap<T>(v: &Vec<T>) -> usize {
                v.capacity() * std::mem::size_of::<T>()
            }
            let pots: usize = self.pots.iter().flatten().map(cap).sum();
            cap(&self.stops)
                + cap(&self.todo)
                + cap(&self.plays)
                + cap(&self.worth)
                + pots
                + cap(&self.deals)
                + cap(&self.below)
                + cap(&self.weights.sums)
                + cap(&self.weights.counts)
                + cap(&self.weights.shares)
                + cap(&self.table.reach)
                + cap(&self.table.value)
                + cap(&self.table.lower)
        }

        fn enter() -> Room {
            let mut rooms = ROOMS.lock().unwrap_or_else(|e| e.into_inner());
            rooms.pop().unwrap_or_default()
        }

        fn leave(self) {
            if self.bytes() > KEPT_BYTES {
                return;
            }
            let mut rooms = ROOMS.lock().unwrap_or_else(|e| e.into_inner());
            if rooms.len() < KEPT {
                rooms.push(self);
            }
        }
    }

    /// Row `n` of `rows`.
    #[inline(always)]
    fn row(rows: &[f32], n: u32, wide: usize) -> &[f32] {
        &rows[n as usize * wide..][..wide]
    }

    #[inline(always)]
    fn row_mut(rows: &mut [f32], n: u32, wide: usize) -> &mut [f32] {
        &mut rows[n as usize * wide..][..wide]
    }

    /// Make room for `n` rows. What they hold is left from before.
    #[inline(always)]
    fn make_room(rows: &mut Vec<f32>, n: u32, wide: usize) {
        if rows.len() < n as usize * wide {
            rows.resize(n as usize * wide, 0.0);
        }
    }

    /// A number for each of the pots, on a cache line of its own.
    #[derive(Clone, Copy, PartialEq)]
    #[repr(align(64))]
    struct Lanes([f64; LANES]);

    const ZERO: Lanes = Lanes([0.0; LANES]);

    impl Lanes {
        #[inline(always)]
        fn of(x: &[f32; LANES]) -> Lanes {
            Lanes(x.map(f64::from))
        }

        #[inline(always)]
        fn add(&mut self, x: &Lanes) {
            for l in 0..LANES {
                self.0[l] += x.0[l];
            }
        }
    }

    /// Reach the opponent holds in each pot: in all, and with each card (as in
    /// `game.rs`, whose sums these are).
    struct Held {
        all: Lanes,
        with: [Lanes; 64],
    }

    impl Held {
        #[inline(always)]
        fn new() -> Held {
            Held {
                all: ZERO,
                with: [ZERO; 64],
            }
        }

        #[inline(always)]
        fn add(&mut self, [c1, c2]: [u8; 2], reach: &Lanes) {
            self.all.add(reach);
            self.with[(c1 & 63) as usize].add(reach);
            self.with[(c2 & 63) as usize].add(reach);
        }

        /// Reach left once a hand blocks both its cards.
        #[inline(always)]
        fn beside(&self, [c1, c2]: [u8; 2]) -> Lanes {
            let (a, b) = (
                &self.with[(c1 & 63) as usize],
                &self.with[(c2 & 63) as usize],
            );
            let mut left = ZERO;
            for l in 0..LANES {
                left.0[l] = self.all.0[l] - a.0[l] - b.0[l];
            }
            left
        }

        /// `beside`, with the very same two cards put back: they were taken
        /// off twice.
        #[inline(always)]
        fn valid(&self, cards: [u8; 2], same: u32, reach: &[[f32; LANES]]) -> Lanes {
            let mut valid = self.beside(cards);
            valid.add(&if same != SENTINEL {
                Lanes::of(&reach[same as usize])
            } else {
                ZERO
            });
            valid
        }
    }

    /// `game::fold_cfv` for the pots on the table.
    #[inline(always)]
    fn fold(cards: [&[[u8; 2]]; 2], same: &[u32], pays: &Lanes, t: &mut Table) {
        let [mine, theirs] = cards;
        let mut held = Held::new();
        // the hands come in runs that share their first card
        let (mut first, mut sum) = (0u8, ZERO);
        for (c, reach) in theirs.iter().zip(&t.reach) {
            if c[0] != first {
                held.with[(first & 63) as usize] = sum;
                first = c[0];
                sum = held.with[(first & 63) as usize];
            }
            let reach = Lanes::of(reach);
            held.all.add(&reach);
            sum.add(&reach);
            held.with[(c[1] & 63) as usize].add(&reach);
        }
        held.with[(first & 63) as usize] = sum;
        for ((&c, &same), value) in mine.iter().zip(same).zip(&mut t.value) {
            let valid = held.valid(c, same, &t.reach);
            for l in 0..LANES {
                value[l] = (pays.0[l] * valid.0[l]) as f32;
            }
        }
    }

    /// `game::showdown_cfv` for the pots on the table. `TIES`: whether a split
    /// pays anything in any of them.
    #[inline(always)]
    fn showdown<const TIES: bool>(
        eval: &RiverBoardEval,
        me: usize,
        cards: [&[[u8; 2]]; 2],
        same: &[u32],
        [win, lose, tie]: &[Lanes; 3],
        t: &mut Table,
    ) {
        let (mine, opps) = (&eval.sorted[me][..], &eval.sorted[1 - me][..]);
        let [my_cards, their_cards] = cards;
        let reach = &t.reach[..their_cards.len()];
        let value = &mut t.value[..my_cards.len()];
        let lower = &mut t.lower[..mine.len()];

        // the reach of weaker hands, from the weakest hand up
        let mut all = Held::new();
        let mut next = 0;
        for (&(stren, i), lower) in mine.iter().zip(&mut *lower) {
            while next < opps.len() && opps[next].0 < stren {
                let j = opps[next].1 as usize;
                all.add(their_cards[j], &Lanes::of(&reach[j]));
                next += 1;
            }
            *lower = all.beside(my_cards[i as usize]);
        }
        if TIES {
            for &(_, j) in &opps[next..] {
                all.add(their_cards[j as usize], &Lanes::of(&reach[j as usize]));
            }
        }

        // the reach of stronger hands, from the strongest hand down
        let mut above = Held::new();
        let mut next = opps.len();
        for (&(stren, i), lower) in mine.iter().zip(&*lower).rev() {
            while next > 0 && opps[next - 1].0 > stren {
                next -= 1;
                let j = opps[next].1 as usize;
                above.add(their_cards[j], &Lanes::of(&reach[j]));
            }
            let i = i as usize;
            let higher = above.beside(my_cards[i]);
            let mut v = ZERO;
            for l in 0..LANES {
                v.0[l] = win.0[l] * lower.0[l] + lose.0[l] * higher.0[l];
            }
            if TIES {
                let valid = all.valid(my_cards[i], same[i], reach);
                for l in 0..LANES {
                    let split = v.0[l] + tie.0[l] * (valid.0[l] - lower.0[l] - higher.0[l]);
                    v.0[l] = if tie.0[l] == 0.0 { v.0[l] } else { split };
                }
            }
            for l in 0..LANES {
                value[i][l] = v.0[l] as f32;
            }
        }
    }

    /// Turn a block over: `out[i][l] = from[l][i]`.
    #[inline(always)]
    fn turn<const AVX2: bool>(from: [&[f32; 8]; 8], out: &mut [[f32; 8]; 8]) {
        #[cfg(target_arch = "x86_64")]
        if AVX2 {
            // SAFETY: `AVX2` is only set where the processor has it
            unsafe { turn_avx2(from, out) };
            return;
        }
        for (i, out) in out.iter_mut().enumerate() {
            for (l, out) in out.iter_mut().enumerate() {
                *out = from[l][i];
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[inline]
    #[target_feature(enable = "avx2")]
    fn turn_avx2(from: [&[f32; 8]; 8], out: &mut [[f32; 8]; 8]) {
        use std::arch::x86_64::*;

        #[inline]
        #[target_feature(enable = "avx2")]
        fn half(a: &[f32; 4], b: &[f32; 4]) -> __m256 {
            // SAFETY: both hold the four numbers that are read
            unsafe { _mm256_loadu2_m128(b.as_ptr(), a.as_ptr()) }
        }

        for (at, out) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let from = from.map(|row| &row.as_chunks::<4>().0[at]);
            let (a, b) = (half(from[0], from[4]), half(from[1], from[5]));
            let (c, d) = (half(from[2], from[6]), half(from[3], from[7]));
            let (ab, cd) = (_mm256_unpacklo_ps(a, b), _mm256_unpacklo_ps(c, d));
            let (ab2, cd2) = (_mm256_unpackhi_ps(a, b), _mm256_unpackhi_ps(c, d));
            let turned = [
                _mm256_shuffle_ps::<0b01_00_01_00>(ab, cd),
                _mm256_shuffle_ps::<0b11_10_11_10>(ab, cd),
                _mm256_shuffle_ps::<0b01_00_01_00>(ab2, cd2),
                _mm256_shuffle_ps::<0b11_10_11_10>(ab2, cd2),
            ];
            for (out, v) in out.iter_mut().zip(turned) {
                // SAFETY: `out` holds the eight numbers that are written
                unsafe { _mm256_storeu_ps(out.as_mut_ptr(), v) };
            }
        }
    }

    /// `Solver::solved_strategy_into`, an action a row of `wide` numbers. Only
    /// the numbers of hands are written.
    pub(super) fn solved(
        solver: &Solver,
        node: &Node,
        wide: usize,
        rows: &mut [f32],
        weights: &mut Weights,
    ) {
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has AVX2
            return unsafe { solved_avx2(solver, node, wide, rows, weights) };
        }
        solved_any(solver, node, wide, rows, weights)
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn solved_avx2(
        solver: &Solver,
        node: &Node,
        wide: usize,
        rows: &mut [f32],
        weights: &mut Weights,
    ) {
        solved_any(solver, node, wide, rows, weights)
    }

    #[inline(always)]
    fn solved_any(
        solver: &Solver,
        node: &Node,
        wide: usize,
        rows: &mut [f32],
        weights: &mut Weights,
    ) {
        let (p, na) = (node.player as usize, node.num_children as usize);
        let nh = solver.spot.hands[p].len();
        let rows = rows.chunks_exact_mut(wide).map(|row| &mut row[..nh]);
        if na == 1 || !node.has_data() {
            return rows.for_each(|row| row.fill(1.0));
        }
        let from = node.data_offset as usize;
        let even = 1.0 / na as f32;
        match solver.arenas(p, false).1 {
            Store::F32(strat) => {
                let strat = &strat.as_slice()[from..][..na * nh];
                let sums = &mut weights.sums;
                sums.clear();
                sums.resize(nh, 0.0);
                for strat in strat.chunks_exact(nh) {
                    for (sum, x) in sums.iter_mut().zip(strat) {
                        *sum += x.max(0.0) as f64;
                    }
                }
                for (row, strat) in rows.zip(strat.chunks_exact(nh)) {
                    for ((s, x), &sum) in row.iter_mut().zip(strat).zip(&*sums) {
                        // divided before it is known to be of use: that way
                        // the loop is done several hands at a time
                        let share = (x.max(0.0) as f64 / sum) as f32;
                        *s = if sum > 1e-12 { share } else { even };
                    }
                }
            }
            Store::U16 { q, .. } => {
                let strat = &q.as_slice()[from..][..na * nh];
                let Weights { counts, shares, .. } = weights;
                counts.clear();
                counts.resize(nh, 0);
                for strat in strat.chunks_exact(nh) {
                    for (count, &x) in counts.iter_mut().zip(strat) {
                        *count += x as i32;
                    }
                }
                shares.clear();
                shares.extend(counts.iter().map(|&n| 1.0 / n as f32));
                for (row, strat) in rows.zip(strat.chunks_exact(nh)) {
                    let weights = counts.iter().zip(&*shares);
                    for ((s, &x), (&count, &one)) in row.iter_mut().zip(strat).zip(weights) {
                        let share = x as f32 * one;
                        *s = if count > 0 { share } else { even };
                    }
                }
            }
            _ => unreachable!("strategy store mismatch"),
        }
    }

    /// The hands of a player that hold each card.
    struct Holders {
        hands: [[u16; 51]; 52],
        count: [u8; 52],
    }

    impl Holders {
        fn of(&self, card: u8) -> &[u16] {
            &self.hands[card as usize][..self.count[card as usize] as usize]
        }
    }

    struct Walk<'a> {
        solver: &'a Solver,
        /// The player who answers with a best response.
        best: Option<usize>,
        /// Numbers in a row.
        wide: usize,
        cards: [Vec<[u8; 2]>; 2],
        holders: [Holders; 2],
    }

    impl Solver {
        /// Each player's values at each of `lines`, all of them on the board
        /// `dealt`, when both play the average strategy. With `best`, that
        /// player answers with a best response instead, and only his values
        /// mean anything.
        pub(super) fn values(
            &self,
            lines: &[Line],
            best: Option<usize>,
            dealt: Dealt,
        ) -> Vec<[Vec<f32>; 2]> {
            let hands = &self.spot.hands;
            let wide = hands[0].len().max(hands[1].len()).next_multiple_of(8);
            let walk = Walk {
                solver: self,
                best,
                wide,
                cards: [0, 1].map(|p| hands[p].iter().map(|h| [h.c1, h.c2]).collect()),
                holders: [0, 1].map(|p| {
                    let mut by = Holders {
                        hands: [[0; 51]; 52],
                        count: [0; 52],
                    };
                    for (i, h) in hands[p].iter().enumerate() {
                        for c in [h.c1 as usize, h.c2 as usize] {
                            by.hands[c][by.count[c] as usize] = i as u16;
                            by.count[c] += 1;
                        }
                    }
                    by
                }),
            };
            let mut out = vec![0f32; lines.len() * 2 * wide];
            walk.street(lines, dealt, None, &mut out);
            out.chunks(2 * wide)
                .map(|line| [0, 1].map(|p| line[p * wide..][..hands[p].len()].to_vec()))
                .collect()
        }
    }

    impl Walk<'_> {
        /// Values of the players at each of `lines` on the board `dealt`: two
        /// rows of `out` a line. `card` has just come and its holders are out.
        fn street(&self, lines: &[Line], dealt: Dealt, card: Option<u8>, out: &mut [f32]) {
            let mut room = Room::enter();
            #[cfg(target_arch = "x86_64")]
            if std::is_x86_feature_detected!("avx2") {
                // SAFETY: the processor has AVX2
                unsafe { self.street_avx2(lines, dealt, card, &mut room, out) };
                return room.leave();
            }
            self.street_any::<false>(lines, dealt, card, &mut room, out);
            room.leave();
        }

        #[cfg(target_arch = "x86_64")]
        #[target_feature(enable = "avx2")]
        fn street_avx2(
            &self,
            lines: &[Line],
            dealt: Dealt,
            card: Option<u8>,
            room: &mut Room,
            out: &mut [f32],
        ) {
            self.street_any::<true>(lines, dealt, card, room, out)
        }

        #[inline(always)]
        fn street_any<const AVX2: bool>(
            &self,
            lines: &[Line],
            dealt: Dealt,
            card: Option<u8>,
            room: &mut Room,
            out: &mut [f32],
        ) {
            let spot = &*self.solver.spot;
            let wide = self.wide;
            let nh = [0, 1].map(|p| spot.hands[p].len());
            room.stops.clear();
            room.deals.clear();
            room.pots.iter_mut().flatten().for_each(Vec::clear);
            // rows given out so far
            let (mut plays, mut worth) = (0u32, 0u32);

            make_room(&mut room.plays, 2 * lines.len() as u32, wide);
            for line in lines {
                let mut arrives = [false; 2];
                for p in 0..2 {
                    let reach = row_mut(&mut room.plays, plays + p as u32, wide);
                    reach[..nh[p]].copy_from_slice(&line.reach[p][..nh[p]]);
                    reach[nh[p]..].fill(0.0);
                    for &i in card.map_or(&[][..], |c| self.holders[p].of(c)) {
                        reach[i as usize] = 0.0;
                    }
                    arrives[p] = reach.iter().fold(false, |any, &r| any | (r > 0.0));
                }
                let need = [0, 1].map(|p| line.want[p] && arrives[1 - p]);
                room.stops
                    .push(self.stop(line.node, need, [plays, plays + 1], &mut worth));
                plays += 2;
            }

            // Down to the ends of the street, in the order of the tree: the
            // strategies lie in it, too.
            room.todo.clear();
            room.todo.extend((0..room.stops.len() as u32).rev());
            while let Some(at) = room.todo.pop() {
                let stop = room.stops[at as usize];
                if stop.need == [false; 2] {
                    continue;
                }
                let node = &spot.tree.nodes[stop.node as usize];
                let shown = node.kind == KIND_TERM_SHOWDOWN;
                if shown || node.kind == KIND_TERM_FOLD {
                    for p in (0..2).filter(|&p| stop.need[p]) {
                        let pays = if shown {
                            spot.showdown_payoffs(stop.node, node, p).into()
                        } else {
                            [spot.fold_payoff(stop.node, node, p), 0.0, 0.0]
                        };
                        room.pots[p][usize::from(shown)].push(Pot {
                            node: stop.node,
                            reach: stop.reach[1 - p],
                            worth: stop.worth[p],
                            pays,
                        });
                    }
                    continue;
                }
                if node.kind == KIND_CHANCE {
                    room.deals.push(stop);
                    continue;
                }

                let (actor, na) = (node.player as usize, node.num_children as u32);
                let kids = room.stops.len() as u32;
                // a best response to choose here has no use for the strategy
                let chooses = self.chooses(actor, stop.node);
                let sigma = if !chooses {
                    let sigma = plays;
                    plays += na;
                    make_room(&mut room.plays, plays + na, wide);
                    self.strategy(stop.node, node, sigma, room);
                    sigma
                } else {
                    NONE
                };
                (room.stops[at as usize].sigma, room.stops[at as usize].kids) = (sigma, kids);
                for a in 0..na {
                    let (mut need, mut reach) = (stop.need, stop.reach);
                    if !chooses {
                        let (rows, new) = room.plays.split_at_mut(plays as usize * wide);
                        let sigma = row(rows, sigma + a, wide);
                        need[actor] &= sigma.iter().fold(false, |any, &s| any | (s != 0.0));
                        if need[1 - actor] {
                            let new = &mut new[..wide];
                            let old = row(rows, stop.reach[actor], wide);
                            let mut arrives = false;
                            for i in 0..wide {
                                new[i] = old[i] * sigma[i];
                                arrives |= new[i] > 0.0;
                            }
                            need[1 - actor] = arrives;
                            reach[actor] = plays;
                            plays += 1;
                        }
                    }
                    let child = spot.tree.children[node.children_start as usize + a as usize];
                    let kid = self.stop(child, need, reach, &mut worth);
                    room.stops.push(kid);
                }
                room.todo.extend((kids..kids + na).rev());
            }

            make_room(&mut room.worth, worth, wide);
            self.price::<AVX2>(room, &dealt);
            if !room.deals.is_empty() {
                self.deal(room, dealt, card.is_none());
            }

            // Back up: a stop comes after the one that leads to it.
            for at in (0..room.stops.len()).rev() {
                let stop = room.stops[at];
                if stop.kids == NONE {
                    continue;
                }
                let node = &spot.tree.nodes[stop.node as usize];
                let actor = node.player as usize;
                let chooses = self.chooses(actor, stop.node);
                for p in (0..2).filter(|&p| stop.need[p]) {
                    let mut first = true;
                    for a in 0..node.num_children as u32 {
                        let kid = room.stops[(stop.kids + a) as usize];
                        if !kid.need[p] {
                            continue; // adds nothing
                        }
                        // the rows of later stops lie further on
                        let (rows, below) = room.worth.split_at_mut(kid.worth[p] as usize * wide);
                        let sum = row_mut(rows, stop.worth[p], wide);
                        let value = &below[..wide];
                        if first {
                            sum.fill(0.0);
                        }
                        if p != actor {
                            for i in 0..wide {
                                sum[i] += value[i];
                            }
                        } else if !chooses {
                            let sigma = row(&room.plays, stop.sigma + a, wide);
                            for i in 0..wide {
                                sum[i] += sigma[i] * value[i];
                            }
                        } else if first {
                            sum.copy_from_slice(value);
                        } else {
                            for i in 0..wide {
                                sum[i] = if value[i] > sum[i] { value[i] } else { sum[i] };
                            }
                        }
                        first = false;
                    }
                    if first {
                        row_mut(&mut room.worth, stop.worth[p], wide).fill(0.0);
                    }
                }
            }

            for (stop, out) in room
                .stops
                .iter()
                .zip(out.chunks_mut(2 * wide))
                .take(lines.len())
            {
                for (p, out) in out.chunks_mut(wide).enumerate() {
                    if !stop.need[p] {
                        out.fill(0.0);
                        continue;
                    }
                    out.copy_from_slice(row(&room.worth, stop.worth[p], wide));
                    for &i in card.map_or(&[][..], |c| self.holders[p].of(c)) {
                        out[i as usize] = 0.0;
                    }
                }
            }
        }

        /// Whether the best responder is free to choose at this decision. Where
        /// his play is locked or being fitted he is not (`Solver::traverse_br`).
        #[inline(always)]
        fn chooses(&self, actor: usize, node: u32) -> bool {
            self.best == Some(actor) && !self.is_fixed(node)
        }

        #[inline(always)]
        fn is_fixed(&self, node: u32) -> bool {
            self.solver.locks.contains_key(&node)
                || self.best.is_some() && self.solver.fits.contains_key(&node)
        }

        /// A stop at `node`, or where its only action leads.
        #[inline(always)]
        fn stop(&self, mut node: u32, need: [bool; 2], reach: [u32; 2], rows: &mut u32) -> Stop {
            let tree = &self.solver.spot.tree;
            loop {
                let n = &tree.nodes[node as usize];
                if n.kind != KIND_ACTION || n.num_children != 1 || self.is_fixed(node) {
                    break;
                }
                node = tree.children[n.children_start as usize];
            }
            let worth = need.map(|need| {
                let row = *rows;
                *rows += u32::from(need);
                if need {
                    row
                } else {
                    NONE
                }
            });
            Stop {
                node,
                need,
                reach,
                worth,
                sigma: NONE,
                kids: NONE,
            }
        }

        /// `Solver::average_strategy_into`, a row an action from `first` on.
        #[inline(always)]
        fn strategy(&self, idx: u32, node: &Node, first: u32, room: &mut Room) {
            let wide = self.wide;
            let (p, na) = (node.player as usize, node.num_children as usize);
            let nh = self.solver.spot.hands[p].len();
            let rows = &mut room.plays[first as usize * wide..][..na * wide];
            for row in rows.chunks_exact_mut(wide) {
                row[nh..].fill(0.0);
            }
            if let Some(lock) = self.solver.locks.get(&idx) {
                for (row, lock) in rows.chunks_exact_mut(wide).zip(lock.chunks_exact(nh)) {
                    row[..nh].copy_from_slice(lock);
                }
                return;
            }
            solved_any(self.solver, node, wide, rows, &mut room.weights);
        }

        /// Price the pots that ended on this street.
        #[inline(always)]
        fn price<const AVX2: bool>(&self, room: &mut Room, dealt: &Dealt) {
            let spot = &*self.solver.spot;
            let wide = self.wide;
            let Room {
                plays,
                worth,
                pots,
                table: t,
                ..
            } = room;
            t.reach.resize(wide, [0.0; LANES]);
            t.value.resize(wide, [0.0; LANES]);
            t.lower.resize(wide, ZERO);
            for (p, pots) in pots.iter().enumerate() {
                let nh = [p, 1 - p].map(|p| spot.hands[p].len());
                let cards = [&self.cards[p][..], &self.cards[1 - p][..]];
                let same = &spot.same_combo[p][..];
                for (shown, pots) in pots.iter().enumerate() {
                    let shown = shown == 1;
                    for pots in pots.chunks(LANES) {
                        // One pot gains nothing from lanes. The seven-deuce
                        // prize depends on the hands: pot by pot as well.
                        if pots.len() == 1 || spot.prize.is_some() {
                            for pot in pots {
                                let node = &spot.tree.nodes[pot.node as usize];
                                let reach = &row(plays, pot.reach, wide)[..nh[1]];
                                let value = row_mut(worth, pot.worth, wide);
                                value.fill(0.0);
                                let value = &mut value[..nh[0]];
                                if shown {
                                    spot.showdown_values(pot.node, node, dealt, p, reach, value);
                                } else {
                                    spot.fold_values(pot.node, node, p, reach, value);
                                }
                            }
                            continue;
                        }

                        // lanes left over take the last pot once more
                        let pot = |l: usize| &pots[l.min(pots.len() - 1)];
                        let rows: [&[[f32; 8]]; LANES] =
                            std::array::from_fn(|l| row(plays, pot(l).reach, wide).as_chunks().0);
                        let hands = t.reach.as_chunks_mut::<8>().0;
                        for (b, hands) in hands.iter_mut().enumerate() {
                            turn::<AVX2>(rows.map(|row| &row[b]), hands);
                        }
                        let pays: [Lanes; 3] = std::array::from_fn(|k| {
                            Lanes(std::array::from_fn(|l| pot(l).pays[k] as f64))
                        });
                        if shown {
                            // a hand that holds a board card earns nothing
                            t.value.fill([0.0; LANES]);
                            let eval = spot.river.get(dealt);
                            if pays[2] == ZERO {
                                showdown::<false>(eval, p, cards, same, &pays, t);
                            } else {
                                showdown::<true>(eval, p, cards, same, &pays, t);
                            }
                        } else {
                            // Clear padding lanes past `nh[0]` so reused rooms
                            // never carry stale values into `worth` padding.
                            t.value[nh[0]..].fill([0.0; LANES]);
                            fold(cards, same, &pays[0], t);
                        }
                        let mut turned = [[0f32; 8]; 8];
                        for (b, hands) in t.value.as_chunks::<8>().0.iter().enumerate() {
                            turn::<AVX2>(hands.each_ref(), &mut turned);
                            for (pot, value) in pots.iter().zip(&turned) {
                                row_mut(worth, pot.worth, wide)[b * 8..][..8]
                                    .copy_from_slice(value);
                            }
                        }
                    }
                }
            }
        }

        /// Deal the next card to all the stops that wait for one, as
        /// `Solver::chance_node` does to one of them.
        #[inline(always)]
        fn deal(&self, room: &mut Room, dealt: Dealt, first: bool) {
            let spot = &*self.solver.spot;
            let wide = self.wide;
            let Room {
                deals,
                plays,
                worth,
                below,
                ..
            } = room;
            let node = |stop: &Stop| &spot.tree.nodes[stop.node as usize];
            let child = |stop: &Stop, card: u8| {
                spot.tree.children[node(stop).children_start as usize + card as usize]
            };

            // Of the cards that a suit symmetry carries into each other only
            // the lowest is dealt. The others take its values, hands renamed.
            let maps = if self.solver.use_isomorphism && spot.suit_perms.len() > 1 {
                spot.perms_fixing(&dealt)
            } else {
                Vec::new()
            };
            let mut cards: Vec<(u8, u8, usize)> = Vec::with_capacity(52);
            for c in (0..52u8).filter(|&c| child(&deals[0], c) != SENTINEL && !dealt.contains(c)) {
                let (mut rep, mut map) = (c, 0);
                for &k in &maps {
                    let twin = permute_card(c, &spot.suit_perms[k]);
                    if twin < rep {
                        (rep, map) = (twin, k);
                    }
                }
                cards.push((c, rep, map));
            }
            let reps: Vec<u8> = cards.iter().filter(|c| c.0 == c.1).map(|c| c.0).collect();

            // The first cards of a walk are dealt side by side, unless all
            // that follows is a showdown. Lines only go together where that
            // fills the lanes; elsewhere they are better shared out.
            let side_by_side = first
                && deals.iter().any(|stop| {
                    let next = &spot.tree.nodes[child(stop, reps[0]) as usize];
                    matches!(next.kind, KIND_ACTION | KIND_CHANCE)
                });
            let river = spot.board.len() + dealt.len as usize == 4;
            let lines = if river { LINES.min(deals.len()) } else { 1 };
            let size = lines * 2 * wide;
            let at_once = if side_by_side {
                deals.len().min(32)
            } else {
                lines
            };
            for deals in deals.chunks(at_once) {
                // Side by side, every card keeps a place for its values. One
                // after another, only cards with twins have to.
                let groups = deals.len().div_ceil(lines);
                let keep = side_by_side || maps.len() > 1;
                let places = if keep { groups * reps.len() } else { 1 };
                make_room(below, 1, places * size);
                let run = |place: usize, card: u8, out: &mut [f32]| {
                    let group = &deals[place / reps.len() * lines..];
                    let mut next = [Line {
                        node: NONE,
                        reach: [&[]; 2],
                        want: [false; 2],
                    }; LINES];
                    let n = lines.min(group.len());
                    for (next, stop) in next.iter_mut().zip(&group[..n]) {
                        *next = Line {
                            node: child(stop, card),
                            reach: stop.reach.map(|r| row(plays, r, wide)),
                            want: stop.need,
                        };
                    }
                    self.street(&next[..n], dealt.push(card), Some(card), out);
                };
                if side_by_side {
                    below[..places * size]
                        .par_chunks_mut(size)
                        .enumerate()
                        .for_each(|(place, out)| run(place, reps[place % reps.len()], out));
                }
                for (n, &(card, rep, map)) in cards.iter().enumerate() {
                    let place = if keep {
                        reps.binary_search(&rep).expect("a lowest card is dealt")
                    } else {
                        0
                    };
                    if !side_by_side && card == rep {
                        run(place, card, &mut below[place * size..][..size]);
                    }
                    for (l, stop) in deals.iter().enumerate() {
                        let from = &below[(l / lines * reps.len() + place) * size..];
                        let from = &from[l % lines * 2 * wide..][..2 * wide];
                        for p in (0..2).filter(|&p| stop.need[p]) {
                            let value = &from[p * wide..][..wide];
                            let sum = row_mut(worth, stop.worth[p], wide);
                            if n == 0 {
                                sum.fill(0.0);
                            }
                            if card == rep {
                                for i in 0..wide {
                                    sum[i] += value[i];
                                }
                            } else {
                                for (sum, &j) in sum.iter_mut().zip(&spot.hand_perm[p][map]) {
                                    *sum += value[j as usize];
                                }
                            }
                        }
                    }
                }
                for stop in deals {
                    let inv = 1.0 / (46 - node(stop).street as i32) as f32;
                    for p in (0..2).filter(|&p| stop.need[p]) {
                        for x in row_mut(worth, stop.worth[p], wide) {
                            *x *= inv;
                        }
                    }
                }
            }
        }
    }
}

// ======================= postflop player profiles ==========================
//
// The preflop player model continued past the flop: HUD stats compile into
// Range-style locks over EVERY node where the villain acts, distorting the
// SOLVED strategy (hands that bet most keep betting most — never hand-blind)
// to the stat targets. Same philosophy as the preflop generator.

fn default_bet_size() -> String {
    "min".into()
}

/// Postflop HUD stats for a modeled villain. Percent units throughout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PostflopStats {
    /// Opt-in context evidence. Legacy custom profiles retain their explicit
    /// aggregate targets; contextual profiles never fall back to pooled donk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contextual_betting: Option<ContextualBetting>,
    /// Bet frequency WITH the initiative, per street [flop, turn, river]
    /// (flop = c-bet, turn/river = barrels).
    pub cbet: [f32; 3],
    /// Fold frequency facing a bet of the usual size (`USUAL_BET`), per
    /// street. Other sizes, raises and all-ins: see `fold_at`.
    pub fold_to_bet: [f32; 3],
    /// Fold frequency facing a bet the size of the pot, the average over the
    /// streets: how much this player minds the size. Unset = as most players.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fold_to_pot: Option<f32>,
    /// Raise frequency facing a bet of the usual size, any street. Others: see
    /// `raise_at`.
    #[serde(default)]
    pub raise_bet: f32,
    /// Bet frequency WITHOUT the initiative (donk / stab), any street. The
    /// one number of profiles from before `lead` and `stab` existed; it is
    /// what either of those falls back to when unset.
    #[serde(default)]
    pub donk: f32,
    /// Bet frequency when LEADING: betting first into the player who made
    /// the last bet or raise, before he has checked. Unset = `donk`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<f32>,
    /// Bet frequency when STABBING: betting without the initiative once the
    /// player who had it has checked (this street, or the whole last street
    /// was checked through), or when nobody has it. Unset = `donk`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stab: Option<f32>,
    /// Which size takes the bet/raise mass: "min" | "max" (the smallest or
    /// the largest on the menu). Used only while `bet_pct` is unset.
    #[serde(default = "default_bet_size")]
    pub bet_size: String,
    /// The bet this player usually makes, in percent of the pot. The size on
    /// the menu nearest to it takes the bet/raise mass (a raise is measured
    /// against the pot after the call, like the menu's raise sizes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bet_pct: Option<f32>,
}

// How players answer a bet, counted over 8.1 million hands: docs/bet_sizes.md.

/// The bet players usually meet on the flop, the turn and the river, against
/// the pot it goes into: the one `fold_to_bet` is about. As of 2025; the flop
/// bets of the 2009 hands were bigger, 0.6.
const USUAL_BET: [f64; 3] = [0.4, 0.55, 0.5];
/// How far the folds of most players follow the size of a bet: what the log
/// odds of a fold gain per ln of the size. 1 is what a bluff of that size risks.
const SIZE_SENSE: f64 = 1.0;
/// A raise of the player's own bet counts as a bet this much smaller: who has
/// bet holds more to go on with than who has only checked.
pub(crate) const RAISE_COUNTS: f64 = 0.27;
/// So does a bet for the last chips: nothing more can be lost by calling it.
pub(crate) const ALL_IN_COUNTS: f64 = 0.5;

fn log_odds(p: f64) -> f64 {
    (p / (1.0 - p)).ln()
}

impl PostflopStats {
    /// What `log_odds` of a fold gains per ln of the size faced.
    pub(crate) fn size_sense(&self) -> f64 {
        let Some(pot) = self.fold_to_pot else {
            return SIZE_SENSE;
        };
        let odds = |pct: f32| log_odds((pct as f64 / 100.0).clamp(0.005, 0.995));
        let more: f64 = self.fold_to_bet.iter().map(|&f| odds(pot) - odds(f)).sum();
        let bigger: f64 = USUAL_BET.iter().map(|u| -u.ln()).sum();
        (more / bigger).max(0.0)
    }

    /// The share of the range folded on `street` to a bet or raise that counts
    /// as `size` times the pot (`ProfileWalk::counts_as`).
    pub(crate) fn fold_at(&self, street: usize, size: f64) -> f64 {
        let usual = (self.fold_to_bet[street] as f64 / 100.0).clamp(0.0, 1.0);
        let sense = self.size_sense();
        if usual <= 0.0 || usual >= 1.0 || size <= 0.0 || sense == 0.0 {
            return usual;
        }
        let odds = log_odds(usual) + sense * (size / USUAL_BET[street]).ln();
        1.0 / (1.0 + (-odds).exp())
    }

    /// The share that raises it: of the hands that stay in the same part at
    /// every size, as players do.
    pub(crate) fn raise_at(&self, street: usize, size: f64) -> f64 {
        let raise = (self.raise_bet as f64 / 100.0).clamp(0.0, 1.0);
        let usual = 1.0 - (self.fold_to_bet[street] as f64 / 100.0).clamp(0.0, 1.0);
        let stay = 1.0 - self.fold_at(street, size);
        if usual <= 0.0 {
            return raise.min(stay);
        }
        (raise / usual).min(1.0) * stay
    }

    /// The rates must be percents and the usual bet a size that exists.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(data) = &self.contextual_betting {
            data.validate()?;
        }
        let check_pct = |name: &str, v: f32| -> Result<(), String> {
            if !v.is_finite() || !(0.0..=100.0).contains(&v) {
                return Err(format!("{name} must be between 0 and 100, got {v}"));
            }
            Ok(())
        };
        for (i, &v) in self.cbet.iter().enumerate() {
            check_pct(&format!("cbet[{i}]"), v)?;
        }
        for (i, &v) in self.fold_to_bet.iter().enumerate() {
            check_pct(&format!("fold_to_bet[{i}]"), v)?;
        }
        check_pct("raise_bet", self.raise_bet)?;
        check_pct("donk", self.donk)?;
        if let Some(p) = self.bet_pct {
            if !p.is_finite() || p < 0.0 {
                return Err(format!(
                    "the usual bet must be 0% of the pot or more, got {p}"
                ));
            }
        }
        for (name, v) in [
            ("lead", self.lead),
            ("stab", self.stab),
            ("fold_to_pot", self.fold_to_pot),
        ] {
            if let Some(v) = v {
                check_pct(name, v)?;
            }
        }
        Ok(())
    }

    /// How often the player bets without the initiative: `lead` into a
    /// player who still holds it, `stab` otherwise.
    pub(crate) fn no_initiative_pct(&self, leading: bool) -> f32 {
        if leading { self.lead } else { self.stab }.unwrap_or(self.donk)
    }

    /// Which of a node's bets or raises takes the aggressive mass.
    /// `sizes` holds (action index, size in percent of the pot).
    pub(crate) fn preferred_size(&self, sizes: &[(usize, f64)]) -> Option<usize> {
        let by = |f: &dyn Fn(f64) -> f64| {
            // the first of equals: the menu is ascending, so a tie between
            // two sizes goes to the smaller one
            let mut best: Option<(usize, f64)> = None;
            for &(a, pct) in sizes {
                let d = f(pct);
                if best.is_none_or(|(_, b)| d < b - 1e-9) {
                    best = Some((a, d));
                }
            }
            best.map(|x| x.0)
        };
        match self.bet_pct {
            Some(want) => by(&|pct| (pct - want as f64).abs()),
            None if self.bet_size == "max" => by(&|pct| -pct),
            None => by(&|pct| pct),
        }
    }
}

/// Reach-weighted target-vs-achieved readback per situation (trust check —
/// rake can't force actions the solved strategy never uses).
#[derive(Debug, Clone, Serialize)]
pub struct ProfileLockRow {
    pub label: String,
    pub target: f32,
    pub achieved: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProfileLockSummary {
    pub locked: usize,
    pub rows: Vec<ProfileLockRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_evidence: Option<ProfileRootEvidence>,
}

pub(crate) const PROFILE_LABEL: &str = "profile:";

/// The read behind a save's profile locks, for bets outside the saved tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerModel {
    pub(crate) stats: PostflopStats,
    pub(crate) aggressor: Option<usize>,
    pub(crate) pot_type: Option<PostflopPotType>,
}

impl PlayerModel {
    pub fn validate(&self) -> Result<(), String> {
        if self.aggressor.is_some_and(|p| p > 1) {
            return Err("aggressor must be 0 (OOP) or 1 (IP)".into());
        }
        self.stats.validate()
    }
}

impl Solver {
    /// Remove every profile-generated lock (manual point-locks keep the
    /// labels the user gave them and survive). Returns how many were cleared.
    pub fn clear_profile_locks(&mut self) -> usize {
        self.model = None;
        let keys: Vec<u32> = self
            .lock_labels
            .iter()
            .filter(|(_, l)| l.starts_with(PROFILE_LABEL))
            .map(|(k, _)| *k)
            .collect();
        for &k in &keys {
            self.take_lock(k);
        }
        if !keys.is_empty() {
            self.mark_sym_dirty();
        }
        keys.len()
    }

    /// Lock `villain`'s whole tree to a postflop stat profile. Walks the
    /// orbit-representative branches (the ones the solver actually visits),
    /// classifying each villain node by street / initiative / facing-bet,
    /// and rakes the SOLVED strategy to the stat targets with reaches that
    /// reflect the locks applied upstream. Manual (non-"profile:") locks
    /// take precedence and are left untouched. Re-applying first clears the
    /// previous profile locks, so it never compounds.
    ///
    /// `pf_aggressor`: who arrives with the initiative (last preflop
    /// raiser), if anyone — decides c-bet vs donk classification on the
    /// first betting round.
    pub fn lock_profile(
        &mut self,
        villain: usize,
        stats: &PostflopStats,
        pf_aggressor: Option<usize>,
    ) -> Result<ProfileLockSummary, String> {
        self.lock_profile_context(villain, stats, pf_aggressor, None)
    }

    pub fn lock_profile_context(
        &mut self,
        villain: usize,
        stats: &PostflopStats,
        pf_aggressor: Option<usize>,
        pot_type: Option<PostflopPotType>,
    ) -> Result<ProfileLockSummary, String> {
        let model = PlayerModel {
            stats: stats.clone(),
            aggressor: pf_aggressor,
            pot_type,
        };
        let history = BettingHistory::new(pf_aggressor, self.spot.tree.nodes[0].street);
        let summary = self.profile_from(villain, &model, history, 0.0)?;
        if summary.locked > 0 {
            self.model = Some(std::sync::Arc::new(model));
        }
        Ok(summary)
    }

    /// A branch can start after a check, facing a bet, or on a later
    /// street. Keep the initiative and the price of the bet it faces.
    pub(crate) fn profile_from(
        &mut self,
        villain: usize,
        model: &PlayerModel,
        history: BettingHistory,
        size: f64,
    ) -> Result<ProfileLockSummary, String> {
        if villain > 1 {
            return Err("villain must be 0 (OOP) or 1 (IP)".into());
        }
        model.validate()?;
        let stats = &model.stats;
        if self.iteration == 0 {
            return Err("solve the spot first — the profile distorts the solved strategy".into());
        }
        self.clear_profile_locks();
        let reach: Vec<f32> = self.spot.weights[villain].clone();
        let root_mass: f32 = reach.iter().sum();
        if root_mass <= 0.0 {
            return Err("villain range is empty".into());
        }
        let walk = ProfileWalk {
            solver: self,
            villain,
            stats,
            eps: root_mass * 1e-6,
            pot_type: model.pot_type,
        };
        let mut found = ProfileLocks::default();
        walk.node(0, &reach, 1.0, Dealt::default(), history, size, &mut found);
        let mut sums = [Played::default(); PROFILE_ROWS];
        for p in found.played {
            let sum = &mut sums[p.row];
            sum.mass += p.mass;
            sum.wanted += p.wanted;
            sum.done += p.done;
        }
        let (locked, root_evidence) = (found.locks.len(), found.root_evidence);
        for (node, sigma, label) in found.locks {
            self.put_lock(node, sigma, label);
        }
        if locked > 0 {
            self.mark_sym_dirty();
        }
        let no_initiative = if stats.contextual_betting.is_some() {
            "bet (no initiative)"
        } else {
            "lead (into the raiser)"
        };
        let labels = [
            (0, "flop bet (initiative)"),
            (3, "flop fold vs bet"),
            (1, "turn bet (initiative)"),
            (4, "turn fold vs bet"),
            (2, "river bet (initiative)"),
            (5, "river fold vs bet"),
            (6, "raise vs bet"),
            (7, no_initiative),
            (8, "stab (after a check)"),
        ];
        let rows = labels
            .iter()
            .filter(|&&(row, _)| sums[row].mass > 0.0)
            .map(|&(row, label)| {
                let sum = &sums[row];
                ProfileLockRow {
                    label: label.into(),
                    target: (sum.wanted / sum.mass * 100.0) as f32,
                    achieved: (sum.done / sum.mass * 100.0) as f32,
                }
            })
            .collect();
        Ok(ProfileLockSummary {
            locked,
            rows,
            root_evidence,
        })
    }
}

/// Rows of the summary: 0-2 bet-with-initiative per street, 3-5 fold-vs-bet per
/// street, 6 raise-vs-bet, 7 lead (or any bet without the initiative of a
/// contextual profile), 8 stab.
const PROFILE_ROWS: usize = 9;

/// The walk behind [`Solver::lock_profile`]. It only reads the solve; the
/// caller installs what it finds.
struct ProfileWalk<'a> {
    solver: &'a Solver,
    villain: usize,
    stats: &'a PostflopStats,
    eps: f32,
    pot_type: Option<PostflopPotType>,
}

/// What one locked node adds to a row of the summary: the mass that arrives,
/// and of it the part that should take the action and the part that does.
#[derive(Default, Clone, Copy)]
struct Played {
    row: usize,
    mass: f64,
    wanted: f64,
    done: f64,
}

/// What the walk found below a node, in the order of the walk, so sums come
/// out the same however the work was shared.
#[derive(Default)]
struct ProfileLocks {
    /// Node, strategy and label of each lock.
    locks: Vec<(u32, Vec<f32>, String)>,
    played: Vec<Played>,
    root_evidence: Option<ProfileRootEvidence>,
    /// Reused per walk / parallel branch so `solved` never allocates per node.
    weights: values::Weights,
}

impl ProfileLocks {
    fn append(&mut self, mut below: ProfileLocks) {
        self.locks.append(&mut below.locks);
        self.played.append(&mut below.played);
    }
}

impl Solver {
    /// The size a bet or raise at `node` up to `put` chips counts as: what it
    /// risks against the pot it goes into, and less where players fold less.
    pub(crate) fn counts_as(&self, node: &crate::tree::Node, put: f64) -> f64 {
        let (actor, config) = (node.player as usize, &self.spot.tree.config);
        let mut size = (put - node.put[actor]) / (node.put[0] + node.put[1]).max(1e-9);
        if node.put[1 - actor] > node.put[actor] + 1e-9 {
            size *= RAISE_COUNTS;
        }
        if put + 1e-6 >= config.effective_stack + config.starting_pot / 2.0 {
            size *= ALL_IN_COUNTS;
        }
        size
    }
}

impl ProfileWalk<'_> {
    /// Every lock from node `node_idx` down, where the villain arrives with
    /// conditional reach `reach` (on the dealt board) and `chance_weight` is
    /// the accumulated orbit-weighted runout probability for summary readback.
    /// `size` is what the last bet or raise of the street counts as
    /// (`counts_as`). The cards of a street are walked side by side, and what
    /// they give is put together in the order of the cards.
    #[allow(clippy::too_many_arguments)]
    fn node(
        &self,
        node_idx: u32,
        reach: &[f32],
        chance_weight: f64,
        dealt: Dealt,
        history: BettingHistory,
        size: f64,
        found: &mut ProfileLocks,
    ) {
        let spot = &self.solver.spot;
        let node = &spot.tree.nodes[node_idx as usize];
        if matches!(node.kind, KIND_TERM_FOLD | KIND_TERM_SHOWDOWN) {
            return;
        }
        // A sum of weights is no smaller than any of them, so one hand is
        // mostly enough to see that the villain gets here.
        if !reach.iter().any(|&w| w >= self.eps) && reach.iter().sum::<f32>() < self.eps {
            return; // villain effectively never here — irrelevant to exploit
        }
        match node.kind {
            KIND_CHANCE => {
                // Orbit representatives only, mirroring chance_node(): those
                // are the branches CFR visits (siblings are synthesized).
                // Keep `reach` conditional on the dealt board so card
                // probabilities (up to 1 / (45 * 44) on rainbow flops) don't
                // eat the `eps` skip budget and leave deep river lines
                // unlocked; carry `chance_weight` separately for summary rows.
                let cs = node.children_start as usize;
                let divisor = (46 - node.street as i32) as f64;
                let mut rep_of = [255u8; 52];
                let use_iso = self.solver.use_isomorphism && spot.suit_perms.len() > 1;
                let valid = if use_iso {
                    spot.perms_fixing(&dealt)
                } else {
                    Vec::new()
                };
                for c in 0..52u8 {
                    if spot.tree.children[cs + c as usize] == SENTINEL || dealt.contains(c) {
                        continue;
                    }
                    let mut rep = c;
                    if use_iso {
                        for &k in &valid {
                            let pc = crate::cards::permute_card(c, &spot.suit_perms[k]);
                            if pc < rep {
                                rep = pc;
                            }
                        }
                    }
                    rep_of[c as usize] = rep;
                }
                let hands = &spot.hands[self.villain];
                // a representative (and dealable)
                let cards: Vec<u8> = (0..52u8).filter(|&c| rep_of[c as usize] == c).collect();
                let below: Vec<ProfileLocks> = cards
                    .into_par_iter()
                    .map(|c| {
                        let orbit = rep_of.iter().filter(|&&r| r == c).count() as f64;
                        let child = spot.tree.children[cs + c as usize];
                        let cm = 1u64 << c;
                        let child_weight = chance_weight * (orbit / divisor);
                        let mut r = vec![0f32; hands.len()];
                        for (i, hand) in hands.iter().enumerate() {
                            if hand.mask & cm == 0 {
                                r[i] = reach[i];
                            }
                        }
                        let mut part = ProfileLocks::default();
                        let (dealt, history) = (dealt.push(c), history.next_street());
                        self.node(child, &r, child_weight, dealt, history, 0.0, &mut part);
                        part
                    })
                    .collect();
                for part in below {
                    found.append(part);
                }
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                let a0 = node.actions_start as usize;
                let acts = &spot.tree.actions[a0..a0 + na];
                let actor = node.player as usize;
                let nh = spot.hands[actor].len();
                let own = (actor == self.villain).then(|| {
                    self.lock_node(
                        node_idx,
                        node,
                        acts,
                        reach,
                        chance_weight,
                        history,
                        size,
                        found,
                    )
                });
                let mut r = vec![0f32; if own.is_some() { nh } else { 0 }];
                for (a, act) in acts.iter().enumerate() {
                    let child = spot.tree.children[node.children_start as usize + a];
                    let next = history.after(actor, act);
                    let size = if act.is_aggressive() {
                        self.solver
                            .counts_as(node, spot.tree.nodes[child as usize].put[actor])
                    } else {
                        size
                    };
                    match &own {
                        Some((sigma, _)) => {
                            let played = &sigma[a * nh..(a + 1) * nh];
                            for ((r, &w), &s) in r.iter_mut().zip(reach).zip(played) {
                                *r = w * s;
                            }
                            self.node(child, &r, chance_weight, dealt, next, size, found);
                        }
                        None => self.node(child, reach, chance_weight, dealt, next, size, found),
                    }
                }
                // the nodes below have used it: into its lock
                if let Some((sigma, Some(lock))) = own {
                    found.locks[lock].1 = sigma;
                }
            }
            _ => {}
        }
    }

    /// How the villain plays `node` in the solve.
    fn solved(&self, node: &crate::tree::Node, weights: &mut values::Weights) -> Vec<f32> {
        let nh = self.solver.spot.hands[self.villain].len();
        let mut sigma = vec![0f32; node.num_children as usize * nh];
        values::solved(self.solver, node, nh, &mut sigma, weights);
        sigma
    }

    /// Build the lock for one villain node; returns the sigma the villain
    /// plays there, and the place in `found` of the fresh lock it belongs to
    /// (none for a pre-existing manual lock).
    #[allow(clippy::too_many_arguments)]
    fn lock_node(
        &self,
        node_idx: u32,
        node: &crate::tree::Node,
        acts: &[Action],
        reach: &[f32],
        chance_weight: f64,
        history: BettingHistory,
        size: f64,
        found: &mut ProfileLocks,
    ) -> (Vec<f32>, Option<usize>) {
        let (villain, stats) = (self.villain, self.stats);
        let na = acts.len();
        let nh = self.solver.spot.hands[villain].len();
        let st = (node.street as usize).min(2);
        let aggressor = history.aggressor;

        // classify: indices of fold / passive (check|call) / aggressive acts
        let mut fold_i = None;
        let mut passive_i = None;
        let mut aggro: Vec<(usize, f64)> = Vec::new();
        for (a, act) in acts.iter().enumerate() {
            match act {
                Action::Fold => fold_i = Some(a),
                Action::Check | Action::Call(_) => passive_i = Some(a),
                Action::Bet(x) | Action::Raise(x) => aggro.push((a, *x)),
            }
        }
        let facing = fold_i.is_some();
        // each size in percent of the pot, the way the menu states it: a bet
        // against the pot, a raise against the pot once the bet is called
        let pot = node.put[0] + node.put[1];
        let owed = (node.put[1 - villain] - node.put[villain]).max(0.0);
        let call_to = acts.iter().find_map(|a| match a {
            Action::Call(x) => Some(*x),
            _ => None,
        });
        let sizes: Vec<(usize, f64)> = aggro
            .iter()
            .map(|&(a, to)| {
                let pct = match call_to {
                    Some(c) => (to - c) / (pot + owed).max(1e-9),
                    None => to / pot.max(1e-9),
                };
                (a, pct * 100.0)
            })
            .collect();
        let pref = stats.preferred_size(&sizes);

        // pre-existing manual lock wins (point read > profile), like preflop
        if let Some(lbl) = self.solver.lock_labels.get(&node_idx) {
            if !lbl.starts_with(PROFILE_LABEL) {
                return (self.solver.locks[&node_idx].clone(), None);
            }
        }
        let lock = Some(found.locks.len());

        // Contextual no-initiative bets are bounded tilts of ALL solved bet
        // sizes, not a rake to a pooled frequency or a forced min/max size.
        if !facing && (aggressor != Some(villain) || !history.known) {
            if let Some(data) = &stats.contextual_betting {
                let mut sigma = self.solved(node, &mut found.weights);
                let evidence = adjust_betting(
                    &mut sigma,
                    acts,
                    reach,
                    data,
                    history.kind(villain, node.street),
                    node.street,
                    self.pot_type,
                );
                let mass: f64 = reach.iter().map(|&w| w as f64).sum::<f64>() * chance_weight;
                if !aggro.is_empty() {
                    found.played.push(Played {
                        row: 7,
                        mass,
                        wanted: mass * evidence.target as f64 / 100.0,
                        done: mass * evidence.achieved as f64 / 100.0,
                    });
                }
                let label = format!(
                    "{PROFILE_LABEL} {} {} {:.1}% ({} observations; bounded, solved hand/size mix)",
                    ["flop", "turn", "river"][st],
                    evidence.kind,
                    evidence.achieved,
                    evidence.opportunities
                );
                found.locks.push((node_idx, Vec::new(), label));
                if node_idx == 0 {
                    found.root_evidence = Some(evidence);
                }
                return (sigma, lock);
            }
        }

        let mut target = vec![0f32; na];

        let label = if facing {
            let f = stats.fold_at(st, size) as f32;
            let mut r = (stats.raise_at(st, size) as f32).min(1.0 - f);
            if pref.is_none() {
                r = 0.0; // facing an all-in: no raise exists, mass goes to call
            }
            target[fold_i.unwrap()] = f;
            if let Some(ci) = passive_i {
                target[ci] = (1.0 - f - r).max(0.0);
            }
            if let Some(pi) = pref {
                target[pi] = r;
            }
            format!(
                "{PROFILE_LABEL} {} fold {:.0}% / raise {:.0}%",
                ["flop", "turn", "river"][st],
                f * 100.0,
                r * 100.0
            )
        } else {
            let with_init = aggressor == Some(villain);
            let leading = history.leads_into(villain);
            let bf_pct = if with_init {
                stats.cbet[st]
            } else {
                stats.no_initiative_pct(leading)
            };
            let mut bf = (bf_pct / 100.0).clamp(0.0, 1.0);
            if pref.is_none() {
                bf = 0.0;
            }
            if let Some(ci) = passive_i {
                target[ci] = 1.0 - bf;
            }
            if let Some(pi) = pref {
                target[pi] = bf;
            }
            format!(
                "{PROFILE_LABEL} {} {} {:.0}%",
                ["flop", "turn", "river"][st],
                if with_init {
                    "c-bet"
                } else if leading {
                    "lead"
                } else {
                    "stab"
                },
                bf * 100.0
            )
        };

        let mut sigma = self.solved(node, &mut found.weights);
        // A usual bet size names one size, often one the solve hardly uses.
        // Each hand first moves all its betting onto that size, so who bets
        // still comes from how much the solve bets the hand at any size,
        // not from the sliver it put on this one.
        if let (Some(_), Some(pi)) = (stats.bet_pct, pref) {
            let mut all = vec![0f32; nh];
            for &(a, _) in &aggro {
                for (all, x) in all.iter_mut().zip(&mut sigma[a * nh..(a + 1) * nh]) {
                    *all += std::mem::take(x);
                }
            }
            sigma[pi * nh..(pi + 1) * nh].copy_from_slice(&all);
        }
        rake_to_target(&mut sigma, na, nh, reach, &target);
        found.locks.push((node_idx, Vec::new(), label));

        // achieved-frequency accounting (reach-weighted): of all bets and
        // raises only the preferred size has a target, the others are at zero
        let play = |a: Option<usize>| &sigma[a.unwrap_or(0) * nh..][..nh];
        let (mut raw_mass, mut folds, mut bets) = (0f64, 0f64, 0f64);
        for ((&w, &fold), &bet) in reach.iter().zip(play(fold_i)).zip(play(pref)) {
            raw_mass += w as f64;
            folds += w as f64 * fold as f64;
            bets += w as f64 * bet as f64;
        }
        let share_of = |done: f64| done / raw_mass.max(1e-12);
        let mass = raw_mass * chance_weight;
        // aggro rows only count nodes where an aggressive action EXISTS —
        // a street with no raise size configured can't meet any raise
        // target, and folding that impossibility into the average misleads
        let mut count = |row: usize, wanted: f64, done: f64| {
            found.played.push(Played {
                row,
                mass,
                wanted: mass * wanted,
                done: mass * done,
            });
        };
        let share = |pct: f32| pct as f64 / 100.0;
        if facing {
            count(3 + st, stats.fold_at(st, size), share_of(folds));
            if pref.is_some() {
                count(6, stats.raise_at(st, size), share_of(bets));
            }
        } else if pref.is_some() {
            let (row, wanted) = if aggressor == Some(villain) {
                (st, stats.cbet[st])
            } else if history.leads_into(villain) {
                (7, stats.no_initiative_pct(true))
            } else {
                (8, stats.no_initiative_pct(false))
            };
            count(row, share(wanted), share_of(bets));
        }
        (sigma, lock)
    }
}

// ===================== M5: realization observations ========================

/// One 169-class observation at a solved flop root — the raw material for
/// calibrating the Preflop Lab's equity-realization model. r_obs =
/// EV / (pot × EQ): how much of its raw equity share the class actually
/// converts under solved postflop play (1.0 = exactly its share).
#[derive(Debug, Clone, Serialize)]
pub struct RealizationObs {
    pub board: String,
    /// 0 = OOP, 1 = IP.
    pub player: u8,
    /// Postflop acting order in [-0.5, +0.5]: OOP -0.5, IP +0.5 (the
    /// preflop model's pos_frac convention).
    pub pos_frac: f64,
    /// Effective stack / pot at the flop root.
    pub spr: f64,
    pub n_players: u8,
    /// 169-class index in the preflop lattice convention, plus its label.
    pub class: usize,
    pub label: String,
    pub reach: f64,
    pub eq: f64,
    pub ev: f64,
    pub r_obs: f64,
}

impl Solver {
    /// Per-class realization observations at the root for chip EV games.
    /// Classes with reach under 1% of the busiest class are dropped
    /// (noise), as are classes with negligible equity (r_obs explodes).
    pub fn realization_observations(&self) -> Result<Vec<RealizationObs>, String> {
        use crate::preflop::equity::{class_index, class_label};
        let tc = &self.spot.tree.config;
        if !tc.chip_ev() {
            return Err("equity realization requires chip EV".into());
        }
        let view = self.node_view(&[])?;
        let pot = tc.starting_pot;
        let spr = tc.effective_stack / pot.max(1e-9);
        let mut out = Vec::new();
        for (p, player) in view.players.iter().enumerate() {
            let mut w = vec![0f64; 169];
            let mut wv = vec![0f64; 169];
            let mut se = vec![0f64; 169];
            let mut sv = vec![0f64; 169];
            for h in &player.hands {
                let (eq, ev) = match (h.eq, h.ev) {
                    (Some(a), Some(b)) => (a as f64, b as f64),
                    _ => continue,
                };
                let (r1, r2) = (rank(h.c1), rank(h.c2));
                let (hi, lo) = if r1 >= r2 { (r1, r2) } else { (r2, r1) };
                let k = class_index(hi, lo, suit(h.c1) == suit(h.c2));
                // eq/ev means weight by reach x valid (per-hand values are
                // normalized by valid, so only the pair mass aggregates
                // consistently); the reach output stays plain reach mass —
                // it is the fit's observation weight, not an EV aggregate
                let pw = h.reach as f64 * h.valid as f64;
                w[k] += h.reach as f64;
                wv[k] += pw;
                se[k] += pw * eq;
                sv[k] += pw * ev;
            }
            let wmax = w.iter().cloned().fold(0.0f64, f64::max);
            for k in 0..169 {
                if w[k] <= 0.0 || w[k] < wmax * 0.01 || wv[k] <= 0.0 {
                    continue;
                }
                let (eq, ev) = (se[k] / wv[k], sv[k] / wv[k]);
                if eq < 0.02 {
                    continue;
                }
                out.push(RealizationObs {
                    board: self.spot.config.board.clone(),
                    player: p as u8,
                    pos_frac: if p == 0 { -0.5 } else { 0.5 },
                    spr,
                    n_players: 2,
                    class: k,
                    label: class_label(k),
                    reach: w[k],
                    eq,
                    ev,
                    r_obs: ev / (pot * eq),
                });
            }
        }
        Ok(out)
    }
}
