// On-device Leafnet refresh kernels (mirrors preflop/leaf_model.rs + leafnet.rs).
//
// Pipeline per chunk of `count` learned heads-up flop terminals:
//  1. pf_leaf_features: read average-strategy reaches from `d_reach` /
//     `d_reach_mass`, build the 686-float feature vector (normalized ranges,
//     plain balanced shares, static pot/stack/rake/pot-type metadata), and
//     when card removal is active compute `leaf_blocker_shift`.
//  2. pf_leaf_normalize: expand 686 features to 686 or 1,024 ("near zero")
//     and apply `(v - mu) / sd` for one ensemble member.
//  3. pf_leaf_linear: tiled 64x64x16 FP32 GEMM + bias + optional ReLU +
//     optional accumulate across ensemble members.
//  4. pf_leaf_finalize: average ensemble members, clamp to
//     `[-room - balanced, 1 + room - balanced]`, add blocker shift if active,
//     and replace or blend into `d_leaf_corr`.

typedef unsigned int u32;
#define NC 169
#define NR 13
#define FEAT_DIM 686
#define OUT_DIM 338
#define NEAR_ZERO_TAU 0.02f
#define DECK_SCALE (1326.0f / 1225.0f)

__device__ __forceinline__ float leaf_removal_mass(
    const float* __restrict__ reach, const float* __restrict__ reach_mass,
    const float* __restrict__ rank_mass, u32 block, int h)
{
    int a = h / 13, c = h % 13;
    float combos = a == c ? 6.f : (a > c ? 4.f : 12.f);
    const float* m = rank_mass + (size_t)block * NR;
    float compatible = reach_mass[block] - m[a] - m[c] + reach[(size_t)block * NC + h] / combos;
    return fmaxf(0.f, DECK_SCALE * compatible);
}

