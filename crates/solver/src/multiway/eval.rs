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
    game::{MwRiverEval, MwSpot, Place},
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

impl<R> Scratch<R> {
    /// Collects the hands the opponents hold.
    fn hold(&mut self, eval: &MwRiverEval, opponents: [usize; 2], reach: [&[f32]; NP]) {
        for (k, o) in opponents.into_iter().enumerate() {
            self.count[k] = hold(&eval.places[o], reach[o], &mut self.held[k]);
        }
    }
}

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
    let shown = node.kind == super::tree::KIND_TERM_SHOWDOWN;
    // what the opponents' order changes, where prizes are played for
    let order = match &spot.icm {
        Some(icm) if shown => icm.order(node, p),
        _ => [0.0; 4],
    };
    let ordered = order != [0.0; 4];
    let folded = node.live & (1 << p) == 0;
    let only_all = (0..3).all(|x| (0..3).all(|y| (x == A && y == A) || coef[x][y] == 0.0));
    if !shown || (only_all && (folded || !ordered)) {
        let lose = coef[A][A];
        if ordered {
            let pays = [lose + order[0], lose + order[1], lose];
            all_in_order::<R>(spot.river.get(dealt), [p, q, r], reach, pays, out);
        } else {
            all_mass::<R>(spot, p, q, r, reach[q], reach[r], lose, out);
        }
        if let Some(mass) = mass {
            all_mass::<R>(spot, p, q, r, reach[q], reach[r], 1.0, mass);
        }
    } else {
        let eval = spot.river.get(dealt);
        showdown::<R>(eval, [p, q, r], reach, &coef, order, out, mass);
    }
}

/// The opponents' hands in the order of a walk from strong to weak (`down`) or
/// from weak to strong. Down the walk q's hands wait: r's that come later lose
/// to them. Up it r's wait, and q's that come later beat them.
struct InOrder<'a> {
    down: bool,
    wait: &'a [Held],
    come: &'a [Held],
}

impl<'a> InOrder<'a> {
    fn new(down: bool, held: &'a [Vec<Held>; 2], count: [usize; 2]) -> InOrder<'a> {
        let (wait, come) = if down { (0, 1) } else { (1, 0) };
        InOrder {
            down,
            wait: &held[wait][..count[wait]],
            come: &held[come][..count[come]],
        }
    }

    /// Whether the walk is at `a` before it is at `b`.
    fn earlier(&self, a: u16, b: u16) -> bool {
        if self.down {
            a > b
        } else {
            a < b
        }
    }

    /// Takes the next hands of one strength, if that is before `end`: those
    /// that wait and those that come.
    fn next(&mut self, end: Option<u16>) -> Option<(&'a [Held], &'a [Held])> {
        let down = self.down;
        let head = |list: &[Held]| if down { list.last() } else { list.first() }.map(|h| h.class);
        let first = match (head(self.wait), head(self.come)) {
            (Some(a), Some(b)) if self.earlier(b, a) => b,
            (Some(a), _) => a,
            (None, b) => b?,
        };
        if end.is_some_and(|end| !self.earlier(first, end)) {
            return None;
        }
        let take = |list: &mut &'a [Held]| {
            let same = |h: &&Held| h.class == first;
            if down {
                let n = list.iter().rev().take_while(same).count();
                let (rest, tied) = list.split_at(list.len() - n);
                *list = rest;
                tied
            } else {
                let (tied, rest) = list.split_at(list.iter().take_while(same).count());
                *list = rest;
                tied
            }
        };
        Some((take(&mut self.wait), take(&mut self.come)))
    }
}

