// The ends of a hand in a three-player solve, the quick way. These come after
// kernels.cu (KERNELS in gpu.rs), take the same arguments as its mw_up_fold and
// mw_up_show and add up the same numbers in the same order, so the answers are
// the same.
//
// They were written for AMD cards and are quicker on NVIDIA's too. What makes the
// others slow is waiting: for one number after the other, and at barriers. And a
// block should need little shared memory, because only blocks that find room in it
// run at the same time.

#ifdef __AMDGCN__
// A number that is the same in all threads of a warp, read once for all. (The
// compiler's word for it gives a signed one.)
#define gto_same(x) ((u32)__builtin_amdgcn_readfirstlane(x))
#define gto_or(to, bits) __hip_atomic_fetch_or(to, bits, __ATOMIC_RELAXED, __HIP_MEMORY_SCOPE_WORKGROUP)
// What lies at this byte of `sh`, which is where a block's shared memory starts:
// this kernel has no other. The inner loop asks this way because the compiler
// adds that start, a zero, to every address of its own.
#define gto_at(T, byte) (*(const __attribute__((address_space(3))) T*)(u32)(byte))
#define gto_ctzll(x) __builtin_ctzll(x)
#else
#define gto_same(x) ((u32)(x))
#define gto_or(to, bits) atomicOr((to), (bits))
#define gto_at(T, byte) (*(const T*)((const char*)sh + (byte)))
#define gto_ctzll(x) (__ffsll((long long)(x)) - 1)
#endif

// Every pair of 52 cards, the higher one first, and each card with itself, which
// stays empty. In shared memory: q's and r's reach on the pair.
#define PAIRS 1378
struct gto_pair { float q, r; };

// The first of card c's places, with the lower cards after it.
__device__ __forceinline__ int pairs_of(int c) { return c * (c + 1) / 2; }
__device__ __forceinline__ int pair_at(int a, int c) {
    return c < a ? pairs_of(a) + c : pairs_of(c) + a;
}

// ---- pots that a fold decided

struct gto_fold {
    gto_pair pair[PAIRS], sums[52]; // sums: the reach on a card's hands
    float red[3][128]; // one for each thread of a block (BLOCK in multiway/gpu.rs)
};

// Three of kernels.cu's block_sum at once.
__device__ __forceinline__ void gto_sum(float x[3], float (*red)[128]) {
    int t = threadIdx.x;
    for (int s = blockDim.x >> 1; s >= 32; s >>= 1) {
        // (a round's numbers have places of their own, so it need not wait for the last one)
        #pragma unroll
        for (int j = 0; j < 3; j++) if (t >= s && t < 2 * s) red[j][t] = x[j];
        __syncthreads();
        #pragma unroll
        for (int j = 0; j < 3; j++) if (t < s) x[j] += red[j][t + s];
    }
    #pragma unroll
    for (int s = 16; s > 0; s >>= 1) {
        #pragma unroll
        for (int j = 0; j < 3; j++) {
            float y = __shfl_down_sync(0xffffffffu, x[j], s);
            if ((t & 31) < s) x[j] += y;
        }
    }
    #pragma unroll
    for (int j = 0; j < 3; j++) if (t == 0) red[j][0] = x[j];
    __syncthreads();
    #pragma unroll
    for (int j = 0; j < 3; j++) x[j] = red[j][0];
}

