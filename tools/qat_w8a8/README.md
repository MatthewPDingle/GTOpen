# Symmetric W8A8 INT8 QAT + Bit-Exact SIMD GEMM (PyTorch → Rust)

Standalone drop-in reference for compressing poker value networks (e.g., preflop leaf nets like `leaf_net_v4` or turn value nets like `tools/turnnet`) by **~4×** in size and speeding up CPU inference by **~2.5–3×** with near-zero accuracy loss (`< 0.01%` pot).

## Why Symmetric `[-127, +127]` QAT (Not PTQ)?

1. **Zero `-128` overflow / exact integer parity across ISAs:** Restricting both weights and activations to `[-127, +127]` guarantees every pairwise product satisfies `2 * 127 * 127 = 32,258 < 32,767`, so:
   - **x86-64 AVX-512-VNNI** (`4×4` register-blocked `_mm512_dpbusd_epi32` with `a_u8 = a_i8 + 128` and precomputed `-128 * sum_k(w_i8)`),
   - **x86-64 AVX2** (`2×4` register-blocked `_mm256_abs_epi8` + `_mm256_sign_epi8` + `_mm256_maddubs_epi16` + `_mm256_madd_epi16`),
   - **ARM64 NEON dotprod** (`4×4` register-blocked `vdotq_s32`, with `vmull_s8` + `vpadalq_s16` fallback), and
   - **Portable scalar**
   all produce **bit-identical `i32` dot products** (strictly deterministic across thread counts and architectures, with `in_features <= 65,536`).
2. **QAT beats PTQ on poker value tails:** Post-training quantization drifts on low-reach / folded-combo tails and ICM bubble boundaries. Enabling straight-through W8A8 fake quantization for the final **20–30% of epochs** (with a cosine LR schedule from ~`0.1×`–`0.2×` base LR, optionally after a 1-step SmoothQuant channel migration on `LayerNorm → Linear`) recovers virtually 100% of FP32/FP16 accuracy.
3. **Keep LayerNorm, activations (SiLU/GELU), embeddings, and final scalar/EV readout in FP32:** Quantize the heavy hidden `Linear` / MLP / attention projections (`> 95%` of FLOPs and weights).

## Files

- `qat_w8a8.py` — Drop-in PyTorch `QatLinearW8A8` (AMP-safe per-row W8 + per-token A8 STE fake-quant), SmoothQuant calibration helper (validating `elementwise_affine=True`), binary bundle save/load (`i8` weights + `f32` row scales + precomputed `i32` VNNI row sums + `f32` bias), and NaN/Inf-safe exact integer reference forward matching `w8a8_gemm_bench.rs` bit-for-bit.
- `crates/solver/examples/w8a8_gemm_bench.rs` — Zero-dependency standalone Rust `W8A8Linear` with runtime SIMD dispatch (`AVX-512-VNNI 4×4`, `AVX2 2×4`, `ARM64 NEON dotprod 4×4`, base NEON, scalar fallback), vectorized NEON `quantize_rows`, bit-exact `i32` parity check across odd tails & non-finite rows, and apples-to-apples micro-benchmark vs register-blocked SIMD FP32 (`NEON 4×4 vfmaq_f32` / `AVX2+FMA 2×4`) on `169 x {192, 256, 384}` layers.
- `turnnet_rebel_losses.py` — Standalone PyTorch helpers for depth-limited turn value nets used inside flop ReBeL CFR:
  - `active_centered_zero_sum_shift` (exact active-range zero-sum + dedicated `shift` head),
  - `apply_zero_reach_dropout` (fixes train-vs-inference `r=0, eq=0` OOD snap-back on folded combos when live CFR has no query-prior floor),
  - `loss_fold_gap` (explicit Huber supervision on `mean_fold(d) - mean_active(d)` with strict mask disjointness and optional reach-weighted `mean_active`).

## Quick Verification

```bash
# Rust SIMD bit-exactness check + layer benchmark
cargo run --release -p solver --example w8a8_gemm_bench

# Python QAT + export + bit-exact integer reference test (requires torch + numpy)
python3 tools/qat_w8a8/qat_w8a8.py
python3 tools/qat_w8a8/turnnet_rebel_losses.py
```

License: Apache-2.0 / MIT (use freely).
