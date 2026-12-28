//! Two weighted ranges, queried beside two, three or four distinct cards D.
//!
//! Write T for a range's total, S[i] for the weight using i and W[ij]
//! for combo ij (both orientations, zero diagonal). After removing D:
//!
//! ```text
//!   T' = T - sum_D S[i] + sum_{i<j in D} W[ij]
//!   B[c] = S[c] - sum_D W[ic]
//! ```
//!
//! The compatible pair mass is T'x T'y - sum_{c outside D} Bx[c] By[c]
//! plus the dot of the identical combos outside D (they conflict twice).
//!
//! Expand the dot over ALL cards, then restore Bx[c] By[c] on D. All
//! terms are now constant, single-card or two-card lookups:
//!
//! ```text
//!   rest = sum_{i<j} Wx[ij] Wy[ij] - Sx.Sy
//!   u[i] = Wx[i].Sy + Wy[i].Sx - 2 Wx[i].Wy[i]
//!   g[ij]+g[ji] = Wx[i].Wy[j] + Wx[j].Wy[i] - Wx[ij] Wy[ij].
//! ```
//!
//! Each insertion changes just two rows of g and one vector u. It does
//! not matter which triangle of g receives a term. No card loop at read.

use crate::cards::NUM_CARDS as C;
type Row = [f64; C];
type Grid = Box<[Row; C]>;
// sqrt(f64::EPSILON) triggers a better-conditioned sum when subtraction
// would lose half the significand. It is never a reach cutoff.
pub(super) const CANCELLATION: f64 = 1.0 / (1_u64 << 26) as f64;

struct Side {
    total: f64,
    occupied: u64,
    sum: Row,
    w: Grid,
    adj: [u64; C],
}

impl Side {
    fn each_free(&self, dead: u64, mut visit: impl FnMut(usize, usize, f64)) {
        let mut cards = self.occupied & !dead;
        while cards != 0 {
            let c = cards.trailing_zeros() as usize;
            cards &= cards - 1;
            let mut legal = self.adj[c] & !dead & ((1 << c) - 1);
            while legal != 0 {
                let d = legal.trailing_zeros() as usize;
                visit(c, d, self.w[c][d]);
                legal &= legal - 1;
            }
        }
    }

    fn totals(&self, dead: u64) -> (f64, Row) {
        let mut total = 0.;
        let mut sum = [0.; C];
        self.each_free(dead, |a, b, w| {
            total += w;
            sum[a] += w;
            sum[b] += w;
        });
        (total, sum)
    }

    // Rebuild on the surviving cards so that a very small positive
    // weight is not lost when blocking nearly the entire range.
    #[cold]
    fn remaining(&self, other: &Self, cards: &[usize]) -> f64 {
        let dead = cards.iter().fold(0u64, |m, &c| m | 1 << c);
        let (total, sum) = self.totals(dead);
        if total == 0.0 {
            return 0.;
        }
        let mut value = 0.;
        let mut rows = std::collections::HashMap::new();
        other.each_free(dead, |a, b, w| {
            let left = total - sum[a] - sum[b] + self.w[a][b];
            if left > CANCELLATION * total {
                value += w * left;
                return;
            }
            // The ranges themselves can also nearly block each other.
            // One of a,b then carries at least (1-eps)/2 of the mass.
            // At most four such first cards, and at most two near-total
            // second cards per row, so rebuilding is still linear.
            let (i, j) = if sum[a] >= sum[b] { (a, b) } else { (b, a) };
            let row = rows.entry(i).or_insert_with(|| {
                let mask = dead | (1 << i);
                let (t, counts) = self.totals(mask);
                std::array::from_fn::<_, C, _>(|k| {
                    if t > 0. && t - counts[k] <= CANCELLATION * t {
                        self.totals(mask | (1 << k)).0
                    } else {
                        t - counts[k]
                    }
                })
            });
            value += w * row[j];
        });
        value
    }

