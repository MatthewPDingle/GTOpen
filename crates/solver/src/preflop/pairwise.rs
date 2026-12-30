//! A heads-up terminal's sums over the opponent's hand classes, for every
//! hero class at once.
//!
//! The balanced model prices each of the 169 hero classes against the
//! opponent's 169, so a terminal is 28,561 products per table. Written hero
//! class by hero class, each class's sum is one chain of additions that the
//! processor has to do one after the other. Written opponent class by
//! opponent class (`out[h] += reach[j] * table[j][h]` for every `h`), every
//! hero class still adds the same products in the same order, so every sum
//! is the same to the bit, but the 169 chains run side by side and compile
//! to vector code. `EquityTable::eqs_vs_dist` does the same for the raw
//! equities.
//!
//! The tables are therefore read transposed: `t[j * 169 + h]` is hero class
//! `h` against opponent class `j` ([`transposed`]).
//!
//! An opponent class with no reach is skipped. Its products are all zero,
//! and adding a zero leaves a sum as it is (the sums start at +0.0 and the
//! tables are finite), so this changes no bit either. A solve's current
//! strategies fold many classes outright, which makes it worth having.
//!
//! AVX2 is used when the processor has it: wider vectors over the same hero
//! lanes, with no fused multiply-add and no reordering, so the numbers do
//! not depend on the processor.
//!
//! On ARM the loops above already compile to NEON, but read and write every
//! sum again for each opponent class. [`neon`] keeps a block of hero classes
//! in registers over all opponent classes instead: the same products added in
//! the same order, so again the same bits.
//!
//! [`pots`] does the like for pots of three and more players.

use std::sync::OnceLock;

use super::equity::NUM_CLASSES;

const N: usize = NUM_CLASSES;

/// `t[h * N + j]` as `[j * N + h]`.
pub(crate) fn transposed(t: &[f32]) -> Vec<f32> {
    assert_eq!(t.len(), N * N);
    let mut out = vec![0f32; N * N];
    for h in 0..N {
        for j in 0..N {
            out[j * N + h] = t[h * N + j];
        }
    }
    out
}

/// For every hero class `h`: `sum_j reach[j] * a[j][h]`, taken in the order
/// j = 0, 1, 2, ... in f32 (single-table form of [`shares`]).
pub(crate) fn share(reach: &[f32], a_t: &[f32]) -> [f32; N] {
    assert!(reach.len() >= N && a_t.len() == N * N);
    let mut out = [0f32; N];
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: the processor has AVX2
        unsafe { share_avx2(reach, a_t, &mut out) };
        return out;
    }
    share_portable(reach, a_t, &mut out);
    out
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn share_avx2(reach: &[f32], a_t: &[f32], out_a: &mut [f32; N]) {
    share_portable(reach, a_t, out_a);
}

#[inline(always)]
fn share_portable(reach: &[f32], a_t: &[f32], out_a: &mut [f32; N]) {
    for (j, &r) in reach.iter().enumerate().take(N) {
        if r == 0.0 {
            continue;
        }
        let a = &a_t[j * N..][..N];
        for h in 0..N {
            out_a[h] += r * a[h];
        }
    }
}

/// `share` with the sums in f64. AVX2 does not make this one faster.
pub(crate) fn share_f64(reach: &[f32], a_t: &[f32]) -> [f64; N] {
    assert!(reach.len() >= N && a_t.len() == N * N);
    let mut out = [0f64; N];
    for (&r, a) in reach.iter().zip(a_t.as_chunks::<N>().0) {
        if r != 0.0 {
            for (out, &a) in out.iter_mut().zip(a) {
                *out += r as f64 * a as f64;
            }
        }
    }
    out
}

/// For every hero class `h`: `sum_j reach[j] * a[j][h]` and the same with
/// `b`, each sum taken in the order j = 0, 1, 2, ... in f32.
pub(crate) fn shares(reach: &[f32], a_t: &[f32], b_t: &[f32]) -> ([f32; N], [f32; N]) {
    assert!(reach.len() >= N && a_t.len() == N * N && b_t.len() == N * N);
    let mut out = ([0f32; N], [0f32; N]);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: the processor has AVX2
        unsafe { shares_avx2(reach, a_t, b_t, &mut out.0, &mut out.1) };
        return out;
    }
    #[cfg(target_arch = "aarch64")]
    neon::shares(reach, a_t, b_t, &mut out.0, &mut out.1);
    #[cfg(not(target_arch = "aarch64"))]
    shares_portable(reach, a_t, b_t, &mut out.0, &mut out.1);
    out
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn shares_avx2(
    reach: &[f32],
    a_t: &[f32],
    b_t: &[f32],
    out_a: &mut [f32; N],
    out_b: &mut [f32; N],
) {
    shares_portable(reach, a_t, b_t, out_a, out_b);
}

#[cfg_attr(target_arch = "aarch64", allow(dead_code))] // there only the tests compare with it
#[inline(always)]
fn shares_portable(
    reach: &[f32],
    a_t: &[f32],
    b_t: &[f32],
    out_a: &mut [f32; N],
    out_b: &mut [f32; N],
) {
    for (j, &r) in reach.iter().enumerate().take(N) {
        if r == 0.0 {
            continue;
        }
        let (a, b) = (&a_t[j * N..][..N], &b_t[j * N..][..N]);
        for h in 0..N {
            out_a[h] += r * a[h];
            out_b[h] += r * b[h];
        }
    }
}

/// Single-table form of [`conditioned_shares`]: `(sum_j d, sum_j d * a[j][h])`
/// with `d = reach[j] * w[j][h]`, each sum taken in the order j = 0, 1, 2, ...
/// in f64.
pub(crate) fn conditioned_share(reach: &[f32], w_t: &[f32], a_t: &[f32]) -> ([f64; N], [f64; N]) {
    assert!(reach.len() >= N && w_t.len() == N * N && a_t.len() == N * N);
    let mut out = ([0f64; N], [0f64; N]);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: the processor has AVX2
        unsafe { conditioned_share_avx2(reach, w_t, a_t, &mut out.0, &mut out.1) };
        return out;
    }
    conditioned_share_portable(reach, w_t, a_t, &mut out.0, &mut out.1);
    out
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn conditioned_share_avx2(
    reach: &[f32],
    w_t: &[f32],
    a_t: &[f32],
    norm: &mut [f64; N],
    sum_a: &mut [f64; N],
) {
    conditioned_share_portable(reach, w_t, a_t, norm, sum_a);
}

#[inline(always)]
fn conditioned_share_portable(
    reach: &[f32],
    w_t: &[f32],
    a_t: &[f32],
    norm: &mut [f64; N],
    sum_a: &mut [f64; N],
) {
    for (j, &r) in reach.iter().enumerate().take(N) {
        if r == 0.0 {
            continue;
        }
        let r = r as f64;
        let (w, a) = (&w_t[j * N..][..N], &a_t[j * N..][..N]);
        for h in 0..N {
            let d = r * w[h] as f64;
            norm[h] += d;
            sum_a[h] += d * a[h] as f64;
        }
    }
}

