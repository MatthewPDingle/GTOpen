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

#[cfg(target_arch = "x86_64")]
use super::pairs::four::Avx2;
use super::{
    eval::{pivots, Reach},
    game::{Hand, Hands},
    pairs::{
        each,
        four::{Four, Plain},
    },
    tree::NP,
};
use crate::cards::{NUM_CARDS, NUM_COMBOS};
use std::cell::RefCell;

/// Numbers to a row. Cards and rows are counted in these throughout, so
/// that a row starts where the sum of its parts says.
const N: usize = 3;
const PAIR: usize = N * (1 + NUM_CARDS);
const TRIPLE: usize = PAIR + N * NUM_COMBOS;
const ACTIVE: usize = TRIPLE + N * (NUM_CARDS * (NUM_CARDS - 1) * (NUM_CARDS - 2) / 6);
const END: usize = ACTIVE + N * NUM_COMBOS;

/// N choose(card, 2) and N choose(card, 3), by N card.
static CHOOSE: [[u32; N * NUM_CARDS]; 2] = {
    let mut table = [[0; N * NUM_CARDS]; 2];
    let mut c = 1;
    while c < NUM_CARDS {
        table[0][N * c] = (N * c * (c - 1) / 2) as u32;
        table[1][N * c] = (N * c * (c - 1) * c.saturating_sub(2) / 6) as u32;
        c += 1;
    }
    table
};

/// A hand on the table's terms.
#[derive(Clone, Copy)]
struct Held {
    mask: u64,
    weight: f64,
    /// N times each card, high card first.
    cards: [u16; 2],
    index: u16,
}

impl Held {
    #[inline(always)]
    fn new(h: &Hand, weight: f64) -> Self {
        let [a, b] = h.cards;
        // `Subsets` relies on it.
        assert!(b < a && usize::from(a) < NUM_CARDS);
        Self {
            mask: 1 << a | 1 << b,
            weight,
            cards: [a, b].map(|c| N as u16 * u16::from(c)),
            index: h.index,
        }
    }

    /// The row of these two cards, counted from the first pair.
    #[inline(always)]
    fn pair(&self) -> usize {
        let [a, b] = self.cards.map(usize::from);
        CHOOSE[0][a] as usize + b
    }
}

/// Where the rows of the subsets of two disjoint hands start. For cards
/// i < j < k the row is i + choose(j,2) + choose(k,3).
struct Subsets {
    one: [usize; 4],
    /// The first three and the last three are complements: 0 and 5, 1 and
    /// 4, 2 and 3.
    two: [usize; 6],
    three: [usize; 4],
}

impl Subsets {
    /// None where the hands share a card.
    #[inline(always)]
    fn of(x: &Held, y: &Held) -> Option<Self> {
        if x.mask & y.mask != 0 {
            return None;
        }
        let ([a, b], [c, d]) = (x.cards.map(usize::from), y.cards.map(usize::from));
        let [l, j, k, i] = [a.max(c), a.min(c), b.max(d), b.min(d)];
        let (j, k) = (j.min(k), j.max(k));
        // SAFETY: `Held::new` checked each card, so all are below N NUM_CARDS.
        let choose = |n: usize, card: usize| unsafe { *CHOOSE[n].get_unchecked(card) as usize };
        let [jj, kk, ll] = [choose(0, j), choose(0, k), choose(0, l)];
        let [kt, lt] = [choose(1, k), choose(1, l)];
        Some(Self {
            one: [N + i, N + j, N + k, N + l],
            two: [jj + i, kk + i, kk + j, ll + i, ll + j, ll + k].map(|x| PAIR + x),
            three: [kt + jj + i, lt + jj + i, lt + kk + i, lt + kk + j].map(|x| TRIPLE + x),
        })
    }

    #[inline(always)]
    fn not_empty(&self) -> [usize; 14] {
        let ([a, b, c, d], [e, f, g, h, i, j], [k, l, m, n]) = (self.one, self.two, self.three);
        [a, b, c, d, e, f, g, h, i, j, k, l, m, n]
    }
}

