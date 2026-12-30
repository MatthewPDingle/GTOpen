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
//
// Compiled a second time with SMALL_NUMBERS for spots that do not fit the card
// otherwise (see RiverMode in gpu/plan.rs): reaches are then 16-bit, and the
// river's regrets and strategy sums 8-bit or 16-bit in arenas of their own.
// Without it, nothing below that mentions it exists.

typedef unsigned int u32;
typedef unsigned long long u64;
#define SENT 0xffffffffu

#ifdef SMALL_NUMBERS
// A reach in [0, 1] as (q / 65535)^2.
struct reach_t {
    unsigned short q;
    __device__ __forceinline__ operator float() const {
        float t = (float)q * (1.0f / 65535.0f);
        return t * t;
    }
    __device__ __forceinline__ void operator=(float r) {
        q = !(r > 0.f) ? 0 : (r >= 1.f ? 65535 : (unsigned short)rintf(sqrtf(r) * 65535.0f));
    }
};
#else
typedef float reach_t;
#endif

__device__ __forceinline__ reach_t* pick(reach_t* x0, reach_t* x1, reach_t* x2, int k) {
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
    reach_t* r0, reach_t* r1, reach_t* r2, int nh0, int nh1, int nh2)
{
    for (int i = blockIdx.x * blockDim.x + threadIdx.x; i < nh0 + nh1 + nh2; i += gridDim.x * blockDim.x) {
        if (i < nh0) r0[i] = w0[i];
        else if (i < nh0 + nh1) r1[i - nh0] = w1[i - nh0];
        else r2[i - nh0 - nh1] = w2[i - nh0 - nh1];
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
    reach_t* reach0, reach_t* reach1, reach_t* reach2,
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
    reach_t* reach = pick(reach0, reach1, reach2, k);
    const float* reg = pickc(reg0, reg1, reg2, k);
    const float* prd = pickc(prd0, prd1, prd2, k);
    const float* str = pickc(str0, str1, str2, k);
    u64 off = node_off[n];
    long long lo = lock_off[n];
    const reach_t* src = reach + (u64)rs[n] * nh;
    for (int i = threadIdx.x; i < nh; i += blockDim.x) {
        float r = src[i];
        float sum = lo >= 0 ? 0.f : sigma_sum(reg, prd, str, mode, off, na, nh, i);
        for (int a = 0; a < na; a++) {
            float sg = lo >= 0 ? lock_sigma[lo + (long long)a * nh + i]
                               : sigma_at(reg, prd, str, mode, off, na, nh, i, a, sum);
            u32 c = children[node_cs[n] + a];
            reach[(u64)rs[c] * nh + i] = r * sg;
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
    reach_t* reach0, reach_t* reach1, reach_t* reach2, int nh0, int nh1, int nh2)
{
    int b = blockIdx.x;
    if (b >= count) return;
    u32 p = par[start + b], c = chi[start + b];
    u64 cm = 1ull << card[start + b];
    int lo = only < 0 ? 0 : (only == 0 ? 0 : (only == 1 ? nh0 : nh0 + nh1));
    int hi = only < 0 ? nh0 + nh1 + nh2 : (only == 0 ? nh0 : (only == 1 ? nh0 + nh1 : nh0 + nh1 + nh2));
    for (int t = lo + threadIdx.x; t < hi; t += blockDim.x) {
        if (t < nh0) {
            reach0[(u64)rs0[c] * nh0 + t] = (m0[t] & cm) ? 0.f : reach0[(u64)rs0[p] * nh0 + t];
        } else if (t < nh0 + nh1) {
            int i = t - nh0;
            reach1[(u64)rs1[c] * nh1 + i] = (m1[i] & cm) ? 0.f : reach1[(u64)rs1[p] * nh1 + i];
        } else {
            int i = t - nh0 - nh1;
            reach2[(u64)rs2[c] * nh2 + i] = (m2[i] & cm) ? 0.f : reach2[(u64)rs2[p] * nh2 + i];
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

// Fused block-wide inclusive scan of two arrays of the same length n.
// chunk_sum must hold at least 64 floats.
__device__ void block_scan2(float* a, float* b, int n, float* chunk_sum) {
    int chunk = (n + blockDim.x - 1) / blockDim.x;
    int lo = threadIdx.x * chunk;
    int hi = min(lo + chunk, n);
    float acc_a = 0.f, acc_b = 0.f;
    for (int k = lo; k < hi; k++) {
        acc_a += a[k]; a[k] = acc_a;
        acc_b += b[k]; b[k] = acc_b;
    }
    int lane = threadIdx.x & 31, warp = threadIdx.x >> 5;
    float xa = acc_a, xb = acc_b;
    #pragma unroll
    for (int o = 1; o < 32; o <<= 1) {
        float ya = __shfl_up_sync(0xffffffffu, xa, o);
        float yb = __shfl_up_sync(0xffffffffu, xb, o);
        if (lane >= o) { xa += ya; xb += yb; }
    }
    if (lane == 31) {
        chunk_sum[warp] = xa;
        chunk_sum[32 + warp] = xb;
    }
    __syncthreads();
    if (warp == 0) {
        int nw = blockDim.x >> 5;
        float wa = lane < nw ? chunk_sum[lane] : 0.f;
        float wb = lane < nw ? chunk_sum[32 + lane] : 0.f;
        #pragma unroll
        for (int o = 1; o < 32; o <<= 1) {
            float ya = __shfl_up_sync(0xffffffffu, wa, o);
            float yb = __shfl_up_sync(0xffffffffu, wb, o);
            if (lane >= o) { wa += ya; wb += yb; }
        }
        if (lane < nw) {
            chunk_sum[lane] = wa;
            chunk_sum[32 + lane] = wb;
        }
    }
    __syncthreads();
    float base_a = xa - acc_a + (warp > 0 ? chunk_sum[warp - 1] : 0.f);
    float base_b = xb - acc_b + (warp > 0 ? chunk_sum[32 + warp - 1] : 0.f);
    for (int k = lo; k < hi; k++) {
        a[k] += base_a;
        b[k] += base_b;
    }
    __syncthreads();
}

// Two-barrier warp-shuffle block sum for three floats (scratch >= 96 floats).
__device__ __forceinline__ void block_sum3(float& a, float& b, float& c, float* scratch) {
    #pragma unroll
    for (int o = 16; o > 0; o >>= 1) {
        a += __shfl_down_sync(0xffffffffu, a, o);
        b += __shfl_down_sync(0xffffffffu, b, o);
        c += __shfl_down_sync(0xffffffffu, c, o);
    }
    int lane = threadIdx.x & 31, warp = threadIdx.x >> 5;
    if (lane == 0) {
        scratch[warp] = a;
        scratch[32 + warp] = b;
        scratch[64 + warp] = c;
    }
    __syncthreads();
    if (warp == 0) {
        int nw = blockDim.x >> 5;
        float va = lane < nw ? scratch[lane] : 0.f;
        float vb = lane < nw ? scratch[32 + lane] : 0.f;
        float vc = lane < nw ? scratch[64 + lane] : 0.f;
        #pragma unroll
        for (int o = 16; o > 0; o >>= 1) {
            va += __shfl_down_sync(0xffffffffu, va, o);
            vb += __shfl_down_sync(0xffffffffu, vb, o);
            vc += __shfl_down_sync(0xffffffffu, vc, o);
        }
        if (lane == 0) { scratch[0] = va; scratch[32] = vb; scratch[64] = vc; }
    }
    __syncthreads();
    a = scratch[0];
    b = scratch[32];
    c = scratch[64];
}

// Strength-independent terminals: cfv(h) = C_AA * M(A, A)(h).
// Shared: Pq[2704], Pr[2704], Sq[52], Sr[52].
extern "C" __global__ void mw_up_fold(
    const u32* __restrict__ nodes, int start, int count, int p, int q, int r,
    const int* __restrict__ node_class, const float* __restrict__ coef,
    const u32* __restrict__ rsq, const u32* __restrict__ rsr,
    const reach_t* __restrict__ reach_q_buf, const reach_t* __restrict__ reach_r_buf,
    const u32* __restrict__ c1p, const u32* __restrict__ c2p,
    const u32* __restrict__ c1q, const u32* __restrict__ c2q,
    const u32* __restrict__ c1r, const u32* __restrict__ c2r,
    const u32* __restrict__ same_qr,
    const u32* __restrict__ cs, float* cfv, int nh_p, int nh_q, int nh_r, int nh_max)
{
    extern __shared__ float sh[];
    float* Pq = sh;
    float* Pr = sh + 2704;
    __shared__ float Sq[52], Sr[52];
    __shared__ float red[96];
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    float amount = coef[((u64)node_class[n] * 3 + p) * 9 + 8];
    const reach_t* rq = reach_q_buf + (u64)rsq[n] * nh_q;
    const reach_t* rr = reach_r_buf + (u64)rsr[n] * nh_r;
    float* out = cfv + (u64)cs[n] * nh_max;
    for (int k = threadIdx.x; k < 2 * 2704; k += blockDim.x) sh[k] = 0.f;
    if (threadIdx.x < 52) { Sq[threadIdx.x] = 0.f; Sr[threadIdx.x] = 0.f; }
    __syncthreads();
    float tq = 0.f, tr = 0.f, kk = 0.f;
    for (int j = threadIdx.x; j < nh_q; j += blockDim.x) {
        float w = rq[j];
        if (w != 0.f) {
            u32 a = c1q[j], c = c2q[j];
            Pq[a * 52 + c] = w; Pq[c * 52 + a] = w;
            atomicAdd(&Sq[a], w); atomicAdd(&Sq[c], w);
            tq += w;
            u32 s = same_qr[j];
            if (s != SENT) kk += w * rr[s];
        }
    }
    for (int j = threadIdx.x; j < nh_r; j += blockDim.x) {
        float w = rr[j];
        if (w != 0.f) {
            u32 a = c1r[j], c = c2r[j];
            Pr[a * 52 + c] = w; Pr[c * 52 + a] = w;
            atomicAdd(&Sr[a], w); atomicAdd(&Sr[c], w);
            tr += w;
        }
    }
    block_sum3(tq, tr, kk, red);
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

// The reach on hands holding c, strictly below the hero (L), below
// or tied (Q), and total (A). Read the same prefix sums in both layouts.
__device__ __forceinline__ void card_sums(
    int c, const u32* off, const u32* pos, const float* cpre, const float* tot,
    bool n0, bool n1, int lb, int ub, float out[3])
{
    float t = tot[c];
    out[2] = t;
    if (t == 0.f) { out[0] = 0.f; out[1] = 0.f; return; }
#ifdef SMALL_NUMBERS
    // Keep the compact layout on its original path. n0 and n1 select
    // the required bounds. Walk from the first to the second across ties.
    u32 o0 = off[c], o1 = off[c + 1];
    int len = (int)(o1 - o0);
    const u32* ps = pos + o0;
    if (n0) {
        int m0 = count_below(ps, len, (u32)lb);
        out[0] = m0 > 0 ? cpre[o0 + m0 - 1] : 0.f;
        if (n1) {
            int m1 = m0;
            if (ub != lb) {
                while (m1 < len && ps[m1] < (u32)ub) m1++;
            }
            out[1] = m1 > 0 ? cpre[o0 + m1 - 1] : 0.f;
        } else {
            out[1] = 0.f;
        }
    } else {
        out[0] = 0.f;
        if (n1) {
            int m1 = count_below(ps, len, (u32)ub);
            out[1] = m1 > 0 ? cpre[o0 + m1 - 1] : 0.f;
        } else {
            out[1] = 0.f;
        }
    }
#else
    // Most look-ups after a fold need the total alone.
    if (!n0 && !n1) { out[0] = 0.f; out[1] = 0.f; return; }
    u32 start = off[c];
    u32 lo = start, hi = start;
    // Nonzero reach implies a nonempty sorted list. Move the two bounds
    // together. For a shared blocker every lane now takes the same number
    // of steps, even when many hands tie. Unused sums have zero coefficients.
    for (u32 n = off[c + 1] - start; n > 1; n -= n >> 1) {
        u32 step = n >> 1;
        if (pos[lo + step - 1] < (u32)lb) lo += step;
        if (pos[hi + step - 1] < (u32)ub) hi += step;
    }
    lo += pos[lo] < (u32)lb;
    hi += pos[hi] < (u32)ub;
    out[0] = lo > start ? cpre[lo - 1] : 0.f;
    out[1] = hi > start ? cpre[hi - 1] : 0.f;
#endif
}

// River showdowns. One block per terminal.
// River slot data per player K: srt_offK[slot] .. srt_offK[slot+1] index
// sorted (strength srt_strK, hand srt_idxK) entries; card lists
// cpos_offK[slot*53 + c] .. [+1] hold positions (relative to the slot's
// sorted list) of hands containing card c, ascending.
// Shared: Pq[2704], Pr[2704], preq[mq], kpre[mq], cpreq[2mq], prer[mr],
// cprer[2mr]. Launched with up to 256
// threads (occupancy hides the card-list searches' latency; 256 measured
// fastest on lean-flop ranges). A card that no hand of one opponent holds adds
// nothing to the sum over shared cards, so act_c lists only the others.
// For ranges too wide for mw_quick_show (ends.cu) in the shared memory a card
// gives a block. Ranks and card positions are read where they lie.
extern "C" __global__ void __launch_bounds__(256) mw_up_show(
    const u32* __restrict__ nodes, int start, int count, int p, int q, int r,
    const int* __restrict__ node_class, const float* __restrict__ coef,
    const int* __restrict__ node_river,
    const u32* __restrict__ rsq, const u32* __restrict__ rsr,
    const reach_t* __restrict__ reach_q_buf, const reach_t* __restrict__ reach_r_buf,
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
    const u32* __restrict__ cs, float* cfv, int nh_p, int nh_q, int nh_r, int nh_max)
{
    extern __shared__ float sh[];
    __shared__ float chunk_sum[257];
    __shared__ float coefs[9];
    __shared__ u32 cqo[53], cro[53];
    __shared__ int need[6];
    __shared__ float sq_tot[52], sr_tot[52];
    __shared__ unsigned char act_c[52];
    __shared__ int n_act;
    __shared__ u32 act_mask[2];
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    int slot = node_river[n];
    const reach_t* rq = reach_q_buf + (u64)rsq[n] * nh_q;
    const reach_t* rr = reach_r_buf + (u64)rsr[n] * nh_r;
    float* out = cfv + (u64)cs[n] * nh_max;
    u32 oq = srt_offq[slot], orr = srt_offr[slot], op = srt_offp[slot];
    int mq = srt_offq[slot + 1] - oq, mr = srt_offr[slot + 1] - orr, mp = srt_offp[slot + 1] - op;
    const u32* strq = srt_strq + oq; const u32* idxq = srt_idxq + oq;
    const u32* strr = srt_strr + orr; const u32* idxr = srt_idxr + orr;
    const u32* cq_off = cpos_offq + (u64)slot * 53; const u32* cr_off = cpos_offr + (u64)slot * 53;
    u32 cq_base = cq_off[0], cr_base = cr_off[0];
    const u32* rks = rank_pair + (u64)slot * 2704;
    const u32* posq = cposq + cq_base;
    const u32* posr = cposr + cr_base;

    float* Pq = sh;
    float* Pr = Pq + 2704;
    float* preq = Pr + 2704;
    float* kpre = preq + mq;
    float* cpreq = kpre + mq;
    float* prer = cpreq + 2 * mq;
    float* cprer = prer + mr;

    if (threadIdx.x < 9) coefs[threadIdx.x] = coef[((u64)node_class[n] * 3 + p) * 9 + threadIdx.x];
    for (int k = threadIdx.x; k < 2 * 2704; k += blockDim.x) sh[k] = 0.f;
    for (int k = threadIdx.x; k < 53; k += blockDim.x) { cqo[k] = cq_off[k] - cq_base; cro[k] = cr_off[k] - cr_base; }
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) out[i] = 0.f;
    __syncthreads();
    if (threadIdx.x < 3) {
        int x = threadIdx.x;
        need[x] = (coefs[x * 3] != 0.f) || (coefs[x * 3 + 1] != 0.f) || (coefs[x * 3 + 2] != 0.f);
        need[3 + x] = (coefs[x] != 0.f) || (coefs[3 + x] != 0.f) || (coefs[6 + x] != 0.f);
    }
    for (int k = threadIdx.x; k < mq; k += blockDim.x) {
        u32 j = idxq[k];
        float w = rq[j];
        preq[k] = w;
        u32 s = same_qr[j];
        kpre[k] = (s != SENT) ? w * rr[s] : 0.f;
        if (w != 0.f) { u32 a = c1q[j], c = c2q[j]; Pq[a * 52 + c] = w; Pq[c * 52 + a] = w; }
    }
    for (int k = threadIdx.x; k < mr; k += blockDim.x) {
        u32 j = idxr[k];
        float w = rr[j];
        prer[k] = w;
        if (w != 0.f) { u32 a = c1r[j], c = c2r[j]; Pr[a * 52 + c] = w; Pr[c * 52 + a] = w; }
    }
    __syncthreads();
    // Per-card running sums in card-list order (reading shared preq/prer).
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
        if (isq) sq_tot[c] = acc;
        else sr_tot[c] = acc;
    }
    __syncthreads();
    if (blockDim.x >= 64) {
        if (threadIdx.x < 64) {
            int c = (int)threadIdx.x;
            bool active = (c < 52) && (sq_tot[c] != 0.f && sr_tot[c] != 0.f);
            u32 m = __ballot_sync(0xffffffffu, active);
            if ((threadIdx.x & 31) == 0) act_mask[threadIdx.x >> 5] = m;
        }
    } else if (threadIdx.x == 0) {
        int na_c = 0;
        for (int c = 0; c < 52; c++) {
            if (sq_tot[c] != 0.f && sr_tot[c] != 0.f) act_c[na_c++] = (unsigned char)c;
        }
        n_act = na_c;
    }
    block_scan2(preq, kpre, mq, chunk_sum);
    if (blockDim.x >= 64 && threadIdx.x < 52) {
        u32 m0 = act_mask[0], m1 = act_mask[1];
        int c = (int)threadIdx.x;
        u32 m = c < 32 ? m0 : m1;
        int bit = c & 31;
        if ((m >> bit) & 1u) {
            int pos = (c < 32 ? 0 : __popc(m0)) + __popc(m & ((1u << bit) - 1u));
            act_c[pos] = (unsigned char)c;
        }
        if (c == 0) n_act = __popc(m0) + __popc(m1);
    }
    block_scan(prer, mr, chunk_sum);
    float tq_all = mq > 0 ? preq[mq - 1] : 0.f;
    float tr_all = mr > 0 ? prer[mr - 1] : 0.f;
    if (tq_all == 0.f || tr_all == 0.f) return;
    float k_all = kpre[mq - 1];
    bool nq0 = need[0], nq1 = need[1], nr0 = need[3], nr1 = need[4];
    int act_n = n_act;
    u32 coef_mask = 0u;
    #pragma unroll
    for (int t = 0; t < 9; t++) {
        if (coefs[t] != 0.f) coef_mask |= (1u << t);
    }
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
        float Sa[2][3], Sb[2][3];
        card_sums((int)a, cqo, posq, cpreq, sq_tot, nq0, nq1, lbq, ubq, Sa[0]);
        card_sums((int)a, cro, posr, cprer, sr_tot, nr0, nr1, lbr, ubr, Sa[1]);
        card_sums((int)bb, cqo, posq, cpreq, sq_tot, nq0, nq1, lbq, ubq, Sb[0]);
        card_sums((int)bb, cro, posr, cprer, sr_tot, nr0, nr1, lbr, ubr, Sb[1]);
        // Two sums, not one: every value is then rounded as it was when this loop
        // walked all 52 cards. One sum is no faster, and with it
        // gpu_isomorphism_matches_full_tree fails.
        float dot[9], z[9];
        #pragma unroll
        for (int t = 0; t < 9; t++) { dot[t] = 0.f; z[t] = 0.f; }
        const float* qa = Pq + a * 52; const float* qb = Pq + bb * 52;
        const float* ra = Pr + a * 52; const float* rb = Pr + bb * 52;
        const u32* ka = rks + a * 52; const u32* kb = rks + bb * 52;
        for (int ci = 0; ci < act_n; ci++) {
            int c = (int)act_c[ci];
            bool inh = (c == (int)a) || (c == (int)bb);
            float sq[3], sr[3];
            if (!inh) {
                card_sums(c, cqo, posq, cpreq, sq_tot, nq0, nq1, lbq, ubq, sq);
                card_sums(c, cro, posr, cprer, sr_tot, nr0, nr1, lbr, ubr, sr);
            }
            float wqa = qa[c], wqb = qb[c], wra = ra[c], wrb = rb[c];
            u32 kca = ka[c], kcb = kb[c];
            float xa[3], xb[3], ya[3], yb[3];
            xa[0] = kca < s ? wqa : 0.f; xa[1] = kca <= s ? wqa : 0.f; xa[2] = wqa;
            xb[0] = kcb < s ? wqb : 0.f; xb[1] = kcb <= s ? wqb : 0.f; xb[2] = wqb;
            ya[0] = kca < s ? wra : 0.f; ya[1] = kca <= s ? wra : 0.f; ya[2] = wra;
            yb[0] = kcb < s ? wrb : 0.f; yb[1] = kcb <= s ? wrb : 0.f; yb[2] = wrb;
            #pragma unroll
            for (int x = 0; x < 3; x++) {
                #pragma unroll
                for (int y = 0; y < 3; y++) {
                    if (!(coef_mask & (1u << (x * 3 + y)))) continue;
                    z[x * 3 + y] += xa[x] * ya[y] + xb[x] * yb[y];
                    if (!inh) dot[x * 3 + y] += (sq[x] - xa[x] - xb[x]) * (sr[y] - ya[y] - yb[y]);
                }
            }
        }
        float v = 0.f;
        u32 kab = ka[bb];
        float pq_ab = qa[bb], pr_ab = ra[bb];
        #pragma unroll
        for (int x = 0; x < 3; x++) {
            #pragma unroll
            for (int y = 0; y < 3; y++) {
                float cxy = coefs[x * 3 + y];
                if (cxy == 0.f) continue;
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

// The same when one card is solved for each group of similar ones (a first
// pass): a branch counts for `child_count` cards, 0 where it is left out. A
// hand that holds the solved card of a group misses the whole group, so its
// average is taken over the cards it does see.
extern "C" __global__ void mw_up_chance_grouped(
    const u32* __restrict__ nodes, int start, int count,
    const u32* __restrict__ node_cs, const u32* __restrict__ children,
    const unsigned char* __restrict__ child_count,
    const float* __restrict__ node_cdiv, const u64* __restrict__ mp_,
    const u32* __restrict__ cs, float* cfv, int nh_p, int nh_max)
{
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    const u32* ch = children + node_cs[n];
    const unsigned char* cards = child_count + node_cs[n];
    float inv = node_cdiv[n];
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        u64 hm = mp_[i];
        float v = 0.f;
        int all = 0, seen = 0;
        for (int c = 0; c < 52; c++) {
            u32 cn = ch[c];
            if (cn == SENT) continue;
            all += cards[c];
            if ((hm >> c) & 1ull) continue;
            seen += cards[c];
            v += (float)cards[c] * cfv[(u64)cs[cn] * nh_max + i];
        }
        // the real game takes two cards from every hand, one group or not
        float scale = seen > 0 ? (float)(all - 2) / (float)seen : 0.f;
        cfv[(u64)cs[n] * nh_max + i] = v * inv * scale;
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
    const u32* __restrict__ rsp, const reach_t* __restrict__ reach_p,
    const float* __restrict__ disc,
    const u32* __restrict__ cs, float* cfv, int nh_p, int nh_max)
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
    const reach_t* rp = reach_p + (u64)rsp[n] * nh_p;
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
                float rr = rp[i];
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
// per-node scale (the block max), quantized exactly like store.rs: one
// counter-based rounding threshold per node, unbiased rounding, saturating
// max entries.

typedef short i16;
typedef unsigned short u16;

__device__ __forceinline__ float rounding_uniform(u64 seed) {
    u64 bits = seed + 0x9E3779B97F4A7C15ull;
    bits = (bits ^ (bits >> 30)) * 0xBF58476D1CE4E5B9ull;
    bits = (bits ^ (bits >> 27)) * 0x94D049BB133111EBull;
    bits ^= bits >> 31;
    return (float)(bits >> 40) * (1.0f / 16777216.0f);
}

__device__ __forceinline__ u32 hash32(u32 x) {
    x ^= x >> 16;
    x *= 0x7feb352du;
    x ^= x >> 15;
    x *= 0x846ca68bu;
    x ^= x >> 16;
    return x;
}

__device__ __forceinline__ float round_unbiased(float v, float u) {
    float f = floorf(v);
    return f + (u < v - f ? 1.f : 0.f);
}

// Unnormalized current-strategy weight (mode 0) or strategy sum (mode 1).
__device__ __forceinline__ float qweight(
    const i16* rq, const i16* pq, const u16* sq, float kr, float kp, int mode, u64 k)
{
    if (mode == 1) return (float)sq[k];
    if (pq) return fmaxf(fmaxf((float)rq[k], 0.f) * kr + (float)pq[k] * kp, 0.f);
    return fmaxf((float)rq[k], 0.f);
}

#ifdef SMALL_NUMBERS
// The river in 8 bits. A regret is sign * (q / 127)^2 of its node's scale; a
// strategy sum is (q / 255)^2 of it (river_mode 1) or q / 65535 as elsewhere
// (river_mode 2). river_mode 0 keeps the river in the 16-bit arenas.
typedef signed char i8;
typedef unsigned char u8;
// Set in node_off where the node's numbers lie in the river arenas.
#define RIVER_BIT (1ull << 63)

// Unnormalized current-strategy weight (smode 0) or strategy sum (smode 1).
__device__ __forceinline__ float river_weight(const i8* rq, const u8* sq, int river_mode, int smode, u64 k) {
    if (smode == 1 && river_mode == 2) return (float)((const u16*)sq)[k];
    int q = smode == 1 ? (int)sq[k] : max((int)rq[k], 0);
    return (float)(q * q);
}

// Division-free unbiased sqrt quantization: scale_sq = (top*top) / max_v.
__device__ __forceinline__ int round_sqrt_fast(float av, float max_v, float scale_sq, int top, float u) {
    if (!(av > 0.f) || isnan(av) || !(max_v > 0.f)) return 0;
    if (av >= max_v) return top;
    float y = av * scale_sq;
    int k = (int)__fsqrt_rn(y);
    int k2 = k * k;
    if ((float)k2 > y) { k--; k2 = k * k; }
    if (k >= top) return top;
    return k + (fmaf(u, (float)(2 * k + 1), (float)k2) < y ? 1 : 0);
}
#endif

extern "C" __global__ void mw_down_action_q(
    const u32* __restrict__ nodes, int start, int count, int mode, int only,
    const int* __restrict__ node_player, const int* __restrict__ node_na,
    const u64* __restrict__ node_off, const u32* __restrict__ node_cs,
    const u32* __restrict__ children,
    const u32* __restrict__ rs0, const u32* __restrict__ rs1, const u32* __restrict__ rs2,
    const i16* rq0, const i16* rq1, const i16* rq2,
    const i16* pq0, const i16* pq1, const i16* pq2,
    const u16* sq0, const u16* sq1, const u16* sq2,
    const float* rsc0, const float* rsc1, const float* rsc2,
    const float* psc0, const float* psc1, const float* psc2,
    const float* __restrict__ lock_sigma, const long long* __restrict__ lock_off,
    reach_t* reach0, reach_t* reach1, reach_t* reach2,
    int nh0, int nh1, int nh2
#ifdef SMALL_NUMBERS
    , u64 river_mode, const i8* rrq0, const i8* rrq1, const i8* rrq2, const u8* rsq0, const u8* rsq1, const u8* rsq2
#endif
    )
{
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    int k = node_player[n];
    if (only >= 0 && k != only) return;
    int na = node_na[n];
    int nh = k == 0 ? nh0 : (k == 1 ? nh1 : nh2);
    const u32* rs = picku(rs0, rs1, rs2, k);
    reach_t* reach = pick(reach0, reach1, reach2, k);
    u32 cs = node_cs[n];
    __shared__ u32 sh_cslot[16];
    for (int a = threadIdx.x; a < na; a += blockDim.x)
        sh_cslot[a] = rs[children[cs + a]];
    __syncthreads();
    const reach_t* src = reach + (u64)rs[n] * nh;
    // Block-uniform early exit for locked nodes: keeps full f32 lock precision
    // (even on 8-bit SMALL_NUMBERS river nodes) with zero divergence or
    // register overhead on unlocked blocks.
    long long lo = lock_off[n];
    if (lo >= 0) {
        for (int i = threadIdx.x; i < nh; i += blockDim.x) {
            float r = src[i];
            for (int a = 0; a < na; a++) {
                float sg = lock_sigma[lo + (long long)a * nh + i];
                reach[(u64)sh_cslot[a] * nh + i] = r * sg;
            }
        }
        return;
    }
#ifdef SMALL_NUMBERS
    if (node_off[n] & RIVER_BIT) {
        u64 at = node_off[n] & ~RIVER_BIT;
        const i8* rrq = k == 0 ? rrq0 : (k == 1 ? rrq1 : rrq2);
        const u8* rsq = k == 0 ? rsq0 : (k == 1 ? rsq1 : rsq2);
        for (int i = threadIdx.x; i < nh; i += blockDim.x) {
            float r = src[i];
            float w[16], sum = 0.f;
            for (int a = 0; a < na; a++) {
                w[a] = river_weight(rrq, rsq, (int)river_mode, mode, at + (u64)a * nh + i);
                sum += w[a];
            }
            float inv = sum > 0.f ? (r / sum) : 0.f;
            float uni = r / (float)na;
            for (int a = 0; a < na; a++)
                reach[(u64)sh_cslot[a] * nh + i] = sum > 0.f ? (w[a] * inv) : uni;
        }
        return;
    }
#endif
    const i16* rq = k == 0 ? rq0 : (k == 1 ? rq1 : rq2);
    const i16* pq = k == 0 ? pq0 : (k == 1 ? pq1 : pq2);
    const u16* sq = k == 0 ? sq0 : (k == 1 ? sq1 : sq2);
    float kr = 0.f, kp = 0.f;
    if (pq) {
        kr = (k == 0 ? rsc0 : (k == 1 ? rsc1 : rsc2))[n] / 32767.f;
        kp = (k == 0 ? psc0 : (k == 1 ? psc1 : psc2))[n] / 32767.f;
    }
    u64 off = node_off[n];
    float thresh = mode == 0 ? 1e-12f : 0.f;
    for (int i = threadIdx.x; i < nh; i += blockDim.x) {
        float r = src[i];
        float w[16], sum = 0.f;
        for (int a = 0; a < na; a++) {
            w[a] = qweight(rq, pq, sq, kr, kp, mode, off + (u64)a * nh + i);
            sum += w[a];
        }
        bool ok = sum > thresh;
        float inv = ok ? (r / sum) : 0.f;
        float uni = r / (float)na;
        for (int a = 0; a < na; a++) {
            reach[(u64)sh_cslot[a] * nh + i] = ok ? (w[a] * inv) : uni;
        }
    }
}

__device__ __forceinline__ void block_max2(float& a, float& b, float* scratch) {
    #pragma unroll
    for (int o = 16; o > 0; o >>= 1) {
        a = fmaxf(a, __shfl_down_sync(0xffffffffu, a, o));
        b = fmaxf(b, __shfl_down_sync(0xffffffffu, b, o));
    }
    int lane = threadIdx.x & 31, warp = threadIdx.x >> 5;
    if (lane == 0) {
        scratch[warp] = a;
        scratch[32 + warp] = b;
    }
    __syncthreads();
    if (warp == 0) {
        int nw = blockDim.x >> 5;
        float va = lane < nw ? scratch[lane] : 0.f;
        float vb = lane < nw ? scratch[32 + lane] : 0.f;
        #pragma unroll
        for (int o = 16; o > 0; o >>= 1) {
            va = fmaxf(va, __shfl_down_sync(0xffffffffu, va, o));
            vb = fmaxf(vb, __shfl_down_sync(0xffffffffu, vb, o));
        }
        if (lane == 0) { scratch[0] = va; scratch[32] = vb; }
    }
    __syncthreads();
    a = scratch[0];
    b = scratch[32];
}

__device__ __forceinline__ void block_max3(float& a, float& b, float& c, float* scratch) {
    #pragma unroll
    for (int o = 16; o > 0; o >>= 1) {
        a = fmaxf(a, __shfl_down_sync(0xffffffffu, a, o));
        b = fmaxf(b, __shfl_down_sync(0xffffffffu, b, o));
        c = fmaxf(c, __shfl_down_sync(0xffffffffu, c, o));
    }
    int lane = threadIdx.x & 31, warp = threadIdx.x >> 5;
    if (lane == 0) {
        scratch[warp] = a;
        scratch[32 + warp] = b;
        scratch[64 + warp] = c;
    }
    __syncthreads();
    if (warp == 0) {
        int nw = blockDim.x >> 5;
        float va = lane < nw ? scratch[lane] : 0.f;
        float vb = lane < nw ? scratch[32 + lane] : 0.f;
        float vc = lane < nw ? scratch[64 + lane] : 0.f;
        #pragma unroll
        for (int o = 16; o > 0; o >>= 1) {
            va = fmaxf(va, __shfl_down_sync(0xffffffffu, va, o));
            vb = fmaxf(vb, __shfl_down_sync(0xffffffffu, vb, o));
            vc = fmaxf(vc, __shfl_down_sync(0xffffffffu, vc, o));
        }
        if (lane == 0) { scratch[0] = va; scratch[32] = vb; scratch[64] = vc; }
    }
    __syncthreads();
    a = scratch[0];
    b = scratch[32];
    c = scratch[64];
}

#ifdef SMALL_NUMBERS
// mw_up_action_q at one river node of the traverser. The new numbers are
// rounded one by one, not with the node's threshold: 8-bit steps are wide, and
// a shared threshold would move all of a node's hands the same way.
__device__ void river_up(u32 n, int na, const u32* sh_cslot, int mode, u64 at, i8* rq, u8* sq, int river_mode,
                        float* rsc, float* ssc, const reach_t* rp, const float* disc,
                         u32 my_slot, float* cfv, int nh_p, int nh_max, float* red)
{
    const int smode = mode == 2 ? 1 : 0;
    const float dpos = disc[0], dneg = disc[1];
    const float kr = rsc[n] * (1.f / 16129.f);
    const float ks = ssc[n] * disc[2] * (river_mode == 2 ? 1.f / 65535.f : 1.f / 65025.f);
    const float uni = 1.f / (float)na;
    float rmax = 0.f, smax = 0.f;
    const u32 iter = __float_as_uint(disc[3]);
    const u32 base_seed = hash32(iter * 0x9E3779B9u ^ n);
    // Twice over the hands, as there: the largest numbers, then the codes.
    for (int pass = 0; pass < 2; pass++) {
        const bool rok = rmax > 0.f && isfinite(rmax), sok = smax > 0.f && isfinite(smax);
        const float r_scale_sq = rok ? (16129.0f / rmax) : 0.f;
        const float s_scale_sq = sok ? (65025.0f / smax) : 0.f;
        const float s_inv_u16 = sok ? (65535.0f / smax) : 0.f;
        const u64 seed = ((u64)iter << 32) | (u64)n;
        const float us = rounding_uniform(seed ^ 0xD1B54A32D192ED03ull);
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float val[16], w[16], sum = 0.f, v = mode == 1 ? -3.0e38f : 0.f;
            for (int a = 0; a < na; a++) {
                val[a] = cfv[(u64)sh_cslot[a] * nh_max + i];
                if (mode == 1) { v = fmaxf(v, val[a]); continue; }
                w[a] = river_weight(rq, sq, river_mode, smode, at + (u64)a * nh_p + i);
                sum += w[a];
            }
            if (mode != 1) {
                float inv = sum > 0.f ? (1.f / sum) : 0.f;
                for (int a = 0; a < na; a++) {
                    w[a] = sum > 0.f ? (w[a] * inv) : uni;
                    v += w[a] * val[a];
                }
            }
            if (pass == 0) cfv[(u64)my_slot * nh_max + i] = v;
            if (mode != 0) continue;
            const float reach = rp[i];
            const u32 h_i = base_seed ^ ((u32)i * 0x9E3779B9u);
            for (int a = 0; a < na; a++) {
                const u64 k = at + (u64)a * nh_p + i;
                const int q = rq[k];
                const float nr = (float)(q * abs(q)) * kr * (q > 0 ? dpos : dneg) + (val[a] - v);
                const float s = river_weight(rq, sq, river_mode, 1, k) * ks + reach * w[a];
                if (pass == 0) {
                    rmax = fmaxf(rmax, fabsf(nr));
                    smax = fmaxf(smax, s);
                    continue;
                }
                const u32 h = hash32(h_i + (u32)a * 0x85EBCA6Bu);
                const float ur = (float)(h & 0xFFFFu) * (1.0f / 65536.0f);
                const int c = rok ? round_sqrt_fast(fabsf(nr), rmax, r_scale_sq, 127, ur) : 0;
                rq[k] = (i8)(nr < 0.f ? -c : c);
                if (river_mode == 2)
                    ((u16*)sq)[k] = !sok ? 0 : (s >= smax ? 65535 : (u16)round_unbiased(s * s_inv_u16, us));
                else {
                    const float us_e = (float)(h >> 16) * (1.0f / 65536.0f);
                    sq[k] = !sok ? 0 : (u8)round_sqrt_fast(s, smax, s_scale_sq, 255, us_e);
                }
            }
        }
        if (mode != 0) return;
        if (pass == 0) {
            block_max2(rmax, smax, red);
        } else if (threadIdx.x == 0) {
            rsc[n] = rok ? rmax : 0.f;
            ssc[n] = sok ? smax : 0.f;
        }
    }
}
#endif

// Up sweep on compressed arenas; same modes as mw_up_action. The CFR update
// runs twice per hand: once to find the block maxima, once to quantize.
extern "C" __global__ void mw_up_action_q(
    const u32* __restrict__ nodes, int start, int count, int p, int mode,
    const int* __restrict__ node_player, const int* __restrict__ node_na,
    const u64* __restrict__ node_off, const u32* __restrict__ node_cs,
    const u32* __restrict__ children,
    i16* rq, i16* pq, u16* sq, float* rsc, float* psc, float* ssc,
    const float* __restrict__ lock_sigma, const long long* __restrict__ lock_off,
    const u32* __restrict__ rsp, const reach_t* __restrict__ reach_p,
    const float* __restrict__ disc,
    const u32* __restrict__ cs, float* cfv, int nh_p, int nh_max
#ifdef SMALL_NUMBERS
    , u64 river_mode, i8* rrq, u8* rsq
#endif
    )
{
    __shared__ float red[96];
    __shared__ u32 sh_cslot[16];
    // disc = {pos, neg, strat, iteration (bits)}
    unsigned int iteration = __float_as_uint(disc[3]);
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    int na = node_na[n];
    const u32* ch = children + node_cs[n];
    for (int a = threadIdx.x; a < na; a += blockDim.x)
        sh_cslot[a] = cs[ch[a]];
    __syncthreads();
    u32 my_slot = cs[n];
    float* cfv_n = cfv + (u64)my_slot * nh_max;
    if (node_player[n] != p) {
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float v = 0.f;
            for (int a = 0; a < na; a++) v += cfv[(u64)sh_cslot[a] * nh_max + i];
            cfv_n[i] = v;
        }
        return;
    }
    // Block-uniform early exit for locked nodes: applies across all three modes
    // (CFR skips regret/strat updates, BR cannot deviate, average plays lock)
    // and bypasses quantized / 8-bit river arenas completely.
    long long lo = lock_off[n];
    if (lo >= 0) {
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float v = 0.f;
            for (int a = 0; a < na; a++)
                v += lock_sigma[lo + (long long)a * nh_p + i] * cfv[(u64)sh_cslot[a] * nh_max + i];
            cfv_n[i] = v;
        }
        return;
    }
    u64 off = node_off[n];
#ifdef SMALL_NUMBERS
    if (off & RIVER_BIT) {
        river_up(n, na, sh_cslot, mode, off & ~RIVER_BIT, rrq, rsq, (int)river_mode, rsc, ssc,
                 reach_p + (u64)rsp[n] * nh_p, disc, my_slot, cfv, nh_p, nh_max, red);
        return;
    }
#endif
    float kr = rsc[n] / 32767.f;
    float kp = pq ? psc[n] / 32767.f : 0.f;
    float dpos = disc[0], dneg = disc[1], dstr = disc[2];
    float kss = ssc[n] / 65535.f * dstr;
    const reach_t* rp = reach_p + (u64)rsp[n] * nh_p;
    int smode = mode == 2 ? 1 : 0;
    float uni = 1.f / (float)na;

    // Single-pass register-buffered fast path for common DCFR/CFR+ action nodes:
    // eliminates all Pass-2 global reads of rq, sq, cfv, and reach_p.
    if (mode == 0 && !pq && na <= 4 && blockDim.x == 128 && nh_p <= 384) {
        float nr_buf[3][4];
        float ns_buf[3][4];
        float rmax = 0.f, smax = 0.f;
        #pragma unroll
        for (int it = 0; it < 3; it++) {
            int i = (int)threadIdx.x + it * 128;
            if (i < nh_p) {
                float qc[4], vc[4];
                float sum = 0.f;
                for (int a = 0; a < na; a++) {
                    float q = (float)rq[off + (u64)a * nh_p + i];
                    qc[a] = q;
                    sum += q > 0.f ? q : 0.f;
                }
                bool ok = sum > 1e-12f;
                float inv = ok ? (1.f / sum) : 0.f;
                float rr = rp[i];
                float v = 0.f;
                for (int a = 0; a < na; a++) {
                    float sg = ok ? ((qc[a] > 0.f ? qc[a] : 0.f) * inv) : uni;
                    float cv = cfv[(u64)sh_cslot[a] * nh_max + i];
                    vc[a] = cv;
                    v += sg * cv;
                    float s = (float)sq[off + (u64)a * nh_p + i] * kss + rr * sg;
                    ns_buf[it][a] = s;
                    smax = fmaxf(smax, s);
                }
                cfv_n[i] = v;
                for (int a = 0; a < na; a++) {
                    float q = qc[a];
                    float nr = q * kr * (q > 0.f ? dpos : dneg) + (vc[a] - v);
                    nr_buf[it][a] = nr;
                    rmax = fmaxf(rmax, fabsf(nr));
                }
            }
        }
        block_max2(rmax, smax, red);
        bool rok = rmax > 0.f && isfinite(rmax), sok = smax > 0.f && isfinite(smax);
        u64 seed = ((u64)iteration << 32) | (u64)n;
        float ur = rounding_uniform(seed);
        float us = rounding_uniform(seed ^ 0xD1B54A32D192ED03ull);
        float rk = rok ? 32767.f / rmax : 0.f, sk = sok ? 65535.f / smax : 0.f;
        #pragma unroll
        for (int it = 0; it < 3; it++) {
            int i = (int)threadIdx.x + it * 128;
            if (i < nh_p) {
                for (int a = 0; a < na; a++) {
                    u64 k = off + (u64)a * nh_p + i;
                    float nr = nr_buf[it][a], s = ns_buf[it][a];
                    rq[k] = !rok ? 0 : (nr == rmax ? 32767 : (nr == -rmax ? -32767 : (i16)round_unbiased(nr * rk, ur)));
                    sq[k] = !sok ? 0 : (s == smax ? 65535 : (u16)round_unbiased(fmaxf(s, 0.f) * sk, us));
                }
            }
        }
        if (threadIdx.x == 0) {
            rsc[n] = rok ? rmax : 0.f;
            ssc[n] = sok ? smax : 0.f;
        }
        return;
    }

    float rmax = 0.f, smax = 0.f, pmax = 0.f;
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        float v;
        if (mode == 1) {
            v = -3.0e38f;
            for (int a = 0; a < na; a++) v = fmaxf(v, cfv[(u64)sh_cslot[a] * nh_max + i]);
        } else {
            float w[16], vc[16];
            float sum = 0.f;
            for (int a = 0; a < na; a++) {
                w[a] = qweight(rq, pq, sq, kr, kp, smode, off + (u64)a * nh_p + i);
                sum += w[a];
            }
            bool ok = sum > (smode == 0 ? 1e-12f : 0.f);
            float inv = ok ? (1.f / sum) : 0.f;
            v = 0.f;
            for (int a = 0; a < na; a++) {
                float sg = ok ? (w[a] * inv) : uni;
                w[a] = sg;
                float cv = cfv[(u64)sh_cslot[a] * nh_max + i];
                vc[a] = cv;
                v += sg * cv;
            }
            if (mode == 0) {
                float rr = rp[i];
                for (int a = 0; a < na; a++) {
                    u64 k = off + (u64)a * nh_p + i;
                    float d = vc[a] - v;
                    float q = (float)rq[k];
                    float nr = q * kr * (q > 0.f ? dpos : dneg) + d;
                    float s = (float)sq[k] * kss + rr * w[a];
                    rmax = fmaxf(rmax, fabsf(nr));
                    smax = fmaxf(smax, s);
                    pmax = fmaxf(pmax, fabsf(d));
                }
            }
        }
        cfv_n[i] = v;
    }
    if (mode != 0) return;
    if (pq) block_max3(rmax, smax, pmax, red);
    else block_max2(rmax, smax, red);
    u64 seed = ((u64)iteration << 32) | (u64)n;
    float ur = rounding_uniform(seed);
    float us = rounding_uniform(seed ^ 0xD1B54A32D192ED03ull);
    bool rok = rmax > 0.f && isfinite(rmax), sok = smax > 0.f && isfinite(smax), pok = pmax > 0.f && isfinite(pmax);
    float rk = rok ? 32767.f / rmax : 0.f, sk = sok ? 65535.f / smax : 0.f, pk = pok ? 32767.f / pmax : 0.f;
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        float v = cfv_n[i];
        float w[16];
        float sum = 0.f;
        for (int a = 0; a < na; a++) {
            w[a] = qweight(rq, pq, sq, kr, kp, 0, off + (u64)a * nh_p + i);
            sum += w[a];
        }
        bool ok = sum > 1e-12f;
        float inv = ok ? (1.f / sum) : 0.f;
        float rr = rp[i];
        // Every action's new values are computed from the old ones before
        // any entry of this hand is overwritten.
        float nrs[16], ss[16], ds[16];
        for (int a = 0; a < na; a++) {
            u64 k = off + (u64)a * nh_p + i;
            float sg = ok ? (w[a] * inv) : uni;
            float d = cfv[(u64)sh_cslot[a] * nh_max + i] - v;
            float q = (float)rq[k];
            nrs[a] = q * kr * (q > 0.f ? dpos : dneg) + d;
            ss[a] = (float)sq[k] * kss + rr * sg;
            ds[a] = d;
        }
        for (int a = 0; a < na; a++) {
            u64 k = off + (u64)a * nh_p + i;
            float nr = nrs[a], s = ss[a];
            rq[k] = !rok ? 0 : (nr == rmax ? 32767 : (nr == -rmax ? -32767 : (i16)round_unbiased(nr * rk, ur)));
            sq[k] = !sok ? 0 : (s == smax ? 65535 : (u16)round_unbiased(fmaxf(s, 0.f) * sk, us));
            if (pq) pq[k] = !pok ? 0 : (i16)rintf(ds[a] * pk);
        }
    }
    if (threadIdx.x == 0) {
        rsc[n] = rok ? rmax : 0.f;
        ssc[n] = sok ? smax : 0.f;
        if (pq) psc[n] = pok ? pmax : 0.f;
    }
}

// ---------------------------------------------------------------------------
// ICM: opponents' order (multiway/icm.rs; the CPU's way is another one, see
// side_in_order and all_in_order in eval.rs). Adds, for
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
    const reach_t* __restrict__ reach_q_buf, const reach_t* __restrict__ reach_r_buf,
    const u32* __restrict__ srt_offp, const u32* __restrict__ srt_strp, const u32* __restrict__ srt_idxp,
    const u32* __restrict__ srt_offq, const u32* __restrict__ srt_strq, const u32* __restrict__ srt_idxq,
    const u32* __restrict__ srt_offr, const u32* __restrict__ srt_strr, const u32* __restrict__ srt_idxr,
    const u32* __restrict__ cpos_offq, const u32* __restrict__ cposq,
    const u32* __restrict__ cpos_offr, const u32* __restrict__ cposr,
    const u32* __restrict__ rank_pair,
    const u32* __restrict__ c1p, const u32* __restrict__ c2p,
    const u32* __restrict__ c1q, const u32* __restrict__ c2q,
    const u32* __restrict__ c1r, const u32* __restrict__ c2r,
    const u32* __restrict__ cs, float* cfv, int nh_q, int nh_r, int nh_max)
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
    const reach_t* rq = reach_q_buf + (u64)rsq[n] * nh_q;
    const reach_t* rr = reach_r_buf + (u64)rsr[n] * nh_r;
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
        float w = rq[j];
        preq[k] = w;
        if (w != 0.f) { u32 a = c1q[j], c = c2q[j]; Pq[a * 52 + c] = w; Pq[c * 52 + a] = w; }
    }
    for (int k = threadIdx.x; k < mr; k += blockDim.x) {
        u32 j = idxr[k];
        float w = rr[j];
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
        float w = rr[j];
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

// ---------------------------------------------------------------------------
// Fused best-response + average-strategy evaluation ("Both" mode): computes
// both `cfv` (best response) and `cfv_avg` (average strategy) in a single
// bottom-up walk per player so terminal kernels (`up_fold`, `up_show`,
// `icm_order`) run once instead of twice. Terminal children (`node_class >= 0`)
// have identical values for both modes and are read from `cfv`.

extern "C" __global__ void mw_up_chance_both(
    const u32* __restrict__ nodes, int start, int count,
    const u32* __restrict__ node_cs, const u32* __restrict__ children,
    const int* __restrict__ node_class,
    const float* __restrict__ node_cdiv, const u64* __restrict__ mp_,
    const u32* __restrict__ cs, const u32* __restrict__ avg_cs,
    float* cfv, float* cfv_avg, int nh_p, int nh_max)
{
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    const u32* ch = children + node_cs[n];
    float inv = node_cdiv[n];
    u64 out_b = (u64)cs[n] * nh_max;
    u64 out_a = (u64)avg_cs[n] * nh_max;
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        u64 hm = mp_[i];
        float vb = 0.f, va = 0.f;
        for (int c = 0; c < 52; c++) {
            u32 cn = ch[c];
            if (cn == SENT || (hm >> c) & 1ull) continue;
            float bval = cfv[(u64)cs[cn] * nh_max + i];
            vb += bval;
            va += (node_class[cn] >= 0) ? bval : cfv_avg[(u64)avg_cs[cn] * nh_max + i];
        }
        cfv[out_b + i] = vb * inv;
        cfv_avg[out_a + i] = va * inv;
    }
}

extern "C" __global__ void mw_up_chance_grouped_both(
    const u32* __restrict__ nodes, int start, int count,
    const u32* __restrict__ node_cs, const u32* __restrict__ children,
    const unsigned char* __restrict__ child_count,
    const int* __restrict__ node_class,
    const float* __restrict__ node_cdiv, const u64* __restrict__ mp_,
    const u32* __restrict__ cs, const u32* __restrict__ avg_cs,
    float* cfv, float* cfv_avg, int nh_p, int nh_max)
{
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    const u32* ch = children + node_cs[n];
    const unsigned char* cards = child_count + node_cs[n];
    float inv = node_cdiv[n];
    u64 out_b = (u64)cs[n] * nh_max;
    u64 out_a = (u64)avg_cs[n] * nh_max;
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        u64 hm = mp_[i];
        float vb = 0.f, va = 0.f;
        int all = 0, seen = 0;
        for (int c = 0; c < 52; c++) {
            u32 cn = ch[c];
            if (cn == SENT) continue;
            all += cards[c];
            if ((hm >> c) & 1ull) continue;
            seen += cards[c];
            float bval = cfv[(u64)cs[cn] * nh_max + i];
            float aval = (node_class[cn] >= 0) ? bval : cfv_avg[(u64)avg_cs[cn] * nh_max + i];
            vb += (float)cards[c] * bval;
            va += (float)cards[c] * aval;
        }
        float scale = seen > 0 ? (float)(all - 2) / (float)seen : 0.f;
        cfv[out_b + i] = vb * inv * scale;
        cfv_avg[out_a + i] = va * inv * scale;
    }
}

