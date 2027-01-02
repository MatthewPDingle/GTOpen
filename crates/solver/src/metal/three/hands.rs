//! What the leaf kernels for three players look up about hands, whatever the
//! line: who holds a card, which hands of the others go together, and how they
//! compare with the traverser's on a river. Hands that are in no range are in
//! no list, so they cost nothing.

use rayon::prelude::*;

use crate::{
    cards::combo_index,
    multiway::{
        game::{MwRiverEval, MwSpot, NO_HAND},
        tree::{others, NP},
    },
};

/// Room for the hands of one card: no card has more partners below a flop.
/// Lists are read four at a time.
pub(super) const PARTNERS: usize = 48;

/// Rows of reaches and values are a multiple of this long; what is added stays
/// 0. The row after the last hand is 0 too where a kernel keeps rows by hand:
/// that is the hand a list names when there is none.
pub(super) fn stride(hands: usize) -> usize {
    hands.next_multiple_of(4)
}

/// Hands or pairs of hands that are read together.
const TOGETHER: usize = 4;

/// The class of a hand the board blocks, and of no hand.
pub(super) const DEAD: u16 = u16::MAX;

fn fours(n: usize) -> u32 {
    n.div_ceil(TOGETHER) as u32
}

pub(super) struct HandTables {
    /// Cards that are not on the board the solve starts with.
    pub live: Vec<u8>,
    /// The number each of the 52 has among them.
    pub seat: [u8; 52],
    /// The two cards of a hand, `c | d << 8`.
    pub of: [Vec<u16>; NP],
    /// By card, the player's hands that hold it.
    pub rows: [Vec<u32>; NP],
    /// By traverser and card, the hands of both opponents that hold it: the
    /// numbers in their ranges and the other card (`hand | hand << 11 | card <<
    /// 22`).
    pub holders: [Vec<u32>; NP],
    /// How many fours of hands a card has in `rows` and in `holders`.
    pub row_fours: [Vec<u32>; NP],
    pub holder_fours: [Vec<u32>; NP],
    /// By traverser, for each hand (a, b) the opponents' hands (a, c) and
    /// (b, c), either way round (`hand | hand << 11`).
    pub crossed: [Vec<u32>; NP],
    /// Where a hand's pairs start and end, in fours.
    crossed_at: [Vec<u32>; NP],
}

/// The number that stands for no hand of a player's.
pub(super) fn none(spot: &MwSpot, k: usize) -> u32 {
    stride(spot.hands[k].len()) as u32
}

/// The number of the hand of these cards.
pub(super) fn number(spot: &MwSpot, k: usize, c: u8, d: u8) -> u32 {
    match spot.combo_hand[k][combo_index(c, d)] {
        NO_HAND => none(spot, k),
        h => h as u32,
    }
}

/// The first of each hand's mirror images, by player (`MwSpot::mirrors`).
pub(super) type Mirrors<'a> = Option<[&'a [u16]; NP]>;

/// What the kernels know of a hand of the traverser on every board:
///
/// - 0: its number, its two cards (`CARDS`) and how many fours of pairs
///   (`HandTables::crossed`) concern it
/// - 1: the numbers of the same two cards in the ranges of both opponents
/// - 2: where those pairs start
/// - 3: the hand it is valued as
///
/// A hand that mirrors another is valued as that one: added up in another
/// order it could end in another digit.
pub(super) type Mine = [u32; 4];

const CARDS: [u32; 2] = [11, 17];
const FOURS: u32 = 23;

/// The two cards of a hand, as the kernels number them.
pub(super) fn cards_of(mine: &Mine) -> [usize; 2] {
    CARDS.map(|at| (mine[0] >> at & 63) as usize)
}

/// How strong each hand of each player is on a river. The last is no hand.
pub(super) type Classes = [Vec<u16>; NP];

pub(super) fn classes(spot: &MwSpot, eval: &MwRiverEval) -> Classes {
    std::array::from_fn(|k| {
        let mut class = vec![DEAD; none(spot, k) as usize + 1];
        for h in &eval.places[k] {
            class[h.hand as usize] = h.class;
        }
        class
    })
}

