//! A fixed, pot-conserving latent showdown game for 3+ live players.
//!
//! Classes share a random deck ordering, but each removes its own sampled hole
//! cards before taking the board. This couples hand strengths without the old
//! independent heads-up product. It is NOT exact compatible-card dealing:
//! overlapping narrow ranges remain a material source of card-removal error.
use std::sync::{Arc, OnceLock};

use super::equity::{class_index, NUM_CLASSES};
use crate::evaluator::evaluate7;

pub const SAMPLES: usize = 1024;
pub const MODEL: &str = "coupled_deck_v1";
pub const QUAD_T: [f64; 5] = [
    0.046910077030668,
    0.230765344947158,
    0.5,
    0.769234655052842,
    0.953089922969332,
];
pub const QUAD_W: [f64; 5] = [
    0.118463442528095,
    0.239314335249683,
    0.284444444444444,
    0.239314335249683,
    0.118463442528095,
];

// Q-point Gauss-Legendre integrates through polynomial degree 2Q-1.
// These are the same two-/three-/four-point constants used by the GPU,
// retained as f64 here; zero or one opponent needs only the midpoint rule.
const QUAD_T1: [f64; 1] = [0.5];
const QUAD_W1: [f64; 1] = [1.0];
const QUAD_T2: [f64; 2] = [0.211324865405187, 0.788675134594813];
const QUAD_W2: [f64; 2] = [0.5, 0.5];
const QUAD_T3: [f64; 3] = [0.112701665379258, 0.5, 0.887298334620742];
const QUAD_W3: [f64; 3] = [0.277777777777778, 0.444444444444444, 0.277777777777778];
const QUAD_T4: [f64; 4] = [
    0.069431844202974,
    0.330009478207572,
    0.669990521792428,
    0.930568155797026,
];
const QUAD_W4: [f64; 4] = [
    0.173927422568727,
    0.326072577431273,
    0.326072577431273,
    0.173927422568727,
];

#[derive(Default)]
pub struct CoupledDeck {
    /// Particle-major ascending class order and strict/inclusive CDF indices.
    pub order: Vec<u32>,
    pub lower: Vec<u32>,
    pub upper: Vec<u32>,
    /// The same three, laid out for `equities` on first use.
    blocks: OnceLock<Vec<Block>>,
}

/// Particles `equities` takes side by side.
const LANES: usize = 8;
/// Room for a particle's groups, including the last vector.
const GROUPS: usize = NUM_CLASSES.next_multiple_of(8);

/// `LANES` particles laid out for `equities`. Classes that tie in a particle
/// are one group: of the 169 classes 57 groups are left on average.
#[repr(C, align(64))]
struct Block {
    /// The classes from the weakest up.
    order: [[u8; LANES]; NUM_CLASSES],
    /// Each class's group, counted from the weakest.
    group: Groups,
    /// The place in `order` of each group's last class. Past the last group
    /// the last place again.
    ends: [[u8; GROUPS]; LANES],
    /// Group counts rounded once. Kept sums use fours on all processors.
    fours: [u8; LANES],
    eights: [u8; LANES],
}

/// Store only the layout used by this processor. The scalar reduction takes
/// eight particles for one hand, AVX2 gathers eight hands from each particle.
enum Groups {
    // One little-endian group byte per particle, aligned for a single load.
    ByHand([u64; NUM_CLASSES]),
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    ByParticle([[u8; NUM_CLASSES]; LANES]),
}

/// Align the table, without padding individual small rows.
#[repr(C, align(32))]
struct Aligned<T>(T);

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }
}

impl CoupledDeck {
    pub fn shared() -> Arc<Self> {
        Self::the_shared().clone()
    }

