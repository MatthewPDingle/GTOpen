//! Thread-local pool of f32 scratch buffers. CFR traversal needs a handful of
//! short-lived per-node vectors on every node visit across many threads;
//! pooling them removes the per-visit malloc/free entirely.

use rayon::prelude::*;
use std::{cell::RefCell, sync::OnceLock};

const MAX_POOLED: usize = 64;

thread_local! {
    static POOL: RefCell<Vec<Vec<f32>>> = const { RefCell::new(Vec::new()) };
}

/// A pooled f32 buffer. Returns to the dropping thread's pool on drop, so
/// buffers may migrate between rayon workers without issue.
///
/// Pooled vectors only ever grow (high-water mark) and growth is
/// zero-initialized, so handing out `for_overwrite` views of stale contents
/// is safe — just not zeroed.
pub struct Buf {
    v: Vec<f32>,
    len: usize,
}

impl Buf {
    #[inline]
    fn acquire(len: usize) -> Vec<f32> {
        let mut v = POOL.with(|p| p.borrow_mut().pop()).unwrap_or_default();
        if v.len() < len {
            v.resize(len, 0.0);
        }
        v
    }

    #[inline]
    pub fn zeroed(len: usize) -> Buf {
        Buf::filled(len, 0.0)
    }

    #[inline]
    pub fn filled(len: usize, value: f32) -> Buf {
        let mut v = Buf::acquire(len);
        v[..len].fill(value);
        Buf { v, len }
    }

    /// Contents are arbitrary (stale) — caller must fully overwrite before
    /// reading.
    #[inline]
    pub fn for_overwrite(len: usize) -> Buf {
        Buf {
            v: Buf::acquire(len),
            len,
        }
    }
}

impl Drop for Buf {
    fn drop(&mut self) {
        let v = std::mem::take(&mut self.v);
        POOL.with(|p| {
            let mut p = p.borrow_mut();
            if p.len() < MAX_POOLED {
                p.push(v);
            }
        });
    }
}

impl std::ops::Deref for Buf {
    type Target = [f32];
    #[inline(always)]
    fn deref(&self) -> &[f32] {
        &self.v[..self.len]
    }
}

impl std::ops::DerefMut for Buf {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut [f32] {
        &mut self.v[..self.len]
    }
}

/// Worker budget for one traversal. A river has nothing to split.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sweep {
    Local,
    SmallTurn,
    Turn,
    Flop,
}

impl Sweep {
    /// Enter Rayon once per sweep. Waking a large pool for every short
    /// deal costs more than the work on a small tree. Share the smaller
    /// pools across solves and respect callers already inside Rayon.
    pub(crate) fn run<T: Send>(self, run: impl FnOnce() -> T + Send) -> T {
        static SMALL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
        static MEDIUM: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
        let budget = match self {
            Self::Local => return run(),
            Self::SmallTurn => 4,
            // 8 is slower where there are 16 cores, more than 16 is no faster.
            Self::Turn => 16,
            Self::Flop => usize::MAX,
        };
        if rayon::current_thread_index().is_some() {
            return run();
        }
        let threads = rayon::current_num_threads();
        if threads == 1 {
            return run();
        }
        if threads <= budget {
            return rayon::scope(|_| run());
        }
        let pool = if budget == 4 { &SMALL } else { &MEDIUM };
        match pool.get_or_init(|| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(budget)
                .build()
                .ok()
        }) {
            Some(pool) => pool.install(run),
            None => rayon::scope(|_| run()),
        }
    }
}