/// An opponent class's weights for every hero class, or a sum for each of
/// them, in whole cache lines.
#[derive(Clone, Copy)]
#[repr(align(64))]
struct Row([f64; N.next_multiple_of(8)]);

/// The sums of a heads-up terminal with blockers, for every hero class `h`
/// (removal.rs): with `d = reach[j] * w[j][h]`, the opponent's reach that
/// can still be dealt once `h` holds its cards,
/// `(sum_j d, sum_j d * a[j][h], sum_j d * b[j][h])`, each sum taken in the
/// order j = 0, 1, 2, ... in f64. When `w_t` is removal.rs's canonical
/// `weights_by_opponent`, its widened `f64` rows are cached; any other table
/// is computed directly.
pub(crate) fn conditioned_shares(
    reach: &[f32],
    w_t: &[f32],
    a_t: &[f32],
    b_t: &[f32],
) -> ([f64; N], [f64; N], [f64; N]) {
    assert!(reach.len() >= N && w_t.len() == N * N && a_t.len() == N * N && b_t.len() == N * N);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: the processor has AVX2
        return unsafe { conditioned_avx2(reach, w_t, a_t, b_t) };
    }
    #[cfg(target_arch = "aarch64")]
    {
        let mut out = ([0f64; N], [0f64; N], [0f64; N]);
        neon::conditioned(reach, w_t, a_t, b_t, &mut out.0, &mut out.1, &mut out.2);
        out
    }
    #[cfg(not(target_arch = "aarch64"))]
    conditioned_portable(reach, w_t, a_t, b_t)
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn conditioned_avx2(
    reach: &[f32],
    w_t: &[f32],
    a_t: &[f32],
    b_t: &[f32],
) -> ([f64; N], [f64; N], [f64; N]) {
    conditioned_portable(reach, w_t, a_t, b_t)
}

/// Takes four opponent classes at once, so that a sum is read and written once
/// for the four of them.
#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
#[inline(always)]
fn conditioned_portable(
    reach: &[f32],
    w_t: &[f32],
    a_t: &[f32],
    b_t: &[f32],
) -> ([f64; N], [f64; N], [f64; N]) {
    let canonical = super::removal::weights_by_opponent();
    // the opponent classes with any reach; process full groups of four and any
    // trailing 1..=3 live classes separately so zero-reach rows are never read
    let mut live = [(0f64, 0usize); N];
    let mut n = 0;
    for (j, &r) in reach.iter().enumerate().take(N) {
        if r != 0.0 {
            live[n] = (r as f64, j);
            n += 1;
        }
    }
    let (chunks, rem) = live[..n].as_chunks::<4>();
    let mut sums = [Row([0.0; _]); 3];
    let [norm, sum_a, sum_b] = &mut sums;
    if std::ptr::eq(w_t, canonical) {
        // kept in f64: to turn an f32 into one costs as much as to add it up
        static WEIGHTS: OnceLock<Vec<Row>> = OnceLock::new();
        let w = WEIGHTS.get_or_init(|| {
            let mut rows = vec![Row([0.0; _]); N];
            for (row, w) in rows.iter_mut().zip(canonical.as_chunks::<N>().0) {
                row.0.iter_mut().zip(w).for_each(|(x, &w)| *x = w as f64);
            }
            rows
        });
        for four in chunks {
            let w = four.map(|(_, j)| &w[j].0);
            let [a, b] = [a_t, b_t].map(|t| four.map(|(_, j)| &t[j * N..][..N]));
            for h in 0..N {
                for (k, (r, _)) in four.iter().enumerate() {
                    let d = r * w[k][h];
                    norm.0[h] += d;
                    sum_a.0[h] += d * a[k][h] as f64;
                    sum_b.0[h] += d * b[k][h] as f64;
                }
            }
        }
        for &(r, j) in rem {
            let (w, a, b) = (&w[j].0, &a_t[j * N..][..N], &b_t[j * N..][..N]);
            for h in 0..N {
                let d = r * w[h];
                norm.0[h] += d;
                sum_a.0[h] += d * a[h] as f64;
                sum_b.0[h] += d * b[h] as f64;
            }
        }
    } else {
        for four in chunks {
            let [w, a, b] = [w_t, a_t, b_t].map(|t| four.map(|(_, j)| &t[j * N..][..N]));
            for h in 0..N {
                for (k, (r, _)) in four.iter().enumerate() {
                    let d = r * w[k][h] as f64;
                    norm.0[h] += d;
                    sum_a.0[h] += d * a[k][h] as f64;
                    sum_b.0[h] += d * b[k][h] as f64;
                }
            }
        }
        for &(r, j) in rem {
            let (w, a, b) = (&w_t[j * N..][..N], &a_t[j * N..][..N], &b_t[j * N..][..N]);
            for h in 0..N {
                let d = r * w[h] as f64;
                norm.0[h] += d;
                sum_a.0[h] += d * a[h] as f64;
                sum_b.0[h] += d * b[h] as f64;
            }
        }
    }
    let [norm, sum_a, sum_b] = sums.map(|sum| *sum.0.first_chunk().unwrap());
    (norm, sum_a, sum_b)
}

/// The same sums on ARM, where every 64-bit processor has NEON.
#[cfg(target_arch = "aarch64")]
pub(crate) mod neon {
    use std::arch::aarch64::*;

    use super::N;

    /// Vectors of four sums `class_sums` keeps in registers (of 32).
    const F32_BLOCK: usize = 14;
    /// The same for `conditioned`, where each takes six registers.
    const F64_BLOCK: usize = 3;
    // both leave exactly the last hero class to the scalar loops
    const _: () = assert!((N - 1).is_multiple_of(4 * F32_BLOCK));
    const _: () = assert!((N - 1).is_multiple_of(4 * F64_BLOCK));

