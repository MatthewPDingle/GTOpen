//! Card removal (blockers) for the 169-class preflop model.
//!
//! The plain model treats every seat's hand class as independent of the
//! traverser's, so every class gets the same chance that the others fold.
//! With `card_removal` on, each opponent's range is conditioned on the
//! traverser's two cards before it is used: an opponent class `j` keeps only
//! the combos that share no card with one fixed combo of hero class `h`, and
//! the 1,225 two-card holdings left in a 50-card deck replace the 1,326 of a
//! full deck. Reaches already carry the class prior (`class_prob`), so
//!
//! `P(hero h, opponent j) = class_prob(h) * class_prob(j) * W[h][j]`, with
//! `W[h][j] = (1326/1225) * compatible(h, j) / combos(j)`,
//!
//! is the exact joint deal probability, and `W` is symmetric. Heads-up the
//! correction is exact at the class level (the equity table already averages
//! each class pair over compatible deals). With two or more opponents each
//! one is conditioned on the hero's cards only.
//!
//! `folded_cards` adds what those seats' cards do to each other, folded seats
//! included: players who fold mostly hold low cards, so more high cards are
//! left for the seats still to act. With three seats we count compatible deals
//! for each hero class. Larger games use one factor per line ([`CardsOut`]).
//! This changes how likely each outcome is. The share of a pot, and the
//! board, still take no notice of folded cards.
//!
//! Games with tournament payouts use the same chances and the same share of
//! each pot: icm.rs turns that share into prize money and scales every
//! terminal by the class's own chance (`reach_chances`).
//!
//! `conditioned_mass` computes `sum_j reach[j] * W[h][j]` for every `h` in
//! O(169) via inclusion-exclusion over the hero's two cards: by suit
//! symmetry an opponent's mass on combos holding one specific card depends
//! only on that card's rank.

use std::cmp::Ordering;
use std::sync::OnceLock;

use super::{
    balanced_family,
    equity::{class_combos, class_parts, NUM_CLASSES},
    reach_mass, PreflopSolver, KIND_POT_SHARE,
};

/// 1326 two-card holdings in a full deck over the 1225 left after two cards
/// are dealt.
pub const DECK_SCALE: f64 = 1326.0 / 1225.0;

/// For every hero class `h`, the opponent's reach mass that is compatible
/// with one combo of `h`, rescaled to the 50-card deck: `sum_j reach[j] *
/// W[h][j]`. A full random range (`reach = class_prob`) gives exactly 1.
///
/// Classes lie in a 13 x 13 grid of ranks (equity.rs), and one card is in a
/// quarter of what its rank's row holds and a quarter of its column: in 1 of
/// 4 suited combos and in 3 of 12 offsuit ones. A pair is in both, and so in
/// the 3 of its 6 combos it should be.
pub fn conditioned_mass(reach: &[f32], out: &mut [f64; NUM_CLASSES]) {
    conditioned_mass_and_ranks(reach, out);
}

/// [`conditioned_mass`]; returns the whole mass, and for each rank the mass
/// of the combos that hold one given card of it.
fn conditioned_mass_and_ranks(reach: &[f32], out: &mut [f64; NUM_CLASSES]) -> (f64, [f64; 13]) {
    let rows = reach[..NUM_CLASSES].as_chunks::<13>().0;
    let mut total = 0f64;
    let mut per_card = [0f64; 13];
    for (rank, row) in rows.iter().enumerate() {
        let mut sum = 0f64;
        for (card, &r) in per_card.iter_mut().zip(row) {
            sum += r as f64;
            *card += 0.25 * r as f64;
        }
        per_card[rank] += 0.25 * sum;
        total += sum;
    }
    for (rank, (row, out)) in rows.iter().zip(out.as_chunks_mut::<13>().0).enumerate() {
        for column in 0..13 {
            // Combos touching either hero card: those with card 1, plus those
            // with card 2, less the one combo holding both (hero's own combo).
            let per_class = if rank == column {
                6.0
            } else if rank > column {
                4.0
            } else {
                12.0
            };
            let own = row[column] as f64 / per_class;
            let compatible = total - per_card[rank] - per_card[column] + own;
            out[column] = (DECK_SCALE * compatible).max(0.0);
        }
    }
    (total, per_card)
}