impl HandTables {
    pub fn new(spot: &MwSpot) -> HandTables {
        let live: Vec<u8> = (0..52).filter(|&c| spot.board_mask >> c & 1 == 0).collect();
        let mut seat = [0u8; 52];
        for (i, &c) in live.iter().enumerate() {
            seat[c as usize] = i as u8;
        }
        let two = |h: &crate::game::HandInfo| {
            seat[h.c1 as usize] as u16 | (seat[h.c2 as usize] as u16) << 8
        };
        let of = std::array::from_fn(|k| {
            let mut of: Vec<u16> = spot.hands[k].iter().map(two).collect();
            of.resize(stride(of.len()), u16::MAX);
            of
        });
        let mut me = HandTables {
            live,
            seat,
            of,
            rows: Default::default(),
            holders: Default::default(),
            row_fours: Default::default(),
            holder_fours: Default::default(),
            crossed: Default::default(),
            crossed_at: Default::default(),
        };
        for p in 0..NP {
            let (q, r) = others(p);
            let nobody = none(spot, q) | none(spot, r) << 11;
            let lists: Vec<Vec<u32>> = (me.live.iter())
                .map(|&c| {
                    let partners = me.live.iter().filter(|&&d| d != c);
                    let hands = partners.map(|&d| number(spot, p, c, d));
                    hands.filter(|&h| h != none(spot, p)).collect()
                })
                .collect();
            me.row_fours[p] = lists.iter().map(|l| fours(l.len())).collect();
            me.rows[p] = in_rows(lists, none(spot, p));
            let lists: Vec<Vec<u32>> = (me.live.iter())
                .map(|&c| me.holding(spot, p, c, |_, _| 0))
                .map(|l| l.into_iter().map(|h| h.1).collect())
                .collect();
            me.holder_fours[p] = lists.iter().map(|l| fours(l.len())).collect();
            me.holders[p] = in_rows(lists, nobody);
            let pairs: Vec<Vec<u32>> = spot.hands[p]
                .par_iter()
                .map(|h| me.crossing(spot, p, [h.c1, h.c2]))
                .collect();
            me.crossed_at[p].push(0);
            for list in pairs {
                me.crossed[p].extend(list);
                me.crossed_at[p].push((me.crossed[p].len() / TOGETHER) as u32);
            }
        }
        me
    }

    pub fn cards(&self) -> usize {
        self.live.len()
    }

    /// The hands of both opponents that hold a card, the weakest first, as
    /// `holders` has them. `class` says how strong a player's hand is.
    fn holding(
        &self,
        spot: &MwSpot,
        p: usize,
        c: u8,
        class: impl Fn(usize, usize) -> u16,
    ) -> Vec<(u16, u32)> {
        let (q, r) = others(p);
        let mut row: Vec<(u16, u32)> = Vec::new();
        for &d in self.live.iter().filter(|&&d| d != c) {
            let [x, y] = [q, r].map(|k| number(spot, k, c, d));
            let class = if x != none(spot, q) {
                class(q, x as usize)
            } else if y != none(spot, r) {
                class(r, y as usize)
            } else {
                DEAD
            };
            if class != DEAD {
                let other = self.seat[d as usize] as u32;
                row.push((class, x | y << 11 | other << 22));
            }
        }
        row.sort_unstable();
        row
    }

    /// The hands of both opponents by card on a river, with their classes.
    pub fn holdings(&self, spot: &MwSpot, p: usize, class: &Classes) -> Vec<Vec<(u16, u32)>> {
        (self.live.iter())
            .map(|&c| self.holding(spot, p, c, |k, h| class[k][h]))
            .collect()
    }

    /// The pairs of the opponents' hands that share a card c and hold one card
    /// of `hand` each.
    fn crossing(&self, spot: &MwSpot, p: usize, hand: [u8; 2]) -> Vec<u32> {
        let (q, r) = others(p);
        let [a, b] = hand;
        let mut list = Vec::new();
        for &c in self.live.iter().filter(|c| !hand.contains(c)) {
            for (a, b) in [(a, b), (b, a)] {
                let (x, y) = (number(spot, q, a, c), number(spot, r, b, c));
                if x != none(spot, q) && y != none(spot, r) {
                    list.push(x | y << 11);
                }
            }
        }
        let nobody = none(spot, q) | none(spot, r) << 11;
        list.resize(list.len().next_multiple_of(TOGETHER), nobody);
        list
    }