    /// The opponent classes with any reach, in order, with where their row of
    /// the tables starts.
    fn present<'a>(reach: &[f32], rows: &'a mut [(usize, f32); N]) -> &'a [(usize, f32)] {
        let mut n = 0;
        for (j, &r) in reach.iter().enumerate().take(N) {
            rows[n] = (j * N, r);
            n += usize::from(r != 0.0);
        }
        &rows[..n]
    }

    pub(super) fn shares(
        reach: &[f32],
        a_t: &[f32],
        b_t: &[f32],
        out_a: &mut [f32; N],
        out_b: &mut [f32; N],
    ) {
        let mut rows = [(0, 0.0); N];
        let rows = present(reach, &mut rows);
        class_sums(rows, a_t, 0.0, out_a);
        class_sums(rows, b_t, 0.0, out_b);
    }

    /// For every hero class `h`: `start` plus `r * t[row + h]` over `rows`, in
    /// their order. Each row is (where it starts in `t`, r).
    pub(crate) fn class_sums(rows: &[(usize, f32)], t: &[f32], start: f32, out: &mut [f32; N]) {
        assert!(rows
            .iter()
            .all(|&(row, _)| t.get(row..).is_some_and(|r| r.len() >= N)));
        let (blocks, last) = out.as_chunks_mut::<{ 4 * F32_BLOCK }>();
        for (b, block) in blocks.iter_mut().enumerate() {
            let h = b * 4 * F32_BLOCK;
            // SAFETY: NEON is part of every aarch64 processor this builds for.
            // Every row has N values from its start (checked above) and
            // h + 4 * F32_BLOCK <= N; the block holds 4 * F32_BLOCK sums.
            unsafe {
                let mut sums = [vdupq_n_f32(start); F32_BLOCK];
                for &(row, r) in rows {
                    let values = t.as_ptr().add(row + h);
                    for (k, sum) in sums.iter_mut().enumerate() {
                        let product = vmulq_n_f32(vld1q_f32(values.add(4 * k)), r);
                        *sum = vaddq_f32(*sum, product);
                    }
                }
                for (k, &sum) in sums.iter().enumerate() {
                    vst1q_f32(block.as_mut_ptr().add(4 * k), sum);
                }
            }
        }
        last[0] = rows
            .iter()
            .fold(start, |s, &(row, r)| s + r * t[row + N - 1]);
    }

    pub(super) fn conditioned(
        reach: &[f32],
        w_t: &[f32],
        a_t: &[f32],
        b_t: &[f32],
        norm: &mut [f64; N],
        sum_a: &mut [f64; N],
        sum_b: &mut [f64; N],
    ) {
        assert!(w_t.len() == N * N && a_t.len() == N * N && b_t.len() == N * N);
        let mut rows = [(0, 0.0); N];
        let rows = present(reach, &mut rows);
        for h in (0..N - 1).step_by(4 * F64_BLOCK) {
            // SAFETY: NEON as above. `present` starts every row at j * N with
            // j < N, the tables hold N * N values, and h + 4 * F64_BLOCK < N.
            unsafe {
                let zero = [vdupq_n_f64(0.0); 2];
                let mut n = [zero; F64_BLOCK];
                let mut a = [zero; F64_BLOCK];
                let mut b = [zero; F64_BLOCK];
                for &(row, r) in rows {
                    let r = r as f64;
                    for k in 0..F64_BLOCK {
                        let at = row + h + 4 * k;
                        let w = widened(w_t.as_ptr().add(at));
                        let (va, vb) =
                            (widened(a_t.as_ptr().add(at)), widened(b_t.as_ptr().add(at)));
                        for half in 0..2 {
                            let d = vmulq_n_f64(w[half], r);
                            n[k][half] = vaddq_f64(n[k][half], d);
                            a[k][half] = vaddq_f64(a[k][half], vmulq_f64(d, va[half]));
                            b[k][half] = vaddq_f64(b[k][half], vmulq_f64(d, vb[half]));
                        }
                    }
                }
                for (out, sums) in [(&mut *norm, n), (&mut *sum_a, a), (&mut *sum_b, b)] {
                    for (k, sum) in sums.iter().enumerate() {
                        vst1q_f64(out.as_mut_ptr().add(h + 4 * k), sum[0]);
                        vst1q_f64(out.as_mut_ptr().add(h + 4 * k + 2), sum[1]);
                    }
                }
            }
        }
        let (mut n, mut a, mut b) = (0f64, 0f64, 0f64);
        for &(row, r) in rows {
            let at = row + N - 1;
            let d = r as f64 * w_t[at] as f64;
            n += d;
            a += d * a_t[at] as f64;
            b += d * b_t[at] as f64;
        }
        (norm[N - 1], sum_a[N - 1], sum_b[N - 1]) = (n, a, b);
    }

    /// Four values from `p` on, as f64.
    ///
    /// # Safety
    /// `p` must be good for reading four values.
    #[inline(always)]
    unsafe fn widened(p: *const f32) -> [float64x2_t; 2] {
        let v = vld1q_f32(p);
        [vcvt_f64_f32(vget_low_f32(v)), vcvt_high_f64_f32(v)]
    }
}

