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

use super::{
    game::{Hand, Hands, Mw4Spot},
    ordered,
    pairs::{Mass, CANCELLATION},
    payoff::{Pot, Prizes, WinnerValues},
    tree::{Kind, NP},
};
use crate::exit::Exit;
use std::cell::RefCell;

/// One probability per root hand in each seat, in `Mw4Spot::hands` order.
pub type Reach<'a> = [&'a [f64]; NP];

#[derive(Clone, Copy)]
struct Held {
    hand: Hand,
    weight: f64,
}

struct Scratch {
    mass: Mass,
    held: [Vec<Held>; NP],
}

thread_local! {
    static WORK: RefCell<Scratch> = RefCell::new(Scratch {
        mass: Mass::new(),
        held: Default::default(),
    });
}

/// Two or three ranges in strength order. Load non-contenders in full once.
/// The caller inserts the returned ties (at full weight by the next rank).
struct Sweep<'a, const N: usize> {
    mass: &'a mut Mass,
    rest: [&'a [Held]; N],
}

impl<'a, const N: usize> Sweep<'a, N> {
    fn new(mass: &'a mut Mass, held: &'a [Vec<Held>; NP], seats: [usize; N], live: u8) -> Self {
        mass.clear::<N>();
        let mut rest = seats.map(|i| held[i].as_slice());
        for (i, &seat) in seats.iter().enumerate() {
            if live & (1 << seat) == 0 {
                for x in rest[i] {
                    mass.add::<N>(i, x.hand.cards, x.weight);
                }
                rest[i] = &[];
            }
        }
        Self { mass, rest }
    }

