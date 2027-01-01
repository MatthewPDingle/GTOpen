//! Solver data storage: plain f32 arenas, or compressed
//! 16-bit arenas with one scale factor per node.
//!
//! Compressed mode stores cumulative regrets as i16 and cumulative strategy
//! as u16. Each node's block is quantized against the block's max magnitude,
//! kept in a per-node side array ("per-node scaling"). This halves solver
//! memory, and because CFR on large trees is memory-bandwidth-bound it also
//! speeds up iteration.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// A flat buffer that allows unsafe disjoint mutable access from multiple
/// threads. Safety contract: traversal visits each tree node at most once per
/// pass, and node data ranges never overlap, so concurrent chance-branch
/// recursion touches disjoint slices.
pub struct ArenaBuf<T> {
    buf: Box<[T]>,
    ptr: *mut T,
}

unsafe impl<T: Send> Send for ArenaBuf<T> {}
unsafe impl<T: Sync> Sync for ArenaBuf<T> {}

impl<T: Copy + Default> ArenaBuf<T> {
    pub fn new(len: usize) -> Self {
        let mut buf = vec![T::default(); len].into_boxed_slice();
        let ptr = buf.as_mut_ptr();
        ArenaBuf { buf, ptr }
    }

    /// Has the system hand out the memory of this new buffer now. Else it does so
    /// page by page as each is first written, and the writer waits for it.
    pub fn touch(&mut self) {
        let page = 4096 / size_of::<T>();
        for first in self.as_mut_slice().iter_mut().step_by(page) {
            // SAFETY: an exclusive reference (volatile: it is zero already, so
            // a plain write could be left out)
            unsafe { std::ptr::write_volatile(first, T::default()) };
        }
    }

    /// Shared read-only view of `len` entries at `offset`.
    ///
    /// # Safety
    /// No thread may concurrently write to `offset..offset + len` while the
    /// returned slice is live. Concurrent reads from multiple threads are sound.
    #[inline(always)]
    pub unsafe fn read_slice(&self, offset: u64, len: usize) -> &[T] {
        debug_assert!(offset as usize + len <= self.buf.len());
        std::slice::from_raw_parts(self.ptr.add(offset as usize), len)
    }

    /// Mutable view of `len` entries at `offset`.
    ///
    /// # Safety
    /// The caller must not hold another reference to the same range, and no
    /// other thread may write it concurrently (see the [`ArenaBuf`] contract).
    #[inline(always)]
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn slice(&self, offset: u64, len: usize) -> &mut [T] {
        debug_assert!(offset as usize + len <= self.buf.len());
        std::slice::from_raw_parts_mut(self.ptr.add(offset as usize), len)
    }

    /// # Safety
    /// `idx` must be in bounds and no other reference to it may be live.
    #[inline(always)]
    pub unsafe fn read_at(&self, idx: usize) -> T {
        debug_assert!(idx < self.buf.len());
        *self.ptr.add(idx)
    }

    /// # Safety
    /// `idx` must be in bounds and no other reference to it may be live.
    #[inline(always)]
    pub unsafe fn write_at(&self, idx: usize, v: T) {
        debug_assert!(idx < self.buf.len());
        *self.ptr.add(idx) = v;
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// Read-only view. Only call while no traversal is mutating the buffer.
    pub fn as_slice(&self) -> &[T] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.buf.len()) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [T] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.buf.len()) }
    }
}

/// How solver arenas are stored in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Storage {
    /// Full-precision f32: 4 bytes per entry.
    F32,
    /// 16-bit quantized entries with one f32 scale per node:
    /// regrets as i16, strategy sums as u16. 2 bytes per entry.
    Compressed,
}

/// One solver data arena (regrets, strategy sums, or PCFR+ predictions).
pub enum Store {
    F32(ArenaBuf<f32>),
    /// Signed quantization (regrets, predictions): v = q * scale / 32767.
    I16 {
        q: ArenaBuf<i16>,
        /// Block max magnitude, indexed by tree node index.
        scale: ArenaBuf<f32>,
    },
    /// Unsigned quantization (strategy sums, always >= 0): v = q * scale / 65535.
    U16 {
        q: ArenaBuf<u16>,
        scale: ArenaBuf<f32>,
    },
}

