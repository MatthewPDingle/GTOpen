// The seven-deuce prize at the terminals of a pot between two players. Runs
// after up_fold and up_show, which price the pot as if there were no prize,
// and adds to their values: `gain` for a 7-2 that wins, `-pay` for the hand
// it beats. The CPU reference is seven_deuce.rs.
//
// Compiled twice: with SMALL_REACH for solves in small numbers, whose reaches
// are square-root scaled u16 (decode_reach_u16 in kernels_q.cu).
//
// There are at most 16 hands of 7-2, one per pair of suits, and each has its
// own place in the arrays below, so every sum is taken in a fixed order and a
// solve gives the same digits every time.

typedef unsigned int u32;
typedef unsigned long long u64;

#ifdef SMALL_REACH
typedef unsigned short reach_t;
__device__ __forceinline__ float reach_of(reach_t q)
{
    float t = (float)q * (1.0f / 65535.0f);
    return t * t;
}
#else
typedef float reach_t;
__device__ __forceinline__ float reach_of(reach_t r) { return r; }
#endif

#define HANDS 16
#define WARPS 4 // blocks of 128 threads

// The place of a 7-2 (suit of the 7, then of the 2), or -1 for a hand that
// does not win the prize. Cards are 4 * rank + suit, a deuce has rank 0.
__device__ __forceinline__ int place_of(u32 a, u32 b, int suited)
{
    u32 seven = a > b ? a : b, deuce = a > b ? b : a;
    if ((seven >> 2) != 5 || (deuce >> 2) != 0) return -1;
    if (!suited && (seven & 3) == (deuce & 3)) return -1;
    return (int)((seven & 3) * 4 + (deuce & 3));
}
__device__ __forceinline__ u32 seven_at(int h) { return 20 + (h >> 2); }
__device__ __forceinline__ u32 deuce_at(int h) { return h & 3; }

__device__ __forceinline__ float warp_sum(float x)
{
    for (int o = 16; o > 0; o >>= 1) x += __shfl_down_sync(0xffffffffu, x, o);
    return x;
}

// One block per terminal. At a showdown the hands come in order of strength
// (`*_idx`), and a hand's bounds say how many of the other player's are weaker
// (low half) and not stronger (high half); at a fold everything counts.
extern "C" __global__ void seven_deuce_terminals(
    const u32* __restrict__ nodes, int start, int count, int p, int showdown,
    const int* __restrict__ node_player, const int* __restrict__ node_river_slot,
    const u32* __restrict__ rsrc_o, const reach_t* __restrict__ reach_o_buf,
    const u32* __restrict__ p_off, const u32* __restrict__ p_cnt,
    const u32* __restrict__ p_idx, const u32* __restrict__ p_rank_bounds,
    const u32* __restrict__ o_off, const u32* __restrict__ o_cnt,
    const u32* __restrict__ o_idx,
    const u32* __restrict__ pc1, const u32* __restrict__ pc2,
    const u32* __restrict__ oc1, const u32* __restrict__ oc2,
    const u32* __restrict__ cfv_slot, float* cfv,
    int nh_p, int nh_o, int nh_max, float gain, float pay, int suited)
{
    __shared__ int mine[HANDS];   // the player's hand at this place, or -1
    __shared__ int below[HANDS];  // how many of the other's hands it beats
    __shared__ float held[HANDS]; // the other player's reach with this hand
    __shared__ int at[HANDS];     // where that hand stands in their order
    __shared__ float parts[WARPS * HANDS];
    int b = blockIdx.x;
    if (b >= count) return;
    int t = threadIdx.x;
    u32 n = nodes[start + b];
    int slot = showdown ? node_river_slot[n] : 0;
    int m_p = showdown ? (int)p_cnt[slot] : nh_p;
    int m_o = showdown ? (int)o_cnt[slot] : nh_o;
    const u32* mine_by = p_idx + (showdown ? p_off[slot] : 0);
    const u32* bounds = p_rank_bounds + (showdown ? p_off[slot] : 0);
    const u32* theirs_by = o_idx + (showdown ? o_off[slot] : 0);
    const reach_t* reach = reach_o_buf + (u64)rsrc_o[n] * nh_o;
    float* v = cfv + (u64)cfv_slot[n] * nh_max;
    bool can_win = showdown || node_player[n] != p;
    bool can_lose = showdown || node_player[n] == p;

    if (t < HANDS) { mine[t] = -1; below[t] = 0; held[t] = 0.f; at[t] = 0; }
    __syncthreads();
    if (can_win)
        for (int k = t; k < m_p; k += blockDim.x) {
            u32 i = showdown ? mine_by[k] : (u32)k;
            int h = place_of(pc1[i], pc2[i], suited);
            if (h >= 0) { mine[h] = (int)i; below[h] = showdown ? (int)(bounds[k] & 0xffffu) : m_o; }
        }
    if (can_lose)
        for (int k = t; k < m_o; k += blockDim.x) {
            u32 j = showdown ? theirs_by[k] : (u32)k;
            int h = place_of(oc1[j], oc2[j], suited);
            if (h >= 0) { held[h] = reach_of(reach[j]); at[h] = k; }
        }
    __syncthreads();

    int most = 0;
    bool faced = false;
    for (int h = 0; h < HANDS; h++) {
        if (below[h] > most) most = below[h];
        faced |= held[h] > 0.f;
    }
    if (most > 0) {
        float x[HANDS];
        int up_to[HANDS];
        for (int h = 0; h < HANDS; h++) { x[h] = 0.f; up_to[h] = below[h]; }
        for (int k = t; k < most; k += blockDim.x) {
            u32 j = showdown ? theirs_by[k] : (u32)k;
            float r = reach_of(reach[j]);
            if (r == 0.f) continue;
            u32 c = oc1[j], d = oc2[j];
            for (int h = 0; h < HANDS; h++) {
                u32 s = seven_at(h), w = deuce_at(h);
                if (k < up_to[h] && c != s && c != w && d != s && d != w) x[h] += r;
            }
        }
        for (int h = 0; h < HANDS; h++) {
            float s = warp_sum(x[h]);
            if ((t & 31) == 0) parts[(t >> 5) * HANDS + h] = s;
        }
        __syncthreads();
        if (t < HANDS && mine[t] >= 0) {
            float s = 0.f;
            for (int w = 0; w < WARPS; w++) s += parts[w * HANDS + t];
            v[mine[t]] += gain * s;
        }
        __syncthreads(); // a 7-2 can also lose to a better one below
    }
    if (faced && pay != 0.f)
        for (int k = t; k < m_p; k += blockDim.x) {
            u32 i = showdown ? mine_by[k] : (u32)k;
            int from = showdown ? (int)(bounds[k] >> 16) : 0;
            u32 c = pc1[i], d = pc2[i];
            float x = 0.f;
            for (int h = 0; h < HANDS; h++) {
                u32 s = seven_at(h), w = deuce_at(h);
                if (at[h] >= from && c != s && c != w && d != s && d != w) x += held[h];
            }
            if (x != 0.f) v[i] -= pay * x;
        }
}