extern "C" __global__ void mw_quick_fold(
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
    gto_fold& all = *(gto_fold*)sh;
    int b = blockIdx.x, t = threadIdx.x, step = blockDim.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    float amount = coef[((u64)node_class[n] * 3 + p) * 9 + 8];
    const reach_t* rq = reach_q_buf + (u64)rsq[n] * nh_q;
    const reach_t* rr = reach_r_buf + (u64)rsr[n] * nh_r;
    float* out = cfv + (u64)cs[n] * nh_max;
    for (int k = t; k < PAIRS + 52; k += step) { all.pair[k].q = 0.f; all.pair[k].r = 0.f; }
    __syncthreads();
    // tq, tr: all of q's and r's reach; kk: the reach of both on the same hand
    float total[3] = {0.f, 0.f, 0.f};
    for (int j = t; j < nh_q || j < nh_r; j += step) {
        u32 qa = 0, qc = 0, ra = 0, rc = 0, s = SENT;
        float w = 0.f, v = 0.f, same = 0.f;
        if (j < nh_q) { w = rq[j]; qa = c1q[j]; qc = c2q[j]; s = same_qr[j]; }
        if (j < nh_r) { v = rr[j]; ra = c1r[j]; rc = c2r[j]; }
        if (s != SENT) same = rr[s];
        if (w != 0.f) {
            all.pair[pair_at((int)qa, (int)qc)].q = w;
            atomicAdd(&all.sums[qa].q, w); atomicAdd(&all.sums[qc].q, w);
            total[0] += w;
            total[2] += w * same;
        }
        if (v != 0.f) {
            all.pair[pair_at((int)ra, (int)rc)].r = v;
            atomicAdd(&all.sums[ra].r, v); atomicAdd(&all.sums[rc].r, v);
            total[1] += v;
        }
    }
    gto_sum(total, all.red);
    float tq = total[0], tr = total[1], kk = total[2];
    if (tq == 0.f || tr == 0.f || amount == 0.f) {
        for (int i = t; i < nh_p; i += step) out[i] = 0.f;
        return;
    }
    for (int i = t; i < nh_p; i += step) {
        int a = (int)c1p[i], bb = (int)c2p[i], at_a = pairs_of(a), at_b = pairs_of(bb);
        float dot = 0.f, z = 0.f;
        for (int c = 0; c < 52; c++) {
            int at_c = pairs_of(c);
            gto_pair pa = all.pair[c < a ? at_a + c : at_c + a], pb = all.pair[c < bb ? at_b + c : at_c + bb];
            gto_pair of_c = all.sums[c];
            float other = c == a || c == bb ? 0.f : 1.f;
            z += pa.q * pa.r + pb.q * pb.r;
            dot += other * (of_c.q - pa.q - pb.q) * (of_c.r - pa.r - pb.r);
        }
        gto_pair ab = all.pair[pair_at(a, bb)], sa = all.sums[a], sb = all.sums[bb];
        float txq = tq - sa.q - sb.q + ab.q;
        float txr = tr - sa.r - sb.r + ab.r;
        out[i] = amount * (txq * txr - dot + kk - z + ab.q * ab.r);
    }
}

// ---- river showdowns
//
// For every hand of p and every card c the sum needs how often q and r hold c
// with a hand below p's. mw_up_show searches two sorted lists for that, one step
// after the other. Here a table answers at once: for each card one bit for every
// place in the opponent's sorted hands, and in which byte of `sh` the card's
// running sum before each 32 places is.
//
// Strengths have to fit 16 bits: they come as classes (`Place::class`).

struct gto_row { u32 bits, sum; };

// The start of a block's shared memory. The tables of q and r follow (a row of
// words for each card, a word for 32 places), and then preq[mq], kpre[mq],
// cpreq[2mq + 52], prer[mr], cprer[2mr + 52], and in 16 bits the strengths of the
// sorted hands of q and r. The host counts it in `ShowLayout::shared_bytes`.
struct gto_shared {
    gto_pair pair[PAIRS];
    unsigned short rank[PAIRS]; // the strength of the pair
    float coefs[9], chunk_sum[24];
    u32 first_q[52], first_r[52];
    float sq_tot[52], sr_tot[52];
    u32 held[2];
};
#ifdef __AMDGCN__
#define gto_byte(field) ((u32)__builtin_offsetof(gto_shared, field))
#else
#define gto_byte(field) ((u32)(u64)(&((const gto_shared*)0)->field))
#endif

