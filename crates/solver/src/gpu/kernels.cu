// Level-synchronous vector CFR kernels.
//
// Conventions:
//  - reach0/reach1: densely packed reach vectors; rsrc[p][n] is the physical
//    slot of node n's nearest writing ancestor (see plan.rs).
//  - cfv: counterfactual values for the current traverser p, packed by
//    cfv_slot[n]; only visited nodes have physical storage.
//  - Regret matching mirrors the CPU: sigma = max(r,0)/sum, uniform if sum<=1e-12.
//  - A node has one block of BLOCK threads; hand i is thread i % BLOCK's.
//
// A node is little work and much waiting for the card's memory. So:
//  - What no earlier read decides is asked for together, before the first use:
//    all about the node, several hands' values, the tables of the next step.
//  - Barrier-free paths let idle threads leave early for narrow ranges; any
//    kernel or branch that hits __syncthreads() keeps every thread of the block
//    alive across the barrier and guards only its work.
//  - A thread keeps few registers, so that more blocks run at once: hence
//    `#pragma unroll 1` on the loops over hands, and BLOCKS_AT_ONCE.
//  - The order of a sum decides its last bits. Keep it, and a solve stays the
//    same to the bit.
// (kernels_q.cu, for small numbers, is written the same way.)

typedef unsigned int u32;
typedef unsigned long long u64;

#define SENTINEL 0xFFFFFFFFu
#define BLOCK 128 // as in mod.rs

// At least n blocks of a kernel at once on one multiprocessor: NVIDIA's
// compiler keeps the registers of a thread low enough for it. Turing (sm_75)
// allows at most 1024 threads (8 blocks) per SM, so cap targets below Ampere.
#ifdef __CUDACC_RTC__
#if defined(__CUDA_ARCH__) && __CUDA_ARCH__ >= 800
#define BLOCKS_AT_ONCE(n) __launch_bounds__(BLOCK, n)
#else
#define BLOCKS_AT_ONCE(n) __launch_bounds__(BLOCK, (n) > 8 ? 8 : (n))
#endif
#else
#define BLOCKS_AT_ONCE(n)
#endif

// Four words that travel in one read or write (16-byte aligned).
struct __attribute__((aligned(16))) F4 { float x, y, z, w; };
struct __attribute__((aligned(16))) U4 { u32 x, y, z, w; };

// Initialize the root node's reach with the range weights.
extern "C" __global__ void copy_root(
    const float* __restrict__ w0, const float* __restrict__ w1,
    float* reach0, float* reach1, int nh0, int nh1)
{
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    int stride = gridDim.x * blockDim.x;
    for (int k = i; k < nh0; k += stride) reach0[k] = w0[k];
    for (int k = i; k < nh1; k += stride) reach1[k] = w1[k];
}

// Down sweep, action nodes at one level: write each child's actor-side reach
// (parent reach x current sigma). The non-actor side is not copied; children
// read it via reach_src.
template<int NA>
__device__ __forceinline__ void down_action_impl(
    int na, const u32* __restrict__ child, const u32* __restrict__ rsrc_a,
    const float* __restrict__ regs, // this node's rows, one per action
    long long loff, const float* __restrict__ lock_sigma,
    const float* parent_reach, float* reach_a, int nh_a)
{
    constexpr int UNROLL_A = NA > 0 ? NA : 1;
    if (NA > 0) na = NA;
    u32 cslot[UNROLL_A];
    __shared__ u32 sh_cslot[8];
    bool small = na <= 8;
    if (NA > 0) {
        if (threadIdx.x >= (u32)nh_a) return; // no barrier on this path
        for (int a = 0; a < NA; a++) cslot[a] = rsrc_a[child[a]];
    } else if (small) {
        int a = threadIdx.x;
        if (a < na) sh_cslot[a] = rsrc_a[child[a]];
        __syncthreads();
        if (threadIdx.x >= (u32)nh_a) return;
    } else {
        if (threadIdx.x >= (u32)nh_a) return; // no barrier on this path
    }
    #define CHILD_ROW(a) (reach_a + (u64)(NA > 0 ? cslot[NA > 0 ? a : 0] : small ? sh_cslot[a] : rsrc_a[child[a]]) * nh_a)

    if (loff >= 0) {
        // locked node: play the fixed sigma
        const float* sig = lock_sigma + loff;
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_a; i += BLOCK) {
            float pr = parent_reach[i];
            #pragma unroll UNROLL_A
            for (int a = 0; a < na; a++) CHILD_ROW(a)[i] = pr * sig[a * nh_a + i];
        }
        return;
    }

    float next = threadIdx.x < (u32)nh_a ? parent_reach[threadIdx.x] : 0.f; // the next hand's reach
    #pragma unroll 1
    for (int i = threadIdx.x; i < nh_a; i += BLOCK) {
        // A hand that does not get here (reach 0: most of them, once a solve
        // settles) gets no further, whatever its regrets: leave them unread.
        float pr = next;
        bool here = pr != 0.f;
        next = i + BLOCK < nh_a ? parent_reach[i + BLOCK] : 0.f;
        float rc[UNROLL_A];
        float sum = 0.f;
        #pragma unroll UNROLL_A
        for (int a = 0; a < na; a++) {
            float r = here ? regs[(u64)a * nh_a + i] : 0.f;
            r = r > 0.f ? r : 0.f;
            if (NA > 0) rc[NA > 0 ? a : 0] = r;
            sum += r;
        }
        float uni = pr / (float)na;
        #pragma unroll UNROLL_A
        for (int a = 0; a < na; a++) {
            float r = NA > 0 ? rc[NA > 0 ? a : 0] : here ? regs[(u64)a * nh_a + i] : 0.f;
            CHILD_ROW(a)[i] = sum > 1e-12f ? pr * ((r > 0.f ? r : 0.f) / sum) : uni;
        }
    }
    #undef CHILD_ROW
}

extern "C" __global__ void down_action(
    const u32* __restrict__ nodes, int start, int count,
    const int* __restrict__ node_player,
    const int* __restrict__ node_na,
    const u64* __restrict__ node_data_off,
    const u32* __restrict__ node_children_start,
    const u32* __restrict__ children,
    const u32* __restrict__ rsrc0, const u32* __restrict__ rsrc1,
    const float* __restrict__ regrets0, const float* __restrict__ regrets1,
    const long long* __restrict__ lock_off,
    const float* __restrict__ lock_sigma,
    float* reach0, float* reach1,
    int nh0, int nh1)
{
    if (blockIdx.x >= (u32)count) return;
    u32 n = nodes[start + blockIdx.x];
    const int actor = node_player[n];
    const int na = node_na[n];
    const u32* child = children + node_children_start[n];
    const long long loff = lock_off[n];
    const u64 doff = node_data_off[n];
    const int nh_a = actor == 0 ? nh0 : nh1;
    if (nh_a <= 0) return;
    const u32* rsrc_a = actor == 0 ? rsrc0 : rsrc1;
    float* reach_a = actor == 0 ? reach0 : reach1;
    const float* parent_reach = reach_a + (u64)rsrc_a[n] * nh_a;
    if (na == 1) {
        if (threadIdx.x >= (u32)nh_a) return;
        float* to = reach_a + (u64)rsrc_a[child[0]] * nh_a;
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_a; i += BLOCK)
            to[i] = loff >= 0 ? parent_reach[i] * lock_sigma[loff + i] : parent_reach[i];
        return;
    }
    const float* regs = (actor == 0 ? regrets0 : regrets1) + doff;
    if (na == 2) down_action_impl<2>(na, child, rsrc_a, regs, loff, lock_sigma, parent_reach, reach_a, nh_a);
    else if (na == 3) down_action_impl<3>(na, child, rsrc_a, regs, loff, lock_sigma, parent_reach, reach_a, nh_a);
    else if (na == 4) down_action_impl<4>(na, child, rsrc_a, regs, loff, lock_sigma, parent_reach, reach_a, nh_a);
    else down_action_impl<0>(na, child, rsrc_a, regs, loff, lock_sigma, parent_reach, reach_a, nh_a);
}

