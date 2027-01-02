//! Hands of hero's that the opponents' pairs leave hardly possible.
//!
//! The short form is a little off on every deal, on those that cannot happen too, and a hand's part
//! of a pot is divided by how likely its deals are. Where both opponents hold almost nothing but
//! one pair, a hand with a card of its rank is hardly possible, and that little becomes most of its
//! share: aces against two ranges of aces were off by more than half of the pot, and folded.
//!
//! So a pair that is much of the opponents' ranges ([`MUCH`]) is told apart from the rest of them.
//! For hero's hands with a card of its rank, the deals in which an opponent has it come from the
//! exact table, what they win and how likely they are, and only the others from the short form. For
//! all other hands the deal in which both opponents have it does.
use std::array::from_fn;

use super::{
    chances::{chances, Cards},
    mix,
    table::{pair, ExactTable, WHOLE},
    Short, LANES, N,
};

/// What the exact table says of these deals, made by `examples/build_three_way_table.rs`.
pub(super) const FILE: &[u8] = include_bytes!("blocked.bin");
const MAGIC: &[u8; 8] = b"GTO3WAYB";
pub(crate) const RANKS: usize = 13;
/// From here on a pair is told apart: its shares of the two opponents' ranges together.
pub(crate) const MUCH: f32 = 0.5;
/// Places for hero's hands with a card of a rank ([`hands`]), and as many in whole vectors.
pub(crate) const HANDS: usize = 2 * RANKS;
const WIDE: usize = 32;

pub(crate) struct Blocked {
    /// By the rank of the pair and the other opponent's class, for each of hero's hands with a card
    /// of that rank: what it wins of the deal, how likely the deal is, and what the short form says
    /// that it wins.
    with: Vec<[[f32; 3 * WIDE]; N]>,
    /// `[rank][class]`: how much more hero's other hands win than the short form says where both
    /// opponents have the pair.
    both: Vec<[f32; LANES]>,
}

/// The class of a pair.
pub(crate) const fn pair_of(rank: usize) -> usize {
    rank * (RANKS + 1)
}

/// Hero's hands with a card of a rank, its row of the 13 x 13 classes and then its column: the
/// place, the class, and the rank of the other card. (The pair's place in the column stays empty.)
pub(crate) fn hands(rank: usize) -> impl Iterator<Item = (usize, usize, usize)> {
    let places = (0..HANDS).filter(move |&place| place != RANKS + rank);
    places.map(move |place| match place < RANKS {
        true => (place, rank * RANKS + place, place),
        false => (place, (place - RANKS) * RANKS + rank, place - RANKS),
    })
}

/// These deals out of the exact table, as they are stored: [`MAGIC`], then for every rank what its
/// [`hands`] win by the other opponent's class, and what every class does where both have the pair.
pub fn cut(table: &ExactTable) -> Vec<u8> {
    let mut file = MAGIC.to_vec();
    for rank in 0..RANKS {
        let row = |other| &table.rows[pair(pair_of(rank), other)];
        for other in 0..N {
            file.extend(hands(rank).flat_map(|(_, class, _)| row(other)[class].to_le_bytes()));
        }
        file.extend(row(pair_of(rank)).iter().flat_map(|won| won.to_le_bytes()));
    }
    file
}

