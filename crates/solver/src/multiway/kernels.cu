// Level-synchronous three-player CFR kernels.
//
// Conventions:
//  - reachK (K = 0, 1, 2): one f32 vector of nhK entries per reach slot;
//    rsK[n] is the slot holding player K's reach at node n.
//  - cfv: counterfactual values of the current traverser p, nh_max floats
//    per slot; cs[n] is node n's slot (levels alternate between two halves,
//    so a level's values live until its parent level has read them).
//  - Arenas are f32, action-major per node: regrets[off + a * nh + i].
//  - Terminal values follow multiway/eval.rs exactly: cfv(h) is a sum of
//    C[X][Y] * M(X, Y)(h) over the cumulative sets L / Q / A of the two
//    opponents, with M computed by inclusion-exclusion over shared cards.

typedef signed char i8;
typedef unsigned char u8;
typedef short i16;
typedef unsigned short u16;
typedef unsigned int u32;
typedef unsigned long long u64;
#define SENT 0xffffffffu

__device__ __forceinline__ u16 encode_reach_u16(float r) {
    if (r <= 0.f || isnan(r)) return 0u;
    if (r >= 1.f) return 65535u;
    int q = (int)rintf(sqrtf(r) * 65535.0f);
    return (u16)(q > 65535 ? 65535 : (q < 0 ? 0 : q));
}
__device__ __forceinline__ float decode_reach_u16(u16 q) {
    float t = (float)q * (1.0f / 65535.0f);
    return t * t;
}
__device__ __forceinline__ float load_reach(const void* buf, u64 idx, int reach_u16) {
    return reach_u16 ? decode_reach_u16(((const u16*)buf)[idx]) : ((const float*)buf)[idx];
}
__device__ __forceinline__ void store_reach(void* buf, u64 idx, float v, int reach_u16) {
    if (reach_u16) ((u16*)buf)[idx] = encode_reach_u16(v);
    else ((float*)buf)[idx] = v;
}

__device__ __forceinline__ void* pickv(void* x0, void* x1, void* x2, int k) {
    return k == 0 ? x0 : (k == 1 ? x1 : x2);
}
__device__ __forceinline__ float* pick(float* x0, float* x1, float* x2, int k) {
    return k == 0 ? x0 : (k == 1 ? x1 : x2);
}
__device__ __forceinline__ const float* pickc(const float* x0, const float* x1, const float* x2, int k) {
    return k == 0 ? x0 : (k == 1 ? x1 : x2);
}
__device__ __forceinline__ const u32* picku(const u32* x0, const u32* x1, const u32* x2, int k) {
    return k == 0 ? x0 : (k == 1 ? x1 : x2);
}

// Root reach = range weights.
extern "C" __global__ void mw_copy_root(
    const float* __restrict__ w0, const float* __restrict__ w1, const float* __restrict__ w2,
    void* r0, void* r1, void* r2, int reach_u16, int nh0, int nh1, int nh2)
{
    for (int i = blockIdx.x * blockDim.x + threadIdx.x; i < nh0 + nh1 + nh2; i += gridDim.x * blockDim.x) {
        if (i < nh0) store_reach(r0, (u64)i, w0[i], reach_u16);
        else if (i < nh0 + nh1) store_reach(r1, (u64)(i - nh0), w1[i - nh0], reach_u16);
        else store_reach(r2, (u64)(i - nh0 - nh1), w2[i - nh0 - nh1], reach_u16);
    }
}

// Strategy of hand i at an action node. mode 0: current (regret matching,
// PCFR+ adds the prediction); mode 1: average (normalized strategy sums).
__device__ __forceinline__ float sigma_sum(
    const float* reg, const float* prd, const float* str, int mode, u64 off, int na, int nh, int i)
{
    float s = 0.f;
    for (int a = 0; a < na; a++) {
        u64 k = off + (u64)a * nh + i;
        float v = mode == 0 ? (prd ? fmaxf(fmaxf(reg[k], 0.f) + prd[k], 0.f) : fmaxf(reg[k], 0.f)) : str[k];
        s += v;
    }
    return s;
}
__device__ __forceinline__ float sigma_at(
    const float* reg, const float* prd, const float* str, int mode, u64 off, int na, int nh, int i, int a, float sum)
{
    if (!(sum > (mode == 0 ? 1e-12f : 0.f))) return 1.f / na;
    u64 k = off + (u64)a * nh + i;
    float v = mode == 0 ? (prd ? fmaxf(fmaxf(reg[k], 0.f) + prd[k], 0.f) : fmaxf(reg[k], 0.f)) : str[k];
    return v / sum;
}

// Down sweep, action nodes: child reach of the actor = reach x sigma.
// only >= 0 restricts the sweep to that player's nodes (its reach is the
// only one that changed since the last sweep).
extern "C" __global__ void mw_down_action(
    const u32* __restrict__ nodes, int start, int count, int mode, int only,
    const int* __restrict__ node_player, const int* __restrict__ node_na,
    const u64* __restrict__ node_off, const u32* __restrict__ node_cs,
    const u32* __restrict__ children,
    const u32* __restrict__ rs0, const u32* __restrict__ rs1, const u32* __restrict__ rs2,
    const float* reg0, const float* reg1, const float* reg2,
    const float* prd0, const float* prd1, const float* prd2,
    const float* str0, const float* str1, const float* str2,
    const float* __restrict__ lock_sigma, const long long* __restrict__ lock_off,
    void* reach0, void* reach1, void* reach2, int reach_u16,
    int nh0, int nh1, int nh2)
{
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    int k = node_player[n];
    if (only >= 0 && k != only) return;
    int na = node_na[n];
    int nh = k == 0 ? nh0 : (k == 1 ? nh1 : nh2);
    const u32* rs = picku(rs0, rs1, rs2, k);
    void* reach = pickv(reach0, reach1, reach2, k);
    const float* reg = pickc(reg0, reg1, reg2, k);
    const float* prd = pickc(prd0, prd1, prd2, k);
    const float* str = pickc(str0, str1, str2, k);
    u64 off = node_off[n];
    long long lo = lock_off[n];
    u64 src_base = (u64)rs[n] * nh;
    for (int i = threadIdx.x; i < nh; i += blockDim.x) {
        float r = load_reach(reach, src_base + i, reach_u16);
        float sum = lo >= 0 ? 0.f : sigma_sum(reg, prd, str, mode, off, na, nh, i);
        for (int a = 0; a < na; a++) {
            float sg = lo >= 0 ? lock_sigma[lo + (long long)a * nh + i]
                               : sigma_at(reg, prd, str, mode, off, na, nh, i, a, sum);
            u32 c = children[node_cs[n] + a];
            store_reach(reach, (u64)rs[c] * nh + i, r * sg, reach_u16);
        }
    }
}

// Down sweep, chance edges: child reach = parent reach without hands that
// hold the dealt card, for all three players (or only player `only`).
extern "C" __global__ void mw_down_chance(
    const u32* __restrict__ par, const u32* __restrict__ chi, const u32* __restrict__ card,
    int start, int count, int only,
    const u32* __restrict__ rs0, const u32* __restrict__ rs1, const u32* __restrict__ rs2,
    const u64* __restrict__ m0, const u64* __restrict__ m1, const u64* __restrict__ m2,
    void* reach0, void* reach1, void* reach2, int reach_u16, int nh0, int nh1, int nh2)
{
    int b = blockIdx.x;
    if (b >= count) return;
    u32 p = par[start + b], c = chi[start + b];
    u64 cm = 1ull << card[start + b];
    int lo = only < 0 ? 0 : (only == 0 ? 0 : (only == 1 ? nh0 : nh0 + nh1));
    int hi = only < 0 ? nh0 + nh1 + nh2 : (only == 0 ? nh0 : (only == 1 ? nh0 + nh1 : nh0 + nh1 + nh2));
    if (reach_u16) {
        u16* r0 = (u16*)reach0;
        u16* r1 = (u16*)reach1;
        u16* r2 = (u16*)reach2;
        for (int t = lo + threadIdx.x; t < hi; t += blockDim.x) {
            if (t < nh0) {
                r0[(u64)rs0[c] * nh0 + t] = (m0[t] & cm) ? (u16)0u : r0[(u64)rs0[p] * nh0 + t];
            } else if (t < nh0 + nh1) {
                int i = t - nh0;
                r1[(u64)rs1[c] * nh1 + i] = (m1[i] & cm) ? (u16)0u : r1[(u64)rs1[p] * nh1 + i];
            } else {
                int i = t - nh0 - nh1;
                r2[(u64)rs2[c] * nh2 + i] = (m2[i] & cm) ? (u16)0u : r2[(u64)rs2[p] * nh2 + i];
            }
        }
    } else {
        float* r0 = (float*)reach0;
        float* r1 = (float*)reach1;
        float* r2 = (float*)reach2;
        for (int t = lo + threadIdx.x; t < hi; t += blockDim.x) {
            if (t < nh0) {
                r0[(u64)rs0[c] * nh0 + t] = (m0[t] & cm) ? 0.f : r0[(u64)rs0[p] * nh0 + t];
            } else if (t < nh0 + nh1) {
                int i = t - nh0;
                r1[(u64)rs1[c] * nh1 + i] = (m1[i] & cm) ? 0.f : r1[(u64)rs1[p] * nh1 + i];
            } else {
                int i = t - nh0 - nh1;
                r2[(u64)rs2[c] * nh2 + i] = (m2[i] & cm) ? 0.f : r2[(u64)rs2[p] * nh2 + i];
            }
        }
    }
}