// Down sweep, chance edges at one level: child reach = parent reach with
// hands containing the dealt card zeroed (both players).
extern "C" __global__ void down_chance(
    const u32* __restrict__ parents, const u32* __restrict__ childs,
    const u32* __restrict__ cards, int start, int count,
    const u32* __restrict__ rsrc0, const u32* __restrict__ rsrc1,
    const u64* __restrict__ mask0, const u64* __restrict__ mask1,
    float* reach0, float* reach1, int nh0, int nh1)
{
    int e = blockIdx.x;
    if (e >= count || threadIdx.x >= (u32)max(nh0, nh1)) return; // (no barrier here)
    u32 pn = parents[start + e], cn = childs[start + e];
    u64 cm = 1ull << cards[start + e];
    if (nh0 > 0) {
        const float* pr0 = reach0 + (u64)rsrc0[pn] * nh0;
        float* dst0 = reach0 + (u64)rsrc0[cn] * nh0;
        for (int i = threadIdx.x; i < nh0; i += blockDim.x)
            dst0[i] = (mask0[i] & cm) ? 0.f : pr0[i];
    }
    if (nh1 > 0) {
        const float* pr1 = reach1 + (u64)rsrc1[pn] * nh1;
        float* dst1 = reach1 + (u64)rsrc1[cn] * nh1;
        for (int j = threadIdx.x; j < nh1; j += blockDim.x)
            dst1[j] = (mask1[j] & cm) ? 0.f : pr1[j];
    }
}

// Up sweep, fold terminals: cfv[i] = amount * (compatible opponent reach).
extern "C" __global__ void up_fold(
    const u32* __restrict__ nodes, int start, int count, int p,
    const int* __restrict__ node_player,
    const float* __restrict__ node_twin, const float* __restrict__ node_tlose,
    const u32* __restrict__ rsrc0, const u32* __restrict__ rsrc1,
    const float* __restrict__ reach0, const float* __restrict__ reach1,
    const u32* __restrict__ pc1, const u32* __restrict__ pc2,
    const u32* __restrict__ card_off, const u32* __restrict__ card_idx,
    const u32* __restrict__ same_p,
    const u32* __restrict__ cfv_slot, float* cfv,
    int nh_p, int nh_o, int nh_max)
{
    extern __shared__ float ro[]; // the opponent's reach, nh_o entries
    __shared__ float s[52];       // and its sum by card
    __shared__ float parts[BLOCK];
    __shared__ float total;
    const int t = threadIdx.x;
    if (blockIdx.x >= (u32)count) return;
    u32 n = nodes[start + blockIdx.x];
    // no node decides these: a card's list and the first hand's cards
    u32 k = 0, end = 0;
    if (t < 52) {
        k = card_off[t];
        end = card_off[t + 1];
    }
    u32 sc = 0, c1 = 0, c2 = 0;
    if (t < nh_p) {
        sc = same_p[t];
        c1 = pc1[t];
        c2 = pc2[t];
    }
    const float* row = (p == 0 ? reach1 : reach0)
        + (u64)(p == 0 ? rsrc1[n] : rsrc0[n]) * nh_o;
    float amount = node_player[n] == p ? node_tlose[n] : node_twin[n];
    float* cfv_n = cfv + (u64)cfv_slot[n] * nh_max;
    float part = 0.f;
    {
        float r[4];
        #pragma unroll
        for (int h = 0; h < 4; h++) r[h] = t + h * BLOCK < nh_o ? row[t + h * BLOCK] : 0.f;
        #pragma unroll
        for (int h = 0; h < 4; h++) {
            if (t + h * BLOCK < nh_o) ro[t + h * BLOCK] = r[h];
            part += r[h];
        }
    }
    #pragma unroll 1
    for (int j = t + 4 * BLOCK; j < nh_o; j += BLOCK) {
        float r = row[j];
        ro[j] = r;
        part += r;
    }
    parts[t] = part;
    __syncthreads();
    if (t < 32) {
        // the threads' sums in pairs: t and t + 64, t and t + 32, then in the warp
        float x = (parts[t] + parts[t + 64]) + (parts[t + 32] + parts[t + 96]);
        #pragma unroll
        for (int o = 16; o > 0; o >>= 1) x += __shfl_down_sync(0xffffffffu, x, o);
        if (t == 0) total = x;
    }
    // Card lists preserve opponent hand order; all sums use the existing f32 precision.
    // Each card has one writer, so no atomic order noise or contention.
    if (t < 52) {
        float sum = 0.f;
        #pragma unroll 8
        for (; k < end; k++) sum += ro[card_idx[k]];
        s[t] = sum;
    }
    __syncthreads();
    float all = total;
    #pragma unroll 1
    for (int i = t; i < nh_p;) {
        float valid = (all - s[c1] - s[c2]) + (sc != SENTINEL ? ro[sc] : 0.f);
        cfv_n[i] = amount * valid;
        i += BLOCK;
        if (i < nh_p) {
            sc = same_p[i];
            c1 = pc1[i];
            c2 = pc2[i];
        }
    }
}

// Up sweep, showdown terminals: O(m_o + m_p) sorted-order sweep with
// per-card prefix sums for O(1) card-removal corrections, one block per
// terminal. Rank and per-card boundaries are precomputed per river.
//
// Shared memory from the host holds the opponent's reach three times: by hand
// (nh_o words), by strength (m_o words, then their running sum in place) and,
// 2 * m_o words on, by card (the lists of the 52 cards behind each other, 2 * m_o
// words, then their running sums in place).
struct __attribute__((aligned(8))) CardSum { u32 first; float total; };
struct __attribute__((aligned(16))) ShowSums {
    CardSum card[52];       // where a card's list starts (in o_card_pos), and its sum
    float chunk[BLOCK + 1]; // the threads' parts of the sum by strength, then what is before them
    u32 seen[4];            // by warp: whether any of its hands gets here
    U4 at;                  // the node's p_off, p_cnt, cfv_slot and o_off
    F4 pay;                 // what a win, a loss and a tie pay
};