    pub(super) fn the_shared() -> &'static Arc<Self> {
        static TABLE: OnceLock<Arc<CoupledDeck>> = OnceLock::new();
        TABLE.get_or_init(|| Arc::new(Self::build()))
    }

    /// A deck with tables of a test's own.
    #[cfg(all(test, feature = "card"))]
    pub(super) fn with_tables(order: Vec<u32>, lower: Vec<u32>, upper: Vec<u32>) -> Self {
        Self {
            order,
            lower,
            upper,
            ..Default::default()
        }
    }

    fn build() -> Self {
        let mut combos = vec![Vec::new(); NUM_CLASSES];
        for a in 0..52u8 {
            for b in a + 1..52u8 {
                combos[class_index(a / 4, b / 4, a % 4 == b % 4)].push([a, b]);
            }
        }
        let mut rng = Rng(90210);
        let mut out = Self {
            order: Vec::with_capacity(SAMPLES * NUM_CLASSES),
            lower: vec![0; SAMPLES * NUM_CLASSES],
            upper: vec![0; SAMPLES * NUM_CLASSES],
            ..Default::default()
        };
        for sample in 0..SAMPLES {
            let mut deck: [u8; 52] = std::array::from_fn(|i| i as u8);
            for i in (1..52).rev() {
                let j = rng.next() as usize % (i + 1);
                deck.swap(i, j);
            }
            let mut order = [0u64; NUM_CLASSES];
            for h in 0..NUM_CLASSES {
                let c = combos[h][rng.next() as usize % combos[h].len()];
                let mut cards = [c[0], c[1], 0, 0, 0, 0, 0];
                let mut i = 2;
                for &card in &deck {
                    if card != c[0] && card != c[1] {
                        cards[i] = card;
                        i += 1;
                        if i == 7 {
                            break;
                        }
                    }
                }
                // Sort by rank, then class. Every key is unique and compares
                // as one integer, with no second lookup of either rank.
                order[h] = (u64::from(evaluate7(&cards)) << 32) | h as u64;
            }
            order.sort_unstable();
            let mut lo = 0;
            for tied in order.chunk_by(|a, b| a >> 32 == b >> 32) {
                let hi = lo + tied.len();
                for &key in tied {
                    let h = key as u32;
                    out.order.push(h);
                    out.lower[sample * NUM_CLASSES + h as usize] = lo as u32;
                    out.upper[sample * NUM_CLASSES + h as usize] = hi as u32;
                }
                lo = hi;
            }
        }
        out
    }

    /// All hero classes against normalized independent opponent class weights.
    /// Integrating product(less + t*equal) splits any tied pot exactly.
    /// Use the smallest Gauss rule exact for the number of opponents.
    ///
    /// Nearly all of a preflop solve on the CPU is spent here, so this goes
    /// through eight particles at a time in f32, within 1e-6 of the plain f64
    /// pass the tests keep. No fused multiply-add: every processor gets the
    /// same bits.
    pub fn equities(&self, opponents: &[Vec<f32>]) -> [f64; NUM_CLASSES] {
        self.equities_ref(opponents)
    }

    pub(super) fn equities_ref<D: AsRef<[f32]>>(&self, opponents: &[D]) -> [f64; NUM_CLASSES] {
        let mut dists: [&[f32]; 8] = [&[]; 8];
        for (to, from) in dists.iter_mut().zip(opponents) {
            *to = from.as_ref();
        }
        let n = opponents.len();
        assert!(n <= 8, "{n} opponents in one pot");
        let opponents = &dists[..n];
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has AVX2.
            return unsafe { self.equities_avx2(opponents) };
        }
        self.equities_inner::<4>(opponents)
    }

    /// Specialize the prefix row and batch sizes at each opponent count.
    /// Two opponents have a closed form, with no quadrature points.
    #[inline(always)]
    fn equities_inner<const WIDTH: usize>(&self, opponents: &[&[f32]]) -> [f64; NUM_CLASSES] {
        match opponents.len() {
            0 => [1.0; NUM_CLASSES],
            1 => self.sweep::<1, 1, 8, WIDTH, _>(opponents, QUAD_T1, QUAD_W1),
            2 => self.sweep::<2, 2, 8, WIDTH, _>(opponents, [], []),
            3 => self.sweep::<3, 4, 4, WIDTH, _>(opponents, QUAD_T2, QUAD_W2),
            4 => self.sweep::<4, 4, 4, WIDTH, _>(opponents, QUAD_T3, QUAD_W3),
            // Use one four and a single weight on the four-wide path.
            // AVX2 loads a whole eight for the same five opponents.
            5 if WIDTH == 4 => self.sweep::<5, 5, 4, WIDTH, _>(opponents, QUAD_T3, QUAD_W3),
            5 => self.sweep::<5, 8, 4, WIDTH, _>(opponents, QUAD_T3, QUAD_W3),
            6 => self.sweep::<6, 8, 4, WIDTH, _>(opponents, QUAD_T4, QUAD_W4),
            7 => self.sweep::<7, 8, 4, WIDTH, _>(opponents, QUAD_T4, QUAD_W4),
            8 => self.sweep::<8, 8, 4, WIDTH, _>(opponents, QUAD_T, QUAD_W),
            _ => unreachable!(),
        }
    }

    fn blocks(&self) -> &[Block] {
        self.blocks.get_or_init(|| {
            (0..SAMPLES / LANES)
                .map(|b| {
                    let mut order = [[0; LANES]; NUM_CLASSES];
                    let mut group = [[0; LANES]; NUM_CLASSES];
                    let mut ends = [[NUM_CLASSES as u8 - 1; GROUPS]; LANES];
                    let mut groups = [0; LANES];
                    for l in 0..LANES {
                        let base = (b * LANES + l) * NUM_CLASSES;
                        for (i, row) in order.iter_mut().enumerate() {
                            let h = self.order[base + i] as usize;
                            row[l] = h as u8;
                            group[h][l] = groups[l];
                            if self.upper[base + h] as usize == i + 1 {
                                ends[l][groups[l] as usize] = i as u8;
                                groups[l] += 1;
                            }
                        }
                    }
                    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                    let group = if std::is_x86_feature_detected!("avx2") {
                        Groups::ByParticle(std::array::from_fn(|l| group.map(|row| row[l])))
                    } else {
                        Groups::ByHand(group.map(u64::from_le_bytes))
                    };
                    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
                    let group = Groups::ByHand(group.map(u64::from_le_bytes));
                    Block {
                        order,
                        group,
                        ends,
                        fours: groups.map(|n| n.next_multiple_of(4)),
                        eights: groups.map(|n| n.next_multiple_of(8)),
                    }
                })
                .collect()
        })
    }

    /// N opponents occupy R adjacent floats per class. Take P particles at a
    /// time so the prefix table fits in 8, 16 or 32 KiB. WIDTH independent
    /// groups share the same Q-point rule, including at the padded tail.
    // Debug builds otherwise reserve every specialization's scratch space.
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn sweep<const N: usize, const R: usize, const P: usize, const WIDTH: usize, const Q: usize>(
        &self,
        opponents: &[&[f32]],
        points: [f64; Q],
        coeffs: [f64; Q],
    ) -> [f64; NUM_CLASSES] {
        const {
            assert!(matches!(P, 4 | 8) && LANES == 8 && N <= R && P * R <= 32);
            assert!((N == 2) == (Q == 0));
        }
        let (points, coeffs) = (points.map(|t| t as f32), coeffs.map(|w| w as f32));
        let mut weights = Aligned([[0f32; R]; 256]);
        for (q, dist) in opponents.iter().enumerate() {
            for (row, &x) in weights.0.iter_mut().zip(&dist[..NUM_CLASSES]) {
                row[q] = x;
            }
        }
        let mut sums = [0f64; NUM_CLASSES];
        let mut below = Aligned([[[0f32; R]; P]; 256]);
        let mut cdf = [const { Aligned([0f32; GROUPS + 1]) }; N];
        let mut shares = [[0f32; 256]; LANES];
        for block in self.blocks() {
            for (batch, rows) in shares.as_chunks_mut::<P>().0.iter_mut().enumerate() {
                // Sum every weight in order, including all members of a tie.
                // Only independent particles and opponents run in parallel.
                let mut sum = [[0f32; R]; P];
                for (order, to) in block.order.iter().zip(&mut below.0) {
                    let order = &order.as_chunks::<P>().0[batch];
                    for (k, &four) in order.as_chunks::<4>().0.iter().enumerate() {
                        let four = u32::from_le_bytes(four);
                        for i in 0..4 {
                            let l = k * 4 + i;
                            let row = &weights.0[(four >> (8 * i)) as usize & 255];
                            sum[l] = std::array::from_fn(|q| sum[l][q] + row[q]);
                        }
                    }
                    *to = sum;
                }
                for (l, shares) in rows.iter_mut().enumerate() {
                    let particle = batch * P + l;
                    let groups = block.count::<WIDTH>(particle);
                    let ends = &block.ends[particle][..groups];
                    // With up to five opponents SSE2 can use each group
                    // endpoint as soon as it is read.
                    #[cfg(target_arch = "x86_64")]
                    if WIDTH == 4 && N <= 5 {
                        price_four::<N, Q>(ends, shares, points, coeffs, |ends| {
                            let rows = ends.map(|end| &below.0[end as usize][l]);
                            let four = turn(rows, 0);
                            std::array::from_fn(|q| {
                                if q < 4 {
                                    four[q]
                                } else {
                                    rows.map(|row| row[q])
                                }
                            })
                        });
                        continue;
                    }
                    // For larger rules keep the endpoints contiguous by
                    // opponent. Group g uses cdf[g] below and cdf[g+1] up to
                    // and including its ties.
                    for (four, ends) in ends.as_chunks::<4>().0.iter().enumerate() {
                        let rows = ends.map(|end| &below.0[end as usize][l]);
                        for (t, chunk) in cdf.chunks_mut(4).enumerate() {
                            let turned = turn(rows, t);
                            for (row, values) in chunk.iter_mut().zip(turned) {
                                row.0[4 * four + 1..][..4].copy_from_slice(&values);
                            }
                        }
                    }
                    let out = &mut shares[..groups];
                    if N == 2 {
                        for (g, to) in out.iter_mut().enumerate() {
                            *to = two_opponents(
                                [cdf[0].0[g], cdf[1].0[g]],
                                [cdf[0].0[g + 1], cdf[1].0[g + 1]],
                            );
                        }
                    } else {
                        for (g, to) in out.as_chunks_mut::<WIDTH>().0.iter_mut().enumerate() {
                            let rows = cdf.iter().map(|row| {
                                (
                                    row.0.as_chunks::<WIDTH>().0[g],
                                    row.0[1..].as_chunks::<WIDTH>().0[g],
                                )
                            });
                            *to = integrate(points, coeffs, rows);
                        }
                    }
                }
            }
            block.hand_out(&shares, &mut sums);
        }
        sums.map(|x| x / SAMPLES as f64)
    }

    /// What an opponent's weights add up to: in every particle a 0, then the weight
    /// up to the end of each group. That is more than half of the work of `equities`,
    /// so a caller whose ranges come back keeps it for `equities_from`.
    pub(super) fn add_up(&self, range: &[f32; NUM_CLASSES], sums: &mut Vec<f32>) {
        let mut weights = [0f32; 256];
        weights[..NUM_CLASSES].copy_from_slice(range);
        let mut below = [[0f32; LANES]; 256];
        sums.clear();
        for block in self.blocks() {
            let mut sum = [0f32; LANES];
            for (order, below) in block.order.iter().zip(&mut below) {
                for (sum, &class) in sum.iter_mut().zip(order) {
                    *sum += weights[class as usize];
                }
                *below = sum;
            }
            for l in 0..LANES {
                let ends = &block.ends[l][..block.count::<4>(l)];
                sums.push(0.0);
                sums.extend(ends.iter().map(|&end| below[end as usize][l]));
            }
        }
    }

    /// `equities` against two to eight opponents with these sums, to the last bit.
    pub(super) fn equities_from(&self, sums: &[&[f32]]) -> [f64; NUM_CLASSES] {
        match sums.len() {
            2 => self.walk(sums, two_opponents),
            3 => self.walk(sums, rule::<3, 2>(QUAD_T2, QUAD_W2)),
            4 => self.walk(sums, rule::<4, 3>(QUAD_T3, QUAD_W3)),
            5 => self.walk(sums, rule::<5, 3>(QUAD_T3, QUAD_W3)),
            6 => self.walk(sums, rule::<6, 4>(QUAD_T4, QUAD_W4)),
            7 => self.walk(sums, rule::<7, 4>(QUAD_T4, QUAD_W4)),
            8 => self.walk(sums, rule::<8, 5>(QUAD_T, QUAD_W)),
            n => panic!("{n} opponents in one pot"),
        }
    }

    #[inline(always)]
    fn walk<const N: usize>(
        &self,
        sums: &[&[f32]],
        share: impl Fn([f32; N], [f32; N]) -> f32,
    ) -> [f64; NUM_CLASSES] {
        let mut sums: [&[f32]; N] = std::array::from_fn(|q| sums[q]);
        let mut out = [0f64; NUM_CLASSES];
        let mut shares = [[0f32; 256]; LANES];
        for block in self.blocks() {
            for (l, shares) in shares.iter_mut().enumerate() {
                let groups = block.count::<4>(l);
                let its = sums.map(|sums| &sums[..groups + 1]);
                for (g, to) in shares[..groups].iter_mut().enumerate() {
                    *to = share(
                        std::array::from_fn(|q| its[q][g]),
                        std::array::from_fn(|q| its[q][g + 1]),
                    );
                }
                sums = sums.map(|sums| &sums[groups + 1..]);
            }
            block.hand_out(&shares, &mut out);
        }
        out.map(|x| x / SAMPLES as f64)
    }
}