// Block-wide inclusive scan of a[0..n) in shared memory. blockDim must be
// a multiple of 32 (at most 1024); chunk_sum holds at least 32 floats.
__device__ void block_scan(float* a, int n, float* chunk_sum) {
    int chunk = (n + blockDim.x - 1) / blockDim.x;
    int lo = threadIdx.x * chunk;
    int hi = min(lo + chunk, n);
    float acc = 0.f;
    for (int k = lo; k < hi; k++) { acc += a[k]; a[k] = acc; }
    int lane = threadIdx.x & 31, warp = threadIdx.x >> 5;
    float x = acc;
    for (int o = 1; o < 32; o <<= 1) {
        float y = __shfl_up_sync(0xffffffffu, x, o);
        if (lane >= o) x += y;
    }
    if (lane == 31) chunk_sum[warp] = x;
    __syncthreads();
    if (warp == 0) {
        int nw = blockDim.x >> 5;
        float w = lane < nw ? chunk_sum[lane] : 0.f;
        for (int o = 1; o < 32; o <<= 1) {
            float y = __shfl_up_sync(0xffffffffu, w, o);
            if (lane >= o) w += y;
        }
        if (lane < nw) chunk_sum[lane] = w;
    }
    __syncthreads();
    float base = x - acc + (warp > 0 ? chunk_sum[warp - 1] : 0.f);
    for (int k = lo; k < hi; k++) a[k] += base;
    __syncthreads();
}

__device__ float block_sum(float v, float* scratch) {
    scratch[threadIdx.x] = v;
    __syncthreads();
    for (int s = blockDim.x >> 1; s > 0; s >>= 1) {
        if (threadIdx.x < (u32)s) scratch[threadIdx.x] += scratch[threadIdx.x + s];
        __syncthreads();
    }
    float r = scratch[0];
    __syncthreads();
    return r;
}

// Strength-independent terminals: cfv(h) = C_AA * M(A, A)(h).
// Shared: Pq[2704], Pr[2704], Sq[52], Sr[52].
extern "C" __global__ void mw_up_fold(
    const u32* __restrict__ nodes, int start, int count, int p, int q, int r,
    const int* __restrict__ node_class, const float* __restrict__ coef,
    const u32* __restrict__ rsq, const u32* __restrict__ rsr,
    const void* __restrict__ reach_q_buf, const void* __restrict__ reach_r_buf,
    const u32* __restrict__ c1p, const u32* __restrict__ c2p,
    const u32* __restrict__ c1q, const u32* __restrict__ c2q,
    const u32* __restrict__ c1r, const u32* __restrict__ c2r,
    const u32* __restrict__ same_qr,
    const u32* __restrict__ cs, float* cfv, int nh_p, int nh_q, int nh_r, int nh_max, int reach_u16)
{
    extern __shared__ float sh[];
    float* Pq = sh;
    float* Pr = sh + 2704;
    __shared__ float Sq[52], Sr[52];
    __shared__ float red[256];
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    float amount = coef[((u64)node_class[n] * 3 + p) * 9 + 8];
    u64 rq_base = (u64)rsq[n] * nh_q;
    u64 rr_base = (u64)rsr[n] * nh_r;
    float* out = cfv + (u64)cs[n] * nh_max;
    for (int k = threadIdx.x; k < 2 * 2704; k += blockDim.x) sh[k] = 0.f;
    if (threadIdx.x < 52) { Sq[threadIdx.x] = 0.f; Sr[threadIdx.x] = 0.f; }
    __syncthreads();
    float tq = 0.f, tr = 0.f, kk = 0.f;
    for (int j = threadIdx.x; j < nh_q; j += blockDim.x) {
        float w = load_reach(reach_q_buf, rq_base + j, reach_u16);
        if (w != 0.f) {
            u32 a = c1q[j], c = c2q[j];
            Pq[a * 52 + c] = w; Pq[c * 52 + a] = w;
            atomicAdd(&Sq[a], w); atomicAdd(&Sq[c], w);
            tq += w;
            u32 s = same_qr[j];
            if (s != SENT) kk += w * load_reach(reach_r_buf, rr_base + s, reach_u16);
        }
    }
    for (int j = threadIdx.x; j < nh_r; j += blockDim.x) {
        float w = load_reach(reach_r_buf, rr_base + j, reach_u16);
        if (w != 0.f) {
            u32 a = c1r[j], c = c2r[j];
            Pr[a * 52 + c] = w; Pr[c * 52 + a] = w;
            atomicAdd(&Sr[a], w); atomicAdd(&Sr[c], w);
            tr += w;
        }
    }
    tq = block_sum(tq, red);
    tr = block_sum(tr, red);
    kk = block_sum(kk, red);
    if (tq == 0.f || tr == 0.f || amount == 0.f) {
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) out[i] = 0.f;
        return;
    }
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        u32 a = c1p[i], bb = c2p[i];
        const float* qa = Pq + a * 52; const float* qb = Pq + bb * 52;
        const float* ra = Pr + a * 52; const float* rb = Pr + bb * 52;
        float txq = tq - Sq[a] - Sq[bb] + qa[bb];
        float txr = tr - Sr[a] - Sr[bb] + ra[bb];
        float dot = 0.f, z = 0.f;
        for (int c = 0; c < 52; c++) {
            z += qa[c] * ra[c] + qb[c] * rb[c];
            if (c != (int)a && c != (int)bb)
                dot += (Sq[c] - qa[c] - qb[c]) * (Sr[c] - ra[c] - rb[c]);
        }
        out[i] = amount * (txq * txr - dot + kk - z + qa[bb] * ra[bb]);
    }
}

__device__ __forceinline__ int lower_bound_u32(const u32* a, int n, u32 v) {
    int lo = 0, hi = n;
    while (lo < hi) { int m = (lo + hi) >> 1; if (a[m] < v) lo = m + 1; else hi = m; }
    return lo;
}
__device__ __forceinline__ int upper_bound_u32(const u32* a, int n, u32 v) {
    int lo = 0, hi = n;
    while (lo < hi) { int m = (lo + hi) >> 1; if (a[m] <= v) lo = m + 1; else hi = m; }
    return lo;
}
// Number of entries in sorted positions pos[0..n) that are < lim.
__device__ __forceinline__ int count_below(const u32* pos, int n, u32 lim) {
    int lo = 0, hi = n;
    while (lo < hi) { int m = (lo + hi) >> 1; if (pos[m] < lim) lo = m + 1; else hi = m; }
    return lo;
}

