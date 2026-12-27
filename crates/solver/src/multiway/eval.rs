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
//! opponent pairs with hq in X and hr in Y, both avoiding h's cards. Each mass
//! is exact via inclusion-exclusion over shared cards:
//!
//!   M = T'x T'y - sum_{c not in h} S'x[c] S'y[c] + K'xy
//!
//! with T the set's total reach, S[c] its reach through card c, primes
//! meaning "restricted to hands avoiding h" and K the reach of combos both
//! opponents hold. A river showdown sweeps hands in strength order so L/Q
//! sums are running totals; each hand then costs O(52).

use super::{
    game::{MwRiverEval, MwSpot, NO_HAND},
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

/// Running card sums for one opponent set.
#[derive(Clone)]
struct SetSums {
    t: f64,
    s: [f64; 52],
}

impl SetSums {
    fn new() -> Self {
        SetSums {
            t: 0.0,
            s: [0.0; 52],
        }
    }
    #[inline]
    fn add(&mut self, c1: u8, c2: u8, w: f64) {
        self.t += w;
        self.s[c1 as usize] += w;
        self.s[c2 as usize] += w;
    }
}

/// Counterfactual values for player `p` at a terminal. `dealt` lists the
/// cards dealt below the root board (needed for showdowns). `out` is fully
/// overwritten; hands that cannot reach this terminal get 0 or values the
/// caller masks.
pub fn terminal_cfv(
    spot: &MwSpot,
    node: &MwNode,
    dealt: &[u8],
    p: usize,
    reach: [&[f32]; NP],
    out: &mut [f32],
) {
    let pay = spot.payoff_table(node, p);
    let coef = basis_coeffs(&pay);
    let (q, r) = others(p);
    let only_all = (0..3).all(|x| (0..3).all(|y| (x == A && y == A) || coef[x][y] == 0.0));
    if only_all || node.kind != super::tree::KIND_TERM_SHOWDOWN {
        all_mass(spot, p, q, r, reach[q], reach[r], coef[A][A], out);
    } else {
        let eval = spot.river.get(dealt);
        showdown(spot, eval, p, q, r, reach[q], reach[r], &coef, out);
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
    run_hands(out, work);
}

/// Dense 52x52 reach matrix of one opponent (P[a*52+b] = reach of combo ab)
/// plus its total and per-card sums.
fn dense(
    spot: &MwSpot,
    o: usize,
    reach: &[f32],
    only: Option<&[(u32, u16)]>,
) -> (Vec<f64>, SetSums) {
    let mut m = vec![0f64; 52 * 52];
    let mut sums = SetSums::new();
    let mut put = |j: usize| {
        let w = reach[j] as f64;
        if w != 0.0 {
            let h = &spot.hands[o][j];
            let (a, b) = (h.c1 as usize, h.c2 as usize);
            m[a * 52 + b] = w;
            m[b * 52 + a] = w;
            sums.add(h.c1, h.c2, w);
        }
    };
    match only {
        Some(list) => list.iter().for_each(|&(_, j)| put(j as usize)),
        None => (0..reach.len()).for_each(put),
    }
    (m, sums)
}

/// Same-combo reach product summed over combos both opponents hold.
fn same_combo_mass(
    spot: &MwSpot,
    q: usize,
    r: usize,
    reach_q: &[f32],
    reach_r: &[f32],
    list: impl Iterator<Item = usize>,
) -> f64 {
    let mut k = 0f64;
    for j in list {
        let jr = spot.combo_hand[r][spot.hand_combo[q][j] as usize];
        if jr != NO_HAND {
            k += reach_q[j] as f64 * reach_r[jr as usize] as f64;
        }
    }
    k
}

const PAR_CHUNK: usize = 32;

/// Reach mass of the opponents' compatible hand pairs for each of p's hands
/// (the normalizer that turns counterfactual values into per-hand EVs).
pub fn compatible_mass(spot: &MwSpot, p: usize, reach: [&[f32]; NP], out: &mut [f32]) {
    let (q, r) = others(p);
    all_mass(spot, p, q, r, reach[q], reach[r], 1.0, out);
}

/// Fold terminals and anything else whose payoff ignores hand strength:
/// cfv(h) = amount * M(A, A)(h).
#[allow(clippy::too_many_arguments)]
fn all_mass(
    spot: &MwSpot,
    p: usize,
    q: usize,
    r: usize,
    reach_q: &[f32],
    reach_r: &[f32],
    amount: f64,
    out: &mut [f32],
) {
    let (pq, sq) = dense(spot, q, reach_q, None);
    let (pr, sr) = dense(spot, r, reach_r, None);
    if sq.t == 0.0 || sr.t == 0.0 || amount == 0.0 {
        out.fill(0.0);
        return;
    }
    let k = same_combo_mass(spot, q, r, reach_q, reach_r, 0..reach_q.len());
    let hands = &spot.hands[p];
    let work = |i: usize, o: &mut f32| {
        let h = &hands[i];
        let (a, b) = (h.c1 as usize, h.c2 as usize);
        let (qa, qb) = (&pq[a * 52..a * 52 + 52], &pq[b * 52..b * 52 + 52]);
        let (ra, rb) = (&pr[a * 52..a * 52 + 52], &pr[b * 52..b * 52 + 52]);
        let tq = sq.t - sq.s[a] - sq.s[b] + qa[b];
        let tr = sr.t - sr.s[a] - sr.s[b] + ra[b];
        let mut dot = 0f64;
        let mut z = 0f64;
        for c in 0..52 {
            z += qa[c] * ra[c] + qb[c] * rb[c];
            dot += (sq.s[c] - qa[c] - qb[c]) * (sr.s[c] - ra[c] - rb[c]);
        }
        // c = a and c = b were included in the dot; take them back out.
        for c in [a, b] {
            dot -= (sq.s[c] - qa[c] - qb[c]) * (sr.s[c] - ra[c] - rb[c]);
        }
        *o = (amount * (tq * tr - dot + k - z + qa[b] * ra[b])) as f32;
    };
    run_hands(out, work);
}

fn run_hands(out: &mut [f32], work: impl Fn(usize, &mut f32) + Sync) {
    use rayon::prelude::*;
    if out.len() > 2 * PAR_CHUNK {
        out.par_chunks_mut(PAR_CHUNK)
            .enumerate()
            .for_each(|(ci, ch)| {
                for (k, o) in ch.iter_mut().enumerate() {
                    work(ci * PAR_CHUNK + k, o);
                }
            });
    } else {
        for (i, o) in out.iter_mut().enumerate() {
            work(i, o);
        }
    }
}

/// Per strength group: the L (strictly weaker) and Q (weaker or tied) sums
/// of both opponents, and the matching same-combo masses.
struct Group {
    s: u32,
    low: [SetSums; 2],
    tied: [SetSums; 2],
    k_low: f64,
    k_tied: f64,
}

/// River showdown. Strength groups are swept once to snapshot the running
/// L/Q sums; hands are then evaluated in parallel against their group.
#[allow(clippy::too_many_arguments)]
fn showdown(
    spot: &MwSpot,
    eval: &MwRiverEval,
    p: usize,
    q: usize,
    r: usize,
    reach_q: &[f32],
    reach_r: &[f32],
    coef: &[[f64; 3]; 3],
    out: &mut [f32],
) {
    out.fill(0.0);
    let (sq, sr, spp) = (&eval.sorted[q], &eval.sorted[r], &eval.sorted[p]);
    let (pq, all_q) = dense(spot, q, reach_q, Some(sq));
    let (pr, all_r) = dense(spot, r, reach_r, Some(sr));
    if all_q.t == 0.0 || all_r.t == 0.0 {
        return;
    }
    let k_all = same_combo_mass(
        spot,
        q,
        r,
        reach_q,
        reach_r,
        sq.iter().map(|&(_, j)| j as usize),
    );
    // Sweep: one Group per distinct strength among p's hands.
    let mut groups: Vec<Group> = Vec::new();
    let mut group_of = vec![u32::MAX; spot.hands[p].len()];
    let mut low = [SetSums::new(), SetSums::new()];
    let mut k_low = 0f64;
    let (mut iq, mut ir, mut ip) = (0usize, 0usize, 0usize);
    let add_q = |sums: &mut SetSums, k: &mut f64, j: usize| {
        let h = &spot.hands[q][j];
        let w = reach_q[j] as f64;
        sums.add(h.c1, h.c2, w);
        let jr = spot.combo_hand[r][spot.hand_combo[q][j] as usize];
        if jr != NO_HAND {
            *k += w * reach_r[jr as usize] as f64;
        }
    };
    let add_r = |sums: &mut SetSums, j: usize| {
        let h = &spot.hands[r][j];
        sums.add(h.c1, h.c2, reach_r[j] as f64);
    };
    while ip < spp.len() {
        let s = spp[ip].0;
        while iq < sq.len() && sq[iq].0 < s {
            add_q(&mut low[0], &mut k_low, sq[iq].1 as usize);
            iq += 1;
        }
        while ir < sr.len() && sr[ir].0 < s {
            add_r(&mut low[1], sr[ir].1 as usize);
            ir += 1;
        }
        let mut tied = low.clone();
        let mut k_tied = k_low;
        let mut jq = iq;
        while jq < sq.len() && sq[jq].0 == s {
            add_q(&mut tied[0], &mut k_tied, sq[jq].1 as usize);
            jq += 1;
        }
        let mut jr = ir;
        while jr < sr.len() && sr[jr].0 == s {
            add_r(&mut tied[1], sr[jr].1 as usize);
            jr += 1;
        }
        let g = groups.len() as u32;
        while ip < spp.len() && spp[ip].0 == s {
            group_of[spp[ip].1 as usize] = g;
            ip += 1;
        }
        groups.push(Group {
            s,
            low: low.clone(),
            tied,
            k_low,
            k_tied,
        });
    }
    let need_q: [bool; 3] = std::array::from_fn(|x| (0..3).any(|y| coef[x][y] != 0.0));
    let need_r: [bool; 3] = std::array::from_fn(|y| (0..3).any(|x| coef[x][y] != 0.0));
    let hands = &spot.hands[p];
    let rp = &eval.rank_pair;
    let work = |i: usize, o: &mut f32| {
        let g = group_of[i];
        if g == u32::MAX {
            *o = 0.0;
            return;
        }
        let grp = &groups[g as usize];
        let s = grp.s;
        let h = &hands[i];
        let (a, b) = (h.c1 as usize, h.c2 as usize);
        let sets = [
            [&grp.low[0], &grp.tied[0], &all_q],
            [&grp.low[1], &grp.tied[1], &all_r],
        ];
        let kk = [grp.k_low, grp.k_tied, k_all];
        // Membership-filtered rows: rows[o][kind][col][c], col 0 = card a.
        let mut rows = [[[[0f64; 52]; 2]; 3]; 2];
        for (o, pm) in [&pq, &pr].into_iter().enumerate() {
            for (col, x) in [a, b].into_iter().enumerate() {
                let src = &pm[x * 52..x * 52 + 52];
                let rk = &rp[x * 52..x * 52 + 52];
                for c in 0..52 {
                    let w = src[c];
                    rows[o][A][col][c] = w;
                    rows[o][L][col][c] = if rk[c] < s { w } else { 0.0 };
                    rows[o][Q][col][c] = if rk[c] <= s { w } else { 0.0 };
                }
            }
        }
        let mut v = 0f64;
        for x in 0..3 {
            if !need_q[x] {
                continue;
            }
            for y in 0..3 {
                let cxy = coef[x][y];
                if cxy == 0.0 || !need_r[y] {
                    continue;
                }
                let (sx, sy) = (sets[0][x], sets[1][y]);
                let (xa, xb) = (&rows[0][x][0], &rows[0][x][1]);
                let (ya, yb) = (&rows[1][y][0], &rows[1][y][1]);
                let (pxab, pyab) = (xa[b], ya[b]);
                let tx = sx.t - sx.s[a] - sx.s[b] + pxab;
                let ty = sy.t - sy.s[a] - sy.s[b] + pyab;
                let mut dot = 0f64;
                let mut z = 0f64;
                for c in 0..52 {
                    z += xa[c] * ya[c] + xb[c] * yb[c];
                    dot += (sx.s[c] - xa[c] - xb[c]) * (sy.s[c] - ya[c] - yb[c]);
                }
                for c in [a, b] {
                    dot -= (sx.s[c] - xa[c] - xb[c]) * (sy.s[c] - ya[c] - yb[c]);
                }
                v += cxy * (tx * ty - dot + kk[x.min(y)] - z + pxab * pyab);
            }
        }
        *o = v as f32;
    };
    run_hands(out, work);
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
    if !in_q && !in_r {
        return mass
            .iter()
            .map(|&m| if m > 0.0 { 1.0 } else { f32::NAN })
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
    let dead = dealt.iter().fold(spot.board_mask, |m, &c| m | (1u64 << c));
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
                showdown(
                    spot,
                    spot.river.get(d),
                    p,
                    q,
                    r,
                    reach[q],
                    reach[r],
                    &coef,
                    &mut buf,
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
    won.iter()
        .zip(mass)
        .map(|(&w, &m)| {
            if m > 0.0 {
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
        let (pq, sum_q) = dense(spot, q, reach_q, Some(sq));
        let (pr, sum_r) = dense(spot, r, reach_r, Some(sr));
        if sum_q.t == 0.0 || sum_r.t == 0.0 {
            return None;
        }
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
