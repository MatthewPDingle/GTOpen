// On-device Leafnet refresh kernels (mirrors preflop/leaf_model.rs + leafnet.rs).
//
// Pipeline per chunk of `count` learned heads-up flop terminals:
//  1. pf_leaf_features: read average-strategy reaches from `d_reach` /
//     `d_reach_mass`, build the 686-float feature vector (normalized ranges,
//     plain balanced shares, static pot/stack/rake/pot-type metadata), and
//     when card removal is active compute `leaf_blocker_shift`.
//  2. The net itself (net.cu): 686 features in, the members' summed 338
//     outputs out.
//  3. With tournament payouts, the payout net (leaf_icm.cu) adds what the
//     payouts change to the shift.
//  4. pf_leaf_finalize: average ensemble members, clamp to
//     `[-room - balanced, 1 + room - balanced]`, add the shift if active,
//     and replace or blend into `d_leaf_corr`.

typedef unsigned int u32;
#define NC 169
#define NR 13
#define FEAT_DIM 686
#define OUT_DIM 338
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

// Average ensemble members, clamp to stack/pot bounds, add the shift (of the
// blockers, the payouts or both) when active, and replace or blend into `corr`. Grid: (count, 1, 1), block: (192, 1, 1).
extern "C" __global__ void pf_leaf_finalize(
    const u32* __restrict__ active,
    const float* __restrict__ feat,
    const float* __restrict__ out_sum,
    const float* __restrict__ shift,
    const float* __restrict__ room,
    const u32* __restrict__ leaf_terms,
    const int* __restrict__ leaf_seats,
    int np,
    const float* __restrict__ potg,
    const u32* __restrict__ reach_src,
    const float* __restrict__ reach,
    const float* __restrict__ reach_mass,
    u32 count, int members, int use_shift, int replace, float weight,
    float* corr, float* drift_bb_out)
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

    u32 nd = leaf_terms[i];
    int s0 = leaf_seats[2 * i];
    int s1 = leaf_seats[2 * i + 1];
    u32 b0 = reach_src[(size_t)nd * np + s0];
    u32 b1 = reach_src[(size_t)nd * np + s1];
    float other_mass = potg[nd];
    for (int q = 0; q < np; q++) {
        if (q != s0 && q != s1) {
            other_mass *= reach_mass[reach_src[(size_t)nd * np + q]];
        }
    }
    float m0 = reach_mass[b0];
    float m1 = reach_mass[b1];
    float local_drift = 0.f;

    for (int j = (int)threadIdx.x; j < OUT_DIM; j += (int)blockDim.x) {
        if (!is_act) {
            if (replace) dst[j] = 0.f;
            continue;
        }
        float v = sum_row[j];
        if (members > 1) v *= inv_m;
        float b = bal[j];
        float c = isfinite(v) ? fminf(fmaxf(v, -r - b), 1.f + r - b) : 0.f;
        if (use_shift) c += shift_row[j];
        float old_c = dst[j];
        float new_c = replace ? c : (1.f - weight) * old_c + weight * c;
        dst[j] = new_c;
        int side = j >= NC ? 1 : 0;
        int h = side ? (j - NC) : j;
        float joint = other_mass * (side == 0
            ? reach[(size_t)b0 * NC + h] * m1
            : reach[(size_t)b1 * NC + h] * m0);
        local_drift += joint * fabsf(new_c - old_c);
    }
    if (drift_bb_out && is_act) {
        for (int off = 16; off > 0; off >>= 1) {
            local_drift += __shfl_down_sync(0xffffffffu, local_drift, off);
        }
        __shared__ float wsum[6];
        int lane = (int)threadIdx.x & 31;
        int warp = (int)threadIdx.x >> 5;
        if (lane == 0) wsum[warp] = local_drift;
        __syncthreads();
        if (threadIdx.x == 0) {
            float tot = wsum[0] + wsum[1] + wsum[2] + wsum[3] + wsum[4] + wsum[5];
            if (tot > 0.f) atomicAdd(drift_bb_out, tot);
        }
    }
}