impl Store {
    pub fn f32(len: u64) -> Store {
        Store::F32(ArenaBuf::new(len as usize))
    }

    pub fn i16(len: u64, num_nodes: usize) -> Store {
        Store::I16 {
            q: ArenaBuf::new(len as usize),
            scale: ArenaBuf::new(num_nodes),
        }
    }

    pub fn u16(len: u64, num_nodes: usize) -> Store {
        Store::U16 {
            q: ArenaBuf::new(len as usize),
            scale: ArenaBuf::new(num_nodes),
        }
    }

    /// Set every entry to 0. (Not `scale_by(0.0)`: the solver reads a
    /// decision's play off the 16-bit steps alone, so those must go too.)
    pub fn clear(&mut self) {
        match self {
            Store::F32(b) => b.as_mut_slice().fill(0.0),
            Store::I16 { q, scale } => {
                q.as_mut_slice().fill(0);
                scale.as_mut_slice().fill(0.0);
            }
            Store::U16 { q, scale } => {
                q.as_mut_slice().fill(0);
                scale.as_mut_slice().fill(0.0);
            }
        }
    }

    /// Multiply every entry by `k` (> 0).
    pub fn scale_by(&mut self, k: f32) {
        match self {
            Store::F32(b) => b.as_mut_slice().par_iter_mut().for_each(|x| *x *= k),
            Store::I16 { scale, .. } | Store::U16 { scale, .. } => {
                scale.as_mut_slice().iter_mut().for_each(|x| *x *= k)
            }
        }
    }

    /// A copy of this arena (same mode and contents).
    pub fn duplicate(&self) -> Store {
        fn dup<T: Copy + Default>(b: &ArenaBuf<T>) -> ArenaBuf<T> {
            let mut c = ArenaBuf::new(b.len());
            c.as_mut_slice().copy_from_slice(b.as_slice());
            c
        }
        match self {
            Store::F32(b) => Store::F32(dup(b)),
            Store::I16 { q, scale } => Store::I16 {
                q: dup(q),
                scale: dup(scale),
            },
            Store::U16 { q, scale } => Store::U16 {
                q: dup(q),
                scale: dup(scale),
            },
        }
    }

    /// Whether every entry is the +0.0 a new arena holds. Reads all of it.
    pub fn is_blank(&self) -> bool {
        let zeros = |b: &ArenaBuf<f32>| b.as_slice().iter().all(|v| v.to_bits() == 0);
        match self {
            Store::F32(b) => zeros(b),
            Store::I16 { q, scale } => q.as_slice().iter().all(|v| *v == 0) && zeros(scale),
            Store::U16 { q, scale } => q.as_slice().iter().all(|v| *v == 0) && zeros(scale),
        }
    }

    pub fn bytes(&self) -> u64 {
        match self {
            Store::F32(b) => b.len() as u64 * 4,
            Store::I16 { q, scale } => q.len() as u64 * 2 + scale.len() as u64 * 4,
            Store::U16 { q, scale } => q.len() as u64 * 2 + scale.len() as u64 * 4,
        }
    }

    /// Bytes of it that nobody has read or written yet.
    #[cfg(all(feature = "metal", target_os = "macos"))]
    pub(crate) fn untouched_bytes(&self) -> u64 {
        use crate::metal::untouched_bytes as of;
        match self {
            Store::F32(b) => of(b.as_slice()),
            Store::I16 { q, scale } => of(q.as_slice()) + of(scale.as_slice()),
            Store::U16 { q, scale } => of(q.as_slice()) + of(scale.as_slice()),
        }
    }

