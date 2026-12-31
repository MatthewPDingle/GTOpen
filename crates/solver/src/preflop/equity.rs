//! 169-class preflop equity: exact pairwise table, disk-cached.
//!
//! The preflop solver works on the 169 canonical hand classes (13 pairs,
//! 78 suited, 78 offsuit). The pairwise table T[i][j] = P(class i beats
//! class j) + ties/2, averaged over compatible deals — so i-vs-j blocker
//! effects are baked in; joint card-removal effects are not.
//!
//! The app and the command line price with the exact table (`EXACT_PATH`),
//! enumerated over every board by `build_exact`. The Monte-Carlo table it
//! replaced (20,000 deals per pair, up to 0.012 off) stays in
//! `preflop_eq169.bin`: finished research checks that file's hash, and a
//! program from before the exact table still reads it. New multiway
//! leaves use the coupled-deck model in `multiway`; the pairwise product is
//! retained only for legacy saves and can severely underprice broad hands.

use rayon::prelude::*;

use crate::{
    cards::{make_card, permute_card, rank, suit, Card},
    evaluator::evaluate7,
};

pub const NUM_CLASSES: usize = 169;
/// The exact table, relative to the GTOpen folder.
pub const EXACT_PATH: &str = "cache/preflop_eq169_exact.bin";
/// How often each pair of classes splits the pot, counted the same way.
static EXACT_TIES: &[u8] = include_bytes!("../../../../cache/preflop_tie169_exact.bin");
/// What `EquityTable::samples` and the disk format's header say of an exact table.
pub const EXACT: u32 = 0;
/// Boards of five cards from 48: the runouts two known hands can meet.
const RUNOUTS: u64 = 1_712_304;
const RANK_CHARS: [char; 13] = [
    '2', '3', '4', '5', '6', '7', '8', '9', 'T', 'J', 'Q', 'K', 'A',
];

/// Class index for ranks `a >= b` (0..13, 12 = A): pair `a*13+a`,
/// suited `a*13+b`, offsuit `b*13+a`.
pub fn class_index(a: u8, b: u8, suited: bool) -> usize {
    let (hi, lo) = if a >= b { (a, b) } else { (b, a) };
    if hi == lo {
        (hi as usize) * 13 + hi as usize
    } else if suited {
        (hi as usize) * 13 + lo as usize
    } else {
        (lo as usize) * 13 + hi as usize
    }
}

/// (hi, lo, suited) for a class index.
pub fn class_parts(idx: usize) -> (u8, u8, bool) {
    let r = (idx / 13) as u8;
    let c = (idx % 13) as u8;
    if r == c {
        (r, c, false)
    } else if r > c {
        (r, c, true)
    } else {
        (c, r, false)
    }
}

/// "AKs" / "AKo" / "AA" style label.
pub fn class_label(idx: usize) -> String {
    let (hi, lo, suited) = class_parts(idx);
    if hi == lo {
        format!("{}{}", RANK_CHARS[hi as usize], RANK_CHARS[lo as usize])
    } else {
        format!(
            "{}{}{}",
            RANK_CHARS[hi as usize],
            RANK_CHARS[lo as usize],
            if suited { 's' } else { 'o' }
        )
    }
}

/// Number of concrete combos in a class (6 / 4 / 12).
pub fn class_combos(idx: usize) -> f32 {
    let (hi, lo, suited) = class_parts(idx);
    if hi == lo {
        6.0
    } else if suited {
        4.0
    } else {
        12.0
    }
}

/// Probability weight of each class in a full random deal (combos / 1326).
pub fn class_prob(idx: usize) -> f32 {
    class_combos(idx) / 1326.0
}

/// Deterministic small RNG (SplitMix64) so the table is reproducible.
struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E3779B97F4A7C15).wrapping_add(1))
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u32) -> u32 {
        (self.next() % n as u64) as u32
    }
}

/// Deal a random concrete combo of `class`, rejecting cards in `used`.
fn deal_class(class: usize, used: u64, rng: &mut Rng) -> Option<(Card, Card)> {
    let (hi, lo, suited) = class_parts(class);
    for _ in 0..64 {
        let (c1, c2) = if hi == lo {
            let s1 = rng.below(4) as u8;
            let mut s2 = rng.below(3) as u8;
            if s2 >= s1 {
                s2 += 1;
            }
            (make_card(hi, s1), make_card(hi, s2))
        } else if suited {
            let s = rng.below(4) as u8;
            (make_card(hi, s), make_card(lo, s))
        } else {
            let s1 = rng.below(4) as u8;
            let mut s2 = rng.below(3) as u8;
            if s2 >= s1 {
                s2 += 1;
            }
            (make_card(hi, s1), make_card(lo, s2))
        };
        let m = (1u64 << c1) | (1u64 << c2);
        if used & m == 0 {
            return Some((c1, c2));
        }
    }
    None
}