extern "C" __global__ void mw_up_chance_iso_both(
    const u32* __restrict__ nodes, int start, int count,
    const u32* __restrict__ node_cs, const u32* __restrict__ children,
    const unsigned char* __restrict__ child_perm, const u32* __restrict__ hp,
    const int* __restrict__ node_class,
    const float* __restrict__ node_cdiv, const u64* __restrict__ mp_,
    const u32* __restrict__ cs, const u32* __restrict__ avg_cs,
    float* cfv, float* cfv_avg, int nh_p, int nh_max)
{
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    const u32* ch = children + node_cs[n];
    const unsigned char* cp = child_perm + node_cs[n];
    float inv = node_cdiv[n];
    u64 out_b = (u64)cs[n] * nh_max;
    u64 out_a = (u64)avg_cs[n] * nh_max;
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        u64 hm = mp_[i];
        float vb = 0.f, va = 0.f;
        for (int c = 0; c < 52; c++) {
            u32 cn = ch[c];
            if (cn == SENT || (hm >> c) & 1ull) continue;
            u32 k = cp[c];
            u32 j = k == 0 ? (u32)i : hp[(u64)k * nh_p + i];
            float bval = cfv[(u64)cs[cn] * nh_max + j];
            vb += bval;
            va += (node_class[cn] >= 0) ? bval : cfv_avg[(u64)avg_cs[cn] * nh_max + j];
        }
        cfv[out_b + i] = vb * inv;
        cfv_avg[out_a + i] = va * inv;
    }
}