__device__ __forceinline__ int lower_bound_u16(const unsigned short* a, int n, u32 v) {
    int lo = 0, hi = n;
    while (lo < hi) { int m = (lo + hi) >> 1; if (a[m] < v) lo = m + 1; else hi = m; }
    return lo;
}
__device__ __forceinline__ int upper_bound_u16(const unsigned short* a, int lo, int n, u32 v) {
    int hi = n;
    while (lo < hi) { int m = (lo + hi) >> 1; if (a[m] <= v) lo = m + 1; else hi = m; }
    return lo;
}

// Three of kernels.cu's block_scan at once, which saves two thirds of the
// barriers.
__device__ __forceinline__ void gto_scan(float* const at[3], const int n[3], float* chunk_sum) {
    int lane = threadIdx.x & 31, warp = threadIdx.x >> 5, warps = blockDim.x >> 5;
    int lo[3], hi[3];
    float acc[3], x[3];
    #pragma unroll
    for (int j = 0; j < 3; j++) {
        int chunk = (n[j] + blockDim.x - 1) / blockDim.x;
        lo[j] = threadIdx.x * chunk;
        hi[j] = min(lo[j] + chunk, n[j]);
        acc[j] = 0.f;
        for (int k = lo[j]; k < hi[j]; k++) { acc[j] += at[j][k]; at[j][k] = acc[j]; }
        x[j] = acc[j];
        #pragma unroll
        for (int o = 1; o < 32; o <<= 1) {
            float y = __shfl_up_sync(0xffffffffu, x[j], o);
            if (lane >= o) x[j] += y;
        }
        if (lane == 31) chunk_sum[j * 8 + warp] = x[j];
    }
    __syncthreads();
    if (warp == 0) {
        #pragma unroll
        for (int j = 0; j < 3; j++) {
            float w = lane < warps ? chunk_sum[j * 8 + lane] : 0.f;
            #pragma unroll
            for (int o = 1; o < 32; o <<= 1) {
                float y = __shfl_up_sync(0xffffffffu, w, o);
                if (lane >= o) w += y;
            }
            if (lane < warps) chunk_sum[j * 8 + lane] = w;
        }
    }
    __syncthreads();
    #pragma unroll
    for (int j = 0; j < 3; j++) {
        float base = x[j] - acc[j] + (warp > 0 ? chunk_sum[j * 8 + warp - 1] : 0.f);
        for (int k = lo[j]; k < hi[j]; k++) at[j][k] += base;
    }
    __syncthreads();
}

// Where an opponent's hands below p's hand end and where those that tie with it
// do: the word in a card's row, in bytes, and a mask of the places before.
struct gto_ends {
    u32 low_word, tie_word, low_mask, tie_mask;
    __device__ __forceinline__ gto_ends(int lb, int ub)
        : low_word((lb >> 5) * sizeof(gto_row)), tie_word((ub >> 5) * sizeof(gto_row)),
          low_mask((1u << (lb & 31)) - 1u), tie_mask((1u << (ub & 31)) - 1u) {}
};
// The opponent's reach on the hands of a card before that place; `row` is the
// byte where the card's row starts.
__device__ __forceinline__ float sum_at(const float* sh, u32 row, u32 word, u32 mask) {
    u32 bits = gto_at(gto_row, row + word).bits, sum = gto_at(gto_row, row + word).sum;
    return gto_at(float, sum + 4u * __popc(bits & mask));
}

