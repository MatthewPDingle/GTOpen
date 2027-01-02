//! What every three classes win of a pot, counted over every deal and board:
//! the numbers in the table that ships.
//!
//! On one board, give every other hand a number against hero's: 2 for a weaker
//! hand, 1 for one as strong, 0 for a stronger one. Hero's part of the pot
//! against the hands A and B is then `x_A x_B / 4`, except that a pot split
//! three ways pays a third. In twelfths of the pot that is `3 x_A x_B`, and one
//! more where all three are as strong.
//!
//! So what hero wins against two classes is a sum of products over the pairs of
//! a hand of the one and a hand of the other. Over all pairs it is a product of
//! two sums. The pairs that cannot be dealt, because the two share a card, come
//! off card by card. Two hands of one class are left out here: a hand and
//! itself share both cards and would come off twice. The other seats' parts say
//! what is missing, because the three make up the whole pot.
use std::{array::from_fn, sync::Mutex};

use rayon::prelude::*;

use super::{
    table::{combos, triples},
    N,
};
use crate::{
    cards::{card_mask, make_card, rank, suit, Card},
    evaluator::evaluate7,
    preflop::equity::{class_combos, class_index, class_parts, distinct_boards},
};

/// Boards of five cards from 46: the runouts three known hands can meet.
pub(super) const RUNOUTS: u64 = 1_370_754;
/// The whole pot. A half and a third of it are whole numbers too.
pub(super) const POT: u64 = 12;
/// Places for the classes that hold one rank: by the other rank, suited ones first.
const PLACES: usize = 26;
/// `PLACES` in whole vectors.
const ROOM: usize = 32;
/// Hands as strong as each other are paired one by one up to this many.
const FEW: usize = 32;
/// Boards between two visits to `Won::all`, which is larger than a processor's near memory.
const BOARDS: usize = 16;

/// Where a class with rank `r` stands among all that hold the rank.
fn place_with(r: u8, (hi, lo, suited): (u8, u8, bool)) -> usize {
    let other = if r == hi { lo } else { hi };
    other as usize + if suited { 0 } else { 13 }
}

/// The place of the hand `c d` among the classes that hold c's rank.
fn place(c: Card, d: Card) -> usize {
    rank(d) as usize + if suit(c) == suit(d) { 0 } else { 13 }
}

struct Hand {
    strength: u32,
    cards: [Card; 2],
    class: usize,
}

impl Hand {
    fn mask(&self) -> u64 {
        card_mask(self.cards[0]) | card_mask(self.cards[1])
    }
}

/// The hands a board leaves, from the weakest to the strongest.
fn hands_on(board: &[Card; 5]) -> Vec<Hand> {
    let free: Vec<Card> = (0..52).filter(|c| !board.contains(c)).collect();
    let mut hands = Vec::with_capacity(1081);
    for (k, &c) in free.iter().enumerate() {
        for &d in &free[..k] {
            let [a, b, e, f, g] = *board;
            hands.push(Hand {
                strength: evaluate7(&[a, b, e, f, g, c, d]),
                cards: [c, d],
                class: class_index(rank(c), rank(d), suit(c) == suit(d)),
            });
        }
    }
    hands.sort_unstable_by_key(|hand| hand.strength);
    hands
}

/// A number for every hand, and its sums over the hands of a class and over
/// those that hold a card.
struct Numbers {
    hand: [[u32; 52]; 52],
    class: [u32; N],
    card: [[u32; ROOM]; 52],
}

impl Numbers {
    fn new() -> Self {
        Self {
            hand: [[0; 52]; 52],
            class: [0; N],
            card: [[0; ROOM]; 52],
        }
    }

    /// One more for each of the hands.
    fn add(&mut self, hands: &[Hand]) {
        for hand in hands {
            let [c, d] = hand.cards;
            self.class[hand.class] += 1;
            for (c, d) in [(c, d), (d, c)] {
                self.hand[c as usize][d as usize] += 1;
                self.card[c as usize][place(c, d)] += 1;
            }
        }
    }
}

