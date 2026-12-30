//! 7-card poker hand evaluator.
//!
//! `evaluate7` returns a `u32` where a higher value is a stronger hand.
//! Encoding: `category << 20 | r0 << 16 | r1 << 12 | r2 << 8 | r3 << 4 | r4`,
//! where r0..r4 are tiebreak ranks (most significant first), zero-padded.
//! Hands in the same category always use the same number of tiebreak slots,
//! so the zero padding never causes incorrect comparisons.

use crate::cards::Card;

pub const CAT_HIGH_CARD: u32 = 0;
pub const CAT_PAIR: u32 = 1;
pub const CAT_TWO_PAIR: u32 = 2;
pub const CAT_TRIPS: u32 = 3;
pub const CAT_STRAIGHT: u32 = 4;
pub const CAT_FLUSH: u32 = 5;
pub const CAT_FULL_HOUSE: u32 = 6;
pub const CAT_QUADS: u32 = 7;
pub const CAT_STRAIGHT_FLUSH: u32 = 8;

/// Bits of the category in a value, above the five ranks.
const CATEGORY: u32 = 20;

/// By 13-bit rank mask: the five highest ranks as they stand in a value
/// (highest first, 0 where there are fewer) and above them, where a value has
/// its category, the top rank of the best straight. The lowest straight is the
/// wheel (A-5) with rank 3, the five, so 0 is none.
static RANKS: [u32; 1 << 13] = {
    let mut table = [0; 1 << 13];
    let mut mask = 0;
    while mask < table.len() {
        table[mask] = straight_top(mask as u32) << CATEGORY | top_five(mask as u32);
        mask += 1;
    }
    table
};

const fn straight_top(ranks: u32) -> u32 {
    // Shift ranks up by one and put the ace at bit 0 so the wheel is contiguous.
    let m = ranks << 1 | ranks >> 12;
    let runs = m & m >> 1 & m >> 2 & m >> 3 & m >> 4;
    if runs == 0 {
        0
    } else {
        runs.ilog2() + 3
    }
}

const fn top_five(mut ranks: u32) -> u32 {
    let mut out = 0;
    let mut shift = 20;
    while ranks != 0 && shift > 0 {
        shift -= 4;
        out |= ranks.ilog2() << shift;
        ranks ^= 1 << ranks.ilog2();
    }
    out
}

/// By card: its rank in the 13 bits of its suit, and above those of all four
/// suits a one in the three bits that count the suit's cards. The sum over a
/// hand (seven cards at most) holds everything there is to know about it.
/// (64 places, so that a card masked with 63 needs no bounds check.)
static CARDS: [u64; 64] = {
    let mut table = [0; 64];
    let mut c = 0;
    while c < 52 {
        let (rank, suit) = (c >> 2, c & 3);
        table[c] = 1 << (13 * suit + rank) | 1 << (52 + 3 * suit);
        c += 1;
    }
    table
};

/// Evaluate the best 5-card hand from 7 cards. Higher return value = stronger.
/// Five or six cards (a hand on a flop or a turn, as the board lies) will do
/// too, and compare with each other in the same way. No card may come twice.
#[inline]
pub fn evaluate7(cards: &[Card]) -> u32 {
    debug_assert!((5..=7).contains(&cards.len()));
    #[cfg(debug_assertions)]
    {
        let mut seen = 0u64;
        for &c in cards {
            debug_assert!(c < 52, "card out of range: {c}");
            let bit = 1u64 << c;
            debug_assert!(seen & bit == 0, "duplicate card in evaluate7: {cards:?}");
            seen |= bit;
        }
    }
    const SUIT: u32 = (1 << 13) - 1;
    const TWO_SUITS: u32 = (1 << 26) - 1;
    let ranks = |mask: u32| RANKS[(mask & SUIT) as usize];
    let highest = |mask: u32| 31 - (mask | 1).leading_zeros();

    let hand: u64 = cards.iter().map(|&c| CARDS[(c & 63) as usize]).sum();

    // Five of a suit leave two cards at most, too few for quads or a full
    // house, so nothing but a straight in the suit beats the flush.
    let count = (hand >> 52) as u32;
    let five = count & (count << 1 | count << 2) & 0b100_100_100_100;
    if five != 0 {
        let of_suit = ranks((hand >> (13 * (five.trailing_zeros() / 3))) as u32);
        let straight = of_suit >> CATEGORY;
        return if straight != 0 {
            CAT_STRAIGHT_FLUSH << CATEGORY | straight << 16
        } else {
            CAT_FLUSH << CATEGORY | of_suit
        };
    }

    // The ranks there are, and those there are at least two, three and four of.
    let (low, high) = (hand as u32 & TWO_SUITS, (hand >> 26) as u32 & TWO_SUITS);
    let (either, both) = (low | high, low & high);
    let (either2, both2) = (either >> 13, both >> 13);
    let one = (either | either2) & SUIT;
    let two = (both | both2 | either & either2) & SUIT;
    let three = (both & either2 | both2 & either) & SUIT;
    let four = both & both2 & SUIT;

    // A straight takes five ranks. That too leaves no quads or full house.
    let straight = ranks(one) >> CATEGORY;
    if straight != 0 {
        return CAT_STRAIGHT << CATEGORY | straight << 16;
    }
    if three != 0 {
        if four != 0 {
            let q = highest(four);
            return CAT_QUADS << CATEGORY | q << 16 | highest(one ^ four) << 12;
        }
        // Full house: best trips + best remaining pair (which may be a second
        // trips).
        let t = highest(three);
        let pairs = two ^ 1 << t;
        if pairs != 0 {
            return CAT_FULL_HOUSE << CATEGORY | t << 16 | highest(pairs) << 12;
        }
        return CAT_TRIPS << CATEGORY | t << 16 | ranks(one ^ three) >> 12 << 8;
    }

    // Two pair, a pair or nothing, without asking which: every pair moves the
    // kickers down by one rank and takes the place of two of them.
    let first = highest(two);
    let others = two & !(1 << first);
    let second = highest(others);
    let pairs = (two != 0) as u32 + (others != 0) as u32;
    let kickers = one ^ (two & 1 << first) ^ (others & 1 << second);
    pairs << CATEGORY | first << 16 | second << 12 | ranks(kickers) >> (8 * pairs) << (4 * pairs)
}