/// Pots of three and more players, eight side by side.
///
/// `CoupledDeck::equities` (multiway.rs) prices one pot. Pot by pot that takes 70
/// to 90 % of a solve of three or more players on the processor, most of it for
/// looking up: which class comes next in each of 1,024 particles, and which group
/// of ties every class falls in. The answers are the same for every pot. So eight
/// pots with as many opponents each stand side by side here: one look-up serves
/// all eight and one vector instruction does their arithmetic. Every pot still
/// adds and multiplies the same numbers in the same order, so its shares are
/// those of `equities` to the last bit, on every processor.
///
/// This takes pots that are known together. While one seat learns, nobody
/// else's strategy moves, so `PreflopSolver::look_ahead` finds the pots of a
/// part of the tree before the traversal prices them.
pub(super) mod pots {
    use std::{
        array::from_fn,
        cell::RefCell,
        ops::Range,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc, OnceLock,
        },
    };

    use rayon::prelude::*;

    use super::{
        super::{
            multiway::{CoupledDeck, QUAD_T, QUAD_W, SAMPLES},
            reach_mass, MAX_SEATS,
        },
        N,
    };

    /// Pots side by side.
    const WIDTH: usize = 8;
    /// Particles whose shares are added up before they join the total.
    const LANES: usize = 8;
    /// Blocks of `LANES` particles whose shares then join the total together.
    const PART: usize = 16;
    /// The most opponents in one pot.
    pub(crate) const OPPONENTS: usize = MAX_SEATS - 1;

    const _: () = assert!(OPPONENTS == 8);
    const _: () = assert!(SAMPLES.is_multiple_of(LANES * PART));
    const _: () = assert!(N <= u8::MAX as usize);

    struct Pot {
        node: usize,
        opponents: usize,
        /// The opponents' ranges, by number.
        ranges: [usize; OPPONENTS],
        /// Where its shares are.
        place: usize,
    }

    /// The pots below one node, in the order of the tree, and what every hand
    /// class gets of each.
    pub(crate) struct Pots {
        /// The deck they are worked out with, the shared one.
        deck: Arc<CoupledDeck>,
        pots: Vec<Pot>,
        /// Opponents' ranges with weights that add up to one.
        ranges: Vec<[f32; N]>,
        /// For each range met on the way its number, once a pot has asked for it.
        met: Vec<Option<usize>>,
        shares: Vec<[f64; N]>,
    }

    impl Pots {
        pub(crate) fn new() -> Self {
            Self {
                deck: CoupledDeck::shared(),
                pots: Vec::new(),
                ranges: Vec::new(),
                met: Vec::new(),
                shares: Vec::new(),
            }
        }

        /// A name for the range a seat goes on with.
        pub(crate) fn meet(&mut self) -> usize {
            self.met.push(None);
            self.met.len() - 1
        }

        /// Asks for the pot at `node` against these ranges, each with its name
        /// from `meet`. Not if one of them is empty: then nobody gets there.
        pub(crate) fn ask<'a>(
            &mut self,
            node: usize,
            against: impl Iterator<Item = (usize, &'a [f32])>,
        ) {
            let mut pot = Pot {
                node,
                opponents: 0,
                ranges: [0; OPPONENTS],
                place: 0,
            };
            for (name, reach) in against {
                if self.met[name].is_none() {
                    let mass = reach_mass(reach);
                    if mass.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
                        return;
                    }
                    self.met[name] = Some(self.ranges.len());
                    self.ranges.push(from_fn(|h| reach[h] / mass));
                }
                pot.ranges[pot.opponents] = self.met[name].unwrap_or_default();
                pot.opponents += 1;
            }
            self.pots.push(pot);
        }

        /// Works out the pots asked for, on all threads if `parallel`. If they
        /// are the `only` work there is, a few rows are cut up by particles:
        /// then no thread has to wait for the whole of another's row.
        /// Returns `false` (leaving `shares` empty) if `stop` fires mid-work.
        pub(crate) fn work_out(
            &mut self,
            parallel: bool,
            only: bool,
            stop: &(impl Fn() -> bool + Sync),
        ) -> bool {
            if stop() {
                self.pots.clear();
                self.shares.clear();
                return false;
            }
            let Self {
                deck,
                pots,
                ranges,
                shares,
                ..
            } = self;
            let mut order: Vec<usize> = (0..pots.len()).collect();
            order.sort_by_key(|&i| pots[i].opponents);
            for (place, &i) in order.iter().enumerate() {
                pots[i].place = place;
            }
            shares.resize(order.len(), [0.0; N]);
            let stopped = AtomicBool::new(false);
            let halted = || {
                if stopped.load(Ordering::Relaxed) {
                    true
                } else if stop() {
                    stopped.store(true, Ordering::Relaxed);
                    true
                } else {
                    false
                }
            };
            {
                let (pots, ranges) = (&*pots, &*ranges);
                let mut rest = shares.as_mut_slice();
                let mut jobs = Vec::new();
                for alike in order.chunk_by(|&a, &b| pots[a].opponents == pots[b].opponents) {
                    for eight in alike.chunks(WIDTH) {
                        // three alone take longer than eight together
                        let together = if eight.len() < 3 { 1 } else { WIDTH };
                        for row in eight.chunks(together) {
                            let (out, after) = std::mem::take(&mut rest).split_at_mut(row.len());
                            jobs.push((row, out));
                            rest = after;
                        }
                    }
                }
                let threads = rayon::current_num_threads();
                let cut = parallel && only && threads > 1 && jobs.len() < 2 * threads;
                let job = |(row, out): (&[usize], &mut [[f64; N]])| {
                    if halted() {
                        return;
                    }
                    if let [i] = row {
                        let of: [&[f32]; OPPONENTS] = from_fn(|q| &ranges[pots[*i].ranges[q]][..]);
                        out[0] = deck.equities_ref(&of[..pots[*i].opponents]);
                        return;
                    }
                    let (laid, opponents) = (Laid::shared(), pots[row[0]].opponents);
                    let lay = |work: &mut Work| {
                        for (k, &i) in row.iter().enumerate() {
                            let against = &pots[i].ranges[..opponents];
                            for (weights, &range) in work.weights.iter_mut().zip(against) {
                                for (at, &w) in weights.at.iter_mut().zip(&ranges[range]) {
                                    at[k] = w;
                                }
                            }
                        }
                    };
                    let mut sums = [[0.0; WIDTH]; N];
                    if cut {
                        let mut parts = PARTS.take();
                        parts.resize_with(laid.parts(), || vec![[[0.0; WIDTH]; N]; PART]);
                        parts.par_iter_mut().enumerate().for_each(|(part, adds)| {
                            if halted() {
                                return;
                            }
                            WORK.with_borrow_mut(|work| {
                                lay(work);
                                work.run(laid, part, opponents);
                                std::mem::swap(adds, &mut work.adds);
                            });
                        });
                        if halted() {
                            PARTS.set(parts);
                            return;
                        }
                        // in the order of the particles
                        parts.iter().for_each(|adds| add_up(&mut sums, adds));
                        PARTS.set(parts);
                    } else {
                        let mut aborted = false;
                        WORK.with_borrow_mut(|work| {
                            lay(work);
                            for part in 0..laid.parts() {
                                if halted() {
                                    aborted = true;
                                    return;
                                }
                                work.run(laid, part, opponents);
                                add_up(&mut sums, &work.adds);
                            }
                        });
                        if aborted {
                            return;
                        }
                    }
                    for (k, out) in out.iter_mut().enumerate() {
                        *out = from_fn(|h| sums[h][k] / SAMPLES as f64);
                    }
                };
                if parallel {
                    jobs.into_par_iter().for_each(job);
                } else {
                    jobs.into_iter().for_each(job);
                }
            }
            if halted() {
                pots.clear();
                shares.clear();
                return false;
            }
            true
        }

        #[cfg(test)]
        pub(super) fn is_cleared(&self) -> bool {
            self.pots.is_empty() && self.shares.is_empty()
        }

        fn at(&self, node: usize) -> Range<usize> {
            let first = self.pots.partition_point(|pot| pot.node < node);
            let here = self.pots[first..].partition_point(|pot| pot.node == node);
            first..first + here
        }
    }

    thread_local! {
        /// The pots of the terminal this thread is pricing.
        static AT_HAND: RefCell<Option<(Arc<Pots>, Range<usize>)>> = const { RefCell::new(None) };
        static WORK: RefCell<Box<Work>> = RefCell::new(Work::new());
        /// The parts of a row that other threads work on for this one.
        static PARTS: RefCell<Vec<Vec<Adds>>> = const { RefCell::new(Vec::new()) };
    }

    #[cfg(test)]
    pub(super) fn parts_cached_len() -> usize {
        PARTS.with_borrow(|p| p.len())
    }

    /// `price`, which prices the terminal `node`, with that terminal's pots at
    /// hand (or none if `pots` is `None` or has no entries for `node`). Saves
    /// and restores any outer context on exit or unwind so nested pricing calls
    /// never clobber or leak across scopes.
    pub(crate) fn with(pots: Option<&Arc<Pots>>, node: usize, price: impl FnOnce()) {
        struct Reset(Option<(Arc<Pots>, Range<usize>)>);
        impl Drop for Reset {
            fn drop(&mut self) {
                AT_HAND.set(self.0.take());
            }
        }
        let next = pots.and_then(|p| {
            let here = p.at(node);
            (!here.is_empty()).then(|| (p.clone(), here))
        });
        let prev = AT_HAND.replace(next);
        let _reset = Reset(prev);
        price();
    }

    /// `deck.equities` against these ranges, if that very pot is at hand.
    pub(crate) fn at_hand<D: AsRef<[f32]>>(
        deck: &CoupledDeck,
        opponents: &[D],
    ) -> Option<[f64; N]> {
        AT_HAND.with_borrow(|at_hand| {
            let (pots, here) = at_hand.as_ref()?;
            let asked = |pot: &&Pot| {
                let same = |(range, dist): (&usize, &D)| {
                    let (a, b) = (&pots.ranges[*range], dist.as_ref());
                    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits())
                };
                pot.opponents == opponents.len() && pot.ranges.iter().zip(opponents).all(same)
            };
            let pot = pots.pots[here.clone()].iter().find(asked)?;
            std::ptr::eq(&*pots.deck, deck)
                .then(|| pots.shares.get(pot.place).copied())
                .flatten()
        })
    }

    /// The deck in the order `sweep` reads it.
    struct Laid {
        particles: Vec<Particle>,
        /// For every `LANES` particles the group of ties each class falls in,
        /// counted from 1.
        groups: Vec<[[u8; LANES]; N]>,
    }

    struct Particle {
        /// The classes from the weakest up, and the group of each.
        order: [u8; N],
        group: [u8; N],
        groups: usize,
    }

    impl Laid {
        fn shared() -> &'static Self {
            static LAID: OnceLock<Laid> = OnceLock::new();
            LAID.get_or_init(|| Self::new(&CoupledDeck::shared()))
        }

        fn parts(&self) -> usize {
            self.groups.len() / PART
        }

        fn new(deck: &CoupledDeck) -> Self {
            let mut laid = Laid {
                particles: Vec::with_capacity(SAMPLES),
                groups: vec![[[0; LANES]; N]; SAMPLES / LANES],
            };
            let [order, lower] = [&deck.order, &deck.lower].map(|t| t.as_chunks::<N>().0);
            for (s, (order, lower)) in order.iter().zip(lower).enumerate() {
                let mut particle = Particle {
                    order: from_fn(|i| order[i] as u8),
                    group: [0; N],
                    groups: 0,
                };
                for (i, &h) in order.iter().enumerate() {
                    particle.groups += usize::from(lower[h as usize] as usize == i);
                    particle.group[i] = particle.groups as u8;
                    laid.groups[s / LANES][h as usize][s % LANES] = particle.groups as u8;
                }
                laid.particles.push(particle);
            }
            laid
        }
    }

    /// A number of every pot in each of 256 places: any byte is a place. The
    /// gap keeps the first places of neighbours, the ones in use, from
    /// competing for the same lines of the processor's cache.
    #[derive(Clone, Copy)]
    #[repr(C, align(64))]
    struct Rows {
        at: [[f32; WIDTH]; 256],
        gap: [[f32; WIDTH]; 72],
    }

    /// What `LANES` particles add to the sums of every class.
    type Adds = [[f32; WIDTH]; N];
    type Sums = [[f64; WIDTH]; N];

    /// Adds a part's shares to `sums`, in the order of the particles.
    fn add_up(sums: &mut Sums, adds: &[Adds]) {
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has AVX2
            return unsafe { add_up_avx2(sums, adds) };
        }
        add_up_portable(sums, adds);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn add_up_avx2(sums: &mut Sums, adds: &[Adds]) {
        add_up_portable(sums, adds);
    }

    #[inline(always)]
    fn add_up_portable(sums: &mut Sums, adds: &[Adds]) {
        for adds in adds {
            for (sums, adds) in sums.iter_mut().zip(adds) {
                for (sum, &add) in sums.iter_mut().zip(adds) {
                    *sum += add as f64;
                }
            }
        }
    }

    struct Work {
        /// Each opponent's weights by class (heap-allocated slice of length `OPPONENTS`).
        weights: Box<[Rows]>,
        /// The weight of each opponent up to and with every group, group 0
        /// being nothing (length `OPPONENTS`).
        upto: Box<[Rows]>,
        /// By particle, the share of every group (length `LANES`).
        shares: Box<[Rows]>,
        /// Of the part gone through last.
        adds: Vec<Adds>,
    }

    impl Work {
        fn new() -> Box<Self> {
            let none = Rows {
                at: [[0.0; WIDTH]; 256],
                gap: [[0.0; WIDTH]; 72],
            };
            Box::new(Work {
                weights: vec![none; OPPONENTS].into_boxed_slice(),
                upto: vec![none; OPPONENTS].into_boxed_slice(),
                shares: vec![none; LANES].into_boxed_slice(),
                adds: vec![[[0.0; WIDTH]; N]; PART],
            })
        }

        /// The shares of eight pots over one part of the deck, into `adds`.
        fn run(&mut self, deck: &Laid, part: usize, opponents: usize) {
            #[cfg(target_arch = "x86_64")]
            if std::is_x86_feature_detected!("avx2") {
                // SAFETY: the processor has AVX2
                return unsafe { self.run_avx2(deck, part, opponents) };
            }
            self.run_portable(deck, part, opponents);
        }

        #[cfg(target_arch = "x86_64")]
        #[target_feature(enable = "avx2")]
        unsafe fn run_avx2(&mut self, deck: &Laid, part: usize, opponents: usize) {
            self.run_portable(deck, part, opponents);
        }

        /// The rules of `CoupledDeck::equities`. With two opponents there are
        /// registers left to take two particles at once.
        #[inline(always)]
        fn run_portable(&mut self, deck: &Laid, part: usize, opponents: usize) {
            match opponents {
                2 => self.sweep::<2, 2>(deck, part, two_opponents),
                3 => self.sweep::<3, 1>(deck, part, rule(QUAD_T2, QUAD_W2)),
                4 => self.sweep::<4, 1>(deck, part, rule(QUAD_T3, QUAD_W3)),
                5 => self.sweep::<5, 1>(deck, part, rule(QUAD_T3, QUAD_W3)),
                6 => self.sweep::<6, 1>(deck, part, rule(QUAD_T4, QUAD_W4)),
                7 => self.sweep::<7, 1>(deck, part, rule(QUAD_T4, QUAD_W4)),
                8 => self.sweep::<8, 1>(deck, part, rule(QUAD_T, QUAD_W)),
                n => panic!("{n} opponents in one pot"),
            }
        }

        /// `run` for `Q` opponents, `P` particles at once. `share` is as in
        /// `CoupledDeck::sweep`.
        #[inline(always)]
        fn sweep<const Q: usize, const P: usize>(
            &mut self,
            deck: &Laid,
            part: usize,
            share: impl Fn([f32; Q], [f32; Q]) -> f32,
        ) {
            let weights = self.weights.first_chunk::<Q>().unwrap();
            let upto = self.upto.as_chunks_mut::<Q>().0.first_chunk_mut::<P>();
            let upto = upto.unwrap();
            let particles = deck.particles.as_chunks::<LANES>().0;
            let blocks = particles.iter().zip(&deck.groups).skip(part * PART);
            for ((particles, groups), adds) in blocks.zip(&mut self.adds) {
                let together = particles.as_chunks::<P>().0.iter();
                for (particles, shares) in together.zip(self.shares.as_chunks_mut::<P>().0) {
                    // up to each class; the last one of a group stays as the group's
                    let mut sum = [[[0f32; WIDTH]; Q]; P];
                    for i in 0..N {
                        for ((particle, sum), upto) in
                            particles.iter().zip(&mut sum).zip(&mut *upto)
                        {
                            let (class, group) = (particle.order[i], particle.group[i]);
                            for q in 0..Q {
                                for (sum, w) in
                                    sum[q].iter_mut().zip(&weights[q].at[class as usize])
                                {
                                    *sum += w;
                                }
                                upto[q].at[group as usize] = sum[q];
                            }
                        }
                    }
                    for ((particle, upto), shares) in particles.iter().zip(&*upto).zip(shares) {
                        // one flat loop over groups and pots, which compiles to vector code
                        let len = particle.groups * WIDTH;
                        let table: [&[f32]; Q] = from_fn(|q| upto[q].at.as_flattened());
                        let less: [&[f32]; Q] = from_fn(|q| &table[q][..len]);
                        let upto: [&[f32]; Q] = from_fn(|q| &table[q][WIDTH..][..len]);
                        let shares = &mut shares.at.as_flattened_mut()[WIDTH..][..len];
                        for (i, out) in shares.iter_mut().enumerate() {
                            *out = share(from_fn(|q| less[q][i]), from_fn(|q| upto[q][i]));
                        }
                    }
                }
                for (add, groups) in adds.iter_mut().zip(groups) {
                    let v: [&[f32; WIDTH]; LANES] =
                        from_fn(|l| &self.shares[l].at[groups[l] as usize]);
                    // (`from_fn` became a call of its own here in a build for any processor)
                    let mut sum = [0f32; WIDTH];
                    for k in 0..WIDTH {
                        sum[k] = ((v[0][k] + v[1][k]) + (v[2][k] + v[3][k]))
                            + ((v[4][k] + v[5][k]) + (v[6][k] + v[7][k]));
                    }
                    *add = sum;
                }
            }
        }
    }

    /// The sums of eight pots with AVX2, if there is any, and without.
    #[cfg(test)]
    pub(super) fn both_ways(ranges: &[Vec<f32>], opponents: usize) -> [Vec<u64>; 2] {
        let mut work = Work::new();
        for (q, weights) in work.weights.iter_mut().enumerate() {
            for (h, row) in weights.at.iter_mut().take(N).enumerate() {
                *row = from_fn(|k| ranges[(k + 3 * q) % ranges.len()][h]);
            }
        }
        type Run = fn(&mut Work, &Laid, usize, usize);
        type AddUp = fn(&mut Sums, &[Adds]);
        let ways: [(Run, AddUp); 2] = [(Work::run, add_up), (Work::run_portable, add_up_portable)];
        ways.map(|(run, add_up)| {
            let (laid, mut sums) = (Laid::shared(), [[0.0; WIDTH]; N]);
            for part in 0..laid.parts() {
                run(&mut work, laid, part, opponents);
                add_up(&mut sums, &work.adds);
            }
            sums.as_flattened().iter().map(|x| x.to_bits()).collect()
        })
    }

    // The rules of multiway.rs once more; the test below holds the two together.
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

    #[inline(always)]
    fn rule<const Q: usize, const T: usize>(
        points: [f64; T],
        weights: [f64; T],
    ) -> impl Fn([f32; Q], [f32; Q]) -> f32 {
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

    #[inline(always)]
    fn two_opponents(less: [f32; 2], upto: [f32; 2]) -> f32 {
        0.25 * (less[0] + upto[0]) * (less[1] + upto[1])
            + (1.0 / 12.0) * (upto[0] - less[0]) * (upto[1] - less[1])
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{
        super::{
            multiway::CoupledDeck,
            reach_mass,
            removal::{weights, weights_by_opponent},
        },
        pots::Pots,
        *,
    };

    /// A table of made-up values, some of them negative and some zero.
    fn table(seed: u32) -> Vec<f32> {
        let mut k = seed;
        (0..N * N)
            .map(|_| {
                k = k.wrapping_mul(1664525).wrapping_add(1013904223);
                match k >> 28 {
                    0 => 0.0,
                    1 => -((k >> 8) as f32 / (1u32 << 24) as f32),
                    _ => (k >> 8) as f32 / (1u32 << 24) as f32 * 1.7,
                }
            })
            .collect()
    }

    /// Reaches as a solve has them: `hole` of the classes at zero, the rest spread over six
    /// orders of magnitude.
    fn reach(seed: u32, hole: f32) -> Vec<f32> {
        let mut k = seed;
        let mut next = move || {
            k = k.wrapping_mul(1664525).wrapping_add(1013904223);
            (k >> 8) as f32 / (1u32 << 24) as f32
        };
        (0..N)
            .map(|_| {
                if next() < hole {
                    0.0
                } else {
                    next() * 10f32.powf(-6.0 * next())
                }
            })
            .collect()
    }

    #[test]
    fn shares_are_the_class_by_class_sums_to_the_bit() {
        let (a, b) = (table(1), table(2));
        let (a_t, b_t) = (transposed(&a), transposed(&b));
        for (seed, hole) in [(3, 0.0), (4, 0.3), (5, 0.9), (6, 1.0)] {
            let r = reach(seed, hole);
            let (got_a, got_b) = shares(&r, &a_t, &b_t);
            let mut portable = ([0f32; N], [0f32; N]);
            shares_portable(&r, &a_t, &b_t, &mut portable.0, &mut portable.1);
            for h in 0..N {
                // the loop this replaced, hero class by hero class
                let (mut want_a, mut want_b) = (0f32, 0f32);
                for j in 0..N {
                    want_a += r[j] * a[h * N + j];
                    want_b += r[j] * b[h * N + j];
                }
                assert_eq!(
                    got_a[h].to_bits(),
                    want_a.to_bits(),
                    "class {h}, hole {hole}"
                );
                assert_eq!(
                    got_b[h].to_bits(),
                    want_b.to_bits(),
                    "class {h}, hole {hole}"
                );
                assert_eq!(portable.0[h].to_bits(), want_a.to_bits());
                assert_eq!(portable.1[h].to_bits(), want_b.to_bits());
            }
        }
    }

    #[test]
    fn conditioned_shares_are_the_class_by_class_sums_to_the_bit() {
        let alt_w: Vec<f32> = table(7).into_iter().map(f32::abs).collect();
        let alt_w_t = transposed(&alt_w);
        let (a, b) = (table(8), table(9));
        let (a_t, b_t) = (transposed(&a), transposed(&b));
        for (w, w_t) in [
            (alt_w.as_slice(), alt_w_t.as_slice()),
            (weights(), weights_by_opponent()),
        ] {
            for (seed, hole) in [(10, 0.0), (11, 0.3), (12, 0.9), (13, 1.0)] {
                let r = reach(seed, hole);
                let got = conditioned_shares(&r, w_t, &a_t, &b_t);
                let portable = conditioned_portable(&r, w_t, &a_t, &b_t);
                for h in 0..N {
                    // the loop this replaced, hero class by hero class
                    let (mut want_n, mut want_a, mut want_b) = (0f64, 0f64, 0f64);
                    for j in 0..N {
                        let d = r[j] as f64 * w[h * N + j] as f64;
                        want_n += d;
                        want_a += d * a[h * N + j] as f64;
                        want_b += d * b[h * N + j] as f64;
                    }
                    let want = [want_n, want_a, want_b].map(f64::to_bits);
                    for (norm, sum_a, sum_b) in [&got, &portable] {
                        let got = [norm[h], sum_a[h], sum_b[h]].map(f64::to_bits);
                        assert_eq!(got, want, "class {h}, hole {hole}");
                    }
                }
            }
        }
    }

    #[test]
    fn conditioned_shares_honors_distinct_weight_tables_across_calls() {
        let w_a: Vec<f32> = table(21).into_iter().map(f32::abs).collect();
        let w_b: Vec<f32> = table(22).into_iter().map(f32::abs).collect();
        let (w_a_t, w_b_t) = (transposed(&w_a), transposed(&w_b));
        let (a, b) = (table(23), table(24));
        let (a_t, b_t) = (transposed(&a), transposed(&b));
        let r = reach(25, 0.25);
        // Consecutive calls alternating custom table A, canonical table, custom table B, and A again.
        let mut results = Vec::new();
        for (w, w_t) in [
            (w_a.as_slice(), w_a_t.as_slice()),
            (weights(), weights_by_opponent()),
            (w_b.as_slice(), w_b_t.as_slice()),
            (w_a.as_slice(), w_a_t.as_slice()),
        ] {
            let got = conditioned_shares(&r, w_t, &a_t, &b_t);
            for h in 0..N {
                let (mut want_n, mut want_a, mut want_b) = (0f64, 0f64, 0f64);
                for j in 0..N {
                    let d = r[j] as f64 * w[h * N + j] as f64;
                    want_n += d;
                    want_a += d * a[h * N + j] as f64;
                    want_b += d * b[h * N + j] as f64;
                }
                assert_eq!(got.0[h].to_bits(), want_n.to_bits());
                assert_eq!(got.1[h].to_bits(), want_a.to_bits());
                assert_eq!(got.2[h].to_bits(), want_b.to_bits());
            }
            results.push(got.0[0].to_bits());
        }
        assert_ne!(results[0], results[1]);
        assert_ne!(results[1], results[2]);
        assert_ne!(results[0], results[2]);
        assert_eq!(results[0], results[3]);

        // Poison EVERY inactive row (including row 0) with NaN/infinity across remainder
        // sizes 1, 2, and 3, checking both the dispatcher and `conditioned_portable`.
        for live_indices in [&[7usize][..], &[7, 41][..], &[7, 41, 103][..]] {
            let mut poison_w_t = vec![f32::NAN; N * N];
            let mut poison_a_t = vec![f32::INFINITY; N * N];
            let mut poison_b_t = vec![f32::NEG_INFINITY; N * N];
            let mut sparse = vec![0f32; N];
            for (idx, &j) in live_indices.iter().enumerate() {
                sparse[j] = 0.25 * (idx + 1) as f32;
                poison_w_t[j * N..(j + 1) * N].copy_from_slice(&w_a_t[j * N..(j + 1) * N]);
                poison_a_t[j * N..(j + 1) * N].copy_from_slice(&a_t[j * N..(j + 1) * N]);
                poison_b_t[j * N..(j + 1) * N].copy_from_slice(&b_t[j * N..(j + 1) * N]);
            }
            let dispatched = conditioned_shares(&sparse, &poison_w_t, &poison_a_t, &poison_b_t);
            let portable = conditioned_portable(&sparse, &poison_w_t, &poison_a_t, &poison_b_t);
            for h in 0..N {
                let (mut want_n, mut want_a, mut want_b) = (0f64, 0f64, 0f64);
                for &j in live_indices {
                    let d = sparse[j] as f64 * w_a[h * N + j] as f64;
                    want_n += d;
                    want_a += d * a[h * N + j] as f64;
                    want_b += d * b[h * N + j] as f64;
                }
                let want = [want_n, want_a, want_b].map(f64::to_bits);
                for (norm, sum_a, sum_b) in [&dispatched, &portable] {
                    assert_eq!(
                        [norm[h], sum_a[h], sum_b[h]].map(f64::to_bits),
                        want,
                        "live={live_indices:?}, h={h}"
                    );
                }
            }
        }
    }

    #[test]
    fn single_table_shares_match_pair_forms_to_the_bit() {
        let alt_w: Vec<f32> = table(14).into_iter().map(f32::abs).collect();
        let alt_w_t = transposed(&alt_w);
        let a_t = transposed(&table(15));
        for w_t in [alt_w_t.as_slice(), weights_by_opponent()] {
            for (seed, hole) in [(16, 0.0), (17, 0.4), (18, 0.9), (19, 1.0)] {
                let r = reach(seed, hole);
                let single = share(&r, &a_t);
                let (pair_a, _) = shares(&r, &a_t, &a_t);
                let (single_n, single_a) = conditioned_share(&r, w_t, &a_t);
                let (pair_n, pair_ca, _) = conditioned_shares(&r, w_t, &a_t, &a_t);
                for h in 0..N {
                    assert_eq!(single[h].to_bits(), pair_a[h].to_bits());
                    assert_eq!(single_n[h].to_bits(), pair_n[h].to_bits());
                    assert_eq!(single_a[h].to_bits(), pair_ca[h].to_bits());
                }
            }
        }
    }

    /// Pots of every size, in whole and in broken rows of eight, and in rows cut
    /// up for the threads, are priced as the deck prices each of them alone.
    #[test]
    fn pots_worked_out_together_are_those_of_the_deck_to_the_bit() {
        let deck = CoupledDeck::shared();
        let mut one_class = vec![0f32; N];
        one_class[17] = 1e-9;
        let ranges: Vec<Vec<f32>> = (0..9u32)
            .map(|k| reach(30 + k, 0.11 * k as f32))
            .chain([one_class])
            .collect();
        // by node, how many opponents: nine pots with two, a whole row and one alone, and
        // three pots with each other number
        let sizes = [
            2, 2, 3, 2, 4, 2, 5, 3, 2, 6, 2, 4, 7, 2, 3, 5, 2, 8, 4, 6, 2, 7, 5, 6, 7, 8, 8,
        ];
        let against = |node: usize| (0..sizes[node]).map(move |q| (node + q * 3) % 10);
        let of_one = |r: usize| {
            let mass = reach_mass(&ranges[r]);
            ranges[r].iter().map(|x| x / mass).collect()
        };
        let other = CoupledDeck::default();
        let threads = rayon::ThreadPoolBuilder::new().num_threads(8).build();
        let threads = threads.unwrap();
        for only in [false, true] {
            let mut pots = Pots::new();
            let names: Vec<usize> = ranges.iter().map(|_| pots.meet()).collect();
            for node in 0..sizes.len() {
                let seats = against(node).map(|r| (names[r], &ranges[r][..]));
                pots.ask(node, seats);
            }
            // where one of them never goes there is nothing to work out
            let nobody = (pots.meet(), &[0f32; N][..]);
            let seats = [(names[0], &ranges[0][..]), nobody];
            pots.ask(sizes.len(), seats.into_iter());
            assert!(threads.install(|| pots.work_out(true, only, &|| false)));
            let pots = Arc::new(pots);
            let at_hand = |node: usize, dists: &[Vec<f32>]| {
                let mut got = None;
                pots::with(Some(&pots), node, || got = pots::at_hand(&deck, dists));
                got
            };
            for (node, opponents) in sizes.iter().enumerate() {
                let mut dists: Vec<Vec<f32>> = against(node).map(of_one).collect();
                let got = at_hand(node, &dists).expect("asked for").map(f64::to_bits);
                let want = deck.equities(&dists).map(f64::to_bits);
                assert!(got == want, "node {node}, {opponents} opponents");
                // what nobody asked for: of another deck, in another order, a weight moved by
                // its last bit, another time
                pots::with(Some(&pots), node, || {
                    assert!(pots::at_hand(&other, &dists).is_none());
                });
                dists.swap(0, 1);
                assert!(at_hand(node, &dists).is_none(), "node {node}");
                dists.swap(0, 1);
                assert!(pots::at_hand(&deck, &dists).is_none(), "node {node}");
                let x = &mut dists[1][17];
                *x = f32::from_bits(x.to_bits() ^ 1);
                assert!(at_hand(node, &dists).is_none(), "node {node}");
            }
        }
        for opponents in [2, 5] {
            let [with_avx2, without] = pots::both_ways(&ranges, opponents);
            assert!(with_avx2 == without, "{opponents} opponents");
        }
    }

    #[test]
    fn pots_with_restores_outer_context_across_nesting_empty_and_panic() {
        let deck = CoupledDeck::shared();
        let ranges: Vec<Vec<f32>> = (0..4u32).map(|k| reach(50 + k, 0.2)).collect();
        let norm = |r: usize| -> Vec<f32> {
            let m = reach_mass(&ranges[r]);
            ranges[r].iter().map(|x| x / m).collect()
        };
        let mut pots_a = Pots::new();
        let na0 = pots_a.meet();
        let na1 = pots_a.meet();
        pots_a.ask(
            1,
            [(na0, &ranges[0][..]), (na1, &ranges[1][..])].into_iter(),
        );
        assert!(pots_a.work_out(false, false, &|| false));
        let pots_a = Arc::new(pots_a);

        let mut pots_b = Pots::new();
        let nb0 = pots_b.meet();
        let nb1 = pots_b.meet();
        pots_b.ask(
            2,
            [(nb0, &ranges[2][..]), (nb1, &ranges[3][..])].into_iter(),
        );
        assert!(pots_b.work_out(false, false, &|| false));
        let pots_b = Arc::new(pots_b);

        let dists_a = [norm(0), norm(1)];
        let dists_b = [norm(2), norm(3)];

        pots::with(Some(&pots_a), 1, || {
            assert!(pots::at_hand(&deck, &dists_a).is_some());
            // Nested cached context hides outer and restores it on exit.
            pots::with(Some(&pots_b), 2, || {
                assert!(pots::at_hand(&deck, &dists_b).is_some());
                assert!(pots::at_hand(&deck, &dists_a).is_none());
            });
            assert!(pots::at_hand(&deck, &dists_a).is_some());

            // Inner node without pots or with `None` does not inherit outer context.
            pots::with(Some(&pots_a), 99, || {
                assert!(pots::at_hand(&deck, &dists_a).is_none());
            });
            assert!(pots::at_hand(&deck, &dists_a).is_some());

            pots::with(None, 1, || {
                assert!(pots::at_hand(&deck, &dists_a).is_none());
            });
            assert!(pots::at_hand(&deck, &dists_a).is_some());

            // Caught panic inside nested context still restores outer context.
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                pots::with(Some(&pots_b), 2, || {
                    assert!(pots::at_hand(&deck, &dists_b).is_some());
                    panic!("simulated unwind inside nested pricing");
                });
            }));
            assert!(res.is_err());
            assert!(pots::at_hand(&deck, &dists_a).is_some());
        });
        assert!(pots::at_hand(&deck, &dists_a).is_none());
        assert!(pots::at_hand(&deck, &dists_b).is_none());
    }

    #[test]
    fn pots_work_out_stops_mid_flight_without_exposing_partial_shares() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let deck = CoupledDeck::shared();
        let ranges: Vec<Vec<f32>> = (0..4u32).map(|k| reach(70 + k, 0.25)).collect();
        let norm = |r: usize| -> Vec<f32> {
            let m = reach_mass(&ranges[r]);
            ranges[r].iter().map(|x| x / m).collect()
        };
        // Explicit multi-thread pool guarantees `cut = true` (`only && threads > 1`) executes.
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        for only in [false, true] {
            let mut pots = Pots::new();
            let names: Vec<usize> = ranges.iter().map(|_| pots.meet()).collect();
            for node in 0..8 {
                pots.ask(
                    node,
                    [
                        (names[node % 4], &ranges[node % 4][..]),
                        (names[(node + 1) % 4], &ranges[(node + 1) % 4][..]),
                    ]
                    .into_iter(),
                );
            }
            let polls = AtomicUsize::new(0);
            // Allow the initial check and first parts to run, then request stop mid-calculation.
            let (finished, parts_len) = pool.install(|| {
                let done =
                    pots.work_out(true, only, &|| polls.fetch_add(1, Ordering::Relaxed) >= 3);
                (done, pots::parts_cached_len())
            });
            assert!(
                !finished,
                "only={only}: work_out must abort when stop fires mid-flight"
            );
            assert!(
                polls.load(Ordering::Relaxed) >= 3,
                "stop must fire after work starts"
            );
            assert!(
                pots.is_cleared(),
                "only={only}: both pots and shares must be cleared on abort"
            );
            if only {
                assert!(
                    parts_len > 0,
                    "split-work abort must restore PARTS back into thread-local storage"
                );
            }
            // Even if a caller wraps a cancelled Pots, never expose partial shares.
            let dists = [norm(0), norm(1)];
            let pots = Arc::new(pots);
            // A cancelled `Pots` clears both `pots` and `shares` and never exposes partial data.
            pots::with(Some(&pots), 0, || {
                assert!(pots::at_hand(&deck, &dists).is_none());
            });
        }
    }
}
