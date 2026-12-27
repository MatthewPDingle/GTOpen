//! Terminal counterfactual values for three players.
//!
//! For traverser hand h and opponents q, r every terminal needs
//!
//!   cfv(h) = sum over compatible (hq, hr) of pi_q(hq) pi_r(hr) u(h, hq, hr)
//!
//! where u depends only on how each opponent's hand compares with h (weaker,
//! tied, stronger) — see `payoff_table`. Writing each comparison class as a
//! difference of cumulative sets L (weaker), Q (weaker or tied) and A (all)
//! turns cfv(h) into a few "pair masses" M(X, Y)(h): the reach of compatible
//! opponent pairs with hq in X and hr in Y, both avoiding h's cards. `pairs`
//! keeps those exactly while hands are added, so a showdown walks all hands
//! once in strength order.

use std::cell::RefCell;

use super::{
    game::{MwRiverEval, MwSpot, Place, NO_HAND},
    pairs::{Pairs, Real},
    tree::{others, MwNode, NP},
};

/// Basis indices for the cumulative sets.
const L: usize = 0;
const Q: usize = 1;
const A: usize = 2;

/// Category (weaker / tied / stronger) indicator in the (L, Q, A) basis.
const B: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [-1.0, 1.0, 0.0], [0.0, -1.0, 1.0]];

/// Coefficients C[X][Y] with cfv(h) = sum C[X][Y] M(X, Y)(h).
pub fn basis_coeffs(pay: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut c = [[0.0; 3]; 3];
    for x in 0..3 {
        for y in 0..3 {
            let mut v = 0.0;
            for cq in 0..3 {
                for cr in 0..3 {
                    v += pay[cq][cr] * B[cq][x] * B[cr][y];
                }
            }
            c[x][y] = if v.abs() < 1e-12 { 0.0 } else { v };
        }
    }
    c
}

/// What the terminals of one thread work with.
pub struct Scratch<R> {
    pairs: Box<Pairs<R>>,
    /// The hands of one strength alone (three hands that all tie).
    ties: Box<Pairs<R>>,
    /// The hands each opponent holds, weak to strong, then `LAST`.
    held: [Vec<Held>; 2],
    count: [usize; 2],
    /// Values by hand.
    sums: Vec<f64>,
}

/// One hand of an opponent.
#[derive(Clone, Copy)]
struct Held {
    weight: f32,
    class: u16,
    cards: [u8; 2],
}

/// Stronger than any hand, so a walk stops there.
const LAST: Held = Held {
    weight: 0.0,
    class: u16::MAX,
    cards: [0; 2],
};

impl<R: Real> Default for Scratch<R> {
    fn default() -> Self {
        Scratch {
            pairs: Pairs::boxed(),
            ties: Pairs::boxed(),
            held: Default::default(),
            count: [0; 2],
            sums: Vec::new(),
        }
    }
}

/// Precision of the sums: f32 while solving, f64 for the numbers shown.
pub trait Precision: Real + 'static {
    fn scratch<T>(work: impl FnOnce(&mut Scratch<Self>) -> T) -> T;
}

macro_rules! precision {
    ($t:ty) => {
        impl Precision for $t {
            fn scratch<T>(work: impl FnOnce(&mut Scratch<$t>) -> T) -> T {
                thread_local! {
                    static SCRATCH: RefCell<Scratch<$t>> = RefCell::default();
                }
                SCRATCH.with(|s| work(&mut s.borrow_mut()))
            }
        }
    };
}
precision!(f32);
precision!(f64);

/// Counterfactual values for player `p` at a terminal. `dealt` lists the
/// cards dealt below the root board (needed for showdowns). `out` is fully
/// overwritten; hands that cannot reach this terminal get 0 or values the
/// caller masks. `mass` gets `compatible_mass` for these reaches.
pub fn terminal_cfv<R: Precision>(
    spot: &MwSpot,
    node: &MwNode,
    dealt: &[u8],
    p: usize,
    reach: [&[f32]; NP],
    out: &mut [f32],
    mass: Option<&mut [f32]>,
) {
    let pay = spot.payoff_table(node, p);
    let coef = basis_coeffs(&pay);
    let (q, r) = others(p);
    let only_all = (0..3).all(|x| (0..3).all(|y| (x == A && y == A) || coef[x][y] == 0.0));
    if only_all || node.kind != super::tree::KIND_TERM_SHOWDOWN {
        all_mass::<R>(spot, p, q, r, reach[q], reach[r], coef[A][A], out);
        if let Some(mass) = mass {
            all_mass::<R>(spot, p, q, r, reach[q], reach[r], 1.0, mass);
        }
    } else {
        let eval = spot.river.get(dealt);
        showdown::<R>(eval, p, q, r, reach[q], reach[r], &coef, out, mass);
    }
    if let (Some(icm), super::tree::KIND_TERM_SHOWDOWN) = (&spot.icm, node.kind) {
        let order = icm.order(node, p);
        if order != [0.0; 4] {
            icm_order_terms(
                spot,
                order,
                node,
                spot.river.get(dealt),
                p,
                q,
                r,
                reach,
                out,
            );
        }
    }
}

