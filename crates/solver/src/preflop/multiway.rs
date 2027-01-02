//! A fixed, pot-conserving latent showdown game for 3+ live players.
//!
//! Classes share a random deck ordering, but each removes its own sampled hole
//! cards before taking the board. This couples hand strengths without the old
//! independent heads-up product. It is NOT exact compatible-card dealing:
//! overlapping narrow ranges remain a material source of card-removal error.
use std::sync::{Arc, OnceLock};

use super::{
    equity::{class_index, NUM_CLASSES},
    pots::Laid,
    sample_share::Run,
};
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
pub(super) const QUAD_T2: [f64; 2] = [0.211324865405187, 0.788675134594813];
pub(super) const QUAD_W2: [f64; 2] = [0.5, 0.5];
pub(super) const QUAD_T3: [f64; 3] = [0.112701665379258, 0.5, 0.887298334620742];
pub(super) const QUAD_W3: [f64; 3] = [0.277777777777778, 0.444444444444444, 0.277777777777778];
pub(super) const QUAD_T4: [f64; 4] = [
    0.069431844202974,
    0.330009478207572,
    0.669990521792428,
    0.930568155797026,
];
pub(super) const QUAD_W4: [f64; 4] = [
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
    /// And for eight pots at once.
    pub(super) laid: OnceLock<Laid>,
}

/// Particles `equities` takes side by side.
pub(super) const LANES: usize = 8;
/// Room for a particle's groups, in whole fours.
const GROUPS: usize = NUM_CLASSES.next_multiple_of(4);

/// `LANES` particles laid out for `equities`. Classes that tie in a particle
/// are one group: of the 169 classes 57 groups are left on average.
#[repr(C, align(64))]
struct Block {
    /// The classes from the weakest up.
    order: [[u8; LANES]; NUM_CLASSES],
    /// Each class's group, counted from the weakest.
    group: [[u8; LANES]; NUM_CLASSES],
    /// The place in `order` of each group's last class. Past the last group
    /// the last place again.
    ends: [[u8; GROUPS]; LANES],
    /// Groups of each particle, rounded up to fours.
    groups: [usize; LANES],
}

