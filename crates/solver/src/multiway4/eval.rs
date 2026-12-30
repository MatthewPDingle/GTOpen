//! Exact counterfactual values in f64. The traverser's own reach is absent.
//!
//! For each pot and hero rank give each eligible opponent weight 1 below
//! hero, t on a tie, 0 above. Everyone else keeps their full reach. A deal
//! with k tying opponents then has weight t^k, whose integral on [0,1] is
//! precisely hero's share 1/(k+1). Simpson's rule integrates every cubic
//! exactly and inserts hands at exactly representable half/full weight.
//!
//! For broad ranges sweep three strengths together. Each update creates
//! new triples beside an inserted hand, each query removes only triples
//! incident on hero's cards. With H hands per range and C cards this costs
//! O(CH + C^2) time, O(C^2 + H) space per pot. For a short range, enumerating
//! it against hero with an O(1) pair query avoids two auxiliary tables.

#[cfg(target_arch = "x86_64")]
use super::pairs::four::Avx2;
use super::{
    game::{Hand, Hands, Mw4Spot},
    ordered,
    pairs::{
        four::{Four, Plain},
        Held, Known, Mass, Quad, Shared, CANCELLATION,
    },
    payoff::{Pot, Prizes, WinnerValues},
    tree::{Kind, NP},
};
use std::cell::RefCell;

/// One probability per root hand in each seat, in `Mw4Spot::hands` order.
pub type Reach<'a> = [&'a [f64]; NP];

/// The hands of one seat that get here. Behind them is room for the others.
#[derive(Default)]
struct Range {
    room: Vec<Held>,
    count: usize,
}

impl std::ops::Deref for Range {
    type Target = [Held];
    fn deref(&self) -> &[Held] {
        &self.room[..self.count]
    }
}

struct Scratch {
    mass: Mass,
    held: [Range; NP],
    shared: Box<Shared>,
    /// The one used last comes first.
    known: [Known; 2],
}

/// The masses kept for these ranges, or a place to keep them.
fn known<'a>(all: &'a mut [Known; 2], hero: &[Hand], ranges: [&[Held]; 2]) -> &'a mut Known {
    if !all[0].is_for(hero, ranges) {
        all.swap(0, 1);
        if !all[0].is_for(hero, ranges) {
            all[0].begin(hero, ranges);
        }
    }
    &mut all[0]
}

thread_local! {
    static WORK: RefCell<Scratch> = RefCell::new(Scratch::new());
}

/// Two or three ranges in strength order. Load non-contenders in full once.
/// The caller inserts the returned ties (at full weight by the next rank).
struct Sweep<'a, const N: usize, F> {
    four: F,
    mass: &'a mut Mass,
    rest: [&'a [Held]; N],
}

impl<'a, const N: usize, F: Four> Sweep<'a, N, F> {
    #[inline(always)]
    fn new(
        four: F,
        mass: &'a mut Mass,
        held: &'a [Range; NP],
        seats: [usize; N],
        live: u8,
    ) -> Self {
        let folded = |i: usize| live & (1 << i) == 0;
        mass.start::<N, F>(four, seats.map(|i| folded(i).then_some(&held[i][..])));
        let rest = seats.map(|i| if folded(i) { &[][..] } else { &held[i][..] });
        Self { four, mass, rest }
    }

    #[inline(always)]
    fn add(&mut self, i: usize, cards: [u8; 2], w: f64) {
        self.mass.add::<N, F>(self.four, i, cards, w);
    }

    #[inline(always)]
    fn advance(&mut self, rank: u32, accept: [bool; N]) -> [&'a [Held]; N] {
        let mut tied = [&[][..]; N];
        for i in 0..N {
            let hs = self.rest[i];
            let mut j = 0;
            while j < hs.len() && hs[j].hand.rank < rank {
                self.add(i, hs[j].hand.cards, hs[j].weight);
                j += 1;
            }
            let start = j;
            if accept[i] {
                while j < hs.len() && hs[j].hand.rank == rank {
                    j += 1;
                }
            }
            tied[i] = &hs[start..j];
            self.rest[i] = &hs[j..];
        }
        tied
    }
}

// A betting round often adds a second layer with exactly the same
// contenders. Reuse the blocker calculation, but multiply and add each
// payment in the original order, including all samples on a tie.
trait Receipts {
    fn pay(&mut self, i: usize, first: f64, split: bool, more: impl FnOnce(f64) -> f64);
    fn four<F: Four>(&mut self, four: F, hs: &[Hand], sum: F::V, scale: f64, weight: f64);
}