impl Block {
    #[inline(always)]
    fn count<const WIDTH: usize>(&self, lane: usize) -> usize {
        const { assert!(WIDTH == 4 || WIDTH == 8) }
        let groups = if WIDTH == 4 {
            self.fours[lane]
        } else {
            self.eights[lane]
        };
        (groups as usize).min(GROUPS)
    }

    /// Every class gets the share of its group, all particles at once.
    #[inline(always)]
    fn hand_out(&self, shares: &[[f32; 256]; LANES], out: &mut [f64; NUM_CLASSES]) {
        let groups = match &self.group {
            Groups::ByHand(groups) => groups,
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            Groups::ByParticle(groups) => {
                // SAFETY: blocks() builds this layout only after detecting AVX2.
                return unsafe { avx2::hand_out(groups, shares, out) };
            }
        };
        // Two independent hands let the processor overlap the indexed
        // loads without changing a single addition within either hand.
        const { assert!(NUM_CLASSES % 2 == 1) }
        let total = |group: u64| sum_eight(|l| shares[l][(group >> (8 * l)) as usize & 255]) as f64;
        let (chunks, last) = out.as_chunks_mut::<2>();
        for (hand, g) in chunks.iter_mut().zip(groups.as_chunks::<2>().0) {
            hand[0] += total(g[0]);
            hand[1] += total(g[1]);
        }
        last[0] += total(groups[NUM_CLASSES - 1]);
    }
}

