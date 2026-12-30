// Kernels of a solve in small numbers (gpu/small.rs), for spots that do not
// fit the card in f32. Normal solves use kernels.cu alone.
//
//  - Flop and turn: i16 regrets and u16 strategy sums, fractions of a scale
//    per node, as in store.rs, with its unbiased rounding (one threshold per
//    node, so suit twins round alike).
//  - River: the same (river_mode 0), or square-root scaled i8 regrets with
//    u8 (1) or plain u16 (2) strategy sums, in arenas of their own.
//  - Reaches: square-root scaled u16, reach = (q / 65535)^2 in [0, 1].
//
// copy_root, down_chance, up_fold, up_show and rnr_mix are the kernels of the
// same name in kernels.cu with such reaches: keep them in step.

typedef unsigned int u32;
typedef unsigned long long u64;
typedef signed char i8;
typedef unsigned char u8;
typedef short i16;
typedef unsigned short u16;
#define FIT_STRIDE 48
#define FIT_NA 8
#define SENTINEL 0xFFFFFFFFu

__device__ __forceinline__ float rounding_uniform(u64 seed)
{
    u64 bits = seed + 0x9E3779B97F4A7C15ull;
    bits = (bits ^ (bits >> 30)) * 0xBF58476D1CE4E5B9ull;
    bits = (bits ^ (bits >> 27)) * 0x94D049BB133111EBull;
    bits ^= bits >> 31;
    return (float)(bits >> 40) * (1.0f / 16777216.0f);
}

// Fast 32-bit avalanche hash (lowbias32): two 32-bit multiplies total.
__device__ __forceinline__ u32 hash32(u32 x)
{
    x ^= x >> 16;
    x *= 0x7feb352du;
    x ^= x >> 15;
    x *= 0x846ca68bu;
    x ^= x >> 16;
    return x;
}

__device__ __forceinline__ float round_unbiased(float value, float uniform)
{
    float fl = floorf(value);
    return fl + (uniform < (value - fl) ? 1.0f : 0.0f);
}

__device__ __forceinline__ short quant_i16_elem(float v, float max_v, float k, float uniform)
{
    if (v == 0.f || isnan(v)) return 0;
    if (v == max_v) return 32767;
    if (v == -max_v) return -32767;
    float s = v * k;
    if (s >= 32767.0f) return 32767;
    if (s <= -32767.0f) return -32767;
    int q = (int)round_unbiased(s, uniform);
    if (q > 32767) q = 32767;
    if (q < -32767) q = -32767;
    return (short)q;
}

__device__ __forceinline__ unsigned short quant_u16_elem(float v, float max_v, float k, float uniform)
{
    if (v <= 0.f || isnan(v)) return 0;
    if (v == max_v) return 65535;
    float s = v * k;
    if (s >= 65535.0f) return 65535;
    int q = (int)round_unbiased(s, uniform);
    if (q > 65535) q = 65535;
    if (q < 0) q = 0;
    return (unsigned short)q;
}

__device__ __forceinline__ float decode_i8_sqrt(i8 q, float max_v)
{
    float t = (float)q * (1.0f / 127.0f);
    return t * fabsf(t) * max_v;
}

__device__ __forceinline__ i8 quant_i8_sqrt_unbiased(float v, float max_v, float scale_sq, float u)
{
    if (v == 0.f || isnan(v) || !(max_v > 0.f)) return 0;
    float av = fabsf(v);
    if (av >= max_v) return v > 0.f ? 127 : -127;
    float y = av * scale_sq;
    int k = (int)__fsqrt_rn(y);
    int k2 = k * k;
    if ((float)k2 > y) { k--; k2 = k * k; }
    if (k >= 127) return v > 0.f ? 127 : -127;
    int q = k + (fmaf(u, (float)(2 * k + 1), (float)k2) < y ? 1 : 0);
    return (i8)(v > 0.f ? q : -q);
}

__device__ __forceinline__ float decode_u8_sqrt(u8 q, float max_v)
{
    float t = (float)q * (1.0f / 255.0f);
    return t * t * max_v;
}

__device__ __forceinline__ u8 quant_u8_sqrt_unbiased(float v, float max_v, float scale_sq, float u)
{
    if (v <= 0.f || isnan(v) || !(max_v > 0.f)) return 0u;
    if (v >= max_v) return 255u;
    float y = v * scale_sq;
    int k = (int)__fsqrt_rn(y);
    int k2 = k * k;
    if ((float)k2 > y) { k--; k2 = k * k; }
    if (k >= 255) return 255u;
    int q = k + (fmaf(u, (float)(2 * k + 1), (float)k2) < y ? 1 : 0);
    return (u8)q;
}

// Sqrt-companded u16 reach in [0, 1]: reach = (q / 65535)^2, no per-node scale.
__device__ __forceinline__ unsigned short encode_reach_u16(float r)
{
    if (r <= 0.f) return 0u;
    if (r >= 1.f) return 65535u;
    int q = (int)rintf(sqrtf(r) * 65535.0f);
    return (unsigned short)(q > 65535 ? 65535 : (q < 0 ? 0 : q));
}

__device__ __forceinline__ float decode_reach_u16(unsigned short q)
{
    float t = (float)q * (1.0f / 65535.0f);
    return t * t;
}

__device__ __forceinline__ float load_reach(const u16* buf, u64 idx)
{
    return decode_reach_u16(buf[idx]);
}

__device__ __forceinline__ void store_reach(u16* buf, u64 idx, float v)
{
    buf[idx] = encode_reach_u16(v);
}

// Two-sync block-wide max reduction for 128-thread blocks (non-NaN >= 0 inputs).
__device__ __forceinline__ void block_max2_128(
    float rval, float sval, float* sh_rmax, float* sh_smax, float& rmax_out, float& smax_out)
{
    #pragma unroll
    for (int off = 16; off > 0; off >>= 1) {
        rval = fmaxf(rval, __shfl_down_sync(0xffffffffu, rval, off));
        sval = fmaxf(sval, __shfl_down_sync(0xffffffffu, sval, off));
    }
    int lane = threadIdx.x & 31;
    int warp = threadIdx.x >> 5;
    if (lane == 0) {
        sh_rmax[warp] = rval;
        sh_smax[warp] = sval;
    }
    __syncthreads();
    if (warp == 0) {
        float rv = lane < 4 ? sh_rmax[lane] : 0.f;
        float sv = lane < 4 ? sh_smax[lane] : 0.f;
        rv = fmaxf(rv, __shfl_down_sync(0xffffffffu, rv, 2));
        sv = fmaxf(sv, __shfl_down_sync(0xffffffffu, sv, 2));
        rv = fmaxf(rv, __shfl_down_sync(0xffffffffu, rv, 1));
        sv = fmaxf(sv, __shfl_down_sync(0xffffffffu, sv, 1));
        if (lane == 0) { sh_rmax[0] = rv; sh_smax[0] = sv; }
    }
    __syncthreads();
    rmax_out = sh_rmax[0];
    smax_out = sh_smax[0];
}