impl Receipts for [f64] {
    #[inline(always)]
    fn pay(&mut self, i: usize, first: f64, _: bool, _: impl FnOnce(f64) -> f64) {
        self[i] += first;
    }
    #[inline(always)]
    fn four<F: Four>(&mut self, four: F, hs: &[Hand], sum: F::V, scale: f64, weight: f64) {
        let mut each = [0.0; 4];
        four.store(sum * four.all(scale * weight), &mut each);
        for (h, sum) in hs.iter().zip(each) {
            self[h.index as usize] += sum;
        }
    }
}

struct TwoLayers<'a> {
    row: &'a mut [f64],
    second: f64,
    deferred: &'a mut Vec<(usize, f64)>,
}

impl Receipts for TwoLayers<'_> {
    #[inline(always)]
    fn pay(&mut self, i: usize, first: f64, split: bool, more: impl FnOnce(f64) -> f64) {
        self.row[i] += first;
        let next = more(self.second);
        if split {
            self.deferred.push((i, next));
        } else {
            self.row[i] += next;
        }
    }
    #[inline(always)]
    fn four<F: Four>(&mut self, four: F, hs: &[Hand], sum: F::V, scale: f64, weight: f64) {
        let mut each = [0.0; 4];
        four.store(sum, &mut each);
        for (h, v) in hs.iter().zip(each) {
            self.pay(h.index as usize, v * (scale * weight), weight != 1., |s| {
                v * (s * weight)
            });
        }
    }
}

impl Scratch {
    fn new() -> Self {
        Self {
            mass: Mass::new(),
            held: Default::default(),
            shared: Shared::new(),
            known: [Known::new(), Known::new()],
        }
    }

    // Each term contains exactly one weight per opponent. Lift an entire
    // range by a power of two if even one half-weight could be subnormal,
    // then undo the product of those factors only after pricing the pot.
    // Skip the traverser, or pass NP to gather all four ranges for a batch.
    fn prepare(&mut self, hands: &Hands, p: usize, reach: Reach<'_>) -> Option<f64> {
        let mut undo = 1.;
        for i in 0..NP {
            if i == p {
                continue;
            }
            let Range { room, count } = &mut self.held[i];
            if room.len() < hands[i].len() {
                let none = Held {
                    hand: hands[i][0],
                    weight: 0.,
                };
                room.resize(hands[i].len(), none);
            }
            // Which hands get here is hard to foresee: write each of them,
            // and move on from those that do.
            let mut n = 0;
            let mut tiny = false;
            for &hand in &hands[i] {
                let weight = reach[i][hand.index as usize];
                room[n] = Held { hand, weight };
                let some = weight > 0.;
                n += usize::from(some);
                tiny |= some & (weight < 2. * f64::MIN_POSITIVE);
            }
            *count = n;
            if n == 0 {
                return None;
            }
            if tiny {
                // 2^60 brings even f64::from_bits(1) above MIN_POSITIVE.
                const LIFT: f64 = (1u64 << 60) as f64;
                for h in &mut room[..*count] {
                    h.weight *= LIFT;
                }
                undo /= LIFT;
            }
        }
        Some(undo)
    }