    fn advance(&mut self, rank: u32, accept: [bool; N]) -> [&'a [Held]; N] {
        let mut tied = [&[][..]; N];
        for i in 0..N {
            let hs = self.rest[i];
            let mut j = 0;
            while j < hs.len() && hs[j].hand.rank < rank {
                self.mass.add::<N>(i, hs[j].hand.cards, hs[j].weight);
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

impl Scratch {
    // Each term contains exactly one weight per opponent. Lift an entire
    // range by a power of two if even one half-weight could be subnormal,
    // then undo the product of those factors only after pricing the pot.
    fn prepare(&mut self, hands: &Hands, p: usize, reach: Reach<'_>) -> Option<f64> {
        let mut undo = 1.;
        for i in 0..NP {
            if i == p {
                continue;
            }
            self.held[i].clear();
            let mut tiny = false;
            self.held[i].extend(hands[i].iter().filter_map(|&hand| {
                let weight = reach[i][hand.index as usize];
                if weight > 0. {
                    tiny |= weight < 2. * f64::MIN_POSITIVE;
                    Some(Held { hand, weight })
                } else {
                    None
                }
            }));
            if self.held[i].is_empty() {
                return None;
            }
            if tiny {
                // 2^60 brings even f64::from_bits(1) above MIN_POSITIVE.
                const LIFT: f64 = (1u64 << 60) as f64;
                for h in &mut self.held[i] {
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
        out: &mut [f64],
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
            let mut sweep = Sweep::new(&mut self.mass, &self.held, others, eligible);
            for (group, rank, scale) in groups {
                let tied = sweep.advance(rank, [true; 3]);
                let linear = tied.iter().filter(|v| !v.is_empty()).count() < 2;
                for step in 0..=2 {
                    if step != 0 {
                        for (i, list) in tied.iter().enumerate() {
                            for h in *list {
                                sweep.mass.add::<3>(i, h.hand.cards, 0.5 * h.weight);
                            }
                        }
                    }
                    if step != 1 && linear {
                        continue;
                    }
                    let w = if linear {
                        scale
                    } else if step == 1 {
                        scale * (4. / 6.)
                    } else {
                        scale / 6.
                    };
                    let mut cache = [-1.; crate::cards::NUM_CARDS];
                    for h in group {
                        out[h.index as usize] += w * sweep.mass.triples(h.cards, &mut cache);
                    }
                }
            }
            return;
        }
        // Prefer enumerating a short, rank-restricted range.
        let competes = |i| eligible & (1u8 << i) != 0;
        others.sort_unstable_by_key(|&i| self.held[i].len() * if competes(i) { 1 } else { 2 });
        let [q, r, s] = others;
        let outer = &self.held[q];
        let mut sweep = Sweep::new(&mut self.mass, &self.held, [r, s], eligible);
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
                            sweep.mass.add::<2>(i, h.hand.cards, (t - prev) * h.weight);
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
                for h in group {
                    let mut sum = 0.0;
                    for (j, o) in outer[..limit].iter().enumerate() {
                        if h.mask & o.hand.mask == 0 {
                            let mass = sweep.mass.pairs(h.cards, o.hand.cards);
                            sum += mass * o.weight * if j < weak { 1.0 } else { tie };
                        }
                    }
                    out[h.index as usize] += sum * (scale * weight);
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
    fn winners(&mut self, hero: &[Hand], p: usize, live: u8, wins: &WinnerValues, out: &mut [f64]) {
        let me = (live & (1 << p)) as usize;
        let mut price_group = |mass: &Mass, group: &[Held], row: [f64; 3]| {
            if !mass.has_pairs() {
                return;
            }
            let rank = group[0].hand.rank;
            for h in hero {
                let price = row[(h.rank.cmp(&rank) as i8 + 1) as usize];
                if price != 0.0 {
                    for x in group {
                        if x.hand.mask & h.mask == 0 {
                            out[h.index as usize] +=
                                price * x.weight * mass.pairs(h.cards, x.hand.cards);
                        }
                    }
                }
            }
        };
        let mut deferred = Vec::new();
        for [q, r, s] in pivots(p) {
            if live & (1 << q) == 0 {
                continue;
            }
            let mut sweep = Sweep::new(&mut self.mass, &self.held, [r, s], live);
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
                price_group(sweep.mass, group, pay[0]);
                let mut mask = 0;
                for (i, hs) in ties.into_iter().enumerate() {
                    if !hs.is_empty() {
                        for x in hs {
                            sweep.mass.add::<2>(i, x.hand.cards, x.weight);
                        }
                        mask |= 1 << i;
                        price_group(sweep.mass, group, pay[mask]);
                    }
                }
                if allowed == 3 {
                    deferred.push((group, pay[2]));
                }
            }
            if !deferred.is_empty() {
                let mut sweep = Sweep::new(&mut self.mass, &self.held, [r, s], live);
                for (group, row) in deferred.drain(..) {
                    let [_, tied] = sweep.advance(group[0].hand.rank, [false, true]);
                    for x in tied {
                        sweep.mass.add::<2>(1, x.hand.cards, x.weight);
                    }
                    price_group(sweep.mass, group, row);
                }
            }
        }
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

/// Check-down equity in the main pot, including every compatible runout.
pub(super) fn equity(
    spot: &Mw4Spot,
    board: usize,
    live: u8,
    p: usize,
    reach: Reach<'_>,
    exit: &Exit<'_>,
) -> Vec<f64> {
    let b = &spot.boards[board];
    let mut result = vec![0.0; spot.hands[p].len()];
    if live & (1 << p) == 0 {
        return result;
    }
    if b.next.is_empty() {
        chips(
            &b.hands,
            p,
            reach,
            0.0,
            &[Pot {
                amount: 1.0,
                eligible: live,
            }],
            &mut result,
        );
    } else {
        let (deals, denom) = spot.deals(board, true);
        for d in deals {
            if exit.now() {
                break;
            }
            let sub = equity(spot, d.board, live, p, reach, exit);
            for (x, y) in result.iter_mut().zip(sub) {
                *x += y;
            }
        }
        for x in &mut result {
            *x /= denom;
        }
    }
    result
}