// Down sweep reading i16 regrets (or i8 sqrt river regrets; scale cancels).
template<int NA>
__device__ __forceinline__ void down_action_i16_impl(
    u32 n, int actor, int nh_a,
    const int* __restrict__ node_na,
    const u8* __restrict__ node_street, int river_mode,
    const u64* __restrict__ node_data_off,
    const u32* __restrict__ node_children_start,
    const u32* __restrict__ children,
    const u32* __restrict__ rsrc0, const u32* __restrict__ rsrc1,
    const short* __restrict__ regrets0, const short* __restrict__ regrets1,
    const i8* __restrict__ regrets_rv0, const i8* __restrict__ regrets_rv1,
    const long long* __restrict__ lock_off,
    const float* __restrict__ lock_sigma,
    u16* reach0, u16* reach1)
{
    const int na = NA == 0 ? node_na[n] : NA;
    u64 doff = node_data_off[n];
    u32 cs = node_children_start[n];
    const short* regs = actor == 0 ? regrets0 : regrets1;
    u16* reach_a = actor == 0 ? reach0 : reach1;
    const u32* rsrc_a = actor == 0 ? rsrc0 : rsrc1;
    u32 src = rsrc_a[n];
    u64 parent_base = (u64)src * nh_a;

    u32 cslot[NA > 0 ? NA : 1];
    __shared__ u32 sh_cslot[8];
    bool small = na <= 8;
    if (NA > 0) {
        for (int a = 0; a < NA; a++) {
            cslot[a] = rsrc_a[children[cs + a]];
        }
    } else if (small) {
        for (int a = threadIdx.x; a < na; a += blockDim.x) {
            sh_cslot[a] = rsrc_a[children[cs + a]];
        }
        __syncthreads();
    }

    long long loff = lock_off[n];
    if (loff >= 0) {
        const float* sig = lock_sigma + loff;
        for (int i = threadIdx.x; i < nh_a; i += blockDim.x) {
            float pr = load_reach(reach_a, parent_base + i);
            for (int a = 0; a < na; a++) {
                u32 dst_slot = NA > 0 ? cslot[NA > 0 ? a : 0] : (small ? sh_cslot[a] : rsrc_a[children[cs + a]]);
                u64 dst = (u64)dst_slot * nh_a + i;
                store_reach(reach_a, dst, pr * sig[a * nh_a + i]);
            }
        }
        return;
    }

    if (river_mode != 0 && node_street[n] >= 2) {
        const i8* rrv = actor == 0 ? regrets_rv0 : regrets_rv1;
        for (int i = threadIdx.x; i < nh_a; i += blockDim.x) {
            int sum = 0;
            for (int a = 0; a < na; a++) {
                i8 q = rrv[doff + (u64)a * nh_a + i];
                if (q > 0) sum += (int)q * (int)q;
            }
            float pr = load_reach(reach_a, parent_base + i);
            float uni = pr / (float)na;
            float inv = sum > 0 ? (pr / (float)sum) : 0.f;
            for (int a = 0; a < na; a++) {
                u32 dst_slot = NA > 0 ? cslot[NA > 0 ? a : 0] : (small ? sh_cslot[a] : rsrc_a[children[cs + a]]);
                i8 q = rrv[doff + (u64)a * nh_a + i];
                int w = q > 0 ? ((int)q * (int)q) : 0;
                float v = sum > 0 ? ((float)w * inv) : uni;
                u64 dst = (u64)dst_slot * nh_a + i;
                store_reach(reach_a, dst, v);
            }
        }
        return;
    }

    short rc[NA > 0 ? NA : 8];
    for (int i = threadIdx.x; i < nh_a; i += blockDim.x) {
        int sum = 0;
        for (int a = 0; a < na; a++) {
            short r = regs[doff + (u64)a * nh_a + i];
            if (small) rc[a] = r;
            sum += r > 0 ? (int)r : 0;
        }
        float pr = load_reach(reach_a, parent_base + i);
        float uni = pr / (float)na;
        float inv = sum > 0 ? (pr / (float)sum) : 0.f;
        for (int a = 0; a < na; a++) {
            u32 dst_slot = NA > 0 ? cslot[NA > 0 ? a : 0] : (small ? sh_cslot[a] : rsrc_a[children[cs + a]]);
            short r = small ? rc[a] : regs[doff + (u64)a * nh_a + i];
            float v = sum > 0 ? (r > 0 ? (float)r * inv : 0.f) : uni;
            u64 dst = (u64)dst_slot * nh_a + i;
            store_reach(reach_a, dst, v);
        }
    }
}

extern "C" __global__ void down_action_i16(
    const u32* __restrict__ nodes, int start, int count,
    const int* __restrict__ node_player,
    const int* __restrict__ node_na,
    const u8* __restrict__ node_street, int river_mode,
    const u64* __restrict__ node_data_off,
    const u32* __restrict__ node_children_start,
    const u32* __restrict__ children,
    const u32* __restrict__ rsrc0, const u32* __restrict__ rsrc1,
    const short* __restrict__ regrets0, const short* __restrict__ regrets1,
    const i8* __restrict__ regrets_rv0, const i8* __restrict__ regrets_rv1,
    const long long* __restrict__ lock_off,
    const float* __restrict__ lock_sigma,
    u16* reach0, u16* reach1,
    int nh0, int nh1)
{
    if (blockIdx.x >= (u32)count) return;
    u32 n = nodes[start + blockIdx.x];
    int actor = node_player[n];
    int nh_a = actor == 0 ? nh0 : nh1;
    if (nh_a <= 0) return;
    const int na = node_na[n];
    if (na == 1) {
        u32 cs = node_children_start[n];
        u16* reach_a = actor == 0 ? reach0 : reach1;
        const u32* rsrc_a = actor == 0 ? rsrc0 : rsrc1;
        u64 parent_base = (u64)rsrc_a[n] * nh_a;
        u64 dst_base = (u64)rsrc_a[children[cs]] * nh_a;
        long long loff = lock_off[n];
        if (loff >= 0) {
            const float* sig = lock_sigma + loff;
            for (int i = threadIdx.x; i < nh_a; i += blockDim.x)
                store_reach(reach_a, dst_base + i, load_reach(reach_a, parent_base + i) * sig[i]);
        } else {
            for (int i = threadIdx.x; i < nh_a; i += blockDim.x)
                reach_a[dst_base + i] = reach_a[parent_base + i];
        }
        return;
    }
    if (na == 2) down_action_i16_impl<2>(n, actor, nh_a, node_na, node_street, river_mode, node_data_off, node_children_start, children, rsrc0, rsrc1, regrets0, regrets1, regrets_rv0, regrets_rv1, lock_off, lock_sigma, reach0, reach1);
    else if (na == 3) down_action_i16_impl<3>(n, actor, nh_a, node_na, node_street, river_mode, node_data_off, node_children_start, children, rsrc0, rsrc1, regrets0, regrets1, regrets_rv0, regrets_rv1, lock_off, lock_sigma, reach0, reach1);
    else if (na == 4) down_action_i16_impl<4>(n, actor, nh_a, node_na, node_street, river_mode, node_data_off, node_children_start, children, rsrc0, rsrc1, regrets0, regrets1, regrets_rv0, regrets_rv1, lock_off, lock_sigma, reach0, reach1);
    else down_action_i16_impl<0>(n, actor, nh_a, node_na, node_street, river_mode, node_data_off, node_children_start, children, rsrc0, rsrc1, regrets0, regrets1, regrets_rv0, regrets_rv1, lock_off, lock_sigma, reach0, reach1);
}

// Down sweep reading u16 strategy sums (or u8 sqrt / u16 river strategy; scale cancels).
template<int NA>
__device__ __forceinline__ void down_action_u16_impl(
    u32 n, int actor, int nh_a,
    const int* __restrict__ node_na,
    const u8* __restrict__ node_street, int river_mode,
    const u64* __restrict__ node_data_off,
    const u32* __restrict__ node_children_start,
    const u32* __restrict__ children,
    const u32* __restrict__ rsrc0, const u32* __restrict__ rsrc1,
    const unsigned short* __restrict__ strat0, const unsigned short* __restrict__ strat1,
    const u8* __restrict__ strat_rv0, const u8* __restrict__ strat_rv1,
    const long long* __restrict__ lock_off,
    const float* __restrict__ lock_sigma,
    u16* reach0, u16* reach1)
{
    const int na = NA == 0 ? node_na[n] : NA;
    u64 doff = node_data_off[n];
    u32 cs = node_children_start[n];
    const unsigned short* st = actor == 0 ? strat0 : strat1;
    u16* reach_a = actor == 0 ? reach0 : reach1;
    const u32* rsrc_a = actor == 0 ? rsrc0 : rsrc1;
    u32 src = rsrc_a[n];
    u64 parent_base = (u64)src * nh_a;

    u32 cslot[NA > 0 ? NA : 1];
    __shared__ u32 sh_cslot[8];
    bool small = na <= 8;
    if (NA > 0) {
        for (int a = 0; a < NA; a++) {
            cslot[a] = rsrc_a[children[cs + a]];
        }
    } else if (small) {
        for (int a = threadIdx.x; a < na; a += blockDim.x) {
            sh_cslot[a] = rsrc_a[children[cs + a]];
        }
        __syncthreads();
    }

    long long loff = lock_off[n];
    if (loff >= 0) {
        const float* sig = lock_sigma + loff;
        for (int i = threadIdx.x; i < nh_a; i += blockDim.x) {
            float pr = load_reach(reach_a, parent_base + i);
            for (int a = 0; a < na; a++) {
                u32 dst_slot = NA > 0 ? cslot[NA > 0 ? a : 0] : (small ? sh_cslot[a] : rsrc_a[children[cs + a]]);
                u64 dst = (u64)dst_slot * nh_a + i;
                store_reach(reach_a, dst, pr * sig[a * nh_a + i]);
            }
        }
        return;
    }

    if (river_mode != 0 && node_street[n] >= 2) {
        if (river_mode == 2) {
            const unsigned short* srv = (const unsigned short*)(actor == 0 ? strat_rv0 : strat_rv1);
            for (int i = threadIdx.x; i < nh_a; i += blockDim.x) {
                u32 sum = 0;
                for (int a = 0; a < na; a++) sum += (u32)srv[doff + (u64)a * nh_a + i];
                float pr = load_reach(reach_a, parent_base + i);
                float uni = pr / (float)na;
                float inv = sum > 0 ? (pr / (float)sum) : 0.f;
                for (int a = 0; a < na; a++) {
                    u32 dst_slot = NA > 0 ? cslot[NA > 0 ? a : 0] : (small ? sh_cslot[a] : rsrc_a[children[cs + a]]);
                    u32 s = (u32)srv[doff + (u64)a * nh_a + i];
                    float v = sum > 0 ? ((float)s * inv) : uni;
                    u64 dst = (u64)dst_slot * nh_a + i;
                    store_reach(reach_a, dst, v);
                }
            }
            return;
        }
        const u8* srv = actor == 0 ? strat_rv0 : strat_rv1;
        for (int i = threadIdx.x; i < nh_a; i += blockDim.x) {
            u32 sum = 0;
            for (int a = 0; a < na; a++) {
                u32 s = (u32)srv[doff + (u64)a * nh_a + i];
                sum += s * s;
            }
            float pr = load_reach(reach_a, parent_base + i);
            float uni = pr / (float)na;
            float inv = sum > 0 ? (pr / (float)sum) : 0.f;
            for (int a = 0; a < na; a++) {
                u32 dst_slot = NA > 0 ? cslot[NA > 0 ? a : 0] : (small ? sh_cslot[a] : rsrc_a[children[cs + a]]);
                u32 s = (u32)srv[doff + (u64)a * nh_a + i];
                float v = sum > 0 ? ((float)(s * s) * inv) : uni;
                u64 dst = (u64)dst_slot * nh_a + i;
                store_reach(reach_a, dst, v);
            }
        }
        return;
    }

    unsigned short sc[NA > 0 ? NA : 8];
    for (int i = threadIdx.x; i < nh_a; i += blockDim.x) {
        u32 sum = 0;
        for (int a = 0; a < na; a++) {
            unsigned short s = st[doff + (u64)a * nh_a + i];
            if (small) sc[a] = s;
            sum += (u32)s;
        }
        float pr = load_reach(reach_a, parent_base + i);
        float uni = pr / (float)na;
        float inv = sum > 0 ? (pr / (float)sum) : 0.f;
        for (int a = 0; a < na; a++) {
            u32 dst_slot = NA > 0 ? cslot[NA > 0 ? a : 0] : (small ? sh_cslot[a] : rsrc_a[children[cs + a]]);
            unsigned short s = small ? sc[a] : st[doff + (u64)a * nh_a + i];
            float v = sum > 0 ? ((float)s * inv) : uni;
            u64 dst = (u64)dst_slot * nh_a + i;
            store_reach(reach_a, dst, v);
        }
    }
}