#[inline(always)]
fn sum_eight(v: impl Fn(usize) -> f32) -> f32 {
    let (a, b) = ((v(0) + v(1)) + (v(2) + v(3)), (v(4) + v(5)) + (v(6) + v(7)));
    a + b
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod avx2 {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    use super::*;

    impl CoupledDeck {
        #[target_feature(enable = "avx2")]
        pub(super) unsafe fn equities_avx2(&self, opponents: &[&[f32]]) -> [f64; NUM_CLASSES] {
            match opponents.len() {
                1 => self.small_sweep::<1>(opponents, rule(QUAD_T1, QUAD_W1)),
                2 => self.small_sweep::<2>(opponents, two_opponents),
                _ => self.equities_inner::<8>(opponents),
            }
        }

        /// For one or two opponents pack just their weights. Each prefix
        /// table now takes 8 or 16 KiB and a row fits one or two registers.
        #[target_feature(enable = "avx2")]
        unsafe fn small_sweep<const N: usize>(
            &self,
            opponents: &[&[f32]],
            share: impl Fn([f32; N], [f32; N]) -> f32,
        ) -> [f64; NUM_CLASSES] {
            let mut weights = Aligned([[[0f32; N]; 1]; 256]);
            for (q, dist) in opponents.iter().enumerate() {
                for (row, &x) in weights.0.iter_mut().zip(&dist[..NUM_CLASSES]) {
                    row[0][q] = x;
                }
            }
            let mut sums = [0f64; NUM_CLASSES];
            let mut below = Aligned([[[0f32; N]; LANES]; 256]);
            let mut shares = [[0f32; 256]; LANES];
            for block in self.blocks() {
                let mut sum = [_mm256_setzero_ps(); N];
                for (order, to) in block.order.iter().zip(&mut below.0) {
                    let row = gather(&weights.0, 0, order);
                    let (eights, _) = to.as_flattened_mut().as_chunks_mut::<8>();
                    for (k, eight) in eights.iter_mut().enumerate() {
                        sum[k] = _mm256_add_ps(sum[k], row[k]);
                        // SAFETY: a full eight, at a multiple of 32 bytes in Aligned.
                        _mm256_store_ps(eight.as_mut_ptr(), sum[k]);
                    }
                }
                for (l, shares) in shares.iter_mut().enumerate() {
                    let groups = block.count::<8>(l);
                    let ends = block.ends[l][..groups].as_chunks::<8>().0;
                    let mut prev = [_mm256_setzero_ps(); N];
                    let output = shares.as_chunks_mut::<8>().0;
                    for (ends, prices) in ends.iter().zip(output) {
                        let mut row = gather(&below.0, l, ends);
                        if N == 2 {
                            // Separate the pairs. The shuffles take even/odd
                            // floats within each half; swap the middle two
                            // pairs to put the eight groups back in order.
                            let (a, b) = (row[0], row[1]);
                            let reorder = |x| {
                                _mm256_castpd_ps(_mm256_permute4x64_pd::<0xd8>(_mm256_castps_pd(x)))
                            };
                            row[0] = reorder(_mm256_shuffle_ps::<0x88>(a, b));
                            row[1] = reorder(_mm256_shuffle_ps::<0xdd>(a, b));
                        }
                        // The previous group's inclusive weight is this
                        // group's strict weight. Shift in the last value
                        // from the previous eight, starting with zero.
                        let less: [_; N] = std::array::from_fn(|q| {
                            let lower = _mm256_permute2f128_ps::<0x21>(prev[q], row[q]);
                            _mm256_castsi256_ps(_mm256_alignr_epi8::<12>(
                                _mm256_castps_si256(row[q]),
                                _mm256_castps_si256(lower),
                            ))
                        });
                        prev = row;
                        // SAFETY: each register contains eight initialized
                        // floats. Keep the same share formula as the sweep.
                        let lanes = |v| std::mem::transmute::<__m256, [f32; 8]>(v);
                        let (less, upto) = (less.map(lanes), row.map(lanes));
                        for (i, to) in prices.iter_mut().enumerate() {
                            *to = share(less.map(|v| v[i]), upto.map(|v| v[i]));
                        }
                    }
                }
                block.hand_out(&shares, &mut sums);
            }
            sums.map(|x| x / SAMPLES as f64)
        }
    }

    /// Eight weights (or pairs) from a single column of a 256-row table.
    /// The weights have one column; prefixes have one per particle.
    #[target_feature(enable = "avx2")]
    #[inline]
    unsafe fn gather<const N: usize, const C: usize>(
        table: &[[[f32; N]; C]; 256],
        column: usize,
        indices: &[u8; LANES],
    ) -> [__m256; N] {
        const { assert!(LANES == 8 && (C == 1 || C == 8) && (N == 1 || N == 2)) }
        assert!(column < C);
        // SAFETY: each widened byte indexes a row, so index*C + column
        // is below 256*C. Each element there is exactly 4 or 8 bytes. Read
        // all eight index bytes at once or as two unaligned groups of four.
        let base = table.as_flattened().as_ptr().add(column);
        let mut row = [_mm256_setzero_ps(); N];
        if N == 1 {
            let mut i = _mm256_cvtepu8_epi32(_mm_loadl_epi64(indices.as_ptr().cast()));
            if C == 8 {
                i = _mm256_slli_epi32::<3>(i);
            }
            row[0] = _mm256_i32gather_ps::<4>(base.cast(), i);
        } else {
            for (k, out) in row.iter_mut().enumerate() {
                let mut i = _mm_cvtepu8_epi32(_mm_loadu_si32(indices.as_ptr().add(4 * k).cast()));
                if C == 8 {
                    i = _mm_slli_epi32::<3>(i);
                }
                *out = _mm256_castsi256_ps(_mm256_i32gather_epi64::<8>(base.cast(), i));
            }
        }
        row
    }

    /// Eight hero hands per vector. Use exactly sum_eight's pairs, widen
    /// only their final sum, then add it to the previous blocks in f64.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn hand_out(
        groups: &[[u8; NUM_CLASSES]; LANES],
        shares: &[[f32; 256]; LANES],
        out: &mut [f64; NUM_CLASSES],
    ) {
        const { assert!(NUM_CLASSES % 8 == 1) }
        let (blocks, last) = out.as_chunks_mut::<8>();
        for (k, block) in blocks.iter_mut().enumerate() {
            let v = |l: usize| {
                // SAFETY: a complete block has eight group bytes in every
                // particle. Every byte indexes one of its 256 initialized shares.
                let ptr = groups[l].as_ptr().add(8 * k);
                let index = _mm256_cvtepu8_epi32(_mm_loadl_epi64(ptr.cast()));
                _mm256_i32gather_ps::<4>(shares[l].as_ptr(), index)
            };
            let a = _mm256_add_ps(_mm256_add_ps(v(0), v(1)), _mm256_add_ps(v(2), v(3)));
            let b = _mm256_add_ps(_mm256_add_ps(v(4), v(5)), _mm256_add_ps(v(6), v(7)));
            let total = _mm256_add_ps(a, b);
            let halves = [
                _mm256_castps256_ps128(total),
                _mm256_extractf128_ps::<1>(total),
            ];
            for (half, values) in block.as_chunks_mut::<4>().0.iter_mut().zip(halves) {
                // SAFETY: exactly four doubles, with no alignment requirement.
                let ptr = half.as_mut_ptr();
                _mm256_storeu_pd(
                    ptr,
                    _mm256_add_pd(_mm256_loadu_pd(ptr), _mm256_cvtps_pd(values)),
                );
            }
        }
        last[0] += sum_eight(|l| shares[l][groups[l][NUM_CLASSES - 1] as usize]) as f64;
    }
}