// River showdowns. One block per terminal.
// River slot data per player K: srt_offK[slot] .. srt_offK[slot+1] index
// sorted (strength srt_strK, hand srt_idxK) entries; card lists
// cpos_offK[slot*53 + c] .. [+1] hold positions (relative to the slot's
// sorted list) of hands containing card c, ascending.
// Shared: Pq[2704], Pr[2704], rank[2704], preq[mq], kpre[mq], cpreq[2mq],
// prer[mr], cprer[2mr], posq[2mq], posr[2mr]. Launched with up to 256
// threads (occupancy hides the card-list searches' latency; 256 measured
// fastest on lean-flop ranges).
// lean != 0: for cards whose shared memory cannot hold all of that (64 KB a
// block against up to 80 KB on wide ranges). rank, posq and posr are only
// copies of device arrays, so they are read where they lie and shared holds
// Pq, Pr, preq, kpre, cpreq, prer, cprer. The arithmetic is the same.
extern "C" __global__ void __launch_bounds__(256) mw_up_show(
    const u32* __restrict__ nodes, int start, int count, int p, int q, int r,
    const int* __restrict__ node_class, const float* __restrict__ coef,
    const int* __restrict__ node_river,
    const u32* __restrict__ rsq, const u32* __restrict__ rsr,
    const void* __restrict__ reach_q_buf, const void* __restrict__ reach_r_buf,
    const u32* __restrict__ srt_offp, const u32* __restrict__ srt_strp, const u32* __restrict__ srt_idxp,
    const u32* __restrict__ srt_offq, const u32* __restrict__ srt_strq, const u32* __restrict__ srt_idxq,
    const u32* __restrict__ srt_offr, const u32* __restrict__ srt_strr, const u32* __restrict__ srt_idxr,
    const u32* __restrict__ cpos_offq, const u32* __restrict__ cposq,
    const u32* __restrict__ cpos_offr, const u32* __restrict__ cposr,
    const u32* __restrict__ rank_pair,
    const u32* __restrict__ c1p, const u32* __restrict__ c2p,
    const u32* __restrict__ c1q, const u32* __restrict__ c2q,
    const u32* __restrict__ c1r, const u32* __restrict__ c2r,
    const u32* __restrict__ same_qr,
    const u32* __restrict__ cs, float* cfv, int nh_p, int nh_q, int nh_r, int nh_max, int lean, int reach_u16)
{
    extern __shared__ float sh[];
    __shared__ float chunk_sum[257];
    __shared__ float coefs[9];
    __shared__ u32 cqo[53], cro[53];
    __shared__ int need[6];
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    int slot = node_river[n];
    u64 rq_base = (u64)rsq[n] * nh_q;
    u64 rr_base = (u64)rsr[n] * nh_r;
    float* out = cfv + (u64)cs[n] * nh_max;
    u32 oq = srt_offq[slot], orr = srt_offr[slot], op = srt_offp[slot];
    int mq = srt_offq[slot + 1] - oq, mr = srt_offr[slot + 1] - orr, mp = srt_offp[slot + 1] - op;
    const u32* strq = srt_strq + oq; const u32* idxq = srt_idxq + oq;
    const u32* strr = srt_strr + orr; const u32* idxr = srt_idxr + orr;
    const u32* cq_off = cpos_offq + (u64)slot * 53; const u32* cr_off = cpos_offr + (u64)slot * 53;
    u32 cq_base = cq_off[0], cr_base = cr_off[0];
    const u32* rk = rank_pair + (u64)slot * 2704;

    float* Pq = sh;
    float* Pr = Pq + 2704;
    u32* rks_sh = (u32*)(Pr + 2704);
    float* preq = lean ? Pr + 2704 : (float*)(rks_sh + 2704);
    float* kpre = preq + mq;
    float* cpreq = kpre + mq;
    float* prer = cpreq + 2 * mq;
    float* cprer = prer + mr;
    u32* posq_sh = (u32*)(cprer + 2 * mr);
    u32* posr_sh = posq_sh + 2 * mq;
    const u32* rks = lean ? rk : rks_sh;
    const u32* posq = lean ? cposq + cq_base : posq_sh;
    const u32* posr = lean ? cposr + cr_base : posr_sh;

    if (threadIdx.x < 9) coefs[threadIdx.x] = coef[((u64)node_class[n] * 3 + p) * 9 + threadIdx.x];
    for (int k = threadIdx.x; k < 2 * 2704; k += blockDim.x) sh[k] = 0.f;
    for (int k = threadIdx.x; k < 53; k += blockDim.x) { cqo[k] = cq_off[k] - cq_base; cro[k] = cr_off[k] - cr_base; }
    if (!lean) {
        for (int k = threadIdx.x; k < 2704; k += blockDim.x) rks_sh[k] = rk[k];
        for (int k = threadIdx.x; k < 2 * mq; k += blockDim.x) posq_sh[k] = cposq[cq_base + k];
        for (int k = threadIdx.x; k < 2 * mr; k += blockDim.x) posr_sh[k] = cposr[cr_base + k];
    }
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) out[i] = 0.f;
    __syncthreads();
    if (threadIdx.x < 3) {
        int x = threadIdx.x;
        need[x] = (coefs[x * 3] != 0.f) || (coefs[x * 3 + 1] != 0.f) || (coefs[x * 3 + 2] != 0.f);
        need[3 + x] = (coefs[x] != 0.f) || (coefs[3 + x] != 0.f) || (coefs[6 + x] != 0.f);
    }
    for (int k = threadIdx.x; k < mq; k += blockDim.x) {
        u32 j = idxq[k];
        float w = load_reach(reach_q_buf, rq_base + j, reach_u16);
        preq[k] = w;
        u32 s = same_qr[j];
        kpre[k] = (s != SENT) ? w * load_reach(reach_r_buf, rr_base + s, reach_u16) : 0.f;
        if (w != 0.f) { u32 a = c1q[j], c = c2q[j]; Pq[a * 52 + c] = w; Pq[c * 52 + a] = w; }
    }
    for (int k = threadIdx.x; k < mr; k += blockDim.x) {
        u32 j = idxr[k];
        float w = load_reach(reach_r_buf, rr_base + j, reach_u16);
        prer[k] = w;
        if (w != 0.f) { u32 a = c1r[j], c = c2r[j]; Pr[a * 52 + c] = w; Pr[c * 52 + a] = w; }
    }
    __syncthreads();
    // Per-card running sums in card-list order (deterministic, no atomics).
    for (int t = threadIdx.x; t < 104; t += blockDim.x) {
        int c = t % 52;
        bool isq = t < 52;
        const u32* off = isq ? cqo : cro;
        const u32* pos = isq ? posq : posr;
        const float* raw = isq ? preq : prer;
        float* dst = isq ? cpreq : cprer;
        float acc = 0.f;
        for (u32 e = off[c]; e < off[c + 1]; e++) {
            acc += raw[pos[e]];
            dst[e] = acc;
        }
    }
    __syncthreads();
    block_scan(preq, mq, chunk_sum);
    block_scan(kpre, mq, chunk_sum);
    block_scan(prer, mr, chunk_sum);
    float tq_all = mq > 0 ? preq[mq - 1] : 0.f;
    float tr_all = mr > 0 ? prer[mr - 1] : 0.f;
    if (tq_all == 0.f || tr_all == 0.f) return;
    float k_all = kpre[mq - 1];
    bool nq0 = need[0], nq1 = need[1], nr0 = need[3], nr1 = need[4];

    for (int k = threadIdx.x; k < mp; k += blockDim.x) {
        u32 i = srt_idxp[op + k];
        u32 s = srt_strp[op + k];
        u32 a = c1p[i], bb = c2p[i];
        int lbq = lower_bound_u32(strq, mq, s), ubq = upper_bound_u32(strq, mq, s);
        int lbr = lower_bound_u32(strr, mr, s), ubr = upper_bound_u32(strr, mr, s);
        float T[2][3], K[3];
        T[0][0] = lbq > 0 ? preq[lbq - 1] : 0.f; T[0][1] = ubq > 0 ? preq[ubq - 1] : 0.f; T[0][2] = tq_all;
        T[1][0] = lbr > 0 ? prer[lbr - 1] : 0.f; T[1][1] = ubr > 0 ? prer[ubr - 1] : 0.f; T[1][2] = tr_all;
        K[0] = lbq > 0 ? kpre[lbq - 1] : 0.f; K[1] = ubq > 0 ? kpre[ubq - 1] : 0.f; K[2] = k_all;
        // Card sums of the opponents' sets at cards a and b (for T') are
        // gathered inside the loop below as Sx[a], Sx[b].
        float Sa[2][3], Sb[2][3];
        float dot[9], z[9];
        for (int t = 0; t < 9; t++) { dot[t] = 0.f; z[t] = 0.f; }
        const float* qa = Pq + a * 52; const float* qb = Pq + bb * 52;
        const float* ra = Pr + a * 52; const float* rb = Pr + bb * 52;
        const u32* ka = rks + a * 52; const u32* kb = rks + bb * 52;
        for (int c = 0; c < 52; c++) {
            // Opponent card sums for each kind at card c.
            float sq[3], sr[3];
            {
                u32 o0 = cqo[c], o1 = cqo[c + 1];
                int len = o1 - o0;
                const u32* ps = posq + o0;
                sq[2] = len > 0 ? cpreq[o1 - 1] : 0.f;
                if (nq0) { int m = count_below(ps, len, (u32)lbq); sq[0] = m > 0 ? cpreq[o0 + m - 1] : 0.f; } else sq[0] = 0.f;
                if (nq1) { int m = count_below(ps, len, (u32)ubq); sq[1] = m > 0 ? cpreq[o0 + m - 1] : 0.f; } else sq[1] = 0.f;
            }
            {
                u32 o0 = cro[c], o1 = cro[c + 1];
                int len = o1 - o0;
                const u32* ps = posr + o0;
                sr[2] = len > 0 ? cprer[o1 - 1] : 0.f;
                if (nr0) { int m = count_below(ps, len, (u32)lbr); sr[0] = m > 0 ? cprer[o0 + m - 1] : 0.f; } else sr[0] = 0.f;
                if (nr1) { int m = count_below(ps, len, (u32)ubr); sr[1] = m > 0 ? cprer[o0 + m - 1] : 0.f; } else sr[1] = 0.f;
            }
            if (c == (int)a) { for (int x = 0; x < 3; x++) { Sa[0][x] = sq[x]; Sa[1][x] = sr[x]; } }
            if (c == (int)bb) { for (int x = 0; x < 3; x++) { Sb[0][x] = sq[x]; Sb[1][x] = sr[x]; } }
            float wqa = qa[c], wqb = qb[c], wra = ra[c], wrb = rb[c];
            u32 kca = ka[c], kcb = kb[c];
            float xa[3], xb[3], ya[3], yb[3];
            xa[0] = kca < s ? wqa : 0.f; xa[1] = kca <= s ? wqa : 0.f; xa[2] = wqa;
            xb[0] = kcb < s ? wqb : 0.f; xb[1] = kcb <= s ? wqb : 0.f; xb[2] = wqb;
            ya[0] = kca < s ? wra : 0.f; ya[1] = kca <= s ? wra : 0.f; ya[2] = wra;
            yb[0] = kcb < s ? wrb : 0.f; yb[1] = kcb <= s ? wrb : 0.f; yb[2] = wrb;
            bool inh = (c == (int)a) || (c == (int)bb);
            #pragma unroll
            for (int x = 0; x < 3; x++) {
                #pragma unroll
                for (int y = 0; y < 3; y++) {
                    if (coefs[x * 3 + y] == 0.f) continue;
                    z[x * 3 + y] += xa[x] * ya[y] + xb[x] * yb[y];
                    if (!inh) dot[x * 3 + y] += (sq[x] - xa[x] - xb[x]) * (sr[y] - ya[y] - yb[y]);
                }
            }
        }
        float v = 0.f;
        #pragma unroll
        for (int x = 0; x < 3; x++) {
            #pragma unroll
            for (int y = 0; y < 3; y++) {
                float cxy = coefs[x * 3 + y];
                if (cxy == 0.f) continue;
                // P_X[a][b] / P_Y[a][b]: the combo ab itself, filtered by kind.
                u32 kab = ka[bb];
                float pq_ab = qa[bb], pr_ab = ra[bb];
                float pxab = x == 0 ? (kab < s ? pq_ab : 0.f) : (x == 1 ? (kab <= s ? pq_ab : 0.f) : pq_ab);
                float pyab = y == 0 ? (kab < s ? pr_ab : 0.f) : (y == 1 ? (kab <= s ? pr_ab : 0.f) : pr_ab);
                float tx = T[0][x] - Sa[0][x] - Sb[0][x] + pxab;
                float ty = T[1][y] - Sa[1][y] - Sb[1][y] + pyab;
                v += cxy * (tx * ty - dot[x * 3 + y] + K[x < y ? x : y] - z[x * 3 + y] + pxab * pyab);
            }
        }
        out[i] = v;
    }
}