/// The 134,459 five-card boards that differ by more than a renaming of the
/// suits, each with the number of boards it stands for (2,598,960 in all).
fn distinct_boards() -> Vec<([Card; 5], u32)> {
    let mut renamings: Vec<[u8; 4]> = Vec::with_capacity(24);
    for code in 0..256u32 {
        let pm = [0, 2, 4, 6].map(|shift| (code >> shift & 3) as u8);
        if pm.iter().fold(0u8, |seen, s| seen | 1 << s) == 0b1111 {
            renamings.push(pm);
        }
    }
    let mask = |cards: [Card; 5]| cards.iter().fold(0u64, |m, &c| m | 1 << c);
    (0..48u8)
        .into_par_iter()
        .flat_map_iter(|a| {
            let mut found = Vec::new();
            for b in a + 1..49 {
                for c in b + 1..50 {
                    for d in c + 1..51 {
                        for e in d + 1..52 {
                            let board = [a, b, c, d, e];
                            let own = mask(board);
                            let mut same = 0u32;
                            // the lowest of its namings stands for all of them
                            let lowest = renamings.iter().all(|pm| {
                                let renamed = mask(board.map(|card| permute_card(card, pm)));
                                same += (renamed == own) as u32;
                                renamed >= own
                            });
                            if lowest {
                                found.push((board, 24 / same));
                            }
                        }
                    }
                }
            }
            found
        })
        .collect()
}

/// What `counted_on_board` adds up: twice the pairs hero wins plus the ones
/// that tie, or the ones that tie alone (counted after them, less before).
const TWICE_WON: [u16; 2] = [1, 1];
const TIED: [u16; 2] = [u16::MAX, 1];

/// On one board, for hero class i and opponent class j, over the pairs of
/// hands without a shared card: `weigh[0]` times the ones hero beats plus
/// `weigh[1]` times the ones hero beats or ties (see `TWICE_WON`, `TIED`).
///
/// The hands are taken from weakest to strongest. `below[j]` counts the hands
/// of class j so far and `holding[c][j]` those that hold card c, so hero with
/// cards c1 and c2 beats `below - holding[c1] - holding[c2]` hands of each
/// class. Counted once before and once after the hands of equal strength are
/// added, a win counts twice and a tie once.
fn counted_on_board(board: &[Card; 5], weigh: [u16; 2]) -> Vec<[u16; NUM_CLASSES]> {
    let used = board.iter().fold(0u64, |m, &c| m | 1 << c);
    let free: Vec<Card> = (0..52).filter(|&c| used >> c & 1 == 0).collect();
    let mut hands: Vec<(u32, Card, Card, usize)> = Vec::with_capacity(1081);
    for (k, &c1) in free.iter().enumerate() {
        for &c2 in &free[..k] {
            let [a, b, c, d, e] = *board;
            let class = class_index(rank(c1), rank(c2), suit(c1) == suit(c2));
            hands.push((evaluate7(&[a, b, c, d, e, c1, c2]), c1, c2, class));
        }
    }
    hands.sort_unstable();

    let mut won = vec![[0u16; NUM_CLASSES]; NUM_CLASSES];
    let mut below = [0u16; NUM_CLASSES];
    let mut holding = [[0u16; NUM_CLASSES]; 52];
    let add_beaten = |won: &mut [u16; NUM_CLASSES],
                      below: &[u16; NUM_CLASSES],
                      holding: &[[u16; NUM_CLASSES]; 52],
                      (c1, c2): (Card, Card),
                      weigh: u16| {
        let (h1, h2) = (&holding[c1 as usize], &holding[c2 as usize]);
        for j in 0..NUM_CLASSES {
            // wraps for hero's own hand only, which is counted once and taken off twice
            let beaten = below[j].wrapping_sub(h1[j]).wrapping_sub(h2[j]);
            won[j] = won[j].wrapping_add(beaten.wrapping_mul(weigh));
        }
    };
    for equal in hands.chunk_by(|x, y| x.0 == y.0) {
        for &(_, c1, c2, class) in equal {
            add_beaten(&mut won[class], &below, &holding, (c1, c2), weigh[0]);
        }
        for &(_, c1, c2, class) in equal {
            below[class] += 1;
            holding[c1 as usize][class] += 1;
            holding[c2 as usize][class] += 1;
        }
        for &(_, c1, c2, class) in equal {
            add_beaten(&mut won[class], &below, &holding, (c1, c2), weigh[1]);
            won[class][class] = won[class][class].wrapping_add(weigh[1]);
        }
    }
    won
}

/// `counted_on_board` over every board, hero-major.
fn counted_over_boards(weigh: [u16; 2]) -> Vec<u32> {
    distinct_boards()
        .par_chunks(256)
        .map(|boards| {
            let mut sum = vec![0u32; NUM_CLASSES * NUM_CLASSES];
            for (board, namings) in boards {
                let on_board = counted_on_board(board, weigh);
                let rows = sum.as_chunks_mut::<NUM_CLASSES>().0;
                for (row, won) in rows.iter_mut().zip(&on_board) {
                    for (s, &w) in row.iter_mut().zip(won) {
                        *s += namings * w as u32;
                    }
                }
            }
            sum
        })
        .reduce(
            || vec![0u32; NUM_CLASSES * NUM_CLASSES],
            |mut a, b| {
                a.iter_mut().zip(&b).for_each(|(a, b)| *a += b);
                a
            },
        )
}