/// Four consecutive groups, one register of cumulative weights per opponent.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn price_four<const N: usize, const Q: usize>(
    ends: &[u8],
    shares: &mut [f32; 256],
    points: [f32; Q],
    weights: [f32; Q],
    get: impl Fn([u8; 4]) -> [[f32; 4]; N],
) {
    use std::arch::x86_64::*;
    // SAFETY: x86-64 includes SSE2. Each input and output is four floats.
    unsafe {
        let mut prev = [_mm_setzero_ps(); N];
        for (ends, to) in ends
            .as_chunks::<4>()
            .0
            .iter()
            .zip(shares.as_chunks_mut::<4>().0)
        {
            let upto = get(*ends).map(|row| _mm_loadu_ps(row.as_ptr()));
            // Slide in the preceding endpoint. The first shuffle pairs
            // prev[3] with upto[0], the second appends upto[1] and upto[2].
            let less: [_; N] = std::array::from_fn(|q| {
                let first = _mm_shuffle_ps::<0x0f>(prev[q], upto[q]);
                _mm_shuffle_ps::<0x98>(first, upto[q])
            });
            prev = upto;
            // Same expressions as two_opponents and integrate, four at once.
            let value = if N == 2 {
                let a = _mm_mul_ps(_mm_set1_ps(0.25), _mm_add_ps(less[0], upto[0]));
                let b = _mm_mul_ps(_mm_set1_ps(1.0 / 12.0), _mm_sub_ps(upto[0], less[0]));
                _mm_add_ps(
                    _mm_mul_ps(a, _mm_add_ps(less[1], upto[1])),
                    _mm_mul_ps(b, _mm_sub_ps(upto[1], less[1])),
                )
            } else {
                let mut sum = _mm_setzero_ps();
                for (t, w) in points.into_iter().zip(weights) {
                    let mut product = _mm_set1_ps(w);
                    for q in 0..N {
                        let equal = _mm_sub_ps(upto[q], less[q]);
                        let x = _mm_add_ps(less[q], _mm_mul_ps(_mm_set1_ps(t), equal));
                        product = _mm_mul_ps(product, x);
                    }
                    sum = _mm_add_ps(sum, product);
                }
                sum
            };
            _mm_storeu_ps(to.as_mut_ptr(), value);
        }
    }
}