extern "C" __global__ void up_show(
    const u32* __restrict__ nodes, int start, int count,
    const float* __restrict__ node_twin, const float* __restrict__ node_tlose,
    const float* __restrict__ node_ttie,
    const int* __restrict__ node_river_slot,
    const u32* __restrict__ rsrc_o,
    const float* __restrict__ reach_o_buf,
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
    extern __shared__ F4 shraw[];
    __shared__ ShowSums sums;
    if (blockIdx.x >= (u32)count) return;
    float* ro = (float*)shraw;
    const u32 n = nodes[start + blockIdx.x];
    const int t = threadIdx.x, lane = t & 31;
    int m_o, lo_k, hi_k; // the thread's chunk by strength: lo_k to hi_k
    u32 card_base;
    u32 idx[4], pos[4]; // the first four entries it needs of o_idx and o_card_pos
    {
        u32 slot = node_river_slot[n], src = rsrc_o[n];
        F4 pw;
        U4 wh;
        if (t == 0) {
            pw.x = node_twin[n];
            pw.y = node_tlose[n];
            pw.z = node_ttie[n];
            pw.w = 0.f;
            wh.z = cfv_slot[n];
        }
        const float* row = reach_o_buf + (u64)src * nh_o + t;
        const u32* off = o_card_off + slot * 53u;
        float r[4];
        #pragma unroll
        for (int h = 0; h < 4; h++) r[h] = t + h * BLOCK < nh_o ? row[h * BLOCK] : 0.f;
        m_o = o_cnt[slot];
        u32 ob = o_off[slot];
        card_base = off[0];
        u32 first = t < 52 ? off[t] : 0;
        if (t == 0) {
            wh.x = p_off[slot];
            wh.y = p_cnt[slot];
            wh.w = ob;
            sums.pay = pw;
        }
        int chunk = (m_o + BLOCK - 1) / BLOCK;
        lo_k = t * chunk;
        hi_k = min(lo_k + chunk, m_o);
        {
            const u32* from = o_idx + (ob + lo_k);
            #pragma unroll
            for (int h = 0; h < 4; h++) idx[h] = lo_k + h < hi_k ? from[h] : 0u;
        }
        if (t < 52) sums.card[t].first = first;
        if (t == 0) sums.at = wh;
        bool zero = true;
        #pragma unroll
        for (int h = 0; h < 4; h++) {
            if (t + h * BLOCK < nh_o) ro[t + h * BLOCK] = r[h];
            zero &= r[h] == 0.f;
        }
        #pragma unroll 1
        for (int j = 4 * BLOCK; t + j < nh_o; j += BLOCK) {
            float x = row[j];
            ro[t + j] = x;
            zero &= x == 0.f;
        }
        bool none = __all_sync(0xffffffffu, zero);
        if (lane == 0) sums.seen[t >> 5] = none ? 0u : 1u;
        {
            const u32* cp = o_card_pos + (card_base + t);
            #pragma unroll
            for (int h = 0; h < 4; h++) pos[h] = t + h * BLOCK < 2 * m_o ? cp[h * BLOCK] : 0u;
        }
    }
    __syncthreads();

    float* by_rank = ro + nh_o;
    float* by_card = by_rank + 2 * m_o;
    {
        // zero my full cfv span (hands missing from this river's sorted list stay 0)
        float* cfv_n = cfv + (u64)sums.at.z * nh_max;
        #pragma unroll 1
        for (int i = t; i < nh_p; i += BLOCK) cfv_n[i] = 0.f;
        if ((sums.seen[0] | sums.seen[1] | sums.seen[2] | sums.seen[3]) == 0u) return; // uniform: the opponent never gets here
        float acc = 0.f;
        #pragma unroll
        for (int h = 0; h < 4; h++)
            if (lo_k + h < hi_k) {
                float r = ro[idx[h]];
                by_rank[lo_k + h] = r;
                acc += r;
            }
        #pragma unroll 1
        for (int k = lo_k + 4; k < hi_k; k++) {
            float r = ro[o_idx[sums.at.w + k]];
            by_rank[k] = r;
            acc += r;
        }
        sums.chunk[t + 1] = acc;
    }
    __syncthreads();
    #pragma unroll
    for (int h = 0; h < 4; h++)
        if (t + h * BLOCK < 2 * m_o) by_card[t + h * BLOCK] = by_rank[pos[h]];
    #pragma unroll 1
    for (int j = t + 4 * BLOCK; j < 2 * m_o; j += 2 * BLOCK) {
        const u32* cp = o_card_pos + (card_base + j);
        bool two = j + BLOCK < 2 * m_o;
        u32 q0 = cp[0], q1 = two ? cp[BLOCK] : 0u;
        by_card[j] = by_rank[q0];
        if (two) by_card[j + BLOCK] = by_rank[q1];
    }
    // the first hand's tables, on their way while the sums are made
    const int m_p = sums.at.y;
    const u32 pb = sums.at.x;
    bool more = t < m_p;
    u32 hand = more ? p_idx[pb + t] : 0u;
    u32 rank = more ? p_rank_bounds[pb + t] : 0u;
    u32 card = more ? p_card_bounds[pb + t] : 0u;
    if (t < 32) {
        // what is before each chunk: a running sum over BLOCK chunks, four a lane
        int base4 = lane * 4 + 1;
        float v0 = sums.chunk[base4];
        float v1 = v0 + sums.chunk[base4 + 1];
        float v2 = v1 + sums.chunk[base4 + 2];
        float v3 = v2 + sums.chunk[base4 + 3];
        float w = v3;
        #pragma unroll
        for (int o = 1; o < 32; o <<= 1) {
            float other = __shfl_up_sync(0xffffffffu, w, o);
            if (lane >= o) w += other;
        }
        float prev = __shfl_up_sync(0xffffffffu, w, 1);
        if (lane == 0) {
            prev = 0.f;
            sums.chunk[0] = 0.f;
        }
        sums.chunk[base4]     = prev + v0;
        sums.chunk[base4 + 1] = prev + v1;
        sums.chunk[base4 + 2] = prev + v2;
        sums.chunk[base4 + 3] = prev + v3;
    }
    __syncthreads();

    u32 cards = more ? (pc1[hand] | (pc2[hand] << 8)) : 0u;
    {
        float base = sums.chunk[t], acc = 0.f;
        #pragma unroll 1
        for (int k = lo_k; k < hi_k; k++) {
            acc += by_rank[k];
            by_rank[k] = acc + base;
        }
    }
    const u32 lists = nh_o + 2 * m_o - card_base; // ro[lists + i]: entry i of o_card_pos
    if (t < 52) {
        // a card's running sum, four words at a time where they are aligned
        float* x = ro + (lists + sums.card[t].first);
        float* end = t < 51 ? ro + (lists + sums.card[t + 1].first) : by_card + 2 * m_o;
        float acc = 0.f;
        #pragma unroll 1
        for (; x < end && ((u64)x & 15); x++) {
            acc += *x;
            *x = acc;
        }
        #pragma unroll 1
        for (; x + 4 <= end; x += 4) {
            F4 q = *(const F4*)x;
            q.x = acc + q.x;
            q.y = q.x + q.y;
            q.z = q.y + q.z;
            q.w = q.z + q.w;
            acc = q.w;
            *(F4*)x = q;
        }
        #pragma unroll 1
        for (; x < end; x++) {
            acc += *x;
            *x = acc;
        }
        sums.card[t].total = acc;
    }
    __syncthreads();

    const float total = m_o > 0 ? by_rank[m_o - 1] : 0.f;
    #pragma unroll 1
    for (int k = t; k < m_p; k += BLOCK) {
        if (k != t) {
            hand = p_idx[pb + k];
            rank = p_rank_bounds[pb + k];
            card = p_card_bounds[pb + k];
            cards = pc1[hand] | (pc2[hand] << 8);
        }
        // the opponent's reach below and above the hand: first with one of
        // its two cards, then all of it less that
        float lower, higher, tot_c;
        {
            CardSum c = sums.card[cards & 0xffu];
            u32 at = lists + c.first, l = card & 0xffu, u = (card >> 8) & 0xffu;
            lower = l > 0 ? ro[at + l - 1] : 0.f;
            higher = c.total - (u > 0 ? ro[at + u - 1] : 0.f);
            tot_c = c.total;
        }
        {
            CardSum c = sums.card[cards >> 8];
            u32 at = lists + c.first, l = (card >> 16) & 0xffu, u = card >> 24;
            float low2 = l > 0 ? ro[at + l - 1] : 0.f;
            float high2 = c.total - (u > 0 ? ro[at + u - 1] : 0.f);
            lower += low2;
            higher += high2;
            tot_c += c.total;
        }
        {
            u32 l = rank & 0xffffu, u = rank >> 16;
            float low = l > 0 ? by_rank[l - 1] : 0.f;
            float high = total - (u > 0 ? by_rank[u - 1] : 0.f);
            lower = low - lower;
            higher = high - higher;
        }
        const F4 pw = sums.pay;
        float v = pw.x * lower + pw.y * higher;
        if (pw.z != 0.f) {
            u32 sc = same_p[hand];
            float same_r = sc != SENTINEL ? ro[sc] : 0.f;
            float valid = total - tot_c + same_r;
            float tied = valid - lower - higher;
            v = v + pw.z * tied;
        }
        cfv[(u64)sums.at.z * nh_max + hand] = v;
    }
}