    /// The traverser's hands, those with the most pairs first: lanes that work
    /// side by side should have as much to do.
    pub fn mine(&self, spot: &MwSpot, p: usize, first: &Mirrors) -> Vec<Mine> {
        let (q, r) = others(p);
        let mut all: Vec<Mine> = (0..spot.hands[p].len())
            .map(|h| {
                let of = first.map_or(h, |f| f[p][h] as usize);
                let info = &spot.hands[p][of];
                let [c, d] = [info.c1, info.c2].map(|c| self.seat[c as usize] as u32);
                let (at, end) = (self.crossed_at[p][of], self.crossed_at[p][of + 1]);
                let [x, y] = [q, r].map(|k| number(spot, k, info.c1, info.c2));
                [
                    h as u32 | c << CARDS[0] | d << CARDS[1] | (end - at) << FOURS,
                    x | y << 11,
                    at,
                    of as u32,
                ]
            })
            .collect();
        all.sort_by_key(|m| std::cmp::Reverse(m[0] >> FOURS));
        let more = all.len()..stride(all.len());
        all.extend(more.map(|h| [h as u32, 0, 0, u32::MAX]));
        all
    }

    /// How the pairs of a traverser's hands compare with them on a river: per
    /// four pairs, 4 bits a pair, 2 bits an opponent's hand (1 not stronger, 2
    /// weaker as well).
    pub fn relations(&self, p: usize, class: &Classes) -> Vec<u16> {
        let compare =
            |mine: u16, theirs: u16| (theirs <= mine) as u16 | ((theirs < mine) as u16) << 1;
        let bits = |[mine, x, y]: [u16; NP]| compare(mine, x) | compare(mine, y) << 2;
        self.of_pairs(p, class, bits)
            .map(|four| (0..TOGETHER).fold(0, |all, i| all | four[i] << (4 * i)))
            .collect()
    }

    /// Which hand of such a pair is ahead on a river, where `counts` says that
    /// the pair counts, given how strong the traverser's hand and both others
    /// are: per four pairs, 2 bits a pair (1 the first opponent's, 2 they tie).
    pub fn ahead(&self, p: usize, class: &Classes, counts: fn([u16; NP]) -> bool) -> Vec<u8> {
        let bits = |all: [u16; NP]| match all {
            _ if !counts(all) => 0,
            [_, x, y] => (x > y) as u8 | ((x == y) as u8) << 1,
        };
        self.of_pairs(p, class, bits)
            .map(|four| (0..TOGETHER).fold(0, |all, i| all | four[i] << (2 * i)))
            .collect()
    }

    /// `bits` of every four pairs, given how strong the traverser's hand and
    /// both opponents' are.
    fn of_pairs<'a, T>(
        &'a self,
        p: usize,
        class: &'a Classes,
        bits: impl Fn([u16; NP]) -> T + Copy + 'a,
    ) -> impl Iterator<Item = [T; TOGETHER]> + 'a {
        let (q, r) = others(p);
        let hands = self.crossed_at[p].windows(2).enumerate();
        hands.flat_map(move |(hand, at)| {
            let mine = class[p][hand];
            let pairs = &self.crossed[p][at[0] as usize * TOGETHER..at[1] as usize * TOGETHER];
            pairs.chunks(TOGETHER).map(move |four| {
                std::array::from_fn(|i| {
                    let (x, y) = (four[i] & 2047, four[i] >> 11 & 2047);
                    bits([mine, class[q][x as usize], class[r][y as usize]])
                })
            })
        })
    }
}

/// Lists in rows of `PARTNERS`, filled up with no hand.
pub(super) fn in_rows(lists: Vec<Vec<u32>>, none: u32) -> Vec<u32> {
    let mut out = Vec::with_capacity(lists.len() * PARTNERS);
    for (i, list) in lists.into_iter().enumerate() {
        out.extend(list);
        out.resize((i + 1) * PARTNERS, none);
    }
    out
}