    /// Add scale times an unnormalized share and base times compatible
    /// mass. Price the latter at an extra rank above every hand, using
    /// the same tables. This also works for mass alone before the river.
    fn share(
        &mut self,
        hero: &[Hand],
        p: usize,
        eligible: u8,
        scale: f64,
        base: f64,
        out: &mut (impl Receipts + ?Sized),
    ) {
        #[cfg(target_arch = "x86_64")]
        if let Some(four) = Avx2::here() {
            #[target_feature(enable = "avx2")]
            #[allow(clippy::too_many_arguments)]
            fn share(
                work: &mut Scratch,
                four: Avx2,
                hero: &[Hand],
                p: usize,
                eligible: u8,
                scale: f64,
                base: f64,
                out: &mut (impl Receipts + ?Sized),
            ) {
                work.share_in(four, hero, p, eligible, scale, base, out);
            }
            // SAFETY: the processor has AVX2, or there would be no `four`.
            return unsafe { share(self, four, hero, p, eligible, scale, base, out) };
        }
        self.share_in(Plain, hero, p, eligible, scale, base, out);
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn share_in<F: Four>(
        &mut self,
        four: F,
        hero: &[Hand],
        p: usize,
        eligible: u8,
        scale: f64,
        base: f64,
        out: &mut (impl Receipts + ?Sized),
    ) {
        if (scale == 0.0 && base == 0.0) || hero.is_empty() {
            return;
        }
        let ranked = if scale == 0.0 { &[][..] } else { hero };
        let groups = ranked
            .chunk_by(|a, b| a.rank == b.rank)
            .map(|hs| (hs, hs[0].rank, scale))
            .chain((base != 0.).then_some((hero, u32::MAX, base)));
        let mut others = opponents(p);
        // The crossover on the CPU benchmark is between 20 and 50
        // live combos. Either path computes the same blocker polynomial.
        if hero.len() >= 36 && others.iter().all(|&i| self.held[i].len() >= 36) {
            let mut sweep = Sweep::new(four, &mut self.mass, &self.held, others, eligible);
            for (group, rank, scale) in groups {
                let tied = sweep.advance(rank, [true; 3]);
                let linear = tied.iter().filter(|v| !v.is_empty()).count() < 2;
                for step in 0..=2 {
                    if step != 0 {
                        for (i, list) in tied.iter().enumerate() {
                            for h in *list {
                                sweep.add(i, h.hand.cards, 0.5 * h.weight);
                            }
                        }
                    }
                    if step != 1 && linear {
                        continue;
                    }
                    let weight = |scale: f64| {
                        if linear {
                            scale
                        } else if step == 1 {
                            scale * (4. / 6.)
                        } else {
                            scale / 6.
                        }
                    };
                    let w = weight(scale);
                    sweep.mass.triples(four, group, |h, triples| {
                        out.pay(h.index as usize, w * triples, !linear, |s| {
                            weight(s) * triples
                        });
                    });
                }
            }
            return;
        }
        // Prefer enumerating a short, rank-restricted range.
        let competes = |i| eligible & (1u8 << i) != 0;
        others.sort_unstable_by_key(|&i| self.held[i].len() * if competes(i) { 1 } else { 2 });
        let [q, r, s] = others;
        let outer = &self.held[q][..];
        if !competes(r) && !competes(s) && Known::fits(hero.len(), outer.len()) {
            // Only q's hands are weighed anew. Hero needs those that it beats
            // or ties, or all of them.
            let first = |o: &Hand| {
                if competes(q) && base == 0. {
                    hero.partition_point(|h| h.rank < o.rank)
                } else {
                    0
                }
            };
            let work = (&mut self.mass, &mut *self.shared);
            let folded = [&self.held[r][..], &self.held[s][..]];
            let known = known(&mut self.known, hero, folded);
            known.fill(four, work, hero, outer, first);
            let mut end = if competes(q) { 0 } else { outer.len() };
            let mut next = 0;
            for (group, rank, scale) in groups {
                // The last group can be all of hero's hands again.
                let start = if rank == u32::MAX { 0 } else { next };
                next = start + group.len();
                while end < outer.len() && outer[end].hand.rank < rank {
                    end += 1;
                }
                let weak = end;
                while end < outer.len() && outer[end].hand.rank == rank {
                    end += 1;
                }
                if end == 0 {
                    continue;
                }
                for (i, hs) in group.chunks(4).enumerate() {
                    let mut sum = four.all(0.0);
                    for (j, o) in outer[..end].iter().enumerate() {
                        let part = known.pairs(four, j, start + 4 * i) * four.all(o.weight);
                        sum = sum + if j < weak { part } else { part * four.all(0.5) };
                    }
                    out.four(four, hs, sum, scale, 1.);
                }
            }
            return;
        }
        let mut sweep = Sweep::new(four, &mut self.mass, &self.held, [r, s], eligible);
        let mut end = if competes(q) { 0 } else { outer.len() };
        for (group, rank, scale) in groups {
            let tied = sweep.advance(rank, [true; 2]);
            while end < outer.len() && outer[end].hand.rank < rank {
                end += 1;
            }
            let weak = end;
            while end < outer.len() && outer[end].hand.rank == rank {
                end += 1;
            }
            // (inner t, outer tie weight, quadrature weight). For linear
            // inner mass P, integral(t P) = P(0)/6 + P(1)/3. A zero-weight
            // last sample just finishes the inserts for the next rank.
            let samples: &[(f64, f64, f64)] =
                match (tied.iter().filter(|v| !v.is_empty()).count(), weak != end) {
                    (2, _) => &[(0., 0., 1. / 6.), (0.5, 0.5, 4. / 6.), (1., 1., 1. / 6.)],
                    (1, true) => &[(0., 1. / 3., 0.5), (1., 2. / 3., 0.5)],
                    _ => &[(0.5, 0.5, 1.), (1., 0., 0.)],
                };
            let mut prev = 0.0;
            for &(t, tie, weight) in samples {
                if t != prev {
                    for (i, hs) in tied.iter().enumerate() {
                        for h in *hs {
                            sweep.add(i, h.hand.cards, (t - prev) * h.weight);
                        }
                    }
                }
                prev = t;
                if weight == 0.0 {
                    break;
                }
                // An empty side is the only safe zero shortcut. Check it
                // once per sample before evaluating all the blocked pairs.
                if !sweep.mass.has_pairs() {
                    continue;
                }
                let limit = if tie == 0.0 { weak } else { end };
                if limit == 0 {
                    continue;
                }
                let (below, level) = outer[..limit].split_at(weak);
                let used = outer[..limit].iter().fold(0, |m, o| m | o.hand.mask);
                for hs in group.chunks(4) {
                    if let [h] = hs {
                        let mut sum = 0.0;
                        for (j, o) in outer[..limit].iter().enumerate() {
                            if h.mask & o.hand.mask == 0 {
                                let mass = sweep.mass.pairs(h.cards, o.hand.cards);
                                sum += mass * o.weight * if j < weak { 1.0 } else { tie };
                            }
                        }
                        out.pay(
                            h.index as usize,
                            sum * (scale * weight),
                            weight != 1.,
                            |s| sum * (s * weight),
                        );
                        continue;
                    }
                    let quad = Quad::new(hs);
                    let beside = sweep.mass.beside(four, &quad, used, &mut self.shared);
                    let mut sum = four.all(0.0);
                    for o in below {
                        sum = sum + beside.pairs(&o.hand) * four.all(o.weight);
                    }
                    for o in level {
                        sum = sum + beside.pairs(&o.hand) * four.all(o.weight) * four.all(tie);
                    }
                    out.four(four, hs, sum, scale, weight);
                }
            }
        }
    }
}

pub(super) fn opponents(p: usize) -> [usize; 3] {
    std::array::from_fn(|i| i + usize::from(i >= p))
}

pub(super) fn pivots(p: usize) -> [[usize; 3]; 3] {
    let [a, b, c] = opponents(p);
    [[a, b, c], [b, a, c], [c, a, b]]
}

impl Scratch {
    /// With a single set of contenders, partition deals by the strongest
    /// live opponent q (last seat wins this indexing tie). Other live
    /// opponents are strictly weaker or tied. Two monotone sweeps give
    /// up to four cumulative pair masses. Finite differences
    /// convert winner-set prices to coefficients of these masses.
    /// `out` has to be 0: the sums are made apart and then added to it.
    fn winners(&mut self, hero: &[Hand], p: usize, live: u8, wins: &WinnerValues, out: &mut [f64]) {
        #[cfg(target_arch = "x86_64")]
        if let Some(four) = Avx2::here() {
            #[target_feature(enable = "avx2")]
            fn winners(
                work: &mut Scratch,
                four: Avx2,
                hero: &[Hand],
                p: usize,
                live: u8,
                wins: &WinnerValues,
                out: &mut [f64],
            ) {
                work.winners_in(four, hero, p, live, wins, out);
            }
            // SAFETY: the processor has AVX2, or there would be no `four`.
            return unsafe { winners(self, four, hero, p, live, wins, out) };
        }
        self.winners_in(Plain, hero, p, live, wins, out);
    }