// Each pair of ranks has a 4 x 4 suit matrix with just two distinct
// entries, s on the diagonal and o elsewhere. Its values on the uniform
// suit vector and the three orthogonal directions are s+3o and s-o.
// Multiplication of two such blocks is two scalar products instead of
// separate cases for the two suits of the hero at each shared card.
const W: usize = 16;
type RankRows = [[f64; W]; 13];

#[derive(Default)]
struct JointRange {
    sum: RankRows,
    diff: RankRows,
    card: [f64; W],
    hand: RankRows,
    total: f64,
}

impl JointRange {
    #[inline]
    fn new(reach: &[f32]) -> Self {
        let rows = reach[..NUM_CLASSES].as_chunks::<13>().0;
        let mut d = Self::default();
        for i in 0..13 {
            for j in 0..=i {
                let (s, o) = if i == j {
                    (0., rows[i][i] as f64 * (1. / 6.))
                } else {
                    (rows[i][j] as f64 * 0.25, rows[j][i] as f64 * (1. / 12.))
                };
                d.hand[i][j] = s;
                d.hand[j][i] = o;
                d.sum[i][j] = s + 3. * o;
                d.sum[j][i] = s + 3. * o;
                d.diff[i][j] = s - o;
                d.diff[j][i] = s - o;
            }
        }
        for row in &d.sum {
            for (p, v) in d.card.iter_mut().zip(row) {
                *p += v;
            }
        }
        d.total = 2. * d.card.iter().sum::<f64>();
        d
    }
}

// For very concentrated ranges a subtraction can erase all the remaining
// mass. Recompute just that hand using nonnegative terms on physical cards.
#[cold]
#[inline(never)]
fn thin_joint(a: &JointRange, b: &JointRange, h: usize) -> f64 {
    let (x, y) = (h / 13, h % 13);
    let dead = (1u64 << (4 * x)) | (1u64 << (4 * y + usize::from(x <= y)));
    let hands = |d: &JointRange| {
        let mut v = Vec::new();
        for j in 0..52 {
            if dead & (1u64 << j) != 0 {
                continue;
            }
            for k in 0..j {
                let mask = (1u64 << j) | (1u64 << k);
                if dead & mask == 0 {
                    let p = if j % 4 == k % 4 {
                        d.hand[j / 4][k / 4]
                    } else {
                        d.hand[k / 4][j / 4]
                    };
                    if p > 0. {
                        v.push((mask, p));
                    }
                }
            }
        }
        v
    };
    let (a, b) = (hands(a), hands(b));
    let mut total = 0.;
    for (m, p) in a {
        let mut s = 0.;
        for &(n, q) in &b {
            if m & n == 0 {
                s += q;
            }
        }
        total += p * s;
    }
    total
}