/// Adds the ICM corrections for the opponents' order (see `multiway::icm`).
#[allow(clippy::too_many_arguments)]
fn icm_order_terms(
    spot: &MwSpot,
    order: [f64; 4],
    node: &MwNode,
    eval: &MwRiverEval,
    p: usize,
    q: usize,
    r: usize,
    reach: [&[f32]; NP],
    out: &mut [f32],
) {
    let folded = node.live & (1 << p) == 0;
    let first = order[0] != 0.0 || order[1] != 0.0;
    let second = !folded && (order[2] != 0.0 || order[3] != 0.0);
    if !first && !second {
        return;
    }
    let Some(state) = OrderState::new(spot, eval, q, r, reach[q], reach[r]) else {
        return;
    };
    let hands = &spot.hands[p];
    let rk = &eval.rank_pair;
    let work = |i: usize, o: &mut f32| {
        let h = &hands[i];
        let (h1, h2) = (h.c1 as usize, h.c2 as usize);
        let sh = rk[h1 * 52 + h2] as i64;
        if sh == 0 {
            return;
        }
        if folded {
            let (w, t) = state.mass(h1, h2, sh, NEG_INF, POS_INF);
            *o += (order[0] * w + order[1] * t) as f32;
        } else {
            if first {
                let (w, t) = state.mass(h1, h2, sh, sh, POS_INF);
                *o += (order[0] * w + order[1] * t) as f32;
            }
            if second {
                let (w, t) = state.mass(h1, h2, sh, NEG_INF, sh);
                *o += (order[2] * w + order[3] * t) as f32;
            }
        }
    };
    use rayon::prelude::*;
    out.par_iter_mut().enumerate().for_each(|(i, o)| work(i, o));
}

/// Dense 52x52 reach matrix of one opponent (P[a*52+b] = reach of combo ab).
fn dense(spot: &MwSpot, o: usize, reach: &[f32], list: &[(u32, u16)]) -> Vec<f64> {
    let mut m = vec![0f64; 52 * 52];
    for &(_, j) in list {
        let w = reach[j as usize] as f64;
        let h = &spot.hands[o][j as usize];
        let (a, b) = (h.c1 as usize, h.c2 as usize);
        m[a * 52 + b] = w;
        m[b * 52 + a] = w;
    }
    m
}

/// Reach mass of the opponents' compatible hand pairs for each of p's hands
/// (the normalizer that turns counterfactual values into per-hand EVs). 0 for
/// a hand that no pair fits beside: the sums can leave a crumb there, and a
/// value divided by it is any number.
pub fn compatible_mass(spot: &MwSpot, p: usize, reach: [&[f32]; NP], out: &mut [f32]) {
    let (q, r) = others(p);
    all_mass::<f64>(spot, p, q, r, reach[q], reach[r], 1.0, out);
    let all = |o: usize| reach[o].iter().map(|&w| w as f64).sum::<f64>();
    let crumb = 1e-12 * all(q) * all(r);
    for mass in out {
        if (*mass as f64) < crumb {
            *mass = 0.0;
        }
    }
}

/// Values for a player who has folded: whatever the others still do, the chips
/// put in are gone. (Not under ICM, where it matters who wins them.)
pub fn folded_cfv<R: Precision>(
    spot: &MwSpot,
    node: &MwNode,
    p: usize,
    reach: [&[f32]; NP],
    out: &mut [f32],
) {
    let (q, r) = others(p);
    let lost = -(node.put[p] as f64);
    all_mass::<R>(spot, p, q, r, reach[q], reach[r], lost, out);
}

