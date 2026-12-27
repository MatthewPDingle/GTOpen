//! Standalone zero-dependency W8A8 INT8 SIMD GEMM benchmark & bit-exactness check.
//!
//! Pairs with `tools/qat_w8a8/qat_w8a8.py` for compressing CPU-evaluated poker
//! value networks (`leaf_net_v4.bin`, `tools/turnnet`) ~4x in size and ~2.5-4x
//! in CPU throughput with bit-identical `i32` dot products across:
//! - x86-64 AVX-512-VNNI (`vpdpbusd` via `a_u8 = a_i8 + 128` and `-128 * row_sum`)
//! - x86-64 AVX2 (`abs + sign + maddubs + madd`, zero i16 saturation since `2*127*127 = 32,258 < 32,767`)
//! - ARM64 NEON (`vmull_s8` + `vpadalq_s16`)
//! - Portable scalar fallback
//!
//! Run:
//!   `cargo run --release -p solver --example w8a8_gemm_bench`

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
        let in_pad = in_features.div_ceil(PAD) * PAD;
        let mut w_q = vec![0i8; out_features * in_pad];
        let mut w_scale = vec![0.0f32; out_features];
        let mut w_row_sum = vec![0i32; out_features];
        for r in 0..out_features {
            let row = &w_f32[r * in_features..(r + 1) * in_features];
            let amax = row.iter().fold(0.0f32, |m, &v| m.max(v.abs()));
            if !amax.is_finite() || amax <= EPS {
                continue;
            }
            w_scale[r] = amax * (1.0 / 127.0);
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
        debug_assert_eq!(x.len(), m * self.in_features);
        xq_out.resize(m * self.in_pad, 0);
        xscale_out.resize(m, 0.0);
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
            xscale_out[t] = amax * (1.0 / 127.0);
            let inv_s = 127.0 / amax;
            for (dst, &v) in qr[..self.in_features].iter_mut().zip(xr) {
                *dst = (v * inv_s).round_ties_even().clamp(-127.0, 127.0) as i8;
            }
            qr[self.in_features..].fill(0);
        }
    }

    fn forward_quantized(&self, xq: &[i8], xs: &[f32], m: usize, y_out: &mut [f32]) {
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
                return "x86_64 AVX-512-VNNI";
            }
            if std::arch::is_x86_feature_detected!("avx2") {
                return "x86_64 AVX2";
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            return "aarch64 NEON";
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
                let mut acc = 0i32;
                for k in 0..k_len {
                    acc += (xr[k] as i32) * (wr[k] as i32);
                }
                yr[r] = (acc as f32) * (xsc * self.w_scale[r]) + self.bias[r];
            }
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
                    let lo = vmull_s8(vget_low_s8(vx), vget_low_s8(vw));
                    let hi = vmull_s8(vget_high_s8(vx), vget_high_s8(vw));
                    acc0 = vpadalq_s16(acc0, lo);
                    acc1 = vpadalq_s16(acc1, hi);
                    k += 16;
                }
                let acc = vaddvq_s32(vaddq_s32(acc0, acc1));
                yr[r] = (acc as f32) * (xsc * self.w_scale[r]) + self.bias[r];
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn gemm_avx2(&self, xq: &[i8], xs: &[f32], m: usize, y_out: &mut [f32]) {
        use std::arch::x86_64::*;
        let in_pad = self.in_pad;
        let ones16 = _mm256_set1_epi16(1);
        for t in 0..m {
            let xr = xq.as_ptr().add(t * in_pad);
            let xsc = xs[t];
            let yr = &mut y_out[t * self.out_features..(t + 1) * self.out_features];
            for r in 0..self.out_features {
                let wr = self.w_q.as_ptr().add(r * in_pad);
                let mut acc = _mm256_setzero_si256();
                let mut k = 0;
                while k < in_pad {
                    let vx = _mm256_loadu_si256(xr.add(k) as *const __m256i);
                    let vw = _mm256_loadu_si256(wr.add(k) as *const __m256i);
                    let ax = _mm256_abs_epi8(vx);
                    let sw = _mm256_sign_epi8(vw, vx);
                    let p16 = _mm256_maddubs_epi16(ax, sw);
                    let p32 = _mm256_madd_epi16(p16, ones16);
                    acc = _mm256_add_epi32(acc, p32);
                    k += 32;
                }
                let lo = _mm256_castsi256_si128(acc);
                let hi = _mm256_extracti128_si256(acc, 1);
                let s = _mm_add_epi32(lo, hi);
                let s = _mm_add_epi32(s, _mm_srli_si128(s, 8));
                let s = _mm_add_epi32(s, _mm_srli_si128(s, 4));
                let dot = _mm_cvtsi128_si32(s);
                yr[r] = (dot as f32) * (xsc * self.w_scale[r]) + self.bias[r];
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx512f", enable = "avx512bw", enable = "avx512vnni")]
    unsafe fn gemm_avx512_vnni(&self, xq: &[i8], xs: &[f32], m: usize, y_out: &mut [f32]) {
        use std::arch::x86_64::*;
        let in_pad = self.in_pad;
        let bias128 = _mm512_set1_epi8(-128i8);
        for t in 0..m {
            let xr = xq.as_ptr().add(t * in_pad);
            let xsc = xs[t];
            let yr = &mut y_out[t * self.out_features..(t + 1) * self.out_features];
            for r in 0..self.out_features {
                let wr = self.w_q.as_ptr().add(r * in_pad);
                let mut acc = _mm512_setzero_si512();
                let mut k = 0;
                while k < in_pad {
                    let vx = _mm512_loadu_si512(xr.add(k) as *const __m512i);
                    let vw = _mm512_loadu_si512(wr.add(k) as *const __m512i);
                    let ux = _mm512_xor_si512(vx, bias128);
                    acc = _mm512_dpbusd_epi32(acc, ux, vw);
                    k += 64;
                }
                let shifted = _mm512_reduce_add_epi32(acc);
                let dot = shifted - 128 * self.w_row_sum[r];
                yr[r] = (dot as f32) * (xsc * self.w_scale[r]) + self.bias[r];
            }
        }
    }
}

fn fp32_gemm(
    x: &[f32],
    w: &[f32],
    bias: &[f32],
    m: usize,
    in_d: usize,
    out_d: usize,
    y_out: &mut [f32],
) {
    for t in 0..m {
        let xr = &x[t * in_d..(t + 1) * in_d];
        let yr = &mut y_out[t * out_d..(t + 1) * out_d];
        for r in 0..out_d {
            let wr = &w[r * in_d..(r + 1) * in_d];
            let mut acc = bias[r];
            for k in 0..in_d {
                acc += xr[k] * wr[k];
            }
            yr[r] = acc;
        }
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
        (169, 192, 192, 50),
        (169, 256, 256, 30),
        (169, 384, 384, 15),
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

        fp32_gemm(&x, &w_f32, &bias, m, in_d, out_d, &mut y_fp32);
        let max_q_err = y_fp32
            .iter()
            .zip(&y_simd)
            .fold(0.0f32, |acc, (a, b)| acc.max((a - b).abs()));

        let t0 = Instant::now();
        for _ in 0..iters {
            fp32_gemm(&x, &w_f32, &bias, m, in_d, out_d, &mut y_fp32);
        }
        let fp32_ms = t0.elapsed().as_secs_f64() * 1e3 / iters as f64;

        let t1 = Instant::now();
        for _ in 0..iters {
            layer.quantize_rows(&x, m, &mut xq, &mut xs);
            layer.forward_quantized(&xq, &xs, m, &mut y_simd);
        }
        let int8_ms = t1.elapsed().as_secs_f64() * 1e3 / iters as f64;

        let fp32_kb = (out_d * in_d * 4) as f64 / 1024.0;
        let int8_kb = (out_d * in_d + out_d * 4) as f64 / 1024.0;
        println!(
            "  [{m} x {in_d} -> {out_d}] bit-exact SIMD==scalar PASS | max_q_err={max_q_err:.4} | weights {fp32_kb:.0} KB -> {int8_kb:.0} KB ({:.2}x) | FP32 {fp32_ms:.3} ms vs W8A8 {int8_ms:.3} ms ({:.2}x)",
            fp32_kb / int8_kb,
            fp32_ms / int8_ms,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simd_matches_scalar_bit_exact() {
        for (m, in_d, out_d) in [(1, 17, 13), (7, 192, 256), (19, 169, 128)] {
            let (w_f32, bias) = synth_weights(out_d, in_d);
            let x = synth_inputs(m, in_d);
            let layer = W8A8Linear::from_fp32(out_d, in_d, &w_f32, bias);
            let mut xq = Vec::new();
            let mut xs = Vec::new();
            layer.quantize_rows(&x, m, &mut xq, &mut xs);
            let mut y_scalar = vec![0.0f32; m * out_d];
            let mut y_simd = vec![0.0f32; m * out_d];
            layer.gemm_scalar(&xq, &xs, m, &mut y_scalar);
            layer.forward_quantized(&xq, &xs, m, &mut y_simd);
            assert_eq!(y_scalar, y_simd);
        }
    }
}