/// How often two hands split the pot, for every pair of classes: exact, and
/// symmetric. A split counts as half a win in `EquityTable`, which is right
/// for chips; a bounty is not paid in one, so those games need it apart.
pub struct TieTable {
    /// t[i * 169 + j]
    pub t: Vec<f32>,
}

impl TieTable {
    /// The table `build_exact` counts, which is part of the program.
    pub fn standard() -> &'static Self {
        static T: std::sync::OnceLock<TieTable> = std::sync::OnceLock::new();
        T.get_or_init(|| Self {
            t: EquityTable::values(EXACT_TIES, EXACT).expect("a table of 169 by 169"),
        })
    }

    pub fn build_exact() -> Self {
        let tied = counted_over_boards(TIED);
        let t = (0..NUM_CLASSES * NUM_CLASSES)
            .map(|k| {
                let deals = super::removal::compatible_pairs(k / NUM_CLASSES, k % NUM_CLASSES);
                (tied[k] as f64 / (deals * RUNOUTS) as f64) as f32
            })
            .collect();
        Self { t }
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod x86 {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    use super::{EquityTable, NUM_CLASSES};

    // Eleven independent sums per pass. Two passes with AVX2, four with SSE2.
    const PADDED: usize = NUM_CLASSES.next_multiple_of(8);
    const REGISTERS: usize = 11;
    const _: () = assert!(PADDED == 2 * REGISTERS * 8 && NUM_CLASSES % 8 == 1);

    #[derive(Clone)]
    #[repr(C, align(32))]
    struct Row([f32; PADDED]);

    pub(super) struct OpponentRows {
        rows: Box<[Row]>,
        can_skip: bool,
    }

    impl OpponentRows {
        pub(super) fn new(t: &[f32]) -> Self {
            let mut rows = vec![Row([0.0; PADDED]); NUM_CLASSES].into_boxed_slice();
            for (h, hero) in t.as_chunks::<NUM_CLASSES>().0.iter().enumerate() {
                for (row, &eq) in rows.iter_mut().zip(hero) {
                    row.0[h] = eq;
                }
            }
            // A disk table can contain arbitrary bits. Only skip a +0 weight
            // when its product with *every* entry is +0, even for zero equity.
            let can_skip = t.iter().all(|x| x.is_finite() && x.is_sign_positive());
            Self { rows, can_skip }
        }

        pub(super) fn row(&self, j: usize) -> &[f32] {
            &self.rows[j].0[..NUM_CLASSES]
        }
    }

    impl EquityTable {
        #[target_feature(enable = "avx2")]
        pub(super) unsafe fn eqs_vs_dist_avx2(&self, dist: &[f32], out: &mut [f32]) {
            let table = &self.by_opponent;
            // One bit per opponent class. A set bit includes -0.0, which we
            // must keep when every product is negative zero.
            const WORDS: usize = NUM_CLASSES.div_ceil(64);
            let mut bits = [0u8; WORDS * 8];
            for (mask, eight) in bits.iter_mut().zip(dist.as_chunks::<8>().0) {
                // SAFETY: exactly eight f32s, no alignment requirement.
                let v = _mm256_loadu_si256(eight.as_ptr().cast());
                let zero = _mm256_cmpeq_epi32(v, _mm256_setzero_si256());
                *mask = !_mm256_movemask_ps(_mm256_castsi256_ps(zero)) as u8;
            }
            bits[NUM_CLASSES / 8] = u8::from(dist[NUM_CLASSES - 1].to_bits() != 0);
            let masks: [u64; WORDS] =
                std::array::from_fn(|i| u64::from_le_bytes(bits.as_chunks::<8>().0[i]));
            let active: u32 = masks.iter().map(|m| m.count_ones()).sum();
            // Dense rows are faster streamed in order than picked out by bit.
            if !table.can_skip || active as usize > 2 * NUM_CLASSES / 3 {
                let rows = table.rows.iter().zip(dist.iter().copied());
                Self::class_sums_avx2(rows, -0.0, out);
                return self.repair_nan(dist, out);
            }
            if active == 0 {
                out.fill(0.0);
                return;
            }
            let rows = masks.into_iter().enumerate().flat_map(|(k, mut mask)| {
                std::iter::from_fn(move || {
                    if mask == 0 {
                        return None;
                    }
                    let j = k * 64 + mask.trailing_zeros() as usize;
                    mask &= mask - 1;
                    Some((&table.rows[j], dist[j]))
                })
            });
            // At least one +0 product was omitted. Adding it to the initial
            // -0 instead gives +0, also for a range of underflowing products.
            Self::class_sums_avx2(rows, 0.0, out);
            self.repair_nan(dist, out);
        }

        #[target_feature(enable = "avx2")]
        #[inline]
        unsafe fn class_sums_avx2<'a>(
            rows: impl Iterator<Item = (&'a Row, f32)> + Clone,
            start: f32,
            out: &mut [f32],
        ) {
            const BLOCK: usize = 8 * REGISTERS;
            let mut padded = Row([0.0; PADDED]);
            for (b, block) in padded.0.as_chunks_mut::<BLOCK>().0.iter_mut().enumerate() {
                let mut sums = [_mm256_set1_ps(start); REGISTERS];
                for (row, w) in rows.clone() {
                    let d = _mm256_set1_ps(w);
                    for (k, sum) in sums.iter_mut().enumerate() {
                        // SAFETY: Row is 32-byte aligned. Both offsets are
                        // multiples of eight, and the last load ends at PADDED.
                        let eq = _mm256_load_ps(row.0.as_ptr().add(b * BLOCK + 8 * k));
                        *sum = _mm256_add_ps(*sum, _mm256_mul_ps(eq, d));
                    }
                }
                for (k, sum) in sums.into_iter().enumerate() {
                    // SAFETY: same alignment and bounds as the input row.
                    _mm256_store_ps(block.as_mut_ptr().add(8 * k), sum);
                }
            }
            out.copy_from_slice(&padded.0[..NUM_CLASSES]);
        }

        #[cfg(target_arch = "x86_64")]
        pub(super) fn eqs_vs_dist_sse2(&self, dist: &[f32], out: &mut [f32]) {
            const BLOCK: usize = 4 * REGISTERS;
            let table = &self.by_opponent;
            let active: u32 = dist.iter().map(|d| u32::from(d.to_bits() != 0)).sum();
            if table.can_skip && active == 0 {
                out.fill(0.0);
                return;
            }
            let skip = table.can_skip && (active as usize) < NUM_CLASSES;
            let start = if skip { 0.0 } else { -0.0 };
            let mut padded = Row([0.0; PADDED]);
            for (b, block) in padded.0.as_chunks_mut::<BLOCK>().0.iter_mut().enumerate() {
                // SAFETY: x86-64 includes SSE2. Rows are aligned to 32 bytes,
                // each block is REGISTERS complete, 16-byte aligned vectors.
                unsafe {
                    let mut sums = [_mm_set1_ps(start); REGISTERS];
                    for (row, &w) in table.rows.iter().zip(dist) {
                        if skip && w.to_bits() == 0 {
                            continue;
                        }
                        let d = _mm_set1_ps(w);
                        for (k, sum) in sums.iter_mut().enumerate() {
                            let eq = _mm_load_ps(row.0.as_ptr().add(b * BLOCK + 4 * k));
                            *sum = _mm_add_ps(*sum, _mm_mul_ps(eq, d));
                        }
                    }
                    for (k, sum) in sums.into_iter().enumerate() {
                        _mm_store_ps(block.as_mut_ptr().add(4 * k), sum);
                    }
                }
            }
            out.copy_from_slice(&padded.0[..NUM_CLASSES]);
            self.repair_nan(dist, out);
        }
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
use x86::OpponentRows;
#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
type OpponentRows = Vec<f32>;

/// The pairwise class-equity table.
pub struct EquityTable {
    /// t[i * 169 + j] = equity (win + tie/2) of class i vs class j.
    t: Vec<f32>,
    /// Same exact values, opponent-major, for SIMD across independent hero hands.
    by_opponent: OpponentRows,
    /// Monte-Carlo deals per pair of classes; `EXACT` for the exact table.
    pub samples: u32,
}

impl EquityTable {
    fn from_values(mut t: Vec<f32>, samples: u32) -> Self {
        // Identical classes have equal equity by player-exchange symmetry.
        // Enforce this for generated tables AND old disk caches before making
        // the opponent-major copy; CPU and GPU consumers must see the same
        // exact half. Leave every off-diagonal Monte-Carlo value untouched.
        for h in 0..NUM_CLASSES {
            t[h * NUM_CLASSES + h] = 0.5;
        }
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        let by_opponent = OpponentRows::new(&t);
        #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
        let by_opponent = super::pairwise::transposed(&t);
        Self {
            t,
            by_opponent,
            samples,
        }
    }

    #[inline]
    pub fn eq(&self, i: usize, j: usize) -> f32 {
        self.t[i * NUM_CLASSES + j]
    }

    /// Equity of class `h` against an opponent whose class distribution is
    /// `dist` (must be normalized to sum 1).
    // The rare NaN repair below must use this very same reduction. Inlining
    // at different sites can change which of two NaN payloads survives.
    #[inline(never)]
    pub fn eq_vs_dist(&self, h: usize, dist: &[f32]) -> f32 {
        let row = &self.t[h * NUM_CLASSES..(h + 1) * NUM_CLASSES];
        row.iter().zip(dist.iter()).map(|(&e, &d)| e * d).sum()
    }

    // SIMD and scalar adds can choose different payloads when several
    // operands are NaNs. Recompute just these heroes in scalar order.
    #[inline(always)]
    fn repair_nan(&self, dist: &[f32], out: &mut [f32]) {
        // Bitwise OR lets the compiler check whole vectors at a time.
        if out.iter().fold(false, |seen, x| seen | x.is_nan()) {
            self.scalar_nan(dist, out);
        }
    }

    #[cold]
    fn scalar_nan(&self, dist: &[f32], out: &mut [f32]) {
        for (h, value) in out.iter_mut().enumerate() {
            if value.is_nan() {
                *value = self.eq_vs_dist(h, dist);
            }
        }
    }

    /// Every hero class against one distribution. SIMD lanes are different
    /// hero hands; each hand retains eq_vs_dist's opponent accumulation order.
    pub(crate) fn eqs_vs_dist(&self, dist: &[f32], out: &mut [f32]) {
        assert_eq!(dist.len(), NUM_CLASSES);
        assert_eq!(out.len(), NUM_CLASSES);
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if std::is_x86_feature_detected!("avx2") {
            // Runtime detection preserves portability. AVX2 widens independent
            // hero lanes; it does not enable FMA or reassociate a hand's sum.
            unsafe {
                self.eqs_vs_dist_avx2(dist, out);
            }
            return;
        }
        #[cfg(target_arch = "aarch64")]
        {
            self.eqs_vs_dist_neon(dist, out);
            self.repair_nan(dist, out);
        }
        #[cfg(target_arch = "x86_64")]
        self.eqs_vs_dist_sse2(dist, out);
        #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
        self.eqs_vs_dist_portable(dist, out);
    }

    /// Blocks of hero hands kept in registers (pairwise.rs), every hand's sum
    /// in the portable loop's order.
    #[cfg(target_arch = "aarch64")]
    fn eqs_vs_dist_neon(&self, dist: &[f32], out: &mut [f32]) {
        let rows: [(usize, f32); NUM_CLASSES] = std::array::from_fn(|j| (j * NUM_CLASSES, dist[j]));
        let out = out.as_mut_array().expect("one value per class");
        super::pairwise::neon::class_sums(&rows, &self.by_opponent, -0.0, out);
    }

    #[cfg_attr(any(target_arch = "aarch64", target_arch = "x86_64"), allow(dead_code))]
    fn opponent(&self, j: usize) -> &[f32] {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        return self.by_opponent.row(j);
        #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
        return &self.by_opponent[j * NUM_CLASSES..(j + 1) * NUM_CLASSES];
    }

    #[cfg_attr(any(target_arch = "aarch64", target_arch = "x86_64"), allow(dead_code))]
    #[inline(always)]
    fn eqs_vs_dist_portable(&self, dist: &[f32], out: &mut [f32]) {
        out.fill(-0.0);
        for (j, &d) in dist.iter().enumerate() {
            let equities = self.opponent(j);
            for (value, &eq) in out.iter_mut().zip(equities) {
                *value += eq * d;
            }
        }
        self.repair_nan(dist, out);
    }

    /// The table the app and the command line price with: the exact one,
    /// loaded from the GTOpen folder, or enumerated and stored there when the
    /// file is missing (seconds on a desktop). `PREFLOP_EQ_SAMPLES` asks for
    /// the Monte-Carlo table with that many deals per pair instead.
    pub fn standard() -> Self {
        let samples = std::env::var("PREFLOP_EQ_SAMPLES")
            .ok()
            .and_then(|v| v.parse().ok());
        match samples {
            Some(samples) if samples != EXACT => {
                Self::load_or_build("cache/preflop_eq169.bin", samples)
            }
            _ => Self::load_or_build_exact(&crate::files::shipped(EXACT_PATH).to_string_lossy()),
        }
    }

    /// The exact table from `cache_path`, enumerated and stored there when no
    /// exact table is found.
    pub fn load_or_build_exact(cache_path: &str) -> Self {
        Self::try_load(cache_path, EXACT).unwrap_or_else(|| {
            let t = Self::build_exact();
            t.save(cache_path);
            t
        })
    }

    /// Monte-Carlo estimate of the full table, or a disk-cache load when a
    /// matching file exists. `cache_path` may be e.g. "cache/preflop_eq169.bin".
    pub fn load_or_build(cache_path: &str, samples: u32) -> Self {
        if let Some(t) = Self::try_load(cache_path, samples) {
            return t;
        }
        let t = Self::build(samples);
        t.save(cache_path);
        t
    }

    fn try_load(path: &str, samples: u32) -> Option<Self> {
        let t = Self::values(&std::fs::read(path).ok()?, samples)?;
        Some(EquityTable::from_values(t, samples))
    }

    /// The numbers in a table's file: its samples, then 169 x 169 values.
    /// None when it was made with another number of samples.
    fn values(bytes: &[u8], samples: u32) -> Option<Vec<f32>> {
        let want = 4 + NUM_CLASSES * NUM_CLASSES * 4;
        if bytes.len() != want {
            return None;
        }
        let got_samples = u32::from_le_bytes(bytes[0..4].try_into().ok()?);
        if got_samples != samples {
            return None;
        }
        let mut t = vec![0f32; NUM_CLASSES * NUM_CLASSES];
        for (k, v) in t.iter_mut().enumerate() {
            let o = 4 + k * 4;
            *v = f32::from_le_bytes(bytes[o..o + 4].try_into().ok()?);
        }
        Some(t)
    }

    fn save(&self, path: &str) {
        if let Some(dir) = std::path::Path::new(path).parent() {
            std::fs::create_dir_all(dir).ok();
        }
        let mut bytes = Vec::with_capacity(4 + self.t.len() * 4);
        bytes.extend_from_slice(&self.samples.to_le_bytes());
        for v in &self.t {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(path, bytes).ok();
    }

    /// Every deal of every pair of classes, counted. Two hands meet the same
    /// boards whatever their suits are called, so only the 134,459 boards
    /// that differ by more than a renaming of suits are dealt, each counted
    /// as often as it has namings.
    pub fn build_exact() -> Self {
        let twice_won = counted_over_boards(TWICE_WON);
        let t = (0..NUM_CLASSES * NUM_CLASSES)
            .map(|k| {
                // each deal is worth 2 (won 2, tied 1), shared by the two hands
                let mirror = (k % NUM_CLASSES) * NUM_CLASSES + k / NUM_CLASSES;
                let deals = twice_won[k] as u64 + twice_won[mirror] as u64;
                debug_assert_eq!(deals % (2 * RUNOUTS), 0);
                (twice_won[k] as f64 / deals as f64) as f32
            })
            .collect();
        EquityTable::from_values(t, EXACT)
    }

    pub fn build(samples: u32) -> Self {
        // upper triangle (i <= j), mirrored as 1 - eq
        let pairs: Vec<(usize, usize)> = (0..NUM_CLASSES)
            .flat_map(|i| (i..NUM_CLASSES).map(move |j| (i, j)))
            .collect();
        let results: Vec<((usize, usize), f32)> = pairs
            .par_iter()
            .map(|&(i, j)| {
                let mut rng = Rng::new((i * NUM_CLASSES + j) as u64);
                let mut won = 0f64;
                let mut n = 0u32;
                let mut deck = [0u8; 52];
                while n < samples {
                    let Some((a1, a2)) = deal_class(i, 0, &mut rng) else {
                        break;
                    };
                    let used = (1u64 << a1) | (1u64 << a2);
                    let Some((b1, b2)) = deal_class(j, used, &mut rng) else {
                        continue; // e.g. AA vs AA can collide; retry
                    };
                    let used = used | (1u64 << b1) | (1u64 << b2);
                    // board: 5 cards from the remaining 48
                    let mut m = 0usize;
                    for c in 0..52u8 {
                        if used & (1u64 << c) == 0 {
                            deck[m] = c;
                            m += 1;
                        }
                    }
                    let mut board = [0u8; 5];
                    for (k, b) in board.iter_mut().enumerate() {
                        let r = k + rng.below((m - k) as u32) as usize;
                        deck.swap(k, r);
                        *b = deck[k];
                    }
                    let va = evaluate7(&[board[0], board[1], board[2], board[3], board[4], a1, a2]);
                    let vb = evaluate7(&[board[0], board[1], board[2], board[3], board[4], b1, b2]);
                    if va > vb {
                        won += 1.0;
                    } else if va == vb {
                        won += 0.5;
                    }
                    n += 1;
                }
                ((i, j), if n > 0 { (won / n as f64) as f32 } else { 0.5 })
            })
            .collect();
        let mut t = vec![0f32; NUM_CLASSES * NUM_CLASSES];
        for ((i, j), e) in results {
            t[i * NUM_CLASSES + j] = e;
            t[j * NUM_CLASSES + i] = 1.0 - e;
        }
        EquityTable::from_values(t, samples)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_normalized(table: &EquityTable, original: &[f32]) {
        for h in 0..NUM_CLASSES {
            for j in 0..NUM_CLASSES {
                let want = if h == j {
                    0.5
                } else {
                    original[h * NUM_CLASSES + j]
                };
                assert_eq!(table.eq(h, j).to_bits(), want.to_bits(), "({h}, {j})");
                assert_eq!(table.opponent(j)[h].to_bits(), want.to_bits());
            }
        }
    }

    #[test]
    fn constructor_normalizes_only_diagonal_in_both_layouts() {
        let values: Vec<f32> = (0..NUM_CLASSES * NUM_CLASSES)
            .map(|k| ((k * 37 + 11) % 997) as f32 / 996.0)
            .collect();
        let table = EquityTable::from_values(values.clone(), 123);
        assert_normalized(&table, &values);
        assert_eq!(table.samples, 123);
    }

    #[test]
    fn stale_disk_cache_is_normalized_without_rebuilding_or_rewriting_it() {
        // The shipped cache is the old on-disk format. Deliberately bias its
        // diagonal even if a later release ships an improved table.
        let mut bytes = include_bytes!("../../../../cache/preflop_eq169.bin").to_vec();
        let samples = u32::from_le_bytes(bytes[..4].try_into().unwrap());
        assert_eq!(bytes.len(), 4 + NUM_CLASSES * NUM_CLASSES * 4);
        for h in 0..NUM_CLASSES {
            let start = 4 + (h * NUM_CLASSES + h) * 4;
            bytes[start..start + 4].copy_from_slice(&0.50215f32.to_le_bytes());
        }
        let values: Vec<f32> = bytes[4..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let dir = std::env::temp_dir().join(format!("gtopen-stale-equity-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("eq.bin");
        std::fs::write(&path, &bytes).unwrap();
        let table = EquityTable::load_or_build(path.to_str().unwrap(), samples);
        assert_normalized(&table, &values);
        assert_eq!(table.samples, samples);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            bytes,
            "old cache stays byte-for-byte intact"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The shipped file is what `build_exact` counts, bit for bit.
    #[test]
    fn shipped_exact_table_is_the_enumerated_one() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");
        let shipped = EquityTable::try_load(&format!("{path}{EXACT_PATH}"), EXACT)
            .expect("cache/preflop_eq169_exact.bin");
        assert_eq!(shipped.samples, EXACT);
        let counted = EquityTable::build_exact();
        for (k, (a, b)) in shipped.t.iter().zip(&counted.t).enumerate() {
            assert_eq!(a.to_bits(), b.to_bits(), "{k}");
        }
        for i in 0..NUM_CLASSES {
            for j in 0..NUM_CLASSES {
                assert!((shipped.eq(i, j) + shipped.eq(j, i) - 1.0).abs() < 1e-7);
            }
        }
    }

    /// The shipped split-pot table is the counted one, symmetric, and never
    /// more than what the equity table leaves room for.
    #[test]
    fn shipped_tie_table_is_the_enumerated_one() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");
        let shipped = &TieTable::standard().t;
        let counted = TieTable::build_exact().t;
        let eq = EquityTable::load_or_build_exact(&format!("{path}{EXACT_PATH}"));
        for (k, (a, b)) in shipped.iter().zip(&counted).enumerate() {
            assert_eq!(a.to_bits(), b.to_bits(), "{k}");
            let (i, j) = (k / NUM_CLASSES, k % NUM_CLASSES);
            assert_eq!(a.to_bits(), shipped[j * NUM_CLASSES + i].to_bits());
            let room = 2.0 * eq.eq(i, j).min(eq.eq(j, i));
            assert!(*a > 0.0 && *a <= room + 1e-6, "{i} {j}: {a} vs {room}");
        }
        // two aces split unless one of them makes a flush
        let aces = class_index(12, 12, false);
        assert!((shipped[aces * NUM_CLASSES + aces] - 0.9565).abs() < 0.001);
    }

    /// The counting shortcut against dealing one matchup out in full: 33
    /// against A2o, the pair the Monte-Carlo table has most wrong.
    #[test]
    fn exact_table_matches_a_matchup_dealt_out() {
        let (threes, ace_two) = (class_index(1, 1, false), class_index(12, 0, false));
        // every 33 is the same up to the names of the suits, so one will do
        let hero = [make_card(1, 0), make_card(1, 1)];
        let (twice_won, tied): (u64, u64) = (0..16u8)
            .into_par_iter()
            .filter(|k| k / 4 != k % 4)
            .map(|k| {
                let villain = [make_card(12, k / 4), make_card(0, k % 4)];
                let deck: Vec<Card> = (0..52)
                    .filter(|c| !hero.contains(c) && !villain.contains(c))
                    .collect();
                let (mut twice, mut tied) = (0u64, 0u64);
                for a in 0..44 {
                    for b in a + 1..45 {
                        for c in b + 1..46 {
                            for d in c + 1..47 {
                                for e in d + 1..48 {
                                    let [a, b, c, d, e] = [a, b, c, d, e].map(|x| deck[x]);
                                    let h = evaluate7(&[a, b, c, d, e, hero[0], hero[1]]);
                                    let v = evaluate7(&[a, b, c, d, e, villain[0], villain[1]]);
                                    twice += (h > v) as u64 + (h >= v) as u64;
                                    tied += (h == v) as u64;
                                }
                            }
                        }
                    }
                }
                (twice, tied)
            })
            .reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        let want = (twice_won as f64 / (2 * 12 * RUNOUTS) as f64) as f32;
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");
        let table = EquityTable::load_or_build_exact(&format!("{path}{EXACT_PATH}"));
        assert_eq!(table.eq(threes, ace_two).to_bits(), want.to_bits());
        assert!((want - 0.68842).abs() < 1e-5, "{want}");
        let ties = &TieTable::standard().t;
        let want = (tied as f64 / (12 * RUNOUTS) as f64) as f32;
        assert_eq!(
            ties[threes * NUM_CLASSES + ace_two].to_bits(),
            want.to_bits()
        );
    }

    #[test]
    fn generated_table_has_exact_half_diagonal() {
        let table = EquityTable::build(1);
        for h in 0..NUM_CLASSES {
            assert_eq!(table.eq(h, h).to_bits(), 0.5f32.to_bits());
            assert_eq!(table.opponent(h)[h].to_bits(), 0.5f32.to_bits());
        }
    }

    fn assert_batched(table: &EquityTable, dist: &[f32], label: &str) {
        let mut storage = [123.0; NUM_CLASSES + 2];
        table.eqs_vs_dist(dist, &mut storage[1..=NUM_CLASSES]);
        assert_eq!((storage[0], storage[NUM_CLASSES + 1]), (123.0, 123.0));
        let mut portable = [f32::NAN; NUM_CLASSES];
        table.eqs_vs_dist_portable(dist, &mut portable);
        #[cfg(target_arch = "x86_64")]
        let sse2 = {
            let mut values = [f32::NAN; NUM_CLASSES];
            table.eqs_vs_dist_sse2(dist, &mut values);
            values
        };
        for h in 0..NUM_CLASSES {
            let expected = table.eq_vs_dist(h, dist).to_bits();
            assert_eq!(storage[h + 1].to_bits(), expected, "dispatch {label} h={h}");
            assert_eq!(portable[h].to_bits(), expected, "portable {label} h={h}");
            #[cfg(target_arch = "x86_64")]
            assert_eq!(sse2[h].to_bits(), expected, "SSE2 {label} h={h}");
        }
    }

    #[test]
    fn batched_equities_match_scalar_bits() {
        let values = (0..NUM_CLASSES * NUM_CLASSES)
            .map(|k| ((k * 37 + 11) % 997) as f32 / 996.0)
            .collect();
        let table = EquityTable::from_values(values, 1);
        for seed in 0..32 {
            let mut dist = [0.0; NUM_CLASSES];
            for (j, d) in dist.iter_mut().enumerate() {
                if seed != 0 && (j + seed) % (seed + 1) == 0 {
                    *d = ((j * 61 + seed * 13) % 101) as f32;
                }
            }
            let sum: f32 = dist.iter().sum();
            if sum > 0.0 {
                for d in &mut dist {
                    *d /= sum;
                }
            }
            assert_batched(&table, &dist, &format!("seed={seed}"));
            if seed == 0 {
                assert_eq!(table.eq_vs_dist(0, &dist).to_bits(), 0.0f32.to_bits());
            }
        }

        let mut storage = [0.0; NUM_CLASSES + 1];
        let dist = &mut storage[1..];
        for count in [1, 8, 9, 64, 112, 113, 168, 169] {
            dist.fill(0.0);
            for i in 0..count {
                dist[(i * 37 + 168) % NUM_CLASSES] = (i + 1) as f32 / 17.0;
            }
            assert_batched(&table, dist, &format!("{count} nonzero"));
        }
        dist.fill(-0.0);
        assert_batched(&table, dist, "negative zeros");
        assert_eq!(table.eq_vs_dist(0, dist).to_bits(), (-0.0f32).to_bits());
        dist[168] = 0.0;
        assert_batched(&table, dist, "one positive zero");
        assert_eq!(table.eq_vs_dist(0, dist).to_bits(), 0.0f32.to_bits());
        for w in [
            -1.0,
            -f32::from_bits(1),
            f32::MIN_POSITIVE,
            f32::MAX,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
        ] {
            dist.fill(0.0);
            dist[168] = w;
            assert_batched(&table, dist, &format!("last={w}"));
            dist.fill(w);
            assert_batched(&table, dist, &format!("all={w}"));
        }
        for (i, x) in dist.iter_mut().enumerate() {
            *x = [f32::from_bits(1), -0.0, 0.0, -1.5, 1.5, -f32::MIN_POSITIVE][i % 6];
        }
        assert_batched(&table, dist, "signed cancellation");
        for step in [1, 31] {
            dist.fill(0.0);
            for j in (0..NUM_CLASSES).step_by(step) {
                dist[j] = f32::from_bits(0x7fc0_0000 + j as u32);
            }
            assert_batched(&table, dist, "different NaN payloads");
        }
    }

    #[test]
    fn zero_weights_still_multiply_unusual_cache_entries() {
        let mut values = vec![0.25; NUM_CLASSES * NUM_CLASSES];
        values[1] = f32::INFINITY;
        values[2 * NUM_CLASSES] = f32::NAN;
        values[3 * NUM_CLASSES] = -0.25;
        let table = EquityTable::from_values(values, 1);
        assert_batched(&table, &[0.0; NUM_CLASSES], "nonfinite table");
        let mut dist = [-0.0; NUM_CLASSES];
        dist[0] = 0.0;
        assert_batched(&table, &dist, "negative table entry");
    }
}