    #[inline(always)]
    fn remove<const N: usize>(&self, [a, b, c, d]: [usize; 4]) -> (f64, [f64; 4]) {
        let (sa, sb, ab) = (self.sum[a], self.sum[b], self.w[a][b]);
        let (sc, ac, bc) = if N >= 3 {
            (self.sum[c], self.w[a][c], self.w[b][c])
        } else {
            (0., 0., 0.)
        };
        let (sd, ad, bd, cd) = if N == 4 {
            (self.sum[d], self.w[a][d], self.w[b][d], self.w[c][d])
        } else {
            (0., 0., 0., 0.)
        };
        let t = self.total - (sa + sb + sc + sd) + (ab + cd + ac + ad + bc + bd);
        (
            t,
            [
                sa - ab - ac - ad,
                sb - ab - bc - bd,
                sc - cd - ac - bc,
                sd - cd - ad - bd,
            ],
        )
    }
}

struct Cross {
    rest: f64,
    cutoff: f64,
    u: Row,
    g: Grid,
}

impl Cross {
    #[inline]
    fn add(&mut self, y: &Side, a: usize, b: usize, w: f64, total: f64) {
        if y.total != 0.0 {
            let (ya, yb) = (&y.w[a], &y.w[b]);
            let same = ya[b];
            let [ga, gb] = self.g.get_disjoint_mut([a, b]).unwrap();
            for c in 0..C {
                self.u[c] += w * (ya[c] + yb[c]);
                ga[c] += w * yb[c];
                gb[c] += w * ya[c];
            }
            ga[b] -= w * same;
            self.u[a] += w * (y.sum[b] - 2.0 * same);
            self.u[b] += w * (y.sum[a] - 2.0 * same);
            self.rest += w * (same - y.sum[a] - y.sum[b]);
            // rest is minus the mass of conflicting pairs. Include both
            // operands of the cancellation, once per update, not per query.
            self.cutoff = CANCELLATION * (total * y.total - self.rest);
        }
    }

    #[inline(always)]
    fn excluding<const N: usize>(&self, left: &Side, right: &Side, cards: [usize; 4]) -> f64 {
        let [a, b, c, d] = cards;
        let (tx, x) = left.remove::<N>(cards);
        let (ty, y) = right.remove::<N>(cards);
        let g = |i: usize, j: usize| self.g[i][j] + self.g[j][i];
        let mut linear = self.u[a] + self.u[b];
        let mut cross = g(a, b);
        if N >= 3 {
            linear += self.u[c];
            cross += g(a, c) + g(b, c);
        }
        if N == 4 {
            linear += self.u[d];
            cross += g(a, d) + g(b, d) + g(c, d);
        }
        let restore = x[0] * y[0] + x[1] * y[1] + x[2] * y[2] + x[3] * y[3];
        let value = tx * ty + self.rest + (linear - cross) + restore;
        if value <= self.cutoff {
            // Only a structurally empty side can skip the resummation.
            if left.occupied == 0 || right.occupied == 0 {
                return 0.;
            }
            if tx * right.total < ty * left.total {
                left.remaining(right, &cards[..N])
            } else {
                right.remaining(left, &cards[..N])
            }
        } else {
            value.max(0.)
        }
    }
}

/// Maintain two or three ranges. Cross i couples sides i+1, i+2
/// cyclically. Inserting a hand into i creates exactly w * P_i(hand)
/// new triples. In a two-range sweep we only need cross 2.
pub(super) struct Mass {
    side: [Side; 3],
    cross: [Cross; 3],
    total: f64,
}

impl Mass {
    pub fn new() -> Self {
        Self {
            side: std::array::from_fn(|_| Side {
                total: 0.0,
                occupied: 0,
                sum: [0.0; C],
                w: Box::new([[0.0; C]; C]),
                adj: [0; C],
            }),
            cross: std::array::from_fn(|_| Cross {
                rest: 0.0,
                cutoff: 0.0,
                u: [0.0; C],
                g: Box::new([[0.0; C]; C]),
            }),
            total: 0.,
        }
    }

    pub fn clear<const N: usize>(&mut self) {
        self.total = 0.;
        for s in &mut self.side[..N] {
            s.total = 0.;
            s.occupied = 0;
            s.sum.fill(0.);
            s.adj.fill(0);
            s.w.fill([0.; C]);
        }
        let start = if N == 3 { 0 } else { 2 };
        for pair in &mut self.cross[start..] {
            pair.rest = 0.;
            pair.cutoff = 0.;
            pair.u.fill(0.);
            pair.g.fill([0.; C]);
        }
    }

