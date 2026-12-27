//! Standalone zero-dependency W8A8 INT8 SIMD GEMM benchmark & bit-exactness check.
//!
//! Pairs with `tools/qat_w8a8/qat_w8a8.py` for compressing CPU-evaluated poker
//! value networks (`leaf_net_v4.bin`, `tools/turnnet`) ~4x in size and ~2.5-5x
//! in CPU throughput with bit-identical `i32` dot products across:
//! - x86-64 AVX-512-VNNI (4x4 register-blocked `vpdpbusd`, `a_u8 = a_i8 + 128`, `-128 * row_sum`)
//! - x86-64 AVX2 (2x4 register-blocked `abs + sign + maddubs + madd`, zero i16 saturation since `2*127*127 = 32,258 < 32,767`)
//! - ARM64 NEON dotprod (4x4 register-blocked `vdotq_s32`) + base NEON fallback (`vmull_s8 + vpadalq_s16`)
//! - Portable scalar fallback
//!
//! Run:
//!   `cargo run --release -p solver --example w8a8_gemm_bench`

use std::hint::black_box;
use std::time::Instant;

const EPS: f32 = 1e-12;
const PAD: usize = 64;

#[derive(Clone, Debug)]
struct W8A8Linear {
    out_features: usize,
    in_features: usize,
    in_pad: usize,
    w_q: Vec<i8>,
    w_scale: Vec<f32>,
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
    w_row_sum: Vec<i32>,
    bias: Vec<f32>,
}

impl W8A8Linear {
    fn from_fp32(out_features: usize, in_features: usize, w_f32: &[f32], bias: Vec<f32>) -> Self {
        assert_eq!(w_f32.len(), out_features * in_features);
        assert_eq!(bias.len(), out_features);
        assert!(
            in_features <= 65_536,
            "in_features must be <= 65536 to guarantee zero i32 accumulator overflow in VNNI/SIMD"
        );
        let in_pad = in_features.div_ceil(PAD) * PAD;
        let mut w_q = vec![0i8; out_features * in_pad];
        let mut w_scale = vec![0.0f32; out_features];
        let mut w_row_sum = vec![0i32; out_features];
        for r in 0..out_features {
            let row = &w_f32[r * in_features..(r + 1) * in_features];
            let mut amax = 0.0f32;
            for &v in row {
                let a = v.abs();
                if !a.is_finite() {
                    amax = f32::NAN;
                    break;
                }
                if a > amax {
                    amax = a;
                }
            }
            if !amax.is_finite() || amax <= EPS {
                continue;
            }
            w_scale[r] = amax / 127.0;
            let inv_s = 127.0 / amax;
            let dst = &mut w_q[r * in_pad..r * in_pad + in_features];
            let mut rsum = 0i32;
            for (d, &v) in dst.iter_mut().zip(row) {
                let q = (v * inv_s).round_ties_even().clamp(-127.0, 127.0) as i8;
                *d = q;
                rsum += q as i32;
            }
            w_row_sum[r] = rsum;
        }
        Self {
            out_features,
            in_features,
            in_pad,
            w_q,
            w_scale,
            w_row_sum,
            bias,
        }
    }

    fn quantize_rows(&self, x: &[f32], m: usize, xq_out: &mut Vec<i8>, xscale_out: &mut Vec<f32>) {
        let expected = m
            .checked_mul(self.in_features)
            .expect("m * in_features overflow");
        assert_eq!(x.len(), expected, "input slice length mismatch");
        let padded = m.checked_mul(self.in_pad).expect("m * in_pad overflow");
        xq_out.resize(padded, 0);
        xscale_out.resize(m, 0.0);
        #[cfg(target_arch = "aarch64")]
        {
            // SAFETY: NEON is mandatory on all aarch64 targets and lengths are validated above.
            unsafe {
                self.quantize_rows_neon(x, m, xq_out, xscale_out);
            }
            return;
        }
        #[allow(unreachable_code)]
        self.quantize_rows_scalar(x, m, xq_out, xscale_out);
    }

    fn quantize_rows_scalar(&self, x: &[f32], m: usize, xq_out: &mut [i8], xscale_out: &mut [f32]) {
        for t in 0..m {
            let xr = &x[t * self.in_features..(t + 1) * self.in_features];
            let qr = &mut xq_out[t * self.in_pad..(t + 1) * self.in_pad];
            let mut amax = 0.0f32;
            for &v in xr {
                let a = v.abs();
                if !a.is_finite() {
                    amax = f32::NAN;
                    break;
                }
                if a > amax {
                    amax = a;
                }
            }
            if !amax.is_finite() || amax <= EPS {
                xscale_out[t] = 0.0;
                qr.fill(0);
                continue;
            }
            xscale_out[t] = amax / 127.0;
            let inv_s = 127.0 / amax;
            for (dst, &v) in qr[..self.in_features].iter_mut().zip(xr) {
                *dst = (v * inv_s).round_ties_even().clamp(-127.0, 127.0) as i8;
            }
            qr[self.in_features..].fill(0);
        }
    }

    #[cfg(target_arch = "aarch64")]
    #[target_feature(enable = "neon")]
    unsafe fn quantize_rows_neon(
        &self,
        x: &[f32],
        m: usize,
        xq_out: &mut [i8],
        xscale_out: &mut [f32],
    ) {
        use std::arch::aarch64::*;
        let in_d = self.in_features;
        let in_pad = self.in_pad;
        let v_lo16 = vdupq_n_s16(-127);
        let v_hi16 = vdupq_n_s16(127);
        for t in 0..m {
            let xr = &x[t * in_d..(t + 1) * in_d];
            let qr = &mut xq_out[t * in_pad..(t + 1) * in_pad];
            let mut k = 0;
            let mut vmx0 = vdupq_n_f32(0.0);
            let mut vmx1 = vdupq_n_f32(0.0);
            let mut vmx2 = vdupq_n_f32(0.0);
            let mut vmx3 = vdupq_n_f32(0.0);
            while k + 16 <= in_d {
                vmx0 = vmaxq_f32(vmx0, vabsq_f32(vld1q_f32(xr.as_ptr().add(k))));
                vmx1 = vmaxq_f32(vmx1, vabsq_f32(vld1q_f32(xr.as_ptr().add(k + 4))));
                vmx2 = vmaxq_f32(vmx2, vabsq_f32(vld1q_f32(xr.as_ptr().add(k + 8))));
                vmx3 = vmaxq_f32(vmx3, vabsq_f32(vld1q_f32(xr.as_ptr().add(k + 12))));
                k += 16;
            }
            while k + 4 <= in_d {
                vmx0 = vmaxq_f32(vmx0, vabsq_f32(vld1q_f32(xr.as_ptr().add(k))));
                k += 4;
            }
            let mut amax = vmaxvq_f32(vmaxq_f32(vmaxq_f32(vmx0, vmx1), vmaxq_f32(vmx2, vmx3)));
            for &v in &xr[k..] {
                let a = v.abs();
                if !a.is_finite() {
                    amax = f32::NAN;
                    break;
                }
                if a > amax {
                    amax = a;
                }
            }
            if !amax.is_finite() || amax <= EPS {
                xscale_out[t] = 0.0;
                qr.fill(0);
                continue;
            }
            xscale_out[t] = amax / 127.0;
            let inv_s = 127.0 / amax;
            let vinv = vdupq_n_f32(inv_s);
            k = 0;
            while k + 16 <= in_d {
                let q0 = vcvtnq_s32_f32(vmulq_f32(vld1q_f32(xr.as_ptr().add(k)), vinv));
                let q1 = vcvtnq_s32_f32(vmulq_f32(vld1q_f32(xr.as_ptr().add(k + 4)), vinv));
                let q2 = vcvtnq_s32_f32(vmulq_f32(vld1q_f32(xr.as_ptr().add(k + 8)), vinv));
                let q3 = vcvtnq_s32_f32(vmulq_f32(vld1q_f32(xr.as_ptr().add(k + 12)), vinv));
                let s01 = vminq_s16(
                    vmaxq_s16(vcombine_s16(vqmovn_s32(q0), vqmovn_s32(q1)), v_lo16),
                    v_hi16,
                );
                let s23 = vminq_s16(
                    vmaxq_s16(vcombine_s16(vqmovn_s32(q2), vqmovn_s32(q3)), v_lo16),
                    v_hi16,
                );
                vst1q_s8(
                    qr.as_mut_ptr().add(k),
                    vcombine_s8(vqmovn_s16(s01), vqmovn_s16(s23)),
                );
                k += 16;
            }
            for (dst, &v) in qr[k..in_d].iter_mut().zip(&xr[k..in_d]) {
                *dst = (v * inv_s).round_ties_even().clamp(-127.0, 127.0) as i8;
            }
            qr[in_d..].fill(0);
        }
    }