/// Four opponents' numbers, for one vector register.
#[derive(Clone, Copy)]
#[repr(align(16))]
struct Four([f32; 4]);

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
            order: vec![],
            lower: vec![0; SAMPLES * NUM_CLASSES],
            upper: vec![0; SAMPLES * NUM_CLASSES],
            ..Default::default()
        };
        for sample in 0..SAMPLES {
            let mut deck: Vec<u8> = (0..52).collect();
            for i in (1..52).rev() {
                let j = rng.next() as usize % (i + 1);
                deck.swap(i, j);
            }
            let mut ranks = [0u32; NUM_CLASSES];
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
                ranks[h] = evaluate7(&cards);
            }
            let mut order: Vec<usize> = (0..NUM_CLASSES).collect();
            order.sort_by_key(|&h| (ranks[h], h));
            let mut lo = 0;
            while lo < NUM_CLASSES {
                let mut hi = lo + 1;
                while hi < NUM_CLASSES && ranks[order[hi]] == ranks[order[lo]] {
                    hi += 1;
                }
                for &h in &order[lo..hi] {
                    out.lower[sample * NUM_CLASSES + h] = lo as u32;
                    out.upper[sample * NUM_CLASSES + h] = hi as u32;
                }
                lo = hi;
            }
            out.order.extend(order.into_iter().map(|h| h as u32));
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
        self.equities_on(Run::ALL, opponents)
    }

    /// The same on a run of the particles.
    pub(super) fn equities_on<D: AsRef<[f32]>>(
        &self,
        run: Run,
        opponents: &[D],
    ) -> [f64; NUM_CLASSES] {
        let mut dists: [&[f32]; 8] = [&[]; 8];
        for (to, from) in dists.iter_mut().zip(opponents) {
            *to = from.as_ref();
        }
        let n = opponents.len();
        let opponents = &dists[..n.min(8)];
        match n {
            0 => [1.0; NUM_CLASSES],
            1 => self.sweep::<1, 1>(run, opponents, rule(QUAD_T1, QUAD_W1)),
            2 => self.sweep::<2, 1>(run, opponents, two_opponents),
            3 => self.sweep::<3, 1>(run, opponents, rule(QUAD_T2, QUAD_W2)),
            4 => self.sweep::<4, 1>(run, opponents, rule(QUAD_T3, QUAD_W3)),
            5 => self.sweep::<5, 2>(run, opponents, rule(QUAD_T3, QUAD_W3)),
            6 => self.sweep::<6, 2>(run, opponents, rule(QUAD_T4, QUAD_W4)),
            7 => self.sweep::<7, 2>(run, opponents, rule(QUAD_T4, QUAD_W4)),
            8 => self.sweep::<8, 2>(run, opponents, rule(QUAD_T, QUAD_W)),
            _ => panic!("{n} opponents in one pot"),
        }
    }

    fn blocks(&self) -> &[Block] {
        self.blocks.get_or_init(|| {
            (0..SAMPLES / LANES)
                .map(|b| {
                    let mut block = Block {
                        order: [[0; LANES]; NUM_CLASSES],
                        group: [[0; LANES]; NUM_CLASSES],
                        ends: [[NUM_CLASSES as u8 - 1; GROUPS]; LANES],
                        groups: [0; LANES],
                    };
                    for l in 0..LANES {
                        let base = (b * LANES + l) * NUM_CLASSES;
                        let mut groups = 0;
                        for i in 0..NUM_CLASSES {
                            let h = self.order[base + i] as usize;
                            block.order[i][l] = h as u8;
                            block.group[h][l] = groups as u8;
                            if self.upper[base + h] as usize == i + 1 {
                                block.ends[l][groups] = i as u8;
                                groups += 1;
                            }
                        }
                        block.groups[l] = groups.next_multiple_of(4);
                    }
                    block
                })
                .collect()
        })
    }

    /// `equities` for `N` opponents. `share` is a class's share of the pot in
    /// one particle, from each opponent's weight below it (`less`) and up to
    /// it with its ties (`upto`). `T` is the tables of four that `N` fills.
    #[inline(always)]
    fn sweep<const N: usize, const T: usize>(
        &self,
        run: Run,
        opponents: &[&[f32]],
        share: impl Fn([f32; N], [f32; N]) -> f32,
    ) -> [f64; NUM_CLASSES] {
        // a class's weight for four opponents side by side: one load for all
        let mut weights = [[Four([0.0; 4]); 256]; T];
        for (q, dist) in opponents.iter().enumerate() {
            for (row, &x) in weights[q / 4].iter_mut().zip(&dist[..NUM_CLASSES]) {
                row.0[q % 4] = x;
            }
        }
        let mut sums = [0f64; NUM_CLASSES];
        let mut below = [[[Four([0.0; 4]); LANES]; 256]; T];
        let mut cdf = [[0f32; GROUPS + 1]; N];
        let mut shares = [[0f32; 256]; LANES];
        let blocks = run.pieces().map(|piece| &self.blocks()[piece]);
        for block in blocks.into_iter().flatten() {
            // the weight up to each place, all particles at once
            for (table, below) in weights.iter().zip(&mut below) {
                let mut sum = [Four([0.0; 4]); LANES];
                for (order, below) in block.order.iter().zip(below.iter_mut()) {
                    let order = u64::from_le_bytes(*order);
                    for l in 0..LANES {
                        let row = &table[(order >> (8 * l)) as usize & 255];
                        sum[l] = Four(std::array::from_fn(|q| sum[l].0[q] + row.0[q]));
                        below[l] = sum[l];
                    }
                }
            }
            for l in 0..LANES {
                // up to each group, opponent by opponent; group g has cdf[g] below it
                let groups = block.groups[l];
                assert!(groups <= GROUPS);
                let ends = block.ends[l][..groups].as_chunks::<4>().0;
                for (four, ends) in ends.iter().enumerate() {
                    let turned: [_; T] =
                        std::array::from_fn(|t| turn(ends.map(|end| &below[t][end as usize][l])));
                    for q in 0..N {
                        cdf[q][4 * four + 1..][..4].copy_from_slice(&turned[q / 4][q % 4]);
                    }
                }
                for g in 0..groups {
                    shares[l][g] = share(
                        std::array::from_fn(|q| cdf[q][g]),
                        std::array::from_fn(|q| cdf[q][g + 1]),
                    );
                }
            }
            block.hand_out(&shares, &mut sums);
        }
        sums.map(|x| x / run.samples() as f64)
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
                let ends = &block.ends[l][..block.groups[l]];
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
                let groups = block.groups[l].min(GROUPS);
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
    /// Every class gets the share of its group, all particles at once.
    #[inline(always)]
    fn hand_out(&self, shares: &[[f32; 256]; LANES], out: &mut [f64; NUM_CLASSES]) {
        for (out, group) in out.iter_mut().zip(&self.group) {
            let group = u64::from_le_bytes(*group);
            let v = |l: usize| shares[l][(group >> (8 * l)) as usize & 255];
            let (a, b) = ((v(0) + v(1)) + (v(2) + v(3)), (v(4) + v(5)) + (v(6) + v(7)));
            *out += (a + b) as f64;
        }
    }
}

/// Four rows of four, turned into columns.
#[inline(always)]
fn turn(rows: [&Four; 4]) -> [[f32; 4]; 4] {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: every aarch64 processor has NEON, and each row is four floats.
    unsafe {
        use std::arch::aarch64::*;
        let [a, b, c, d] = rows.map(|r| vld1q_f32(r.0.as_ptr()));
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
    // SAFETY: every x86-64 processor has SSE, and each row is four floats,
    // aligned as SSE wants them.
    unsafe {
        use std::arch::x86_64::*;
        let [mut a, mut b, mut c, mut d] = rows.map(|r| _mm_load_ps(r.0.as_ptr()));
        _MM_TRANSPOSE4_PS(&mut a, &mut b, &mut c, &mut d);
        std::mem::transmute([a, b, c, d])
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    std::array::from_fn(|q| rows.map(|r| r.0[q]))
}

/// The integral of product(less + t*equal) by a Gauss rule.
#[inline(always)]
pub(super) fn rule<const N: usize, const Q: usize>(
    points: [f64; Q],
    weights: [f64; Q],
) -> impl Fn([f32; N], [f32; N]) -> f32 {
    let (points, weights) = (points.map(|t| t as f32), weights.map(|w| w as f32));
    move |less, upto| {
        let mut sum = 0.0;
        for (t, w) in points.iter().zip(weights) {
            let mut product = w;
            for (less, upto) in less.iter().zip(upto) {
                product *= less + t * (upto - less);
            }
            sum += product;
        }
        sum
    }
}

/// The same integral for two opponents, worked out: a pot three players see
/// is the most common one.
#[inline(always)]
pub(super) fn two_opponents(less: [f32; 2], upto: [f32; 2]) -> f32 {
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
            folded_cards: false,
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