/// `win` for each pair of opponents' hands where q's beats r's and `tie` where
/// they tie, of the pairs that both beat p's hand (`above`) or both lose to it.
fn side_in_order<R: Real>(
    mine: &[Place],
    above: bool,
    [win, tie]: [f64; 2],
    scratch: &mut Scratch<R>,
) {
    let Scratch {
        pairs,
        held,
        count,
        sums,
        ..
    } = scratch;
    let mut hands = InOrder::new(above, held, *count);
    let mut groups = mine.chunk_by(|a, b| a.class == b.class);
    pairs.clear();
    while let Some(group) = if above {
        groups.next_back()
    } else {
        groups.next()
    } {
        while let Some((wait, come)) = hands.next(Some(group[0].class)) {
            for h in wait {
                pairs.weigh(h.cards, 0.0, tie * h.weight as f64);
            }
            for h in come {
                pairs.pair_up(h.cards, h.weight);
            }
            for h in wait {
                let w = h.weight as f64;
                pairs.weigh(h.cards, tie * w, win * w);
            }
        }
        for h in group {
            sums[h.hand as usize] += pairs.paired(h.cards);
        }
    }
}

/// Values for a p who has folded where the others show down for prizes: `win`
/// for each pair of hands where q's beats r's, `tie` where they tie, `lose`
/// where r's beats q's.
fn all_in_order<R: Precision>(
    eval: &MwRiverEval,
    [p, q, r]: [usize; NP],
    reach: [&[f32]; NP],
    [win, tie, lose]: [f64; 3],
    out: &mut [f32],
) {
    out.fill(0.0);
    R::scratch(|scratch| {
        scratch.hold(eval, [q, r], reach);
        let Scratch {
            pairs, held, count, ..
        } = scratch;
        // only the hands that come cost work, so the fewer do
        let mut hands = InOrder::new(count[1] <= count[0], held, *count);
        let all = hands.wait;
        pairs.clear();
        for h in all {
            pairs.weigh(h.cards, 0.0, lose * h.weight as f64);
        }
        // A hand that waits may be the very cards p folded. Then its own pairs
        // do not count, and `paired` has to find nothing of them: `only` puts
        // back what it takes off twice.
        while let Some((wait, come)) = hands.next(None) {
            for h in wait {
                let w = h.weight as f64;
                pairs.only(h.cards, (lose - tie) * w * pairs.others(h.cards));
                pairs.weigh(h.cards, lose * w, tie * w);
            }
            for h in come {
                pairs.pair_up(h.cards, h.weight);
                pairs.load(1, h.cards, h.weight);
            }
            for h in wait {
                let w = h.weight as f64;
                pairs.only(h.cards, (tie - win) * w * pairs.others(h.cards));
                pairs.weigh(h.cards, tie * w, win * w);
            }
        }
        for h in all {
            pairs.only(h.cards, win * h.weight as f64 * pairs.others(h.cards));
        }
        for h in &eval.places[p] {
            out[h.hand as usize] = pairs.paired(h.cards) as f32;
        }
    });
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

/// `compatible_mass` of only the pairs `counts` keeps: how each opponent's
/// hand compares with p's on the board `eval` is for, the lower seat's first
/// (0 weaker, 1 tied, 2 stronger; see `payoff_table`).
pub fn standing_mass(
    eval: &MwRiverEval,
    p: usize,
    reach: [&[f32]; NP],
    counts: impl Fn(usize, usize) -> bool,
    out: &mut [f32],
) {
    let (q, r) = others(p);
    let pay = std::array::from_fn(|x| std::array::from_fn(|y| counts(x, y) as u8 as f64));
    let coef = basis_coeffs(&pay);
    showdown::<f64>(eval, [p, q, r], reach, &coef, [0.0; 4], out, None);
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

/// River showdown. `order` is what the opponents' order changes, as
/// `MwIcm::order` has it (0: nothing).
fn showdown<R: Precision>(
    eval: &MwRiverEval,
    [p, q, r]: [usize; NP],
    reach: [&[f32]; NP],
    coef: &[[f64; 3]; 3],
    order: [f64; 4],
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
        scratch.hold(eval, [q, r], reach);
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
        for (above, pays) in [(true, &order[..2]), (false, &order[2..])] {
            if pays != [0.0; 2] {
                side_in_order(&eval.places[p], above, [pays[0], pays[1]], scratch);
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
                let eval = spot.river.get(d);
                showdown::<f64>(eval, [p, q, r], reach, &coef, [0.0; 4], &mut buf, None);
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
