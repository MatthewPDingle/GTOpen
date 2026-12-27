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

/// The sums of a heads-up terminal with blockers, for every hero class `h`
/// (removal.rs): with `d = reach[j] * w[j][h]`, the opponent's reach that
/// can still be dealt once `h` holds its cards,
/// `(sum_j d, sum_j d * a[j][h], sum_j d * b[j][h])`, each sum taken in the
/// order j = 0, 1, 2, ... in f64.
pub(crate) fn conditioned_shares(
    reach: &[f32],
    w_t: &[f32],
    a_t: &[f32],
    b_t: &[f32],
) -> ([f64; N], [f64; N], [f64; N]) {
    assert!(reach.len() >= N && w_t.len() == N * N && a_t.len() == N * N && b_t.len() == N * N);
    let mut out = ([0f64; N], [0f64; N], [0f64; N]);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if std::is_x86_feature_detected!("avx2") {
        // SAFETY: the processor has AVX2
        unsafe { conditioned_avx2(reach, w_t, a_t, b_t, &mut out.0, &mut out.1, &mut out.2) };
        return out;
    }
    conditioned_portable(reach, w_t, a_t, b_t, &mut out.0, &mut out.1, &mut out.2);
    out
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn conditioned_avx2(
    reach: &[f32],
    w_t: &[f32],
    a_t: &[f32],
    b_t: &[f32],
    norm: &mut [f64; N],
    sum_a: &mut [f64; N],
    sum_b: &mut [f64; N],
) {
    conditioned_portable(reach, w_t, a_t, b_t, norm, sum_a, sum_b);
}

#[inline(always)]
fn conditioned_portable(
    reach: &[f32],
    w_t: &[f32],
    a_t: &[f32],
    b_t: &[f32],
    norm: &mut [f64; N],
    sum_a: &mut [f64; N],
    sum_b: &mut [f64; N],
) {
    for (j, &r) in reach.iter().enumerate().take(N) {
        if r == 0.0 {
            continue;
        }
        let r = r as f64;
        let (w, a, b) = (&w_t[j * N..][..N], &a_t[j * N..][..N], &b_t[j * N..][..N]);
        for h in 0..N {
            let d = r * w[h] as f64;
            norm[h] += d;
            sum_a[h] += d * a[h] as f64;
            sum_b[h] += d * b[h] as f64;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let (w, a, b) = (table(7), table(8), table(9));
        let w: Vec<f32> = w.iter().map(|v| v.abs()).collect(); // the weights are never negative
        let (w_t, a_t, b_t) = (transposed(&w), transposed(&a), transposed(&b));
        for (seed, hole) in [(10, 0.0), (11, 0.3), (12, 0.9), (13, 1.0)] {
            let r = reach(seed, hole);
            let (norm, sum_a, sum_b) = conditioned_shares(&r, &w_t, &a_t, &b_t);
            let mut portable = ([0f64; N], [0f64; N], [0f64; N]);
            conditioned_portable(
                &r,
                &w_t,
                &a_t,
                &b_t,
                &mut portable.0,
                &mut portable.1,
                &mut portable.2,
            );
            for h in 0..N {
                // the loop this replaced, hero class by hero class
                let (mut want_n, mut want_a, mut want_b) = (0f64, 0f64, 0f64);
                for j in 0..N {
                    let d = r[j] as f64 * w[h * N + j] as f64;
                    want_n += d;
                    want_a += d * a[h * N + j] as f64;
                    want_b += d * b[h * N + j] as f64;
                }
                assert_eq!(
                    norm[h].to_bits(),
                    want_n.to_bits(),
                    "class {h}, hole {hole}"
                );
                assert_eq!(
                    sum_a[h].to_bits(),
                    want_a.to_bits(),
                    "class {h}, hole {hole}"
                );
                assert_eq!(
                    sum_b[h].to_bits(),
                    want_b.to_bits(),
                    "class {h}, hole {hole}"
                );
                assert_eq!(portable.0[h].to_bits(), want_n.to_bits());
                assert_eq!(portable.1[h].to_bits(), want_a.to_bits());
                assert_eq!(portable.2[h].to_bits(), want_b.to_bits());
            }
        }
    }

    #[test]
    fn single_table_shares_match_pair_forms_to_the_bit() {
        let (w, a) = (table(14), table(15));
        let w: Vec<f32> = w.iter().map(|v| v.abs()).collect();
        let (w_t, a_t) = (transposed(&w), transposed(&a));
        for (seed, hole) in [(16, 0.0), (17, 0.4), (18, 0.9), (19, 1.0)] {
            let r = reach(seed, hole);
            let single = share(&r, &a_t);
            let (pair_a, _) = shares(&r, &a_t, &a_t);
            let (single_n, single_a) = conditioned_share(&r, &w_t, &a_t);
            let (pair_n, pair_ca, _) = conditioned_shares(&r, &w_t, &a_t, &a_t);
            for h in 0..N {
                assert_eq!(single[h].to_bits(), pair_a[h].to_bits());
                assert_eq!(single_n[h].to_bits(), pair_n[h].to_bits());
                assert_eq!(single_a[h].to_bits(), pair_ca[h].to_bits());
            }
        }
    }
}
