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
//!
//! One formula answers a single query and four side by side ([`four`]). Both
//! add the same numbers in the same order, so they agree to the last bit.

use super::game::Hand;
use crate::cards::{combo_index, NUM_CARDS as C, NUM_COMBOS};
use four::{Four, Number};
use std::ops::{Deref, DerefMut};

/// One number per card. The suits of a rank are neighbors.
#[derive(Clone, Copy)]
#[repr(C, align(32))]
struct Row([f64; C]);

impl Row {
    const ZERO: Self = Self([0.; C]);

    /// The four suits of a rank, by its lowest card.
    #[inline(always)]
    fn suits(&self, card: usize) -> &[f64; 4] {
        &self.0.as_chunks().0[card / 4]
    }

    #[inline(always)]
    fn suits_mut(&mut self, card: usize) -> &mut [f64; 4] {
        &mut self.0.as_chunks_mut().0[card / 4]
    }

    /// Add to one number, but write its rank whole. A processor that has to
    /// read four numbers soon after one of them was written alone, waits.
    #[inline(always)]
    fn add<F: Four>(&mut self, four: F, card: usize, more: f64) {
        let row = self.suits_mut(card);
        four.store(four.load(row) + four.one(card % 4, more), row);
    }
}

/// Each card's own number.
static CARDS: Row = {
    let mut row = Row::ZERO;
    let mut c = 0;
    while c < C {
        row.0[c] = c as f64;
        c += 1;
    }
    row
};

impl Deref for Row {
    type Target = [f64; C];
    #[inline(always)]
    fn deref(&self) -> &[f64; C] {
        &self.0
    }
}

impl DerefMut for Row {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut [f64; C] {
        &mut self.0
    }
}

type Grid = Box<[Row; C]>;

/// A hand and the weight of getting here with it, which is above 0.
#[derive(Clone, Copy)]
pub(super) struct Held {
    pub hand: Hand,
    pub weight: f64,
}

/// Whether two ranges are the same hands in the same order, to the last bit.
fn same(x: &[Held], y: &[Held]) -> bool {
    let alike = |x: &Held, y: &Held| {
        x.hand.cards == y.hand.cards && x.weight.to_bits() == y.weight.to_bits()
    };
    x.len() == y.len() && x.iter().zip(y).all(|(x, y)| alike(x, y))
}

// sqrt(f64::EPSILON) triggers a better-conditioned sum when subtraction
// would lose half the significand. It is never a reach cutoff.
pub(super) const CANCELLATION: f64 = 1.0 / (1_u64 << 26) as f64;

/// The cards of a mask, lowest first.
#[inline(always)]
pub(super) fn each(mut cards: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let card = cards.trailing_zeros() as usize;
        (cards != 0).then(|| {
            cards &= cards - 1;
            card
        })
    })
}

/// The lowest card of each rank in a mask.
#[inline(always)]
fn ranks(cards: u64) -> u64 {
    (cards | cards >> 1 | cards >> 2 | cards >> 3) & 0x1_1111_1111_1111
}

struct Side {
    total: f64,
    occupied: u64,
    sum: Row,
    w: Grid,
    adj: [u64; C],
    /// The range that `hold` made this side from. Empty after `clear`, whatever
    /// has been added since.
    held: Vec<Held>,
}

impl Side {
    fn clear(&mut self) {
        self.held.clear();
        self.total = 0.;
        self.sum = Row::ZERO;
        for c in each(std::mem::take(&mut self.occupied)) {
            for r in each(ranks(std::mem::take(&mut self.adj[c]))) {
                *self.w[c].suits_mut(r) = [0.; 4];
            }
        }
    }

    #[inline(always)]
    fn add(&mut self, [a, b]: [usize; 2], w: f64) {
        self.occupied |= (1 << a) | (1 << b);
        self.adj[a] |= 1 << b;
        self.adj[b] |= 1 << a;
        self.total += w;
        self.sum[a] += w;
        self.sum[b] += w;
        self.w[a][b] += w;
        self.w[b][a] += w;
    }

    /// Have exactly this range. False if that is how it was.
    fn hold(&mut self, range: &[Held]) -> bool {
        if !range.is_empty() && same(&self.held, range) {
            return false;
        }
        self.clear();
        for h in range {
            self.add(h.hand.cards.map(usize::from), h.weight);
        }
        self.held.extend_from_slice(range);
        true
    }

    fn each_free(&self, dead: u64, mut visit: impl FnMut(usize, usize, f64)) {
        for c in each(self.occupied & !dead) {
            for d in each(self.adj[c] & !dead & ((1 << c) - 1)) {
                visit(c, d, self.w[c][d]);
            }
        }
    }

    fn totals(&self, dead: u64) -> (f64, Row) {
        let mut total = 0.;
        let mut sum = Row::ZERO;
        self.each_free(dead, |a, b, w| {
            total += w;
            sum[a] += w;
            sum[b] += w;
        });
        (total, sum)
    }

    #[inline(always)]
    fn without<const N: usize>(&self, [a, b, c, d]: [usize; 4]) -> (f64, [f64; 4]) {
        let (s, w) = (&self.sum, &self.w);
        // Nothing reads the zeros. They stand for cards that are not there.
        let (mut sc, mut ac, mut bc) = (0., 0., 0.);
        let (mut sd, mut ad, mut bd, mut cd) = (0., 0., 0., 0.);
        if N >= 3 {
            (sc, ac, bc) = (s[c], w[a][c], w[b][c]);
        }
        if N == 4 {
            (sd, ad, bd, cd) = (s[d], w[a][d], w[b][d], w[c][d]);
        }
        let on_two = [w[a][b], ac, ad, bc, bd, cd];
        remove::<N, f64>(self.total, [s[a], s[b], sc, sd], on_two)
    }