type Prices = [[f64; 3]; 3]; // indexed by hero's relation to q, then r's to s

/// One strength at the table, and where each seat's hands of it are.
struct Group {
    strength: u32,
    hands: [[usize; 2]; NP],
}

fn groups(hands: &Hands) -> Vec<Group> {
    let mut groups = Vec::with_capacity(hands.iter().map(Vec::len).max().unwrap_or(0));
    let mut ends = [0; NP];
    loop {
        let next = hands.iter().zip(ends).filter_map(|(hs, i)| hs.get(i));
        let Some(strength) = next.map(|h| h.rank).min() else {
            return groups;
        };
        let hands = std::array::from_fn(|i| {
            let start = ends[i];
            while hands[i].get(ends[i]).is_some_and(|h| h.rank == strength) {
                ends[i] += 1;
            }
            [start, ends[i]]
        });
        groups.push(Group { strength, hands });
    }
}

/// The hands of one seat, or one digit of their weights, without those that
/// never get here. For each group: its first hand and the one behind its last.
struct Range {
    held: Vec<Held>,
    ends: Vec<[usize; 2]>,
}

impl Range {
    fn new(hands: &Hands, groups: &[Group], seat: usize, weight: impl Fn(&Hand) -> f64) -> Self {
        let hands = &hands[seat];
        let mut held = Vec::with_capacity(hands.len());
        let ends = groups.iter().map(|group| {
            let [i, j] = group.hands[seat];
            let start = held.len();
            for h in &hands[i..j] {
                let weight = weight(h);
                if weight > 0. {
                    held.push(Held::new(h, weight));
                }
            }
            [start, held.len()]
        });
        Self {
            ends: ends.collect(),
            held,
        }
    }

    /// Before, at and after a group, in the order of the sweep.
    #[inline(always)]
    fn split(&self, group: usize, reverse: bool) -> [&[Held]; 3] {
        let [i, j] = self.ends[group];
        let (weaker, stronger) = (&self.held[..i], &self.held[j..]);
        let [before, after] = if reverse {
            [stronger, weaker]
        } else {
            [weaker, stronger]
        };
        [before, &self.held[i..j], after]
    }
}

/// For each subset of up to three cards the mass of the pairs (r, s) that
/// have it: r weaker than s, tied, stronger. Then for each hand its weight
/// for r and for s where the sweep has passed it, and its strength.
struct Table(Vec<f64>);

thread_local! {
    // One more, as rows are read by four.
    static TABLE: RefCell<Table> = RefCell::new(Table(vec![0.; END + 1]));
}

impl Table {
    /// A row and the number behind it.
    #[inline(always)]
    fn row<F: Four>(&self, four: F, start: usize) -> F::V {
        debug_assert!(start + 4 <= self.0.len());
        // SAFETY: the table has END + 1 numbers, and only `Subsets` makes
        // these: the last row it can name starts at ACTIVE - N.
        four.load(unsafe { &*self.0.as_ptr().add(start).cast::<[f64; 4]>() })
    }

    /// `strength` is that of the hands at the boundary, r's and s's.
    #[inline(always)]
    fn insert(&mut self, r: [&[Held]; 3], s: [&[Held]; 3], strength: u32, reverse: bool) {
        let ([u, a, _], [v, b, _]) = (r, s);
        for (seat, hands) in [a, b].into_iter().enumerate() {
            for h in hands {
                self.0[ACTIVE + h.pair() + seat] = h.weight;
                self.0[ACTIVE + h.pair() + 2] = f64::from(strength);
            }
        }
        // Exactly those pairs whose last hand has just arrived.
        let last = if reverse { 0 } else { 2 };
        for (left, right, k) in [(a, b, 1), (a, v, last), (u, b, 2 - last)] {
            let mut every = self.0[k];
            for l in left {
                for r in right {
                    if let Some(subsets) = Subsets::of(l, r) {
                        let both = l.weight * r.weight;
                        every += both;
                        for start in subsets.not_empty() {
                            // SAFETY: as in `row`, and k < N.
                            unsafe { *self.0.get_unchecked_mut(start + k) += both };
                        }
                    }
                }
            }
            self.0[k] = every;
        }
    }

