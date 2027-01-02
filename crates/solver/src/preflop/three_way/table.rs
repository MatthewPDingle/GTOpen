//! What three hands dealt from one deck win of a pot, for every three classes.
//!
//! For hero class h against opponent classes a and b, the table holds the
//! hero's expected pot share (ties split) over every card-compatible triple
//! of combos and every board, times the fraction of combo triples that are
//! compatible at all. Against independent opponent class distributions dA,
//! dB the hero's share is then
//!
//!   sum_ab dA[a] dB[b] w[h,a,b] e[h,a,b] / sum_ab dA[a] dB[b] w[h,a,b],
//!
//! so card removal between all three hands is exact at the class level.
//!
//! It is counted over every deal and board ([`super::count`]), which takes
//! minutes, and lies in the repository. A solve does not read it: the short
//! form it prices with is made from it ([`super::squeeze`]).
use std::array::from_fn;

use super::{
    chances::{chances, Cards},
    count, N,
};
use crate::preflop::equity::class_index;

/// The table, relative to the GTOpen folder.
pub const EXACT_PATH: &str = "cache/preflop_eq169x3_exact.bin";
const MAGIC: &[u8; 8] = b"GTO3WAY2";
/// A whole pot in the table's numbers.
pub(super) const WHOLE: f64 = 65535.0;

pub struct ExactTable {
    /// By the opponents' classes, a <= b ([`pair`]): each hero class's share
    /// of the pot times the compatible fraction, in 65535ths.
    pub(super) rows: Vec<[u16; N]>,
}

/// The row of two opponents' classes.
pub(super) fn pair(a: usize, b: usize) -> usize {
    let (a, b) = (a.min(b), a.max(b));
    a * (2 * N + 1 - a) / 2 + b - a
}

/// Every hand of each class, as its two cards' bits.
pub(super) fn combos() -> Vec<Vec<u64>> {
    let mut out = vec![Vec::new(); N];
    for a in 0..52u8 {
        for b in a + 1..52u8 {
            out[class_index(a / 4, b / 4, a % 4 == b % 4)].push((1u64 << a) | (1u64 << b));
        }
    }
    out
}

/// Every class multiset x <= y <= z, in the order the file holds them.
pub(super) fn triples() -> impl Iterator<Item = [usize; 3]> {
    (0..N).flat_map(|x| (x..N).flat_map(move |y| (y..N).map(move |z| [x, y, z])))
}

impl ExactTable {
    /// Every deal of every three classes on every board.
    pub fn counted() -> Self {
        let combos = combos();
        Self::from_parts(triples().zip(count::won()).map(|(t, won)| {
            let boards = count::POT * count::RUNOUTS;
            let whole = t.iter().map(|&c| combos[c].len() as u64).product::<u64>() * boards;
            won.map(|won| won as f64 / whole as f64)
        }))
    }

    /// From what each seat of every class triple wins, times the compatible fraction.
    pub(super) fn from_parts(parts: impl IntoIterator<Item = [f64; 3]>) -> Self {
        let parts = parts.into_iter();
        Self::from_whole(parts.map(|part| part.map(|x| (x * WHOLE).round() as u16)))
    }

    fn from_whole(parts: impl Iterator<Item = [u16; 3]>) -> Self {
        let mut rows = vec![[0; N]; N * (N + 1) / 2];
        for ([x, y, z], part) in triples().zip(parts) {
            rows[pair(y, z)][x] = part[0];
            rows[pair(x, z)][y] = part[1];
            rows[pair(x, y)][z] = part[2];
        }
        Self { rows }
    }

    pub fn from_file(bytes: &[u8]) -> Option<Self> {
        let (head, parts) = bytes.split_at_checked(MAGIC.len())?;
        let (parts, rest) = parts.as_chunks::<6>();
        if head != MAGIC || !rest.is_empty() || parts.len() != N * (N + 1) * (N + 2) / 6 {
            return None;
        }
        let part = |p: &[u8; 6]| from_fn(|seat| u16::from_le_bytes([p[2 * seat], p[2 * seat + 1]]));
        Some(Self::from_whole(parts.iter().map(part)))
    }

    /// The table as it is stored.
    pub fn file(&self) -> Vec<u8> {
        let parts = triples().flat_map(|[x, y, z]| [(x, y, z), (y, x, z), (z, x, y)]);
        let numbers = parts.flat_map(|(hero, a, b)| self.rows[pair(a, b)][hero].to_le_bytes());
        MAGIC.iter().copied().chain(numbers).collect()
    }

    /// Hero class h's expected share of a 3-way pot against two independent,
    /// normalized opponent class distributions: what the short form is held
    /// against. A hero class that cannot be dealt alongside any opponent mass
    /// gets an even third.
    pub fn shares(&self, a: &[f32], b: &[f32]) -> [f64; N] {
        let mut won = [0.0; N];
        for i in 0..N {
            for j in i..N {
                // for either opponent to hold either class
                let other = if i == j {
                    0.0
                } else {
                    a[j] as f64 * b[i] as f64
                };
                let often = a[i] as f64 * b[j] as f64 + other;
                if often > 0.0 {
                    let row = &self.rows[pair(i, j)];
                    won.iter_mut()
                        .zip(row)
                        .for_each(|(w, &x)| *w += often * x as f64);
                }
            }
        }
        let cards = |range: &[f32]| Cards::new(range.as_array().expect("every class"));
        let chances = chances(&cards(a), &cards(b));
        from_fn(|h| match chances[h] as f64 {
            chance if chance > 0.0 => won[h] / WHOLE / chance,
            _ => 1.0 / 3.0,
        })
    }
}