// Up sweep, chance nodes: cfv = (1/divisor) * sum over valid cards of the
// orbit-representative child's cfv, gathered through the suit-permutation
// hand table (identity for the representative itself), skipping hands that
// contain the dealt card. Mirrors the CPU chance_node merge exactly.
//
// Every hand walks the same cards. So the block looks a card's child up once,
// and a thread walks the cards once for up to four of its hands. The value of
// a hand that holds the card is read too and left out of the sum: without a
// branch the reads for several cards overlap. The table holds offsets, no
// addresses: of an address read back from it the compiler cannot tell which
// memory it is in, and such reads are slow on AMD cards.
struct __attribute__((aligned(16))) DealtCard {
    u64 from;   // where the child's values start in cfv, in bytes
    u32 lo, hi; // the card's bit, as in the hand masks
};

// HANDS hands of a thread, from hand `first`; SWAPS: some card has a permutation.
template<int HANDS, bool SWAPS>
__device__ __forceinline__ void up_chance_sum(
    const DealtCard* __restrict__ deal, const u32* __restrict__ swap, int cards,
    const u64* __restrict__ mask_p, const u32* __restrict__ hand_perm_p,
    float inv, const float* cfv, float* cfv_n, int first, int nh_p)
{
    int hand[HANDS];
    u32 lo[HANDS], hi[HANDS];
    float acc[HANDS];
    #pragma unroll
    for (int h = 0; h < HANDS; h++) {
        int i = first + h * BLOCK;
        hand[h] = i < nh_p ? i : nh_p - 1; // (a thread with fewer hands walks the last one again)
        u64 m = mask_p[hand[h]];
        lo[h] = (u32)m;
        hi[h] = (u32)(m >> 32);
        acc[h] = 0.f;
    }
    #pragma unroll 4
    for (int t = 0; t < cards; t++) {
        const float* from = (const float*)((const char*)cfv + deal[t].from);
        u32 cl = deal[t].lo, ch = deal[t].hi;
        const u32* sw = SWAPS ? (const u32*)((const char*)hand_perm_p + swap[t]) : 0;
        #pragma unroll
        for (int h = 0; h < HANDS; h++) {
            float with = acc[h] + from[SWAPS ? sw[hand[h]] : (u32)hand[h]];
            acc[h] = ((lo[h] & cl) | (hi[h] & ch)) ? acc[h] : with;
        }
    }
    #pragma unroll
    for (int h = 0; h < HANDS; h++) {
        int i = first + h * BLOCK;
        if (i < nh_p) cfv_n[i] = acc[h] * inv;
    }
}

template<bool SWAPS>
__device__ __forceinline__ void up_chance_node(
    const DealtCard* __restrict__ deal, const u32* __restrict__ swap, int cards,
    const u64* __restrict__ mask_p, const u32* __restrict__ hand_perm_p,
    float inv, const float* cfv, float* cfv_n, int nh_p)
{
    for (int first = threadIdx.x; first < nh_p; first += 4 * BLOCK) {
        // the most hands a thread of this warp has, so that the warp stays together
        int hands = (nh_p - (first & ~31) + BLOCK - 1) / BLOCK;
        if (hands >= 4) up_chance_sum<4, SWAPS>(deal, swap, cards, mask_p, hand_perm_p, inv, cfv, cfv_n, first, nh_p);
        else if (hands == 3) up_chance_sum<3, SWAPS>(deal, swap, cards, mask_p, hand_perm_p, inv, cfv, cfv_n, first, nh_p);
        else if (hands == 2) up_chance_sum<2, SWAPS>(deal, swap, cards, mask_p, hand_perm_p, inv, cfv, cfv_n, first, nh_p);
        else up_chance_sum<1, SWAPS>(deal, swap, cards, mask_p, hand_perm_p, inv, cfv, cfv_n, first, nh_p);
    }
}

extern "C" __global__ void up_chance(
    const u32* __restrict__ nodes, int start, int count,
    const u32* __restrict__ cc_start, const u32* __restrict__ cc_count,
    const u32* __restrict__ cc_card, const u32* __restrict__ cc_child,
    const u32* __restrict__ cc_perm,
    const float* __restrict__ node_cdiv,
    const u64* __restrict__ mask_p,
    const u32* __restrict__ hand_perm_p, // perm k at [k*nh_p, (k+1)*nh_p)
    const u32* __restrict__ cfv_slot, float* cfv, int nh_p, int nh_max)
{
    __shared__ DealtCard deal[52];
    __shared__ u32 swap[52]; // where the card's permutation starts in hand_perm_p, in bytes
    __shared__ u32 warp_swaps[4];
    int b = blockIdx.x;
    if (b >= count) return;
    u32 n = nodes[start + b];
    u32 t0 = cc_start[n];
    int cards = (int)cc_count[n];
    float inv = node_cdiv[n];
    float* cfv_n = cfv + (u64)cfv_slot[n] * nh_max;
    int t = threadIdx.x;
    bool has_perm = false;
    if (t < cards) {
        u64 cm = 1ull << cc_card[t0 + t];
        u32 k = cc_perm[t0 + t];
        DealtCard d;
        d.from = (u64)cfv_slot[cc_child[t0 + t]] * nh_max * sizeof(float);
        d.lo = (u32)cm;
        d.hi = (u32)(cm >> 32);
        deal[t] = d;
        swap[t] = k * nh_p * sizeof(u32); // (perm 0 is the identity)
        has_perm = k != 0;
    }
    bool no_perm = __all_sync(0xffffffffu, !has_perm);
    if ((t & 31) == 0) warp_swaps[t >> 5] = no_perm ? 0u : 1u;
    __syncthreads();
    if (warp_swaps[0] | warp_swaps[1] | warp_swaps[2] | warp_swaps[3])
        up_chance_node<true>(deal, swap, cards, mask_p, hand_perm_p, inv, cfv, cfv_n, nh_p);
    else
        up_chance_node<false>(deal, swap, cards, mask_p, hand_perm_p, inv, cfv, cfv_n, nh_p);
}