// The sums over the cards of `act` for one hand (a, bb) of p of strength s: dot
// for each two of the sets L, Q and A, and z for the smaller one of the two (a
// pair that both opponents hold is in both sets or in none). BYQ, BYR: whether
// it matters what q and r hold, or only that they are there (set A).
template <bool BYQ, bool BYR>
__device__ __forceinline__ void over_cards(
    const float* sh, u64 act, int a, int bb, u32 s, gto_ends eq, gto_ends er,
    u32 rowq, u32 rowr, u32 row_q, u32 row_r, float dot[9], float z[3])
{
    int at_a = pairs_of(a), at_b = pairs_of(bb);
    #pragma unroll
    for (int t = 0; t < 9; t++) dot[t] = 0.f;
    z[0] = z[1] = z[2] = 0.f;
    while (act) {
        int c = gto_ctzll(act);
        act &= act - 1;
        int at_c = pairs_of(c);
        u32 cq = rowq + c * row_q, cr = rowr + c * row_r;
        float sq[3], sr[3];
        if (BYQ) {
            sq[0] = sum_at(sh, cq, eq.low_word, eq.low_mask);
            sq[1] = sum_at(sh, cq, eq.tie_word, eq.tie_mask);
        }
        if (BYR) {
            sr[0] = sum_at(sh, cr, er.low_word, er.low_mask);
            sr[1] = sum_at(sh, cr, er.tie_word, er.tie_mask);
        }
        sq[2] = gto_at(float, gto_byte(sq_tot) + 4 * c);
        sr[2] = gto_at(float, gto_byte(sr_tot) + 4 * c);
        // (two bytes for each pair: where its strength is, and a quarter of the way
        // to its reach)
        u32 ia = 2u * (c < a ? at_a + c : at_c + a), ib = 2u * (c < bb ? at_b + c : at_c + bb);
        float qa = gto_at(gto_pair, 4u * ia).q, ra = gto_at(gto_pair, 4u * ia).r;
        float qb = gto_at(gto_pair, 4u * ib).q, rb = gto_at(gto_pair, 4u * ib).r;
        u32 ka = gto_at(unsigned short, gto_byte(rank) + ia), kb = gto_at(unsigned short, gto_byte(rank) + ib);
        float xa[3], xb[3], ya[3], yb[3];
        xa[0] = ka < s ? qa : 0.f; xa[1] = ka <= s ? qa : 0.f; xa[2] = qa;
        xb[0] = kb < s ? qb : 0.f; xb[1] = kb <= s ? qb : 0.f; xb[2] = qb;
        ya[0] = ka < s ? ra : 0.f; ya[1] = ka <= s ? ra : 0.f; ya[2] = ra;
        yb[0] = kb < s ? rb : 0.f; yb[1] = kb <= s ? rb : 0.f; yb[2] = rb;
        // (a factor: with a condition the compiler would jump, and wait once more)
        float other = c == a || c == bb ? 0.f : 1.f;
        #pragma unroll
        for (int x = BYQ ? 0 : 2; x < 3; x++) {
            float u = other * (sq[x] - xa[x] - xb[x]);
            #pragma unroll
            for (int y = BYR ? 0 : 2; y < 3; y++) dot[x * 3 + y] += u * (sr[y] - ya[y] - yb[y]);
        }
        #pragma unroll
        for (int m = 0; m < 3; m++) z[m] += xa[m] * ya[m] + xb[m] * yb[m];
    }
}