/// Twelfths of the pot that every class wins against every two others.
struct Won {
    /// `[hero][a][b]`, a < b: over all pairs of hands without a card of hero's.
    all: Vec<u32>,
    /// `[hero][rank][place][place]`, the lower place first: over those that share a card of the rank.
    sharing: Vec<[u32; ROOM]>,
    /// The sums by class that are still to be multiplied into `all`, with their weights, by hero's class.
    rows: Vec<Vec<(u32, [u32; N])>>,
    /// The class at each place of a rank.
    class_at: [[usize; PLACES]; 13],
}

impl Won {
    fn new() -> Self {
        Self {
            all: vec![0; N * N * N],
            sharing: vec![[0; ROOM]; N * 13 * PLACES],
            rows: vec![Vec::new(); N],
            class_at: from_fn(|r| from_fn(|at| class_index(r as u8, at as u8 % 13, at < 13))),
        }
    }

    /// What hero wins against every two hands: `weight` times the product of their numbers.
    fn add(&mut self, hero: &Hand, numbers: &Numbers, weight: u32) {
        let mut row = numbers.class;
        for c in hero.cards {
            let held = &numbers.card[c as usize];
            for (&class, n) in self.class_at[rank(c) as usize].iter().zip(held) {
                row[class] = row[class].wrapping_sub(*n);
            }
        }
        // hero's own hand came off with both cards
        let [c, d] = hero.cards.map(usize::from);
        row[hero.class] = row[hero.class].wrapping_add(numbers.hand[c][d]);
        self.rows[hero.class].push((weight, row));

        let sharing = &mut self.sharing[hero.class * 13 * PLACES..][..13 * PLACES];
        for (r, sharing) in sharing.as_chunks_mut::<PLACES>().0.iter_mut().enumerate() {
            let held: [[u32; ROOM]; 4] = from_fn(|s| {
                let c = make_card(r as u8, s as u8);
                if hero.cards.contains(&c) {
                    return [0; ROOM];
                }
                let mut held = numbers.card[c as usize];
                for d in hero.cards {
                    held[place(c, d)] -= numbers.hand[c as usize][d as usize];
                }
                held
            });
            let [h0, h1, h2, h3] = held.each_ref().map(|held| held.as_chunks::<8>().0);
            for (at, sums) in sharing.iter_mut().enumerate() {
                let k = held.each_ref().map(|held| weight * held[at]);
                for (part, sums) in sums
                    .as_chunks_mut::<8>()
                    .0
                    .iter_mut()
                    .enumerate()
                    .skip(at / 8)
                {
                    let (h0, h1, h2, h3) = (&h0[part], &h1[part], &h2[part], &h3[part]);
                    for b in 0..8 {
                        sums[b] += k[0] * h0[b] + k[1] * h1[b] + k[2] * h2[b] + k[3] * h3[b];
                    }
                }
            }
        }
    }

    fn add_board(&mut self, board: &[Card; 5], namings: u32) {
        let hands = hands_on(board);
        let mut against = Numbers::new();
        for equal in hands.chunk_by(|a, b| a.strength == b.strength) {
            against.add(equal);
            for hero in equal {
                self.add(hero, &against, 3 * namings);
            }
            against.add(equal);
            // and one more where all three are as strong
            if equal.len() > FEW {
                let mut tied = Numbers::new();
                tied.add(equal);
                equal.iter().for_each(|hero| self.add(hero, &tied, namings));
                continue;
            }
            for hero in equal {
                let mine = &mut self.all[hero.class * N * N..][..N * N];
                for (k, x) in equal.iter().enumerate() {
                    for y in &equal[..k] {
                        let apart =
                            hero.mask() & (x.mask() | y.mask()) == 0 && x.mask() & y.mask() == 0;
                        if apart && x.class != y.class {
                            mine[x.class.min(y.class) * N + x.class.max(y.class)] += namings;
                        }
                    }
                }
            }
        }
    }