impl Blocked {
    /// From the file, for the short form that it puts right.
    pub fn new(bytes: &[u8], short: &Short) -> Option<Self> {
        const OF_A_RANK: usize = (HANDS - 1) * N + N;
        let (head, numbers) = bytes.split_at_checked(MAGIC.len())?;
        let (numbers, rest) = numbers.as_chunks::<2>();
        let part = |&x: &[u8; 2]| (u16::from_le_bytes(x) as f64 / WHOLE) as f32;
        let numbers: Vec<f32> = numbers.iter().map(part).collect();
        if head != MAGIC || !rest.is_empty() || numbers.len() != RANKS * OF_A_RANK {
            return None;
        }
        let only = |class| from_fn(|c| if c == class { 1.0 } else { 0.0 });
        let mut blocked = Self {
            with: vec![[[0.0; 3 * WIDE]; N]; RANKS],
            both: vec![[0.0; LANES]; RANKS],
        };
        for (rank, numbers) in numbers.as_chunks::<OF_A_RANK>().0.iter().enumerate() {
            let own = only(pair_of(rank));
            let (with, both) = numbers.split_at((HANDS - 1) * N);
            for (other, won) in with.as_chunks::<{ HANDS - 1 }>().0.iter().enumerate() {
                let likely = chances(&Cards::new(&own), &Cards::new(&only(other)));
                let said = short.won(&own, &only(other));
                let row = &mut blocked.with[rank][other];
                for ((place, class, _), won) in hands(rank).zip(won) {
                    row[place] = *won;
                    row[WIDE + place] = likely[class];
                    row[2 * WIDE + place] = said[class];
                }
            }
            let said = short.won(&own, &own);
            let row = &mut blocked.both[rank];
            for (class, won) in both.iter().enumerate() {
                row[class] = won - said[class];
            }
            hands(rank).for_each(|(_, class, _)| row[class] = 0.0);
        }
        Some(blocked)
    }

    /// How many [`Blocked::numbers`] there are.
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    pub(crate) const NUMBERS: usize = RANKS * N * (3 * HANDS + 1);

    /// As the kernel reads it: `[rank][other opponent's class][place]` the three numbers of
    /// [`Blocked::with`], and behind them `[rank][class]` [`Blocked::both`].
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    pub(crate) fn numbers(&self) -> Vec<f32> {
        let of = |row: &[f32; 3 * WIDE], place: usize| [0, 1, 2].map(|k| row[k * WIDE + place]);
        let rows = self.with.iter().flatten();
        let with = rows.flat_map(|row| (0..HANDS).flat_map(move |place| of(row, place)));
        let both = self.both.iter().flat_map(|row| &row[..N]);
        with.chain(both.copied()).collect()
    }

    /// Puts right what the short form says that hero's classes win of the deals with a pair that is
    /// much of the opponents' ranges, and how likely the classes are.
    #[inline(always)]
    pub fn put_right(
        &self,
        a: &[f32; N],
        b: &[f32; N],
        won: &mut [f32; LANES],
        chances: &mut [f32; N],
    ) {
        let much: [bool; RANKS] = from_fn(|rank| a[pair_of(rank)] + b[pair_of(rank)] >= MUCH);
        if much == [false; RANKS] {
            return;
        }
        // of each class: what it wins of those deals, how likely they are and what the short form
        // says that it wins; and what the opponents have beside them
        let mut deals = [[0f32; 3]; N];
        let mut others = [[1f32; 2]; N];
        for rank in (0..RANKS).filter(|&rank| much[rank]) {
            let own = pair_of(rank);
            let (x, y) = (a[own], b[own]);
            for (won, more) in won.iter_mut().zip(&self.both[rank]) {
                *won += x * y * more;
            }
            let mut often: [f32; N] = from_fn(|other| x * b[other] + y * a[other]);
            often[own] = x * y;
            let sums: [f32; 3 * WIDE] = mix(&self.with[rank], &often);
            for (place, class, card) in hands(rank) {
                // the deals with the pairs of both of its cards come with its row's
                let twice = match place >= RANKS && much[card] {
                    true => often[pair_of(card)],
                    false => 0.0,
                };
                let deal = &self.with[rank][pair_of(card)];
                for (k, sum) in deals[class].iter_mut().enumerate() {
                    let at = k * WIDE + place;
                    *sum += sums[at] - twice * deal[at];
                }
                others[class][0] -= x;
                others[class][1] -= y;
            }
        }
        for class in (0..N).filter(|class| much[class / RANKS] || much[class % RANKS]) {
            let [wins, likely, said] = deals[class];
            let [a, b] = others[class].map(|x| x.max(0.0));
            let rest = (chances[class] - likely).clamp(0.0, a * b);
            won[class] = wins + (won[class] - said).clamp(0.0, rest);
            chances[class] = likely + rest;
        }
    }
}