// Up sweep, action nodes: traverser nodes combine children with the current
// sigma and apply the DCFR/CFR+ update; opponent nodes sum children.

struct FoldDirectState {
    const float* ro;
    const float* s;
    const float* row;
    float total, amount;
    const u32* pc1;
    const u32* pc2;
    const u32* same;
};
__device__ __forceinline__ float fold_direct_value(const FoldDirectState& f, int i){
    const u32 sc=f.same[i];
    const float same=sc!=SENTINEL?f.ro[sc]:0.f;
    const float valid=(f.total-f.s[f.pc1[i]]-f.s[f.pc2[i]])+same;
    return __fmul_rn(f.amount,valid);
}
template<int FOLD>
__device__ __forceinline__ float fold_at(const FoldDirectState& f, int i){
    if(FOLD==1)return f.row[i];
    return fold_direct_value(f,i);
}
template<int FOLD>
__device__ __forceinline__ FoldDirectState prepare_fold_direct(
    u32 child,int p,const int* node_player,const float* twin,const float* lose,
    const u32* rsrc_o,const float* reach_o,
    const u32* pc1,const u32* pc2,const u32* card_off,const u32* card_idx,
    const u32* same,int nh_p,int nh_o)
{
    extern __shared__ float work[];
    __shared__ float sums[52],parts[BLOCK],total;
    float* ro=work;
    const int t=threadIdx.x;
    const float* input=reach_o+(u64)rsrc_o[child]*nh_o;
    float partial=0.f;
    #pragma unroll 1
    for(int j=t;j<nh_o;j+=BLOCK){
        float x=input[j]; ro[j]=x;
        partial=partial+x;
    }
    parts[t]=partial;
    __syncthreads();
    if(t<52){
        float acc=0.f;
        const u32 begin=card_off[t],end=card_off[t+1];
        #pragma unroll 8
        for(u32 i=begin;i<end;i++) acc+=ro[card_idx[i]];
        sums[t]=acc;
    } else if(t>=64 && t<96) {
        const int j=t&31;
        float v=(parts[j]+parts[j+64])+(parts[j+32]+parts[j+96]);
        #pragma unroll
        for(int d=16;d>0;d>>=1)v+=__shfl_down_sync(0xffffffffu,v,d);
        if(j==0)total=v;
    }
    __syncthreads();
    FoldDirectState f={ro,sums,work+nh_o,total,node_player[child]==p?lose[child]:twin[child],pc1,pc2,same};
    if(FOLD==1){
        for(int i=t;i<nh_p;i+=BLOCK)work[nh_o+i]=fold_direct_value(f,i);
        __syncthreads();
    }
    return f;
}

template<int NA,int FOLD=0>
__device__ __forceinline__ void up_action_impl(
    int na, bool own, const u32* __restrict__ child,
    float* reg, float* strat, // this node's rows, one per action
    const float* __restrict__ reach,
    long long loff, const float* __restrict__ lock_sigma,
    const u32* __restrict__ cfv_slot, float* cfv, float* cfv_n,
    float pos, float neg, float ds, int nh_p, int nh_max, const FoldDirectState& fold=FoldDirectState{})
{
    constexpr int UNROLL_A = NA > 0 ? NA : 1;
    if (NA > 0) na = NA;
    u32 cslot[UNROLL_A];
    __shared__ u32 sh_cslot[8];
    bool small = na <= 8;
    if (NA > 0) {
        if (threadIdx.x >= (u32)nh_p) return; // no barrier on this path
        for (int a = 0; a < NA; a++) cslot[a] = cfv_slot[child[a]];
    } else if (small) {
        int a = threadIdx.x;
        if (a < na) sh_cslot[a] = cfv_slot[child[a]];
        __syncthreads();
        if (threadIdx.x >= (u32)nh_p) return;
    } else {
        if (threadIdx.x >= (u32)nh_p) return; // no barrier on this path
    }
    #define CHILD_ROW(a) (cfv + (u64)(NA > 0 ? cslot[NA > 0 ? a : 0] : small ? sh_cslot[a] : cfv_slot[child[a]]) * nh_max)
    #define CHILD_VALUE(a,i) (FOLD && (a)==0 ? fold_at<FOLD>(fold,i) : CHILD_ROW(a)[i])

    if (!own) {
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_p; i += BLOCK) {
            float acc = 0.f;
            #pragma unroll UNROLL_A
            for (int a = 0; a < na; a++) acc += CHILD_VALUE(a,i);
            cfv_n[i] = acc;
        }
        return;
    }
    if (loff >= 0) {
        // locked: fixed sigma, no regret/strategy update
        const float* sig = lock_sigma + loff;
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_p; i += BLOCK) {
            float out = 0.f;
            #pragma unroll UNROLL_A
            for (int a = 0; a < na; a++) out += sig[a * nh_p + i] * CHILD_VALUE(a,i);
            cfv_n[i] = out;
        }
        return;
    }
    float uni = 1.f / (float)na;
    if (NA > 0) {
        // All of a hand's reads come first and its writes last: for all the
        // compiler knows a write changes what is read next, and each read
        // would wait for the one before.
        float rc[UNROLL_A], sc[UNROLL_A], vc[UNROLL_A];
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_p; i += BLOCK) {
            for (int a = 0; a < NA; a++) rc[a] = reg[(u64)a * nh_p + i];
            for (int a = 0; a < NA; a++) sc[a] = strat[(u64)a * nh_p + i];
            for (int a = 0; a < NA; a++) vc[a] = CHILD_VALUE(a,i);
            float r_i = reach[i];
            float sum = 0.f;
            for (int a = 0; a < NA; a++) sum += rc[a] > 0.f ? rc[a] : 0.f;
            float out = 0.f;
            for (int a = 0; a < NA; a++) {
                float sig = sum > 1e-12f ? (rc[a] > 0.f ? rc[a] : 0.f) / sum : uni;
                out += sig * vc[a];
                sc[a] = sc[a] * ds + r_i * sig;
            }
            for (int a = 0; a < NA; a++) strat[(u64)a * nh_p + i] = sc[a];
            for (int a = 0; a < NA; a++) {
                float d = rc[a] > 0.f ? pos : neg;
                reg[(u64)a * nh_p + i] = rc[a] * d + (vc[a] - out);
            }
            cfv_n[i] = out;
        }
    } else {
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_p; i += BLOCK) {
            float sum = 0.f;
            #pragma unroll 1
            for (int a = 0; a < na; a++) {
                float r = reg[(u64)a * nh_p + i];
                sum += r > 0.f ? r : 0.f;
            }
            float r_i = reach[i];
            float out = 0.f;
            #pragma unroll 1
            for (int a = 0; a < na; a++) {
                u64 idx = (u64)a * nh_p + i;
                float r = reg[idx], v = CHILD_VALUE(a,i);
                float sig = sum > 1e-12f ? (r > 0.f ? r : 0.f) / sum : uni;
                out += sig * v;
                strat[idx] = strat[idx] * ds + r_i * sig;
            }
            #pragma unroll 1
            for (int a = 0; a < na; a++) {
                u64 idx = (u64)a * nh_p + i;
                float r = reg[idx], v = CHILD_VALUE(a,i);
                float d = r > 0.f ? pos : neg;
                reg[idx] = r * d + (v - out);
            }
            cfv_n[i] = out;
        }
    }
    #undef CHILD_VALUE
    #undef CHILD_ROW
}