    /// The same for the four suits a of a rank, and the cards [b, c].
    #[inline(always)]
    fn without_suits<F: Four>(&self, four: F, r: usize, [b, c]: [usize; 2]) -> (F::V, [F::V; 4]) {
        let (s, w) = (&self.sum, &self.w);
        let (ab, ac) = (four.load(w[b].suits(r)), four.load(w[c].suits(r)));
        let (sa, sb, sc) = (four.load(s.suits(r)), four.all(s[b]), four.all(s[c]));
        let bc = four.all(w[b][c]);
        remove::<3, F::V>(
            four.all(self.total),
            [sa, sb, sc, sc],
            [ab, ac, ac, bc, bc, bc],
        )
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
        // The range without one more card, for the few cards that need it.
        let mut rows: Vec<(usize, f64, Row)> = Vec::new();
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
            let mask = dead | (1 << i);
            let row = rows.iter().position(|row| row.0 == i).unwrap_or_else(|| {
                let (t, counts) = self.totals(mask);
                rows.push((i, t, counts));
                rows.len() - 1
            });
            let (_, t, counts) = &rows[row];
            value += w * if *t > 0. && t - counts[j] <= CANCELLATION * t {
                self.totals(mask | (1 << j)).0
            } else {
                t - counts[j]
            };
        });
        value
    }
}

/// Without the first N of four cards: a range's total, and what is left on
/// each of them. `s` is the weight on each card, `w` that on each two.
#[inline(always)]
fn remove<const N: usize, T: Number>(total: T, s: [T; 4], w: [T; 6]) -> (T, [T; 4]) {
    let [a, b, c, d] = s;
    let [ab, ac, ad, bc, bd, cd] = w;
    match N {
        2 => (total - (a + b) + ab, [a - ab, b - ab, c, d]),
        3 => (
            total - (a + b + c) + (ab + ac + bc),
            [a - ab - ac, b - ab - bc, c - ac - bc, d],
        ),
        _ => (
            total - (a + b + c + d) + (ab + cd + ac + ad + bc + bd),
            [
                a - ab - ac - ad,
                b - ab - bc - bd,
                c - cd - ac - bc,
                d - cd - ad - bd,
            ],
        ),
    }
}

/// The mass of the pairs from two ranges that `remove` has been through.
#[inline(always)]
fn compatible<const N: usize, T: Number>(
    rest: T,
    (tx, x): (T, [T; 4]),
    (ty, y): (T, [T; 4]),
    linear: T,
    cross: T,
) -> T {
    let mut restore = x[0] * y[0] + x[1] * y[1];
    if N >= 3 {
        restore = restore + x[2] * y[2];
    }
    if N == 4 {
        restore = restore + x[3] * y[3];
    }
    tx * ty + rest + (linear - cross) + restore
}

struct Cross {
    rest: f64,
    cutoff: f64,
    u: Row,
    g: Grid,
    /// The ranks each row of g has numbers in.
    used: [u64; C],
    /// Whether it is what `start` made of two sides that are still the same.
    held: bool,
}

impl Cross {
    fn clear(&mut self) {
        self.held = false;
        self.rest = 0.;
        self.cutoff = 0.;
        self.u = Row::ZERO;
        for (row, used) in self.g.iter_mut().zip(&mut self.used) {
            for r in each(std::mem::take(used)) {
                *row.suits_mut(r) = [0.; 4];
            }
        }
    }

    #[inline(always)]
    fn add<F: Four>(&mut self, four: F, y: &Side, [a, b]: [usize; 2], w: f64, total: f64) {
        if y.total != 0.0 {
            let (ya, yb) = (&y.w[a], &y.w[b]);
            let same = ya[b];
            // Elsewhere both rows are 0.
            let filled = ranks(y.adj[a] | y.adj[b]);
            self.used[a] |= filled;
            self.used[b] |= filled;
            let [ga, gb] = self.g.get_disjoint_mut([a, b]).unwrap();
            let more = four.all(w);
            for r in each(filled) {
                let (pa, pb) = (four.load(ya.suits(r)), four.load(yb.suits(r)));
                let to = [&mut self.u, &mut *ga, &mut *gb];
                for (row, p) in to.into_iter().zip([pa + pb, pb, pa]) {
                    let row = row.suits_mut(r);
                    four.store(four.load(row) + more * p, row);
                }
            }
            ga.add(four, b, -(w * same));
            self.u.add(four, a, w * (y.sum[b] - 2.0 * same));
            self.u.add(four, b, w * (y.sum[a] - 2.0 * same));
            self.rest += w * (same - y.sum[a] - y.sum[b]);
            // rest is minus the mass of conflicting pairs. Include both
            // operands of the cancellation, once per update, not per query.
            self.cutoff = CANCELLATION * (total * y.total - self.rest);
        }
    }

    /// g(i, j) in both directions.
    #[inline(always)]
    fn g(&self, i: usize, j: usize) -> f64 {
        self.g[i][j] + self.g[j][i]
    }

    /// g(c, j) for the four suits j of a rank.
    #[inline(always)]
    fn beside_suits<F: Four>(&self, four: F, c: usize, r: usize) -> F::V {
        let rows: &[Row; 4] = &self.g.as_chunks().0[r / 4];
        let column = four.of([&rows[0][c], &rows[1][c], &rows[2][c], &rows[3][c]]);
        four.load(self.g[c].suits(r)) + column
    }