/// Four consecutive endpoints turned into columns for up to four opponents.
#[inline(always)]
fn turn<const R: usize>(rows: [&[f32; R]; 4], t: usize) -> [[f32; 4]; 4] {
    // A partial four at the end of a compact row has no padding to load.
    if t >= R / 4 {
        return std::array::from_fn(|q| {
            let i = t * 4 + q;
            if i < R {
                rows.map(|row| row[i])
            } else {
                [0.0; 4]
            }
        });
    }
    let rows = rows.map(|row| &row.as_chunks::<4>().0[t]);
    #[cfg(target_arch = "aarch64")]
    // SAFETY: every aarch64 processor has NEON, and each row is four floats.
    unsafe {
        use std::arch::aarch64::*;
        let [a, b, c, d] = rows.map(|r| vld1q_f32(r.as_ptr()));
        let pair = |x, y| vreinterpretq_f64_f32(vzip1q_f32(x, y));
        let rest = |x, y| vreinterpretq_f64_f32(vzip2q_f32(x, y));
        let (p, q, r, s) = (pair(a, b), pair(c, d), rest(a, b), rest(c, d));
        std::mem::transmute([
            vzip1q_f64(p, q),
            vzip2q_f64(p, q),
            vzip1q_f64(r, s),
            vzip2q_f64(r, s),
        ])
    }
    #[cfg(target_arch = "x86_64")]
    // SAFETY: every x86-64 processor has SSE, and each row is four floats.
    unsafe {
        use std::arch::x86_64::*;
        let [mut a, mut b, mut c, mut d] = rows.map(|r| _mm_loadu_ps(r.as_ptr()));
        _MM_TRANSPOSE4_PS(&mut a, &mut b, &mut c, &mut d);
        std::mem::transmute([a, b, c, d])
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    std::array::from_fn(|q| rows.map(|r| r[q]))
}

/// For one or several consecutive groups, keep one product per quadrature
/// point. Visit opponents in order, then add the products in point order.
#[inline(always)]
fn integrate<const WIDTH: usize, const Q: usize>(
    points: [f32; Q],
    weights: [f32; Q],
    rows: impl Iterator<Item = ([f32; WIDTH], [f32; WIDTH])>,
) -> [f32; WIDTH] {
    let mut products = weights.map(|w| [w; WIDTH]);
    for (less, upto) in rows {
        let equal: [_; WIDTH] = std::array::from_fn(|i| upto[i] - less[i]);
        for (product, t) in products.iter_mut().zip(points) {
            for i in 0..WIDTH {
                product[i] *= less[i] + t * equal[i];
            }
        }
    }
    let mut sum = [0.0; WIDTH];
    for product in products {
        for i in 0..WIDTH {
            sum[i] += product[i];
        }
    }
    sum
}

/// The integral of product(less + t*equal) by a Gauss rule.
#[inline(always)]
fn rule<const N: usize, const Q: usize>(
    points: [f64; Q],
    weights: [f64; Q],
) -> impl Fn([f32; N], [f32; N]) -> f32 {
    let (points, weights) = (points.map(|t| t as f32), weights.map(|w| w as f32));
    move |less, upto| {
        let rows = less.into_iter().zip(upto).map(|(a, b)| ([a], [b]));
        integrate(points, weights, rows)[0]
    }
}

/// The same integral for two opponents, worked out: a pot three players see
/// is the most common one.
#[inline(always)]
fn two_opponents(less: [f32; 2], upto: [f32; 2]) -> f32 {
    0.25 * (less[0] + upto[0]) * (less[1] + upto[1])
        + (1.0 / 12.0) * (upto[0] - less[0]) * (upto[1] - less[1])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preflop::{
        equity::{class_prob, EquityTable},
        PreflopConfig, PreflopSolver,
    };

    impl CoupledDeck {
        /// All hero classes against normalized independent opponent class weights.
        /// Integrating product(less + t*equal) splits any tied pot exactly. Five
        /// Gauss points integrate degree <=8 (up to nine seats), without sampling
        /// ties. In f64 and one class at a time: the yardstick for `equities`.
        fn old_five_point_equities(&self, opponents: &[Vec<f32>]) -> [f64; NUM_CLASSES] {
            assert!(opponents.len() <= 8);
            let mut sums = [0.0; NUM_CLASSES];
            let mut cdfs = [[0.0f64; NUM_CLASSES + 1]; 8];
            for sample in 0..SAMPLES {
                let base = sample * NUM_CLASSES;
                for (q, dist) in opponents.iter().enumerate() {
                    for i in 0..NUM_CLASSES {
                        cdfs[q][i + 1] = cdfs[q][i] + dist[self.order[base + i] as usize] as f64;
                    }
                }
                for h in 0..NUM_CLASSES {
                    let lo = self.lower[base + h] as usize;
                    let hi = self.upper[base + h] as usize;
                    let mut values = [1.0; 5];
                    for cdf in &cdfs[..opponents.len()] {
                        let less = cdf[lo];
                        let equal = cdf[hi] - less;
                        for k in 0..5 {
                            values[k] *= less + QUAD_T[k] * equal;
                        }
                    }
                    sums[h] += values.iter().zip(QUAD_W).map(|(v, w)| v * w).sum::<f64>();
                }
            }
            for x in &mut sums {
                *x /= SAMPLES as f64;
            }
            sums
        }
    }

    fn assert_rule_matches_old(table: &CoupledDeck, opponents: &[Vec<f32>], label: &str) {
        let actual = table.equities(opponents);
        let expected = table.old_five_point_equities(opponents);
        for h in 0..NUM_CLASSES {
            assert!(
                actual[h].is_finite() && (actual[h] - expected[h]).abs() < 1e-6,
                "{label}, opponents {}, hand {h}: {} vs {}",
                opponents.len(),
                actual[h],
                expected[h]
            );
        }
    }

    // Exact dyadic normalization avoids f32 normalization error obscuring the
    // quadrature comparison. Every dense hand has positive probability.
    fn quadrature_test_range(q: usize, sparse: bool) -> Vec<f32> {
        let mut dist = vec![0.0; NUM_CLASSES];
        if sparse {
            dist[(q * 17) % NUM_CLASSES] = 0.5;
            dist[(q * 17 + 53) % NUM_CLASSES] = 0.25;
            dist[(q * 17 + 107) % NUM_CLASSES] = 0.25;
        } else {
            for i in 0..NUM_CLASSES {
                dist[(i + q * 17) % NUM_CLASSES] = if i < 87 { 2.0 / 256.0 } else { 1.0 / 256.0 };
            }
        }
        dist
    }

    /// Exercise the four-group implementation even on machines with AVX2.
    /// Supply the same block data in the fallback's hand-major layout.
    #[test]
    fn four_wide_sweep_matches_dispatch_to_the_bit() {
        let table = CoupledDeck::shared();
        let portable = CoupledDeck::default();
        portable.blocks.get_or_init(|| {
            table
                .blocks()
                .iter()
                .map(|block| {
                    let group = match &block.group {
                        Groups::ByHand(group) => *group,
                        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                        Groups::ByParticle(group) => std::array::from_fn(|h| {
                            u64::from_le_bytes(std::array::from_fn(|l| group[l][h]))
                        }),
                    };
                    Block {
                        group: Groups::ByHand(group),
                        ..*block
                    }
                })
                .collect()
        });
        for n in 0..=8 {
            for stride in [1, 7, 169] {
                let opponents: Vec<Vec<f32>> = (0..n)
                    .map(|q| {
                        let mut row: Vec<_> = (0..NUM_CLASSES)
                            .map(|h| {
                                if (h + q) % stride == 0 {
                                    ((h * 11 + q) % 97 + 1) as f32
                                } else {
                                    0.0
                                }
                            })
                            .collect();
                        let total: f32 = row.iter().sum();
                        row.iter_mut().for_each(|v| *v /= total);
                        row
                    })
                    .collect();
                let refs: Vec<_> = opponents.iter().map(Vec::as_slice).collect();
                assert_eq!(
                    portable.equities_inner::<4>(&refs).map(f64::to_bits),
                    table.equities(&opponents).map(f64::to_bits),
                    "{n} opponents, stride {stride}"
                );
            }
        }
    }

    #[test]
    fn smallest_quadrature_matches_original_five_points_for_all_counts() {
        let table = CoupledDeck::shared();
        for n in 0..=8 {
            for sparse in [false, true] {
                let opponents: Vec<Vec<f32>> =
                    (0..n).map(|q| quadrature_test_range(q, sparse)).collect();
                assert_rule_matches_old(
                    &table,
                    &opponents,
                    if sparse { "sparse" } else { "dense" },
                );
            }
            // Every opponent holds the same class; its corresponding hero
            // class ties on every particle and must receive 1/(n+1).
            let mut same = vec![0.0; NUM_CLASSES];
            same[168] = 1.0;
            let opponents = vec![same; n];
            assert_rule_matches_old(&table, &opponents, "same-class ties");
            assert!((table.equities(&opponents)[168] - 1.0 / (n + 1) as f64).abs() < 1e-6);
        }
    }

    #[test]
    fn smallest_quadrature_handles_all_tied_and_grouped_rank_particles() {
        // Synthetic rank tables isolate tie splitting from card generation.
        // Keep all 1024 particles and all169 hero classes; do not use a reduced
        // sample test that might conceal a final averaging regression.
        for group_width in [NUM_CLASSES, 13] {
            let mut table = CoupledDeck::default();
            for _ in 0..SAMPLES {
                for h in 0..NUM_CLASSES {
                    table.order.push(h as u32);
                    table.lower.push((h / group_width * group_width) as u32);
                    table
                        .upper
                        .push(((h / group_width + 1) * group_width).min(NUM_CLASSES) as u32);
                }
            }
            for n in 0..=8 {
                let opponents: Vec<Vec<f32>> = (0..n)
                    .map(|q| quadrature_test_range(q, q % 2 == 0))
                    .collect();
                assert_rule_matches_old(&table, &opponents, "synthetic tie groups");
                if group_width == NUM_CLASSES {
                    let expected = 1.0 / (n + 1) as f64;
                    assert!(table
                        .equities(&opponents)
                        .iter()
                        .all(|&x| (x - expected).abs() < 1e-6));
                }
            }
        }
    }

    #[test]
    fn eight_decks_at_a_time_match_one_class_at_a_time_on_lumpy_ranges() {
        let table = CoupledDeck::shared();
        for n in 1..=8 {
            for seed in 0..4 {
                // a third of the classes missing, the rest anything up to
                // forty times as heavy as another
                let opponents: Vec<Vec<f32>> = (0..n)
                    .map(|q| {
                        let raw: Vec<f32> = (0..NUM_CLASSES)
                            .map(|h| match (h * 31 + q * 57 + seed * 101) % 61 {
                                x if x < 20 => 0.0,
                                x => (x - 19) as f32,
                            })
                            .collect();
                        let total: f32 = raw.iter().sum();
                        raw.iter().map(|x| x / total).collect()
                    })
                    .collect();
                assert_rule_matches_old(&table, &opponents, "lumpy");
            }
        }
    }

    #[test]
    fn coupled_payoffs_flow_through_cfr_and_charge_rake_once() {
        let cfg = PreflopConfig {
            bb_ante: 0.0,
            splash: 0.0,
            side_game: None,
            leaf_net: None,
            leaf_net_3p: None,
            leaf_net_icm: None,
            card_removal: false,
            limper_extra: 0.0,
            caller_extra: 0.0,
            raise_mults_oop: None,
            fourbet_mults_oop: None,
            utg_straddle: false,
            straddle: None,
            positions: vec!["BTN".into(), "SB".into(), "BB".into()],
            stack: 4.0,
            stacks: None,
            posts: vec![0.0, 0.5, 1.0],
            ante: 0.0,
            limp: true,
            open_raises: vec![],
            raise_mults: vec![],
            max_raises: 1,
            add_allin: true,
            allin_threshold: 0.85,
            rake_pct: 5.0,
            rake_cap: 1.0,
            no_flop_no_drop: true,
            rake_threebet: false,
            realization: "raw".into(),
            call_only_seats: vec![],
            no_cold_call_seats: vec![],
            no_limp_seats: vec![],
            open_raises_by_seat: None,
            fourbet_mults: None,
            fourbet_mults_by_seat: None,
            raise_mults_by_seat: None,
            icm: None,
        };
        let mut s = PreflopSolver::new(cfg, Arc::new(EquityTable::build(8))).unwrap();
        assert_eq!(s.multiway_equity_model(), MODEL);
        let weights: Vec<Vec<f32>> = (0..3)
            .map(|p| {
                (0..169)
                    .map(|h| class_prob(h) * ((h + p * 17) % 23 + 1) as f32 / 25.0)
                    .collect()
            })
            .collect();
        let probability: f64 = weights
            .iter()
            .map(|w| w.iter().sum::<f32>() as f64)
            .product();
        for (node, nd) in
            s.nodes.iter().enumerate().filter(|(_, nd)| {
                nd.kind == super::super::KIND_POT_SHARE && nd.live.count_ones() == 3
            })
        {
            let mut total = 0.0;
            for p in 0..3 {
                let mut values = [0.0; 169];
                s.terminal_value(node, p, &weights, &mut values);
                total += values
                    .iter()
                    .zip(&weights[p])
                    .map(|(v, w)| *v as f64 * *w as f64)
                    .sum::<f64>();
            }
            assert!(
                (total + probability * s.rake_of(nd.pot)).abs() < 1e-6,
                "{total}"
            );
        }
        for _ in 0..30 {
            s.iterate();
        }
        assert!(s.set_multiway_equity_model("legacy_product").is_err());
        let evs = s.evs();
        assert!(evs.iter().all(|v| v.is_finite()));
        assert!(evs.iter().sum::<f64>() <= 1e-5);
        assert!(s.br_gaps().iter().all(|g| g.is_finite() && *g >= -1e-6));
    }

    #[test]
    fn joint_pot_conservation_and_ties() {
        let table = CoupledDeck::shared();
        for n in [3, 4, 9] {
            let weights: Vec<Vec<f32>> = (0..n)
                .map(|p| {
                    let mut w: Vec<f32> = (0..NUM_CLASSES)
                        .map(|h| ((h * (p + 3) + 17) % 59) as f32)
                        .collect();
                    let total: f32 = w.iter().sum();
                    for x in &mut w {
                        *x /= total;
                    }
                    w
                })
                .collect();
            let pot: f64 = (0..n)
                .map(|p| {
                    let others = weights
                        .iter()
                        .enumerate()
                        .filter(|(q, _)| *q != p)
                        .map(|(_, w)| w.clone())
                        .collect::<Vec<_>>();
                    table
                        .equities(&others)
                        .iter()
                        .zip(&weights[p])
                        .map(|(e, w)| e * *w as f64)
                        .sum::<f64>()
                })
                .sum();
            assert!((pot - 1.0).abs() < 1e-6, "{n} players: {pot}");
            let mut same = vec![0.0; NUM_CLASSES];
            same[168] = 1.0;
            assert!((table.equities(&vec![same; n - 1])[168] - 1.0 / n as f64).abs() < 1e-6);
        }
    }
}

#[cfg(all(test, feature = "preflop-research"))]
mod sampled_rank_inventory {
    use std::collections::BTreeSet;

    use super::*;
    fn count(keys: &[(u32, u32)], width: usize) -> usize {
        keys.chunks(width)
            .map(|chunk| chunk.iter().copied().collect::<BTreeSet<_>>().len())
            .sum()
    }
    #[test]
    #[ignore = "D13 immutable sampled-rank export"]
    fn export_fixed_rank_groups() {
        let distinct: Vec<_> = (0..169).map(|i| (i, i + 1)).collect();
        assert_eq!(count(&distinct, 169), 169);
        assert_eq!(count(&distinct, 32), 169);
        let equal = vec![(0, 169); 169];
        assert_eq!(count(&equal, 169), 1);
        assert_eq!(count(&equal, 32), 6);
        let boundary: Vec<_> = (0..169)
            .map(|i| {
                if (30..35).contains(&i) {
                    (30, 35)
                } else {
                    (i, i + 1)
                }
            })
            .collect();
        assert_eq!(count(&boundary, 169), 165);
        assert_eq!(count(&boundary, 32), 166);
        let deck = CoupledDeck::shared();
        let mut rows = Vec::new();
        for sample in 0..SAMPLES {
            let base = sample * NUM_CLASSES;
            let order = &deck.order[base..base + NUM_CLASSES];
            assert_eq!(
                order.iter().copied().collect::<BTreeSet<_>>(),
                (0..169).collect()
            );
            let keys: Vec<_> = (0..NUM_CLASSES)
                .map(|h| (deck.lower[base + h], deck.upper[base + h]))
                .collect();
            let mut at = 0usize;
            while at < NUM_CLASSES {
                let h = order[at] as usize;
                let (lo, hi) = keys[h];
                assert_eq!(lo as usize, at);
                assert!(hi > lo && hi <= 169);
                for &h in &order[lo as usize..hi as usize] {
                    assert_eq!(keys[h as usize], (lo, hi));
                }
                at = hi as usize;
            }
            rows.push(serde_json::json!({"sample":sample,"global_groups":count(&keys,169),"warp_groups":count(&keys,32)}));
        }
        let path = std::env::var("PREFLOP_GPU_RANK_INVENTORY_OUTPUT").unwrap();
        assert!(!std::path::Path::new(&path).exists());
        let out = serde_json::json!({"model":MODEL,"samples":SAMPLES,"classes":NUM_CLASSES,
            "order":deck.order,"lower":deck.lower,"upper":deck.upper,"rows":rows});
        std::fs::write(&path, serde_json::to_vec(&out).unwrap()).unwrap();
        println!("D13 static table exported: {path}");
    }
}