/// Fold terminals and anything else whose payoff ignores hand strength:
/// cfv(h) = amount * M(A, A)(h).
#[allow(clippy::too_many_arguments)]
fn all_mass<R: Precision>(
    spot: &MwSpot,
    p: usize,
    q: usize,
    r: usize,
    reach_q: &[f32],
    reach_r: &[f32],
    amount: f64,
    out: &mut [f32],
) {
    let held = |reach: &[f32]| reach.iter().filter(|&&w| w != 0.0).count();
    let (nq, nr) = (held(reach_q), held(reach_r));
    if nq == 0 || nr == 0 || amount == 0.0 {
        out.fill(0.0);
        return;
    }
    // Only the hands that come second cost work, so the fewer do.
    let ((o1, w1), (o2, w2)) = if nq > nr {
        ((q, reach_q), (r, reach_r))
    } else {
        ((r, reach_r), (q, reach_q))
    };
    R::scratch(|Scratch { pairs, .. }| {
        pairs.clear();
        for (h, &w) in spot.hands[o1].iter().zip(w1).filter(|x| *x.1 != 0.0) {
            pairs.load(0, [h.c1, h.c2], w);
        }
        for (h, &w) in spot.hands[o2].iter().zip(w2).filter(|x| *x.1 != 0.0) {
            pairs.add(1, [h.c1, h.c2], w);
        }
        for (h, o) in spot.hands[p].iter().zip(out) {
            *o = (amount * pairs.beside([h.c1, h.c2])) as f32;
        }
    });
}

/// What a walk over the hands in strength order reads at p's hands of one
/// strength: `low` before the tied hands are in, `half` with q's in, `tied`
/// with both in, `three` of the pairs that both tie.
#[derive(Clone, Copy, Default)]
struct Reads {
    low: f64,
    half: f64,
    tied: f64,
    three: f64,
}

/// River showdown.
#[allow(clippy::too_many_arguments)]
fn showdown<R: Precision>(
    eval: &MwRiverEval,
    p: usize,
    q: usize,
    r: usize,
    reach_q: &[f32],
    reach_r: &[f32],
    coef: &[[f64; 3]; 3],
    out: &mut [f32],
    mass: Option<&mut [f32]>,
) {
    let c = coef;
    // M(L, Q) = M(L, L) + M(Q, Q) - M(Q, L) - M(tied, tied)
    let walks = [
        // both hands count
        Reads {
            low: c[L][L] + c[L][Q],
            half: c[Q][L] - c[L][Q],
            tied: c[Q][Q] + c[L][Q],
            three: -c[L][Q],
        },
        // q's hand counts, r's only blocks cards
        Reads {
            low: c[L][A],
            tied: c[Q][A],
            ..Default::default()
        },
        // the other way round
        Reads {
            low: c[A][L],
            tied: c[A][Q],
            ..Default::default()
        },
    ];
    let asked = |w: &Reads| w.low != 0.0 || w.half != 0.0 || w.tied != 0.0 || w.three != 0.0;
    let none = !walks.iter().any(asked);
    R::scratch(|scratch| {
        for (k, (o, reach)) in [(q, reach_q), (r, reach_r)].into_iter().enumerate() {
            scratch.count[k] = hold(&eval.places[o], reach, &mut scratch.held[k]);
        }
        scratch.sums.clear();
        scratch.sums.resize(out.len(), 0.0);
        for (i, in_order) in [[true, true], [true, false], [false, true]]
            .into_iter()
            .enumerate()
        {
            if asked(&walks[i]) || (none && i == 1) {
                walk(&eval.places[p], in_order, &walks[i], scratch);
            }
        }
        // A walk ends with every hand in.
        let mut mass = mass;
        if let Some(mass) = &mut mass {
            mass.fill(0.0);
        }
        if mass.is_some() || c[A][A] != 0.0 {
            for h in &eval.places[p] {
                let all = scratch.pairs.beside(h.cards);
                scratch.sums[h.hand as usize] += c[A][A] * all;
                if let Some(mass) = &mut mass {
                    mass[h.hand as usize] = all as f32;
                }
            }
        }
        for (o, &v) in out.iter_mut().zip(&scratch.sums) {
            *o = v as f32;
        }
    });
}

/// Collects the hands of `places` with any reach, then `LAST`. How many.
fn hold(places: &[Place], reach: &[f32], held: &mut Vec<Held>) -> usize {
    if held.len() <= places.len() {
        held.resize(places.len() + 1, LAST);
    }
    let mut n = 0;
    for h in places {
        let weight = reach[h.hand as usize];
        held[n] = Held {
            weight,
            class: h.class,
            cards: h.cards,
        };
        n += (weight != 0.0) as usize; // no branch: which hands have none is hard to guess
    }
    held[n] = LAST;
    n
}