extern "C" __global__ void down_action_u16(
    const u32* __restrict__ nodes, int start, int count,
    const int* __restrict__ node_player,
    const int* __restrict__ node_na,
    const u8* __restrict__ node_street, int river_mode,
    const u64* __restrict__ node_data_off,
    const u32* __restrict__ node_children_start,
    const u32* __restrict__ children,
    const u32* __restrict__ rsrc0, const u32* __restrict__ rsrc1,
    const unsigned short* __restrict__ strat0, const unsigned short* __restrict__ strat1,
    const u8* __restrict__ strat_rv0, const u8* __restrict__ strat_rv1,
    const long long* __restrict__ lock_off,
    const float* __restrict__ lock_sigma,
    u16* reach0, u16* reach1,
    int nh0, int nh1)
{
    if (blockIdx.x >= (u32)count) return;
    u32 n = nodes[start + blockIdx.x];
    int actor = node_player[n];
    int nh_a = actor == 0 ? nh0 : nh1;
    if (nh_a <= 0) return;
    const int na = node_na[n];
    if (na == 1) {
        u32 cs = node_children_start[n];
        u16* reach_a = actor == 0 ? reach0 : reach1;
        const u32* rsrc_a = actor == 0 ? rsrc0 : rsrc1;
        u64 parent_base = (u64)rsrc_a[n] * nh_a;
        u64 dst_base = (u64)rsrc_a[children[cs]] * nh_a;
        long long loff = lock_off[n];
        if (loff >= 0) {
            const float* sig = lock_sigma + loff;
            for (int i = threadIdx.x; i < nh_a; i += blockDim.x)
                store_reach(reach_a, dst_base + i, load_reach(reach_a, parent_base + i) * sig[i]);
        } else {
            for (int i = threadIdx.x; i < nh_a; i += blockDim.x)
                reach_a[dst_base + i] = reach_a[parent_base + i];
        }
        return;
    }
    if (na == 2) down_action_u16_impl<2>(n, actor, nh_a, node_na, node_street, river_mode, node_data_off, node_children_start, children, rsrc0, rsrc1, strat0, strat1, strat_rv0, strat_rv1, lock_off, lock_sigma, reach0, reach1);
    else if (na == 3) down_action_u16_impl<3>(n, actor, nh_a, node_na, node_street, river_mode, node_data_off, node_children_start, children, rsrc0, rsrc1, strat0, strat1, strat_rv0, strat_rv1, lock_off, lock_sigma, reach0, reach1);
    else if (na == 4) down_action_u16_impl<4>(n, actor, nh_a, node_na, node_street, river_mode, node_data_off, node_children_start, children, rsrc0, rsrc1, strat0, strat1, strat_rv0, strat_rv1, lock_off, lock_sigma, reach0, reach1);
    else down_action_u16_impl<0>(n, actor, nh_a, node_na, node_street, river_mode, node_data_off, node_children_start, children, rsrc0, rsrc1, strat0, strat1, strat_rv0, strat_rv1, lock_off, lock_sigma, reach0, reach1);
}