/// One output row per card. All suit copies of a rank stay in one
/// allocation, even for a full range. Workers borrow only the row they
/// write. The caller owns the allocations and sums in card order.
pub(crate) fn deal_rows(
    rep_of: &[u8; 52],
    perm_of: &[usize; 52],
    hand_perm: &[Vec<u16>],
    grain: usize,
    out: &mut [f32],
    run: impl Fn(u8, &mut [f32]) + Sync,
) {
    let width = out.len();
    let mut add = |card: usize, row: &[f32]| {
        if card == rep_of[card] as usize {
            for (sum, &v) in out.iter_mut().zip(row) {
                *sum += v;
            }
        } else {
            let perm = &hand_perm[perm_of[card]];
            for (sum, &j) in out.iter_mut().zip(perm) {
                *sum += row[j as usize];
            }
        }
    };
    if grain == 52 || rayon::current_num_threads() == 1 {
        // A serial walk can consume each card immediately. Keep just
        // one rank, since a representative is the lowest suit in its orbit.
        let mut rank = Buf::for_overwrite(4 * width);
        for (card, &rep) in rep_of.iter().enumerate() {
            if rep == u8::MAX {
                continue;
            }
            let start = rep as usize % 4 * width;
            let row = &mut rank[start..][..width];
            if card == rep as usize {
                row.fill(0.0);
                run(rep, row);
            }
            add(card, row);
        }
        return;
    }
    // A 64-byte gap prevents two writers sharing even an unaligned line.
    let stride = width + 16;
    // Keep each allocation within mimalloc's 80 KiB class (including
    // alignment overhead), and always split between ranks.
    const FLOATS: usize = (80 * 1024 - 64) / size_of::<f32>();
    let batch = (FLOATS / (4 * stride)).min(13) * 4;
    let mut blocks = [const { Vec::new() }; 13];
    let blocks = &mut blocks[..52usize.div_ceil(batch)];
    for (block, cards) in blocks.iter_mut().zip(rep_of.chunks(batch)) {
        let len = cards.len() * stride;
        // Reuse one size class across players and across deals.
        block.reserve_exact(if len >= 10 * 1024 / size_of::<f32>() {
            FLOATS
        } else {
            len
        });
        block.resize(len, 0.0);
    }
    let fill = |(i, block): (usize, &mut Vec<f32>)| {
        let visit = |(offset, row): (usize, &mut [f32])| {
            let card = i * batch + offset;
            if rep_of[card] as usize == card {
                run(card as u8, &mut row[..width]);
            }
        };
        block
            .par_chunks_mut(stride)
            .with_min_len(grain)
            .enumerate()
            .for_each(visit);
    };
    if blocks.len() > 1 {
        blocks.par_iter_mut().enumerate().for_each(fill);
    } else {
        blocks.iter_mut().enumerate().for_each(fill);
    }
    for (i, cards) in rep_of.chunks(batch).enumerate() {
        let first = i * batch;
        let block = &blocks[i];
        for (offset, &rep) in cards.iter().enumerate() {
            if rep == u8::MAX {
                continue;
            }
            let start = (rep as usize - first) * stride;
            add(first + offset, &block[start..][..width]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_deals_reduce_suit_copies_in_card_order_across_blocks() {
        // One representative per rank. A wide range forces several blocks.
        let reps = std::array::from_fn(|c| if c < 48 { c as u8 & !3 } else { u8::MAX });
        let perms = std::array::from_fn(|c| c % 4);
        let width = 1128;
        let hand_perm: Vec<_> = (0..4)
            .map(|s| (0..width).map(|i| (i ^ s) as u16).collect::<Vec<_>>())
            .collect();
        let value = |c: usize, i: usize| ((13 * c + 7 * i) % 97) as f32 / 17.0 - 2.0;
        let mut expected = vec![0.0f32; width];
        for card in 0..48 {
            for (i, dst) in expected.iter_mut().enumerate() {
                *dst += value(card & !3, i ^ (card % 4));
            }
        }
        for grain in [1, 4, 8, 52] {
            let mut out = vec![0.0; width];
            deal_rows(&reps, &perms, &hand_perm, grain, &mut out, |c, row| {
                assert!(c < 48 && c.is_multiple_of(4));
                for (i, x) in row.iter_mut().enumerate() {
                    *x += value(c as usize, i);
                }
            });
            assert!(out
                .iter()
                .zip(&expected)
                .all(|(x, y)| x.to_bits() == y.to_bits()));
        }
    }
}