/// One walk over the hands from weak to strong. An opponent who is not
/// `in_order` has all hands in from the start.
fn walk<R: Real>(mine: &[Place], in_order: [bool; 2], reads: &Reads, scratch: &mut Scratch<R>) {
    let Scratch {
        pairs,
        ties,
        held,
        count,
        sums,
    } = scratch;
    // each opponent's first hand that is not in yet
    let mut next = [0usize; 2];
    pairs.clear();
    for k in 0..2 {
        if !in_order[k] {
            next[k] = count[k];
            for h in &held[k][..next[k]] {
                pairs.load(k, h.cards, h.weight);
            }
        }
    }
    let read = |pairs: &Pairs<R>, group: &[Place], factor: f64, sums: &mut [f64]| {
        for h in group {
            sums[h.hand as usize] += factor * pairs.beside(h.cards);
        }
    };
    for group in mine.chunk_by(|a, b| a.class == b.class) {
        let class = group[0].class;
        for k in 0..2 {
            while held[k][next[k]].class < class {
                let h = held[k][next[k]];
                pairs.add(k, h.cards, h.weight);
                next[k] += 1;
            }
        }
        // What is due is read just before the sets change, or at the end.
        let mut due = reads.low;
        let from = next;
        for (k, then) in [reads.half, reads.tied].into_iter().enumerate() {
            if held[k][next[k]].class == class {
                if due != 0.0 {
                    read(pairs, group, due, sums);
                    due = 0.0;
                }
                while held[k][next[k]].class == class {
                    let h = held[k][next[k]];
                    pairs.add(k, h.cards, h.weight);
                    next[k] += 1;
                }
            }
            due += then;
        }
        if due != 0.0 {
            read(pairs, group, due, sums);
        }
        if reads.three != 0.0 && next[0] > from[0] && next[1] > from[1] {
            // only the hands that come second cost work, so the fewer do
            let tied = [0, 1].map(|k| &held[k][from[k]..next[k]]);
            let few = (tied[1].len() < tied[0].len()) as usize;
            for h in tied[1 - few] {
                ties.load(1 - few, h.cards, h.weight);
            }
            for h in tied[few] {
                ties.add(few, h.cards, h.weight);
            }
            read(ties, group, reads.three, sums);
            ties.take_out(tied.into_iter().flatten().map(|h| h.cards));
        }
    }
    for k in 0..2 {
        for h in &held[k][next[k]..count[k]] {
            pairs.add(k, h.cards, h.weight);
        }
    }
}

/// Showdown equity of each of p's hands: the share of one pot p wins when
/// the hand is checked down from here against the players still in, over
/// the other players' reach (card removal exact, a folded player's cards
/// included) and every runout still to come. NaN for a hand no opponent
/// holding is compatible with, and for every hand of a player who folded.
///
/// `mass` is `compatible_mass` for p (the reach of compatible opponent hand
/// pairs). Every such pair leaves the same number of runouts, so the sum of
/// the per-runout masses is `mass` times that count.
pub fn showdown_equity(
    spot: &MwSpot,
    live: u8,
    dealt: &[u8],
    p: usize,
    reach: [&[f32]; NP],
    mass: &[f32],
) -> Vec<f32> {
    use rayon::prelude::*;
    let nh = spot.hands[p].len();
    if live & (1 << p) == 0 {
        return vec![f32::NAN; nh];
    }
    let (q, r) = others(p);
    let in_q = live & (1 << q) != 0;
    let in_r = live & (1 << r) != 0;
    let dead = dealt.iter().fold(spot.board_mask, |m, &c| m | (1u64 << c));
    if !in_q && !in_r {
        return spot.hands[p]
            .iter()
            .zip(mass)
            .map(|(h, &m)| {
                if h.mask & dead == 0 && m > 0.0 {
                    1.0
                } else {
                    f32::NAN
                }
            })
            .collect();
    }
    // pay[cq][cr]: p's share given how each opponent compares (0 weaker,
    // 1 tied, 2 stronger); a folded opponent never counts.
    let mut pay = [[0.0f64; 3]; 3];
    for (cq, row) in pay.iter_mut().enumerate() {
        for (cr, v) in row.iter_mut().enumerate() {
            let mut ties = 1.0;
            let mut best = true;
            for (alive, c) in [(in_q, cq), (in_r, cr)] {
                if alive {
                    match c {
                        0 => {}
                        1 => ties += 1.0,
                        _ => best = false,
                    }
                }
            }
            *v = if best { 1.0 / ties } else { 0.0 };
        }
    }
    let coef = basis_coeffs(&pay);
    let board_len = spot.board.len() + dealt.len();
    let free: Vec<u8> = (0..52u8).filter(|&c| dead & (1u64 << c) == 0).collect();
    let mut runouts: Vec<Vec<u8>> = Vec::new();
    match 5 - board_len {
        0 => runouts.push(dealt.to_vec()),
        1 => {
            for &c in &free {
                let mut d = dealt.to_vec();
                d.push(c);
                runouts.push(d);
            }
        }
        _ => {
            for (i, &a) in free.iter().enumerate() {
                for &b in &free[i + 1..] {
                    runouts.push(vec![a, b]);
                }
            }
        }
    }
    // Runouts a compatible hand triple (six cards) leaves open.
    let left = (52 - board_len - 6) as f64;
    let count = match 5 - board_len {
        0 => 1.0,
        1 => left,
        _ => left * (left - 1.0) / 2.0,
    };
    let won = runouts
        .par_iter()
        .fold(
            || (vec![0f64; nh], vec![0f32; nh]),
            |(mut acc, mut buf), d| {
                showdown::<f64>(
                    spot.river.get(d),
                    p,
                    q,
                    r,
                    reach[q],
                    reach[r],
                    &coef,
                    &mut buf,
                    None,
                );
                for (a, &b) in acc.iter_mut().zip(buf.iter()) {
                    *a += b as f64;
                }
                (acc, buf)
            },
        )
        .map(|(acc, _)| acc)
        .reduce(
            || vec![0f64; nh],
            |mut a, b| {
                for (x, y) in a.iter_mut().zip(b) {
                    *x += y;
                }
                a
            },
        );
    spot.hands[p]
        .iter()
        .zip(won.iter().zip(mass))
        .map(|(h, (&w, &m))| {
            if h.mask & dead == 0 && m > 0.0 {
                (w / (m as f64 * count)).clamp(0.0, 1.0) as f32
            } else {
                f32::NAN
            }
        })
        .collect()
}