// Up sweep, quantized action nodes (i16 regrets + u16 strategy + per-node f32 scales,
// plus sqrt-companded i8/u8 or i8/u16 river modes).
template<int NA>
__device__ __forceinline__ void up_action_q_impl(
    u32 n, int p,
    const int* __restrict__ node_player, const int* __restrict__ node_na,
    const u8* __restrict__ node_street, int river_mode,
    const u64* __restrict__ node_data_off,
    const u32* __restrict__ node_children_start,
    const u32* __restrict__ children,
    short* regrets_p, float* rscale_p,
    unsigned short* strat_p, float* sscale_p,
    i8* regrets_rv_p, u8* strat_rv_p,
    const u32* __restrict__ rsrc_p,
    const u16* __restrict__ reach_p_buf,
    const long long* __restrict__ lock_off,
    const float* __restrict__ lock_sigma,
    const u32* __restrict__ cfv_slot, float* cfv,
    const float* __restrict__ disc,
    const u32* __restrict__ iter_ptr,
    int nh_p, int nh_max)
{
    __shared__ float sh_rmax[128];
    __shared__ float sh_smax[128];
    __shared__ u32 sh_cslot[8];

    const int na = NA == 0 ? node_na[n] : NA;
    u32 cs = node_children_start[n];
    float* cfv_n = cfv + (u64)cfv_slot[n] * nh_max;

    u32 cslot[NA > 0 ? NA : 1];
    bool small = na <= 8;
    if (NA > 0) {
        for (int a = 0; a < NA; a++) {
            cslot[a] = cfv_slot[children[cs + a]];
        }
    } else if (small) {
        for (int a = threadIdx.x; a < na; a += blockDim.x) {
            sh_cslot[a] = cfv_slot[children[cs + a]];
        }
        __syncthreads();
    }

    if (node_player[n] != p) {
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float acc = 0.f;
            for (int a = 0; a < na; a++) {
                u32 cs_a = NA > 0 ? cslot[NA > 0 ? a : 0] : (small ? sh_cslot[a] : cfv_slot[children[cs + a]]);
                acc += cfv[(u64)cs_a * nh_max + i];
            }
            cfv_n[i] = acc;
        }
        return;
    }

    long long loff = lock_off[n];
    if (loff >= 0) {
        const float* sig = lock_sigma + loff;
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float out = 0.f;
            for (int a = 0; a < na; a++) {
                u32 cs_a = NA > 0 ? cslot[NA > 0 ? a : 0] : (small ? sh_cslot[a] : cfv_slot[children[cs + a]]);
                out += sig[a * nh_p + i] * cfv[(u64)cs_a * nh_max + i];
            }
            cfv_n[i] = out;
        }
        return;
    }

    float pos = disc[0], neg = disc[1], ds = disc[2];
    float kr = rscale_p[n] * (1.0f / 32767.0f);
    float kss = sscale_p[n] * (1.0f / 65535.0f) * ds;
    u64 doff = node_data_off[n];
    u64 rp_base = (u64)rsrc_p[n] * nh_p;
    float uni = 1.f / (float)na;

    if (river_mode == 1 && node_street[n] >= 2) {
        float old_rmax = rscale_p[n];
        float old_smax_ds = sscale_p[n] * ds;
        i8 qc[NA > 0 ? NA : 8];
        float vc[NA > 0 ? NA : 8];
        float local_rmax = 0.f, local_smax = 0.f;
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            int sum = 0;
            for (int a = 0; a < na; a++) {
                i8 qv = regrets_rv_p[doff + (u64)a * nh_p + i];
                if (small) qc[a] = qv;
                if (qv > 0) sum += (int)qv * (int)qv;
            }
            float inv_sum = sum > 0 ? (1.f / (float)sum) : 0.f;
            float reach = load_reach(reach_p_buf, rp_base + i);
            float out = 0.f;
            for (int a = 0; a < na; a++) {
                i8 qv = small ? qc[a] : regrets_rv_p[doff + (u64)a * nh_p + i];
                int w = qv > 0 ? ((int)qv * (int)qv) : 0;
                float sig = sum > 0 ? ((float)w * inv_sum) : uni;
                u32 cs_a = NA > 0 ? cslot[NA > 0 ? a : 0] : (small ? sh_cslot[a] : cfv_slot[children[cs + a]]);
                float v = cfv[(u64)cs_a * nh_max + i];
                if (small) vc[a] = v;
                out += sig * v;
                u8 sq = strat_rv_p[doff + (u64)a * nh_p + i];
                float ns = decode_u8_sqrt(sq, old_smax_ds) + reach * sig;
                if (ns > local_smax) local_smax = ns;
            }
            cfv_n[i] = out;
            for (int a = 0; a < na; a++) {
                i8 qv = small ? qc[a] : regrets_rv_p[doff + (u64)a * nh_p + i];
                float val = small ? vc[a] : cfv[(u64)cfv_slot[children[cs + a]] * nh_max + i];
                float nr = decode_i8_sqrt(qv, old_rmax) * (qv > 0 ? pos : neg) + (val - out);
                float ar = fabsf(nr);
                if (ar > local_rmax) local_rmax = ar;
            }
        }
        sh_rmax[threadIdx.x] = local_rmax;
        sh_smax[threadIdx.x] = local_smax;
        __syncthreads();
        for (int step = blockDim.x >> 1; step > 0; step >>= 1) {
            if (threadIdx.x < (u32)step) {
                if (sh_rmax[threadIdx.x + step] > sh_rmax[threadIdx.x]) sh_rmax[threadIdx.x] = sh_rmax[threadIdx.x + step];
                if (sh_smax[threadIdx.x + step] > sh_smax[threadIdx.x]) sh_smax[threadIdx.x] = sh_smax[threadIdx.x + step];
            }
            __syncthreads();
        }
        float rmax = sh_rmax[0], smax = sh_smax[0];
        bool r_valid = (rmax > 0.f) && isfinite(rmax);
        bool s_valid = (smax > 0.f) && isfinite(smax);
        if (threadIdx.x == 0) {
            rscale_p[n] = r_valid ? rmax : 0.f;
            sscale_p[n] = s_valid ? smax : 0.f;
        }
        if (!r_valid && !s_valid) {
            u64 total_len = (u64)na * nh_p;
            for (u64 t = threadIdx.x; t < total_len; t += blockDim.x) {
                regrets_rv_p[doff + t] = 0;
                strat_rv_p[doff + t] = 0u;
            }
            return;
        }
        u32 base_seed = hash32((*iter_ptr) * 0x9E3779B9u ^ n);
        float r_scale_sq = r_valid ? (16129.0f / rmax) : 0.f;
        float s_scale_sq = s_valid ? (65025.0f / smax) : 0.f;
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            int sum = 0;
            for (int a = 0; a < na; a++) {
                i8 qv = regrets_rv_p[doff + (u64)a * nh_p + i];
                if (small) qc[a] = qv;
                if (qv > 0) sum += (int)qv * (int)qv;
            }
            float inv_sum = sum > 0 ? (1.f / (float)sum) : 0.f;
            float reach = s_valid ? load_reach(reach_p_buf, rp_base + i) : 0.f;
            float out = r_valid ? cfv_n[i] : 0.f;
            u32 h_i = base_seed ^ ((u32)i * 0x9E3779B9u);
            for (int a = 0; a < na; a++) {
                u64 idx = doff + (u64)a * nh_p + i;
                i8 qv = small ? qc[a] : regrets_rv_p[idx];
                u32 h = hash32(h_i + (u32)a * 0x85EBCA6Bu);
                if (r_valid) {
                    u32 cs_a = NA > 0 ? cslot[NA > 0 ? a : 0] : (small ? sh_cslot[a] : cfv_slot[children[cs + a]]);
                    float val = cfv[(u64)cs_a * nh_max + i];
                    float nr = decode_i8_sqrt(qv, old_rmax) * (qv > 0 ? pos : neg) + (val - out);
                    float ur = (float)(h & 0xFFFFu) * (1.0f / 65536.0f);
                    regrets_rv_p[idx] = quant_i8_sqrt_unbiased(nr, rmax, r_scale_sq, ur);
                } else {
                    regrets_rv_p[idx] = 0;
                }
                if (s_valid) {
                    int w = qv > 0 ? ((int)qv * (int)qv) : 0;
                    float sig = sum > 0 ? ((float)w * inv_sum) : uni;
                    u8 sq = strat_rv_p[idx];
                    float ns = decode_u8_sqrt(sq, old_smax_ds) + reach * sig;
                    float us = (float)(h >> 16) * (1.0f / 65536.0f);
                    strat_rv_p[idx] = quant_u8_sqrt_unbiased(ns, smax, s_scale_sq, us);
                } else {
                    strat_rv_p[idx] = 0u;
                }
            }
        }
        return;
    }

    if (river_mode == 2 && node_street[n] >= 2) {
        float old_rmax = rscale_p[n];
        float kss_rv = sscale_p[n] * (1.0f / 65535.0f) * ds;
        unsigned short* strat_rv_u16 = (unsigned short*)strat_rv_p;
        i8 qc[NA > 0 ? NA : 8];
        float vc[NA > 0 ? NA : 8];
        float local_rmax = 0.f, local_smax = 0.f;
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            int sum = 0;
            for (int a = 0; a < na; a++) {
                i8 qv = regrets_rv_p[doff + (u64)a * nh_p + i];
                if (small) qc[a] = qv;
                if (qv > 0) sum += (int)qv * (int)qv;
            }
            float inv_sum = sum > 0 ? (1.f / (float)sum) : 0.f;
            float reach = load_reach(reach_p_buf, rp_base + i);
            float out = 0.f;
            for (int a = 0; a < na; a++) {
                i8 qv = small ? qc[a] : regrets_rv_p[doff + (u64)a * nh_p + i];
                int w = qv > 0 ? ((int)qv * (int)qv) : 0;
                float sig = sum > 0 ? ((float)w * inv_sum) : uni;
                u32 cs_a = NA > 0 ? cslot[NA > 0 ? a : 0] : (small ? sh_cslot[a] : cfv_slot[children[cs + a]]);
                float v = cfv[(u64)cs_a * nh_max + i];
                if (small) vc[a] = v;
                out += sig * v;
                float ns = (float)strat_rv_u16[doff + (u64)a * nh_p + i] * kss_rv + reach * sig;
                if (ns > local_smax) local_smax = ns;
            }
            cfv_n[i] = out;
            for (int a = 0; a < na; a++) {
                i8 qv = small ? qc[a] : regrets_rv_p[doff + (u64)a * nh_p + i];
                float val = small ? vc[a] : cfv[(u64)cfv_slot[children[cs + a]] * nh_max + i];
                float nr = decode_i8_sqrt(qv, old_rmax) * (qv > 0 ? pos : neg) + (val - out);
                float ar = fabsf(nr);
                if (ar > local_rmax) local_rmax = ar;
            }
        }
        sh_rmax[threadIdx.x] = local_rmax;
        sh_smax[threadIdx.x] = local_smax;
        __syncthreads();
        for (int step = blockDim.x >> 1; step > 0; step >>= 1) {
            if (threadIdx.x < (u32)step) {
                if (sh_rmax[threadIdx.x + step] > sh_rmax[threadIdx.x]) sh_rmax[threadIdx.x] = sh_rmax[threadIdx.x + step];
                if (sh_smax[threadIdx.x + step] > sh_smax[threadIdx.x]) sh_smax[threadIdx.x] = sh_smax[threadIdx.x + step];
            }
            __syncthreads();
        }
        float rmax = sh_rmax[0], smax = sh_smax[0];
        bool r_valid = (rmax > 0.f) && isfinite(rmax);
        bool s_valid = (smax > 0.f) && isfinite(smax);
        if (threadIdx.x == 0) {
            rscale_p[n] = r_valid ? rmax : 0.f;
            sscale_p[n] = s_valid ? smax : 0.f;
        }
        if (!r_valid && !s_valid) {
            u64 total_len = (u64)na * nh_p;
            for (u64 t = threadIdx.x; t < total_len; t += blockDim.x) {
                regrets_rv_p[doff + t] = 0;
                strat_rv_u16[doff + t] = 0;
            }
            return;
        }
        u64 seed = ((u64)(*iter_ptr) << 32) | (u64)n;
        u32 base_seed = hash32((*iter_ptr) * 0x9E3779B9u ^ n);
        float us_node = rounding_uniform(seed ^ 0xD1B54A32D192ED03ull);
        float r_scale_sq = r_valid ? (16129.0f / rmax) : 0.f;
        float s_inv = s_valid ? (65535.0f / smax) : 0.f;
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            int sum = 0;
            for (int a = 0; a < na; a++) {
                i8 qv = regrets_rv_p[doff + (u64)a * nh_p + i];
                if (small) qc[a] = qv;
                if (qv > 0) sum += (int)qv * (int)qv;
            }
            float inv_sum = sum > 0 ? (1.f / (float)sum) : 0.f;
            float reach = s_valid ? load_reach(reach_p_buf, rp_base + i) : 0.f;
            float out = r_valid ? cfv_n[i] : 0.f;
            u32 h_i = base_seed ^ ((u32)i * 0x9E3779B9u);
            for (int a = 0; a < na; a++) {
                u64 idx = doff + (u64)a * nh_p + i;
                i8 qv = small ? qc[a] : regrets_rv_p[idx];
                if (r_valid) {
                    u32 cs_a = NA > 0 ? cslot[NA > 0 ? a : 0] : (small ? sh_cslot[a] : cfv_slot[children[cs + a]]);
                    float val = cfv[(u64)cs_a * nh_max + i];
                    float nr = decode_i8_sqrt(qv, old_rmax) * (qv > 0 ? pos : neg) + (val - out);
                    u32 h = hash32(h_i + (u32)a * 0x85EBCA6Bu);
                    float ur = (float)(h & 0xFFFFu) * (1.0f / 65536.0f);
                    regrets_rv_p[idx] = quant_i8_sqrt_unbiased(nr, rmax, r_scale_sq, ur);
                } else {
                    regrets_rv_p[idx] = 0;
                }
                if (s_valid) {
                    int w = qv > 0 ? ((int)qv * (int)qv) : 0;
                    float sig = sum > 0 ? ((float)w * inv_sum) : uni;
                    float ns = (float)strat_rv_u16[idx] * kss_rv + reach * sig;
                    strat_rv_u16[idx] = quant_u16_elem(ns, smax, s_inv, us_node);
                } else {
                    strat_rv_u16[idx] = 0;
                }
            }
        }
        return;
    }

    // Single-pass fast path for common small action counts and <= 384 hands:
    // buffers nr/ns in registers to eliminate all Pass-2 global reads.
    if (NA > 0 && blockDim.x == 128 && nh_p <= 384) {
        enum { NA_SZ = NA > 0 ? NA : 1 };
        float nr_buf[3][NA_SZ];
        float ns_buf[3][NA_SZ];
        float local_rmax = 0.f;
        float local_smax = 0.f;
        #pragma unroll
        for (int it = 0; it < 3; it++) {
            int i = (int)threadIdx.x + it * 128;
            if (i < nh_p) {
                short qc[NA_SZ];
                float vc[NA_SZ];
                int sum = 0;
                #pragma unroll
                for (int a = 0; a < NA_SZ; a++) {
                    short qv = regrets_p[doff + (u64)a * nh_p + i];
                    qc[a] = qv;
                    sum += qv > 0 ? (int)qv : 0;
                }
                float inv_sum = sum > 0 ? (1.f / (float)sum) : 0.f;
                float reach = load_reach(reach_p_buf, rp_base + i);
                float out = 0.f;
                #pragma unroll
                for (int a = 0; a < NA_SZ; a++) {
                    short qv = qc[a];
                    float sig = sum > 0 ? (qv > 0 ? (float)qv * inv_sum : 0.f) : uni;
                    float v = cfv[(u64)cslot[a] * nh_max + i];
                    vc[a] = v;
                    out += sig * v;
                    float ns = (float)strat_p[doff + (u64)a * nh_p + i] * kss + reach * sig;
                    ns_buf[it][a] = ns;
                    if (ns > local_smax) local_smax = ns;
                }
                cfv_n[i] = out;
                #pragma unroll
                for (int a = 0; a < NA_SZ; a++) {
                    short qv = qc[a];
                    float d = qv > 0 ? pos : neg;
                    float nr = (float)qv * kr * d + (vc[a] - out);
                    nr_buf[it][a] = nr;
                    float ar = fabsf(nr);
                    if (ar > local_rmax) local_rmax = ar;
                }
            }
        }
        float rmax, smax;
        block_max2_128(local_rmax, local_smax, sh_rmax, sh_smax, rmax, smax);
        bool r_valid = (rmax > 0.f) && isfinite(rmax);
        bool s_valid = (smax > 0.f) && isfinite(smax);
        if (threadIdx.x == 0) {
            rscale_p[n] = r_valid ? rmax : 0.f;
            sscale_p[n] = s_valid ? smax : 0.f;
        }
        if (!r_valid && !s_valid) {
            u64 total_len = (u64)NA_SZ * nh_p;
            for (u64 t = threadIdx.x; t < total_len; t += 128) {
                regrets_p[doff + t] = 0;
                strat_p[doff + t] = 0;
            }
            return;
        }
        u64 seed = ((u64)(*iter_ptr) << 32) | (u64)n;
        float ur = rounding_uniform(seed);
        float us = rounding_uniform(seed ^ 0xD1B54A32D192ED03ull);
        float r_inv = r_valid ? (32767.0f / rmax) : 0.f;
        float s_inv = s_valid ? (65535.0f / smax) : 0.f;
        #pragma unroll
        for (int it = 0; it < 3; it++) {
            int i = (int)threadIdx.x + it * 128;
            if (i < nh_p) {
                #pragma unroll
                for (int a = 0; a < NA_SZ; a++) {
                    u64 idx = doff + (u64)a * nh_p + i;
                    strat_p[idx] = s_valid ? quant_u16_elem(ns_buf[it][a], smax, s_inv, us) : 0;
                    regrets_p[idx] = r_valid ? quant_i16_elem(nr_buf[it][a], rmax, r_inv, ur) : 0;
                }
            }
        }
        return;
    }


    short qc[NA > 0 ? NA : 8];
    float vc[NA > 0 ? NA : 8];

    float local_rmax = 0.f;
    float local_smax = 0.f;
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        int sum = 0;
        for (int a = 0; a < na; a++) {
            short qv = regrets_p[doff + (u64)a * nh_p + i];
            if (small) qc[a] = qv;
            sum += qv > 0 ? (int)qv : 0;
        }
        float inv_sum = sum > 0 ? (1.f / (float)sum) : 0.f;
        float reach = load_reach(reach_p_buf, rp_base + i);
        float out = 0.f;
        for (int a = 0; a < na; a++) {
            short qv = small ? qc[a] : regrets_p[doff + (u64)a * nh_p + i];
            float sig = sum > 0 ? (qv > 0 ? (float)qv * inv_sum : 0.f) : uni;
            u32 cs_a = NA > 0 ? cslot[NA > 0 ? a : 0] : (small ? sh_cslot[a] : cfv_slot[children[cs + a]]);
            float v = cfv[(u64)cs_a * nh_max + i];
            if (small) vc[a] = v;
            out += sig * v;
            float ns = (float)strat_p[doff + (u64)a * nh_p + i] * kss + reach * sig;
            if (ns > local_smax) local_smax = ns;
        }
        cfv_n[i] = out;
        for (int a = 0; a < na; a++) {
            short qv = small ? qc[a] : regrets_p[doff + (u64)a * nh_p + i];
            float val = small ? vc[a] : cfv[(u64)cfv_slot[children[cs + a]] * nh_max + i];
            float d = qv > 0 ? pos : neg;
            float nr = (float)qv * kr * d + (val - out);
            float ar = fabsf(nr);
            if (ar > local_rmax) local_rmax = ar;
        }
    }

    sh_rmax[threadIdx.x] = local_rmax;
    sh_smax[threadIdx.x] = local_smax;
    __syncthreads();
    for (int step = blockDim.x >> 1; step > 0; step >>= 1) {
        if (threadIdx.x < (u32)step) {
            float rr = sh_rmax[threadIdx.x + step];
            if (rr > sh_rmax[threadIdx.x]) sh_rmax[threadIdx.x] = rr;
            float sr = sh_smax[threadIdx.x + step];
            if (sr > sh_smax[threadIdx.x]) sh_smax[threadIdx.x] = sr;
        }
        __syncthreads();
    }

    float rmax = sh_rmax[0];
    float smax = sh_smax[0];
    bool r_valid = (rmax > 0.f) && isfinite(rmax);
    bool s_valid = (smax > 0.f) && isfinite(smax);
    if (threadIdx.x == 0) {
        rscale_p[n] = r_valid ? rmax : 0.f;
        sscale_p[n] = s_valid ? smax : 0.f;
    }
    if (!r_valid && !s_valid) {
        u64 total_len = (u64)na * nh_p;
        for (u64 t = threadIdx.x; t < total_len; t += blockDim.x) {
            regrets_p[doff + t] = 0;
            strat_p[doff + t] = 0;
        }
        return;
    }

    u64 seed = ((u64)(*iter_ptr) << 32) | (u64)n;
    float ur = rounding_uniform(seed);
    float us = rounding_uniform(seed ^ 0xD1B54A32D192ED03ull);
    float r_inv = r_valid ? (32767.0f / rmax) : 0.f;
    float s_inv = s_valid ? (65535.0f / smax) : 0.f;

    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        int sum = 0;
        for (int a = 0; a < na; a++) {
            short qv = regrets_p[doff + (u64)a * nh_p + i];
            if (small) qc[a] = qv;
            sum += qv > 0 ? (int)qv : 0;
        }
        float inv_sum = sum > 0 ? (1.f / (float)sum) : 0.f;
        float reach = s_valid ? load_reach(reach_p_buf, rp_base + i) : 0.f;
        float out = r_valid ? cfv_n[i] : 0.f;
        for (int a = 0; a < na; a++) {
            u64 idx = doff + (u64)a * nh_p + i;
            short qv = small ? qc[a] : regrets_p[idx];
            if (s_valid) {
                float sig = sum > 0 ? (qv > 0 ? (float)qv * inv_sum : 0.f) : uni;
                float ns = (float)strat_p[idx] * kss + reach * sig;
                strat_p[idx] = quant_u16_elem(ns, smax, s_inv, us);
            } else {
                strat_p[idx] = 0;
            }
            if (r_valid) {
                u32 cs_a = NA > 0 ? cslot[NA > 0 ? a : 0] : (small ? sh_cslot[a] : cfv_slot[children[cs + a]]);
                float val = cfv[(u64)cs_a * nh_max + i];
                float d = qv > 0 ? pos : neg;
                float nr = (float)qv * kr * d + (val - out);
                regrets_p[idx] = quant_i16_elem(nr, rmax, r_inv, ur);
            } else {
                regrets_p[idx] = 0;
            }
        }
    }
}