    #[inline(always)]
    fn excluding<const N: usize>(&self, left: &Side, right: &Side, cards: [usize; 4]) -> f64 {
        let [a, b, c, d] = cards;
        let (tx, x) = left.without::<N>(cards);
        let (ty, y) = right.without::<N>(cards);
        let mut linear = self.u[a] + self.u[b];
        let mut cross = self.g(a, b);
        if N >= 3 {
            linear += self.u[c];
            cross += self.g(a, c) + self.g(b, c);
        }
        if N == 4 {
            linear += self.u[d];
            cross += self.g(a, d) + self.g(b, d) + self.g(c, d);
        }
        let value = compatible::<N, f64>(self.rest, (tx, x), (ty, y), linear, cross);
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

/// Up to four hands of hero, to query side by side.
pub(super) struct Quad {
    cards: [[usize; 4]; 2],
    // A place without a hand has all cards, so it never has a deal.
    mask: [u64; 4],
}

impl Quad {
    #[inline(always)]
    pub fn new(hands: &[Hand]) -> Self {
        let at = |i: usize| hands.get(i).unwrap_or(&hands[0]);
        Self {
            cards: [0, 1].map(|k| [0, 1, 2, 3].map(|i| at(i).cards[k] as usize)),
            mask: [0, 1, 2, 3].map(|i| hands.get(i).map_or(!0, |h| h.mask)),
        }
    }
}

/// Four numbers of each kind for each card c that the other hand may have:
/// W[ac], W[bc] on both sides, g(ac) + g(bc).
#[repr(C, align(32))]
pub(super) struct Shared([[[f64; 4]; 5]; C]);

impl Shared {
    pub fn new() -> Box<Self> {
        Box::new(Self([[[0.; 4]; 5]; C]))
    }
}

/// Everything about hero's hands [a, b] that a query beside them needs.
pub(super) struct Beside<'a, F: Four> {
    four: F,
    mass: &'a Mass,
    hero: &'a Quad,
    /// S[a], S[b] and W[ab] on each side.
    side: [[F::V; 3]; 2],
    linear: F::V,
    cross: F::V,
    shared: &'a Shared,
}

/// A row at four cards.
#[inline(always)]
fn at<F: Four>(four: F, row: &Row, [i, j, k, l]: [usize; 4]) -> F::V {
    four.of([&row[i], &row[j], &row[k], &row[l]])
}

/// A grid at four rows and as many columns.
#[inline(always)]
fn both<F: Four>(four: F, g: &Grid, a: [usize; 4], b: [usize; 4]) -> F::V {
    four.of([
        &g[a[0]][b[0]],
        &g[a[1]][b[1]],
        &g[a[2]][b[2]],
        &g[a[3]][b[3]],
    ])
}

impl<F: Four> Beside<'_, F> {
    #[inline(always)]
    fn without(&self, i: usize, [c, d]: [usize; 2]) -> (F::V, [F::V; 4]) {
        let four = self.four;
        let (range, [a, b, ab]) = (&self.mass.side[i], self.side[i]);
        let (with_c, with_d) = (&self.shared.0[c], &self.shared.0[d]);
        let (ac, bc) = (four.load(&with_c[2 * i]), four.load(&with_c[2 * i + 1]));
        let (ad, bd) = (four.load(&with_d[2 * i]), four.load(&with_d[2 * i + 1]));
        let (sc, sd) = (four.all(range.sum[c]), four.all(range.sum[d]));
        let on_two = [ab, ac, ad, bc, bd, four.all(range.w[c][d])];
        remove::<4, F::V>(four.all(range.total), [a, b, sc, sd], on_two)
    }

    /// What `Mass::pairs` says for each of hero's hands, 0 for those that
    /// share a card with q.
    #[inline(always)]
    pub fn pairs(&self, q: &Hand) -> F::V {
        let four = self.four;
        let [c, d] = [q.cards[0] as usize, q.cards[1] as usize];
        let (left, right) = (self.without(0, [c, d]), self.without(1, [c, d]));
        let of = &self.mass.cross[2];
        let linear = self.linear + four.all(of.u[c]) + four.all(of.u[d]);
        let (with_c, with_d) = (&self.shared.0[c][4], &self.shared.0[d][4]);
        let cross = self.cross + four.load(with_c) + (four.load(with_d) + four.all(of.g(c, d)));
        let value = compatible::<4, F::V>(four.all(of.rest), left, right, linear, cross);
        let free = four.apart(&self.hero.mask, q.mask);
        let low = four.bits(free) & !four.bits(four.above(value, four.all(of.cutoff)));
        let mut value = four.only(value, free);
        if low != 0 {
            let mut each = [0.; 4];
            four.store(value, &mut each);
            self.resum(q, low, &mut each);
            value = four.load(&each);
        }
        value
    }

    #[cold]
    #[inline(never)]
    fn resum(&self, q: &Hand, low: u32, value: &mut [f64; 4]) {
        let [a, b] = self.hero.cards;
        for i in each(u64::from(low)) {
            value[i] = self.mass.pairs([a[i] as u8, b[i] as u8], q.cards);
        }
    }
}

/// One range beside [a, b] and the four suits j of some rank, for `Mass::hits`.
struct Hit<'a, const N: usize, F: Four> {
    four: F,
    range: &'a Side,
    rows: [&'a Row; 2],
    total: F::V,
    /// S[a], S[b] and W[ab].
    known: [F::V; 3],
}

impl<'a, const N: usize, F: Four> Hit<'a, N, F> {
    #[inline(always)]
    fn new(four: F, range: &'a Side, [a, b]: [usize; 2]) -> Self {
        let rows = [&range.w[a], &range.w[b]];
        let known = [
            four.all(range.sum[a]),
            four.all(range.sum[b]),
            four.all(rows[0][b]),
        ];
        Self {
            four,
            range,
            rows,
            total: four.all(range.total),
            known,
        }
    }