fn joint_reach(a: &[f32], b: &[f32], chance: &mut [f64; NUM_CLASSES]) {
    let a = JointRange::new(a);
    let b = JointRange::new(b);
    let mut uniform = [[0.; W]; 13];
    let mut contrast = [[0.; W]; 13];
    let mut near = [0.; W];
    let mut common = 0.;
    for r in 0..13 {
        common += a.card[r] * b.card[r];
        for j in 0..W {
            near[j] += a.card[r] * b.sum[r][j] + b.card[r] * a.sum[r][j];
        }
    }
    for i in 0..13 {
        let mut sum = [0.; W];
        let mut diff = [0.; W];
        for r in 0..13 {
            let u = a.sum[r][i];
            let v = a.diff[r][i];
            for j in 0..W {
                sum[j] += u * b.sum[r][j];
                diff[j] += v * b.diff[r][j];
            }
        }
        uniform[i] = sum;
        contrast[i] = diff;
    }
    // Subtract shared cards and restore identical hands once. The diagonal
    // is the identical-hand mass at one given card of each rank.
    let mut all = -4. * common;
    for i in 0..13 {
        let twice = 0.5 * (uniform[i][i] + 3. * contrast[i][i]);
        all += twice;
        near[i] -= twice;
    }
    let scale = DECK_SCALE * 1326. / 1128.;
    let small = 1e-8 * a.total * b.total;
    for (i, row) in chance.as_chunks_mut::<13>().0.iter_mut().enumerate() {
        for j in 0..13 {
            let x = a.hand[i][j];
            let y = b.hand[i][j];
            let u = uniform[i][j] + uniform[j][i];
            let d = contrast[i][j] + contrast[j][i];
            let cross = 0.25 * (u + if i > j { 3. * d } else { -d });
            let prod =
                (a.total - a.card[i] - a.card[j] + x) * (b.total - b.card[i] - b.card[j] + y);
            let shared = all + near[i] + near[j] - cross
                + (a.card[i] - x) * (b.card[i] - y)
                + (a.card[j] - x) * (b.card[j] - y)
                + x * y;
            row[j] = prod + shared;
        }
        for (j, mass) in row.iter_mut().enumerate() {
            if *mass < small {
                *mass = thin_joint(&a, &b, i * 13 + j);
            }
            *mass *= scale;
        }
    }
}

/// At larger tables, the cards the hero's opponents hold, added up seat by seat
/// (`folded_cards`; the GPU does the same in `pf_removal_scale`).
#[derive(Default)]
struct CardsOut {
    seats: f64,
    /// For each rank, how likely one given card of it is in their hands.
    held: [f64; 13],
}

impl CardsOut {
    /// Adds a seat's range and returns how much likelier the seat is to hold
    /// it than if the seats before it held any two cards.
    ///
    /// One given card is still to be dealt with a chance of `1 - 1/26 - held`,
    /// the 1/26 for the hero's hand. If the `k` seats before held any two
    /// cards, that would be `(25 - k) / 26`. What a card gains or loses by it
    /// is added up over the two cards of a hand and averaged over the range.
    /// So a seat that may hold anything counts for 1, and the chances of all
    /// the actions of a seat still add up to that of getting to it.
    fn add(&mut self, mass: f64, per_card: &[f64; 13]) -> f64 {
        if mass.partial_cmp(&0.0) != Some(Ordering::Greater) {
            return 0.0;
        }
        let mut met = 0f64;
        for (held, m) in self.held.iter_mut().zip(per_card) {
            let holds = m / mass;
            met += *held * holds;
            *held += holds;
        }
        let before = self.seats;
        self.seats += 1.0;
        (1.0 + 2.0 * (before - 52.0 * met) / (25.0 - before)).max(0.0)
    }
}

/// For every class of seat `p`, the chance that all the other seats hold
/// their reaching hands once the class has its two cards: the product of
/// each seat's [`conditioned_mass`], and with `folded_cards` how well those
/// seats' hands go together. Returns the plain product of the reach masses,
/// the one number that takes its place without blockers.
fn reach_chances(
    p: usize,
    reaches: &[Vec<f32>],
    folded_cards: bool,
    chance: &mut [f64; NUM_CLASSES],
) -> f64 {
    if folded_cards && reaches.len() == 3 {
        let a = &reaches[(p + 1) % 3];
        let b = &reaches[(p + 2) % 3];
        let plain = reach_mass(a) as f64 * reach_mass(b) as f64;
        if plain == 0.0 {
            chance.fill(0.0);
            return 0.0;
        }
        joint_reach(a, b, chance);
        return plain;
    }
    chance.fill(1.0);
    let mut mass = [0f64; NUM_CLASSES];
    let mut plain = 1f64;
    let mut cards = CardsOut::default();
    let mut together = 1f64;
    for (_, reach) in reaches.iter().enumerate().filter(|&(q, _)| q != p) {
        let (whole, per_card) = conditioned_mass_and_ranks(reach, &mut mass);
        if folded_cards {
            together *= cards.add(whole, &per_card);
        }
        for (c, m) in chance.iter_mut().zip(&mass) {
            *c *= m;
        }
        plain *= reach_mass(reach) as f64;
    }
    if folded_cards {
        chance.iter_mut().for_each(|c| *c *= together);
    }
    plain
}