extern "C" __global__ void up_action_q(
    const u32* __restrict__ nodes, int start, int count, int p,
    const int* __restrict__ node_player, const int* __restrict__ node_na,
    const u8* __restrict__ node_street, int river_mode,
    const u64* __restrict__ node_data_off,
    const u32* __restrict__ node_children_start,
    const u32* __restrict__ children,
    short* regrets_p, float* rscale_p,
    unsigned short* strat_p, float* sscale_p,
    i8* regrets_rv_p, u8* strat_rv_p,
    const u32* __restrict__ rsrc_p,
    const u16* __restrict__ reach_p_buf,
    const long long* __restrict__ lock_off,
    const float* __restrict__ lock_sigma,
    const u32* __restrict__ cfv_slot, float* cfv,
    const float* __restrict__ disc,
    const u32* __restrict__ iter_ptr,
    int nh_p, int nh_max)
{
    if (blockIdx.x >= (u32)count) return;
    u32 n = nodes[start + blockIdx.x];
    const int na = node_na[n];
    if (na == 1) {
        u32 cs = node_children_start[n];
        u32 cslot0 = cfv_slot[children[cs]];
        float* cfv_n = cfv + (u64)cfv_slot[n] * nh_max;
        if (node_player[n] == p) {
            long long loff = lock_off[n];
            if (loff >= 0) {
                const float* sig = lock_sigma + loff;
                for (int i = threadIdx.x; i < nh_p; i += blockDim.x)
                    cfv_n[i] = sig[i] * cfv[(u64)cslot0 * nh_max + i];
                return;
            }
        }
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x)
            cfv_n[i] = cfv[(u64)cslot0 * nh_max + i];
        return;
    }
    if (na == 2) up_action_q_impl<2>(n, p, node_player, node_na, node_street, river_mode, node_data_off, node_children_start, children, regrets_p, rscale_p, strat_p, sscale_p, regrets_rv_p, strat_rv_p, rsrc_p, reach_p_buf, lock_off, lock_sigma, cfv_slot, cfv, disc, iter_ptr, nh_p, nh_max);
    else if (na == 3) up_action_q_impl<3>(n, p, node_player, node_na, node_street, river_mode, node_data_off, node_children_start, children, regrets_p, rscale_p, strat_p, sscale_p, regrets_rv_p, strat_rv_p, rsrc_p, reach_p_buf, lock_off, lock_sigma, cfv_slot, cfv, disc, iter_ptr, nh_p, nh_max);
    else if (na == 4) up_action_q_impl<4>(n, p, node_player, node_na, node_street, river_mode, node_data_off, node_children_start, children, regrets_p, rscale_p, strat_p, sscale_p, regrets_rv_p, strat_rv_p, rsrc_p, reach_p_buf, lock_off, lock_sigma, cfv_slot, cfv, disc, iter_ptr, nh_p, nh_max);
    else up_action_q_impl<0>(n, p, node_player, node_na, node_street, river_mode, node_data_off, node_children_start, children, regrets_p, rscale_p, strat_p, sscale_p, regrets_rv_p, strat_rv_p, rsrc_p, reach_p_buf, lock_off, lock_sigma, cfv_slot, cfv, disc, iter_ptr, nh_p, nh_max);
}