    #[inline(always)]
    fn winners_in<F: Four>(
        &mut self,
        four: F,
        hero: &[Hand],
        p: usize,
        live: u8,
        wins: &WinnerValues,
        out: &mut [f64],
    ) {
        let me = (live & (1 << p)) as usize;
        let mut sums = vec![[0.0; 4]; hero.len().div_ceil(4)];
        let mut send = |sums: &[[f64; 4]]| {
            for (h, sum) in hero.iter().zip(sums.as_flattened()) {
                out[h.index as usize] += sum;
            }
        };
        let alone = |[q, ..]: &[usize; 3]| live & !(1 << p) == 1 << q;
        if let Some([q, r, s]) = pivots(p).into_iter().find(alone) {
            // One opponent is left. Nothing but that range is new.
            let others = &self.held[q][..];
            let work = (&mut self.mass, &mut *self.shared);
            let folded = [&self.held[r][..], &self.held[s][..]];
            if Known::fits(hero.len(), others.len()) {
                let known = known(&mut self.known, hero, folded);
                known.fill(four, work, hero, others, |_| 0);
                let lose = wins[1 << q][p];
                let win = if me == 0 { lose } else { wins[me][p] };
                let row = [lose, wins[1 << q | me][p], win];
                let mut first = 0;
                for group in others.chunk_by(|a, b| a.hand.rank == b.hand.rank) {
                    let prices = prices(hero, group[0].hand.rank, row);
                    for (i, sum) in sums.iter_mut().enumerate() {
                        let price = four.load(&prices(i));
                        let mut all = four.load(sum);
                        for (j, x) in group.iter().enumerate() {
                            let mass = known.pairs(four, first + j, 4 * i);
                            all = all + price * four.all(x.weight) * mass;
                        }
                        four.store(all, sum);
                    }
                    first += group.len();
                }
                return send(&sums);
            }
        }
        let quads: Vec<Quad> = hero.chunks(4).map(Quad::new).collect();
        let mine = (hero, &quads[..]);
        let shared = &mut *self.shared;
        let mut deferred = Vec::new();
        for [q, r, s] in pivots(p) {
            if live & (1 << q) == 0 {
                continue;
            }
            let mut sweep = Sweep::new(four, &mut self.mass, &self.held, [r, s], live);
            for group in self.held[q].chunk_by(|a, b| a.hand.rank == b.hand.rank) {
                let rank = group[0].hand.rank;
                let ties = sweep.advance(rank, [r < q, s < q]);
                let allowed =
                    usize::from(!ties[0].is_empty()) + 2 * usize::from(!ties[1].is_empty());
                // pay[subset][hero loses, ties, wins]. If hero folded it
                // always gets the price for q and its co-winners.
                let mut pay = [[0.0; 3]; 4];
                for (m, row) in pay.iter_mut().enumerate() {
                    let mask = (1 << q) | ((m & 1) << r) | ((m >> 1) << s);
                    let lose = wins[mask][p];
                    *row = [
                        lose,
                        wins[mask | me][p],
                        if me == 0 { lose } else { wins[me][p] },
                    ];
                }
                for bit in [1, 2] {
                    if allowed & bit != 0 {
                        for m in 0..4 {
                            if m & bit == 0 {
                                for j in 0..3 {
                                    pay[m][j] -= pay[m | bit][j];
                                }
                            }
                        }
                    }
                }
                // Visit {} -> {r} -> {r,s}. Undoing r to visit {s}
                // would erase a small earlier weight: (1e-22 + 1) - 1.
                price_group_in(four, sweep.mass, mine, group, pay[0], shared, &mut sums);
                let mut mask = 0;
                for (i, hs) in ties.into_iter().enumerate() {
                    if !hs.is_empty() {
                        for x in hs {
                            sweep.add(i, x.hand.cards, x.weight);
                        }
                        mask |= 1 << i;
                        price_group_in(four, sweep.mass, mine, group, pay[mask], shared, &mut sums);
                    }
                }
                if allowed == 3 {
                    deferred.push((group, pay[2]));
                }
            }
            if !deferred.is_empty() {
                let mut sweep = Sweep::new(four, &mut self.mass, &self.held, [r, s], live);
                for (group, row) in deferred.drain(..) {
                    let [_, tied] = sweep.advance(group[0].hand.rank, [false, true]);
                    for x in tied {
                        sweep.add(1, x.hand.cards, x.weight);
                    }
                    price_group_in(four, sweep.mass, mine, group, row, shared, &mut sums);
                }
            }
        }
        send(&sums);
    }
}

/// What the i-th four of hero's hands are paid against one strength, for a
/// row of [hero loses, ties, wins].
#[inline(always)]
fn prices(hero: &[Hand], rank: u32, row: [f64; 3]) -> impl Fn(usize) -> [f64; 4] {
    let level = hero.partition_point(|h| h.rank < rank);
    let above = hero.partition_point(|h| h.rank <= rank);
    move |i| {
        std::array::from_fn(|j| {
            let h = 4 * i + j;
            row[usize::from(h >= level) + usize::from(h >= above)]
        })
    }
}

/// Add to the sums of hero's hands, given also as quads, what they are paid
/// against a group of one strength.
#[inline(always)]
fn price_group_in<F: Four>(
    four: F,
    mass: &Mass,
    (hero, quads): (&[Hand], &[Quad]),
    group: &[Held],
    row: [f64; 3],
    shared: &mut Shared,
    sums: &mut [[f64; 4]],
) {
    if !mass.has_pairs() {
        return;
    }
    let used = group.iter().fold(0, |m, x| m | x.hand.mask);
    let prices = prices(hero, group[0].hand.rank, row);
    for (i, (quad, sum)) in quads.iter().zip(sums).enumerate() {
        let price = prices(i);
        if price == [0.0; 4] {
            continue;
        }
        let beside = mass.beside(four, quad, used, shared);
        let price = four.load(&price);
        let mut all = four.load(sum);
        for x in group {
            all = all + price * four.all(x.weight) * beside.pairs(&x.hand);
        }
        four.store(all, sum);
    }
}

fn unscale(out: &mut [f64], undo: f64) {
    if undo != 1. {
        for v in out {
            *v *= undo;
        }
    }
}

// Hands are sorted by strength, so only the endpoints matter.
#[inline]
fn always_tied(hands: &Hands, p: usize, eligible: u8) -> bool {
    let Some(hero) = hands[p].first() else {
        return false;
    };
    hands.iter().enumerate().all(|(i, hs)| {
        eligible & (1 << i) == 0
            || (hs.first().is_some_and(|h| h.rank == hero.rank)
                && hs.last().is_some_and(|h| h.rank == hero.rank))
    })
}

fn chips(hands: &Hands, p: usize, reach: Reach<'_>, mut base: f64, pots: &[Pot], out: &mut [f64]) {
    out.fill(0.0);
    WORK.with_borrow_mut(|work| {
        let Some(mut undo) = work.prepare(hands, p, reach) else {
            return;
        };
        let peak = pots
            .iter()
            .filter(|pot| pot.eligible & (1 << p) != 0)
            .fold(base.abs(), |m, pot| m.max(pot.amount.abs()));
        // When lifted weights meet huge pots (e.g. 2^970), apply the exact
        // power-of-two undo factor to pot/base before multiplying so weights
        // and prices never overflow into Inf + (-Inf) = NaN.
        let pre = if undo < 1.0 && peak > 1e100 {
            std::mem::replace(&mut undo, 1.0)
        } else {
            1.0
        };
        base *= pre;
        for pot in pots {
            if pot.eligible & (1 << p) == 0 {
                continue;
            }
            // If all contenders always tie, net the split against the
            // investment before multiplying by any (possibly tiny) mass.
            let count = pot.eligible.count_ones();
            let amount = pot.amount * pre;
            if count == 1 || (base != 0. && always_tied(hands, p, pot.eligible)) {
                base += amount / f64::from(count);
            } else {
                work.share(
                    &hands[p],
                    p,
                    pot.eligible,
                    amount,
                    std::mem::take(&mut base),
                    out,
                );
            }
        }
        work.share(&hands[p], p, 0, 0., base, out);
        unscale(out, undo);
    });
}

pub(super) fn has_deal(hands: &Hands) -> bool {
    let unit = [1.0; crate::cards::NUM_COMBOS];
    let mut mass = vec![0.0; hands[0].len()];
    chips(hands, 0, [&unit; NP], 1.0, &[], &mut mass);
    mass.iter().any(|&v| v > 0.0)
}

fn validate(spot: &Mw4Spot, board: usize, p: usize, reach: Reach<'_>) -> Result<(), String> {
    if board >= spot.boards.len() || p >= NP {
        return Err("invalid board or seat".into());
    }
    for (i, weights) in reach.iter().enumerate() {
        if weights.len() != spot.hands[i].len() || weights.iter().any(|&w| !w.is_finite() || w < 0.)
        {
            return Err(format!("invalid reach length or weight for seat {i}"));
        }
    }
    Ok(())
}

/// Per hero combo, the weight of the mutually disjoint opponent triples.
/// Board 0 is the root, other ids come from Mw4Spot::board_id.
pub fn compatible_mass(
    spot: &Mw4Spot,
    board: usize,
    p: usize,
    reach: Reach<'_>,
) -> Result<Vec<f64>, String> {
    validate(spot, board, p, reach)?;
    Ok(compatible_mass_unchecked(spot, board, p, reach))
}

pub(super) fn compatible_mass_unchecked(
    spot: &Mw4Spot,
    board: usize,
    p: usize,
    reach: Reach<'_>,
) -> Vec<f64> {
    let mut out = vec![0.0; spot.hands[p].len()];
    chips(&spot.boards[board].hands, p, reach, 1.0, &[], &mut out);
    out
}

/// Net values, one for each of p's root hands. Hands blocked by the
/// public board get zero. The node must be a fold or showdown on this street.
pub fn terminal_cfv(
    spot: &Mw4Spot,
    node: usize,
    board: usize,
    p: usize,
    reach: Reach<'_>,
    out: &mut [f64],
) -> Result<(), String> {
    validate(spot, board, p, reach)?;
    let n = spot.tree.nodes.get(node).ok_or("invalid node")?;
    if !matches!(n.kind, Kind::Fold | Kind::Showdown)
        || n.street as usize + 3 != spot.board.len() + spot.boards[board].dealt.len()
        || out.len() != spot.hands[p].len()
    {
        return Err("expected terminal on this street and one output per root hand".into());
    }
    terminal_cfv_unchecked(spot, node, board, p, reach, out);
    Ok(())
}

pub(super) fn terminal_cfv_unchecked(
    spot: &Mw4Spot,
    node: usize,
    board: usize,
    p: usize,
    reach: Reach<'_>,
    out: &mut [f64],
) {
    let n = &spot.tree.nodes[node];
    let hands = &spot.boards[board].hands;
    if n.live & (1 << p) == 0 && spot.config.tree.icm.is_none() {
        return chips(hands, p, reach, -n.put[p], &[], out);
    }
    let table = spot.payoffs.tables[node]
        .as_ref()
        .expect("expected terminal");
    match &table.prizes {
        None => chips(hands, p, reach, table.base[p], &table.pots, out),
        Some(Prizes::Winners(wins)) if n.kind == Kind::Fold => {
            chips(hands, p, reach, wins[n.live as usize][p], &[], out);
        }
        Some(Prizes::Winners(wins)) => WORK.with_borrow_mut(|work| {
            out.fill(0.0);
            if let Some(undo) = work.prepare(hands, p, reach) {
                work.winners(&hands[p], p, n.live, wins, out);
                unscale(out, undo);
            }
        }),
        Some(Prizes::Ordered(prices)) => {
            // A small absolute error can become a large conditional EV
            // error when a hero hand blocks nearly all the reach.
            let valid = compatible_mass_unchecked(spot, board, p, reach);
            if valid.iter().all(|&x| x == 0.) {
                out.fill(0.);
                return;
            }
            let independent: f64 = opponents(p)
                .iter()
                .map(|&i| {
                    hands[i]
                        .iter()
                        .map(|h| reach[i][h.index as usize])
                        .sum::<f64>()
                })
                .product();
            let rare = valid
                .iter()
                .any(|&v| v > 0. && v < CANCELLATION * independent);
            ordered::showdown(hands, p, reach, prices, rare, out);
            for (v, mass) in out.iter_mut().zip(valid) {
                if mass == 0. {
                    *v = 0.;
                }
            }
        }
    }
}

/// Gross cash receipts including any uncalled chips. CFR charges each
/// investment at the decision making it, once for the entire subtree.
pub(super) fn gross(
    spot: &Mw4Spot,
    node: usize,
    board: usize,
    p: usize,
    reach: Reach<'_>,
    out: &mut [f64],
) {
    let n = &spot.tree.nodes[node];
    let table = spot.payoffs.tables[node].as_ref().unwrap();
    chips(
        &spot.boards[board].hands,
        p,
        reach,
        table.base[p] + n.put[p],
        &table.pots,
        out,
    );
}

/// Gross cash receipts at a terminal, or check-down shares of a unit
/// main pot at a river (no terminal). Each requested row starts at zero.
/// A single seat (Exploit) doesn't need to gather its own reach at all.
pub(super) fn pot_rows(
    spot: &Mw4Spot,
    board: usize,
    reach: Reach<'_>,
    seats: u8,
    terminal: Option<usize>,
    rows: &mut [Vec<f64>; NP],
) {
    let hands = &spot.boards[board].hands;
    let unit = [Pot {
        amount: 1.,
        eligible: seats,
    }];
    let (base, pots) = match terminal {
        Some(idx) => {
            let table = spot.payoffs.tables[idx].as_ref().unwrap();
            let put = spot.tree.nodes[idx].put;
            (
                std::array::from_fn(|p| table.base[p] + put[p]),
                &table.pots[..],
            )
        }
        None => ([0.; NP], &unit[..]),
    };
    let skip = if seats.is_power_of_two() {
        seats.trailing_zeros() as usize
    } else {
        NP
    };
    // Refunds and uncontested layers need the individual base in chips.
    // Empty and lifted ranges, too, need a separate check for each hero.
    let contested = base == [0.; NP]
        && pots
            .iter()
            .all(|pot| pot.eligible.count_ones() > 1 && pot.amount > 0.);
    let priced = contested
        && WORK.with_borrow_mut(|work| {
            if work.prepare(hands, skip, reach) != Some(1.) {
                return false;
            }
            let mut deferred = Vec::new();
            for (p, row) in rows.iter_mut().enumerate() {
                if row.is_empty() {
                    continue;
                }
                let row = &mut row[..spot.hands[p].len()];
                let mut left = pots;
                while let Some((pot, rest)) = left.split_first() {
                    left = rest;
                    if pot.eligible & (1 << p) == 0 {
                        continue;
                    }
                    if let Some((second, tail)) = rest
                        .split_first()
                        .filter(|(next, _)| next.eligible == pot.eligible)
                    {
                        let mut layers = TwoLayers {
                            row,
                            second: second.amount,
                            deferred: &mut deferred,
                        };
                        work.share(&hands[p], p, pot.eligible, pot.amount, 0., &mut layers);
                        for (i, v) in deferred.drain(..) {
                            row[i] += v;
                        }
                        left = tail;
                    } else {
                        work.share(&hands[p], p, pot.eligible, pot.amount, 0., row);
                    }
                }
            }
            true
        });
    if !priced {
        for (p, row) in rows.iter_mut().enumerate() {
            if !row.is_empty() {
                chips(
                    hands,
                    p,
                    reach,
                    base[p],
                    pots,
                    &mut row[..spot.hands[p].len()],
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multiway4::{Mw4SpotConfig, Mw4TreeConfig};

    /// From 0 to 1.
    fn draw(seed: &mut u64) -> f64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 11) as f64 / (1u64 << 53) as f64
    }

    /// A thread keeps what it has worked out for ranges that have not changed.
    /// Neither that nor AVX2 may change a bit of what comes next.
    #[test]
    fn what_came_before_and_avx2_change_no_bit() {
        let any = "22+,A2+,K2+,Q2+,J2+,T2+,92+,82+,72+,62+,52+,42+,32";
        let wide = "22+,A2s+,K9s+,Q9s+,J9s+,T9s,98s,87s,76s,A9o+,KTo+,QJo";
        let ranges = [any, wide, "TT+,AJs+,KQs,AKo,87s", "77-JJ,ATs+,KJs+,QJs,AQo"];
        let tree = Mw4TreeConfig::uniform(20.0, 12.0, &[], &[]);
        let spot = Mw4Spot::new(Mw4SpotConfig::new("Ks9d4c7h", ranges, tree)).unwrap();
        // On these rivers a seat has other hands, but may have as many.
        let rivers = &spot.boards[spot.boards.len() - 3..];
        let mut reach = spot.hands.each_ref().map(|hands| vec![0.0; hands.len()]);
        let mut used = [Scratch::new(), Scratch::new()];
        let seed = &mut 7;
        let (mut p, mut hands) = (0, &rivers[0].hands);
        for turn in 0..2000 {
            // The others keep the range they had.
            let changed = if turn < NP {
                turn
            } else {
                (8.0 * draw(seed)) as usize
            };
            let some = [0.02, 0.1, 0.3, 1.0][(4.0 * draw(seed)) as usize];
            for weight in reach.get_mut(changed).into_iter().flatten() {
                *weight = match draw(seed) / some {
                    x if x > 1.0 => 0.0,
                    x if x > 0.95 => 1e-30 * x,
                    x => x,
                };
            }
            if draw(seed) < 0.3 {
                p = (4.0 * draw(seed)) as usize;
                hands = &rivers[(3.0 * draw(seed)) as usize].hands;
            }
            let live = 1 + (15.0 * draw(seed)) as u8;
            let [scale, base] = [draw(seed), draw(seed)].map(|x| if x < 0.3 { 0.0 } else { x });
            let mut wins = [[0.0; NP]; 1 << NP];
            wins.as_flattened_mut().fill_with(|| draw(seed) - 0.5);
            let strongest = turn % 3 == 0 && live != 1 << p;
            let value = |work: &mut Scratch, plain: bool| {
                let mut out = vec![0.0; reach[p].len()];
                let hero = &hands[p];
                if work
                    .prepare(hands, p, reach.each_ref().map(|x| &x[..]))
                    .is_some()
                {
                    match (strongest, plain) {
                        (true, true) => work.winners_in(Plain, hero, p, live, &wins, &mut out),
                        (true, false) => work.winners(hero, p, live, &wins, &mut out),
                        (false, true) => {
                            work.share_in(Plain, hero, p, live, scale, base, &mut out[..])
                        }
                        (false, false) => work.share(hero, p, live, scale, base, &mut out[..]),
                    }
                }
                out.into_iter().map(f64::to_bits).collect::<Vec<_>>()
            };
            let want = value(&mut Scratch::new(), true);
            for (work, plain) in used.iter_mut().zip([true, false]) {
                let same = value(work, plain) == want;
                assert!(
                    same,
                    "turn {turn}: seat {p} of {live:04b}, without AVX2: {plain}"
                );
            }
        }
    }
}