extern "C" __global__ BLOCKS_AT_ONCE(12) void up_action(
    const u32* __restrict__ nodes, int start, int count, int p,
    const int* __restrict__ node_player, const int* __restrict__ node_na,
    const u64* __restrict__ node_data_off,
    const u32* __restrict__ node_children_start,
    const u32* __restrict__ children,
    float* regrets_p, float* strat_p,
    const u32* __restrict__ rsrc_p,
    const float* __restrict__ reach_p_buf,
    const long long* __restrict__ lock_off,
    const float* __restrict__ lock_sigma,
    const u32* __restrict__ cfv_slot, float* cfv,
    const float* __restrict__ disc, // [pos, neg, strat] — device-resident so
                                    // captured graphs stay iteration-invariant
    int nh_p, int nh_max)
{
    if (blockIdx.x >= (u32)count) return;
    u32 n = nodes[start + blockIdx.x];
    const int na = node_na[n];
    const bool own = node_player[n] == p;
    const u32* child = children + node_children_start[n];
    const long long loff = lock_off[n];
    const u64 doff = node_data_off[n];
    const float* reach = reach_p_buf + (u64)rsrc_p[n] * nh_p;
    float* cfv_n = cfv + (u64)cfv_slot[n] * nh_max;
    const float pos = disc[0], neg = disc[1], ds = disc[2];
    if (na == 1) {
        if (threadIdx.x >= (u32)nh_p) return;
        const float* v = cfv + (u64)cfv_slot[child[0]] * nh_max;
        const bool locked = own && loff >= 0;
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_p; i += BLOCK) cfv_n[i] = locked ? lock_sigma[loff + i] * v[i] : v[i];
        return;
    }
    // Compile-time common action counts keep working arrays in registers.
    // The generic implementation retains arbitrary action-menu support.
    float* reg = own ? regrets_p + doff : 0;
    float* strat = own ? strat_p + doff : 0;
    if (na == 2) up_action_impl<2>(na, own, child, reg, strat, reach, loff, lock_sigma, cfv_slot, cfv, cfv_n, pos, neg, ds, nh_p, nh_max);
    else if (na == 3) up_action_impl<3>(na, own, child, reg, strat, reach, loff, lock_sigma, cfv_slot, cfv, cfv_n, pos, neg, ds, nh_p, nh_max);
    else if (na == 4) up_action_impl<4>(na, own, child, reg, strat, reach, loff, lock_sigma, cfv_slot, cfv, cfv_n, pos, neg, ds, nh_p, nh_max);
    else up_action_impl<0>(na, own, child, reg, strat, reach, loff, lock_sigma, cfv_slot, cfv, cfv_n, pos, neg, ds, nh_p, nh_max);
}

extern "C" __global__ BLOCKS_AT_ONCE(4) void up_action_fold1(
    const u32* __restrict__ nodes, int start, int count, int p,
    const int* __restrict__ node_player, const int* __restrict__ node_na,
    const u64* __restrict__ node_data_off,
    const u32* __restrict__ node_children_start,
    const u32* __restrict__ children,
    float* regrets_p, float* strat_p,
    const u32* __restrict__ rsrc_p,
    const float* __restrict__ reach_p_buf,
    const long long* __restrict__ lock_off,
    const float* __restrict__ lock_sigma,
    const u32* __restrict__ cfv_slot, float* cfv,
    const float* __restrict__ disc, // [pos, neg, strat] — device-resident so
                                    // captured graphs stay iteration-invariant
    int nh_p, int nh_max,
    const float* __restrict__ twin,const float* __restrict__ lose,
    const u32* __restrict__ rsrc_o,const float* __restrict__ reach_o,
    const u32* __restrict__ pc1,const u32* __restrict__ pc2,
    const u32* __restrict__ card_off,const u32* __restrict__ card_idx,
    const u32* __restrict__ same,int nh_o)
{
    constexpr int FOLD=1;

    if (blockIdx.x >= (u32)count) return;
    u32 n = nodes[start + blockIdx.x];
    const int na = node_na[n];
    const bool own = node_player[n] == p;
    const u32* child = children + node_children_start[n];
    const FoldDirectState fold=prepare_fold_direct<FOLD>(child[0],p,node_player,twin,lose,rsrc_o,reach_o,pc1,pc2,card_off,card_idx,same,nh_p,nh_o);
    const long long loff = lock_off[n];
    const u64 doff = node_data_off[n];
    const float* reach = reach_p_buf + (u64)rsrc_p[n] * nh_p;
    float* cfv_n = cfv + (u64)cfv_slot[n] * nh_max;
    const float pos = disc[0], neg = disc[1], ds = disc[2];
    if (na == 1) {
        if (threadIdx.x >= (u32)nh_p) return;
        const float* v = cfv + (u64)cfv_slot[child[0]] * nh_max;
        const bool locked = own && loff >= 0;
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_p; i += BLOCK) cfv_n[i] = locked ? lock_sigma[loff + i] * v[i] : v[i];
        return;
    }
    // Compile-time common action counts keep working arrays in registers.
    // The generic implementation retains arbitrary action-menu support.
    float* reg = own ? regrets_p + doff : 0;
    float* strat = own ? strat_p + doff : 0;
    if (na == 2) up_action_impl<2,FOLD>(na, own, child, reg, strat, reach, loff, lock_sigma, cfv_slot, cfv, cfv_n, pos, neg, ds, nh_p, nh_max, fold);
    else if (na == 3) up_action_impl<3,FOLD>(na, own, child, reg, strat, reach, loff, lock_sigma, cfv_slot, cfv, cfv_n, pos, neg, ds, nh_p, nh_max, fold);
    else if (na == 4) up_action_impl<4,FOLD>(na, own, child, reg, strat, reach, loff, lock_sigma, cfv_slot, cfv, cfv_n, pos, neg, ds, nh_p, nh_max, fold);
    else up_action_impl<0,FOLD>(na, own, child, reg, strat, reach, loff, lock_sigma, cfv_slot, cfv, cfv_n, pos, neg, ds, nh_p, nh_max, fold);

}