/// O(n^3) reference used by tests.
pub fn terminal_cfv_brute(
    spot: &MwSpot,
    node: &MwNode,
    dealt: &[u8],
    p: usize,
    reach: [&[f32]; NP],
) -> Vec<f64> {
    let pay = spot.payoff_table(node, p);
    let (q, r) = others(p);
    let showdown = node.kind == super::tree::KIND_TERM_SHOWDOWN;
    let eval = if showdown {
        Some(spot.river.get(dealt))
    } else {
        None
    };
    let mut dmask = 0u64;
    for &c in dealt {
        dmask |= 1u64 << c;
    }
    let rank = |o: usize, j: usize| -> u32 {
        let h = &spot.hands[o][j];
        eval.unwrap().rank[crate::cards::combo_index(h.c1, h.c2)]
    };
    let cat = |mine: u32, theirs: u32| {
        if theirs < mine {
            0
        } else if theirs == mine {
            1
        } else {
            2
        }
    };
    let cache = std::sync::Mutex::new(std::collections::HashMap::new());
    spot.hands[p]
        .iter()
        .enumerate()
        .map(|(i, h)| {
            if h.mask & dmask != 0 {
                return 0.0;
            }
            let mut v = 0f64;
            for (jq, hq) in spot.hands[q].iter().enumerate() {
                if hq.mask & (h.mask | dmask) != 0 {
                    continue;
                }
                for (jr, hr) in spot.hands[r].iter().enumerate() {
                    if hr.mask & (h.mask | hq.mask | dmask) != 0 {
                        continue;
                    }
                    let w = reach[q][jq] as f64 * reach[r][jr] as f64;
                    if w == 0.0 {
                        continue;
                    }
                    let u = match (&spot.icm, showdown) {
                        // Exact: every player's hand strength.
                        (Some(icm), true) => {
                            let mut st = [0i32; NP];
                            st[p] = rank(p, i) as i32;
                            st[q] = rank(q, jq) as i32;
                            st[r] = rank(r, jr) as i32;
                            icm.values(node, st, &mut cache.lock().unwrap())[p]
                        }
                        (_, true) => {
                            let s = rank(p, i);
                            pay[cat(s, rank(q, jq))][cat(s, rank(r, jr))]
                        }
                        _ => pay[0][0],
                    };
                    v += w * u;
                }
            }
            v
        })
        .collect()
}

// --- Ordered pair masses (ICM) -------------------------------------------

/// Borrowed view over a sorted strength slice and its exclusive prefix sums.
#[derive(Clone, Copy)]
struct CumSlice<'a> {
    s: &'a [u32],
    /// c[k] = sum of weights[..k].
    c: &'a [f64],
}