/// Number of class `j` combos sharing no card with one fixed combo of class
/// `h` (counted on real cards).
fn compatible_combos(h: usize, j: usize) -> f64 {
    let (hi, lo, suited) = class_parts(h);
    // A representative hero combo: suits 0 and (suited ? 0 : 1).
    let hero = [(hi, 0u8), (lo, if suited { 0 } else { 1 })];
    let (jhi, jlo, jsuited) = class_parts(j);
    let mut n = 0;
    for s1 in 0..4u8 {
        for s2 in 0..4u8 {
            let valid = if jhi == jlo {
                s1 < s2
            } else if jsuited {
                s1 == s2
            } else {
                s1 != s2
            };
            if !valid {
                continue;
            }
            let (a, b) = ((jhi, s1), (jlo, s2));
            if !hero.contains(&a) && !hero.contains(&b) {
                n += 1;
            }
        }
    }
    n as f64
}

/// Pairs of hands of class `h` and class `j` that share no card.
pub(crate) fn compatible_pairs(h: usize, j: usize) -> u64 {
    (class_combos(h) as f64 * compatible_combos(h, j)).round() as u64
}

/// The symmetric weight table `W[h * 169 + j]` (see the module docs).
pub fn weights() -> &'static [f32] {
    static W: OnceLock<Vec<f32>> = OnceLock::new();
    W.get_or_init(|| {
        let mut w = vec![0f32; NUM_CLASSES * NUM_CLASSES];
        for h in 0..NUM_CLASSES {
            for j in 0..NUM_CLASSES {
                w[h * NUM_CLASSES + j] =
                    (DECK_SCALE * compatible_combos(h, j) / class_combos(j) as f64) as f32;
            }
        }
        w
    })
}

/// [`weights`] by opponent class, `[j * 169 + h]`, as the heads-up pricing
/// reads it (pairwise.rs).
pub(crate) fn weights_by_opponent() -> &'static [f32] {
    static W: OnceLock<Vec<f32>> = OnceLock::new();
    W.get_or_init(|| super::pairwise::transposed(weights()))
}

impl PreflopSolver {
    /// [`reach_chances`] as this game counts them.
    pub(super) fn reach_chances(
        &self,
        p: usize,
        reaches: &[Vec<f32>],
        chance: &mut [f64; NUM_CLASSES],
    ) -> f64 {
        reach_chances(p, reaches, self.cfg.folded_cards, chance)
    }

    /// `chip_terminal_value` with card removal: each hero class's value
    /// times its own chance that the other seats hold their reaching hands.
    /// Heads-up showdowns also condition the opponent's range on the hero's
    /// cards (exact at the class level). Folds, a folded traverser, side pots
    /// and pots of three or more keep the plain per-class value given the
    /// opponents' ranges, reweighted per class.
    pub(super) fn removal_terminal_value(
        &self,
        node: usize,
        p: usize,
        reaches: &[Vec<f32>],
        out: &mut [f32],
    ) {
        let nd = &self.nodes[node];
        let mut prob = [1f64; NUM_CLASSES];
        let plain = self.reach_chances(p, reaches, &mut prob);
        if plain.partial_cmp(&0.0) != Some(Ordering::Greater) {
            out.iter_mut().for_each(|v| *v = 0.0);
            return;
        }
        let me = 1u32 << p;
        if nd.kind == KIND_POT_SHARE
            && nd.live & me != 0
            && nd.live.count_ones() == 2
            && nd.side_pots.is_empty()
        {
            let q = (0..self.n)
                .find(|&q| q != p && nd.live & (1 << q) != 0)
                .expect("a second live seat");
            self.removal_heads_up(node, p, &reaches[q], &prob, out);
            return;
        }
        self.plain_terminal_value(node, p, reaches, out);
        for h in 0..NUM_CLASSES {
            out[h] = (out[h] as f64 / plain * prob[h]) as f32;
        }
    }