/// Category of an evaluated value (for display / tests).
pub fn category(value: u32) -> u32 {
    value >> 20
}

pub fn category_name(value: u32) -> &'static str {
    match category(value) {
        CAT_HIGH_CARD => "High Card",
        CAT_PAIR => "Pair",
        CAT_TWO_PAIR => "Two Pair",
        CAT_TRIPS => "Trips",
        CAT_STRAIGHT => "Straight",
        CAT_FLUSH => "Flush",
        CAT_FULL_HOUSE => "Full House",
        CAT_QUADS => "Quads",
        CAT_STRAIGHT_FLUSH => "Straight Flush",
        _ => "?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::{card_from_str, parse_cards};

    fn ev(s: &str) -> u32 {
        let cards = parse_cards(s).unwrap();
        evaluate7(&cards)
    }

    // ---- Slow, independent reference evaluator (5-card, then best-of-21) ----

    fn ref_eval5(cards: &[Card]) -> (u32, Vec<u8>) {
        assert_eq!(cards.len(), 5);
        let mut ranks: Vec<u8> = cards.iter().map(|&c| c >> 2).collect();
        ranks.sort_unstable_by(|a, b| b.cmp(a));
        let suits: Vec<u8> = cards.iter().map(|&c| c & 3).collect();
        let is_flush = suits.iter().all(|&s| s == suits[0]);

        // counts per rank
        let mut counts = std::collections::BTreeMap::new();
        for &r in &ranks {
            *counts.entry(r).or_insert(0u8) += 1;
        }
        // groups sorted by (count desc, rank desc)
        let mut groups: Vec<(u8, u8)> = counts.iter().map(|(&r, &c)| (c, r)).collect();
        groups.sort_unstable_by(|a, b| b.cmp(a));

        // straight detection
        let unique: Vec<u8> = {
            let mut u: Vec<u8> = counts.keys().copied().collect();
            u.sort_unstable_by(|a, b| b.cmp(a));
            u
        };
        let straight_high = if unique.len() == 5 {
            if unique[0] - unique[4] == 4 {
                Some(unique[0])
            } else if unique == vec![12, 3, 2, 1, 0] {
                Some(3) // wheel
            } else {
                None
            }
        } else {
            None
        };

        if is_flush {
            if let Some(h) = straight_high {
                return (8, vec![h]);
            }
            return (5, ranks);
        }
        match groups[0].0 {
            4 => return (7, vec![groups[0].1, groups[1].1]),
            3 => {
                if groups[1].0 == 2 {
                    return (6, vec![groups[0].1, groups[1].1]);
                }
                return (3, vec![groups[0].1, groups[1].1, groups[2].1]);
            }
            2 => {
                if groups[1].0 == 2 {
                    return (2, vec![groups[0].1, groups[1].1, groups[2].1]);
                }
                return (1, vec![groups[0].1, groups[1].1, groups[2].1, groups[3].1]);
            }
            _ => {}
        }
        if let Some(h) = straight_high {
            return (4, vec![h]);
        }
        (0, ranks)
    }

    fn ref_eval7(cards: &[Card]) -> (u32, Vec<u8>) {
        assert_eq!(cards.len(), 7);
        let mut best: Option<(u32, Vec<u8>)> = None;
        for i in 0..7 {
            for j in (i + 1)..7 {
                let five: Vec<Card> = (0..7)
                    .filter(|&k| k != i && k != j)
                    .map(|k| cards[k])
                    .collect();
                let v = ref_eval5(&five);
                if best.is_none() || v > *best.as_ref().unwrap() {
                    best = Some(v);
                }
            }
        }
        best.unwrap()
    }

    struct XorShift(u64);
    impl XorShift {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
    }

    #[test]
    fn known_hands() {
        // Straight flush beats quads
        assert!(ev("AsKsQsJsTs2c2d") > ev("AcAdAhAs2c2d2h"));
        // Wheel straight flush
        assert_eq!(category(ev("As2s3s4s5s9c9d")), CAT_STRAIGHT_FLUSH);
        // Quads with kicker
        assert!(ev("AcAdAhAsKc2d3h") > ev("AcAdAhAsQc2d3h"));
        // Full house: trips+trips picks the better pair
        assert_eq!(category(ev("KcKdKh2c2d2h3s")), CAT_FULL_HOUSE);
        // KKK33 beats KKK22
        assert!(ev("KcKdKh3c3d2h2s") > ev("KcKdKh2c2d4h5s"));
        // Flush beats straight
        assert!(ev("2c4c6c8cTcAdKd") > ev("3c4d5h6s7c2d2h"));
        // Wheel is the lowest straight
        assert!(ev("6c5d4h3s2cKdQd") > ev("Ac5d4h3s2cKdQd"));
        // Two pair kicker
        assert!(
            ev("AcAdKcKd5h7s2c") > ev("AcAdKcKd4h7s2c") || {
                // both have 7 kicker (5h/4h irrelevant) -> equal
                ev("AcAdKcKd5h7s2c") == ev("AcAdKcKd4h7s2c")
            }
        );
        // Board plays: same value for both
        assert_eq!(ev("AsKsQsJsTs2c3d"), ev("AsKsQsJsTs4c5d"));
    }

    #[test]
    fn full_house_better_pair() {
        // With two trips, the better one forms the pair part: KKK33 vs KKK44.
        let a = ev("KcKdKh3c3d3h9s"); // KKK33 (333 used as pair)
        let b = ev("KcKdKh2c2d4h4s"); // KKK44
        assert!(b > a);
    }

    #[test]
    fn matches_reference_random() {
        let mut rng = XorShift(0x9E3779B97F4A7C15);
        for _ in 0..20000 {
            // Sample 14 distinct cards -> two 7-card hands
            let mut deck: Vec<Card> = (0..52).collect();
            for i in 0..14 {
                let j = i + (rng.next() as usize) % (52 - i);
                deck.swap(i, j);
            }
            let h1 = &deck[0..7];
            let h2 = &deck[7..14];
            let f1 = evaluate7(h1);
            let f2 = evaluate7(h2);
            let r1 = ref_eval7(h1);
            let r2 = ref_eval7(h2);
            assert_eq!(category(f1), r1.0, "category mismatch for {:?}", h1);
            assert_eq!(category(f2), r2.0, "category mismatch for {:?}", h2);
            assert_eq!(
                f1.cmp(&f2),
                r1.cmp(&r2),
                "ordering mismatch: {:?} vs {:?}",
                h1,
                h2
            );
        }
    }

    #[test]
    fn straight_top_works() {
        // exhaustive straight check against naive loop
        for mask in 0u16..(1 << 13) {
            let got = Some(straight_top(mask as u32) as u8).filter(|&top| top > 0);
            let mut expected: Option<u8> = None;
            // check straights ending at rank top (top >= 4; wheel is checked below)
            for top in (4..13u8).rev() {
                let need: u16 = (0..5).map(|i| 1 << (top - i)).sum();
                if mask & need == need {
                    expected = Some(top);
                    break;
                }
            }
            // wheel
            if expected.is_none() {
                let wheel: u16 = (1 << 12) | 0b1111;
                if mask & wheel == wheel {
                    expected = Some(3);
                }
            }
            assert_eq!(got, expected, "mask {mask:013b}");
        }
        let _ = card_from_str("As"); // silence unused import warning paths
    }

    #[test]
    fn top_five_works() {
        for mask in 0u32..(1 << 13) {
            let mut ranks = (0..13).rev().filter(|r| mask >> r & 1 == 1);
            let expected = (0..5).fold(0, |v, _| v << 4 | ranks.next().unwrap_or(0));
            assert_eq!(top_five(mask), expected, "mask {mask:013b}");
        }
    }
}