impl CumSlice<'_> {
    /// Sum over strengths < t.
    #[inline]
    fn below(&self, t: i64) -> f64 {
        self.c[self.s.partition_point(|&x| (x as i64) < t)]
    }
    /// Sum over lo < strength < hi.
    #[inline]
    fn range(&self, lo: i64, hi: i64) -> f64 {
        if hi <= lo + 1 {
            0.0
        } else {
            self.below(hi) - self.below(lo + 1)
        }
    }
    #[inline]
    fn eq(&self, t: i64) -> f64 {
        self.below(t + 1) - self.below(t)
    }
    /// Sum over strengths >= t.
    #[inline]
    fn from(&self, t: i64) -> f64 {
        self.c[self.c.len() - 1] - self.below(t)
    }
}

/// One opponent's cumulative sums in flat CSR layout: all hands and, per card,
/// the hands holding it. For card `c`, strengths live at
/// `card_s[card_off[c]..card_off[c + 1]]` and prefix sums at
/// `card_c[card_off[c] + c..card_off[c + 1] + c + 1]`.
struct OppCum {
    all_s: Vec<u32>,
    all_c: Vec<f64>,
    card_off: [usize; 53],
    card_s: Vec<u32>,
    card_c: Vec<f64>,
    /// Per-card individual weights, populated only when `keep_w` is set.
    card_w: Vec<f64>,
}

/// Extra cumulative weight channel reusing an existing `OppCum`'s CSR layout.
struct OppExtra {
    all_c: Vec<f64>,
    card_c: Vec<f64>,
}

impl OppCum {
    fn new(
        spot: &MwSpot,
        o: usize,
        sorted: &[(u32, u16)],
        weight: impl Fn(usize) -> f64,
        keep_w: bool,
    ) -> OppCum {
        let mut counts = [0usize; 52];
        for &(_, j) in sorted {
            let h = &spot.hands[o][j as usize];
            counts[h.c1 as usize] += 1;
            counts[h.c2 as usize] += 1;
        }
        let mut card_off = [0usize; 53];
        for c in 0..52 {
            card_off[c + 1] = card_off[c] + counts[c];
        }
        let total = card_off[52];
        let mut all_s = Vec::with_capacity(sorted.len());
        let mut all_c = Vec::with_capacity(sorted.len() + 1);
        all_c.push(0.0);
        let mut all_sum = 0.0;
        let mut card_s = vec![0u32; total];
        let mut card_c = vec![0.0f64; total + 52];
        let mut card_w = if keep_w {
            vec![0.0f64; total]
        } else {
            Vec::new()
        };
        let mut pos = [0usize; 52];
        pos.copy_from_slice(&card_off[..52]);
        let mut running = [0.0f64; 52];
        for &(st, j) in sorted {
            let w = weight(j as usize);
            all_s.push(st);
            all_sum += w;
            all_c.push(all_sum);
            let h = &spot.hands[o][j as usize];
            for c in [h.c1 as usize, h.c2 as usize] {
                let k = pos[c];
                pos[c] = k + 1;
                card_s[k] = st;
                if keep_w {
                    card_w[k] = w;
                }
                running[c] += w;
                card_c[k + c + 1] = running[c];
            }
        }
        OppCum {
            all_s,
            all_c,
            card_off,
            card_s,
            card_c,
            card_w,
        }
    }

    fn extra(
        &self,
        spot: &MwSpot,
        o: usize,
        sorted: &[(u32, u16)],
        weight: impl Fn(usize) -> f64,
    ) -> OppExtra {
        let mut all_c = Vec::with_capacity(sorted.len() + 1);
        all_c.push(0.0);
        let mut all_sum = 0.0;
        let total = self.card_off[52];
        let mut card_c = vec![0.0f64; total + 52];
        let mut pos = [0usize; 52];
        pos.copy_from_slice(&self.card_off[..52]);
        let mut running = [0.0f64; 52];
        for &(_, j) in sorted {
            let w = weight(j as usize);
            all_sum += w;
            all_c.push(all_sum);
            let h = &spot.hands[o][j as usize];
            for c in [h.c1 as usize, h.c2 as usize] {
                let k = pos[c];
                pos[c] = k + 1;
                running[c] += w;
                card_c[k + c + 1] = running[c];
            }
        }
        OppExtra { all_c, card_c }
    }