    /// Heads-up showdown or flop leaf: the plain model's pricing with the
    /// opponent's range conditioned on each hero class's cards.
    fn removal_heads_up(
        &self,
        node: usize,
        p: usize,
        opp: &[f32],
        prob: &[f64; NUM_CLASSES],
        out: &mut [f32],
    ) {
        let nd = &self.nodes[node];
        let inv_p = nd.invested[p];
        let pot_eff = nd.pot - self.rake_of(nd.pot);
        if balanced_family(&self.cfg.realization) {
            let corr = self.leaf_correction(node, p);
            let r = nd.r[p];
            let blend = ((r - 1.0).abs() / 0.08).min(1.0) as f64;
            let tables = self.balanced_tables();
            let rel_t = &tables.rel_t[if r < 1.0 { 0 } else { 1 }];
            // every class's three sums over the opponent's classes at once (pairwise.rs)
            let (norms, raws, relatives) = super::pairwise::conditioned_shares(
                opp,
                weights_by_opponent(),
                &tables.raw_t,
                rel_t,
            );
            for h in 0..NUM_CLASSES {
                let (norm, raw, relative) = (norms[h], raws[h], relatives[h]);
                if norm.partial_cmp(&0.0) != Some(Ordering::Greater) {
                    out[h] = 0.0;
                    continue;
                }
                let share = (raw + blend * (relative - raw)) / norm;
                let learned = corr.map_or(0.0, |c| nd.pot * c[h] as f64);
                out[h] = (prob[h] * (pot_eff * share + learned - inv_p)) as f32;
            }
            return;
        }
        let mut min_left = f64::MAX;
        for i in (0..self.n).filter(|&i| nd.live & (1 << i) != 0) {
            min_left = min_left.min(self.cfg.left(i, nd.invested[i]));
        }
        let spr = (min_left / nd.pot).max(0.0);
        let rp = nd.r[p] as f64;
        let w = weights();
        for h in 0..NUM_CLASSES {
            let row = &w[h * NUM_CLASSES..][..NUM_CLASSES];
            let (mut norm, mut eq) = (0f64, 0f64);
            for j in 0..NUM_CLASSES {
                let d = opp[j] as f64 * row[j] as f64;
                norm += d;
                eq += d * self.eq.eq(h, j) as f64;
            }
            if norm.partial_cmp(&0.0) != Some(Ordering::Greater) {
                out[h] = 0.0;
                continue;
            }
            let eqp = eq / norm;
            // Calibrated R (legacy) as in plain_terminal_value: gross pot.
            let share = match (self.fit.as_ref(), spr > 1e-9) {
                (Some(fit), true) => nd.pot * eqp * fit.class_r(h, rp),
                _ => (pot_eff * eqp * rp).min(pot_eff),
            };
            out[h] = (prob[h] * (share - inv_p)) as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preflop::equity::{class_index, class_prob};

    /// Every two-card combo as (class, card, card), cards as rank*4+suit.
    fn all_combos() -> Vec<(usize, u8, u8)> {
        let mut v = Vec::new();
        for a in 0..52u8 {
            for b in (a + 1)..52 {
                let (ra, sa, rb, sb) = (a / 4, a % 4, b / 4, b % 4);
                v.push((class_index(ra, rb, sa == sb && ra != rb), a, b));
            }
        }
        v
    }

    #[test]
    fn conditioned_mass_matches_a_count_over_real_cards() {
        let combos = all_combos();
        assert_eq!(combos.len(), 1326);
        let reach: Vec<f32> = (0..NUM_CLASSES)
            .map(|j| class_prob(j) * (((j * 37 + 5) % 11) as f32 / 10.0))
            .collect();
        let mut fast = [0f64; NUM_CLASSES];
        conditioned_mass(&reach, &mut fast);
        let w = weights();
        for h in 0..NUM_CLASSES {
            // Brute force over every hero combo of class h (all must agree).
            for &(_, c1, c2) in combos.iter().filter(|c| c.0 == h) {
                let mut m = 0f64;
                for &(j, a, b) in &combos {
                    if a != c1 && a != c2 && b != c1 && b != c2 {
                        m += reach[j] as f64 / class_combos(j) as f64;
                    }
                }
                let brute = DECK_SCALE * m;
                assert!(
                    (brute - fast[h]).abs() < 1e-9,
                    "h={h}: {brute} vs {}",
                    fast[h]
                );
            }
            let table: f64 = (0..NUM_CLASSES)
                .map(|j| reach[j] as f64 * w[h * NUM_CLASSES + j] as f64)
                .sum();
            assert!(
                (table - fast[h]).abs() < 1e-6,
                "h={h}: table {table} vs {}",
                fast[h]
            );
        }
    }

    /// The hands of a class prior that `keep` lets through.
    fn range(keep: impl Fn(usize) -> bool) -> Vec<f32> {
        (0..NUM_CLASSES)
            .map(|j| if keep(j) { class_prob(j) } else { 0.0 })
            .collect()
    }

    /// Roughly how good a hand is before the flop: the best hands first.
    fn strength(class: usize) -> f64 {
        let (hi, lo, suited) = class_parts(class);
        let (hi, lo) = (hi as f64, lo as f64);
        if hi == lo {
            return 12.0 + 2.0 * hi;
        }
        1.5 * hi + lo + if suited { 2.0 } else { 0.0 }
    }

    /// Three seats: every deal of the other two around the hero's hand. One
    /// folded all but its best hands, one raised with its good ones.
    #[test]
    fn folded_cards_come_close_to_a_count_over_real_cards() {
        let combos = all_combos();
        let reaches = [
            range(|j| strength(j) < 17.0),
            range(|j| strength(j) > 13.0),
            range(|_| true),
        ];
        let share = |q: usize, j: usize| (reaches[q][j] > 0.0) as u64 as f64;
        let (mut today, mut counted) = ([0f64; NUM_CLASSES], [0f64; NUM_CLASSES]);
        reach_chances(2, &reaches, false, &mut today);
        reach_chances(2, &reaches, true, &mut counted);
        for h in (0..NUM_CLASSES).step_by(12) {
            let &(_, c1, c2) = combos.iter().find(|c| c.0 == h).unwrap();
            let free: Vec<_> = combos
                .iter()
                .filter(|&&(_, a, b)| a != c1 && a != c2 && b != c1 && b != c2)
                .collect();
            let mut real = 0f64;
            for &&(i, a, b) in free.iter().filter(|x| share(0, x.0) > 0.0) {
                for &&(j, c, d) in &free {
                    if a != c && a != d && b != c && b != d {
                        real += share(0, i) * share(1, j);
                    }
                }
            }
            real /= (1225 * 1128) as f64;
            let (off, was_off) = (counted[h] / real - 1.0, today[h] / real - 1.0);
            assert!(was_off < -0.01, "h={h}: today {} real {real}", today[h]);
            assert!(
                off.abs() < 0.15 * was_off.abs(),
                "h={h}: {off:.4}, today {was_off:.4}"
            );
        }
    }

    /// Eight seats, dealt from one deck: six fold their weaker hands, the
    /// small blind raises its better half and the big blind looks on.
    #[test]
    fn folded_cards_come_close_to_dealt_hands() {
        let class: Vec<usize> = {
            let mut of = vec![0; 52 * 52];
            for (j, a, b) in all_combos() {
                of[a as usize * 52 + b as usize] = j;
                of[b as usize * 52 + a as usize] = j;
            }
            of
        };
        let folds: Vec<f64> = (0..6).map(|q| 21.0 - q as f64).collect();
        let raises = |j: usize| strength(j) > 10.0;
        let mut reaches: Vec<Vec<f32>> = folds
            .iter()
            .map(|&top| range(|j| strength(j) < top))
            .collect();
        reaches.extend([range(raises), range(|_| true)]);
        let seen = |folded_cards: bool| {
            let mut arrive = reaches.clone();
            arrive[6] = range(|_| true);
            let chance = |reaches: &[Vec<f32>]| {
                let mut chance = [0f64; NUM_CLASSES];
                reach_chances(7, reaches, folded_cards, &mut chance);
                (0..NUM_CLASSES)
                    .map(|h| class_prob(h) as f64 * chance[h])
                    .sum::<f64>()
            };
            chance(&reaches) / chance(&arrive)
        };
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut deck: Vec<usize> = (0..52).collect();
        let (mut arrived, mut raised) = (0u32, 0u32);
        for _ in 0..1_500_000 {
            for i in 0..14 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let k = i + (((x >> 32) * (52 - i as u64)) >> 32) as usize;
                deck.swap(i, k);
            }
            let hand = |q: usize| class[deck[2 * q] * 52 + deck[2 * q + 1]];
            if (0..6).all(|q| strength(hand(q)) < folds[q]) {
                arrived += 1;
                raised += raises(hand(6)) as u32;
            }
        }
        let real = raised as f64 / arrived as f64;
        let (today, counted) = (seen(false), seen(true));
        eprintln!("raises: dealt {real:.4}, today {today:.4}, with folded cards {counted:.4}");
        assert!(real - today > 0.01, "{real} {today}");
        assert!((counted - real).abs() < 0.3 * (real - today), "{counted}");
    }

    #[test]
    fn three_seat_reaches_match_physical_deals_and_add_across_actions() {
        let combos = all_combos();
        let a = range(|j| matches!(j, 168 | 165 | 151 | 77));
        let mut b = range(|j| matches!(j, 168 | 167 | 155 | 80));
        b[154] = class_prob(154) * 1e-4;
        let split = range(|j| j == 168);
        let rest: Vec<_> = b.iter().zip(&split).map(|(x, y)| x - y).collect();
        let mut full = [0.0; NUM_CLASSES];
        let mut one = full;
        let mut other = full;
        joint_reach(&a, &b, &mut full);
        joint_reach(&a, &split, &mut one);
        joint_reach(&a, &rest, &mut other);
        for (h, &actual) in full.iter().enumerate() {
            let &(_, x, y) = combos.iter().find(|c| c.0 == h).unwrap();
            let mut expected = 0.0;
            for &(j, c, d) in &combos {
                if a[j] == 0.0 || [x, y].contains(&c) || [x, y].contains(&d) {
                    continue;
                }
                for &(k, e, f) in &combos {
                    if b[k] == 0.0 || [x, y, c, d].contains(&e) || [x, y, c, d].contains(&f) {
                        continue;
                    }
                    expected +=
                        a[j] as f64 / class_combos(j) as f64 * b[k] as f64 / class_combos(k) as f64;
                }
            }
            expected *= DECK_SCALE * 1326.0 / 1128.0;
            assert!((actual - expected).abs() < 1e-14, "class {h}");
            assert!((actual - one[h] - other[h]).abs() < 1e-14);
        }
    }

    #[test]
    fn two_pocket_pairs_exhaust_a_rank_only_for_heroes_holding_it() {
        let any = range(|_| true);
        for r in 0..13 {
            let pair = range(|j| j == 14 * r);
            let half: Vec<_> = pair.iter().map(|x| x * 0.5).collect();
            let mut chance = [0.0; NUM_CLASSES];
            reach_chances(1, &[half, any.clone(), pair], true, &mut chance);
            for (h, &mass) in chance.iter().enumerate() {
                if h / 13 == r || h % 13 == r {
                    assert_eq!(mass, 0.0);
                } else {
                    // Six ordered deals, one action taken half the time.
                    assert!((mass - 3.0 / (1225.0 * 1128.0)).abs() < 1e-12);
                }
            }
        }
    }

    #[test]
    fn three_seats_keep_legal_deals_with_a_rare_second_pair() {
        let a = range(|h| h == 168);
        let mut b = a.clone();
        b[154] = class_prob(154) * 1e-18;
        // Holding AA leaves just one of six AA combos and all six KK.
        let expected = a[168] as f64 / 6. * b[154] as f64 * DECK_SCALE * 1326. / 1128.;
        let mut joint = [0.; NUM_CLASSES];
        for (x, y) in [(&a, &b), (&b, &a)] {
            joint_reach(x, y, &mut joint);
            assert!((joint[168] / expected - 1.).abs() < 1e-12);
        }
    }

    #[test]
    fn folded_cards_leave_the_chances_adding_up() {
        let any = range(|_| true);
        // nobody has done anything yet: every hand meets any two cards
        let mut chance = [0f64; NUM_CLASSES];
        reach_chances(4, &vec![any.clone(); 9], true, &mut chance);
        assert!(chance.iter().all(|c| (c - 1.0).abs() < 1e-5), "{chance:?}");
        // whatever the last seat does, together it is what it was before
        let (good, bad) = (
            range(|j| strength(j) > 14.0),
            range(|j| strength(j) <= 14.0),
        );
        let mut chance_of = |third: &[f32]| {
            let reaches = [&bad, &good, third, &any].map(|r| r.to_vec());
            reach_chances(3, &reaches, true, &mut chance);
            chance
        };
        let (before, one, other) = (chance_of(&any), chance_of(&good), chance_of(&bad));
        for h in 0..NUM_CLASSES {
            // (the hero's own cards and the rest are counted apart, so not to the bit)
            assert!(
                (one[h] + other[h] - before[h]).abs() < 4e-3 * before[h],
                "h={h}"
            );
        }
        // two seats that need the same aces, and no hand at all
        let aces = range(|j| class_parts(j).1 == 12);
        assert_eq!(chance_of(&[0.0; NUM_CLASSES]), [0.0; NUM_CLASSES]);
        reach_chances(
            3,
            &[aces.clone(), aces.clone(), aces, any.clone()],
            true,
            &mut chance,
        );
        assert_eq!(chance, [0.0; NUM_CLASSES], "three pairs of aces");
    }

    #[test]
    fn a_full_range_is_unchanged_and_weights_are_symmetric() {
        let reach: Vec<f32> = (0..NUM_CLASSES).map(class_prob).collect();
        let mut m = [0f64; NUM_CLASSES];
        conditioned_mass(&reach, &mut m);
        assert!(m.iter().all(|x| (x - 1.0).abs() < 1e-6), "{m:?}");
        let w = weights();
        for h in 0..NUM_CLASSES {
            for j in 0..NUM_CLASSES {
                let (a, b) = (w[h * NUM_CLASSES + j], w[j * NUM_CLASSES + h]);
                assert!((a - b).abs() < 1e-6, "W[{h}][{j}] {a} vs {b}");
            }
        }
        // Holding As5s leaves AA 3 of its 6 combos and AK 12 of its 16.
        let (aa, ako, aks) = (
            class_index(12, 12, false),
            class_index(12, 11, false),
            class_index(12, 11, true),
        );
        let a5s = class_index(12, 3, true);
        let ratio = |j: usize| w[a5s * NUM_CLASSES + j] as f64 / DECK_SCALE;
        assert!((ratio(aa) - 0.5).abs() < 1e-6);
        assert!(((ratio(ako) * 12.0 + ratio(aks) * 4.0) - 12.0).abs() < 1e-5);
    }
}