extern "C" __global__ void mw_up_action_both(
    const u32* __restrict__ nodes, int start, int count, int p,
    const int* __restrict__ node_player, const int* __restrict__ node_na,
    const u64* __restrict__ node_off, const u32* __restrict__ node_cs,
    const u32* __restrict__ children, const int* __restrict__ node_class,
    const float* __restrict__ str,
    const float* __restrict__ lock_sigma, const long long* __restrict__ lock_off,
    const u32* __restrict__ cs, const u32* __restrict__ avg_cs,
    float* cfv, float* cfv_avg, int nh_p, int nh_max)
{
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    int na = node_na[n];
    const u32* ch = children + node_cs[n];
    float* cfv_n = cfv + (u64)cs[n] * nh_max;
    float* avg_n = cfv_avg + (u64)avg_cs[n] * nh_max;
    if (node_player[n] != p) {
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float vb = 0.f, va = 0.f;
            for (int a = 0; a < na; a++) {
                u32 cn = ch[a];
                float bval = cfv[(u64)cs[cn] * nh_max + i];
                vb += bval;
                va += (node_class[cn] >= 0) ? bval : cfv_avg[(u64)avg_cs[cn] * nh_max + i];
            }
            cfv_n[i] = vb;
            avg_n[i] = va;
        }
        return;
    }
    long long lo = lock_off[n];
    if (lo >= 0) {
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float vb = 0.f, va = 0.f;
            for (int a = 0; a < na; a++) {
                u32 cn = ch[a];
                float sg = lock_sigma[lo + (long long)a * nh_p + i];
                float bval = cfv[(u64)cs[cn] * nh_max + i];
                vb += sg * bval;
                va += sg * ((node_class[cn] >= 0) ? bval : cfv_avg[(u64)avg_cs[cn] * nh_max + i]);
            }
            cfv_n[i] = vb;
            avg_n[i] = va;
        }
        return;
    }
    u64 off = node_off[n];
    float uni = 1.f / (float)na;
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        float sum = 0.f;
        for (int a = 0; a < na; a++) sum += fmaxf(str[off + (u64)a * nh_p + i], 0.f);
        bool ok = sum > 0.f;
        float inv = ok ? (1.f / sum) : 0.f;
        float vb = -3.0e38f, va = 0.f;
        for (int a = 0; a < na; a++) {
            u32 cn = ch[a];
            float bval = cfv[(u64)cs[cn] * nh_max + i];
            vb = fmaxf(vb, bval);
            float w = fmaxf(str[off + (u64)a * nh_p + i], 0.f);
            float sg = ok ? (w * inv) : uni;
            va += sg * ((node_class[cn] >= 0) ? bval : cfv_avg[(u64)avg_cs[cn] * nh_max + i]);
        }
        cfv_n[i] = vb;
        avg_n[i] = va;
    }
}