    fn forward_quantized(&self, xq: &[i8], xs: &[f32], m: usize, y_out: &mut [f32]) {
        let need_xq = m.checked_mul(self.in_pad).expect("m * in_pad overflow");
        let need_y = m
            .checked_mul(self.out_features)
            .expect("m * out_features overflow");
        assert!(xq.len() >= need_xq, "xq shorter than m * in_pad");
        assert!(xs.len() >= m, "xs shorter than m");
        assert!(y_out.len() >= need_y, "y_out shorter than m * out_features");
        #[cfg(target_arch = "x86_64")]
        {
            if std::arch::is_x86_feature_detected!("avx512vnni")
                && std::arch::is_x86_feature_detected!("avx512bw")
                && std::arch::is_x86_feature_detected!("avx512f")
            {
                unsafe {
                    self.gemm_avx512_vnni(xq, xs, m, y_out);
                }
                return;
            }
            if std::arch::is_x86_feature_detected!("avx2") {
                unsafe {
                    self.gemm_avx2(xq, xs, m, y_out);
                }
                return;
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            #[cfg(target_endian = "little")]
            if std::arch::is_aarch64_feature_detected!("dotprod") {
                unsafe {
                    self.gemm_neon_dotprod(xq, xs, m, y_out);
                }
                return;
            }
            unsafe {
                self.gemm_neon(xq, xs, m, y_out);
            }
            return;
        }
        #[allow(unreachable_code)]
        self.gemm_scalar(xq, xs, m, y_out);
    }

    fn backend_name() -> &'static str {
        #[cfg(target_arch = "x86_64")]
        {
            if std::arch::is_x86_feature_detected!("avx512vnni")
                && std::arch::is_x86_feature_detected!("avx512bw")
                && std::arch::is_x86_feature_detected!("avx512f")
            {
                return "x86_64 AVX-512-VNNI (4x4 blocked)";
            }
            if std::arch::is_x86_feature_detected!("avx2") {
                return "x86_64 AVX2 (2x4 blocked)";
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            #[cfg(target_endian = "little")]
            if std::arch::is_aarch64_feature_detected!("dotprod") {
                return "aarch64 NEON dotprod vdotq_s32 (4x4 blocked)";
            }
            return "aarch64 NEON vmull_s8";
        }
        #[allow(unreachable_code)]
        "scalar"
    }

    fn gemm_scalar(&self, xq: &[i8], xs: &[f32], m: usize, y_out: &mut [f32]) {
        let k_len = self.in_features;
        let in_pad = self.in_pad;
        for t in 0..m {
            let xr = &xq[t * in_pad..t * in_pad + k_len];
            let xsc = xs[t];
            let yr = &mut y_out[t * self.out_features..(t + 1) * self.out_features];
            for r in 0..self.out_features {
                let wr = &self.w_q[r * in_pad..r * in_pad + k_len];
                let mut acc = 0i64;
                for (&a, &b) in xr.iter().zip(wr) {
                    acc += (a as i64) * (b as i64);
                }
                yr[r] = (acc as f32) * (xsc * self.w_scale[r]) + self.bias[r];
            }
        }
    }

    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    #[target_feature(enable = "neon,dotprod")]
    unsafe fn gemm_neon_dotprod(&self, xq: &[i8], xs: &[f32], m: usize, y_out: &mut [f32]) {
        use std::arch::aarch64::*;
        let in_pad = self.in_pad;
        let out_d = self.out_features;
        let mut t = 0;
        while t + 4 <= m {
            let x0 = xq.as_ptr().add(t * in_pad);
            let x1 = xq.as_ptr().add((t + 1) * in_pad);
            let x2 = xq.as_ptr().add((t + 2) * in_pad);
            let x3 = xq.as_ptr().add((t + 3) * in_pad);
            let (xs0, xs1, xs2, xs3) = (xs[t], xs[t + 1], xs[t + 2], xs[t + 3]);
            let mut r = 0;
            while r + 4 <= out_d {
                let w0 = self.w_q.as_ptr().add(r * in_pad);
                let w1 = self.w_q.as_ptr().add((r + 1) * in_pad);
                let w2 = self.w_q.as_ptr().add((r + 2) * in_pad);
                let w3 = self.w_q.as_ptr().add((r + 3) * in_pad);
                let (mut a00, mut a01, mut a02, mut a03) = (
                    vdupq_n_s32(0),
                    vdupq_n_s32(0),
                    vdupq_n_s32(0),
                    vdupq_n_s32(0),
                );
                let (mut a10, mut a11, mut a12, mut a13) = (a00, a00, a00, a00);
                let (mut a20, mut a21, mut a22, mut a23) = (a00, a00, a00, a00);
                let (mut a30, mut a31, mut a32, mut a33) = (a00, a00, a00, a00);
                let mut k = 0;
                while k < in_pad {
                    let vx0 = vld1q_s8(x0.add(k));
                    let vx1 = vld1q_s8(x1.add(k));
                    let vx2 = vld1q_s8(x2.add(k));
                    let vx3 = vld1q_s8(x3.add(k));
                    let vw0 = vld1q_s8(w0.add(k));
                    let vw1 = vld1q_s8(w1.add(k));
                    let vw2 = vld1q_s8(w2.add(k));
                    let vw3 = vld1q_s8(w3.add(k));
                    a00 = vdotq_s32(a00, vx0, vw0);
                    a01 = vdotq_s32(a01, vx0, vw1);
                    a02 = vdotq_s32(a02, vx0, vw2);
                    a03 = vdotq_s32(a03, vx0, vw3);
                    a10 = vdotq_s32(a10, vx1, vw0);
                    a11 = vdotq_s32(a11, vx1, vw1);
                    a12 = vdotq_s32(a12, vx1, vw2);
                    a13 = vdotq_s32(a13, vx1, vw3);
                    a20 = vdotq_s32(a20, vx2, vw0);
                    a21 = vdotq_s32(a21, vx2, vw1);
                    a22 = vdotq_s32(a22, vx2, vw2);
                    a23 = vdotq_s32(a23, vx2, vw3);
                    a30 = vdotq_s32(a30, vx3, vw0);
                    a31 = vdotq_s32(a31, vx3, vw1);
                    a32 = vdotq_s32(a32, vx3, vw2);
                    a33 = vdotq_s32(a33, vx3, vw3);
                    k += 16;
                }
                let dots = [
                    [
                        vaddvq_s32(a00),
                        vaddvq_s32(a01),
                        vaddvq_s32(a02),
                        vaddvq_s32(a03),
                    ],
                    [
                        vaddvq_s32(a10),
                        vaddvq_s32(a11),
                        vaddvq_s32(a12),
                        vaddvq_s32(a13),
                    ],
                    [
                        vaddvq_s32(a20),
                        vaddvq_s32(a21),
                        vaddvq_s32(a22),
                        vaddvq_s32(a23),
                    ],
                    [
                        vaddvq_s32(a30),
                        vaddvq_s32(a31),
                        vaddvq_s32(a32),
                        vaddvq_s32(a33),
                    ],
                ];
                let xss = [xs0, xs1, xs2, xs3];
                for dt in 0..4 {
                    let ybase = (t + dt) * out_d + r;
                    for dr in 0..4 {
                        y_out[ybase + dr] = (dots[dt][dr] as f32)
                            * (xss[dt] * self.w_scale[r + dr])
                            + self.bias[r + dr];
                    }
                }
                r += 4;
            }
            while r < out_d {
                let wr = self.w_q.as_ptr().add(r * in_pad);
                let (mut a0, mut a1, mut a2, mut a3) = (
                    vdupq_n_s32(0),
                    vdupq_n_s32(0),
                    vdupq_n_s32(0),
                    vdupq_n_s32(0),
                );
                let mut k = 0;
                while k < in_pad {
                    let vw = vld1q_s8(wr.add(k));
                    a0 = vdotq_s32(a0, vld1q_s8(x0.add(k)), vw);
                    a1 = vdotq_s32(a1, vld1q_s8(x1.add(k)), vw);
                    a2 = vdotq_s32(a2, vld1q_s8(x2.add(k)), vw);
                    a3 = vdotq_s32(a3, vld1q_s8(x3.add(k)), vw);
                    k += 16;
                }
                let ws = self.w_scale[r];
                let b = self.bias[r];
                y_out[t * out_d + r] = (vaddvq_s32(a0) as f32) * (xs0 * ws) + b;
                y_out[(t + 1) * out_d + r] = (vaddvq_s32(a1) as f32) * (xs1 * ws) + b;
                y_out[(t + 2) * out_d + r] = (vaddvq_s32(a2) as f32) * (xs2 * ws) + b;
                y_out[(t + 3) * out_d + r] = (vaddvq_s32(a3) as f32) * (xs3 * ws) + b;
                r += 1;
            }
            t += 4;
        }
        while t < m {
            let xr = xq.as_ptr().add(t * in_pad);
            let xsc = xs[t];
            let yr = &mut y_out[t * out_d..(t + 1) * out_d];
            let mut r = 0;
            while r + 4 <= out_d {
                let w0 = self.w_q.as_ptr().add(r * in_pad);
                let w1 = self.w_q.as_ptr().add((r + 1) * in_pad);
                let w2 = self.w_q.as_ptr().add((r + 2) * in_pad);
                let w3 = self.w_q.as_ptr().add((r + 3) * in_pad);
                let (mut a0, mut a1, mut a2, mut a3) = (
                    vdupq_n_s32(0),
                    vdupq_n_s32(0),
                    vdupq_n_s32(0),
                    vdupq_n_s32(0),
                );
                let mut k = 0;
                while k < in_pad {
                    let vx = vld1q_s8(xr.add(k));
                    a0 = vdotq_s32(a0, vx, vld1q_s8(w0.add(k)));
                    a1 = vdotq_s32(a1, vx, vld1q_s8(w1.add(k)));
                    a2 = vdotq_s32(a2, vx, vld1q_s8(w2.add(k)));
                    a3 = vdotq_s32(a3, vx, vld1q_s8(w3.add(k)));
                    k += 16;
                }
                yr[r] = (vaddvq_s32(a0) as f32) * (xsc * self.w_scale[r]) + self.bias[r];
                yr[r + 1] =
                    (vaddvq_s32(a1) as f32) * (xsc * self.w_scale[r + 1]) + self.bias[r + 1];
                yr[r + 2] =
                    (vaddvq_s32(a2) as f32) * (xsc * self.w_scale[r + 2]) + self.bias[r + 2];
                yr[r + 3] =
                    (vaddvq_s32(a3) as f32) * (xsc * self.w_scale[r + 3]) + self.bias[r + 3];
                r += 4;
            }
            while r < out_d {
                let wr = self.w_q.as_ptr().add(r * in_pad);
                let mut acc = vdupq_n_s32(0);
                let mut k = 0;
                while k < in_pad {
                    acc = vdotq_s32(acc, vld1q_s8(xr.add(k)), vld1q_s8(wr.add(k)));
                    k += 16;
                }
                yr[r] = (vaddvq_s32(acc) as f32) * (xsc * self.w_scale[r]) + self.bias[r];
                r += 1;
            }
            t += 1;
        }
    }

    #[cfg(target_arch = "aarch64")]
    #[target_feature(enable = "neon")]
    unsafe fn gemm_neon(&self, xq: &[i8], xs: &[f32], m: usize, y_out: &mut [f32]) {
        use std::arch::aarch64::*;
        let in_pad = self.in_pad;
        for t in 0..m {
            let xr = xq.as_ptr().add(t * in_pad);
            let xsc = xs[t];
            let yr = &mut y_out[t * self.out_features..(t + 1) * self.out_features];
            for r in 0..self.out_features {
                let wr = self.w_q.as_ptr().add(r * in_pad);
                let mut acc0 = vdupq_n_s32(0);
                let mut acc1 = vdupq_n_s32(0);
                let mut k = 0;
                while k < in_pad {
                    let vx = vld1q_s8(xr.add(k));
                    let vw = vld1q_s8(wr.add(k));
                    acc0 = vpadalq_s16(acc0, vmull_s8(vget_low_s8(vx), vget_low_s8(vw)));
                    acc1 = vpadalq_s16(acc1, vmull_s8(vget_high_s8(vx), vget_high_s8(vw)));
                    k += 16;
                }
                let acc = vaddvq_s32(vaddq_s32(acc0, acc1));
                yr[r] = (acc as f32) * (xsc * self.w_scale[r]) + self.bias[r];
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    #[inline]
    unsafe fn hsum_avx2(v: std::arch::x86_64::__m256i) -> i32 {
        use std::arch::x86_64::*;
        let lo = _mm256_castsi256_si128(v);
        let hi = _mm256_extracti128_si256(v, 1);
        let s = _mm_add_epi32(lo, hi);
        let s = _mm_add_epi32(s, _mm_srli_si128(s, 8));
        let s = _mm_add_epi32(s, _mm_srli_si128(s, 4));
        _mm_cvtsi128_si32(s)
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn gemm_avx2(&self, xq: &[i8], xs: &[f32], m: usize, y_out: &mut [f32]) {
        use std::arch::x86_64::*;
        let in_pad = self.in_pad;
        let out_d = self.out_features;
        let ones16 = _mm256_set1_epi16(1);
        let mut t = 0;
        while t + 2 <= m {
            let x0 = xq.as_ptr().add(t * in_pad);
            let x1 = xq.as_ptr().add((t + 1) * in_pad);
            let (xs0, xs1) = (xs[t], xs[t + 1]);
            let mut r = 0;
            while r + 4 <= out_d {
                let w0 = self.w_q.as_ptr().add(r * in_pad);
                let w1 = self.w_q.as_ptr().add((r + 1) * in_pad);
                let w2 = self.w_q.as_ptr().add((r + 2) * in_pad);
                let w3 = self.w_q.as_ptr().add((r + 3) * in_pad);
                let (mut a00, mut a01, mut a02, mut a03) = (
                    _mm256_setzero_si256(),
                    _mm256_setzero_si256(),
                    _mm256_setzero_si256(),
                    _mm256_setzero_si256(),
                );
                let (mut a10, mut a11, mut a12, mut a13) = (a00, a00, a00, a00);
                let mut k = 0;
                while k < in_pad {
                    let vx0 = _mm256_loadu_si256(x0.add(k).cast::<__m256i>());
                    let vx1 = _mm256_loadu_si256(x1.add(k).cast::<__m256i>());
                    let ax0 = _mm256_abs_epi8(vx0);
                    let ax1 = _mm256_abs_epi8(vx1);

                    let vw0 = _mm256_loadu_si256(w0.add(k).cast::<__m256i>());
                    a00 = _mm256_add_epi32(
                        a00,
                        _mm256_madd_epi16(
                            _mm256_maddubs_epi16(ax0, _mm256_sign_epi8(vw0, vx0)),
                            ones16,
                        ),
                    );
                    a10 = _mm256_add_epi32(
                        a10,
                        _mm256_madd_epi16(
                            _mm256_maddubs_epi16(ax1, _mm256_sign_epi8(vw0, vx1)),
                            ones16,
                        ),
                    );

                    let vw1 = _mm256_loadu_si256(w1.add(k).cast::<__m256i>());
                    a01 = _mm256_add_epi32(
                        a01,
                        _mm256_madd_epi16(
                            _mm256_maddubs_epi16(ax0, _mm256_sign_epi8(vw1, vx0)),
                            ones16,
                        ),
                    );
                    a11 = _mm256_add_epi32(
                        a11,
                        _mm256_madd_epi16(
                            _mm256_maddubs_epi16(ax1, _mm256_sign_epi8(vw1, vx1)),
                            ones16,
                        ),
                    );

                    let vw2 = _mm256_loadu_si256(w2.add(k).cast::<__m256i>());
                    a02 = _mm256_add_epi32(
                        a02,
                        _mm256_madd_epi16(
                            _mm256_maddubs_epi16(ax0, _mm256_sign_epi8(vw2, vx0)),
                            ones16,
                        ),
                    );
                    a12 = _mm256_add_epi32(
                        a12,
                        _mm256_madd_epi16(
                            _mm256_maddubs_epi16(ax1, _mm256_sign_epi8(vw2, vx1)),
                            ones16,
                        ),
                    );

                    let vw3 = _mm256_loadu_si256(w3.add(k).cast::<__m256i>());
                    a03 = _mm256_add_epi32(
                        a03,
                        _mm256_madd_epi16(
                            _mm256_maddubs_epi16(ax0, _mm256_sign_epi8(vw3, vx0)),
                            ones16,
                        ),
                    );
                    a13 = _mm256_add_epi32(
                        a13,
                        _mm256_madd_epi16(
                            _mm256_maddubs_epi16(ax1, _mm256_sign_epi8(vw3, vx1)),
                            ones16,
                        ),
                    );
                    k += 32;
                }
                let d0 = [
                    Self::hsum_avx2(a00),
                    Self::hsum_avx2(a01),
                    Self::hsum_avx2(a02),
                    Self::hsum_avx2(a03),
                ];
                let d1 = [
                    Self::hsum_avx2(a10),
                    Self::hsum_avx2(a11),
                    Self::hsum_avx2(a12),
                    Self::hsum_avx2(a13),
                ];
                for dr in 0..4 {
                    let ws = self.w_scale[r + dr];
                    let b = self.bias[r + dr];
                    y_out[t * out_d + r + dr] = (d0[dr] as f32) * (xs0 * ws) + b;
                    y_out[(t + 1) * out_d + r + dr] = (d1[dr] as f32) * (xs1 * ws) + b;
                }
                r += 4;
            }
            while r < out_d {
                let wr = self.w_q.as_ptr().add(r * in_pad);
                let (mut a0, mut a1) = (_mm256_setzero_si256(), _mm256_setzero_si256());
                let mut k = 0;
                while k < in_pad {
                    let vx0 = _mm256_loadu_si256(x0.add(k).cast::<__m256i>());
                    let vx1 = _mm256_loadu_si256(x1.add(k).cast::<__m256i>());
                    let vw = _mm256_loadu_si256(wr.add(k).cast::<__m256i>());
                    a0 = _mm256_add_epi32(
                        a0,
                        _mm256_madd_epi16(
                            _mm256_maddubs_epi16(_mm256_abs_epi8(vx0), _mm256_sign_epi8(vw, vx0)),
                            ones16,
                        ),
                    );
                    a1 = _mm256_add_epi32(
                        a1,
                        _mm256_madd_epi16(
                            _mm256_maddubs_epi16(_mm256_abs_epi8(vx1), _mm256_sign_epi8(vw, vx1)),
                            ones16,
                        ),
                    );
                    k += 32;
                }
                let ws = self.w_scale[r];
                let b = self.bias[r];
                y_out[t * out_d + r] = (Self::hsum_avx2(a0) as f32) * (xs0 * ws) + b;
                y_out[(t + 1) * out_d + r] = (Self::hsum_avx2(a1) as f32) * (xs1 * ws) + b;
                r += 1;
            }
            t += 2;
        }
        while t < m {
            let xr = xq.as_ptr().add(t * in_pad);
            let xsc = xs[t];
            let yr = &mut y_out[t * out_d..(t + 1) * out_d];
            for r in 0..out_d {
                let wr = self.w_q.as_ptr().add(r * in_pad);
                let mut acc = _mm256_setzero_si256();
                let mut k = 0;
                while k < in_pad {
                    let vx = _mm256_loadu_si256(xr.add(k).cast::<__m256i>());
                    let vw = _mm256_loadu_si256(wr.add(k).cast::<__m256i>());
                    acc = _mm256_add_epi32(
                        acc,
                        _mm256_madd_epi16(
                            _mm256_maddubs_epi16(_mm256_abs_epi8(vx), _mm256_sign_epi8(vw, vx)),
                            ones16,
                        ),
                    );
                    k += 32;
                }
                yr[r] = (Self::hsum_avx2(acc) as f32) * (xsc * self.w_scale[r]) + self.bias[r];
            }
            t += 1;
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx512f", enable = "avx512bw", enable = "avx512vnni")]
    unsafe fn gemm_avx512_vnni(&self, xq: &[i8], xs: &[f32], m: usize, y_out: &mut [f32]) {
        use std::arch::x86_64::*;
        let in_pad = self.in_pad;
        let out_d = self.out_features;
        let bias128 = _mm512_set1_epi8(-128i8);
        let mut t = 0;
        while t + 4 <= m {
            let x0 = xq.as_ptr().add(t * in_pad);
            let x1 = xq.as_ptr().add((t + 1) * in_pad);
            let x2 = xq.as_ptr().add((t + 2) * in_pad);
            let x3 = xq.as_ptr().add((t + 3) * in_pad);
            let xss = [xs[t], xs[t + 1], xs[t + 2], xs[t + 3]];
            let mut r = 0;
            while r + 4 <= out_d {
                let w0 = self.w_q.as_ptr().add(r * in_pad);
                let w1 = self.w_q.as_ptr().add((r + 1) * in_pad);
                let w2 = self.w_q.as_ptr().add((r + 2) * in_pad);
                let w3 = self.w_q.as_ptr().add((r + 3) * in_pad);
                let (mut a00, mut a01, mut a02, mut a03) = (
                    _mm512_setzero_si512(),
                    _mm512_setzero_si512(),
                    _mm512_setzero_si512(),
                    _mm512_setzero_si512(),
                );
                let (mut a10, mut a11, mut a12, mut a13) = (a00, a00, a00, a00);
                let (mut a20, mut a21, mut a22, mut a23) = (a00, a00, a00, a00);
                let (mut a30, mut a31, mut a32, mut a33) = (a00, a00, a00, a00);
                let mut k = 0;
                while k < in_pad {
                    let ux0 =
                        _mm512_xor_si512(_mm512_loadu_si512(x0.add(k).cast::<__m512i>()), bias128);
                    let ux1 =
                        _mm512_xor_si512(_mm512_loadu_si512(x1.add(k).cast::<__m512i>()), bias128);
                    let ux2 =
                        _mm512_xor_si512(_mm512_loadu_si512(x2.add(k).cast::<__m512i>()), bias128);
                    let ux3 =
                        _mm512_xor_si512(_mm512_loadu_si512(x3.add(k).cast::<__m512i>()), bias128);

                    let vw0 = _mm512_loadu_si512(w0.add(k).cast::<__m512i>());
                    a00 = _mm512_dpbusd_epi32(a00, ux0, vw0);
                    a10 = _mm512_dpbusd_epi32(a10, ux1, vw0);
                    a20 = _mm512_dpbusd_epi32(a20, ux2, vw0);
                    a30 = _mm512_dpbusd_epi32(a30, ux3, vw0);

                    let vw1 = _mm512_loadu_si512(w1.add(k).cast::<__m512i>());
                    a01 = _mm512_dpbusd_epi32(a01, ux0, vw1);
                    a11 = _mm512_dpbusd_epi32(a11, ux1, vw1);
                    a21 = _mm512_dpbusd_epi32(a21, ux2, vw1);
                    a31 = _mm512_dpbusd_epi32(a31, ux3, vw1);

                    let vw2 = _mm512_loadu_si512(w2.add(k).cast::<__m512i>());
                    a02 = _mm512_dpbusd_epi32(a02, ux0, vw2);
                    a12 = _mm512_dpbusd_epi32(a12, ux1, vw2);
                    a22 = _mm512_dpbusd_epi32(a22, ux2, vw2);
                    a32 = _mm512_dpbusd_epi32(a32, ux3, vw2);

                    let vw3 = _mm512_loadu_si512(w3.add(k).cast::<__m512i>());
                    a03 = _mm512_dpbusd_epi32(a03, ux0, vw3);
                    a13 = _mm512_dpbusd_epi32(a13, ux1, vw3);
                    a23 = _mm512_dpbusd_epi32(a23, ux2, vw3);
                    a33 = _mm512_dpbusd_epi32(a33, ux3, vw3);
                    k += 64;
                }
                let shifted = [
                    [
                        _mm512_reduce_add_epi32(a00),
                        _mm512_reduce_add_epi32(a01),
                        _mm512_reduce_add_epi32(a02),
                        _mm512_reduce_add_epi32(a03),
                    ],
                    [
                        _mm512_reduce_add_epi32(a10),
                        _mm512_reduce_add_epi32(a11),
                        _mm512_reduce_add_epi32(a12),
                        _mm512_reduce_add_epi32(a13),
                    ],
                    [
                        _mm512_reduce_add_epi32(a20),
                        _mm512_reduce_add_epi32(a21),
                        _mm512_reduce_add_epi32(a22),
                        _mm512_reduce_add_epi32(a23),
                    ],
                    [
                        _mm512_reduce_add_epi32(a30),
                        _mm512_reduce_add_epi32(a31),
                        _mm512_reduce_add_epi32(a32),
                        _mm512_reduce_add_epi32(a33),
                    ],
                ];
                for dt in 0..4 {
                    let ybase = (t + dt) * out_d + r;
                    for dr in 0..4 {
                        let dot = shifted[dt][dr] as i64 - 128i64 * self.w_row_sum[r + dr] as i64;
                        y_out[ybase + dr] =
                            (dot as f32) * (xss[dt] * self.w_scale[r + dr]) + self.bias[r + dr];
                    }
                }
                r += 4;
            }
            while r < out_d {
                let wr = self.w_q.as_ptr().add(r * in_pad);
                let (mut a0, mut a1, mut a2, mut a3) = (
                    _mm512_setzero_si512(),
                    _mm512_setzero_si512(),
                    _mm512_setzero_si512(),
                    _mm512_setzero_si512(),
                );
                let mut k = 0;
                while k < in_pad {
                    let vw = _mm512_loadu_si512(wr.add(k).cast::<__m512i>());
                    a0 = _mm512_dpbusd_epi32(
                        a0,
                        _mm512_xor_si512(_mm512_loadu_si512(x0.add(k).cast::<__m512i>()), bias128),
                        vw,
                    );
                    a1 = _mm512_dpbusd_epi32(
                        a1,
                        _mm512_xor_si512(_mm512_loadu_si512(x1.add(k).cast::<__m512i>()), bias128),
                        vw,
                    );
                    a2 = _mm512_dpbusd_epi32(
                        a2,
                        _mm512_xor_si512(_mm512_loadu_si512(x2.add(k).cast::<__m512i>()), bias128),
                        vw,
                    );
                    a3 = _mm512_dpbusd_epi32(
                        a3,
                        _mm512_xor_si512(_mm512_loadu_si512(x3.add(k).cast::<__m512i>()), bias128),
                        vw,
                    );
                    k += 64;
                }
                let corr = 128i64 * self.w_row_sum[r] as i64;
                let ws = self.w_scale[r];
                let b = self.bias[r];
                let accs = [
                    _mm512_reduce_add_epi32(a0),
                    _mm512_reduce_add_epi32(a1),
                    _mm512_reduce_add_epi32(a2),
                    _mm512_reduce_add_epi32(a3),
                ];
                for dt in 0..4 {
                    let dot = accs[dt] as i64 - corr;
                    y_out[(t + dt) * out_d + r] = (dot as f32) * (xss[dt] * ws) + b;
                }
                r += 1;
            }
            t += 4;
        }
        while t < m {
            let xr = xq.as_ptr().add(t * in_pad);
            let xsc = xs[t];
            let yr = &mut y_out[t * out_d..(t + 1) * out_d];
            for r in 0..out_d {
                let wr = self.w_q.as_ptr().add(r * in_pad);
                let mut acc = _mm512_setzero_si512();
                let mut k = 0;
                while k < in_pad {
                    let ux =
                        _mm512_xor_si512(_mm512_loadu_si512(xr.add(k).cast::<__m512i>()), bias128);
                    let vw = _mm512_loadu_si512(wr.add(k).cast::<__m512i>());
                    acc = _mm512_dpbusd_epi32(acc, ux, vw);
                    k += 64;
                }
                let dot = _mm512_reduce_add_epi32(acc) as i64 - 128i64 * self.w_row_sum[r] as i64;
                yr[r] = (dot as f32) * (xsc * self.w_scale[r]) + self.bias[r];
            }
            t += 1;
        }
    }
}

/// Fair register-blocked SIMD FP32 GEMM baseline:
/// - `aarch64`: 4x4 NEON `vfmaq_f32` (16 accumulators + 4 X + 1 W = 21 of 32 V regs, zero spills)
/// - `x86_64`: 2x4 AVX2/FMA (8 accumulators + 2 X + 1 W = 11 of 16 YMM regs, zero spills)
/// - fallback: 4-lane portable 4x4 blocking
fn fp32_gemm_vec(
    x: &[f32],
    w: &[f32],
    bias: &[f32],
    m: usize,
    in_d: usize,
    out_d: usize,
    y_out: &mut [f32],
) {
    assert_eq!(x.len(), m * in_d, "fp32_gemm_vec: x length mismatch");
    assert_eq!(w.len(), out_d * in_d, "fp32_gemm_vec: w length mismatch");
    assert_eq!(bias.len(), out_d, "fp32_gemm_vec: bias length mismatch");
    assert_eq!(
        y_out.len(),
        m * out_d,
        "fp32_gemm_vec: y_out length mismatch"
    );
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: NEON is mandatory on all aarch64 targets and lengths are asserted above.
        unsafe { fp32_gemm_neon(x, w, bias, m, in_d, out_d, y_out) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
        // SAFETY: AVX2 + FMA checked above and lengths are asserted above.
        unsafe { fp32_gemm_avx2_fma(x, w, bias, m, in_d, out_d, y_out) };
        return;
    }
    #[allow(unreachable_code)]
    fp32_gemm_portable(x, w, bias, m, in_d, out_d, y_out);
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn fp32_gemm_neon(
    x: &[f32],
    w: &[f32],
    bias: &[f32],
    m: usize,
    in_d: usize,
    out_d: usize,
    y_out: &mut [f32],
) {
    use std::arch::aarch64::*;
    let k_vec = in_d & !3;
    let mut t = 0;
    while t + 4 <= m {
        let x0 = x.as_ptr().add(t * in_d);
        let x1 = x.as_ptr().add((t + 1) * in_d);
        let x2 = x.as_ptr().add((t + 2) * in_d);
        let x3 = x.as_ptr().add((t + 3) * in_d);
        let mut r = 0;
        while r + 4 <= out_d {
            let w0 = w.as_ptr().add(r * in_d);
            let w1 = w.as_ptr().add((r + 1) * in_d);
            let w2 = w.as_ptr().add((r + 2) * in_d);
            let w3 = w.as_ptr().add((r + 3) * in_d);
            let z = vdupq_n_f32(0.0);
            let (mut a00, mut a01, mut a02, mut a03) = (z, z, z, z);
            let (mut a10, mut a11, mut a12, mut a13) = (z, z, z, z);
            let (mut a20, mut a21, mut a22, mut a23) = (z, z, z, z);
            let (mut a30, mut a31, mut a32, mut a33) = (z, z, z, z);
            let mut k = 0;
            while k < k_vec {
                let vx0 = vld1q_f32(x0.add(k));
                let vx1 = vld1q_f32(x1.add(k));
                let vx2 = vld1q_f32(x2.add(k));
                let vx3 = vld1q_f32(x3.add(k));

                let vw0 = vld1q_f32(w0.add(k));
                a00 = vfmaq_f32(a00, vx0, vw0);
                a10 = vfmaq_f32(a10, vx1, vw0);
                a20 = vfmaq_f32(a20, vx2, vw0);
                a30 = vfmaq_f32(a30, vx3, vw0);

                let vw1 = vld1q_f32(w1.add(k));
                a01 = vfmaq_f32(a01, vx0, vw1);
                a11 = vfmaq_f32(a11, vx1, vw1);
                a21 = vfmaq_f32(a21, vx2, vw1);
                a31 = vfmaq_f32(a31, vx3, vw1);

                let vw2 = vld1q_f32(w2.add(k));
                a02 = vfmaq_f32(a02, vx0, vw2);
                a12 = vfmaq_f32(a12, vx1, vw2);
                a22 = vfmaq_f32(a22, vx2, vw2);
                a32 = vfmaq_f32(a32, vx3, vw2);

                let vw3 = vld1q_f32(w3.add(k));
                a03 = vfmaq_f32(a03, vx0, vw3);
                a13 = vfmaq_f32(a13, vx1, vw3);
                a23 = vfmaq_f32(a23, vx2, vw3);
                a33 = vfmaq_f32(a33, vx3, vw3);
                k += 4;
            }
            let sums = [
                [
                    vaddvq_f32(a00),
                    vaddvq_f32(a01),
                    vaddvq_f32(a02),
                    vaddvq_f32(a03),
                ],
                [
                    vaddvq_f32(a10),
                    vaddvq_f32(a11),
                    vaddvq_f32(a12),
                    vaddvq_f32(a13),
                ],
                [
                    vaddvq_f32(a20),
                    vaddvq_f32(a21),
                    vaddvq_f32(a22),
                    vaddvq_f32(a23),
                ],
                [
                    vaddvq_f32(a30),
                    vaddvq_f32(a31),
                    vaddvq_f32(a32),
                    vaddvq_f32(a33),
                ],
            ];
            let xs = [x0, x1, x2, x3];
            let ws = [w0, w1, w2, w3];
            for dt in 0..4 {
                let ybase = (t + dt) * out_d + r;
                for dr in 0..4 {
                    let mut s = sums[dt][dr];
                    for kk in k_vec..in_d {
                        s += *xs[dt].add(kk) * *ws[dr].add(kk);
                    }
                    y_out[ybase + dr] = s + bias[r + dr];
                }
            }
            r += 4;
        }
        while r < out_d {
            let wr = w.as_ptr().add(r * in_d);
            let z = vdupq_n_f32(0.0);
            let (mut a0, mut a1, mut a2, mut a3) = (z, z, z, z);
            let mut k = 0;
            while k < k_vec {
                let vw = vld1q_f32(wr.add(k));
                a0 = vfmaq_f32(a0, vld1q_f32(x0.add(k)), vw);
                a1 = vfmaq_f32(a1, vld1q_f32(x1.add(k)), vw);
                a2 = vfmaq_f32(a2, vld1q_f32(x2.add(k)), vw);
                a3 = vfmaq_f32(a3, vld1q_f32(x3.add(k)), vw);
                k += 4;
            }
            let xs = [x0, x1, x2, x3];
            let sums = [
                vaddvq_f32(a0),
                vaddvq_f32(a1),
                vaddvq_f32(a2),
                vaddvq_f32(a3),
            ];
            for dt in 0..4 {
                let mut s = sums[dt];
                for kk in k_vec..in_d {
                    s += *xs[dt].add(kk) * *wr.add(kk);
                }
                y_out[(t + dt) * out_d + r] = s + bias[r];
            }
            r += 1;
        }
        t += 4;
    }
    while t < m {
        let xr = x.as_ptr().add(t * in_d);
        for r in 0..out_d {
            let wr = w.as_ptr().add(r * in_d);
            let mut acc = vdupq_n_f32(0.0);
            let mut k = 0;
            while k < k_vec {
                acc = vfmaq_f32(acc, vld1q_f32(xr.add(k)), vld1q_f32(wr.add(k)));
                k += 4;
            }
            let mut s = vaddvq_f32(acc);
            for kk in k_vec..in_d {
                s += *xr.add(kk) * *wr.add(kk);
            }
            y_out[t * out_d + r] = s + bias[r];
        }
        t += 1;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2", enable = "fma")]
#[inline]
unsafe fn hsum_ps_avx2(v: std::arch::x86_64::__m256) -> f32 {
    use std::arch::x86_64::*;
    let lo = _mm256_castps256_ps128(v);
    let hi = _mm256_extractf128_ps(v, 1);
    let s = _mm_add_ps(lo, hi);
    let s = _mm_add_ps(s, _mm_movehl_ps(s, s));
    let s = _mm_add_ss(s, _mm_shuffle_ps(s, s, 1));
    _mm_cvtss_f32(s)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2", enable = "fma")]
unsafe fn fp32_gemm_avx2_fma(
    x: &[f32],
    w: &[f32],
    bias: &[f32],
    m: usize,
    in_d: usize,
    out_d: usize,
    y_out: &mut [f32],
) {
    use std::arch::x86_64::*;
    let k_vec = in_d & !7;
    let mut t = 0;
    while t + 2 <= m {
        let x0 = x.as_ptr().add(t * in_d);
        let x1 = x.as_ptr().add((t + 1) * in_d);
        let mut r = 0;
        while r + 4 <= out_d {
            let w0 = w.as_ptr().add(r * in_d);
            let w1 = w.as_ptr().add((r + 1) * in_d);
            let w2 = w.as_ptr().add((r + 2) * in_d);
            let w3 = w.as_ptr().add((r + 3) * in_d);
            let z = _mm256_setzero_ps();
            let (mut a00, mut a01, mut a02, mut a03) = (z, z, z, z);
            let (mut a10, mut a11, mut a12, mut a13) = (z, z, z, z);
            let mut k = 0;
            while k < k_vec {
                let vx0 = _mm256_loadu_ps(x0.add(k));
                let vx1 = _mm256_loadu_ps(x1.add(k));

                let vw0 = _mm256_loadu_ps(w0.add(k));
                a00 = _mm256_fmadd_ps(vx0, vw0, a00);
                a10 = _mm256_fmadd_ps(vx1, vw0, a10);

                let vw1 = _mm256_loadu_ps(w1.add(k));
                a01 = _mm256_fmadd_ps(vx0, vw1, a01);
                a11 = _mm256_fmadd_ps(vx1, vw1, a11);

                let vw2 = _mm256_loadu_ps(w2.add(k));
                a02 = _mm256_fmadd_ps(vx0, vw2, a02);
                a12 = _mm256_fmadd_ps(vx1, vw2, a12);

                let vw3 = _mm256_loadu_ps(w3.add(k));
                a03 = _mm256_fmadd_ps(vx0, vw3, a03);
                a13 = _mm256_fmadd_ps(vx1, vw3, a13);
                k += 8;
            }
            let sums = [
                [
                    hsum_ps_avx2(a00),
                    hsum_ps_avx2(a01),
                    hsum_ps_avx2(a02),
                    hsum_ps_avx2(a03),
                ],
                [
                    hsum_ps_avx2(a10),
                    hsum_ps_avx2(a11),
                    hsum_ps_avx2(a12),
                    hsum_ps_avx2(a13),
                ],
            ];
            let xs = [x0, x1];
            let ws = [w0, w1, w2, w3];
            for dt in 0..2 {
                let ybase = (t + dt) * out_d + r;
                for dr in 0..4 {
                    let mut s = sums[dt][dr];
                    for kk in k_vec..in_d {
                        s += *xs[dt].add(kk) * *ws[dr].add(kk);
                    }
                    y_out[ybase + dr] = s + bias[r + dr];
                }
            }
            r += 4;
        }
        while r < out_d {
            let wr = w.as_ptr().add(r * in_d);
            let (mut a0, mut a1) = (_mm256_setzero_ps(), _mm256_setzero_ps());
            let mut k = 0;
            while k < k_vec {
                let vw = _mm256_loadu_ps(wr.add(k));
                a0 = _mm256_fmadd_ps(_mm256_loadu_ps(x0.add(k)), vw, a0);
                a1 = _mm256_fmadd_ps(_mm256_loadu_ps(x1.add(k)), vw, a1);
                k += 8;
            }
            let mut s0 = hsum_ps_avx2(a0);
            let mut s1 = hsum_ps_avx2(a1);
            for kk in k_vec..in_d {
                let wv = *wr.add(kk);
                s0 += *x0.add(kk) * wv;
                s1 += *x1.add(kk) * wv;
            }
            y_out[t * out_d + r] = s0 + bias[r];
            y_out[(t + 1) * out_d + r] = s1 + bias[r];
            r += 1;
        }
        t += 2;
    }
    while t < m {
        let xr = x.as_ptr().add(t * in_d);
        for r in 0..out_d {
            let wr = w.as_ptr().add(r * in_d);
            let mut acc = _mm256_setzero_ps();
            let mut k = 0;
            while k < k_vec {
                acc = _mm256_fmadd_ps(_mm256_loadu_ps(xr.add(k)), _mm256_loadu_ps(wr.add(k)), acc);
                k += 8;
            }
            let mut s = hsum_ps_avx2(acc);
            for kk in k_vec..in_d {
                s += *xr.add(kk) * *wr.add(kk);
            }
            y_out[t * out_d + r] = s + bias[r];
        }
        t += 1;
    }
}

fn fp32_gemm_portable(
    x: &[f32],
    w: &[f32],
    bias: &[f32],
    m: usize,
    in_d: usize,
    out_d: usize,
    y_out: &mut [f32],
) {
    let k_vec = in_d & !3;
    let mut t = 0;
    while t + 4 <= m {
        let x0 = &x[t * in_d..(t + 1) * in_d];
        let x1 = &x[(t + 1) * in_d..(t + 2) * in_d];
        let x2 = &x[(t + 2) * in_d..(t + 3) * in_d];
        let x3 = &x[(t + 3) * in_d..(t + 4) * in_d];
        let xs = [x0, x1, x2, x3];
        let mut r = 0;
        while r + 4 <= out_d {
            let ws = [
                &w[r * in_d..(r + 1) * in_d],
                &w[(r + 1) * in_d..(r + 2) * in_d],
                &w[(r + 2) * in_d..(r + 3) * in_d],
                &w[(r + 3) * in_d..(r + 4) * in_d],
            ];
            let mut acc = [[[0.0f32; 4]; 4]; 4];
            let mut k = 0;
            while k < k_vec {
                for dr in 0..4 {
                    let wk = &ws[dr][k..k + 4];
                    for i in 0..4 {
                        acc[0][dr][i] += x0[k + i] * wk[i];
                        acc[1][dr][i] += x1[k + i] * wk[i];
                        acc[2][dr][i] += x2[k + i] * wk[i];
                        acc[3][dr][i] += x3[k + i] * wk[i];
                    }
                }
                k += 4;
            }
            for dt in 0..4 {
                let ybase = (t + dt) * out_d + r;
                for dr in 0..4 {
                    let tail: f32 = xs[dt][k_vec..]
                        .iter()
                        .zip(&ws[dr][k_vec..])
                        .map(|(&a, &b)| a * b)
                        .sum();
                    y_out[ybase + dr] = acc[dt][dr].iter().sum::<f32>() + tail + bias[r + dr];
                }
            }
            r += 4;
        }
        while r < out_d {
            let wr = &w[r * in_d..(r + 1) * in_d];
            let mut acc = [[0.0f32; 4]; 4];
            let mut k = 0;
            while k < k_vec {
                for i in 0..4 {
                    let wv = wr[k + i];
                    acc[0][i] += x0[k + i] * wv;
                    acc[1][i] += x1[k + i] * wv;
                    acc[2][i] += x2[k + i] * wv;
                    acc[3][i] += x3[k + i] * wv;
                }
                k += 4;
            }
            for dt in 0..4 {
                let tail: f32 = xs[dt][k_vec..]
                    .iter()
                    .zip(&wr[k_vec..])
                    .map(|(&a, &b)| a * b)
                    .sum();
                y_out[(t + dt) * out_d + r] = acc[dt].iter().sum::<f32>() + tail + bias[r];
            }
            r += 1;
        }
        t += 4;
    }
    while t < m {
        let xr = &x[t * in_d..(t + 1) * in_d];
        let yr = &mut y_out[t * out_d..(t + 1) * out_d];
        for r in 0..out_d {
            let wr = &w[r * in_d..(r + 1) * in_d];
            let mut acc = [0.0f32; 4];
            let mut k = 0;
            while k < k_vec {
                for i in 0..4 {
                    acc[i] += xr[k + i] * wr[k + i];
                }
                k += 4;
            }
            let tail: f32 = xr[k_vec..]
                .iter()
                .zip(&wr[k_vec..])
                .map(|(&a, &b)| a * b)
                .sum();
            yr[r] = acc.iter().sum::<f32>() + tail + bias[r];
        }
        t += 1;
    }
}

fn synth_weights(out_d: usize, in_d: usize) -> (Vec<f32>, Vec<f32>) {
    let w: Vec<f32> = (0..out_d * in_d)
        .map(|i| (((i * 37 + 17) % 251) as f32 - 125.0) * 0.004)
        .collect();
    let b: Vec<f32> = (0..out_d).map(|r| ((r % 11) as f32 - 5.0) * 0.02).collect();
    (w, b)
}

fn synth_inputs(m: usize, in_d: usize) -> Vec<f32> {
    (0..m * in_d)
        .map(|i| (((i * 29 + 13) % 201) as f32 - 100.0) * 0.02)
        .collect()
}

fn main() {
    println!("W8A8 INT8 SIMD backend: {}", W8A8Linear::backend_name());
    for (m, in_d, out_d, iters) in [
        (169, 192, 192, 80),
        (169, 256, 256, 50),
        (169, 384, 384, 30),
    ] {
        let (w_f32, bias) = synth_weights(out_d, in_d);
        let x = synth_inputs(m, in_d);
        let layer = W8A8Linear::from_fp32(out_d, in_d, &w_f32, bias.clone());

        let mut xq = Vec::new();
        let mut xs = Vec::new();
        layer.quantize_rows(&x, m, &mut xq, &mut xs);

        let mut y_scalar = vec![0.0f32; m * out_d];
        let mut y_simd = vec![0.0f32; m * out_d];
        let mut y_fp32 = vec![0.0f32; m * out_d];
        layer.gemm_scalar(&xq, &xs, m, &mut y_scalar);
        layer.forward_quantized(&xq, &xs, m, &mut y_simd);
        assert_eq!(
            y_scalar, y_simd,
            "bit-exact parity failed for {m}x{in_d}->{out_d}"
        );

        fp32_gemm_vec(&x, &w_f32, &bias, m, in_d, out_d, &mut y_fp32);
        let max_q_err = y_fp32
            .iter()
            .zip(&y_simd)
            .fold(0.0f32, |acc, (a, b)| acc.max((a - b).abs()));

        // Warmup
        fp32_gemm_vec(
            black_box(&x),
            black_box(&w_f32),
            &bias,
            m,
            in_d,
            out_d,
            &mut y_fp32,
        );
        layer.quantize_rows(black_box(&x), m, &mut xq, &mut xs);
        layer.forward_quantized(&xq, &xs, m, &mut y_simd);

        let t0 = Instant::now();
        for _ in 0..iters {
            fp32_gemm_vec(
                black_box(&x),
                black_box(&w_f32),
                &bias,
                m,
                in_d,
                out_d,
                &mut y_fp32,
            );
            black_box(&y_fp32);
        }
        let fp32_ms = t0.elapsed().as_secs_f64() * 1e3 / iters as f64;

        let t1 = Instant::now();
        for _ in 0..iters {
            layer.quantize_rows(black_box(&x), m, &mut xq, &mut xs);
            layer.forward_quantized(&xq, &xs, m, &mut y_simd);
            black_box(&y_simd);
        }
        let int8_ms = t1.elapsed().as_secs_f64() * 1e3 / iters as f64;

        let fp32_kb = (out_d * in_d * 4) as f64 / 1024.0;
        let int8_disk_kb = (out_d * in_d + out_d * 4) as f64 / 1024.0;
        let int8_ram_kb = (out_d * layer.in_pad + out_d * 8) as f64 / 1024.0;
        println!(
            "  [{m} x {in_d} -> {out_d}] bit-exact PASS | max_q_err={max_q_err:.4} | weights {fp32_kb:.0} KB -> {int8_disk_kb:.0} KB disk ({:.2}x) / {int8_ram_kb:.0} KB RAM | 4x4-FP32 {fp32_ms:.3} ms vs W8A8 {int8_ms:.3} ms ({:.2}x)",
            fp32_kb / int8_disk_kb,
            fp32_ms / int8_ms,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simd_matches_scalar_bit_exact_across_tails() {
        for (m, in_d, out_d) in [
            (1, 1, 1),
            (1, 17, 13),
            (3, 63, 5),
            (5, 64, 7),
            (7, 65, 19),
            (19, 169, 128),
            (21, 192, 259),
        ] {
            let (w_f32, bias) = synth_weights(out_d, in_d);
            let x = synth_inputs(m, in_d);
            let layer = W8A8Linear::from_fp32(out_d, in_d, &w_f32, bias);

            let mut xq_simd = Vec::new();
            let mut xs_simd = Vec::new();
            layer.quantize_rows(&x, m, &mut xq_simd, &mut xs_simd);

            let mut xq_sc = vec![0i8; m * layer.in_pad];
            let mut xs_sc = vec![0.0f32; m];
            layer.quantize_rows_scalar(&x, m, &mut xq_sc, &mut xs_sc);
            assert_eq!(xq_simd, xq_sc, "quantize mismatch ({m}, {in_d}, {out_d})");
            assert_eq!(xs_simd, xs_sc, "xscale mismatch ({m}, {in_d}, {out_d})");

            let mut y_scalar = vec![0.0f32; m * out_d];
            let mut y_simd = vec![0.0f32; m * out_d];
            layer.gemm_scalar(&xq_simd, &xs_simd, m, &mut y_scalar);
            layer.forward_quantized(&xq_simd, &xs_simd, m, &mut y_simd);
            assert_eq!(y_scalar, y_simd, "gemm mismatch ({m}, {in_d}, {out_d})");

            let mut y_fp32_simd = vec![0.0f32; m * out_d];
            let mut y_fp32_port = vec![0.0f32; m * out_d];
            fp32_gemm_vec(&x, &w_f32, &layer.bias, m, in_d, out_d, &mut y_fp32_simd);
            fp32_gemm_portable(&x, &w_f32, &layer.bias, m, in_d, out_d, &mut y_fp32_port);
            for (a, b) in y_fp32_simd.iter().zip(&y_fp32_port) {
                assert!(
                    (a - b).abs() < 1e-4,
                    "fp32 baseline mismatch ({m}, {in_d}, {out_d}): {a} vs {b}"
                );
            }
            #[cfg(target_arch = "aarch64")]
            {
                let mut y_base_neon = vec![0.0f32; m * out_d];
                // SAFETY: NEON is mandatory on all aarch64 targets.
                unsafe {
                    layer.gemm_neon(&xq_simd, &xs_simd, m, &mut y_base_neon);
                }
                assert_eq!(
                    y_scalar, y_base_neon,
                    "base NEON mismatch ({m}, {in_d}, {out_d})"
                );
            }
            #[cfg(target_arch = "x86_64")]
            if std::arch::is_x86_feature_detected!("avx2") {
                let mut y_avx2 = vec![0.0f32; m * out_d];
                // SAFETY: AVX2 checked above.
                unsafe {
                    layer.gemm_avx2(&xq_simd, &xs_simd, m, &mut y_avx2);
                }
                assert_eq!(y_scalar, y_avx2, "AVX2 mismatch ({m}, {in_d}, {out_d})");
            }
        }
    }

    #[test]
    fn non_finite_and_zero_rows_stay_safe() {
        let (w_f32, bias) = synth_weights(11, 35);
        let layer = W8A8Linear::from_fp32(11, 35, &w_f32, bias.clone());
        let mut x = vec![0.0f32; 6 * 35];
        x[35] = f32::NAN; // lane 0 of SIMD chunk
        x[2 * 35 + 15] = f32::INFINITY; // lane 15 of SIMD chunk
        x[3 * 35 + 34] = f32::NAN; // scalar tail
                                   // Mixed finite + NaN in the same row must still zero the row cleanly
        for v in &mut x[4 * 35..5 * 35] {
            *v = 1.5;
        }
        x[4 * 35 + 3] = f32::NAN;
        for v in &mut x[5 * 35..6 * 35] {
            *v = 0.5;
        }
        let mut xq = Vec::new();
        let mut xs = Vec::new();
        layer.quantize_rows(&x, 6, &mut xq, &mut xs);
        let mut y = vec![0.0f32; 6 * 11];
        layer.forward_quantized(&xq, &xs, 6, &mut y);
        for row in 0..5 {
            assert_eq!(xs[row], 0.0, "row {row} scale must be zero");
            assert_eq!(&y[row * 11..(row + 1) * 11], &bias[..]);
        }
        assert!(y[5 * 11..6 * 11].iter().all(|v| v.is_finite()));
    }
}