// Up sweep, chance nodes: average over dealt cards of the child values,
// skipping hands that hold the card.
extern "C" __global__ void mw_up_chance(
    const u32* __restrict__ nodes, int start, int count,
    const u32* __restrict__ node_cs, const u32* __restrict__ children,
    const float* __restrict__ node_cdiv, const u64* __restrict__ mp_,
    const u32* __restrict__ cs, float* cfv, int nh_p, int nh_max)
{
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    const u32* ch = children + node_cs[n];
    float inv = node_cdiv[n];
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        u64 hm = mp_[i];
        float v = 0.f;
        for (int c = 0; c < 52; c++) {
            u32 cn = ch[c];
            if (cn == SENT || (hm >> c) & 1ull) continue;
            v += cfv[(u64)cs[cn] * nh_max + i];
        }
        cfv[(u64)cs[n] * nh_max + i] = v * inv;
    }
}

// The same under suit isomorphism: ch[c] is the branch of the card's twin
// where its own is not swept, and cp[c] the suit permutation taking the card
// onto that twin (0 = its own branch). Hand i's value below card c is that of
// the permuted hand below the twin; hp holds player p's hands under every
// permutation, nh_p entries each.
extern "C" __global__ void mw_up_chance_iso(
    const u32* __restrict__ nodes, int start, int count,
    const u32* __restrict__ node_cs, const u32* __restrict__ children,
    const unsigned char* __restrict__ child_perm, const u32* __restrict__ hp,
    const float* __restrict__ node_cdiv, const u64* __restrict__ mp_,
    const u32* __restrict__ cs, float* cfv, int nh_p, int nh_max)
{
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    const u32* ch = children + node_cs[n];
    const unsigned char* cp = child_perm + node_cs[n];
    float inv = node_cdiv[n];
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        u64 hm = mp_[i];
        float v = 0.f;
        for (int c = 0; c < 52; c++) {
            u32 cn = ch[c];
            if (cn == SENT || (hm >> c) & 1ull) continue;
            u32 k = cp[c];
            u32 j = k == 0 ? (u32)i : hp[(u64)k * nh_p + i];
            v += cfv[(u64)cs[cn] * nh_max + j];
        }
        cfv[(u64)cs[n] * nh_max + i] = v * inv;
    }
}

// Up sweep, action nodes. mode 0: CFR (traverser combines children with the
// current sigma and updates regrets / strategy sums); mode 1: best response
// (max over children); mode 2: average strategy. Opponent nodes sum.
extern "C" __global__ void mw_up_action(
    const u32* __restrict__ nodes, int start, int count, int p, int mode,
    const int* __restrict__ node_player, const int* __restrict__ node_na,
    const u64* __restrict__ node_off, const u32* __restrict__ node_cs,
    const u32* __restrict__ children,
    float* reg, float* prd, float* str,
    const float* __restrict__ lock_sigma, const long long* __restrict__ lock_off,
    const u32* __restrict__ rsp, const void* __restrict__ reach_p,
    const float* __restrict__ disc,
    const u32* __restrict__ cs, float* cfv, int nh_p, int nh_max, int reach_u16)
{
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    int na = node_na[n];
    const u32* ch = children + node_cs[n];
    if (node_player[n] != p) {
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float v = 0.f;
            for (int a = 0; a < na; a++) v += cfv[(u64)cs[ch[a]] * nh_max + i];
            cfv[(u64)cs[n] * nh_max + i] = v;
        }
        return;
    }
    u64 off = node_off[n];
    long long lo = lock_off[n];
    float dpos = disc[0], dneg = disc[1], dstr = disc[2];
    u64 rp_base = (u64)rsp[n] * nh_p;
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        float v;
        if (mode == 1 && lo < 0) {
            v = -3.0e38f;
            for (int a = 0; a < na; a++) v = fmaxf(v, cfv[(u64)cs[ch[a]] * nh_max + i]);
        } else {
            int smode = mode == 2 ? 1 : 0;
            float sum = lo >= 0 ? 0.f : sigma_sum(reg, prd, str, smode, off, na, nh_p, i);
            v = 0.f;
            for (int a = 0; a < na; a++) {
                float sg = lo >= 0 ? lock_sigma[lo + (long long)a * nh_p + i]
                                   : sigma_at(reg, prd, str, smode, off, na, nh_p, i, a, sum);
                v += sg * cfv[(u64)cs[ch[a]] * nh_max + i];
            }
            if (mode == 0 && lo < 0) {
                float rr = load_reach(reach_p, rp_base + i, reach_u16);
                for (int a = 0; a < na; a++) {
                    u64 k = off + (u64)a * nh_p + i;
                    float sg = sigma_at(reg, prd, str, 0, off, na, nh_p, i, a, sum);
                    float d = cfv[(u64)cs[ch[a]] * nh_max + i] - v;
                    float rg = reg[k];
                    reg[k] = rg * (rg > 0.f ? dpos : dneg) + d;
                    str[k] = str[k] * dstr + rr * sg;
                    if (prd) prd[k] = d;
                }
            }
        }
        cfv[(u64)cs[n] * nh_max + i] = v;
    }
}

// ---------------------------------------------------------------------------
// Compressed arenas: i16 regrets / predictions and u16 strategy sums with a
// per-node scale (the block max), plus sqrt-companded i8/u8 and i8/u16 river
// modes. Quantized with counter-based unbiased stochastic rounding.

__device__ __forceinline__ float rounding_uniform(u64 seed) {
    u64 bits = seed + 0x9E3779B97F4A7C15ull;
    bits = (bits ^ (bits >> 30)) * 0xBF58476D1CE4E5B9ull;
    bits = (bits ^ (bits >> 27)) * 0x94D049BB133111EBull;
    bits ^= bits >> 31;
    return (float)(bits >> 40) * (1.0f / 16777216.0f);
}

