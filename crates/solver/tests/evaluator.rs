//! Exhaustive verification of `evaluate7` across all 5-, 6-, and 7-card hands
//! (156,742,040 distinct hands) against a plain poker-rules reference.

use std::iter::once;

use rayon::prelude::*;
use solver::evaluator::evaluate7;

/// The value of a hand from the rules: count its ranks and suits and look for
/// each kind of hand, the best first.
fn by_the_rules(cards: &[u8]) -> u32 {
    let mut suits = [0u32; 4];
    let mut count = [0; 13];
    for &c in cards {
        suits[(c & 3) as usize] |= 1 << (c >> 2);
        count[(c >> 2) as usize] += 1;
    }
    fn value(category: u32, ranks: impl Iterator<Item = u32>) -> u32 {
        let ranks = ranks.chain(std::iter::repeat(0)).take(5);
        ranks.fold(category, |v, r| v << 4 | r)
    }
    // the best straight in a suit or in all: the ace is also below the two
    let straight = |ranks: u32| {
        let run = |&top: &u32| (0..5).all(|k| ranks >> ((top + 13 - k) % 13) & 1 == 1);
        (3..13).rev().find(run)
    };
    let of = |ranks: u32| (0..13).rev().filter(move |r| ranks >> r & 1 == 1);
    let times = |n: u32| (0..13).rev().filter(move |&r| count[r as usize] >= n);
    let without = |a, b| times(1).filter(move |&r| r != a && r != b);

    let flush = suits.into_iter().find(|s| s.count_ones() >= 5);
    if let Some(top) = flush.and_then(straight) {
        return value(8, once(top));
    }
    if let Some(quads) = times(4).next() {
        return value(7, once(quads).chain(without(quads, quads).take(1)));
    }
    let trips = times(3).next();
    let mut pairs = times(2).filter(|&r| Some(r) != trips);
    let (pair, second) = (pairs.next(), pairs.next());
    match (trips, pair, second) {
        (Some(trips), Some(pair), _) => return value(6, [trips, pair].into_iter()),
        _ if flush.is_some() => return value(5, of(flush.unwrap())),
        _ => {}
    }
    if let Some(top) = straight(suits.iter().fold(0, |all, s| all | s)) {
        return value(4, once(top));
    }
    match (trips, pair, second) {
        (Some(t), ..) => value(3, once(t).chain(without(t, t).take(2))),
        (_, Some(p), Some(q)) => value(2, [p, q].into_iter().chain(without(p, q).take(1))),
        (_, Some(p), None) => value(1, once(p).chain(without(p, p).take(3))),
        _ => value(0, times(1)),
    }
}

/// Ranks every distinct hand of `n` cards both ways and returns how many there are.
fn every_hand(n: usize) -> u64 {
    fn deal(hand: &mut [u8], at: usize) -> u64 {
        let mut hands = 0;
        for c in hand[at - 1] + 1..52 {
            hand[at] = c;
            hands += if at + 1 < hand.len() {
                deal(hand, at + 1)
            } else {
                assert_eq!(evaluate7(hand), by_the_rules(hand), "{hand:?}");
                1
            };
        }
        hands
    }
    let two: Vec<[u8; 2]> = (0..52)
        .flat_map(|a| (a + 1..52).map(move |b| [a, b]))
        .collect();
    let from = |two: &[u8; 2]| {
        let mut hand = [0; 7];
        hand[..2].copy_from_slice(two);
        deal(&mut hand[..n], 2)
    };
    two.par_iter().with_max_len(1).map(from).sum()
}

#[test]
fn every_hand_of_five_cards() {
    assert_eq!(every_hand(5), 2_598_960);
}

#[test]
#[cfg_attr(debug_assertions, ignore = "takes minutes without --release")]
fn every_hand_of_six_and_seven_cards() {
    assert_eq!(every_hand(6), 20_358_520);
    assert_eq!(every_hand(7), 133_784_560);
}
