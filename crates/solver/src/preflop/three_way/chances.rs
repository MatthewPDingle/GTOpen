//! How likely three seats' hands can be dealt from one deck: the closed form, by hero's class.
//!
//! Over all pairs of the opponents' hands without a card of hero's, less the pairs that share a
//! card, card by card. (The same hand twice shares two and comes off once too often.) Written out,
//! that is sums over one card of each opponent's hand, and over a card both have beside one card
//! each of hero's: products of 13 x 13 matrices by rank, for hero's cards of one suit and of two.
use std::array::from_fn;

use super::N;

const RANKS: usize = 13;
/// A number for every rank, in whole vectors.
const WIDE: usize = 16;
/// By the ranks of two cards.
type Ranks = [[f32; WIDE]; RANKS];
/// Below this the 32-bit sums say nothing any more: such hands are taken for impossible.
const NONE: f32 = 1e-6;

/// How likely a range has given cards.
pub(super) struct Cards {
    /// Any hand at all.
    any: f32,
    /// One given card.
    one: [f32; WIDE],
    /// Two given cards of one suit (0 for one rank: that is one card), and of two suits.
    suited: Ranks,
    offsuit: Ranks,
}

impl Cards {
    /// Of a range by class: suited hands under the diagonal, pairs on it.
    #[inline(always)]
    pub fn new(range: &[f32; N]) -> Self {
        let mut cards = Cards {
            any: 0.0,
            one: [0.0; WIDE],
            suited: [[0.0; WIDE]; RANKS],
            offsuit: [[0.0; WIDE]; RANKS],
        };
        for r in 0..RANKS {
            for q in 0..r {
                let (suited, offsuit) = (range[r * RANKS + q] / 4.0, range[q * RANKS + r] / 12.0);
                (cards.suited[r][q], cards.suited[q][r]) = (suited, suited);
                (cards.offsuit[r][q], cards.offsuit[q][r]) = (offsuit, offsuit);
            }
            cards.offsuit[r][r] = range[r * RANKS + r] / 6.0;
        }
        for (suited, offsuit) in cards.suited.iter().zip(&cards.offsuit) {
            for q in 0..WIDE {
                cards.one[q] += suited[q] + 3.0 * offsuit[q];
            }
        }
        // (every hand has two cards)
        cards.any = 2.0 * cards.one.iter().sum::<f32>();
        cards
    }
}

/// For every hero class, how likely the two opponents' hands can be dealt beside it and each other.
#[inline(always)]
pub(super) fn chances(a: &Cards, b: &Cards) -> [f32; N] {
    // the opponents have a card in common, with one of hero's beside it in either's hand: for
    // hero's of one suit, and of two; and with one of hero's in one of the two hands
    let (mut same, mut other): (Ranks, Ranks) = ([[0.0; WIDE]; RANKS], [[0.0; WIDE]; RANKS]);
    let mut beside = [0f32; WIDE];
    for card in 0..RANKS {
        let (suited, offsuit) = (&b.suited[card], &b.offsuit[card]);
        let three: [f32; WIDE] = from_fn(|q| 3.0 * offsuit[q]);
        let two: [f32; WIDE] = from_fn(|q| suited[q] + 2.0 * offsuit[q]);
        for r in 0..RANKS {
            let (x, y) = (a.suited[r][card], a.offsuit[r][card]);
            for q in 0..WIDE {
                same[r][q] += x * suited[q] + y * three[q];
            }
            for q in 0..WIDE {
                other[r][q] += x * offsuit[q] + y * two[q];
            }
        }
        let (x, y) = (a.one[card], b.one[card]);
        for q in 0..WIDE {
            let with = a.suited[card][q] + 3.0 * a.offsuit[card][q];
            beside[q] += x * (suited[q] + three[q]) + y * with;
        }
    }
    // the opponents have the same hand: with one given card
    let twice: [f32; WIDE] = from_fn(|q| if q < RANKS { same[q][q] } else { 0.0 });
    let shared: f32 = a.one.iter().zip(&b.one).map(|(a, b)| a * b).sum();
    let all = 2.0 * twice.iter().sum::<f32>() - 4.0 * shared;
    let of: [f32; WIDE] = from_fn(|q| beside[q] - 2.0 * twice[q]);

    let mut chances = [0.0; N];
    for (r, chances) in chances.as_chunks_mut::<RANKS>().0.iter_mut().enumerate() {
        // hero's cards the other way round
        let turned: [f32; WIDE] = from_fn(|q| match q {
            _ if q < r => same[q][r],
            _ if q < RANKS => other[q][r],
            _ => 0.0,
        });
        let row: [f32; WIDE] = from_fn(|q| {
            let suited = q < r;
            let hand = |of: &Cards| {
                if suited {
                    of.suited[r][q]
                } else {
                    of.offsuit[r][q]
                }
            };
            let (x, y) = (hand(a), hand(b));
            let both = turned[q] + if suited { same[r][q] } else { other[r][q] };
            // one of hero's cards, but not with the other
            let (a1, b1) = (a.one[r] - x, b.one[r] - y);
            let (a2, b2) = (a.one[q] - x, b.one[q] - y);
            let apart = (a.any - a.one[r] - a2) * (b.any - b.one[r] - b2);
            apart + all + of[r] + of[q] - both + a1 * b1 + a2 * b2 + x * y
        });
        for (chance, left) in chances.iter_mut().zip(row) {
            *chance = if left > NONE { left } else { 0.0 };
        }
    }
    chances
}