    #[inline(always)]
    fn pair<const N: usize>(&self, i: usize, cards: [usize; 4]) -> f64 {
        self.cross[i].excluding::<N>(&self.side[(i + 1) % 3], &self.side[(i + 2) % 3], cards)
    }

    #[inline]
    pub fn add<const N: usize>(&mut self, i: usize, cards: [u8; 2], w: f64) {
        debug_assert!(w >= 0. && w.is_finite());
        let [a, b] = [cards[0] as usize, cards[1] as usize];
        let total = self.side[i].total + w;
        if N == 2 {
            self.cross[2].add(&self.side[1 - i], a, b, w, total);
        } else {
            self.total += w * self.pair::<2>(i, [a, b, 0, 0]);
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            self.cross[j].add(&self.side[k], a, b, w, total);
            self.cross[k].add(&self.side[j], a, b, w, total);
        }
        let x = &mut self.side[i];
        x.occupied |= (1 << a) | (1 << b);
        x.adj[a] |= 1 << b;
        x.adj[b] |= 1 << a;
        x.total = total;
        x.sum[a] += w;
        x.sum[b] += w;
        x.w[a][b] += w;
        x.w[b][a] += w;
    }

    #[inline(always)]
    pub fn has_pairs(&self) -> bool {
        self.side[0].occupied != 0 && self.side[1].occupied != 0
    }

    #[inline(always)]
    pub fn pairs(&self, h: [u8; 2], q: [u8; 2]) -> f64 {
        self.pair::<4>(
            2,
            [h[0] as usize, h[1] as usize, q[0] as usize, q[1] as usize],
        )
    }

    /// Remove triples hitting a, then those hitting b but not a. In
    /// the second sum neither the selected edge nor either remaining
    /// opponent may use a. At most 6(C-1) incident edges, O(1) per edge.
    /// Cache the first sum for equal-rank hands with a shared card.
    pub fn triples(&self, cards: [u8; 2], cache: &mut Row) -> f64 {
        if self.total == 0. {
            return 0.;
        }
        let [a, b] = [cards[0] as usize, cards[1] as usize];
        if cache[a] < 0. {
            let mut first = 0.;
            for i in 0..3 {
                let mut hits = self.side[i].adj[a];
                while hits != 0 {
                    let j = hits.trailing_zeros() as usize;
                    first += self.side[i].w[a][j] * self.pair::<2>(i, [a, j, 0, 0]);
                    hits &= hits - 1;
                }
            }
            cache[a] = first;
        }
        let mut blocked = cache[a];
        for i in 0..3 {
            let mut hits = self.side[i].adj[b] & !(1 << a);
            while hits != 0 {
                let j = hits.trailing_zeros() as usize;
                blocked += self.side[i].w[b][j] * self.pair::<3>(i, [a, b, j, 0]);
                hits &= hits - 1;
            }
        }
        let left = self.total - blocked;
        // Both total and blocked sum w * pair(...). Before card removal
        // each pair has the scale of the other two range totals, even
        // when almost all pairs conflict. Summing that scale over w
        // gives the independent triple mass, not the surviving total.
        let scale = self.side[0].total * self.side[1].total * self.side[2].total;
        if left <= CANCELLATION * scale {
            self.remaining(a, b)
        } else {
            left
        }
    }

    // Near complete cancellation, sum the surviving hands of the most
    // blocked range directly. An epsilon cutoff could erase real reach or
    // give a hand with no possible deal a nonzero denominator in Browse.
    #[cold]
    fn remaining(&self, a: usize, b: usize) -> f64 {
        let blocked = |i: usize| {
            let s = &self.side[i];
            (s.sum[a] + s.sum[b] - s.w[a][b]) / s.total
        };
        let i = (0..3)
            .max_by(|&i, &j| blocked(i).total_cmp(&blocked(j)))
            .unwrap();
        let dead = (1u64 << a) | (1u64 << b);
        let mut sum = 0.;
        self.side[i].each_free(dead, |c, d, w| {
            sum += w * self.pair::<4>(i, [a, b, c, d]);
        });
        sum
    }
}