extern "C" __global__ void mw_up_action_q_both(
    const u32* __restrict__ nodes, int start, int count, int p,
    const int* __restrict__ node_player, const int* __restrict__ node_na,
    const u64* __restrict__ node_off, const u32* __restrict__ node_cs,
    const u32* __restrict__ children, const int* __restrict__ node_class,
    const u16* __restrict__ sq,
    const float* __restrict__ lock_sigma, const long long* __restrict__ lock_off,
    const u32* __restrict__ cs, const u32* __restrict__ avg_cs,
    float* cfv, float* cfv_avg, int nh_p, int nh_max
#ifdef SMALL_NUMBERS
    , u64 river_mode, const i8* __restrict__ rrq, const u8* __restrict__ rsq
#endif
    )
{
    __shared__ u32 sh_cslot[16];
    __shared__ u32 sh_aslot[16];
    __shared__ int sh_term[16];
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    int na = node_na[n];
    const u32* ch = children + node_cs[n];
    for (int a = threadIdx.x; a < na; a += blockDim.x) {
        u32 cn = ch[a];
        sh_cslot[a] = cs[cn];
        sh_aslot[a] = avg_cs[cn];
        sh_term[a] = node_class[cn] >= 0 ? 1 : 0;
    }
    __syncthreads();
    float* cfv_n = cfv + (u64)cs[n] * nh_max;
    float* avg_n = cfv_avg + (u64)avg_cs[n] * nh_max;
    if (node_player[n] != p) {
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float vb = 0.f, va = 0.f;
            for (int a = 0; a < na; a++) {
                float bval = cfv[(u64)sh_cslot[a] * nh_max + i];
                vb += bval;
                va += sh_term[a] ? bval : cfv_avg[(u64)sh_aslot[a] * nh_max + i];
            }
            cfv_n[i] = vb;
            avg_n[i] = va;
        }
        return;
    }
    long long lo = lock_off[n];
    if (lo >= 0) {
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float vb = 0.f, va = 0.f;
            for (int a = 0; a < na; a++) {
                float sg = lock_sigma[lo + (long long)a * nh_p + i];
                float bval = cfv[(u64)sh_cslot[a] * nh_max + i];
                vb += sg * bval;
                va += sg * (sh_term[a] ? bval : cfv_avg[(u64)sh_aslot[a] * nh_max + i]);
            }
            cfv_n[i] = vb;
            avg_n[i] = va;
        }
        return;
    }
    u64 off = node_off[n];
    float uni = 1.f / (float)na;