extern "C" __global__ BLOCKS_AT_ONCE(4) void up_action_fold2(
    const u32* __restrict__ nodes, int start, int count, int p,
    const int* __restrict__ node_player, const int* __restrict__ node_na,
    const u64* __restrict__ node_data_off,
    const u32* __restrict__ node_children_start,
    const u32* __restrict__ children,
    float* regrets_p, float* strat_p,
    const u32* __restrict__ rsrc_p,
    const float* __restrict__ reach_p_buf,
    const long long* __restrict__ lock_off,
    const float* __restrict__ lock_sigma,
    const u32* __restrict__ cfv_slot, float* cfv,
    const float* __restrict__ disc, // [pos, neg, strat] — device-resident so
                                    // captured graphs stay iteration-invariant
    int nh_p, int nh_max,
    const float* __restrict__ twin,const float* __restrict__ lose,
    const u32* __restrict__ rsrc_o,const float* __restrict__ reach_o,
    const u32* __restrict__ pc1,const u32* __restrict__ pc2,
    const u32* __restrict__ card_off,const u32* __restrict__ card_idx,
    const u32* __restrict__ same,int nh_o)
{
    constexpr int FOLD=2;

    if (blockIdx.x >= (u32)count) return;
    u32 n = nodes[start + blockIdx.x];
    const int na = node_na[n];
    const bool own = node_player[n] == p;
    const u32* child = children + node_children_start[n];
    const FoldDirectState fold=prepare_fold_direct<FOLD>(child[0],p,node_player,twin,lose,rsrc_o,reach_o,pc1,pc2,card_off,card_idx,same,nh_p,nh_o);
    const long long loff = lock_off[n];
    const u64 doff = node_data_off[n];
    const float* reach = reach_p_buf + (u64)rsrc_p[n] * nh_p;
    float* cfv_n = cfv + (u64)cfv_slot[n] * nh_max;
    const float pos = disc[0], neg = disc[1], ds = disc[2];
    if (na == 1) {
        if (threadIdx.x >= (u32)nh_p) return;
        const float* v = cfv + (u64)cfv_slot[child[0]] * nh_max;
        const bool locked = own && loff >= 0;
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_p; i += BLOCK) cfv_n[i] = locked ? lock_sigma[loff + i] * v[i] : v[i];
        return;
    }
    // Compile-time common action counts keep working arrays in registers.
    // The generic implementation retains arbitrary action-menu support.
    float* reg = own ? regrets_p + doff : 0;
    float* strat = own ? strat_p + doff : 0;
    if (na == 2) up_action_impl<2,FOLD>(na, own, child, reg, strat, reach, loff, lock_sigma, cfv_slot, cfv, cfv_n, pos, neg, ds, nh_p, nh_max, fold);
    else if (na == 3) up_action_impl<3,FOLD>(na, own, child, reg, strat, reach, loff, lock_sigma, cfv_slot, cfv, cfv_n, pos, neg, ds, nh_p, nh_max, fold);
    else if (na == 4) up_action_impl<4,FOLD>(na, own, child, reg, strat, reach, loff, lock_sigma, cfv_slot, cfv, cfv_n, pos, neg, ds, nh_p, nh_max, fold);
    else up_action_impl<0,FOLD>(na, own, child, reg, strat, reach, loff, lock_sigma, cfv_slot, cfv, cfv_n, pos, neg, ds, nh_p, nh_max, fold);

}

// Copy the first n floats (used to extract the root cfv span).
extern "C" __global__ void copy_span(const float* __restrict__ src, float* dst, int n)
{
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    int stride = gridDim.x * blockDim.x;
    for (int k = i; k < n; k += stride) dst[k] = src[k];
}

// Evaluation up sweep for action nodes (no updates). mode 0: traverser plays
// a best response (max over children; locked nodes are constraints). mode 1:
// traverser plays the average strategy (normalized cumulative strategy).
// Opponent nodes sum children (their average sigma was folded into reach on
// the way down).
template<int NA>
__device__ __forceinline__ void up_action_eval_impl(
    int na, bool own, int mode, const u32* __restrict__ child,
    const float* __restrict__ strat, // this node's rows, one per action
    long long loff, const float* __restrict__ lock_sigma,
    const u32* __restrict__ cfv_slot, float* cfv, float* cfv_n,
    int nh_p, int nh_max)
{
    constexpr int UNROLL_A = NA > 0 ? NA : 1;
    if (NA > 0) na = NA;
    u32 cslot[UNROLL_A];
    __shared__ u32 sh_cslot[8];
    bool small = na <= 8;
    if (NA > 0) {
        if (threadIdx.x >= (u32)nh_p) return; // no barrier on this path
        for (int a = 0; a < NA; a++) cslot[a] = cfv_slot[child[a]];
    } else if (small) {
        int a = threadIdx.x;
        if (a < na) sh_cslot[a] = cfv_slot[child[a]];
        __syncthreads();
        if (threadIdx.x >= (u32)nh_p) return;
    } else {
        if (threadIdx.x >= (u32)nh_p) return; // no barrier on this path
    }
    #define CHILD_ROW(a) (cfv + (u64)(NA > 0 ? cslot[NA > 0 ? a : 0] : small ? sh_cslot[a] : cfv_slot[child[a]]) * nh_max)

    if (!own) {
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_p; i += BLOCK) {
            float acc = 0.f;
            #pragma unroll UNROLL_A
            for (int a = 0; a < na; a++) acc += CHILD_ROW(a)[i];
            cfv_n[i] = acc;
        }
        return;
    }
    // A running least-exploitable fit (loff == -2) is the lock it will
    // become: its average strategy, fixed for the best responder too.
    if (loff == -2) mode = 1;
    if (loff >= 0) {
        // locked: fixed sigma in both modes (the best responder cannot
        // deviate at locked nodes)
        const float* sig = lock_sigma + loff;
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_p; i += BLOCK) {
            float out = 0.f;
            #pragma unroll UNROLL_A
            for (int a = 0; a < na; a++) out += sig[a * nh_p + i] * CHILD_ROW(a)[i];
            cfv_n[i] = out;
        }
        return;
    }
    if (mode == 0) {
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_p; i += BLOCK) {
            float best = CHILD_ROW(0)[i];
            #pragma unroll UNROLL_A
            for (int a = 1; a < na; a++) {
                float v = CHILD_ROW(a)[i];
                if (v > best) best = v;
            }
            cfv_n[i] = best;
        }
        return;
    }
    float uni = 1.f / (float)na;
    #pragma unroll 1
    for (int i = threadIdx.x; i < nh_p; i += BLOCK) {
        float sum = 0.f;
        #pragma unroll UNROLL_A
        for (int a = 0; a < na; a++) {
            float s = strat[(u64)a * nh_p + i];
            sum += s > 0.f ? s : 0.f;
        }
        float out = 0.f;
        #pragma unroll UNROLL_A
        for (int a = 0; a < na; a++) {
            float s = strat[(u64)a * nh_p + i];
            float sig = sum > 1e-12f ? (s > 0.f ? s : 0.f) / sum : uni;
            out += sig * CHILD_ROW(a)[i];
        }
        cfv_n[i] = out;
    }
    #undef CHILD_ROW
}