    #[inline]
    fn all(&self) -> CumSlice<'_> {
        CumSlice {
            s: &self.all_s,
            c: &self.all_c,
        }
    }

    #[inline]
    fn card(&self, c: usize) -> CumSlice<'_> {
        let lo = self.card_off[c];
        let hi = self.card_off[c + 1];
        CumSlice {
            s: &self.card_s[lo..hi],
            c: &self.card_c[lo + c..hi + c + 1],
        }
    }

    #[inline]
    fn card_sw(&self, c: usize) -> (&[u32], &[f64]) {
        let lo = self.card_off[c];
        let hi = self.card_off[c + 1];
        (&self.card_s[lo..hi], &self.card_w[lo..hi])
    }

    #[inline]
    fn all_with<'a>(&'a self, extra: &'a OppExtra) -> CumSlice<'a> {
        CumSlice {
            s: &self.all_s,
            c: &extra.all_c,
        }
    }

    #[inline]
    fn card_with<'a>(&'a self, extra: &'a OppExtra, c: usize) -> CumSlice<'a> {
        let lo = self.card_off[c];
        let hi = self.card_off[c + 1];
        CumSlice {
            s: &self.card_s[lo..hi],
            c: &extra.card_c[lo + c..hi + c + 1],
        }
    }
}

/// Shared opponent cumulative tables for ordered pair-mass queries.
struct OrderState<'a> {
    spot: &'a MwSpot,
    eval: &'a MwRiverEval,
    r: usize,
    pq: Vec<f64>,
    pr: Vec<f64>,
    qc: OppCum,
    rc: OppCum,
    u: Vec<f64>,
    ut: Vec<f64>,
    uc: OppExtra,
    utc: OppExtra,
}

impl<'a> OrderState<'a> {
    fn new(
        spot: &'a MwSpot,
        eval: &'a MwRiverEval,
        q: usize,
        r: usize,
        reach_q: &[f32],
        reach_r: &[f32],
    ) -> Option<Self> {
        let (sq, sr) = (&eval.sorted[q], &eval.sorted[r]);
        let gone =
            |list: &[(u32, u16)], reach: &[f32]| list.iter().all(|x| reach[x.1 as usize] == 0.0);
        if gone(sq, reach_q) || gone(sr, reach_r) {
            return None;
        }
        let pq = dense(spot, q, reach_q, sq);
        let pr = dense(spot, r, reach_r, sr);
        let rk = &eval.rank_pair;
        let qc = OppCum::new(spot, q, sq, |j| reach_q[j] as f64, true);
        let rc = OppCum::new(spot, r, sr, |j| reach_r[j] as f64, false);
        // Per r hand b: reach times the q mass above b (u) and tied with b
        // (ut), both avoiding b's cards.
        let mut u = vec![0f64; reach_r.len()];
        let mut ut = vec![0f64; reach_r.len()];
        for &(_, j) in sr {
            let j = j as usize;
            let h = &spot.hands[r][j];
            let (b1, b2) = (h.c1 as usize, h.c2 as usize);
            let s = rk[b1 * 52 + b2] as i64;
            let rr = reach_r[j] as f64;
            u[j] = rr
                * (qc.all().range(s, POS_INF)
                    - qc.card(b1).range(s, POS_INF)
                    - qc.card(b2).range(s, POS_INF));
            ut[j] =
                rr * (qc.all().eq(s) - qc.card(b1).eq(s) - qc.card(b2).eq(s) + pq[b1 * 52 + b2]);
        }
        let uc = rc.extra(spot, r, sr, |j| u[j]);
        let utc = rc.extra(spot, r, sr, |j| ut[j]);
        Some(OrderState {
            spot,
            eval,
            r,
            pq,
            pr,
            qc,
            rc,
            u,
            ut,
            uc,
            utc,
        })
    }