__device__ __forceinline__ float round_unbiased(float v, float u) {
    float f = floorf(v);
    return f + (u < v - f ? 1.f : 0.f);
}

__device__ __forceinline__ float decode_i8_sqrt(i8 q, float max_v) {
    float t = (float)q * (1.0f / 127.0f);
    return t * fabsf(t) * max_v;
}

__device__ __forceinline__ i8 quant_i8_sqrt_unbiased(float v, float max_v, float u) {
    if (v == 0.f || isnan(v) || !(max_v > 0.f)) return 0;
    float av = fabsf(v);
    if (av >= max_v) return v > 0.f ? 127 : -127;
    float ratio = av / max_v;
    int k = (int)floorf(sqrtf(ratio) * 127.0f);
    if (k >= 127) return v > 0.f ? 127 : -127;
    float lo = (float)(k * k) * (1.0f / 16129.0f);
    float hi = (float)((k + 1) * (k + 1)) * (1.0f / 16129.0f);
    float frac = (ratio - lo) / (hi - lo);
    int q = k + (u < frac ? 1 : 0);
    if (q > 127) q = 127;
    return (i8)(v > 0.f ? q : -q);
}

__device__ __forceinline__ i8 quant_i8_sqrt_nearest(float v, float max_v) {
    if (v == 0.f || isnan(v) || !(max_v > 0.f)) return 0;
    float av = fabsf(v);
    if (av >= max_v) return v > 0.f ? 127 : -127;
    int q = (int)rintf(sqrtf(av / max_v) * 127.0f);
    if (q > 127) q = 127;
    return (i8)(v > 0.f ? q : -q);
}

__device__ __forceinline__ float decode_u8_sqrt(u8 q, float max_v) {
    float t = (float)q * (1.0f / 255.0f);
    return t * t * max_v;
}

__device__ __forceinline__ u8 quant_u8_sqrt_unbiased(float v, float max_v, float u) {
    if (v <= 0.f || isnan(v) || !(max_v > 0.f)) return 0u;
    if (v >= max_v) return 255u;
    float ratio = v / max_v;
    int k = (int)floorf(sqrtf(ratio) * 255.0f);
    if (k >= 255) return 255u;
    float lo = (float)(k * k) * (1.0f / 65025.0f);
    float hi = (float)((k + 1) * (k + 1)) * (1.0f / 65025.0f);
    float frac = (ratio - lo) / (hi - lo);
    int q = k + (u < frac ? 1 : 0);
    if (q > 255) q = 255;
    return (u8)q;
}

__device__ __forceinline__ u16 quant_u16_elem(float v, float max_v, float k, float uniform) {
    if (v <= 0.f || isnan(v)) return 0u;
    if (v >= max_v) return 65535u;
    int q = (int)round_unbiased(v * k, uniform);
    return (u16)(q > 65535 ? 65535 : (q < 0 ? 0 : q));
}

// Unnormalized current-strategy weight (mode 0) or strategy sum (mode 1).
__device__ __forceinline__ float qweight(
    const i16* rq, const i16* pq, const u16* sq, float kr, float kp, int mode, u64 k)
{
    if (mode == 1) return (float)sq[k];
    if (pq) return fmaxf(fmaxf((float)rq[k], 0.f) * kr + (float)pq[k] * kp, 0.f);
    return fmaxf((float)rq[k], 0.f);
}

__device__ __forceinline__ float qweight_rv(
    const i8* rqr, const i8* pqr, const u8* sqr, float rmax, float pmax,
    int mode, int river_mode, u64 off, int nh, int a, int i)
{
    u64 k = off + (u64)a * nh + i;
    if (mode == 1) {
        if (river_mode == 2) return (float)((const u16*)sqr)[k];
        u32 s = (u32)sqr[k];
        return (float)(s * s);
    }
    if (pqr) return fmaxf(fmaxf(decode_i8_sqrt(rqr[k], rmax), 0.f) + decode_i8_sqrt(pqr[k], pmax), 0.f);
    i8 q = rqr[k];
    return q > 0 ? (float)((int)q * (int)q) : 0.f;
}

extern "C" __global__ void mw_down_action_q(
    const u32* __restrict__ nodes, int start, int count, int mode, int only,
    const int* __restrict__ node_player, const int* __restrict__ node_na,
    const u64* __restrict__ node_off, const u32* __restrict__ node_cs,
    const u8* __restrict__ node_street, int river_mode,
    const u32* __restrict__ children,
    const u32* __restrict__ rs0, const u32* __restrict__ rs1, const u32* __restrict__ rs2,
    const i16* rq0, const i16* rq1, const i16* rq2,
    const i16* pq0, const i16* pq1, const i16* pq2,
    const u16* sq0, const u16* sq1, const u16* sq2,
    const i8* rqr0, const i8* rqr1, const i8* rqr2,
    const i8* pqr0, const i8* pqr1, const i8* pqr2,
    const u8* sqr0, const u8* sqr1, const u8* sqr2,
    const float* rsc0, const float* rsc1, const float* rsc2,
    const float* psc0, const float* psc1, const float* psc2,
    void* reach0, void* reach1, void* reach2, int reach_u16,
    int nh0, int nh1, int nh2)
{
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    int k = node_player[n];
    if (only >= 0 && k != only) return;
    int na = node_na[n];
    int nh = k == 0 ? nh0 : (k == 1 ? nh1 : nh2);
    const u32* rs = picku(rs0, rs1, rs2, k);
    void* reach = pickv(reach0, reach1, reach2, k);
    u64 off = node_off[n];
    u64 src_base = (u64)rs[n] * nh;
    if (river_mode != 0 && node_street[n] >= 2) {
        const i8* rqr = k == 0 ? rqr0 : (k == 1 ? rqr1 : rqr2);
        const i8* pqr = k == 0 ? pqr0 : (k == 1 ? pqr1 : pqr2);
        const u8* sqr = k == 0 ? sqr0 : (k == 1 ? sqr1 : sqr2);
        float rmax = pqr ? (k == 0 ? rsc0 : (k == 1 ? rsc1 : rsc2))[n] : 0.f;
        float pmax = pqr ? (k == 0 ? psc0 : (k == 1 ? psc1 : psc2))[n] : 0.f;
        for (int i = threadIdx.x; i < nh; i += blockDim.x) {
            float r = load_reach(reach, src_base + i, reach_u16);
            float sum = 0.f;
            for (int a = 0; a < na; a++) sum += qweight_rv(rqr, pqr, sqr, rmax, pmax, mode, river_mode, off, nh, a, i);
            bool uni = !(sum > (mode == 0 ? 1e-12f : 0.f));
            for (int a = 0; a < na; a++) {
                float sg = uni ? 1.f / na : qweight_rv(rqr, pqr, sqr, rmax, pmax, mode, river_mode, off, nh, a, i) / sum;
                u32 c = children[node_cs[n] + a];
                store_reach(reach, (u64)rs[c] * nh + i, r * sg, reach_u16);
            }
        }
        return;
    }
    const i16* rq = k == 0 ? rq0 : (k == 1 ? rq1 : rq2);
    const i16* pq = k == 0 ? pq0 : (k == 1 ? pq1 : pq2);
    const u16* sq = k == 0 ? sq0 : (k == 1 ? sq1 : sq2);
    float kr = 0.f, kp = 0.f;
    if (pq) {
        kr = (k == 0 ? rsc0 : (k == 1 ? rsc1 : rsc2))[n] / 32767.f;
        kp = (k == 0 ? psc0 : (k == 1 ? psc1 : psc2))[n] / 32767.f;
    }
    for (int i = threadIdx.x; i < nh; i += blockDim.x) {
        float r = load_reach(reach, src_base + i, reach_u16);
        float sum = 0.f;
        for (int a = 0; a < na; a++) sum += qweight(rq, pq, sq, kr, kp, mode, off + (u64)a * nh + i);
        bool uni = !(sum > (mode == 0 ? 1e-12f : 0.f));
        for (int a = 0; a < na; a++) {
            float sg = uni ? 1.f / na : qweight(rq, pq, sq, kr, kp, mode, off + (u64)a * nh + i) / sum;
            u32 c = children[node_cs[n] + a];
            store_reach(reach, (u64)rs[c] * nh + i, r * sg, reach_u16);
        }
    }
}

__device__ float block_max(float v, float* scratch) {
    scratch[threadIdx.x] = v;
    __syncthreads();
    for (int s = blockDim.x >> 1; s > 0; s >>= 1) {
        if (threadIdx.x < (u32)s) scratch[threadIdx.x] = fmaxf(scratch[threadIdx.x], scratch[threadIdx.x + s]);
        __syncthreads();
    }
    float r = scratch[0];
    __syncthreads();
    return r;
}