// Evaluation up sweep reading u16 strategy sums (or u8 sqrt / u16 river strategy).
extern "C" __global__ void up_action_eval_u16(
    const u32* __restrict__ nodes, int start, int count, int p, int mode,
    const int* __restrict__ node_player, const int* __restrict__ node_na,
    const u8* __restrict__ node_street, int river_mode,
    const u64* __restrict__ node_data_off,
    const u32* __restrict__ node_children_start,
    const u32* __restrict__ children,
    const unsigned short* __restrict__ strat_p,
    const u8* __restrict__ strat_rv_p,
    const long long* __restrict__ lock_off,
    const float* __restrict__ lock_sigma,
    const u32* __restrict__ cfv_slot, float* cfv,
    int nh_p, int nh_max)
{
    __shared__ u32 sh_cslot[8];
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    int na = node_na[n];
    u32 cs = node_children_start[n];
    float* cfv_n = cfv + (u64)cfv_slot[n] * nh_max;
    if (na == 1) {
        u32 cslot0 = cfv_slot[children[cs]];
        if (node_player[n] == p) {
            long long loff = lock_off[n];
            if (loff >= 0) {
                const float* sig = lock_sigma + loff;
                for (int i = threadIdx.x; i < nh_p; i += blockDim.x)
                    cfv_n[i] = sig[i] * cfv[(u64)cslot0 * nh_max + i];
                return;
            }
        }
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x)
            cfv_n[i] = cfv[(u64)cslot0 * nh_max + i];
        return;
    }
    bool small = na > 0 && na <= 8;
    if (small) {
        for (int a = threadIdx.x; a < na; a += blockDim.x) {
            sh_cslot[a] = cfv_slot[children[cs + a]];
        }
        __syncthreads();
    }
    if (node_player[n] != p) {
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float acc = 0.f;
            for (int a = 0; a < na; a++) {
                u32 cs_a = small ? sh_cslot[a] : cfv_slot[children[cs + a]];
                acc += cfv[(u64)cs_a * nh_max + i];
            }
            cfv_n[i] = acc;
        }
        return;
    }
    long long loff = lock_off[n];
    if (loff == -2) mode = 1;
    if (loff >= 0) {
        const float* sig = lock_sigma + loff;
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float out = 0.f;
            for (int a = 0; a < na; a++) {
                u32 cs_a = small ? sh_cslot[a] : cfv_slot[children[cs + a]];
                out += sig[a * nh_p + i] * cfv[(u64)cs_a * nh_max + i];
            }
            cfv_n[i] = out;
        }
        return;
    }
    if (mode == 0) {
        u32 cs0 = small ? sh_cslot[0] : cfv_slot[children[cs]];
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float best = cfv[(u64)cs0 * nh_max + i];
            for (int a = 1; a < na; a++) {
                u32 cs_a = small ? sh_cslot[a] : cfv_slot[children[cs + a]];
                float v = cfv[(u64)cs_a * nh_max + i];
                if (v > best) best = v;
            }
            cfv_n[i] = best;
        }
    } else {
        u64 doff = node_data_off[n];
        float uni = 1.f / (float)na;
        if (river_mode != 0 && node_street[n] >= 2) {
            if (river_mode == 2) {
                const unsigned short* srv = (const unsigned short*)strat_rv_p;
                for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
                    u32 sum = 0;
                    for (int a = 0; a < na; a++) sum += (u32)srv[doff + (u64)a * nh_p + i];
                    float inv = sum > 0 ? (1.f / (float)sum) : 0.f;
                    float out = 0.f;
                    for (int a = 0; a < na; a++) {
                        u32 s = (u32)srv[doff + (u64)a * nh_p + i];
                        float sig = sum > 0 ? ((float)s * inv) : uni;
                        u32 cs_a = small ? sh_cslot[a] : cfv_slot[children[cs + a]];
                        out += sig * cfv[(u64)cs_a * nh_max + i];
                    }
                    cfv_n[i] = out;
                }
                return;
            }
            for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
                u32 sum = 0;
                for (int a = 0; a < na; a++) {
                    u32 s = (u32)strat_rv_p[doff + (u64)a * nh_p + i];
                    sum += s * s;
                }
                float inv = sum > 0 ? (1.f / (float)sum) : 0.f;
                float out = 0.f;
                for (int a = 0; a < na; a++) {
                    u32 s = (u32)strat_rv_p[doff + (u64)a * nh_p + i];
                    float sig = sum > 0 ? ((float)(s * s) * inv) : uni;
                    u32 cs_a = small ? sh_cslot[a] : cfv_slot[children[cs + a]];
                    out += sig * cfv[(u64)cs_a * nh_max + i];
                }
                cfv_n[i] = out;
            }
            return;
        }
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            u32 sum = 0;
            for (int a = 0; a < na; a++)
                sum += (u32)strat_p[doff + (u64)a * nh_p + i];
            float inv = sum > 0 ? (1.f / (float)sum) : 0.f;
            float out = 0.f;
            for (int a = 0; a < na; a++) {
                unsigned short s = strat_p[doff + (u64)a * nh_p + i];
                float sig = sum > 0 ? ((float)s * inv) : uni;
                u32 cs_a = small ? sh_cslot[a] : cfv_slot[children[cs + a]];
                out += sig * cfv[(u64)cs_a * nh_max + i];
            }
            cfv_n[i] = out;
        }
    }
}