    /// Decode `len` entries at `offset` into `out` (f32 stores copy directly).
    ///
    /// # Safety
    /// No thread may concurrently write to `offset..offset + len` or `node_idx`'s
    /// scale while this call is running. Concurrent reads are sound.
    #[inline]
    pub unsafe fn read_f32(&self, node_idx: u32, offset: u64, len: usize, out: &mut [f32]) {
        match self {
            Store::F32(b) => out.copy_from_slice(b.read_slice(offset, len)),
            Store::I16 { q, scale } => decode_i16(
                q.read_slice(offset, len),
                scale.read_at(node_idx as usize),
                out,
            ),
            Store::U16 { q, scale } => decode_u16(
                q.read_slice(offset, len),
                scale.read_at(node_idx as usize),
                out,
            ),
        }
    }

    /// `ArenaBuf::touch` for all that is large in here.
    pub fn touch(&mut self) {
        match self {
            Store::F32(b) => b.touch(),
            Store::I16 { q, .. } => q.touch(),
            Store::U16 { q, .. } => q.touch(),
        }
    }

    /// The numbers of `from` at `blocks` (node, offset, length), in this new
    /// store: the two may keep them differently.
    pub fn take_over(&self, from: &Store, blocks: impl ParallelIterator<Item = (u32, u64, usize)>) {
        blocks.for_each_init(Vec::new, |numbers, (node, offset, len)| {
            // SAFETY: no two decisions share numbers.
            unsafe {
                if let Store::I16 { scale, .. } | Store::U16 { scale, .. } = from {
                    if scale.read_at(node as usize) == 0.0 {
                        return; // nothing learned here: a new store says the same
                    }
                }
                numbers.resize(len, 0.0);
                from.read_f32(node, offset, len, numbers);
                self.write_f32(node, offset, len, numbers);
            }
        });
    }

    /// A new store of `len` shares in 16 bits, out of those of each decision
    /// (node, offset, shares).
    pub fn shares<S: std::ops::Deref<Target = [f32]>>(
        len: u64,
        nodes: usize,
        decisions: impl ParallelIterator<Item = (u32, u64, S)>,
    ) -> Store {
        let new = Store::u16(len, nodes);
        decisions.for_each(|(node, offset, shares)| {
            // SAFETY: no two decisions share numbers.
            unsafe { new.write_f32(node, offset, shares.len(), &shares) };
        });
        new
    }

    /// Encode `src` into `len` entries at `offset`, refreshing the node scale.
    ///
    /// # Safety
    /// Same disjointness contract as [`ArenaBuf::slice`].
    #[inline]
    pub unsafe fn write_f32(&self, node_idx: u32, offset: u64, len: usize, src: &[f32]) {
        match self {
            Store::F32(b) => b.slice(offset, len).copy_from_slice(src),
            Store::I16 { q, scale } => {
                scale.write_at(node_idx as usize, encode_i16(src, q.slice(offset, len)))
            }
            Store::U16 { q, scale } => {
                scale.write_at(node_idx as usize, encode_u16(src, q.slice(offset, len)))
            }
        }
    }
}

#[inline]
pub fn decode_i16(q: &[i16], scale: f32, out: &mut [f32]) {
    let k = scale / 32767.0;
    for (o, &v) in out.iter_mut().zip(q.iter()) {
        *o = v as f32 * k;
    }
}

#[inline]
pub fn decode_u16(q: &[u16], scale: f32, out: &mut [f32]) {
    let k = scale / 65535.0;
    for (o, &v) in out.iter_mut().zip(q.iter()) {
        *o = v as f32 * k;
    }
}

/// Quantize `src` into i16 against a caller-provided block max, returning the
/// scale actually stored (0 for a zero or non-finite max => all-zero block).
#[inline]
pub fn quantize_i16(src: &[f32], max: f32, dst: &mut [i16]) -> f32 {
    if !(max > 0.0 && max.is_finite()) {
        dst.fill(0);
        return 0.0;
    }
    let k = 32767.0 / max;
    for (d, &v) in dst.iter_mut().zip(src.iter()) {
        *d = (v * k).round_ties_even() as i16; // `as` saturates
    }
    max
}

