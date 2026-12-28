//! Nested pots may have different winners. An ICM price can depend on
//! the entire weak order, even after the player being priced has folded.
//!
//! Split each deal into the lower and upper two seats by (strength, seat).
//! This uniquely picks the seat q paired with hero. Sweep both directions,
//! so the accumulated pair (r,s) precedes (hero,q) in the sweep order.
//! At the cut, the two within-pair comparisons and the presence of a tie
//! across the cut determine the entire weak order. Seats only break ties
//! for partitioning: the original prices split winnings and bounties.
//!
//! Every pair is inserted or queried O(1) times. Time O(H^2), scratch
//! O(C^3 + H), where C = 52. No enumeration of three opponent hands.

use super::{
    eval::{pivots, Reach},
    game::{Hand, Hands},
    tree::NP,
};
use crate::cards::{combo_index, NUM_CARDS, NUM_COMBOS};
use std::cell::RefCell;

const PAIR: usize = 1 + NUM_CARDS;
const TRIPLE: usize = PAIR + NUM_COMBOS;
const ROWS: usize = TRIPLE + NUM_CARDS * (NUM_CARDS - 1) * (NUM_CARDS - 2) / 6;

/// Subsets of two disjoint hands, even sizes first. For i < j < k the
/// index is i + choose(j,2) + choose(k,3). Pairs 1 and 6 are complements,
/// as are 2 and 5, 3 and 4. Root hands use combo_from_index (high card first).
#[inline(always)]
fn keys(x: Hand, y: Hand) -> [usize; 15] {
    debug_assert_eq!(x.mask & y.mask, 0);
    let [a, b] = [x.cards[0] as usize, x.cards[1] as usize];
    let [c, d] = [y.cards[0] as usize, y.cards[1] as usize];
    debug_assert!(a > b && c > d);
    let [l, j, k, i] = [a.max(c), a.min(c), b.max(d), b.min(d)];
    let (j, k) = (j.min(k), j.max(k));
    let choose2 = |x: usize| x * (x - 1) / 2;
    let (jj, kk, ll) = (choose2(j), choose2(k), choose2(l));
    let (kt, lt) = (kk * (k - 2) / 3, ll * (l - 2) / 3);
    [
        0,
        PAIR + jj + i,
        PAIR + kk + i,
        PAIR + kk + j,
        PAIR + ll + i,
        PAIR + ll + j,
        PAIR + ll + k,
        1 + i,
        1 + j,
        1 + k,
        1 + l,
        TRIPLE + kt + jj + i,
        TRIPLE + lt + jj + i,
        TRIPLE + lt + kk + i,
        TRIPLE + lt + kk + j,
    ]
}

fn rel<T: Ord>(x: T, y: T) -> usize {
    (x.cmp(&y) as i8 + 1) as usize
}

type Row = [f64; 3]; // r weaker, tied, stronger than s
type Prices = [Row; 3]; // indexed by hero's relation to q
type Ranks<'a> = [&'a [Hand]; 3]; // before, at, after the boundary

struct Table {
    rows: Vec<Row>,
    // Probe the weights first. Only the rare four-card intersections
    // touch ranks, and clearing a sweep need only reset the weights.
    active: [[f64; NUM_COMBOS]; 2],
    ranks: [[u32; NUM_COMBOS]; 2],
}
thread_local! {
    static TABLE: RefCell<Table> = RefCell::new(Table {
        rows: vec![[0.0; 3]; ROWS],
        active: [[0.; NUM_COMBOS]; 2],
        ranks: [[0; NUM_COMBOS]; 2],
    });
}

impl Table {
    fn insert(&mut self, [u, a, _]: Ranks<'_>, [v, b, _]: Ranks<'_>, x: &[f64], y: &[f64]) {
        for (index, hands, reach) in [(0, a, x), (1, b, y)] {
            for h in hands {
                let id = combo_index(h.cards[0], h.cards[1]);
                self.ranks[index][id] = h.rank;
                self.active[index][id] = reach[h.index as usize];
            }
        }
        // Exactly those pairs whose last hand has just arrived.
        for (left, right) in [(a, b), (a, v), (u, b)] {
            if left.is_empty() || right.is_empty() {
                continue;
            }
            let k = rel(left[0].rank, right[0].rank);
            for &l in left {
                let w = x[l.index as usize];
                if w == 0. {
                    continue;
                }
                for &r in right {
                    let z = y[r.index as usize];
                    if l.mask & r.mask == 0 && z > 0. {
                        for i in keys(l, r) {
                            self.rows[i][k] += w * z;
                        }
                    }
                }
            }
        }
    }

    /// Inclusion-exclusion over the four blocked cards. A four-card
    /// intersection is only six ordered splits. Look those up directly
    /// instead of maintaining another choose(52,4) rows.
    #[inline]
    fn value(&self, ids: [usize; 15], pay: Row) -> f64 {
        let mut sums = [0.; 3];
        for (i, id) in ids.into_iter().enumerate() {
            for j in 0..3 {
                if i < 7 {
                    sums[j] += self.rows[id][j];
                } else {
                    sums[j] -= self.rows[id][j];
                }
            }
        }
        for i in 1..=6 {
            let (a, b) = (ids[i] - PAIR, ids[7 - i] - PAIR);
            let (w, z) = (self.active[0][a], self.active[1][b]);
            if w != 0. && z != 0. {
                sums[rel(self.ranks[0][a], self.ranks[1][b])] += w * z;
            }
        }
        sums[0] * pay[0] + sums[1] * pay[1] + sums[2] * pay[2]
    }