#ifdef SMALL_NUMBERS
    if (off & RIVER_BIT) {
        u64 at = off & ~RIVER_BIT;
        for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
            float w[16];
            float sum = 0.f, vb = -3.0e38f;
            for (int a = 0; a < na; a++) {
                vb = fmaxf(vb, cfv[(u64)sh_cslot[a] * nh_max + i]);
                w[a] = river_weight(rrq, rsq, (int)river_mode, 1, at + (u64)a * nh_p + i);
                sum += w[a];
            }
            bool ok = sum > 0.f;
            float inv = ok ? (1.f / sum) : 0.f;
            float va = 0.f;
            for (int a = 0; a < na; a++) {
                float sg = ok ? (w[a] * inv) : uni;
                va += sg * (sh_term[a] ? cfv[(u64)sh_cslot[a] * nh_max + i]
                                       : cfv_avg[(u64)sh_aslot[a] * nh_max + i]);
            }
            cfv_n[i] = vb;
            avg_n[i] = va;
        }
        return;
    }
#endif
    for (int i = threadIdx.x; i < nh_p; i += blockDim.x) {
        float w[16];
        float sum = 0.f, vb = -3.0e38f;
        for (int a = 0; a < na; a++) {
            vb = fmaxf(vb, cfv[(u64)sh_cslot[a] * nh_max + i]);
            w[a] = (float)sq[off + (u64)a * nh_p + i];
            sum += w[a];
        }
        bool ok = sum > 0.f;
        float inv = ok ? (1.f / sum) : 0.f;
        float va = 0.f;
        for (int a = 0; a < na; a++) {
            float sg = ok ? (w[a] * inv) : uni;
            va += sg * (sh_term[a] ? cfv[(u64)sh_cslot[a] * nh_max + i]
                                   : cfv_avg[(u64)sh_aslot[a] * nh_max + i]);
        }
        cfv_n[i] = vb;
        avg_n[i] = va;
    }
}

// Multiply a float buffer by `k` in place (used for lock-restart scaling of
// strategy arenas or per-node scales).
extern "C" __global__ void mw_scale(float* x, u64 n, float k) {
    for (u64 i = (u64)blockIdx.x * blockDim.x + threadIdx.x; i < n; i += (u64)gridDim.x * blockDim.x)
        x[i] *= k;
}