    #[inline(always)]
    fn without(&self, r: usize) -> (F::V, [F::V; 4]) {
        let (four, [sa, sb, ab]) = (self.four, self.known);
        let sj = four.load(self.range.sum.suits(r));
        let bj = four.load(self.rows[1].suits(r));
        if N == 2 {
            remove::<2, F::V>(self.total, [sb, sj, sj, sj], [bj; 6])
        } else {
            let aj = four.load(self.rows[0].suits(r));
            remove::<3, F::V>(self.total, [sa, sb, sj, sj], [ab, aj, aj, bj, bj, bj])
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
        let grid = || Box::new([Row::ZERO; C]);
        Self {
            side: std::array::from_fn(|_| Side {
                total: 0.0,
                occupied: 0,
                sum: Row::ZERO,
                w: grid(),
                adj: [0; C],
                held: Vec::new(),
            }),
            cross: std::array::from_fn(|_| Cross {
                rest: 0.0,
                cutoff: 0.0,
                u: Row::ZERO,
                g: grid(),
                used: [0; C],
                held: false,
            }),
            total: 0.,
        }
    }

    /// Begin a sweep of N ranges. Those given are there from the start, the
    /// others are empty. Whoever folds has the same range at each end of the
    /// tree from there on, so keep what comes of such ranges alone.
    #[inline(always)]
    pub fn start<const N: usize, F: Four>(&mut self, four: F, ranges: [Option<&[Held]>; N]) {
        for (i, range) in ranges.iter().enumerate() {
            let new = match range {
                Some(range) => self.side[i].hold(range),
                None => {
                    self.side[i].clear();
                    true
                }
            };
            if new {
                self.cross[(i + 1) % 3].held = false;
                self.cross[(i + 2) % 3].held = false;
            }
        }
        for i in 1..N {
            for j in 0..i {
                let cross = &mut self.cross[3 - i - j];
                let (Some(range), true) = (ranges[i], ranges[j].is_some()) else {
                    cross.clear();
                    continue;
                };
                if cross.held {
                    continue;
                }
                cross.clear();
                let total = self.side[i].total;
                for h in range {
                    let cards = h.hand.cards.map(usize::from);
                    cross.add(four, &self.side[j], cards, h.weight, total);
                }
                cross.held = true;
            }
        }
        self.total = 0.;
        if N == 3 && ranges.iter().all(Option::is_some) {
            for h in ranges.into_iter().flatten().last().into_iter().flatten() {
                let [a, b] = h.hand.cards.map(usize::from);
                self.total += h.weight * self.pair::<2>(2, [a, b, 0, 0]);
            }
        }
    }

    #[inline(always)]
    fn pair<const N: usize>(&self, i: usize, cards: [usize; 4]) -> f64 {
        self.cross[i].excluding::<N>(&self.side[(i + 1) % 3], &self.side[(i + 2) % 3], cards)
    }

    #[inline(always)]
    pub fn add<const N: usize, F: Four>(&mut self, four: F, i: usize, cards: [u8; 2], w: f64) {
        debug_assert!(w >= 0. && w.is_finite());
        debug_assert!(self.side[i].held.is_empty(), "the range was given whole");
        let [a, b] = [cards[0] as usize, cards[1] as usize];
        let total = self.side[i].total + w;
        if N == 2 {
            self.cross[2].add(four, &self.side[1 - i], [a, b], w, total);
        } else {
            self.total += w * self.pair::<2>(i, [a, b, 0, 0]);
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            self.cross[j].add(four, &self.side[k], [a, b], w, total);
            self.cross[k].add(four, &self.side[j], [a, b], w, total);
        }
        self.side[i].add([a, b], w);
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

    /// Get ready to query beside hero's hands and hands of the given cards.
    #[inline(always)]
    pub fn beside<'a, F: Four>(
        &'a self,
        four: F,
        hero: &'a Quad,
        cards: u64,
        shared: &'a mut Shared,
    ) -> Beside<'a, F> {
        let [a, b] = hero.cards;
        let [x, y, _] = &self.side;
        let of = &self.cross[2];
        for c in each(cards) {
            let to = &mut shared.0[c];
            four.store(at(four, &x.w[c], a), &mut to[0]);
            four.store(at(four, &x.w[c], b), &mut to[1]);
            four.store(at(four, &y.w[c], a), &mut to[2]);
            four.store(at(four, &y.w[c], b), &mut to[3]);
            let ac = at(four, &of.g[c], a) + both(four, &of.g, a, [c; 4]);
            let bc = at(four, &of.g[c], b) + both(four, &of.g, b, [c; 4]);
            four.store(ac + bc, &mut to[4]);
        }
        Beside {
            four,
            mass: self,
            hero,
            side: [
                [
                    at(four, &x.sum, a),
                    at(four, &x.sum, b),
                    both(four, &x.w, a, b),
                ],
                [
                    at(four, &y.sum, a),
                    at(four, &y.sum, b),
                    both(four, &y.w, a, b),
                ],
            ],
            linear: at(four, &of.u, a) + at(four, &of.u, b),
            cross: both(four, &of.g, a, b) + both(four, &of.g, b, a),
            shared,
        }
    }

    /// The mass of the triples beside each of these hands of hero.
    ///
    /// Remove triples hitting a, then those hitting b but not a. In
    /// the second sum neither the selected edge nor either remaining
    /// opponent may use a. At most 6(C-1) incident edges, O(1) per edge.
    /// The first sum serves all hands that share a. For the second, take
    /// hands together that share b and the rank of a.
    #[inline(always)]
    pub fn triples<F: Four>(&self, four: F, hero: &[Hand], mut found: impl FnMut(&Hand, f64)) {
        if self.total == 0. {
            return;
        }
        // Both total and blocked sum w * pair(...). Before card removal
        // each pair has the scale of the other two range totals, even
        // when almost all pairs conflict. Summing that scale over w
        // gives the independent triple mass, not the surviving total.
        let scale = self.side[0].total * self.side[1].total * self.side[2].total;
        let mut first = [-1.; C];
        // By b the hands that wait for others with an a of the same rank:
        // one more than the place in `hero`, by the suit of a.
        let mut waiting = [[0u16; 4]; C];
        let mut rank = [0u8; C];
        let mut some = 0u64;
        for (i, h) in hero.iter().enumerate() {
            let [a, b] = h.cards.map(usize::from);
            if some & (1 << b) != 0 && usize::from(rank[b]) != a / 4 {
                let suits = std::mem::take(&mut waiting[b]);
                self.of_a_rank(four, hero, suits, scale, &mut first, &mut found);
            }
            waiting[b][a % 4] = i as u16 + 1;
            rank[b] = (a / 4) as u8;
            some |= 1 << b;
        }
        for b in each(some) {
            self.of_a_rank(four, hero, waiting[b], scale, &mut first, &mut found);
        }
    }