// Up sweep on compressed arenas; same modes as mw_up_action. The CFR update
// runs twice per hand: once to find the block maxima, once to quantize.
extern "C" __global__ void mw_up_action_q(
    const u32* __restrict__ nodes, int start, int count, int p, int mode,
    const int* __restrict__ node_player, const int* __restrict__ node_na,
    const u64* __restrict__ node_off, const u32* __restrict__ node_cs,
    const u8* __restrict__ node_street, int river_mode,
    const u32* __restrict__ children,
    i16* rq, i16* pq, u16* sq, float* rsc, float* psc, float* ssc,
    i8* rqr, i8* pqr, u8* sqr,
    const u32* __restrict__ rsp, const void* __restrict__ reach_p,
    const float* __restrict__ disc,
    const u32* __restrict__ cs, float* cfv, int nh_p, int nh_max, int reach_u16)
{
    __shared__ float red[256];
    // disc = {pos, neg, strat, iteration (bits)}
    unsigned int iteration = __float_as_uint(disc[3]);
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    int na = node_na[n];
    const u32* ch = children + node_cs[n];
    if (node_player[n] != p) {
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float v = 0.f;
            for (int a = 0; a < na; a++) v += cfv[(u64)cs[ch[a]] * nh_max + i];
            cfv[(u64)cs[n] * nh_max + i] = v;
        }
        return;
    }
    u64 off = node_off[n];
    float kr = rsc[n] / 32767.f;
    float kp = pq ? psc[n] / 32767.f : 0.f;
    float dpos = disc[0], dneg = disc[1], dstr = disc[2];
    float kss = ssc[n] / 65535.f * dstr;
    u64 rp_base = (u64)rsp[n] * nh_p;
    int smode = mode == 2 ? 1 : 0;
    if (river_mode != 0 && node_street[n] >= 2) {
        float old_rmax = rsc[n];
        float old_pmax = pqr ? psc[n] : 0.f;
        float old_smax_ds = ssc[n] * dstr;
        float kss_rv = old_smax_ds * (1.0f / 65535.0f);
        bool is_u16_s = (river_mode == 2);
        u16* sqr16 = (u16*)sqr;
        float rmax = 0.f, smax = 0.f, pmax = 0.f;
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float v;
            if (mode == 1) {
                v = -3.0e38f;
                for (int a = 0; a < na; a++) v = fmaxf(v, cfv[(u64)cs[ch[a]] * nh_max + i]);
            } else {
                float sum = 0.f;
                for (int a = 0; a < na; a++)
                    sum += qweight_rv(rqr, pqr, sqr, old_rmax, old_pmax, smode, river_mode, off, nh_p, a, i);
                bool uni = !(sum > (smode == 0 ? 1e-12f : 0.f));
                v = 0.f;
                for (int a = 0; a < na; a++) {
                    float sg = uni ? 1.f / na
                                   : qweight_rv(rqr, pqr, sqr, old_rmax, old_pmax, smode, river_mode, off, nh_p, a, i) / sum;
                    v += sg * cfv[(u64)cs[ch[a]] * nh_max + i];
                }
                if (mode == 0) {
                    float rr = load_reach(reach_p, rp_base + i, reach_u16);
                    for (int a = 0; a < na; a++) {
                        u64 k = off + (u64)a * nh_p + i;
                        float d = cfv[(u64)cs[ch[a]] * nh_max + i] - v;
                        i8 qv = rqr[k];
                        float nr = decode_i8_sqrt(qv, old_rmax) * (qv > 0 ? dpos : dneg) + d;
                        rmax = fmaxf(rmax, fabsf(nr));
                        pmax = fmaxf(pmax, fabsf(d));
                        float sg = uni ? 1.f / na
                                       : qweight_rv(rqr, pqr, sqr, old_rmax, old_pmax, 0, river_mode, off, nh_p, a, i) / sum;
                        float prev_s = is_u16_s
                            ? ((float)sqr16[k] * kss_rv)
                            : decode_u8_sqrt(sqr[k], old_smax_ds);
                        float s = prev_s + rr * sg;
                        smax = fmaxf(smax, s);
                    }
                }
            }
            cfv[(u64)cs[n] * nh_max + i] = v;
        }
        if (mode != 0) return;
        rmax = block_max(rmax, red);
        smax = block_max(smax, red);
        if (pqr) pmax = block_max(pmax, red);
        u64 seed = ((u64)iteration << 32) | (u64)n;
        bool rok = rmax > 0.f && isfinite(rmax);
        bool sok = smax > 0.f && isfinite(smax);
        bool pok = pmax > 0.f && isfinite(pmax);
        float sk = sok ? (65535.f / smax) : 0.f;
        float us_node = rounding_uniform(seed ^ 0xD1B54A32D192ED03ull);
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float v = cfv[(u64)cs[n] * nh_max + i];
            float sum = 0.f;
            for (int a = 0; a < na; a++) {
                sum += qweight_rv(rqr, pqr, sqr, old_rmax, old_pmax, 0, river_mode, off, nh_p, a, i);
            }
            bool uni = !(sum > 1e-12f);
            float rr = load_reach(reach_p, rp_base + i, reach_u16);
            float nrs[16], ss[16], ds[16];
            for (int a = 0; a < na; a++) {
                u64 k = off + (u64)a * nh_p + i;
                float sg = uni ? 1.f / na
                               : qweight_rv(rqr, pqr, sqr, old_rmax, old_pmax, 0, river_mode, off, nh_p, a, i) / sum;
                float d = cfv[(u64)cs[ch[a]] * nh_max + i] - v;
                i8 qv = rqr[k];
                nrs[a] = decode_i8_sqrt(qv, old_rmax) * (qv > 0 ? dpos : dneg) + d;
                float prev_s = is_u16_s
                    ? ((float)sqr16[k] * kss_rv)
                    : decode_u8_sqrt(sqr[k], old_smax_ds);
                ss[a] = prev_s + rr * sg;
                ds[a] = d;
            }
            for (int a = 0; a < na; a++) {
                u64 k = off + (u64)a * nh_p + i;
                u64 elem_seed = seed ^ ((u64)i * 0x9E3779B185EBCA87ull + (u64)a * 0xBF58476D1CE4E5B9ull);
                float ur = rounding_uniform(elem_seed);
                rqr[k] = rok ? quant_i8_sqrt_unbiased(nrs[a], rmax, ur) : 0;
                if (pqr) pqr[k] = pok ? quant_i8_sqrt_nearest(ds[a], pmax) : 0;
                if (is_u16_s) {
                    sqr16[k] = sok ? quant_u16_elem(ss[a], smax, sk, us_node) : 0u;
                } else {
                    float us = rounding_uniform(elem_seed ^ 0xD1B54A32D192ED03ull);
                    sqr[k] = sok ? quant_u8_sqrt_unbiased(ss[a], smax, us) : 0u;
                }
            }
        }
        if (threadIdx.x == 0) {
            rsc[n] = rok ? rmax : 0.f;
            ssc[n] = sok ? smax : 0.f;
            if (pqr) psc[n] = pok ? pmax : 0.f;
        }
        return;
    }

    float rmax = 0.f, smax = 0.f, pmax = 0.f;
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        float v;
        if (mode == 1) {
            v = -3.0e38f;
            for (int a = 0; a < na; a++) v = fmaxf(v, cfv[(u64)cs[ch[a]] * nh_max + i]);
        } else {
            float sum = 0.f;
            for (int a = 0; a < na; a++) sum += qweight(rq, pq, sq, kr, kp, smode, off + (u64)a * nh_p + i);
            bool uni = !(sum > (smode == 0 ? 1e-12f : 0.f));
            v = 0.f;
            for (int a = 0; a < na; a++) {
                float sg = uni ? 1.f / na : qweight(rq, pq, sq, kr, kp, smode, off + (u64)a * nh_p + i) / sum;
                v += sg * cfv[(u64)cs[ch[a]] * nh_max + i];
            }
            if (mode == 0) {
                float rr = load_reach(reach_p, rp_base + i, reach_u16);
                for (int a = 0; a < na; a++) {
                    u64 k = off + (u64)a * nh_p + i;
                    float sg = uni ? 1.f / na : qweight(rq, pq, sq, kr, kp, 0, k) / sum;
                    float d = cfv[(u64)cs[ch[a]] * nh_max + i] - v;
                    float q = (float)rq[k];
                    float nr = q * kr * (q > 0.f ? dpos : dneg) + d;
                    float s = (float)sq[k] * kss + rr * sg;
                    rmax = fmaxf(rmax, fabsf(nr));
                    smax = fmaxf(smax, s);
                    pmax = fmaxf(pmax, fabsf(d));
                }
            }
        }
        cfv[(u64)cs[n] * nh_max + i] = v;
    }
    if (mode != 0) return;
    rmax = block_max(rmax, red);
    smax = block_max(smax, red);
    if (pq) pmax = block_max(pmax, red);
    u64 seed = ((u64)iteration << 32) | (u64)n;
    float ur = rounding_uniform(seed);
    float us = rounding_uniform(seed ^ 0xD1B54A32D192ED03ull);
    bool rok = rmax > 0.f && isfinite(rmax), sok = smax > 0.f && isfinite(smax), pok = pmax > 0.f && isfinite(pmax);
    float rk = rok ? 32767.f / rmax : 0.f, sk = sok ? 65535.f / smax : 0.f, pk = pok ? 32767.f / pmax : 0.f;
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        float v = cfv[(u64)cs[n] * nh_max + i];
        float sum = 0.f;
        for (int a = 0; a < na; a++) sum += qweight(rq, pq, sq, kr, kp, 0, off + (u64)a * nh_p + i);
        bool uni = !(sum > 1e-12f);
        float rr = load_reach(reach_p, rp_base + i, reach_u16);
        // Every action's new values are computed from the old ones before
        // any entry of this hand is overwritten.
        float nrs[16], ss[16], ds[16];
        for (int a = 0; a < na; a++) {
            u64 k = off + (u64)a * nh_p + i;
            float sg = uni ? 1.f / na : qweight(rq, pq, sq, kr, kp, 0, k) / sum;
            float d = cfv[(u64)cs[ch[a]] * nh_max + i] - v;
            float q = (float)rq[k];
            nrs[a] = q * kr * (q > 0.f ? dpos : dneg) + d;
            ss[a] = (float)sq[k] * kss + rr * sg;
            ds[a] = d;
        }
        for (int a = 0; a < na; a++) {
            u64 k = off + (u64)a * nh_p + i;
            float nr = nrs[a], s = ss[a];
            if (!rok || nr == 0.f || isnan(nr)) {
                rq[k] = 0;
            } else if (nr == rmax) {
                rq[k] = 32767;
            } else if (nr == -rmax) {
                rq[k] = -32767;
            } else {
                float sv = fminf(fmaxf(nr * rk, -32767.f), 32767.f);
                rq[k] = (i16)round_unbiased(sv, ur);
            }
            if (!sok || s <= 0.f || isnan(s)) {
                sq[k] = 0;
            } else if (s == smax) {
                sq[k] = 65535;
            } else {
                sq[k] = (u16)round_unbiased(fminf(s * sk, 65535.f), us);
            }
            if (pq) {
                float dv = ds[a];
                pq[k] = (!pok || dv == 0.f || isnan(dv)) ? 0 : (i16)rintf(fminf(fmaxf(dv * pk, -32767.f), 32767.f));
            }
        }
    }
    if (threadIdx.x == 0) {
        rsc[n] = rok ? rmax : 0.f;
        ssc[n] = sok ? smax : 0.f;
        if (pq) psc[n] = pok ? pmax : 0.f;
    }
}