extern "C" __global__ void fit_apply_i16(
    const u32* __restrict__ fit_order, int start, int count,
    const u32* __restrict__ fit_node, float* fit,
    const int* __restrict__ node_na,
    const u8* __restrict__ node_street, int river_mode,
    const u64* __restrict__ node_data_off,
    const u32* __restrict__ node_children_start,
    const u32* __restrict__ children,
    const short* __restrict__ regrets_p,
    const i8* __restrict__ regrets_rv_p,
    const u32* __restrict__ rsrc_p, const u16* __restrict__ reach_p_buf,
    const u32* __restrict__ cfv_slot, float* cfv,
    int nh_p, int nh_max)
{
    __shared__ float red[FIT_NA + 1][128];
    __shared__ float bias[FIT_NA];
    int b = blockIdx.x;
    if (b >= count) return;
    u32 k = fit_order[start + b];
    u32 n = fit_node[k];
    float* F = fit + (u64)k * FIT_STRIDE;
    int na = node_na[n];
    if (na > FIT_NA) return;
    u64 doff = node_data_off[n];
    u32 cs = node_children_start[n];
    u64 rp_base = (u64)rsrc_p[n] * nh_p;
    int t = threadIdx.x;

    float acc[FIT_NA];
    for (int a = 0; a < FIT_NA; a++) acc[a] = 0.f;
    float rsum = 0.f;
    if (river_mode != 0 && node_street[n] >= 2) {
        for (int i = t; i < nh_p; i += blockDim.x) {
            int sum = 0;
            for (int a = 0; a < na; a++) {
                i8 q = regrets_rv_p[doff + (u64)a * nh_p + i];
                if (q > 0) sum += (int)q * (int)q;
            }
            float r_i = load_reach(reach_p_buf, rp_base + i);
            rsum += r_i;
            float inv = sum > 0 ? (1.f / (float)sum) : 0.f;
            float uni = 1.f / (float)na;
            for (int a = 0; a < na; a++) {
                i8 q = regrets_rv_p[doff + (u64)a * nh_p + i];
                int w = q > 0 ? ((int)q * (int)q) : 0;
                float sig = sum > 0 ? ((float)w * inv) : uni;
                acc[a] += r_i * sig;
            }
        }
    } else {
        for (int i = t; i < nh_p; i += blockDim.x) {
            int sum = 0;
            for (int a = 0; a < na; a++) {
                short r = regrets_p[doff + (u64)a * nh_p + i];
                sum += r > 0 ? (int)r : 0;
            }
            float r_i = load_reach(reach_p_buf, rp_base + i);
            rsum += r_i;
            float inv = sum > 0 ? (1.f / (float)sum) : 0.f;
            float uni = 1.f / (float)na;
            for (int a = 0; a < na; a++) {
                short r = regrets_p[doff + (u64)a * nh_p + i];
                float sig = sum > 0 ? (r > 0 ? (float)r * inv : 0.f) : uni;
                acc[a] += r_i * sig;
            }
        }
    }
    for (int a = 0; a < FIT_NA; a++) red[a][t] = acc[a];
    red[FIT_NA][t] = rsum;
    __syncthreads();
    for (int step = blockDim.x >> 1; step > 0; step >>= 1) {
        if (t < step)
            for (int q = 0; q < FIT_NA + 1; q++) red[q][t] += red[q][t + step];
        __syncthreads();
    }
    if (t == 0) {
        for (int a = 0; a < na; a++) F[24 + a] += red[a][0];
        F[32] += red[FIT_NA][0];
    }
    if (t < na) bias[t] = (F[8 + t] + F[16 + t]) * F[43];
    __syncthreads();
    for (int a = 0; a < na; a++) {
        float add = bias[a];
        if (add == 0.f) continue;
        float* v = cfv + (u64)cfv_slot[children[cs + a]] * nh_max;
        for (int i = t; i < nh_p; i += blockDim.x) v[i] += add;
    }
}

extern "C" __global__ void restart_strat_u16(
    const u32* __restrict__ nodes, int count, int p,
    const int* __restrict__ node_player,
    const int* __restrict__ node_na,
    const u8* __restrict__ node_street, int river_mode,
    const u64* __restrict__ node_data_off,
    const long long* __restrict__ lock_off,
    unsigned short* strat, u8* strat_rv, float* sscale, int nh, float keep)
{
    for (int k = blockIdx.x; k < count; k += gridDim.x) {
        const u32 n = nodes[k];
        if (node_player[n] != p || (keep == 0.f && lock_off[n] >= 0)) continue;
        const u64 off = node_data_off[n];
        if (off == ~0ull) continue;
        if (keep > 0.f) {
            // Per-node scale multiplication rescales every quantized strategy sum
            // in O(1) without altering the stored average ratios.
            if (threadIdx.x == 0) sscale[n] *= keep;
            continue;
        }
        if (threadIdx.x == 0) sscale[n] = 0.f;
        if (river_mode != 0 && node_street[n] >= 2) {
            if (river_mode == 2) {
                unsigned short* srv = (unsigned short*)strat_rv;
                const long long len_rv = (long long)node_na[n] * nh;
                for (long long i = threadIdx.x; i < len_rv; i += blockDim.x) srv[off + i] = 0;
            } else {
                const long long len_rv = (long long)node_na[n] * nh;
                for (long long i = threadIdx.x; i < len_rv; i += blockDim.x) strat_rv[off + i] = 0;
            }
            continue;
        }
        const long long len = (long long)node_na[n] * nh;
        for (long long i = threadIdx.x; i < len; i += blockDim.x) strat[off + i] = 0;
    }
}

// ---------------------------------------------------------------------------
// The kernels of kernels.cu that touch reaches, with u16 ones.

extern "C" __global__ void copy_root(
    const float* __restrict__ w0, const float* __restrict__ w1,
    unsigned short* reach0, unsigned short* reach1, int nh0, int nh1)
{
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    int stride = gridDim.x * blockDim.x;
    for (int k = i; k < nh0; k += stride) reach0[k] = encode_reach_u16(w0[k]);
    for (int k = i; k < nh1; k += stride) reach1[k] = encode_reach_u16(w1[k]);
}

extern "C" __global__ void down_chance(
    const u32* __restrict__ parents, const u32* __restrict__ childs,
    const u32* __restrict__ cards, int start, int count,
    const u32* __restrict__ rsrc0, const u32* __restrict__ rsrc1,
    const u64* __restrict__ mask0, const u64* __restrict__ mask1,
    unsigned short* reach0, unsigned short* reach1, int nh0, int nh1)
{
    int e = blockIdx.x;
    if (e >= count) return;
    u32 pn = parents[start + e], cn = childs[start + e];
    u64 cm = 1ull << cards[start + e];
    if (nh0 > 0) {
        const unsigned short* pr0 = reach0 + (u64)rsrc0[pn] * nh0;
        unsigned short* dst0 = reach0 + (u64)rsrc0[cn] * nh0;
        for (int i = threadIdx.x; i < nh0; i += blockDim.x)
            dst0[i] = (mask0[i] & cm) ? 0u : pr0[i];
    }
    if (nh1 > 0) {
        const unsigned short* pr1 = reach1 + (u64)rsrc1[pn] * nh1;
        unsigned short* dst1 = reach1 + (u64)rsrc1[cn] * nh1;
        for (int j = threadIdx.x; j < nh1; j += blockDim.x)
            dst1[j] = (mask1[j] & cm) ? 0u : pr1[j];
    }
}

extern "C" __global__ void up_fold(
    const u32* __restrict__ nodes, int start, int count, int p,
    const int* __restrict__ node_player,
    const float* __restrict__ node_twin, const float* __restrict__ node_tlose,
    const u32* __restrict__ rsrc0, const u32* __restrict__ rsrc1,
    const unsigned short* __restrict__ reach0, const unsigned short* __restrict__ reach1,
    const u32* __restrict__ pc1, const u32* __restrict__ pc2,
    const u32* __restrict__ card_off, const u32* __restrict__ card_idx,
    const u32* __restrict__ same_p,
    const u32* __restrict__ cfv_slot, float* cfv,
    int nh_p, int nh_o, int nh_max)
{
    extern __shared__ float local_reach[];
    __shared__ float s[52];
    __shared__ float total_parts[256];
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    const unsigned short* global_reach = (p == 0 ? reach1 : reach0)
        + (u64)(p == 0 ? rsrc1[n] : rsrc0[n]) * nh_o;
    for (int j = threadIdx.x; j < nh_o; j += blockDim.x)
        local_reach[j] = decode_reach_u16(global_reach[j]);
    __syncthreads();
    const float* ro = local_reach;
    float T;
    if (blockDim.x == 128) {
        if (threadIdx.x < 52) {
            int card = (int)threadIdx.x;
            float sum = 0.0f;
            for (u32 k = card_off[card]; k < card_off[card + 1]; k++)
                sum += ro[card_idx[k]];
            s[card] = sum;
        } else if (threadIdx.x >= 64) {
            int tid = (int)threadIdx.x - 64;
            float partial = 0.0f;
            for (int j = tid; j < nh_o; j += 64)
                partial += ro[j];
            #pragma unroll
            for (int off = 16; off > 0; off >>= 1)
                partial += __shfl_down_sync(0xffffffffu, partial, off);
            if ((tid & 31) == 0)
                total_parts[tid >> 5] = partial;
        }
        __syncthreads();
        T = total_parts[0] + total_parts[1];
    } else {
        for (int card = threadIdx.x; card < 52; card += blockDim.x) {
            float sum = 0.0f;
            for (u32 k = card_off[card]; k < card_off[card + 1]; k++)
                sum += ro[card_idx[k]];
            s[card] = sum;
        }
        float partial = 0.0f;
        for (int j = threadIdx.x; j < nh_o; j += blockDim.x)
            partial += ro[j];
        total_parts[threadIdx.x] = partial;
        __syncthreads();
        for (int step = blockDim.x >> 1; step > 0; step >>= 1) {
            if (threadIdx.x < (u32)step)
                total_parts[threadIdx.x] += total_parts[threadIdx.x + step];
            __syncthreads();
        }
        T = total_parts[0];
    }
    float amount = node_player[n] == p ? node_tlose[n] : node_twin[n];
    float* cfv_n = cfv + (u64)cfv_slot[n] * nh_max;
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        u32 sc = same_p[i];
        float same_r = sc != SENTINEL ? ro[sc] : 0.f;
        float valid = (T - s[pc1[i]] - s[pc2[i]]) + same_r;
        cfv_n[i] = amount * valid;
    }
}