    /// Inclusion-exclusion over the four blocked cards. A four-card
    /// intersection is only six ordered splits. Look those up directly
    /// instead of maintaining another choose(52,4) rows.
    #[inline(always)]
    fn value<F: Four>(&self, four: F, subsets: &Subsets, [h, q]: [&Held; 2], pay: F::V) -> f64 {
        let mut sums = self.row(four, 0);
        for start in subsets.two {
            sums = sums + self.row(four, start);
        }
        for start in subsets.one {
            sums = sums - self.row(four, start);
        }
        for start in subsets.three {
            sums = sums - self.row(four, start);
        }
        // Rarely has the sweep passed both hands of any split.
        let splits = [0, 1, 2].map(|i| self.splits(subsets, i));
        if splits.as_flattened().iter().sum::<f64>() != 0. {
            let mut each = [0.; 4];
            four.store(sums, &mut each);
            self.add_splits(h, q, &mut each);
            sums = four.load(&each);
        }
        let mut each = [0.; 4];
        four.store(sums * pay, &mut each);
        each[0] + each[1] + each[2]
    }

    /// Of the i-th two cards and the two others: the weight of r having these
    /// and s those, and the other way round.
    #[inline(always)]
    fn splits(&self, subsets: &Subsets, i: usize) -> [f64; 2] {
        let weights = |i: usize| -> [f64; 2] {
            let start = subsets.two[i] - PAIR + ACTIVE;
            // SAFETY: as in `row`. The last hand starts at END - N.
            unsafe {
                [
                    *self.0.get_unchecked(start),
                    *self.0.get_unchecked(start + 1),
                ]
            }
        };
        let ([r, s], [other_r, other_s]) = (weights(i), weights(5 - i));
        [r * other_s, other_r * s]
    }

    #[inline(never)]
    fn add_splits(&self, h: &Held, q: &Held, sums: &mut [f64; 4]) {
        let Some(subsets) = Subsets::of(h, q) else {
            return;
        };
        for i in 0..6 {
            let strength = |i: usize| self.0[subsets.two[i] - PAIR + ACTIVE + 2];
            let (r, s) = (strength(i), strength(5 - i));
            let [both, _] = self.splits(&subsets, i);
            sums[usize::from(r >= s) + usize::from(r > s)] += both;
        }
    }

    #[inline(always)]
    fn query<F: Four>(
        &self,
        four: F,
        [_, a, u]: [&[Held]; 3],
        [_, b, v]: [&[Held]; 3],
        coeff: &Prices,
        reverse: bool,
        out: &mut [f64],
    ) {
        // Without a pair in the table every mass is 0.
        if self.0[..N] == [0.; N] {
            return;
        }
        // Exactly those pairs whose first hand is on the boundary.
        let first = if reverse { 2 } else { 0 };
        for (hero, other, relation) in [(a, b, 1), (a, v, first), (u, b, 2 - first)] {
            let price = coeff[relation];
            if other.is_empty() || price == [0.; 3] {
                continue;
            }
            let pay = four.load(&[price[0], price[1], price[2], 0.]);
            for h in hero {
                let mut net = 0.;
                for q in other {
                    if let Some(subsets) = Subsets::of(h, q) {
                        net += q.weight * self.value(four, &subsets, [h, q], pay);
                    }
                }
                out[h.index as usize] += net;
            }
        }
    }