// One block (192 threads = 6 warps) per learned leaf in the chunk.
extern "C" __global__ void pf_leaf_features(
    const u32* __restrict__ leaf_terms,
    const int* __restrict__ leaf_seats,
    const float* __restrict__ leaf_meta,
    const float* __restrict__ leaf_rake_scale,
    u32 count, int np,
    const float* __restrict__ rw,
    const float* __restrict__ cprob,
    const float* __restrict__ eq,
    const u32* __restrict__ reach_src,
    const float* __restrict__ reach,
    const float* __restrict__ reach_mass,
    const u32* __restrict__ eq_slots,
    const float* __restrict__ eq_cache,
    int use_eq_cache, unsigned long long eq_cache_stride,
    int use_removal,
    const float* __restrict__ eq_w,
    const float* __restrict__ rank_mass,
    u32* active_out,
    float* feat_out,
    float* shift_out)
{
    u32 i = blockIdx.x;
    if (i >= count) return;
    u32 nd = leaf_terms[i];
    int s0 = leaf_seats[2 * i];
    int s1 = leaf_seats[2 * i + 1];
    u32 b0 = reach_src[(size_t)nd * np + s0];
    u32 b1 = reach_src[(size_t)nd * np + s1];
    float m0 = reach_mass[b0];
    float m1 = reach_mass[b1];
    if (!(m0 > 1e-12f && m1 > 1e-12f)) {
        if (threadIdx.x == 0) active_out[i] = 0u;
        return;
    }
    if (threadIdx.x == 0) active_out[i] = 1u;

    __shared__ float rnorm[2][NC];
    __shared__ float wmax[2][6];
    __shared__ float scale[2];

    int h = (int)threadIdx.x;
    float f0 = 0.f, f1 = 0.f;
    if (h < NC) {
        float cp = cprob[h];
        float r0 = reach[(size_t)b0 * NC + h] / m0;
        float r1 = reach[(size_t)b1 * NC + h] / m1;
        rnorm[0][h] = r0;
        rnorm[1][h] = r1;
        f0 = r0 / cp;
        f1 = r1 / cp;
    }

    // Block-wide max of f0 and f1 across 6 warps (192 threads).
    float x0 = f0, x1 = f1;
    #pragma unroll
    for (int off = 16; off > 0; off >>= 1) {
        x0 = fmaxf(x0, __shfl_down_sync(0xffffffffu, x0, off));
        x1 = fmaxf(x1, __shfl_down_sync(0xffffffffu, x1, off));
    }
    int warp = h >> 5;
    int lane = h & 31;
    if (lane == 0) {
        wmax[0][warp] = x0;
        wmax[1][warp] = x1;
    }
    __syncthreads();
    if (h == 0) {
        float mx0 = 0.f, mx1 = 0.f;
        for (int w = 0; w < 6; w++) {
            mx0 = fmaxf(mx0, wmax[0][w]);
            mx1 = fmaxf(mx1, wmax[1][w]);
        }
        scale[0] = mx0 > 0.f ? 1.f / mx0 : 0.f;
        scale[1] = mx1 > 0.f ? 1.f / mx1 : 0.f;
    }
    __syncthreads();

    float* feat = feat_out + (size_t)i * FEAT_DIM;
    if (h < NC) {
        feat[h] = f0 * scale[0];
        feat[NC + h] = f1 * scale[1];

        float rscale = leaf_rake_scale[i];
        int seats[2] = { s0, s1 };
        u32 opp_blocks[2] = { b1, b0 };
        float opp_masses[2] = { m1, m0 };

        for (int side = 0; side < 2; side++) {
            int seat = seats[side];
            u32 opp_b = opp_blocks[side];
            float w = rw[(size_t)nd * np + seat];
            int channel = w < 1.f ? 1 : 2;
            float blend = fminf(fabsf(w - 1.f) / 0.08f, 1.f);

            // Plain balanced share (without blockers): net's training input.
            float raw_s, rel_s;
            if (use_eq_cache && !use_removal) {
                u32 es = eq_slots[opp_b];
                raw_s = eq_cache[(size_t)es * NC + h];
                rel_s = eq_cache[(size_t)channel * eq_cache_stride + (size_t)es * NC + h];
            } else {
                const float* ro = rnorm[1 - side];
                const float* t0 = eq;
                const float* t1 = eq + (size_t)channel * NC * NC;
                float d0 = 0.f, d1 = 0.f;
                for (int j = 0; j < NC; j++) {
                    float rj = ro[j];
                    d0 += t0[(u32)j * NC + h] * rj;
                    d1 += t1[(u32)j * NC + h] * rj;
                }
                raw_s = d0;
                rel_s = d1;
            }
            float bal = rscale * (raw_s + blend * (rel_s - raw_s));
            feat[2 * NC + side * NC + h] = bal;

            if (use_removal) {
                // Blocker shift: plain balanced share minus conditioned share.
                float chance = leaf_removal_mass(reach, reach_mass, rank_mass, opp_b, h) / opp_masses[side];
                float sh = 0.f;
                if (chance > 1e-9f) {
                    float eq_num, rel_num;
                    if (use_eq_cache) {
                        u32 es = eq_slots[opp_b];
                        eq_num = eq_cache[(size_t)es * NC + h];
                        rel_num = eq_cache[(size_t)channel * eq_cache_stride + (size_t)es * NC + h];
                    } else {
                        const float* ro = rnorm[1 - side];
                        const float* t0 = eq_w;
                        const float* t1 = eq_w + (size_t)channel * NC * NC;
                        float d0 = 0.f, d1 = 0.f;
                        for (int j = 0; j < NC; j++) {
                            float rj = ro[j];
                            d0 += t0[(u32)j * NC + h] * rj;
                            d1 += t1[(u32)j * NC + h] * rj;
                        }
                        eq_num = d0;
                        rel_num = d1;
                    }
                    float ce = eq_num / chance;
                    float cr = rel_num / chance;
                    float cond = rscale * (ce + blend * (cr - ce));
                    sh = bal - cond;
                }
                shift_out[(size_t)i * OUT_DIM + side * NC + h] = sh;
            }
        }
    }
    if (h < 10) {
        feat[4 * NC + h] = leaf_meta[(size_t)i * 10 + h];
    }
}

// Normalize 686 base features (plus 338 near-zero features when in_dim == 1024)
// for one ensemble member. Grid: (count, 1, 1), block: (256, 1, 1).
extern "C" __global__ void pf_leaf_normalize(
    const u32* __restrict__ active,
    const float* __restrict__ feat,
    const float* __restrict__ mu,
    const float* __restrict__ sd,
    u32 count, int in_dim,
    float* h0_out)
{
    u32 i = blockIdx.x;
    if (i >= count) return;
    u32 is_act = active[i];
    const float* x = feat + (size_t)i * FEAT_DIM;
    float* dst = h0_out + (size_t)i * in_dim;
    for (int j = (int)threadIdx.x; j < in_dim; j += (int)blockDim.x) {
        if (!is_act) {
            dst[j] = 0.f;
            continue;
        }
        float v;
        if (j < FEAT_DIM) {
            v = x[j];
        } else {
            float w = fminf(fmaxf(x[j - FEAT_DIM], 0.f), 1.f);
            v = expf(-w / NEAR_ZERO_TAU);
        }
        dst[j] = (v - mu[j]) / sd[j];
    }
}