    /// The products of `rows`.
    fn settle(&mut self) {
        for (rows, all) in self
            .rows
            .iter_mut()
            .zip(self.all.as_chunks_mut::<{ N * N }>().0)
        {
            rows.resize(rows.len().next_multiple_of(4), (0, [0; N]));
            for (a, sums) in all.as_chunks_mut::<N>().0.iter_mut().enumerate() {
                for four in rows.as_chunks::<4>().0 {
                    let [r0, r1, r2, r3] = four.each_ref().map(|(_, row)| row);
                    let k = four.each_ref().map(|(weight, row)| weight * row[a]);
                    for b in a + 1..N {
                        sums[b] += k[0] * r0[b] + k[1] * r1[b] + k[2] * r2[b] + k[3] * r3[b];
                    }
                }
            }
            rows.clear();
        }
    }
}

/// How many ways three classes can be dealt without a common card.
pub(super) fn deals([x, y, z]: [usize; 3], hands: &[Vec<u64>]) -> u64 {
    // every hand of a class has as many, up to the names of the suits
    let first = hands[x][0];
    let apart = hands[y].iter().filter(|&&y| y & first == 0).map(|y| {
        let taken = first | y;
        hands[z].iter().filter(|&&z| z & taken == 0).count() as u64
    });
    class_combos(x) as u64 * apart.sum::<u64>()
}

/// What each seat of every three classes wins ([`triples`]), in twelfths of
/// the pot, over all their deals and all boards.
pub(super) fn won() -> Vec<[u64; 3]> {
    let boards = distinct_boards();
    let zeros = |len: usize| vec![0u64; len];
    let total = Mutex::new((zeros(N * N * N), zeros(N * 13 * PLACES * ROOM)));
    boards.par_chunks(64 * BOARDS).for_each(|boards| {
        let mut won = Won::new();
        for boards in boards.chunks(BOARDS) {
            for (board, namings) in boards {
                won.add_board(board, *namings);
            }
            won.settle();
        }
        let mut total = total.lock().unwrap();
        let sharing = won.sharing.as_flattened();
        total
            .0
            .iter_mut()
            .zip(&won.all)
            .for_each(|(sum, &w)| *sum += w as u64);
        total
            .1
            .iter_mut()
            .zip(sharing)
            .for_each(|(sum, &w)| *sum += w as u64);
    });
    let (all, sharing) = total.into_inner().unwrap();

    let parts: Vec<_> = (0..N).map(class_parts).collect();
    // twelfths of the pot over all deals and boards, for a < b
    let won = |hero: usize, a: usize, b: usize| {
        let (hi, lo, _) = parts[a];
        let shared: u64 = [hi, lo][..1 + (hi != lo) as usize]
            .iter()
            .filter(|&&r| r == parts[b].0 || r == parts[b].1)
            .map(|&r| {
                let (a, b) = (place_with(r, parts[a]), place_with(r, parts[b]));
                sharing[((hero * 13 + r as usize) * PLACES + a.min(b)) * ROOM + a.max(b)]
            })
            .sum();
        all[(hero * N + a) * N + b] - shared
    };
    let hands = combos();
    triples()
        .map(|[x, y, z]| {
            let whole = POT * RUNOUTS * deals([x, y, z], &hands);
            if whole == 0 {
                return [0; 3];
            } else if x == z {
                return [whole / 3; 3];
            } else if x == y {
                let x = won(x, x, z);
                return [x, x, whole - 2 * x];
            } else if y == z {
                let y = won(y, x, y);
                return [whole - 2 * y, y, y];
            }
            let parts = [won(x, y, z), won(y, x, z), won(z, x, y)];
            assert_eq!(parts.iter().sum::<u64>(), whole, "the pot of {x} {y} {z}");
            parts
        })
        .collect()
}