/// Quantize non-negative `src` into u16 against a caller-provided block max.
#[inline]
pub fn quantize_u16(src: &[f32], max: f32, dst: &mut [u16]) -> f32 {
    if !(max > 0.0 && max.is_finite()) {
        dst.fill(0);
        return 0.0;
    }
    let k = 65535.0 / max;
    for (d, &v) in dst.iter_mut().zip(src.iter()) {
        *d = (v.max(0.0) * k).round_ties_even() as u16;
    }
    max
}

/// Counter-based random rounding, reproducible across traversal thread orders.
#[inline]
fn rounding_uniform(seed: u64) -> f32 {
    let mut bits = seed.wrapping_add(0x9E3779B97F4A7C15);
    bits = (bits ^ (bits >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    bits = (bits ^ (bits >> 27)).wrapping_mul(0x94D049BB133111EB);
    bits ^= bits >> 31;
    (bits >> 40) as f32 * (1.0 / 16777216.0)
}

#[inline]
fn round_unbiased(value: f32, uniform: f32) -> f32 {
    let floor = value.floor();
    floor + f32::from(uniform < value - floor)
}

/// 1.5 x 2^23: has no fractional bits left, so adding it rounds ties to
/// even and puts the signed integer directly in the low bits.
const WHOLE: f32 = 12_582_912.0;

/// The stochastic round has already selected an integer. Saturate as
/// Rust's casts do, including NaN -> 0 (e.g. zero times an overflowing
/// scale). Throughout this interval WHOLE + q is exact, with q in its
/// low 16 bits. This also vectorizes for short unsigned strategy rows.
#[inline]
fn rounded_code(value: f32, uniform: f32, min: f32, max: f32) -> u32 {
    let q = round_unbiased(value, uniform);
    let q = if q.is_nan() { 0.0 } else { q.clamp(min, max) };
    (WHOLE + q).to_bits()
}

/// Unbiased traversal-time quantization retains updates smaller than half a
/// quantization step in expectation, instead of dropping them every iteration.
/// Save/load and GPU transfers retain the deterministic roundtrip encoders.
#[inline]
pub fn quantize_i16_unbiased(src: &[f32], max: f32, dst: &mut [i16], seed: u64) -> f32 {
    if !(max > 0.0 && max.is_finite()) {
        dst.fill(0);
        return 0.0;
    }
    let k = 32767.0 / max;
    // Share one threshold across the block. Rounding then commutes with hand
    // permutations and preserves the suit symmetry used by the traversal.
    let uniform = rounding_uniform(seed);
    for (d, &v) in dst.iter_mut().zip(src.iter()) {
        let q = rounded_code(v * k, uniform, -32768.0, 32767.0) as i16;
        let q = if v == max { 32767 } else { q };
        *d = if v == -max { -32767 } else { q };
    }
    max
}

#[inline]
pub fn quantize_u16_unbiased(src: &[f32], max: f32, dst: &mut [u16], seed: u64) -> f32 {
    if !(max > 0.0 && max.is_finite()) {
        dst.fill(0);
        return 0.0;
    }
    let k = 65535.0 / max;
    let uniform = rounding_uniform(seed);
    for (d, &v) in dst.iter_mut().zip(src.iter()) {
        let q = rounded_code(v.max(0.0) * k, uniform, 0.0, 65535.0) as u16;
        *d = if v == max { 65535 } else { q };
    }
    max
}

/// Quantize `src` into i16, returning the scale (block max |v|).
#[inline]
pub fn encode_i16(src: &[f32], dst: &mut [i16]) -> f32 {
    // (without a sign, bits are in the order of the numbers)
    let max = src.iter().fold(0, |m: u32, v| m.max(v.abs().to_bits()));
    let max = f32::from_bits(max);
    let k = 32767.0 / max;
    if !(max.is_finite() && k.is_finite()) {
        let mut m = 0f32;
        for &v in src {
            m = m.max(v.abs());
        }
        return quantize_i16(src, m, dst);
    }
    for (d, v) in dst.iter_mut().zip(src) {
        *d = (v * k + WHOLE).to_bits() as i16;
    }
    max
}

/// Quantize non-negative `src` into u16, returning the scale (block max).
#[inline]
pub fn encode_u16(src: &[f32], dst: &mut [u16]) -> f32 {
    let mut m = 0f32;
    for &v in src {
        m = m.max(v);
    }
    quantize_u16(src, m, dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_i16_matches_scalar_quantize_i16_to_the_bit() {
        let mut seed = 1u64;
        let mut random = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            seed >> 32
        };
        let odd = [
            0.0,
            -0.0,
            f32::NAN,
            f32::INFINITY,
            f32::MAX,
            f32::MIN_POSITIVE,
        ];
        for round in 0..20_000 {
            let size = f32::from_bits(random() as u32 % f32::INFINITY.to_bits());
            let mut block: Vec<f32> = (0..random() % 40)
                .map(|_| size * (random() as f32 / 2f32.powi(31) - 1.0))
                .collect();
            if let (0, Some(x)) = (round % 4, block.last_mut()) {
                *x = odd[random() as usize % odd.len()];
            }
            let (mut got, mut wanted) = (vec![1; block.len()], vec![2; block.len()]);
            let s_got = encode_i16(&block, &mut got);
            let m = block.iter().fold(0f32, |m, &v| m.max(v.abs()));
            let s_want = quantize_i16(&block, m, &mut wanted);
            assert_eq!(s_got.to_bits(), s_want.to_bits(), "{block:?}");
            assert_eq!(got, wanted, "{block:?}");
        }
    }

    #[test]
    fn traversal_rounding_preserves_small_updates_in_expectation() {
        let mut signed_total = [0i64; 4];
        let mut unsigned_total = [0u64; 2];
        let signed = [1.0, -1.0, 0.000002, -0.000002];
        let unsigned = [1.0, 0.000002];
        let count = 32768;
        for seed in 1..=count {
            let mut q = [0i16; 4];
            let mut u = [0u16; 2];
            quantize_i16_unbiased(&signed, 1.0, &mut q, seed);
            quantize_u16_unbiased(&unsigned, 1.0, &mut u, seed);
            assert_eq!(&q[..2], &[32767, -32767]);
            assert_eq!(u[0], 65535);
            for i in 0..4 {
                signed_total[i] += q[i] as i64;
            }
            for i in 0..2 {
                unsigned_total[i] += u[i] as u64;
            }
        }
        for i in 2..4 {
            let mean = signed_total[i] as f64 / count as f64;
            let expected = signed[i] as f64 * 32767.0;
            assert!((mean - expected).abs() < 0.008, "{mean} vs {expected}");
        }
        let mean = unsigned_total[1] as f64 / count as f64;
        assert!((mean - unsigned[1] as f64 * 65535.0).abs() < 0.008);
        // Nearest rounding discards these updates entirely.
        let mut q = [0i16; 4];
        quantize_i16(&signed, 1.0, &mut q);
        assert_eq!(&q[2..], &[0, 0]);
    }

    #[test]
    fn traversal_rounding_is_reproducible_and_roundtrips_exactly() {
        let src = [0.000002, -0.000003, 100.25, -90.5];
        let mut first = [0i16; 4];
        let scale = quantize_i16_unbiased(&src, 100.25, &mut first, 123456);
        let mut repeat = [0i16; 4];
        quantize_i16_unbiased(&src, 100.25, &mut repeat, 123456);
        assert_eq!(first, repeat);
        let mut same = [0i16; 4];
        quantize_i16_unbiased(&[1.0, 0.000002, 0.000002, 0.000002], 1.0, &mut same, 123456);
        assert!(same[1..].iter().all(|v| *v == same[1]));
        let mut decoded = [0.0; 4];
        decode_i16(&first, scale, &mut decoded);
        let mut restored = [0i16; 4];
        assert_eq!(encode_i16(&decoded, &mut restored), scale);
        assert_eq!(first, restored);
        for max in [0.0, f32::NAN, f32::INFINITY] {
            assert_eq!(quantize_i16_unbiased(&src, max, &mut repeat, 1), 0.0);
            assert_eq!(repeat, [0; 4]);
        }
    }

    /// Vector rounding must match the original saturating casts.
    #[test]
    fn traversal_rounding_in_vectors_is_the_plain_one() {
        let mut k = 5u32;
        let mut next = move || {
            k = k.wrapping_mul(1664525).wrapping_add(1013904223);
            (k >> 8) as f32 / (1u32 << 24) as f32
        };
        for seed in 0..200 {
            let len = 1 + seed as usize * 7;
            let size = 10f32.powf(12.0 * next() - 6.0);
            let mut src: Vec<f32> = (0..len)
                .map(|_| size * (2.0 * next() - 1.0) * 10f32.powf(-6.0 * next()))
                .collect();
            let max = match seed {
                0 => f32::from_bits(1),
                1 => f32::MIN_POSITIVE,
                2 => f32::MAX,
                _ => src.iter().fold(0f32, |m, v| m.max(v.abs())),
            };
            src.extend([0.0, -0.0, max, -max, f32::NAN]);
            // beyond the block's maximum, which `as i16` pins to the ends
            src.extend([max * 2.0, max * -2.0, f32::INFINITY, f32::NEG_INFINITY]);
            let mut got = vec![0i16; src.len()];
            let mut unsigned = vec![0u16; src.len()];
            quantize_i16_unbiased(&src, max, &mut got, seed);
            quantize_u16_unbiased(&src, max, &mut unsigned, seed);
            let scale = 32767.0 / max;
            let unsigned_scale = 65535.0 / max;
            let uniform = rounding_uniform(seed);
            for ((&v, &got), &code) in src.iter().zip(&got).zip(&unsigned) {
                let want = if v == max {
                    32767
                } else if v == -max {
                    -32767
                } else {
                    round_unbiased(v * scale, uniform) as i16
                };
                assert_eq!(got, want, "{v} of {max}, seed {seed}");
                let want = if v == max {
                    65535
                } else {
                    round_unbiased(v.max(0.0) * unsigned_scale, uniform) as u16
                };
                assert_eq!(code, want, "{v} of {max}, seed {seed}");
            }
        }
    }

    #[test]
    fn i16_roundtrip_accuracy() {
        let src: Vec<f32> = (0..1000)
            .map(|i| ((i as f32 * 0.7).sin() * 1500.0) - 200.0)
            .collect();
        let mut q = vec![0i16; src.len()];
        let scale = encode_i16(&src, &mut q);
        let mut back = vec![0f32; src.len()];
        decode_i16(&q, scale, &mut back);
        let tol = scale / 32767.0 * 0.5 + 1e-6;
        for (a, b) in src.iter().zip(back.iter()) {
            assert!(
                (a - b).abs() <= tol,
                "roundtrip error {a} vs {b} (tol {tol})"
            );
        }
        // re-encoding the decoded values is exactly stable
        let mut q2 = vec![0i16; src.len()];
        let scale2 = encode_i16(&back, &mut q2);
        assert_eq!(scale, scale2);
        assert_eq!(q, q2);
    }

    #[test]
    fn u16_roundtrip_accuracy() {
        let src: Vec<f32> = (0..1000)
            .map(|i| (i as f32 * 0.37).cos().abs() * 9.5)
            .collect();
        let mut q = vec![0u16; src.len()];
        let scale = encode_u16(&src, &mut q);
        let mut back = vec![0f32; src.len()];
        decode_u16(&q, scale, &mut back);
        let tol = scale / 65535.0 * 0.5 + 1e-6;
        for (a, b) in src.iter().zip(back.iter()) {
            assert!(
                (a - b).abs() <= tol,
                "roundtrip error {a} vs {b} (tol {tol})"
            );
        }
    }

    #[test]
    fn zero_and_nonfinite_blocks() {
        let mut q = vec![7i16; 4];
        assert_eq!(encode_i16(&[0.0; 4], &mut q), 0.0);
        assert_eq!(q, vec![0; 4]);
        let mut q = vec![7i16; 2];
        assert_eq!(encode_i16(&[f32::NAN, f32::INFINITY], &mut q), 0.0);
        assert_eq!(q, vec![0; 2]);
    }
}