// ---------------------------------------------------------------------------
// ICM: opponents' order (multiway/icm.rs, eval.rs order_masses). Adds, for
// each hand h of p, sum over intervals of dw * W + dt * T, where W / T are
// the reach of disjoint opponent pairs (a of q, b of r) strictly inside the
// interval with a stronger than / tied with b. Intervals: above h, below h
// (p live) or everything (p folded). Coefficients per class and player:
// ocoef[(class * 3 + p) * 6 + {above w, above t, below w, below t, all w, all t}].
// Shared: Pq[2704], Pr[2704], preq[mq], cpreq[2mq], prer[mr], cprer[2mr],
// upre[mr], cupre[2mr], utpre[mr], cutpre[2mr].

#define ICM_INF (1LL << 40)

__device__ __forceinline__ int lb_ll(const u32* a, int n, long long v) {
    if (v <= 0) return 0;
    if (v > 0xffffffffLL) return n;
    return lower_bound_u32(a, n, (u32)v);
}
// Sum of a sorted list's weights with strength < t (pre: inclusive prefix).
__device__ __forceinline__ float all_below(const u32* str, int n, const float* pre, long long t) {
    int k = lb_ll(str, n, t);
    return k > 0 ? pre[k - 1] : 0.f;
}
// Same, over the hands holding card c (pos: their sorted positions,
// ascending; cpre: inclusive prefix along the card list).
__device__ __forceinline__ float card_below(const u32* str, int n, const u32* pos, const u32* off,
                                            const float* cpre, int c, long long t) {
    int k = lb_ll(str, n, t);
    u32 o0 = off[c], o1 = off[c + 1];
    int m = count_below(pos + o0, (int)(o1 - o0), (u32)k);
    return m > 0 ? cpre[o0 + m - 1] : 0.f;
}

struct IcmSide {
    const u32* str; int n; const float* pre; const u32* pos; const u32* off; const float* cpre;
    __device__ float below(long long t) const { return all_below(str, n, pre, t); }
    __device__ float cbelow(int c, long long t) const { return card_below(str, n, pos, off, cpre, c, t); }
    __device__ float range(long long lo, long long hi) const { return hi <= lo + 1 ? 0.f : below(hi) - below(lo + 1); }
    __device__ float crange(int c, long long lo, long long hi) const { return hi <= lo + 1 ? 0.f : cbelow(c, hi) - cbelow(c, lo + 1); }
    __device__ float eq(long long t) const { return below(t + 1) - below(t); }
    __device__ float ceq(int c, long long t) const { return cbelow(c, t + 1) - cbelow(c, t); }
    __device__ float from(long long t) const { return (n > 0 ? pre[n - 1] : 0.f) - below(t); }
    __device__ float cfrom(int c, long long t) const {
        u32 o0 = off[c], o1 = off[c + 1];
        return (o1 > o0 ? cpre[o1 - 1] : 0.f) - cbelow(c, t);
    }
};

// (W, T) for hand (h1, h2) of strength sh over the interval (lo, hi).
__device__ void icm_order_pair(const IcmSide& Q, const IcmSide& R, const IcmSide& U, const IcmSide& UT,
                               const float* Pq, const float* Pr, const u32* rk,
                               int h1, int h2, long long sh, long long lo, long long hi, float* W, float* T) {
    auto inside = [&](long long t) { return lo < t && t < hi; };
    float prh = Pr[h1 * 52 + h2], pqh = Pq[h1 * 52 + h2];
    auto rh_range = [&](long long t) {
        return R.range(lo, t) - R.crange(h1, lo, t) - R.crange(h2, lo, t) + ((lo < sh && sh < t) ? prh : 0.f);
    };
    auto rh_eq = [&](long long t) {
        return R.eq(t) - R.ceq(h1, t) - R.ceq(h2, t) + (sh == t ? prh : 0.f);
    };
    float w = U.range(lo, hi) - U.crange(h1, lo, hi) - U.crange(h2, lo, hi);
    float t = UT.range(lo, hi) - UT.crange(h1, lo, hi) - UT.crange(h2, lo, hi);
    if (prh != 0.f && inside(sh)) {
        // r's own copy of h: its u and ut, as for any hand of r.
        w += prh * (Q.from(sh + 1) - Q.cfrom(h1, sh + 1) - Q.cfrom(h2, sh + 1));
        t += prh * (Q.eq(sh) - Q.ceq(h1, sh) - Q.ceq(h2, sh) + pqh);
    }
    if (hi < ICM_INF) {
        w -= Q.from(hi) * rh_range(hi);
        for (int c = 0; c < 52; c++) {
            if (c == h1 || c == h2) continue;
            float qa = Q.cfrom(c, hi);
            if (qa == 0.f) continue;
            float rb = R.crange(c, lo, hi);
            if (inside((long long)rk[c * 52 + h1])) rb -= Pr[c * 52 + h1];
            if (inside((long long)rk[c * 52 + h2])) rb -= Pr[c * 52 + h2];
            w += qa * rb;
        }
    }
    // a holds a card of h.
    for (int j = 0; j < 2; j++) {
        int hj = j == 0 ? h1 : h2;
        u32 o0 = Q.off[hj], o1 = Q.off[hj + 1];
        for (u32 e = o0; e < o1; e++) {
            u32 ps = Q.pos[e];
            long long sa = Q.str[ps];
            if (!inside(sa)) continue;
            float wa = Q.cpre[e] - (e > o0 ? Q.cpre[e - 1] : 0.f);
            if (wa == 0.f) continue;
            w -= wa * rh_range(sa);
            t -= wa * rh_eq(sa);
        }
    }
    if (pqh != 0.f && inside(sh)) {
        w += pqh * rh_range(sh);
        t += pqh * rh_eq(sh);
    }
    // a pairs a card x of b with a card of h.
    for (int j = 0; j < 2; j++) {
        int hj = j == 0 ? h1 : h2;
        for (int x = 0; x < 52; x++) {
            if (x == h1 || x == h2) continue;
            float wa = Pq[x * 52 + hj];
            if (wa == 0.f) continue;
            long long ta = rk[x * 52 + hj];
            if (!inside(ta)) continue;
            float rb = R.crange(x, lo, ta), re = R.ceq(x, ta);
            for (int k = 0; k < 2; k++) {
                int hk = k == 0 ? h1 : h2;
                long long tb = rk[x * 52 + hk];
                if (lo < tb && tb < ta) rb -= Pr[x * 52 + hk];
                if (tb == ta) re -= Pr[x * 52 + hk];
            }
            w += wa * rb;
            t += wa * re;
        }
    }
    *W = w;
    *T = t;
}