    /// `triples` for the hands in these places, less one: all have the same b,
    /// and an a of the same rank.
    #[inline(always)]
    fn of_a_rank<F: Four>(
        &self,
        four: F,
        hero: &[Hand],
        suits: [u16; 4],
        scale: f64,
        first: &mut [f64; C],
        found: &mut impl FnMut(&Hand, f64),
    ) {
        let hands = suits.map(|place| (place != 0).then(|| &hero[usize::from(place) - 1]));
        let mut blocked = [0.; 4];
        let (mut count, mut r, mut b, mut active) = (0, 0, 0, 0u32);
        for h in hands.into_iter().flatten() {
            let a = usize::from(h.cards[0]);
            if first[a] < 0. {
                first[a] = self.hits::<2, F>(four, [a, a], 0.);
            }
            blocked[a % 4] = first[a];
            active |= 1u32 << (a % 4);
            (count, r, b) = (count + 1, a / 4 * 4, usize::from(h.cards[1]));
        }
        let edges = self.side.each_ref().map(|x| x.adj[b]);
        let sum = |of: fn(u64) -> u64| edges.iter().map(|&x| of(x).count_ones()).sum::<u32>();
        if 5 * sum(|x| x) < 4 * count * sum(ranks) {
            blocked = self.hits_by_suit(four, [r, b], blocked, active);
        } else {
            for h in hands.into_iter().flatten() {
                let [a, b] = h.cards.map(usize::from);
                blocked[a % 4] = self.hits::<3, F>(four, [a, b], blocked[a % 4]);
            }
        }
        for h in hands.into_iter().flatten() {
            let [a, b] = h.cards.map(usize::from);
            let left = self.total - blocked[a % 4];
            let low = left <= CANCELLATION * scale;
            found(h, if low { self.remaining(a, b) } else { left });
        }
    }

    /// `hits::<3>` for the four suits a of a rank, one hand [b, j] after the
    /// other. Suits that hero does not have get any number.
    #[inline(always)]
    fn hits_by_suit<F: Four>(
        &self,
        four: F,
        [r, b]: [usize; 2],
        start: [f64; 4],
        active: u32,
    ) -> [f64; 4] {
        let mut sum = four.load(&start);
        let mut low = 0;
        for i in 0..3 {
            let edges = &self.side[i];
            let of = &self.cross[i];
            let sides = [&self.side[(i + 1) % 3], &self.side[(i + 2) % 3]];
            let (rest, cutoff) = (four.all(of.rest), four.all(of.cutoff));
            let (ua, ub) = (four.load(of.u.suits(r)), four.all(of.u[b]));
            let ab = of.beside_suits(four, b, r);
            for j in each(edges.adj[b]) {
                let left = sides[0].without_suits(four, r, [b, j]);
                let right = sides[1].without_suits(four, r, [b, j]);
                let linear = ua + ub + four.all(of.u[j]);
                let cross = ab + (of.beside_suits(four, j, r) + four.all(of.g(b, j)));
                let mass = compatible::<3, F::V>(rest, left, right, linear, cross);
                // The hand [b, j] hits a where a is j.
                let other = four.differ(four.load(CARDS.suits(r)), four.all(j as f64));
                low |= four.bits(other) & !four.bits(four.above(mass, cutoff));
                sum = sum + four.only(four.all(edges.w[b][j]), other) * mass;
            }
        }
        let mut each = [0.; 4];
        four.store(sum, &mut each);
        low &= active;
        for i in 0..4 {
            if low & (1 << i) != 0 {
                each[i] = self.hits_one_by_one::<3>([r + i, b], start[i]);
            }
        }
        each
    }

    /// Add to `sum` the triples with a hand [b, j]: for N = 2 those hitting
    /// a = b, for N = 3 those hitting b but not a. The four suits of j at once.
    #[inline(always)]
    fn hits<const N: usize, F: Four>(&self, four: F, [a, b]: [usize; 2], start: f64) -> f64 {
        let mut sum = start;
        let mut low = 0;
        for i in 0..3 {
            let edges = &self.side[i];
            let hits = edges.adj[b] & !(1 << a);
            if hits == 0 {
                continue;
            }
            let of = &self.cross[i];
            let left = Hit::<N, F>::new(four, &self.side[(i + 1) % 3], [a, b]);
            let right = Hit::<N, F>::new(four, &self.side[(i + 2) % 3], [a, b]);
            let (rest, cutoff) = (four.all(of.rest), four.all(of.cutoff));
            let (ua, ub, ab) = (four.all(of.u[a]), four.all(of.u[b]), four.all(of.g(a, b)));
            for r in each(ranks(hits)) {
                let mut w = four.load(edges.w[b].suits(r));
                let (left, right) = (left.without(r), right.without(r));
                let (uj, bj) = (four.load(of.u.suits(r)), of.beside_suits(four, b, r));
                let mass = if N == 2 {
                    compatible::<2, F::V>(rest, left, right, ub + uj, bj)
                } else {
                    // The hand [b, a] hits a.
                    w = four.only(
                        w,
                        four.differ(four.load(CARDS.suits(r)), four.all(a as f64)),
                    );
                    let aj = of.beside_suits(four, a, r);
                    compatible::<3, F::V>(rest, left, right, ua + ub + uj, ab + (aj + bj))
                };
                low |= !four.bits(four.above(mass, cutoff)) & (hits >> r) as u32;
                let mut part = [0.; 4];
                four.store(w * mass, &mut part);
                sum = sum + part[0] + part[1] + part[2] + part[3];
            }
        }
        if low & 15 != 0 {
            return self.hits_one_by_one::<N>([a, b], start);
        }
        sum
    }