    fn mass(&self, h1: usize, h2: usize, sh: i64, lo: i64, hi: i64) -> (f64, f64) {
        let rk = &self.eval.rank_pair;
        let inside = |t: i64| lo < t && t < hi;
        let pr_h = self.pr[h1 * 52 + h2];
        let pq_h = self.pq[h1 * 52 + h2];
        // r mass avoiding h, strictly between lo and t / exactly at t.
        let rh_range = |t: i64| {
            self.rc.all().range(lo, t)
                - self.rc.card(h1).range(lo, t)
                - self.rc.card(h2).range(lo, t)
                + if lo < sh && sh < t { pr_h } else { 0.0 }
        };
        let rh_eq = |t: i64| {
            self.rc.all().eq(t) - self.rc.card(h1).eq(t) - self.rc.card(h2).eq(t)
                + if sh == t { pr_h } else { 0.0 }
        };
        // r's own copy of the combo h, if inside.
        let jr = self.spot.combo_hand[self.r][self.spot.pair_combo[h1 * 52 + h2] as usize];
        let (u_h, ut_h) = if jr != NO_HAND && inside(sh) {
            (self.u[jr as usize], self.ut[jr as usize])
        } else {
            (0.0, 0.0)
        };
        // Singles and pairs of b's cards (u, ut).
        let mut w = self.rc.all_with(&self.uc).range(lo, hi)
            - self.rc.card_with(&self.uc, h1).range(lo, hi)
            - self.rc.card_with(&self.uc, h2).range(lo, hi)
            + u_h;
        let mut t = self.rc.all_with(&self.utc).range(lo, hi)
            - self.rc.card_with(&self.utc, h1).range(lo, hi)
            - self.rc.card_with(&self.utc, h2).range(lo, hi)
            + ut_h;
        // a strictly between b and hi, not just above b.
        if hi < POS_INF {
            w -= self.qc.all().from(hi) * rh_range(hi);
            for c in 0..52 {
                if c == h1 || c == h2 {
                    continue;
                }
                let qa = self.qc.card(c).from(hi);
                if qa == 0.0 {
                    continue;
                }
                let mut rb = self.rc.card(c).range(lo, hi);
                for hj in [h1, h2] {
                    if inside(rk[c * 52 + hj] as i64) {
                        rb -= self.pr[c * 52 + hj];
                    }
                }
                w += qa * rb;
            }
        }
        // a holds a card of h.
        for hj in [h1, h2] {
            let (ls, lw) = self.qc.card_sw(hj);
            for (&sa, &wa) in ls.iter().zip(lw) {
                let sa = sa as i64;
                if !inside(sa) || wa == 0.0 {
                    continue;
                }
                w -= wa * rh_range(sa);
                t -= wa * rh_eq(sa);
            }
        }
        // a is h itself.
        if pq_h != 0.0 && inside(sh) {
            w += pq_h * rh_range(sh);
            t += pq_h * rh_eq(sh);
        }
        // a pairs a card x of b with a card of h.
        for hj in [h1, h2] {
            for x in 0..52 {
                if x == h1 || x == h2 {
                    continue;
                }
                let wa = self.pq[x * 52 + hj];
                if wa == 0.0 {
                    continue;
                }
                let ta = rk[x * 52 + hj] as i64;
                if !inside(ta) {
                    continue;
                }
                let mut rb = self.rc.card(x).range(lo, ta);
                let mut re = self.rc.card(x).eq(ta);
                for hk in [h1, h2] {
                    let tb = rk[x * 52 + hk] as i64;
                    if lo < tb && tb < ta {
                        rb -= self.pr[x * 52 + hk];
                    }
                    if tb == ta {
                        re -= self.pr[x * 52 + hk];
                    }
                }
                w += wa * rb;
                t += wa * re;
            }
        }
        (w, t)
    }
}

pub const NEG_INF: i64 = -1;
pub const POS_INF: i64 = u32::MAX as i64 + 1;

/// Ordered pair masses for each of p's hands h: the reach of opponent hand
/// pairs (a for q, b for r), pairwise disjoint with h, whose strengths lie
/// strictly inside `bounds(h)` = (lo, hi), with a stronger than b (`.0`) and
/// tied with b (`.1`). Exact via inclusion-exclusion over the four cards of
/// b and h, the same way the 3x3 classes are.
#[allow(clippy::too_many_arguments)]
pub fn order_masses(
    spot: &MwSpot,
    eval: &MwRiverEval,
    p: usize,
    q: usize,
    r: usize,
    reach_q: &[f32],
    reach_r: &[f32],
    bounds: impl Fn(u32) -> (i64, i64) + Sync,
    out: &mut [(f64, f64)],
) {
    let Some(state) = OrderState::new(spot, eval, q, r, reach_q, reach_r) else {
        out.fill((0.0, 0.0));
        return;
    };
    let hands = &spot.hands[p];
    let rk = &eval.rank_pair;
    let work = |i: usize, o: &mut (f64, f64)| {
        let h = &hands[i];
        let (h1, h2) = (h.c1 as usize, h.c2 as usize);
        let sh = rk[h1 * 52 + h2] as i64;
        if sh == 0 {
            *o = (0.0, 0.0);
            return;
        }
        let (lo, hi) = bounds(sh as u32);
        *o = state.mass(h1, h2, sh, lo, hi);
    };
    use rayon::prelude::*;
    out.par_iter_mut().enumerate().for_each(|(i, o)| work(i, o));
}