// O(m_o + m_p) showdown kernel for sqrt-companded u16 opponent reach.
extern "C" __global__ void up_show(
    const u32* __restrict__ nodes, int start, int count,
    const float* __restrict__ node_twin, const float* __restrict__ node_tlose,
    const float* __restrict__ node_ttie,
    const int* __restrict__ node_river_slot,
    const u32* __restrict__ rsrc_o,
    const unsigned short* __restrict__ reach_o_buf,
    const u32* __restrict__ p_off, const u32* __restrict__ p_cnt,
    const u32* __restrict__ p_idx,
    const u32* __restrict__ p_rank_bounds, const u32* __restrict__ p_card_bounds,
    const u32* __restrict__ o_off, const u32* __restrict__ o_cnt,
    const u32* __restrict__ o_idx,
    const u32* __restrict__ o_card_off, const u32* __restrict__ o_card_pos,
    const u32* __restrict__ same_p,
    const u32* __restrict__ pc1, const u32* __restrict__ pc2,
    const u32* __restrict__ cfv_slot, float* cfv,
    int nh_p, int nh_o, int nh_max)
{
    extern __shared__ char shraw[];
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    int slot = node_river_slot[n];
    int m_o = o_cnt[slot];
    u32 ob = o_off[slot];
    float* reach_sh = (float*)shraw;
    float* prefix = reach_sh + m_o;
    u32* card_sh = (u32*)(prefix + m_o);
    __shared__ u32 card_rel[53];
    __shared__ float card_tot[52];
    u32 card_base = o_card_off[(u64)slot * 53];
    const unsigned short* ro_g = reach_o_buf + (u64)rsrc_o[n] * nh_o;
    int m_p = p_cnt[slot];

    for (int k = threadIdx.x; k < m_o; k += blockDim.x)
        reach_sh[k] = decode_reach_u16(ro_g[o_idx[ob + k]]);
    for (int j = threadIdx.x; j < 2 * m_o; j += blockDim.x)
        card_sh[j] = o_card_pos[card_base + j];
    if (threadIdx.x < 53)
        card_rel[threadIdx.x] = o_card_off[(u64)slot * 53 + threadIdx.x] - card_base;
    float* cfv_n = cfv + (u64)cfv_slot[n] * nh_max;
    if (m_p < nh_p) {
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x)
            cfv_n[i] = 0.f;
    }
    __syncthreads();
    __shared__ float chunk_sum[257];
    {
        int chunk = (m_o + blockDim.x - 1) / blockDim.x;
        int lo_k = threadIdx.x * chunk;
        int hi_k = min(lo_k + chunk, m_o);
        float acc = 0.f;
        for (int k = lo_k; k < hi_k; k++) {
            acc += reach_sh[k];
            prefix[k] = acc;
        }
        chunk_sum[threadIdx.x + 1] = acc;
        __syncthreads();
        if (blockDim.x == 128) {
            if (threadIdx.x < 32) {
                int lane = (int)threadIdx.x;
                int base4 = lane * 4 + 1;
                float v0 = chunk_sum[base4];
                float v1 = v0 + chunk_sum[base4 + 1];
                float v2 = v1 + chunk_sum[base4 + 2];
                float v3 = v2 + chunk_sum[base4 + 3];
                float w = v3;
                #pragma unroll
                for (int off = 1; off < 32; off <<= 1) {
                    float other = __shfl_up_sync(0xffffffffu, w, off);
                    if (lane >= off) w += other;
                }
                float prev = __shfl_up_sync(0xffffffffu, w, 1);
                if (lane == 0) {
                    prev = 0.f;
                    chunk_sum[0] = 0.f;
                }
                chunk_sum[base4]     = prev + v0;
                chunk_sum[base4 + 1] = prev + v1;
                chunk_sum[base4 + 2] = prev + v2;
                chunk_sum[base4 + 3] = prev + v3;
            } else if (threadIdx.x < 84) {
                int c = (int)threadIdx.x - 32;
                u32 c0 = card_rel[c];
                u32 c1 = card_rel[c + 1];
                float cacc = 0.f;
                for (u32 t = c0; t < c1; t++) {
                    u32 pos = card_sh[t];
                    cacc += reach_sh[pos];
                    card_sh[t] = __float_as_uint(cacc);
                }
                card_tot[c] = cacc;
            }
        } else {
            if (threadIdx.x == 0) {
                chunk_sum[0] = 0.f;
                for (int t = 1; t <= (int)blockDim.x; t++) chunk_sum[t] += chunk_sum[t - 1];
            }
            for (int c = (int)threadIdx.x; c < 52; c += (int)blockDim.x) {
                u32 c0 = card_rel[c];
                u32 c1 = card_rel[c + 1];
                float cacc = 0.f;
                for (u32 t = c0; t < c1; t++) {
                    u32 pos = card_sh[t];
                    cacc += reach_sh[pos];
                    card_sh[t] = __float_as_uint(cacc);
                }
                card_tot[c] = cacc;
            }
        }
        __syncthreads();
        float base = chunk_sum[threadIdx.x];
        for (int k = lo_k; k < hi_k; k++) prefix[k] += base;
    }
    __syncthreads();
    float total = m_o > 0 ? prefix[m_o - 1] : 0.f;
    float win = node_twin[n], lose = node_tlose[n], tie = node_ttie[n];

    u32 pb = p_off[slot];
    for (int k = threadIdx.x; k < m_p; k += blockDim.x) {
        u32 i = p_idx[pb + k];
        u32 rb = p_rank_bounds[pb + k];
        u32 lb = rb & 0xffffu, ub = rb >> 16;
        float lower = lb > 0 ? prefix[lb - 1] : 0.f;
        float higher = total - (ub > 0 ? prefix[ub - 1] : 0.f);
        u32 cb = p_card_bounds[pb + k];
        u32 l1 = cb & 0xffu;
        u32 u1 = (cb >> 8) & 0xffu;
        u32 l2 = (cb >> 16) & 0xffu;
        u32 u2 = cb >> 24;
        u32 c1 = pc1[i], c2 = pc2[i];
        u32 o1 = card_rel[c1], o2 = card_rel[c2];
        float tot1 = card_tot[c1];
        float low1 = l1 > 0 ? __uint_as_float(card_sh[o1 + l1 - 1]) : 0.f;
        float high1 = tot1 - (u1 > 0 ? __uint_as_float(card_sh[o1 + u1 - 1]) : 0.f);
        float tot2 = card_tot[c2];
        float low2 = l2 > 0 ? __uint_as_float(card_sh[o2 + l2 - 1]) : 0.f;
        float high2 = tot2 - (u2 > 0 ? __uint_as_float(card_sh[o2 + u2 - 1]) : 0.f);
        float lower_c = low1 + low2;
        float higher_c = high1 + high2;
        lower -= lower_c;
        higher -= higher_c;
        if (tie != 0.f) {
            float tot_c = tot1 + tot2;
            u32 sc = same_p[i];
            float same_r = sc != SENTINEL ? decode_reach_u16(ro_g[sc]) : 0.f;
            float valid = total - tot_c + same_r;
            float tied = valid - lower - higher;
            cfv_n[i] = win * lower + lose * higher + tie * tied;
        } else {
            cfv_n[i] = win * lower + lose * higher;
        }
    }
}

extern "C" __global__ void rnr_mix(
    unsigned short* free_reach, const unsigned short* __restrict__ read, float trust, long long n)
{
    float rest = 1.f - trust;
    long long i = (long long)blockIdx.x * blockDim.x + threadIdx.x;
    long long stride = (long long)gridDim.x * blockDim.x;
    for (long long k = i; k < n; k += stride) {
        float mixed = trust * decode_reach_u16(read[k]) + rest * decode_reach_u16(free_reach[k]);
        free_reach[k] = encode_reach_u16(mixed);
    }
}