    /// The same where some pair needs `Side::remaining`.
    #[cold]
    #[inline(never)]
    fn hits_one_by_one<const N: usize>(&self, [a, b]: [usize; 2], start: f64) -> f64 {
        let mut sum = start;
        for (i, x) in self.side.iter().enumerate() {
            for j in each(x.adj[b] & !(1 << a)) {
                let cards = if N == 2 { [a, j, 0, 0] } else { [a, b, j, 0] };
                sum += x.w[b][j] * self.pair::<N>(i, cards);
            }
        }
        sum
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

/// `Mass::pairs` of two ranges beside each of hero's hands and hands of a third
/// player. When the two have folded, all that changes from one end of the tree
/// to the next is the weight of the third player's hands.
pub(super) struct Known {
    hero: Vec<[u8; 2]>,
    ranges: [Vec<Held>; 2],
    /// For each hand by `combo_index` its row, and which hands have one.
    row_of: Vec<Option<u16>>,
    hands: Vec<u16>,
    /// Each row has the masses for hero's fours from this one on.
    from: Vec<usize>,
    /// By hero's hands in fours, and four more, so that four can be read
    /// from any hand on.
    mass: Vec<[f64; 4]>,
    /// Where the rows start that `fill` was asked for.
    rows: Vec<usize>,
}

impl Known {
    /// Fours to keep: 1 MB.
    const MOST: usize = 1 << 15;

    pub fn new() -> Self {
        Self {
            hero: Vec::new(),
            ranges: Default::default(),
            row_of: vec![None; NUM_COMBOS],
            hands: Vec::new(),
            from: Vec::new(),
            mass: Vec::new(),
            rows: Vec::new(),
        }
    }

    fn forget(&mut self) {
        for hand in self.hands.drain(..) {
            self.row_of[hand as usize] = None;
        }
        self.from.clear();
    }

    pub fn is_for(&self, hero: &[Hand], [r, s]: [&[Held]; 2]) -> bool {
        hero.len() == self.hero.len()
            && hero
                .iter()
                .zip(&self.hero)
                .all(|(h, cards)| h.cards == *cards)
            && same(&self.ranges[0], r)
            && same(&self.ranges[1], s)
    }

    pub fn begin(&mut self, hero: &[Hand], ranges: [&[Held]; 2]) {
        self.forget();
        self.hero.clear();
        self.hero.extend(hero.iter().map(|h| h.cards));
        for (kept, range) in self.ranges.iter_mut().zip(ranges) {
            kept.clear();
            kept.extend_from_slice(range);
        }
    }

    /// Whether masses beside this many hands of each are few enough to keep.
    pub fn fits(hero: usize, others: usize) -> bool {
        hero.div_ceil(4) * others <= Self::MOST
    }

    /// Have the masses beside all these hands, for each from the place among
    /// hero's hands that `first` says to the end. The hands come by growing `first`.
    #[inline(always)]
    pub fn fill<F: Four>(
        &mut self,
        four: F,
        (mass, shared): (&mut Mass, &mut Shared),
        hero: &[Hand],
        others: &[Held],
        first: impl Fn(&Hand) -> usize,
    ) {
        debug_assert!(others.is_sorted_by_key(|o| first(&o.hand)));
        let fours = hero.len().div_ceil(4);
        let combo = |o: &Held| combo_index(o.hand.cards[0], o.hand.cards[1]);
        let new = others.iter().filter(|o| self.row_of[combo(o)].is_none());
        if fours * (self.hands.len() + new.count()) > Self::MOST {
            self.forget();
        }
        self.rows.clear();
        // Which hands lack masses, and for which of hero's fours.
        let mut lacking: Vec<(Hand, usize, [usize; 2])> = Vec::new();
        for o in others {
            let combo = combo(o);
            let row = *self.row_of[combo].get_or_insert_with(|| {
                self.hands.push(combo as u16);
                self.from.push(fours);
                self.hands.len() as u16 - 1
            }) as usize;
            self.rows.push(4 * fours * row);
            let need = first(&o.hand) / 4;
            if need < self.from[row] {
                lacking.push((o.hand, fours * row, [need, self.from[row]]));
                self.from[row] = need;
            }
        }
        if lacking.is_empty() {
            return;
        }
        let size = fours * self.hands.len() + 1;
        if self.mass.len() < size {
            self.mass.resize(size, [0.; 4]);
        }
        let [r, s] = &self.ranges;
        mass.start::<2, F>(four, [Some(r), Some(s)]);
        let (mut some, mut cards) = (0, 0);
        for (i, hands) in hero.chunks(4).enumerate() {
            while let Some((hand, _, _)) = lacking.get(some).filter(|x| x.2[0] <= i) {
                cards |= hand.mask;
                some += 1;
            }
            if some == 0 {
                continue;
            }
            let quad = Quad::new(hands);
            let beside = mass.beside(four, &quad, cards, shared);
            for (hand, row, [_, end]) in &lacking[..some] {
                if i < *end {
                    four.store(beside.pairs(hand), &mut self.mass[row + i]);
                }
            }
        }
    }

    /// For the j-th hand that `fill` was asked for, the masses beside hero's
    /// hand at `start` and the next three.
    #[inline(always)]
    pub fn pairs<F: Four>(&self, four: F, j: usize, start: usize) -> F::V {
        let at = self.rows[j] + start;
        four.load(self.mass.as_flattened()[at..at + 4].try_into().unwrap())
    }
}

/// Four numbers side by side: in a register where the processor has AVX2, in
/// an array elsewhere. Every addition and multiplication is rounded on its
/// own (never fused), so both give the same results to the last bit.
///
/// All that works with them has to be `#[inline(always)]`, down from a function
/// that is built for AVX2. A closure or another function that the compiler
/// leaves apart is built for any processor, as the installers are: there each
/// single addition becomes a call, ten times as slow as no AVX2 at all.
pub(super) mod four {
    use std::array::from_fn;
    use std::ops::{Add, Mul, Sub};

    /// What the formulas need of one number or of four.
    pub trait Number: Copy + Add<Output = Self> + Sub<Output = Self> + Mul<Output = Self> {}
    impl<T: Copy + Add<Output = T> + Sub<Output = T> + Mul<Output = T>> Number for T {}

    pub trait Four: Copy {
        type V: Number;
        /// Yes or no for each of the four.
        type Which: Copy;
        fn all(self, x: f64) -> Self::V;
        /// x in one place and 0 in the others.
        fn one(self, place: usize, x: f64) -> Self::V;
        fn of(self, x: [&f64; 4]) -> Self::V;
        fn load(self, x: &[f64; 4]) -> Self::V;
        fn store(self, v: Self::V, to: &mut [f64; 4]);
        fn above(self, v: Self::V, least: Self::V) -> Self::Which;
        fn differ(self, v: Self::V, other: Self::V) -> Self::Which;
        /// Where a mask has no card of `other`.
        fn apart(self, masks: &[u64; 4], other: u64) -> Self::Which;
        /// 0 for the rest.
        fn only(self, v: Self::V, which: Self::Which) -> Self::V;
        /// The first of the four in the lowest bit.
        fn bits(self, which: Self::Which) -> u32;
    }

    #[derive(Clone, Copy)]
    pub struct Plain;

    #[derive(Clone, Copy)]
    pub struct Array([f64; 4]);

    impl Add for Array {
        type Output = Self;
        #[inline(always)]
        fn add(self, other: Self) -> Self {
            Self(from_fn(|i| self.0[i] + other.0[i]))
        }
    }
    impl Sub for Array {
        type Output = Self;
        #[inline(always)]
        fn sub(self, other: Self) -> Self {
            Self(from_fn(|i| self.0[i] - other.0[i]))
        }
    }
    impl Mul for Array {
        type Output = Self;
        #[inline(always)]
        fn mul(self, other: Self) -> Self {
            Self(from_fn(|i| self.0[i] * other.0[i]))
        }
    }

    impl Four for Plain {
        type V = Array;
        type Which = [bool; 4];
        #[inline(always)]
        fn all(self, x: f64) -> Array {
            Array([x; 4])
        }
        #[inline(always)]
        fn one(self, place: usize, x: f64) -> Array {
            Array(from_fn(|i| if i == place { x } else { 0. }))
        }
        #[inline(always)]
        fn of(self, x: [&f64; 4]) -> Array {
            Array(x.map(|x| *x))
        }
        #[inline(always)]
        fn load(self, x: &[f64; 4]) -> Array {
            Array(*x)
        }
        #[inline(always)]
        fn store(self, v: Array, to: &mut [f64; 4]) {
            *to = v.0;
        }
        #[inline(always)]
        fn above(self, v: Array, least: Array) -> [bool; 4] {
            from_fn(|i| v.0[i] > least.0[i])
        }
        #[inline(always)]
        fn differ(self, v: Array, other: Array) -> [bool; 4] {
            from_fn(|i| v.0[i] != other.0[i])
        }
        #[inline(always)]
        fn apart(self, masks: &[u64; 4], other: u64) -> [bool; 4] {
            from_fn(|i| masks[i] & other == 0)
        }
        #[inline(always)]
        fn only(self, v: Array, which: [bool; 4]) -> Array {
            Array(from_fn(|i| if which[i] { v.0[i] } else { 0. }))
        }
        #[inline(always)]
        fn bits(self, which: [bool; 4]) -> u32 {
            (0..4).fold(0, |bits, i| bits | u32::from(which[i]) << i)
        }
    }

    #[cfg(target_arch = "x86_64")]
    pub use avx2::Avx2;

    #[cfg(target_arch = "x86_64")]
    mod avx2 {
        use super::{Add, Four, Mul, Sub};
        use std::arch::x86_64::*;

        /// Only `here` makes one, so whoever has one is on a processor that
        /// has AVX2. That makes every `unsafe` below sound: a `Register`
        /// comes from an `Avx2`, and nothing here touches memory other than
        /// through references.
        #[derive(Clone, Copy)]
        pub struct Avx2(());

        impl Avx2 {
            #[inline(always)]
            pub fn here() -> Option<Self> {
                is_x86_feature_detected!("avx2").then_some(Self(()))
            }
        }

        #[derive(Clone, Copy)]
        pub struct Register(__m256d);

        impl Add for Register {
            type Output = Self;
            #[inline(always)]
            fn add(self, other: Self) -> Self {
                Self(unsafe { _mm256_add_pd(self.0, other.0) })
            }
        }
        impl Sub for Register {
            type Output = Self;
            #[inline(always)]
            fn sub(self, other: Self) -> Self {
                Self(unsafe { _mm256_sub_pd(self.0, other.0) })
            }
        }
        impl Mul for Register {
            type Output = Self;
            #[inline(always)]
            fn mul(self, other: Self) -> Self {
                Self(unsafe { _mm256_mul_pd(self.0, other.0) })
            }
        }

        impl Four for Avx2 {
            type V = Register;
            type Which = Register;
            #[inline(always)]
            fn all(self, x: f64) -> Register {
                Register(unsafe { _mm256_set1_pd(x) })
            }
            #[inline(always)]
            fn one(self, place: usize, x: f64) -> Register {
                static PLACES: [[u64; 4]; 4] =
                    [[!0, 0, 0, 0], [0, !0, 0, 0], [0, 0, !0, 0], [0, 0, 0, !0]];
                Register(unsafe {
                    let place = _mm256_loadu_pd(PLACES[place].as_ptr().cast());
                    _mm256_and_pd(_mm256_set1_pd(x), place)
                })
            }
            #[inline(always)]
            fn of(self, [a, b, c, d]: [&f64; 4]) -> Register {
                Register(unsafe { _mm256_setr_pd(*a, *b, *c, *d) })
            }
            #[inline(always)]
            fn load(self, x: &[f64; 4]) -> Register {
                Register(unsafe { _mm256_loadu_pd(x.as_ptr()) })
            }
            #[inline(always)]
            fn store(self, v: Register, to: &mut [f64; 4]) {
                unsafe { _mm256_storeu_pd(to.as_mut_ptr(), v.0) }
            }
            #[inline(always)]
            fn above(self, v: Register, least: Register) -> Register {
                Register(unsafe { _mm256_cmp_pd::<_CMP_GT_OQ>(v.0, least.0) })
            }
            #[inline(always)]
            fn differ(self, v: Register, other: Register) -> Register {
                Register(unsafe { _mm256_cmp_pd::<_CMP_NEQ_UQ>(v.0, other.0) })
            }
            #[inline(always)]
            fn apart(self, masks: &[u64; 4], other: u64) -> Register {
                Register(unsafe {
                    let masks = _mm256_loadu_si256(masks.as_ptr().cast());
                    let common = _mm256_and_si256(masks, _mm256_set1_epi64x(other as i64));
                    _mm256_castsi256_pd(_mm256_cmpeq_epi64(common, _mm256_setzero_si256()))
                })
            }
            #[inline(always)]
            fn only(self, v: Register, which: Register) -> Register {
                Register(unsafe { _mm256_and_pd(v.0, which.0) })
            }
            #[inline(always)]
            fn bits(self, which: Register) -> u32 {
                unsafe { _mm256_movemask_pd(which.0) as u32 }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use four::Plain;

    /// From 0 to 1.
    fn draw(seed: &mut u64) -> f64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 11) as f64 / (1u64 << 53) as f64
    }

    /// This share of all hands. Those with none of the `common` cards, if there
    /// are any, hardly ever come: of two such ranges little is left where these
    /// cards are gone or taken, and what `Cross` says then has lost its digits.
    fn range(seed: &mut u64, share: f64, common: u64) -> Vec<Held> {
        let mut held = vec![];
        for (a, b) in (0..C as u8).flat_map(|a| (0..a).map(move |b| (a, b))) {
            if draw(seed) < share {
                let hand = Hand {
                    mask: 1 << a | 1 << b,
                    rank: 0,
                    index: combo_index(a, b) as u16,
                    cards: [a, b],
                };
                let tiny = common != 0 && common & hand.mask == 0;
                let weight = draw(seed) * if tiny { 1e-10 } else { 1.0 };
                held.push(Held { hand, weight });
            }
        }
        held
    }

    /// The triples beside a hand, one pair query after the other.
    fn triples(mass: &Mass, h: &Hand) -> (f64, bool) {
        let [a, b] = h.cards.map(usize::from);
        let blocked = mass.hits_one_by_one::<2>([a, a], 0.0);
        let left = mass.total - mass.hits_one_by_one::<3>([a, b], blocked);
        let scale = mass.side.iter().map(|side| side.total).product::<f64>();
        if left <= CANCELLATION * scale {
            (mass.remaining(a, b), true)
        } else {
            (left, false)
        }
    }

    #[inline(always)]
    fn check(four: impl Four) {
        let seed = &mut 3;
        let (mut mass, mut shared, mut known) = (Mass::new(), Shared::new(), Known::new());
        // How often a sum had to be made anew: for triples, for pairs that go
        // into other triples, and for pairs beside two hands.
        let mut anew = [0; 3];
        for turn in 0..18 {
            let (one, two) = (1 << (2 * turn), 1 << (51 - turn));
            let common = [[0; 3], [one; 3], [one | two, one | two, 0]][turn % 3];
            let share = [0.03, 0.15][turn % 2];
            let [x, y, z] = common.map(|common| range(seed, share, common));
            let hero: Vec<Hand> = range(seed, 0.3, 0).iter().map(|h| h.hand).collect();

            mass.start(four, [Some(&x), Some(&y), None]);
            for h in &z {
                mass.add::<3, _>(four, 2, h.hand.cards, h.weight);
            }
            let few = |i: usize, sum: f64| usize::from(sum > 0.0 && sum <= mass.cross[i].cutoff);
            let mut found = 0;
            mass.triples(four, &hero, |h, got| {
                let (want, low) = triples(&mass, h);
                assert!(got.to_bits() == want.to_bits(), "{got} for {want}");
                found += 1;
                anew[0] += usize::from(low && want > 0.0);
                let a = usize::from(h.cards[0]);
                for i in (0..3).filter(|_| !low) {
                    let pairs = each(mass.side[i].adj[a]).map(|j| mass.pair::<2>(i, [a, j, 0, 0]));
                    anew[1] += pairs.map(|pairs| few(i, pairs)).sum::<usize>();
                }
            });
            assert_eq!(found, hero.len());

            if turn % 2 == 1 {
                continue;
            }
            // Fill in parts: other hands and other firsts, until there are too many.
            known.begin(&hero, [&x, &y]);
            for _ in 0..4 {
                let mut others = range(seed, 0.1, 0);
                others.sort_by_key(|o| o.hand.index % 7);
                let skip = (draw(seed) * hero.len() as f64) as usize;
                let first = |o: &Hand| usize::from(o.index % 7) * skip / 7;
                known.fill(four, (&mut mass, &mut shared), &hero, &others, first);
                assert!(known.mass.len() <= Known::MOST + 1);
                for (j, o) in others.iter().enumerate() {
                    for start in (first(&o.hand)..hero.len()).step_by(21) {
                        let mut got = [0.0; 4];
                        four.store(known.pairs(four, j, start), &mut got);
                        for (h, got) in hero[start..].iter().zip(got) {
                            let apart = h.mask & o.hand.mask == 0;
                            let want = if apart {
                                mass.pairs(h.cards, o.hand.cards)
                            } else {
                                0.0
                            };
                            assert!(got.to_bits() == want.to_bits(), "{got} for {want}");
                            anew[2] += usize::from(want > 0.0 && want <= mass.cross[2].cutoff);
                        }
                    }
                }
            }
        }
        assert!(
            anew.iter().all(|&n| n > 100),
            "too few hard cases: {anew:?}"
        );
    }

    #[test]
    fn four_side_by_side_say_what_one_query_says() {
        #[cfg(target_arch = "x86_64")]
        if let Some(four) = four::Avx2::here() {
            #[target_feature(enable = "avx2")]
            fn check_avx2(four: four::Avx2) {
                check(four);
            }
            // SAFETY: the processor has AVX2, or there would be no `four`.
            unsafe { check_avx2(four) };
        }
        check(Plain);
    }
}