extern "C" __global__ void __launch_bounds__(256) mw_quick_show(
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
    gto_shared& all = *(gto_shared*)sh;
    float* coefs = all.coefs; float* sq_tot = all.sq_tot; float* sr_tot = all.sr_tot;
    gto_pair* pair = all.pair; unsigned short* rank = all.rank;
    int b = blockIdx.x, t = threadIdx.x, step = blockDim.x;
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

    int wq = (mq >> 5) + 1, wr = (mr >> 5) + 1;
    gto_row* rowq = (gto_row*)(&all + 1);
    gto_row* rowr = rowq + 52 * wq;
    float* preq = (float*)(rowr + 52 * wr);
    float* kpre = preq + mq;
    float* cpreq = kpre + mq;
    float* prer = cpreq + 2 * mq + 52;
    float* cprer = prer + mr;
    unsigned short* sq16 = (unsigned short*)(cprer + 2 * mr + 52);
    unsigned short* sr16 = sq16 + mq;

    if (t < 9) coefs[t] = coef[((u64)node_class[n] * 3 + p) * 9 + t];
    if (t < 2) all.held[t] = 0u;
    for (int k = t; k < PAIRS; k += step) { pair[k].q = 0.f; pair[k].r = 0.f; }
    for (int k = t; k < 52 * (wq + wr); k += step) rowq[k].bits = 0u;
    for (int k = t; k < 52; k += step) { all.first_q[k] = cq_off[k] - cq_base + k; all.first_r[k] = cr_off[k] - cr_base + k; }
    for (int i = t; i < nh_p; i += step) out[i] = 0.f;
    __syncthreads();
    // Hands without reach add nothing and are left out of the tables.
    for (int k = t; k < mq; k += step) {
        u32 j = idxq[k], str = strq[k], s = same_qr[j];
        float w = rq[j];
        preq[k] = w;
        sq16[k] = (unsigned short)str;
        kpre[k] = (s != SENT) ? w * rr[s] : 0.f;
        if (w != 0.f) {
            int a = (int)c1q[j], c = (int)c2q[j], at = pair_at(a, c);
            pair[at].q = w;
            rank[at] = (unsigned short)str;
            gto_or(&rowq[a * wq + (k >> 5)].bits, 1u << (k & 31));
            gto_or(&rowq[c * wq + (k >> 5)].bits, 1u << (k & 31));
        }
    }
    for (int k = t; k < mr; k += step) {
        u32 j = idxr[k], str = strr[k];
        float w = rr[j];
        prer[k] = w;
        sr16[k] = (unsigned short)str;
        if (w != 0.f) {
            int a = (int)c1r[j], c = (int)c2r[j], at = pair_at(a, c);
            pair[at].r = w;
            rank[at] = (unsigned short)str;
            gto_or(&rowr[a * wr + (k >> 5)].bits, 1u << (k & 31));
            gto_or(&rowr[c * wr + (k >> 5)].bits, 1u << (k & 31));
        }
    }
    __syncthreads();
    // Per card: the running sums over its hands, weakest first, with a zero
    // before them.
    for (int l = t; l < 104; l += step) {
        bool isq = l < 52;
        int c = isq ? l : l - 52, words = isq ? wq : wr;
        gto_row* row = isq ? rowq + c * wq : rowr + c * wr;
        const float* raw = isq ? preq : prer;
        u32 at = isq ? (u32)(cpreq - sh) + all.first_q[c] : (u32)(cprer - sh) + all.first_r[c];
        float acc = 0.f;
        sh[at] = 0.f;
        for (int w = 0; w < words; w++) {
            u32 bits = row[w].bits;
            row[w].sum = 4u * at;
            while (bits != 0u) {
                acc += raw[w * 32 + __ffs(bits) - 1];
                bits &= bits - 1u;
                sh[++at] = acc;
            }
        }
        if (isq) sq_tot[c] = acc;
        else sr_tot[c] = acc;
    }
    __syncthreads();
    // The cards both opponents can hold: another adds nothing to the sums.
    if (t < 52 && sq_tot[t] != 0.f && sr_tot[t] != 0.f) gto_or(&all.held[t >> 5], 1u << (t & 31));
    float* const sums[3] = {preq, kpre, prer};
    const int sizes[3] = {mq, mq, mr};
    gto_scan(sums, sizes, all.chunk_sum);
    float tq_all = mq > 0 ? preq[mq - 1] : 0.f;
    float tr_all = mr > 0 ? prer[mr - 1] : 0.f;
    if (tq_all == 0.f || tr_all == 0.f) return;
    float k_all = kpre[mq - 1];
    u64 act = (u64)gto_same(all.held[1]) << 32 | (u64)gto_same(all.held[0]);
    bool byq = coefs[0] != 0.f || coefs[1] != 0.f || coefs[2] != 0.f || coefs[3] != 0.f || coefs[4] != 0.f || coefs[5] != 0.f;
    bool byr = coefs[0] != 0.f || coefs[3] != 0.f || coefs[6] != 0.f || coefs[1] != 0.f || coefs[4] != 0.f || coefs[7] != 0.f;

    u32 byte_q = (u32)sizeof(gto_shared), row_q = wq * (u32)sizeof(gto_row), row_r = wr * (u32)sizeof(gto_row);
    u32 byte_r = byte_q + 52 * row_q;

    for (int k = t; k < mp; k += step) {
        u32 i = srt_idxp[op + k], s = srt_strp[op + k];
        int a = (int)c1p[i], bb = (int)c2p[i];
        int lbq = lower_bound_u16(sq16, mq, s), ubq = upper_bound_u16(sq16, lbq, mq, s);
        int lbr = lower_bound_u16(sr16, mr, s), ubr = upper_bound_u16(sr16, lbr, mr, s);
        gto_ends eq(lbq, ubq), er(lbr, ubr);
        float T[2][3], K[3], Sa[2][3], Sb[2][3];
        T[0][0] = lbq > 0 ? preq[lbq - 1] : 0.f; T[0][1] = ubq > 0 ? preq[ubq - 1] : 0.f; T[0][2] = tq_all;
        T[1][0] = lbr > 0 ? prer[lbr - 1] : 0.f; T[1][1] = ubr > 0 ? prer[ubr - 1] : 0.f; T[1][2] = tr_all;
        K[0] = lbq > 0 ? kpre[lbq - 1] : 0.f; K[1] = ubq > 0 ? kpre[ubq - 1] : 0.f; K[2] = k_all;
        u32 qa = byte_q + a * row_q, qb = byte_q + bb * row_q, ra = byte_r + a * row_r, rb = byte_r + bb * row_r;
        Sa[0][0] = sum_at(sh, qa, eq.low_word, eq.low_mask); Sa[0][1] = sum_at(sh, qa, eq.tie_word, eq.tie_mask);
        Sb[0][0] = sum_at(sh, qb, eq.low_word, eq.low_mask); Sb[0][1] = sum_at(sh, qb, eq.tie_word, eq.tie_mask);
        Sa[1][0] = sum_at(sh, ra, er.low_word, er.low_mask); Sa[1][1] = sum_at(sh, ra, er.tie_word, er.tie_mask);
        Sb[1][0] = sum_at(sh, rb, er.low_word, er.low_mask); Sb[1][1] = sum_at(sh, rb, er.tie_word, er.tie_mask);
        Sa[0][2] = sq_tot[a]; Sb[0][2] = sq_tot[bb]; Sa[1][2] = sr_tot[a]; Sb[1][2] = sr_tot[bb];
        float dot[9], z[3];
        if (byq && byr) over_cards<true, true>(sh, act, a, bb, s, eq, er, byte_q, byte_r, row_q, row_r, dot, z);
        else if (byq) over_cards<true, false>(sh, act, a, bb, s, eq, er, byte_q, byte_r, row_q, row_r, dot, z);
        else over_cards<false, true>(sh, act, a, bb, s, eq, er, byte_q, byte_r, row_q, row_r, dot, z);
        int ab = pair_at(a, bb);
        u32 kab = rank[ab];
        float qab = pair[ab].q, rab = pair[ab].r, v = 0.f;
        #pragma unroll
        for (int x = 0; x < 3; x++) {
            float px = x == 0 ? (kab < s ? qab : 0.f) : (x == 1 ? (kab <= s ? qab : 0.f) : qab);
            float tx = T[0][x] - Sa[0][x] - Sb[0][x] + px;
            #pragma unroll
            for (int y = 0; y < 3; y++) {
                float cxy = coefs[x * 3 + y];
                if (cxy == 0.f) continue;
                float py = y == 0 ? (kab < s ? rab : 0.f) : (y == 1 ? (kab <= s ? rab : 0.f) : rab);
                float ty = T[1][y] - Sa[1][y] - Sb[1][y] + py;
                int m = x < y ? x : y;
                v += cxy * (tx * ty - dot[x * 3 + y] + K[m] - z[m] + px * py);
            }
        }
        out[i] = v;
    }
}