// Tiled 64x64x16 FP32 GEMM: Y[M, N] = X[M, K] * W[K, N] + bias[N],
// with optional ReLU and optional accumulation into Y (for ensemble summing).
// Launch: block = (16, 16, 1), grid = ((N + 63) / 64, (M + 63) / 64, 1).
extern "C" __global__ void pf_leaf_linear(
    const float* __restrict__ X,
    const float* __restrict__ W,
    const float* __restrict__ bias,
    float* Y,
    int M, int K, int N,
    int relu, int accumulate)
{
    __shared__ float As[64][17];
    __shared__ float Bs[16][64];

    int tx = (int)threadIdx.x;
    int ty = (int)threadIdx.y;
    int tid = ty * 16 + tx;
    int row_block = (int)blockIdx.y * 64;
    int col_block = (int)blockIdx.x * 64;

    float acc[4][4];
    #pragma unroll
    for (int i = 0; i < 4; i++)
        #pragma unroll
        for (int j = 0; j < 4; j++)
            acc[i][j] = 0.f;

    int a_row0 = tid >> 4;   // 0..15
    int a_col  = tid & 15;   // 0..15
    int b_row0 = tid >> 6;   // 0..3
    int b_col  = tid & 63;   // 0..63
    int gc_b   = col_block + b_col;

    for (int kb = 0; kb < K; kb += 16) {
        int gk_a = kb + a_col;
        #pragma unroll
        for (int s = 0; s < 64; s += 16) {
            int lr = a_row0 + s;
            int gr = row_block + lr;
            As[lr][a_col] = (gr < M && gk_a < K) ? X[(size_t)gr * K + gk_a] : 0.f;
        }
        #pragma unroll
        for (int s = 0; s < 16; s += 4) {
            int lr = b_row0 + s;
            int gk = kb + lr;
            Bs[lr][b_col] = (gk < K && gc_b < N) ? W[(size_t)gk * N + gc_b] : 0.f;
        }
        __syncthreads();

        #pragma unroll
        for (int kk = 0; kk < 16; kk++) {
            float a0 = As[ty * 4 + 0][kk];
            float a1 = As[ty * 4 + 1][kk];
            float a2 = As[ty * 4 + 2][kk];
            float a3 = As[ty * 4 + 3][kk];
            float b0 = Bs[kk][tx * 4 + 0];
            float b1 = Bs[kk][tx * 4 + 1];
            float b2 = Bs[kk][tx * 4 + 2];
            float b3 = Bs[kk][tx * 4 + 3];
            acc[0][0] += a0 * b0; acc[0][1] += a0 * b1; acc[0][2] += a0 * b2; acc[0][3] += a0 * b3;
            acc[1][0] += a1 * b0; acc[1][1] += a1 * b1; acc[1][2] += a1 * b2; acc[1][3] += a1 * b3;
            acc[2][0] += a2 * b0; acc[2][1] += a2 * b1; acc[2][2] += a2 * b2; acc[2][3] += a2 * b3;
            acc[3][0] += a3 * b0; acc[3][1] += a3 * b1; acc[3][2] += a3 * b2; acc[3][3] += a3 * b3;
        }
        __syncthreads();
    }

    float bv[4];
    #pragma unroll
    for (int j = 0; j < 4; j++) {
        int gc = col_block + tx * 4 + j;
        bv[j] = gc < N ? bias[gc] : 0.f;
    }
    #pragma unroll
    for (int i = 0; i < 4; i++) {
        int gr = row_block + ty * 4 + i;
        if (gr >= M) continue;
        #pragma unroll
        for (int j = 0; j < 4; j++) {
            int gc = col_block + tx * 4 + j;
            if (gc >= N) continue;
            float v = acc[i][j] + bv[j];
            if (relu && v < 0.f) v = 0.f;
            size_t out_idx = (size_t)gr * N + gc;
            if (accumulate) Y[out_idx] += v;
            else Y[out_idx] = v;
        }
    }
}

// Average ensemble members, clamp to stack/pot bounds, add blocker shift when
// active, and replace or blend into `corr`. Grid: (count, 1, 1), block: (192, 1, 1).
extern "C" __global__ void pf_leaf_finalize(
    const u32* __restrict__ active,
    const float* __restrict__ feat,
    const float* __restrict__ out_sum,
    const float* __restrict__ shift,
    const float* __restrict__ room,
    u32 count, int members, int use_removal, int replace, float weight,
    float* corr)
{
    u32 i = blockIdx.x;
    if (i >= count) return;
    u32 is_act = active[i];
    float r = room[i];
    float inv_m = members > 1 ? 1.f / (float)members : 1.f;
    const float* bal = feat + (size_t)i * FEAT_DIM + 2 * NC;
    const float* sum_row = out_sum + (size_t)i * OUT_DIM;
    const float* shift_row = shift + (size_t)i * OUT_DIM;
    float* dst = corr + (size_t)i * OUT_DIM;

    for (int j = (int)threadIdx.x; j < OUT_DIM; j += (int)blockDim.x) {
        if (!is_act) {
            if (replace) dst[j] = 0.f;
            continue;
        }
        float v = sum_row[j];
        if (members > 1) v *= inv_m;
        float b = bal[j];
        float c = isfinite(v) ? fminf(fmaxf(v, -r - b), 1.f + r - b) : 0.f;
        if (use_removal) c += shift_row[j];
        dst[j] = replace ? c : (1.f - weight) * dst[j] + weight * c;
    }
}