extern "C" __global__ void __launch_bounds__(256) mw_icm_order(
    const u32* __restrict__ nodes, int start, int count, int p,
    const int* __restrict__ node_class, const float* __restrict__ ocoef,
    const int* __restrict__ node_river,
    const u32* __restrict__ rsq, const u32* __restrict__ rsr,
    const void* __restrict__ reach_q_buf, const void* __restrict__ reach_r_buf,
    const u32* __restrict__ srt_offp, const u32* __restrict__ srt_strp, const u32* __restrict__ srt_idxp,
    const u32* __restrict__ srt_offq, const u32* __restrict__ srt_strq, const u32* __restrict__ srt_idxq,
    const u32* __restrict__ srt_offr, const u32* __restrict__ srt_strr, const u32* __restrict__ srt_idxr,
    const u32* __restrict__ cpos_offq, const u32* __restrict__ cposq,
    const u32* __restrict__ cpos_offr, const u32* __restrict__ cposr,
    const u32* __restrict__ rank_pair,
    const u32* __restrict__ c1p, const u32* __restrict__ c2p,
    const u32* __restrict__ c1q, const u32* __restrict__ c2q,
    const u32* __restrict__ c1r, const u32* __restrict__ c2r,
    const u32* __restrict__ cs, float* cfv, int nh_q, int nh_r, int nh_max, int reach_u16)
{
    extern __shared__ float sh[];
    __shared__ float chunk_sum[257];
    __shared__ float oc[6];
    __shared__ u32 cqo[53], cro[53];
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    if (threadIdx.x < 6) oc[threadIdx.x] = ocoef[((u64)node_class[n] * 3 + p) * 6 + threadIdx.x];
    __syncthreads();
    bool any = false;
    for (int k = 0; k < 6; k++) any |= oc[k] != 0.f;
    if (!any) return;
    int slot = node_river[n];
    u64 rq_base = (u64)rsq[n] * nh_q;
    u64 rr_base = (u64)rsr[n] * nh_r;
    float* out = cfv + (u64)cs[n] * nh_max;
    u32 oq = srt_offq[slot], orr = srt_offr[slot], op = srt_offp[slot];
    int mq = srt_offq[slot + 1] - oq, mr = srt_offr[slot + 1] - orr, mp = srt_offp[slot + 1] - op;
    const u32* strq = srt_strq + oq; const u32* idxq = srt_idxq + oq;
    const u32* strr = srt_strr + orr; const u32* idxr = srt_idxr + orr;
    const u32* cq_off = cpos_offq + (u64)slot * 53; const u32* cr_off = cpos_offr + (u64)slot * 53;
    u32 cq_base = cq_off[0], cr_base = cr_off[0];
    const u32* posq = cposq + cq_base;
    const u32* posr = cposr + cr_base;
    const u32* rk = rank_pair + (u64)slot * 2704;

    float* Pq = sh;
    float* Pr = Pq + 2704;
    float* preq = Pr + 2704;
    float* cpreq = preq + mq;
    float* prer = cpreq + 2 * mq;
    float* cprer = prer + mr;
    float* upre = cprer + 2 * mr;
    float* cupre = upre + mr;
    float* utpre = cupre + 2 * mr;
    float* cutpre = utpre + mr;

    for (int k = threadIdx.x; k < 2 * 2704; k += blockDim.x) sh[k] = 0.f;
    for (int k = threadIdx.x; k < 53; k += blockDim.x) { cqo[k] = cq_off[k] - cq_base; cro[k] = cr_off[k] - cr_base; }
    __syncthreads();
    for (int k = threadIdx.x; k < mq; k += blockDim.x) {
        u32 j = idxq[k];
        float w = load_reach(reach_q_buf, rq_base + j, reach_u16);
        preq[k] = w;
        if (w != 0.f) { u32 a = c1q[j], c = c2q[j]; Pq[a * 52 + c] = w; Pq[c * 52 + a] = w; }
    }
    for (int k = threadIdx.x; k < mr; k += blockDim.x) {
        u32 j = idxr[k];
        float w = load_reach(reach_r_buf, rr_base + j, reach_u16);
        prer[k] = w;
        if (w != 0.f) { u32 a = c1r[j], c = c2r[j]; Pr[a * 52 + c] = w; Pr[c * 52 + a] = w; }
    }
    __syncthreads();
    for (int t = threadIdx.x; t < 104; t += blockDim.x) {
        int c = t % 52;
        bool isq = t < 52;
        const u32* off = isq ? cqo : cro;
        const u32* pos = isq ? posq : posr;
        const float* raw = isq ? preq : prer;
        float* dst = isq ? cpreq : cprer;
        float acc = 0.f;
        for (u32 e = off[c]; e < off[c + 1]; e++) { acc += raw[pos[e]]; dst[e] = acc; }
    }
    __syncthreads();
    block_scan(preq, mq, chunk_sum);
    block_scan(prer, mr, chunk_sum);
    if (mq == 0 || mr == 0 || preq[mq - 1] == 0.f || prer[mr - 1] == 0.f) return;
    IcmSide Q = { strq, mq, preq, posq, cqo, cpreq };
    IcmSide R = { strr, mr, prer, posr, cro, cprer };
    // Per hand b of r: reach times the q mass above b (u) and tied with b
    // (ut), avoiding b's cards.
    for (int k = threadIdx.x; k < mr; k += blockDim.x) {
        u32 j = idxr[k];
        float w = load_reach(reach_r_buf, rr_base + j, reach_u16);
        long long s = strr[k];
        int b1 = c1r[j], b2 = c2r[j];
        float u = 0.f, ut = 0.f;
        if (w != 0.f) {
            u = w * (Q.from(s + 1) - Q.cfrom(b1, s + 1) - Q.cfrom(b2, s + 1));
            ut = w * (Q.eq(s) - Q.ceq(b1, s) - Q.ceq(b2, s) + Pq[b1 * 52 + b2]);
        }
        upre[k] = u;
        utpre[k] = ut;
    }
    __syncthreads();
    for (int t = threadIdx.x; t < 104; t += blockDim.x) {
        int c = t % 52;
        bool isu = t < 52;
        const float* raw = isu ? upre : utpre;
        float* dst = isu ? cupre : cutpre;
        float acc = 0.f;
        for (u32 e = cro[c]; e < cro[c + 1]; e++) { acc += raw[posr[e]]; dst[e] = acc; }
    }
    __syncthreads();
    block_scan(upre, mr, chunk_sum);
    block_scan(utpre, mr, chunk_sum);
    IcmSide U = { strr, mr, upre, posr, cro, cupre };
    IcmSide UT = { strr, mr, utpre, posr, cro, cutpre };

    for (int k = threadIdx.x; k < mp; k += blockDim.x) {
        u32 i = srt_idxp[op + k];
        long long s = srt_strp[op + k];
        int h1 = c1p[i], h2 = c2p[i];
        float v = 0.f, W, T;
        if (oc[0] != 0.f || oc[1] != 0.f) {
            icm_order_pair(Q, R, U, UT, Pq, Pr, rk, h1, h2, s, s, ICM_INF, &W, &T);
            v += oc[0] * W + oc[1] * T;
        }
        if (oc[2] != 0.f || oc[3] != 0.f) {
            icm_order_pair(Q, R, U, UT, Pq, Pr, rk, h1, h2, s, -1, s, &W, &T);
            v += oc[2] * W + oc[3] * T;
        }
        if (oc[4] != 0.f || oc[5] != 0.f) {
            icm_order_pair(Q, R, U, UT, Pq, Pr, rk, h1, h2, s, -1, ICM_INF, &W, &T);
            v += oc[4] * W + oc[5] * T;
        }
        out[i] += v;
    }
}