extern "C" __global__ void up_action_eval(
    const u32* __restrict__ nodes, int start, int count, int p, int mode,
    const int* __restrict__ node_player, const int* __restrict__ node_na,
    const u64* __restrict__ node_data_off,
    const u32* __restrict__ node_children_start,
    const u32* __restrict__ children,
    const float* __restrict__ strat_p,
    const long long* __restrict__ lock_off,
    const float* __restrict__ lock_sigma,
    const u32* __restrict__ cfv_slot, float* cfv,
    int nh_p, int nh_max)
{
    if (blockIdx.x >= (u32)count) return;
    u32 n = nodes[start + blockIdx.x];
    const int na = node_na[n];
    const bool own = node_player[n] == p;
    const u32* child = children + node_children_start[n];
    const long long loff = lock_off[n];
    const u64 doff = node_data_off[n];
    float* cfv_n = cfv + (u64)cfv_slot[n] * nh_max;
    if (na == 1) {
        if (threadIdx.x >= (u32)nh_p) return;
        const float* v = cfv + (u64)cfv_slot[child[0]] * nh_max;
        const bool locked = own && loff >= 0;
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_p; i += BLOCK) cfv_n[i] = locked ? lock_sigma[loff + i] * v[i] : v[i];
        return;
    }
    const float* strat = own ? strat_p + doff : 0;
    if (na == 2) up_action_eval_impl<2>(na, own, mode, child, strat, loff, lock_sigma, cfv_slot, cfv, cfv_n, nh_p, nh_max);
    else if (na == 3) up_action_eval_impl<3>(na, own, mode, child, strat, loff, lock_sigma, cfv_slot, cfv, cfv_n, nh_p, nh_max);
    else if (na == 4) up_action_eval_impl<4>(na, own, mode, child, strat, loff, lock_sigma, cfv_slot, cfv, cfv_n, nh_p, nh_max);
    else up_action_eval_impl<0>(na, own, mode, child, strat, loff, lock_sigma, cfv_slot, cfv, cfv_n, nh_p, nh_max);
}

// ---------------------------------------------------------------------------
// Least-exploitable fits (see fit.rs). Each fit owns FIT_STRIDE floats:
//   [0,8) target | [8,16) bounty | [16,24) push | [24,32) frequency sums |
//   32 reach sum | [33,41) last frequency | 41 pot | 42 steps | 43 opponent range mass
// Bounty and push are per unit of the opponent's whole range at the node
// (FitConstraint::mass); the value added to every hand's action-a
// counterfactual value is (bounty[a] + push[a]) * mass. Mirrors
// FitConstraint on the CPU.
// ---------------------------------------------------------------------------
#define FIT_STRIDE 48
#define FIT_NA 8
#define FIT_STEP_POT 0.05f
#define FIT_PUSH_POT 1.0f
#define FIT_BOUNTY_CAP_POT 4.0f

// One block per fit owned by traverser p at this level, launched right
// before up_action there: records the current-iterate frequency and biases
// the child values up_action is about to combine.
extern "C" __global__ void fit_apply(
    const u32* __restrict__ fit_order, int start, int count,
    const u32* __restrict__ fit_node, float* fit,
    const int* __restrict__ node_na,
    const u64* __restrict__ node_data_off,
    const u32* __restrict__ node_children_start,
    const u32* __restrict__ children,
    const float* __restrict__ regrets_p,
    const u32* __restrict__ rsrc_p, const float* __restrict__ reach_p_buf,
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
    if (na <= 1 || na > FIT_NA) return;
    u64 doff = node_data_off[n];
    u32 cs = node_children_start[n];
    const float* rp = reach_p_buf + (u64)rsrc_p[n] * nh_p;
    int t = threadIdx.x;

    float acc[FIT_NA];
    for (int a = 0; a < FIT_NA; a++) acc[a] = 0.f;
    float rsum = 0.f;
    for (int i = t; i < nh_p; i += blockDim.x) {
        float sum = 0.f;
        for (int a = 0; a < na; a++) {
            float r = regrets_p[doff + (u64)a * nh_p + i];
            sum += r > 0.f ? r : 0.f;
        }
        float r_i = rp[i];
        rsum += r_i;
        for (int a = 0; a < na; a++) {
            float r = regrets_p[doff + (u64)a * nh_p + i];
            float sig = sum > 1e-12f ? (r > 0.f ? r : 0.f) / sum : 1.f / (float)na;
            acc[a] += r_i * sig;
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
    // bounty in chips per unit of the opponent's whole range at the node
    if (t < na) bias[t] = (F[8 + t] + F[16 + t]) * F[43];
    __syncthreads();
    for (int a = 0; a < na; a++) {
        float add = bias[a];
        if (add == 0.f) continue;
        float* v = cfv + (u64)cfv_slot[children[cs + a]] * nh_max;
        for (int i = t; i < nh_p; i += blockDim.x) v[i] += add;
    }
}

// After both sweeps of an iteration: one damped dual-ascent step per fit
// (FitConstraint::step_from), then clear the frequency sums.
extern "C" __global__ void fit_dual(
    float* fit, const u32* __restrict__ fit_node, const int* __restrict__ node_na, int count)
{
    int k = blockIdx.x * blockDim.x + threadIdx.x;
    if (k >= count) return;
    float* F = fit + (u64)k * FIT_STRIDE;
    int na = node_na[fit_node[k]];
    if (na > FIT_NA) return;
    float reach = F[32];
    if (reach > 1e-12f) {
        float pot = F[41];
        float cb = 0.f, cp = 0.f;
        for (int a = 0; a < na; a++) {
            float f = F[24 + a] / reach;
            float err = F[a] - f;
            F[33 + a] = f;
            F[8 + a] += FIT_STEP_POT * pot * err;
            F[16 + a] = FIT_PUSH_POT * pot * err;
            cb += F[8 + a] * F[a];
            cp += F[16 + a] * F[a];
        }
        float cap = FIT_BOUNTY_CAP_POT * fmaxf(pot, 1e-9f);
        for (int a = 0; a < na; a++) {
            F[8 + a] = fminf(fmaxf(F[8 + a] - cb, -cap), cap);
            F[16 + a] -= cp;
        }
        F[42] += 1.f;
    }
    for (int a = 0; a < FIT_NA; a++) F[24 + a] = 0.f;
    F[32] = 0.f;
}

// ---------------------------------------------------------------------------
// "Trust the read" (rnr.rs). The read villain's reach is a second down sweep
// into its own buffer (same slot layout as the villain's reach); before the
// hero's up sweep the villain's (free) reach becomes the reach the hero faces:
//   free = trust * read + (1 - trust) * free.
// Terminal values are linear in the opponent reach, so this is exact.
// ---------------------------------------------------------------------------
extern "C" __global__ void rnr_mix(
    float* free_reach, const float* __restrict__ read, float trust, long long n)
{
    float rest = 1.f - trust;
    long long i = (long long)blockIdx.x * blockDim.x + threadIdx.x;
    long long stride = (long long)gridDim.x * blockDim.x;
    for (long long k = i; k < n; k += stride)
        free_reach[k] = trust * read[k] + rest * free_reach[k];
}

// A restart of the average strategy (Solver::restart). With keep = 0 (a new
// trust level) it starts from nothing, except at locked nodes (lock_off >= 0):
// nothing learns there, and they keep the pre-lock average a re-applied
// profile rakes from. With keep > 0 (the locks changed) every sum is scaled
// by it, which changes no average and lets later rounds outweigh it sooner.
extern "C" __global__ void restart_strat(
    const u32* __restrict__ nodes, int count, int p,
    const int* __restrict__ node_player,
    const int* __restrict__ node_na,
    const u64* __restrict__ node_data_off,
    const long long* __restrict__ lock_off,
    float* strat, int nh, float keep)
{
    for (int k = blockIdx.x; k < count; k += gridDim.x) {
        const u32 n = nodes[k];
        if (node_player[n] != p || (keep == 0.f && lock_off[n] >= 0)) continue;
        const u64 off = node_data_off[n];
        if (off == ~0ull) continue;
        const long long len = (long long)node_na[n] * nh;
        for (long long i = threadIdx.x; i < len; i += blockDim.x)
            strat[off + i] = keep > 0.f ? strat[off + i] * keep : 0.f;
    }
}