    fn clear(&mut self, r: &[Held], s: &[Held]) {
        for h in r.iter().chain(s) {
            self.0[ACTIVE + h.pair()..][..2].fill(0.);
        }
        let cards = |hands: &[Held]| hands.iter().fold(0, |all, h| all | h.mask);
        let (in_r, in_s) = (cards(r), cards(s));
        let count = |hands: &[Held], cards: u64| hands.len() * cards.count_ones() as usize;
        if count(r, in_s) + count(s, in_r) > 4000 {
            self.0[..ACTIVE].fill(0.);
            return;
        }
        // Sparse ranges touched only a few of the 23,479 rows: three cards
        // are a hand of one range and a card of the other.
        self.0[..PAIR].fill(0.);
        let mut zero = |row: usize| self.0[row..row + N].fill(0.);
        let choose = |n: usize, card: usize| CHOOSE[n][N * card] as usize;
        let below = |card: usize| (1u64 << card) - 1;
        for c in each(in_r | in_s) {
            for d in each((in_r | in_s) & below(c)) {
                zero(PAIR + choose(0, c) + N * d);
            }
        }
        for (hands, others) in [(r, in_s), (s, in_r)] {
            for h in hands {
                let [a, b] = h.cards.map(|c| usize::from(c) / N);
                for c in each(others & below(b)) {
                    zero(TRIPLE + choose(1, a) + choose(0, b) + N * c);
                }
                for c in each(others & below(a) & !below(b + 1)) {
                    zero(TRIPLE + choose(1, a) + choose(0, c) + N * b);
                }
                for c in each(others & !below(a + 1)) {
                    zero(TRIPLE + choose(1, c) + choose(0, a) + N * b);
                }
            }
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
        // In the order of the sweep. The seat is in the lowest two bits.
        let place = |i: usize| (4 * k[i] + i as u8) ^ if reverse { !0 } else { 0 };
        let last = place(r).max(place(s));
        let first = place(p).min(place(q));
        if last < first {
            let tied = usize::from(last / 4 == first / 4);
            let rel = |x: u8, y: u8| (x.cmp(&y) as i8 + 1) as usize;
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

impl Table {
    #[inline(always)]
    fn showdown_in<F: Four>(
        &mut self,
        four: F,
        (hands, p): (&Hands, usize),
        reach: Reach<'_>,
        prizes: &[([u8; NP], [f64; NP])],
        ill_conditioned: bool,
        out: &mut [f64],
    ) {
        out.fill(0.);
        let groups = groups(hands);
        let range = |i: usize, weights: &[f64]| {
            Range::new(hands, &groups, i, |h| weights[h.index as usize])
        };
        let hero = Range::new(hands, &groups, p, |_| 1.);
        // Each opponent as paired with hero, and as swept: whole or by digits.
        let whole: [Vec<Range>; NP] = std::array::from_fn(|i| {
            let other = (i != p).then(|| range(i, reach[i]));
            other.into_iter().collect()
        });
        let parts: Option<[Vec<Range>; NP]> = ill_conditioned.then(|| {
            std::array::from_fn(|i| {
                let digits = if i == p { vec![] } else { digits(reach[i]) };
                digits.iter().map(|weights| range(i, weights)).collect()
            })
        });
        let swept = parts.as_ref().unwrap_or(&whole);
        for reverse in [false, true] {
            for [q, r, s] in pivots(p) {
                let [before, after, strict] = &coefficients(prizes, p, [q, r, s], reverse);
                for x in &swept[r] {
                    for y in &swept[s] {
                        for step in 0..groups.len() {
                            let g = if reverse {
                                groups.len() - 1 - step
                            } else {
                                step
                            };
                            let hero = hero.split(g, reverse);
                            let other = whole[q][0].split(g, reverse);
                            // With no new inner hands the two queries would
                            // read the identical pair mass. Price it once. Hands
                            // that never get here count too.
                            let new = |i: usize| groups[g].hands[i][0] < groups[g].hands[i][1];
                            if !new(r) && !new(s) {
                                self.query(four, hero, other, strict, reverse, out);
                                continue;
                            }
                            self.query(four, hero, other, before, reverse, out);
                            let (x, y) = (x.split(g, reverse), y.split(g, reverse));
                            self.insert(x, y, groups[g].strength, reverse);
                            self.query(four, hero, other, after, reverse, out);
                        }
                        self.clear(&x.held, &y.held);
                    }
                }
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn showdown_avx2(
        &mut self,
        four: Avx2,
        (hands, p): (&Hands, usize),
        reach: Reach<'_>,
        prizes: &[([u8; NP], [f64; NP])],
        ill_conditioned: bool,
        out: &mut [f64],
    ) {
        self.showdown_in(four, (hands, p), reach, prizes, ill_conditioned, out);
    }
}

pub(super) fn showdown(
    hands: &Hands,
    p: usize,
    reach: Reach<'_>,
    prizes: &[([u8; NP], [f64; NP])],
    ill_conditioned: bool,
    out: &mut [f64],
) {
    TABLE.with_borrow_mut(|t| {
        #[cfg(target_arch = "x86_64")]
        if let Some(four) = Avx2::here() {
            // SAFETY: the processor has AVX2, or there would be no `four`.
            return unsafe {
                t.showdown_avx2(four, (hands, p), reach, prizes, ill_conditioned, out)
            };
        }
        t.showdown_in(Plain, (hands, p), reach, prizes, ill_conditioned, out);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multiway4::{Mw4Spot, Mw4SpotConfig, Mw4TreeConfig};

    /// Whatever has been in the table: AVX2 changes no bit, and all is taken
    /// out again, from many hands and from few.
    #[test]
    fn avx2_changes_no_bit_and_the_table_is_left_empty() {
        let ranges = [
            "22+,A2s+,K9s+,Q9s+,J9s+,T9s,98s,87s,76s,A9o+,KTo+,QJo",
            "TT+,AJs+,KQs,AKo,87s",
            "77-JJ,ATs+,KJs+,QJs,AQo",
            "AA,99,65s,A5s",
        ];
        let tree = Mw4TreeConfig::uniform(20.0, 12.0, &[], &[]);
        let spot = Mw4Spot::new(Mw4SpotConfig::new("Ks9d4c7h2s", ranges, tree)).unwrap();
        let hands = &spot.boards[0].hands;
        let mut seed = 7u64;
        let mut draw = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        for turn in 0..60 {
            let some = [0.05, 0.3, 1.0][turn % 3];
            let mut weight = || Some(draw()).filter(|&x| x < some).unwrap_or(0.0);
            let reach = hands
                .each_ref()
                .map(|hs| hs.iter().map(|_| weight()).collect::<Vec<_>>());
            let reach = reach.each_ref().map(|x| &x[..]);
            let ranks = (0..=u8::MAX).map(|code| [0, 2, 4, 6].map(|shift| code >> shift & 3));
            let prizes: Vec<_> = ranks
                .map(|ranks| (ranks, [(); NP].map(|_| draw() - 0.5)))
                .collect();
            let (p, rare) = (turn % NP, turn % 5 == 0);
            let mut out = [(); 2].map(|_| vec![0.0; hands[p].len()]);
            showdown(hands, p, reach, &prizes, rare, &mut out[0]);
            TABLE.with_borrow_mut(|t| {
                t.showdown_in(Plain, (hands, p), reach, &prizes, rare, &mut out[1]);
            });
            let [a, b] = out.map(|out| out.into_iter().map(f64::to_bits).collect::<Vec<_>>());
            assert!(a == b, "turn {turn}");
            TABLE.with_borrow(|t| {
                let (sums, active) = t.0[..END].split_at(ACTIVE);
                let weights = active.chunks(N).flat_map(|row| &row[..2]);
                assert!(sums.iter().chain(weights).all(|&x| x == 0.0), "turn {turn}");
            });
        }
    }
}