    fn query(
        &self,
        [_, a, u]: Ranks<'_>,
        [_, b, v]: Ranks<'_>,
        reach: &[f64],
        coeff: Prices,
        out: &mut [f64],
    ) {
        // Exactly those pairs whose first hand is on the boundary.
        for (hero, other) in [(a, b), (a, v), (u, b)] {
            if hero.is_empty() || other.is_empty() {
                continue;
            }
            let price = coeff[rel(hero[0].rank, other[0].rank)];
            if price == [0.; 3] {
                continue;
            }
            for &h in hero {
                let mut net = 0.;
                for &q in other {
                    let w = reach[q.index as usize];
                    if h.mask & q.mask == 0 && w > 0. {
                        net += w * self.value(keys(h, q), price);
                    }
                }
                out[h.index as usize] += net;
            }
        }
    }

    fn clear(&mut self, r: &[Hand], s: &[Hand]) {
        self.active.fill([0.; NUM_COMBOS]);
        // A sparse range touched only a few of the 23,479 rows.
        if r.len() * s.len() < 480 {
            for &a in r {
                for &b in s {
                    if a.mask & b.mask == 0 {
                        for k in keys(a, b) {
                            self.rows[k] = [0.; 3];
                        }
                    }
                }
            }
        } else {
            self.rows.fill([0.; 3]);
        }
    }
}

fn coefficients(
    prizes: &[([u8; NP], [f64; NP])],
    p: usize,
    [q, r, s]: [usize; 3],
    reverse: bool,
) -> [Prices; 3] {
    let mut prices = [[[0.; 3]; 3]; 2];
    for &(k, v) in prizes {
        let before = |a: usize, b: usize| ((k[a], a) < (k[b], b)) != reverse;
        let last = if before(r, s) { s } else { r };
        let first = if before(p, q) { p } else { q };
        if before(last, first) {
            let tied = usize::from(k[last] == k[first]);
            prices[tied][rel(k[p], k[q])][rel(k[r], k[s])] = v[p];
        }
    }
    // Before insertion the table has strict mass A. Afterwards it has
    // A + B, where B ties across the cut. Use A*(strict-tie)+(A+B)*tie.
    let strict = prices[0];
    for i in 0..3 {
        for j in 0..3 {
            prices[0][i][j] -= prices[1][i][j];
        }
    }
    [prices[0], prices[1], strict]
}

// If nearly every deal is blocked, subtracting subset sums can swamp
// the few surviving weights. Split each reach into base-8192
// digits, retaining their place value. Each pair of digits makes a
// multiple of a common power of two. Even 16 subset sums of 1326^2
// products fit exactly in 26 + 21 + 4 bits of the f64 significand.
// Charge prices only after exclusion. Zero digit planes need no sweep.
fn digits(weights: &[f64]) -> Vec<Vec<f64>> {
    let mut parts = vec![];
    let mut rest = weights.to_vec();
    let mut peak = rest.iter().copied().fold(0., f64::max);
    let mut unit = 1.;
    while unit * 8192. <= peak {
        unit *= 8192.;
    }
    // Path probabilities can be much smaller than the smallest f32.
    // Divide by the place value instead of forming its reciprocal.
    while peak > 0. {
        while unit > peak {
            unit = (unit / 8192.).max(f64::from_bits(1));
        }
        parts.push(
            rest.iter_mut()
                .map(|w| {
                    let part = (*w / unit).floor() * unit;
                    *w -= part;
                    part
                })
                .collect(),
        );
        peak = rest.iter().copied().fold(0., f64::max);
    }
    parts
}

pub(super) fn showdown(
    hands: &Hands,
    p: usize,
    reach: Reach<'_>,
    prizes: &[([u8; NP], [f64; NP])],
    ill_conditioned: bool,
    out: &mut [f64],
) {
    out.fill(0.);
    let parts = ill_conditioned.then(|| reach.map(digits));
    let mut ranks: Vec<_> = hands.iter().flatten().map(|h| h.rank).collect();
    ranks.sort_unstable();
    ranks.dedup();
    let mut groups: Vec<_> = ranks
        .iter()
        .map(|&v| {
            hands.each_ref().map(|hs| {
                let i = hs.partition_point(|h| h.rank < v);
                let j = hs.partition_point(|h| h.rank <= v);
                [&hs[..i], &hs[i..j], &hs[j..]]
            })
        })
        .collect();
    TABLE.with_borrow_mut(|t| {
        for reverse in [false, true] {
            if reverse {
                groups.reverse();
                for ranges in groups.iter_mut().flatten() {
                    ranges.reverse();
                }
            }
            for [q, r, s] in pivots(p) {
                let [before, after, strict] = coefficients(prizes, p, [q, r, s], reverse);
                let mut sweep = |x: &[f64], y: &[f64]| {
                    for g in &groups {
                        // With no new inner hands the two queries would
                        // read the identical pair mass. Price it once.
                        if g[r][1].is_empty() && g[s][1].is_empty() {
                            t.query(g[p], g[q], reach[q], strict, out);
                            continue;
                        }
                        t.query(g[p], g[q], reach[q], before, out);
                        t.insert(g[r], g[s], x, y);
                        t.query(g[p], g[q], reach[q], after, out);
                    }
                    t.clear(&hands[r], &hands[s]);
                };
                if let Some(parts) = &parts {
                    for x in &parts[r] {
                        for y in &parts[s] {
                            sweep(x, y);
                        }
                    }
                } else {
                    sweep(reach[r], reach[s]);
                }
            }
        }
    });
}
