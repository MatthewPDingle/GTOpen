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
// same name in kernels.cu with such reaches: keep what they compute in step.
//
// A node has one block of BLOCK threads, and mostly hand i is thread i % BLOCK's.
// That is little work and much waiting for the card's memory. So:
//  - What no earlier read decides is asked for together, before the first use:
//    all about the node, several hands' numbers, the tables of the next step.
//  - Warps without a hand (narrow ranges) leave early and make room for the next
//    block: whole ones only, so that no shuffle finds a part of a warp (IDLE).
//  - A thread keeps few registers, so that more blocks run at once: hence
//    `#pragma unroll 1` on the loops over hands, and BLOCKS_AT_ONCE.
//  - The order of a sum and the products that are fused (FUSED) decide its last
//    bits. Keep them, and a solve stays reproducible: tests/gpu_kernels_q_parity.rs
//    checks every storage mode, menu size, range width, lock, rake, and prize case.

typedef unsigned int u32;
typedef unsigned long long u64;
typedef signed char i8;
typedef unsigned char u8;
typedef short i16;
typedef unsigned short u16;
#define FIT_STRIDE 48
#define FIT_NA 8
#define SENTINEL 0xFFFFFFFFu
#define BLOCK 128 // as in mod.rs

#if defined(__CUDACC_RTC__) || defined(__NVCC__) // NVIDIA's compiler
// So few registers for a thread that n blocks run at once on a multiprocessor
// (8 before Blackwell: Turing takes no more, and Ampere/Ada spill heavily at 12).
#if __CUDA_ARCH__ >= 1200
#define BLOCKS_AT_ONCE(n) __launch_bounds__(BLOCK, n)
#else
#define BLOCKS_AT_ONCE(n) __launch_bounds__(BLOCK, (n) > 8 ? 8 : (n))
#endif
#if __CUDA_ARCH__ >= 700
// The block's first n threads wait for each other (n: whole warps). The others
// do not count: they need not come, they may have left (MAY_LEAVE). A kernel
// they leave early has no other barrier. (NVIDIA's PTX manual: "barrier".)
#define SYNC(n) asm volatile("barrier.sync 0, %0;" : : "r"(n) : "memory")
#define MAY_LEAVE 1
#endif
// a * b + c, rounded once, and a + b with nothing fused into it, not even a
// product that b was. Left alone, a compiler fuses what it likes, and something
// else after the next change of the text.
#define FUSED(a, b, c) fmaf(a, b, c)
#define PLAIN_SUM(a, b) __fadd_rn(a, b)
// Memory to bring near (L2). Nothing waits for it, no result depends on it.
#define ASK_FOR(at) asm volatile("prefetch.global.L2 [%0];" : : "l"(at))
#else // AMD's
#define BLOCKS_AT_ONCE(n)
#define FUSED(a, b, c) __builtin_fmaf(a, b, c)
__device__ __forceinline__ float PLAIN_SUM(float a, float b)
{
#pragma clang fp contract(off)
    return a + b;
}
#define ASK_FOR(at) ((void)(at))
#endif
#ifndef SYNC // AMD's cards, and NVIDIA's up to GTX 10: all threads come to each barrier
#define SYNC(n) __syncthreads()
#define MAY_LEAVE 0
#endif

// This thread's whole warp has none of nh hands. It may leave where no barrier
// follows, and before a SYNC that does not count it, given MAY_LEAVE.
#define IDLE(nh) ((int)(threadIdx.x & ~31u) >= (nh))

// Four words that travel in one read or write (16-byte aligned).
struct __attribute__((aligned(16))) F4 { float x, y, z, w; };
struct __attribute__((aligned(16))) U4 { u32 x, y, z, w; };

// f<NA>(...) for a node with na actions: 2, 3 and 4 have code of their own, any
// other number shares one (NA = 0).
#define BY_MENU(na, f, ...) do { \
    if ((na) == 2) f<2>(__VA_ARGS__); \
    else if ((na) == 3) f<3>(__VA_ARGS__); \
    else if ((na) == 4) f<4>(__VA_ARGS__); \
    else f<0>(__VA_ARGS__); } while (0)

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

// v in steps of max_v / 32767 (k = 32767 / max_v), one more where the threshold
// is below what is left over. max_v is the largest of the node, above 0. What
// is not a number becomes 0. No branches: a warp's hands would part at them.
__device__ __forceinline__ short quant_i16_elem(float v, float max_v, float k, float uniform)
{
    float s = fminf(fmaxf(v * k, -32767.0f), 32767.0f);
    float fl = floorf(s);
    int q = (int)fl + (uniform < s - fl ? 1 : 0);
    if (fabsf(v) == max_v) q = v > 0.f ? 32767 : -32767;
    return (short)(fabsf(v) > 0.f ? q : 0);
}

__device__ __forceinline__ unsigned short quant_u16_elem(float v, float max_v, float k, float uniform)
{
    float s = fminf(fmaxf(v * k, 0.0f), 65535.0f);
    float fl = floorf(s);
    int q = (int)fl + (uniform < s - fl ? 1 : 0);
    if (v == max_v) q = 65535;
    return (unsigned short)(v > 0.f ? q : 0);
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
    float y = isfinite(scale_sq) ? av * scale_sq : (av / max_v) * 16129.0f;
    int k = (int)__fsqrt_rn(y);
    int k2 = k * k;
    if ((float)k2 > y) { k--; k2 = k * k; }
    if (k >= 127) return v > 0.f ? 127 : -127;
    int q = k + (FUSED(u, (float)(2 * k + 1), (float)k2) < y ? 1 : 0);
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
    float y = isfinite(scale_sq) ? v * scale_sq : (v / max_v) * 65025.0f;
    int k = (int)__fsqrt_rn(y);
    int k2 = k * k;
    if ((float)k2 > y) { k--; k2 = k * k; }
    if (k >= 255) return 255u;
    int q = k + (FUSED(u, (float)(2 * k + 1), (float)k2) < y ? 1 : 0);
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

// What a number weighs in the strategy: a regret where it is above zero, a
// strategy sum as it is, squared where its square root is kept. The scale of
// the node cancels.
__device__ __forceinline__ u32 weight(i16 q) { return q > 0 ? (u32)q : 0u; }
__device__ __forceinline__ u32 weight(u16 q) { return q; }
__device__ __forceinline__ u32 weight(i8 q) { return q > 0 ? (u32)q * (u32)q : 0u; }
__device__ __forceinline__ u32 weight(u8 q) { return (u32)q * (u32)q; }

// Asks for what the block AHEAD ones behind this one reads first: its node's
// entry of each of these arrays (a thread of the calling warp for each), and
// the list of nodes further on. AHEAD has to be more than run at once, 12 to a
// multiprocessor: 360 on an RTX 5060, 2040 on an RTX 5090. (On an RTX 5060 512
// to 4096 are alike, with 16384 a round takes 5% longer, with none up to 8%.)
#define AHEAD 3072
template<class... A>
__device__ __forceinline__ void ask_ahead(const u32* __restrict__ nodes, int at, int end, const A*... of_node)
{
    const int lane = threadIdx.x & 31, many = sizeof...(A);
    if (at + AHEAD >= end || lane > many) return;
    const u32 n = nodes[at + AHEAD];
    const void* entry[] = {of_node + n...};
    const void* x = nodes + min(at + AHEAD + 64, end - 1);
    #pragma unroll
    for (int k = 0; k < many; k++) if (lane == k) x = entry[k];
    ASK_FOR(x);
}

// Where the children of a node have their rows (slot_of: rsrc or cfv_slot): 2 to
// 4 in registers, up to 8 in shared memory (each warp has its own there, so that
// no barrier needs the others), more are looked up each time.
template<int NA>
struct Slots {
    u32 own[NA > 0 ? NA : 1];
    const u32* shared;
    const u32* slot_of;
    const u32* child;
    bool few;
    __device__ __forceinline__ Slots(int na, const u32* __restrict__ child, const u32* __restrict__ slot_of, u32* shared)
        : shared(shared), slot_of(slot_of), child(child), few(na <= 8)
    {
        if (NA > 0) {
            #pragma unroll
            for (int a = 0; a < NA; a++) own[a] = slot_of[child[a]];
        } else if (few) {
            const int a = threadIdx.x & 31;
            if (a < na) shared[a] = slot_of[child[a]];
            __syncwarp();
        }
    }
    __device__ __forceinline__ u32 operator[](int a) const
    {
        return NA > 0 ? own[NA > 0 ? a : 0] : few ? shared[a] : slot_of[child[a]];
    }
};

// Down sweep, one action node: each child's reach of the actor is the node's
// (from) times what the strategy gives the action. rows: what the strategy
// follows from, regrets or strategy sums, a row per action.
template<int NA, class Q>
__device__ __forceinline__ void down_action_free(
    int many, const Q* __restrict__ rows,
    const u32* __restrict__ child, const u32* __restrict__ rsrc_a, u32* shared,
    const u16* from, u16* reach_a, int nh_a)
{
    const int na = NA > 0 ? NA : many;
    constexpr int UNROLL = NA > 0 ? NA : 1;
    const Slots<NA> slots(na, child, rsrc_a, shared);
    // A thread takes three hands at a time, so that their numbers are on the way
    // together, and has asked for the reach of the next three by then.
    u16 next[3];
    #pragma unroll
    for (int h = 0; h < 3; h++) {
        const int j = threadIdx.x + h * BLOCK;
        next[h] = j < nh_a ? from[j] : 0;
    }
    #pragma unroll 1
    for (int i = threadIdx.x; i < nh_a; i += 3 * BLOCK) {
        u16 here[3];
        u32 w[3][NA > 0 ? NA : 1], sum[3];
        #pragma unroll
        for (int h = 0; h < 3; h++) {
            const int j = i + (h + 3) * BLOCK;
            here[h] = next[h];
            next[h] = j < nh_a ? from[j] : 0;
            sum[h] = 0;
        }
        // A hand that does not get here (reach 0: most of them, once a solve
        // settles) gets no further, whatever its numbers: they stay unread.
        #pragma unroll
        for (int h = 0; h < 3; h++) {
            #pragma unroll UNROLL
            for (int a = 0; a < na; a++) {
                const u32 x = here[h] ? weight(rows[(u64)a * nh_a + i + h * BLOCK]) : 0u;
                if (NA > 0) w[h][NA > 0 ? a : 0] = x;
                sum[h] += x;
            }
        }
        #pragma unroll
        for (int h = 0; h < 3; h++) {
            const int j = i + h * BLOCK;
            if (j >= nh_a) break;
            // (a hand without a weight plays every action alike)
            const float part = decode_reach_u16(here[h]) / (float)(sum[h] > 0 ? sum[h] : (u32)na);
            #pragma unroll UNROLL
            for (int a = 0; a < na; a++) {
                const u32 x = NA > 0 ? w[h][NA > 0 ? a : 0] : here[h] ? weight(rows[(u64)a * nh_a + j]) : 0u;
                reach_a[(u64)slots[a] * nh_a + j] = encode_reach_u16(sum[h] > 0 ? (float)x * part : part);
            }
        }
    }
}

// The same at a locked node: its fixed strategy sig.
template<int NA>
__device__ __forceinline__ void down_action_locked(
    int many, const float* __restrict__ sig,
    const u32* __restrict__ child, const u32* __restrict__ rsrc_a, u32* shared,
    const u16* from, u16* reach_a, int nh_a)
{
    const int na = NA > 0 ? NA : many;
    constexpr int UNROLL = NA > 0 ? NA : 1;
    const Slots<NA> slots(na, child, rsrc_a, shared);
    #pragma unroll 1
    for (int i = threadIdx.x; i < nh_a; i += BLOCK) {
        const float pr = load_reach(from, i);
        #pragma unroll UNROLL
        for (int a = 0; a < na; a++) reach_a[(u64)slots[a] * nh_a + i] = encode_reach_u16(pr * sig[a * nh_a + i]);
    }
}

// rows: the players' 16-bit numbers; river: those of the river's own arenas,
// where it has some, in 8 bits (Q8) or as elsewhere.
template<class Q16, class Q8>
__device__ __forceinline__ void down_action(
    const u32* __restrict__ nodes, int start, int count,
    const int* __restrict__ node_player,
    const int* __restrict__ node_na,
    const u8* __restrict__ node_street, int river_mode,
    const u64* __restrict__ node_data_off,
    const u32* __restrict__ node_children_start,
    const u32* __restrict__ children,
    const u32* __restrict__ rsrc0, const u32* __restrict__ rsrc1,
    const Q16* __restrict__ rows0, const Q16* __restrict__ rows1,
    const void* __restrict__ river0, const void* __restrict__ river1, bool river8,
    const long long* __restrict__ lock_off,
    const float* __restrict__ lock_sigma,
    u16* reach0, u16* reach1,
    int nh0, int nh1)
{
    __shared__ u32 slots[BLOCK / 32][8]; // the children's, where there are 5 to 8
    u32* shared = slots[threadIdx.x >> 5];
    const int at = start + blockIdx.x;
    if (blockIdx.x >= (u32)count) return;
    if (threadIdx.x >= BLOCK - 32)
        ask_ahead(nodes, at, start + count, node_player, node_na, node_data_off, node_children_start, rsrc0, rsrc1, lock_off);
    if (IDLE(max(nh0, nh1))) return;
    const u32 n = nodes[at];
    const int actor = node_player[n];
    const int na = node_na[n];
    const u32* child = children + node_children_start[n];
    const long long loff = lock_off[n];
    const u64 doff = node_data_off[n];
    const bool river = river_mode != 0 && node_street[n] >= 2;
    const int nh_a = actor == 0 ? nh0 : nh1;
    if (nh_a <= 0) return;
    const u32* rsrc_a = actor == 0 ? rsrc0 : rsrc1;
    u16* reach_a = actor == 0 ? reach0 : reach1;
    const u16* from = reach_a + (u64)rsrc_a[n] * nh_a;
    if (na == 1) {
        u16* to = reach_a + (u64)rsrc_a[child[0]] * nh_a;
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_a; i += BLOCK)
            to[i] = loff >= 0 ? encode_reach_u16(load_reach(from, i) * lock_sigma[loff + i]) : from[i];
        return;
    }
    if (loff >= 0) {
        BY_MENU(na, down_action_locked, na, lock_sigma + loff, child, rsrc_a, shared, from, reach_a, nh_a);
        return;
    }
    const void* apart = actor == 0 ? river0 : river1;
    if (river && river8) {
        BY_MENU(na, down_action_free, na, (const Q8*)apart + doff, child, rsrc_a, shared, from, reach_a, nh_a);
    } else {
        const Q16* rows = river ? (const Q16*)apart : actor == 0 ? rows0 : rows1;
        BY_MENU(na, down_action_free, na, rows + doff, child, rsrc_a, shared, from, reach_a, nh_a);
    }
}

// Down sweep reading i16 regrets (or i8 sqrt river regrets; scale cancels).
extern "C" __global__ BLOCKS_AT_ONCE(12) void down_action_i16(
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
    down_action<i16, i8>(nodes, start, count, node_player, node_na, node_street, river_mode,
        node_data_off, node_children_start, children, rsrc0, rsrc1,
        regrets0, regrets1, regrets_rv0, regrets_rv1, true,
        lock_off, lock_sigma, reach0, reach1, nh0, nh1);
}

// Down sweep reading u16 strategy sums (or u8 sqrt / u16 river strategy; scale cancels).
extern "C" __global__ BLOCKS_AT_ONCE(12) void down_action_u16(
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
    down_action<u16, u8>(nodes, start, count, node_player, node_na, node_street, river_mode,
        node_data_off, node_children_start, children, rsrc0, rsrc1,
        strat0, strat1, strat_rv0, strat_rv1, river_mode == 1,
        lock_off, lock_sigma, reach0, reach1, nh0, nh1);
}

// Up sweep, a node that learns nothing: the opponent's (its strategy is in the
// reaches, so its children add up), a locked one (sig: its fixed strategy), or
// one with a single action.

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
    const u32* rsrc_o,const u16* reach_o,
    const u32* pc1,const u32* pc2,const u32* card_off,const u32* card_idx,
    const u32* same,int nh_p,int nh_o)
{
    extern __shared__ float work[];
    __shared__ float sums[52],parts[BLOCK],total;
    float* ro=work;
    const int t=threadIdx.x;
    const u16* input=reach_o+(u64)rsrc_o[child]*nh_o;
    float partial=0.f;
    #pragma unroll 1
    for(int j=t;j<nh_o;j+=BLOCK){
        float x=decode_reach_u16(input[j]); ro[j]=x;
        partial=PLAIN_SUM(partial,x);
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
__device__ __forceinline__ void up_action_pass_impl(
    int many, const float* __restrict__ sig,
    const u32* __restrict__ child, const u32* __restrict__ cfv_slot, u32* shared,
    const float* cfv, float* cfv_n, int nh_p, int nh_max, const FoldDirectState& fold=FoldDirectState{})
{
    const int na = NA > 0 ? NA : many;
    constexpr int UNROLL = NA > 0 ? NA : 1;
    const Slots<NA> slots(na, child, cfv_slot, shared);
    if (sig) {
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_p; i += BLOCK) {
            float out = 0.f;
            #pragma unroll UNROLL
            for (int a = 0; a < na; a++) out = FUSED(sig[a * nh_p + i], FOLD && a==0 ? fold_at<FOLD>(fold,i):cfv[(u64)slots[a] * nh_max + i], out);
            cfv_n[i] = out;
        }
        return;
    }
    // (three hands of a thread at a time: their values are on the way together)
    #pragma unroll 1
    for (int i = threadIdx.x; i < nh_p; i += 3 * BLOCK) {
        float acc[3];
        #pragma unroll
        for (int h = 0; h < 3; h++) acc[h] = 0.f;
        #pragma unroll UNROLL
        for (int a = 0; a < na; a++) {
            const float* v = cfv + ((u64)slots[a] * nh_max + i);
            #pragma unroll
            for (int h = 0; h < 3; h++) acc[h] += i + h * BLOCK < nh_p ? (FOLD && a==0 ? fold_at<FOLD>(fold,i+h*BLOCK) : v[h * BLOCK]) : 0.f;
        }
        #pragma unroll
        for (int h = 0; h < 3; h++) if (i + h * BLOCK < nh_p) cfv_n[i + h * BLOCK] = acc[h];
    }
}

__device__ __forceinline__ void up_action_pass(
    int na, const float* __restrict__ sig,
    const u32* __restrict__ child, const u32* __restrict__ cfv_slot, u32* shared,
    const float* cfv, float* cfv_n, int nh_p, int nh_max)
{
    if (na == 1) {
        const float* v = cfv + (u64)cfv_slot[child[0]] * nh_max;
        #pragma unroll 1
        for (int i = threadIdx.x; i < nh_p; i += BLOCK) cfv_n[i] = sig ? sig[i] * v[i] : v[i];
        return;
    }
    BY_MENU(na, up_action_pass_impl, na, sig, child, cfv_slot, shared, cfv, cfv_n, nh_p, nh_max);
}

// A node of the traverser that learns (R, S: how its regrets and sums are kept).
template<class R, class S>
struct OwnNode {
    R* regrets;     // a row per action
    S* sums;
    const u16* reach;
    float* values;  // the node's own
    const float* cfv;
    float kr, ks;   // what makes an old number big again: its scale, the sums' with this round's discount
    float pos, neg; // the discounts of regrets above and below 0
    int nh_p, nh_max;
};

__device__ __forceinline__ float old_number(i16 q, float k) { return (float)q * k; }
__device__ __forceinline__ float old_number(u16 q, float k) { return (float)q * k; }
__device__ __forceinline__ float old_number(i8 q, float k) { return decode_i8_sqrt(q, k); }
__device__ __forceinline__ float old_number(u8 q, float k) { return decode_u8_sqrt(q, k); }

// What is read of one hand. (Past the last one: a hand that weighs nothing.)
template<int NA, class R, class S>
struct Hand { R q[NA]; S s[NA]; float v[NA]; u16 reach; };

template<int NA,int FOLD=0,class R,class S>
__device__ __forceinline__ Hand<NA, R, S> read_hand(const OwnNode<R, S>& node, const Slots<NA>& slots, int i, const FoldDirectState& fold=FoldDirectState{})
{
    const bool is = i < node.nh_p;
    Hand<NA, R, S> hand;
    #pragma unroll
    for (int a = 0; a < NA; a++) hand.q[a] = is ? node.regrets[(u64)a * node.nh_p + i] : (R)0;
    #pragma unroll
    for (int a = 0; a < NA; a++) hand.s[a] = is ? node.sums[(u64)a * node.nh_p + i] : (S)0;
    #pragma unroll
    for (int a = 0; a < NA; a++) hand.v[a] = is ? (FOLD && a==0 ? fold_at<FOLD>(fold,i):node.cfv[(u64)slots[a] * node.nh_max + i]) : 0.f;
    hand.reach = is ? node.reach[i] : (u16)0;
    return hand;
}

// One hand: its value, its new regrets and sums, and the largest so far.
template<int NA, class R, class S>
__device__ __forceinline__ float learn(
    const Hand<NA, R, S>& hand, const OwnNode<R, S>& node, float* nr, float* ns, float& most_r, float& most_s)
{
    const float reach = decode_reach_u16(hand.reach);
    u32 sum = 0;
    #pragma unroll
    for (int a = 0; a < NA; a++) sum += weight(hand.q[a]);
    const float inv = sum > 0 ? 1.f / (float)sum : 0.f;
    float out = 0.f;
    #pragma unroll
    for (int a = 0; a < NA; a++) {
        const float sig = sum > 0 ? (float)weight(hand.q[a]) * inv : 1.f / (float)NA;
        out = FUSED(sig, hand.v[a], out);
        ns[a] = FUSED(reach, sig, old_number(hand.s[a], node.ks));
        most_s = fmaxf(most_s, ns[a]);
    }
    #pragma unroll
    for (int a = 0; a < NA; a++) {
        nr[a] = FUSED(old_number(hand.q[a], node.kr), hand.q[a] > 0 ? node.pos : node.neg, hand.v[a] - out);
        most_r = fmaxf(most_r, fabsf(nr[a]));
    }
    return out;
}

// How a node's new numbers are kept: the largest regret and sum (0: there is
// none), and what they are rounded with.
struct NewScale {
    float r, s;
    float r_inv, s_inv;
    float r_scale_sq, s_scale_sq;
    float r_chance, s_chance; // one threshold for the whole node (16-bit numbers)
    u32 base_seed;            // for one per number (square-root ones)
};

// From each thread's largest: the warps find theirs first (parts). The node's
// new scales go to the card.
__device__ __forceinline__ NewScale new_scale(
    float r, float s, float (*parts)[BLOCK / 32], int nh_p, u32 n, u32 iteration, float* rscale_p, float* sscale_p)
{
    const int t = threadIdx.x;
    #pragma unroll
    for (int o = 16; o > 0; o >>= 1) {
        r = fmaxf(r, __shfl_xor_sync(0xffffffffu, r, o));
        s = fmaxf(s, __shfl_xor_sync(0xffffffffu, s, o));
    }
    if ((t & 31) == 0) {
        parts[0][t >> 5] = r;
        parts[1][t >> 5] = s;
    }
    SYNC(min((nh_p + 31) & ~31, BLOCK)); // the warps with a hand
    r = parts[0][0];
    s = parts[1][0];
    if (nh_p > 32) { r = fmaxf(r, parts[0][1]); s = fmaxf(s, parts[1][1]); }
    if (nh_p > 64) { r = fmaxf(r, parts[0][2]); s = fmaxf(s, parts[1][2]); }
    if (nh_p > 96) { r = fmaxf(r, parts[0][3]); s = fmaxf(s, parts[1][3]); }
    NewScale to;
    to.r = r > 0.f && isfinite(r) ? r : 0.f;
    to.s = s > 0.f && isfinite(s) ? s : 0.f;
    if (t == 0) {
        rscale_p[n] = to.r;
        sscale_p[n] = to.s;
    }
    const u64 seed = ((u64)iteration << 32) | (u64)n;
    to.r_inv = to.r > 0.f ? 32767.0f / to.r : 0.f;
    to.s_inv = to.s > 0.f ? 65535.0f / to.s : 0.f;
    to.r_scale_sq = to.r > 0.f ? 16129.0f / to.r : 0.f;
    to.s_scale_sq = to.s > 0.f ? 65025.0f / to.s : 0.f;
    to.r_chance = rounding_uniform(seed);
    to.s_chance = rounding_uniform(seed ^ 0xD1B54A32D192ED03ull);
    to.base_seed = hash32(iteration * 0x9E3779B9u ^ n);
    return to;
}

// Many numbers come out as they were (only the scale changes, where a player
// no longer gets): those are not written, which spares the memory the way back.
template<class Q>
__device__ __forceinline__ void put(Q* at, Q q) { if (*at != q) *at = q; }

__device__ __forceinline__ void put_regret(i16* at, float v, const NewScale& to, u32)
{
    put(at, to.r > 0.f ? quant_i16_elem(v, to.r, to.r_inv, to.r_chance) : (i16)0);
}
__device__ __forceinline__ void put_regret(i8* at, float v, const NewScale& to, u32 h)
{
    const float ur = (float)(h & 0xFFFFu) * (1.0f / 65536.0f);
    put(at, to.r > 0.f ? quant_i8_sqrt_unbiased(v, to.r, to.r_scale_sq, ur) : (i8)0);
}
__device__ __forceinline__ void put_sum(u16* at, float v, const NewScale& to, u32)
{
    put(at, to.s > 0.f ? quant_u16_elem(v, to.s, to.s_inv, to.s_chance) : (u16)0);
}
__device__ __forceinline__ void put_sum(u8* at, float v, const NewScale& to, u32 h)
{
    const float us = (float)(h >> 16) * (1.0f / 65536.0f);
    put(at, to.s > 0.f ? quant_u8_sqrt_unbiased(v, to.s, to.s_scale_sq, us) : (u8)0);
}

template<int NA, class R, class S>
__device__ __forceinline__ void put_hand(const OwnNode<R, S>& node, const NewScale& to, int i, const float (&nr)[NA], const float (&ns)[NA])
{
    constexpr bool need_h = sizeof(R) == 1 || sizeof(S) == 1;
    const u32 h_i = need_h ? (to.base_seed ^ ((u32)i * 0x9E3779B9u)) : 0u;
    #pragma unroll
    for (int a = 0; a < NA; a++) {
        const u32 h = need_h ? hash32(h_i + (u32)a * 0x85EBCA6Bu) : 0u;
        put_regret(&node.regrets[(u64)a * node.nh_p + i], nr[a], to, h);
        put_sum(&node.sums[(u64)a * node.nh_p + i], ns[a], to, h);
    }
}

// KEEP: so many hands of a thread are read together, and keep their new numbers
// in registers until the new scale is known. The others are worked out twice.
template<int NA,int KEEP,int FOLD=0,class R,class S>
__device__ __forceinline__ void up_action_learn(
    const OwnNode<R, S>& node, const u32* __restrict__ child, const u32* __restrict__ cfv_slot,
    float (*parts)[BLOCK / 32], u32 n, u32 iteration, float* rscale_p, float* sscale_p,const FoldDirectState& fold=FoldDirectState{})
{
    const int t = threadIdx.x;
    const Slots<NA> slots(NA, child, cfv_slot, 0);
    Hand<NA, R, S> hand[KEEP];
    float kept_r[KEEP][NA], kept_s[KEEP][NA];
    float most_r = 0.f, most_s = 0.f;
    #pragma unroll
    for (int h = 0; h < KEEP; h++) hand[h] = read_hand<NA,FOLD>(node, slots, t + h * BLOCK,fold);
    #pragma unroll
    for (int h = 0; h < KEEP; h++) {
        const float out = learn(hand[h], node, kept_r[h], kept_s[h], most_r, most_s);
        if (t + h * BLOCK < node.nh_p) node.values[t + h * BLOCK] = out;
    }
    #pragma unroll 1
    for (int i = t + KEEP * BLOCK; i < node.nh_p; i += BLOCK) {
        float nr[NA], ns[NA];
        node.values[i] = learn(read_hand<NA,FOLD>(node, slots, i,fold), node, nr, ns, most_r, most_s);
    }
    const NewScale to = new_scale(most_r, most_s, parts, node.nh_p, n, iteration, rscale_p, sscale_p);
    #pragma unroll
    for (int h = 0; h < KEEP; h++)
        if (t + h * BLOCK < node.nh_p) put_hand(node, to, t + h * BLOCK, kept_r[h], kept_s[h]);
    #pragma unroll 1
    for (int i = t + KEEP * BLOCK; i < node.nh_p; i += BLOCK) {
        float nr[NA], ns[NA];
        learn(read_hand<NA,FOLD>(node, slots, i,fold), node, nr, ns, most_r, most_s);
        put_hand(node, to, i, nr, ns);
    }
}

// The same for any number of actions: nothing is kept, what is needed again is
// read again.
template<class R, class S>
__device__ __forceinline__ void up_action_learn_many(
    int na, const OwnNode<R, S>& node, const u32* __restrict__ child, const u32* __restrict__ cfv_slot, u32* shared,
    float (*parts)[BLOCK / 32], u32 n, u32 iteration, float* rscale_p, float* sscale_p)
{
    const int nh = node.nh_p;
    const Slots<0> slots(na, child, cfv_slot, shared);
    const float uni = 1.f / (float)na;
    float most_r = 0.f, most_s = 0.f;
    #pragma unroll 1
    for (int i = threadIdx.x; i < nh; i += BLOCK) {
        u32 sum = 0;
        #pragma unroll 1
        for (int a = 0; a < na; a++) sum += weight(node.regrets[(u64)a * nh + i]);
        const float inv = sum > 0 ? 1.f / (float)sum : 0.f;
        const float reach = load_reach(node.reach, i);
        float out = 0.f;
        #pragma unroll 1
        for (int a = 0; a < na; a++) {
            const float sig = sum > 0 ? (float)weight(node.regrets[(u64)a * nh + i]) * inv : uni;
            out = FUSED(sig, node.cfv[(u64)slots[a] * node.nh_max + i], out);
            most_s = fmaxf(most_s, FUSED(reach, sig, old_number(node.sums[(u64)a * nh + i], node.ks)));
        }
        node.values[i] = out;
        #pragma unroll 1
        for (int a = 0; a < na; a++) {
            const R q = node.regrets[(u64)a * nh + i];
            const float gain = node.cfv[(u64)slots[a] * node.nh_max + i] - out;
            most_r = fmaxf(most_r, fabsf(FUSED(old_number(q, node.kr), q > 0 ? node.pos : node.neg, gain)));
        }
    }
    const NewScale to = new_scale(most_r, most_s, parts, nh, n, iteration, rscale_p, sscale_p);
    constexpr bool need_h = sizeof(R) == 1 || sizeof(S) == 1;
    #pragma unroll 1
    for (int i = threadIdx.x; i < nh; i += BLOCK) {
        u32 sum = 0;
        #pragma unroll 1
        for (int a = 0; a < na; a++) sum += weight(node.regrets[(u64)a * nh + i]);
        const float inv = sum > 0 ? 1.f / (float)sum : 0.f;
        const float reach = load_reach(node.reach, i), out = node.values[i];
        const u32 h_i = need_h ? (to.base_seed ^ ((u32)i * 0x9E3779B9u)) : 0u;
        #pragma unroll 1
        for (int a = 0; a < na; a++) {
            const u64 at = (u64)a * nh + i;
            const R q = node.regrets[at];
            const float sig = sum > 0 ? (float)weight(q) * inv : uni;
            const float gain = node.cfv[(u64)slots[a] * node.nh_max + i] - out;
            const u32 h = need_h ? hash32(h_i + (u32)a * 0x85EBCA6Bu) : 0u;
            put_regret(&node.regrets[at], FUSED(old_number(q, node.kr), q > 0 ? node.pos : node.neg, gain), to, h);
            put_sum(&node.sums[at], FUSED(reach, sig, old_number(node.sums[at], node.ks)), to, h);
        }
    }
}

template<class R, class S>
__device__ __forceinline__ void up_action_own(
    int na, const OwnNode<R, S>& node, const u32* __restrict__ child, const u32* __restrict__ cfv_slot, u32* shared,
    float (*parts)[BLOCK / 32], u32 n, u32 iteration, float* rscale_p, float* sscale_p)
{
    // (as many kept hands as fit into the registers, see BLOCKS_AT_ONCE)
    if (na == 2) up_action_learn<2, 3>(node, child, cfv_slot, parts, n, iteration, rscale_p, sscale_p);
    else if (na == 3) up_action_learn<3, 2>(node, child, cfv_slot, parts, n, iteration, rscale_p, sscale_p);
    else if (na == 4) up_action_learn<4, 2>(node, child, cfv_slot, parts, n, iteration, rscale_p, sscale_p);
    else up_action_learn_many(na, node, child, cfv_slot, shared, parts, n, iteration, rscale_p, sscale_p);
}

// Up sweep, quantized action nodes (i16 regrets + u16 strategy + per-node f32 scales,
// plus sqrt-companded i8/u8 or i8/u16 river modes).
extern "C" __global__ BLOCKS_AT_ONCE(12) void up_action_q(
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
    __shared__ float parts[2][BLOCK / 32]; // each warp's largest regret and sum
    __shared__ u32 slots[BLOCK / 32][8]; // the children's, where there are 5 to 8
    u32* shared = slots[threadIdx.x >> 5];
    if (blockIdx.x >= (u32)count || nh_p <= 0 || (MAY_LEAVE && IDLE(nh_p))) return;
    const u32 n = nodes[start + blockIdx.x];
    const int na = node_na[n];
    const bool own = node_player[n] == p;
    const u32* child = children + node_children_start[n];
    const long long loff = lock_off[n];
    const u64 doff = node_data_off[n];
    const u16* reach = reach_p_buf + (u64)rsrc_p[n] * nh_p;
    float* cfv_n = cfv + (u64)cfv_slot[n] * nh_max;
    if (na == 1 || !own || loff >= 0) {
        const float* sig = own && loff >= 0 ? lock_sigma + loff : 0;
        up_action_pass(na, sig, child, cfv_slot, shared, cfv, cfv_n, nh_p, nh_max);
        return;
    }
    const float r_old = rscale_p[n], s_old = sscale_p[n];
    const float pos = disc[0], neg = disc[1], ds = disc[2];
    const u32 iteration = *iter_ptr;
    #define OWN(R, S, regrets, sums, kr, ks) do { \
        const OwnNode<R, S> node = {regrets, sums, reach, cfv_n, cfv, kr, ks, pos, neg, nh_p, nh_max}; \
        up_action_own(na, node, child, cfv_slot, shared, parts, n, iteration, rscale_p, sscale_p); } while (0)
    if (river_mode == 0 || node_street[n] < 2)
        OWN(i16, u16, regrets_p + doff, strat_p + doff, r_old * (1.0f / 32767.0f), s_old * (1.0f / 65535.0f) * ds);
    else if (river_mode == 1)
        OWN(i8, u8, regrets_rv_p + doff, strat_rv_p + doff, r_old, s_old * ds);
    else
        OWN(i8, u16, regrets_rv_p + doff, (u16*)strat_rv_p + doff, r_old, s_old * (1.0f / 65535.0f) * ds);
    #undef OWN
}

extern "C" __global__ BLOCKS_AT_ONCE(4) void up_action_q_fold1(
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
    int nh_p, int nh_max,
    const float* __restrict__ twin,const float* __restrict__ lose,
    const u32* __restrict__ rsrc_o,const u16* __restrict__ reach_o,
    const u32* __restrict__ pc1,const u32* __restrict__ pc2,
    const u32* __restrict__ card_off,const u32* __restrict__ card_idx,
    const u32* __restrict__ same,int nh_o)
{
    constexpr int FOLD=1;

    __shared__ float parts[2][BLOCK / 32]; // each warp's largest regret and sum
    __shared__ u32 slots[BLOCK / 32][8]; // the children's, where there are 5 to 8
    u32* shared = slots[threadIdx.x >> 5];
    if (blockIdx.x >= (u32)count || nh_p <= 0) return;
    const u32 n = nodes[start + blockIdx.x];
    const int na = node_na[n];
    const bool own = node_player[n] == p;
    const u32* child = children + node_children_start[n];
    const FoldDirectState fold=prepare_fold_direct<FOLD>(child[0],p,node_player,twin,lose,rsrc_o,reach_o,pc1,pc2,card_off,card_idx,same,nh_p,nh_o);
    const long long loff = lock_off[n];
    const u64 doff = node_data_off[n];
    const u16* reach = reach_p_buf + (u64)rsrc_p[n] * nh_p;
    float* cfv_n = cfv + (u64)cfv_slot[n] * nh_max;
    if (na == 1 || !own || loff >= 0) {
        const float* sig = own && loff >= 0 ? lock_sigma + loff : 0;
        if (na==2) up_action_pass_impl<2,FOLD>(na,sig,child,cfv_slot,shared,cfv,cfv_n,nh_p,nh_max,fold);
        else if (na==3) up_action_pass_impl<3,FOLD>(na,sig,child,cfv_slot,shared,cfv,cfv_n,nh_p,nh_max,fold);
        else up_action_pass_impl<4,FOLD>(na,sig,child,cfv_slot,shared,cfv,cfv_n,nh_p,nh_max,fold);
        return;
    }
    const float r_old = rscale_p[n], s_old = sscale_p[n];
    const float pos = disc[0], neg = disc[1], ds = disc[2];
    const u32 iteration = *iter_ptr;
    #define OWN(R, S, regrets, sums, kr, ks) do { \
        const OwnNode<R, S> node = {regrets, sums, reach, cfv_n, cfv, kr, ks, pos, neg, nh_p, nh_max}; \
        if(na==2) up_action_learn<2,3,FOLD>(node,child,cfv_slot,parts,n,iteration,rscale_p,sscale_p,fold); \
        else if(na==3) up_action_learn<3,2,FOLD>(node,child,cfv_slot,parts,n,iteration,rscale_p,sscale_p,fold); \
        else up_action_learn<4,2,FOLD>(node,child,cfv_slot,parts,n,iteration,rscale_p,sscale_p,fold); } while (0)
    if (river_mode == 0 || node_street[n] < 2)
        OWN(i16, u16, regrets_p + doff, strat_p + doff, r_old * (1.0f / 32767.0f), s_old * (1.0f / 65535.0f) * ds);
    else if (river_mode == 1)
        OWN(i8, u8, regrets_rv_p + doff, strat_rv_p + doff, r_old, s_old * ds);
    else
        OWN(i8, u16, regrets_rv_p + doff, (u16*)strat_rv_p + doff, r_old, s_old * (1.0f / 65535.0f) * ds);
    #undef OWN

}

extern "C" __global__ BLOCKS_AT_ONCE(4) void up_action_q_fold2(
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
    int nh_p, int nh_max,
    const float* __restrict__ twin,const float* __restrict__ lose,
    const u32* __restrict__ rsrc_o,const u16* __restrict__ reach_o,
    const u32* __restrict__ pc1,const u32* __restrict__ pc2,
    const u32* __restrict__ card_off,const u32* __restrict__ card_idx,
    const u32* __restrict__ same,int nh_o)
{
    constexpr int FOLD=2;

    __shared__ float parts[2][BLOCK / 32]; // each warp's largest regret and sum
    __shared__ u32 slots[BLOCK / 32][8]; // the children's, where there are 5 to 8
    u32* shared = slots[threadIdx.x >> 5];
    if (blockIdx.x >= (u32)count || nh_p <= 0) return;
    const u32 n = nodes[start + blockIdx.x];
    const int na = node_na[n];
    const bool own = node_player[n] == p;
    const u32* child = children + node_children_start[n];
    const FoldDirectState fold=prepare_fold_direct<FOLD>(child[0],p,node_player,twin,lose,rsrc_o,reach_o,pc1,pc2,card_off,card_idx,same,nh_p,nh_o);
    const long long loff = lock_off[n];
    const u64 doff = node_data_off[n];
    const u16* reach = reach_p_buf + (u64)rsrc_p[n] * nh_p;
    float* cfv_n = cfv + (u64)cfv_slot[n] * nh_max;
    if (na == 1 || !own || loff >= 0) {
        const float* sig = own && loff >= 0 ? lock_sigma + loff : 0;
        if (na==2) up_action_pass_impl<2,FOLD>(na,sig,child,cfv_slot,shared,cfv,cfv_n,nh_p,nh_max,fold);
        else if (na==3) up_action_pass_impl<3,FOLD>(na,sig,child,cfv_slot,shared,cfv,cfv_n,nh_p,nh_max,fold);
        else up_action_pass_impl<4,FOLD>(na,sig,child,cfv_slot,shared,cfv,cfv_n,nh_p,nh_max,fold);
        return;
    }
    const float r_old = rscale_p[n], s_old = sscale_p[n];
    const float pos = disc[0], neg = disc[1], ds = disc[2];
    const u32 iteration = *iter_ptr;
    #define OWN(R, S, regrets, sums, kr, ks) do { \
        const OwnNode<R, S> node = {regrets, sums, reach, cfv_n, cfv, kr, ks, pos, neg, nh_p, nh_max}; \
        if(na==2) up_action_learn<2,3,FOLD>(node,child,cfv_slot,parts,n,iteration,rscale_p,sscale_p,fold); \
        else if(na==3) up_action_learn<3,2,FOLD>(node,child,cfv_slot,parts,n,iteration,rscale_p,sscale_p,fold); \
        else up_action_learn<4,2,FOLD>(node,child,cfv_slot,parts,n,iteration,rscale_p,sscale_p,fold); } while (0)
    if (river_mode == 0 || node_street[n] < 2)
        OWN(i16, u16, regrets_p + doff, strat_p + doff, r_old * (1.0f / 32767.0f), s_old * (1.0f / 65535.0f) * ds);
    else if (river_mode == 1)
        OWN(i8, u8, regrets_rv_p + doff, strat_rv_p + doff, r_old, s_old * ds);
    else
        OWN(i8, u16, regrets_rv_p + doff, (u16*)strat_rv_p + doff, r_old, s_old * (1.0f / 65535.0f) * ds);
    #undef OWN

}

// Evaluation, one node of the traverser: a best response takes each hand's best
// action.
template<int NA>
__device__ __forceinline__ void up_action_best(
    int many, const u32* __restrict__ child, const u32* __restrict__ cfv_slot, u32* shared,
    const float* cfv, float* cfv_n, int nh_p, int nh_max)
{
    const int na = NA > 0 ? NA : many;
    constexpr int UNROLL = NA > 0 ? NA : 1;
    const Slots<NA> slots(na, child, cfv_slot, shared);
    #pragma unroll 1
    for (int i = threadIdx.x; i < nh_p; i += BLOCK) {
        float best = cfv[(u64)slots[0] * nh_max + i];
        #pragma unroll UNROLL
        for (int a = 1; a < na; a++) {
            const float v = cfv[(u64)slots[a] * nh_max + i];
            if (v > best) best = v;
        }
        cfv_n[i] = best;
    }
}

// The same for the average strategy. rows: the node's strategy sums.
template<int NA, class S>
__device__ __forceinline__ void up_action_average(
    int many, const S* __restrict__ rows, const u32* __restrict__ child, const u32* __restrict__ cfv_slot, u32* shared,
    const float* cfv, float* cfv_n, int nh_p, int nh_max)
{
    const int na = NA > 0 ? NA : many;
    constexpr int UNROLL = NA > 0 ? NA : 1;
    const Slots<NA> slots(na, child, cfv_slot, shared);
    const float uni = 1.f / (float)na;
    #pragma unroll 1
    for (int i = threadIdx.x; i < nh_p; i += BLOCK) {
        u32 w[NA > 0 ? NA : 1];
        u32 sum = 0;
        #pragma unroll UNROLL
        for (int a = 0; a < na; a++) {
            const u32 x = weight(rows[(u64)a * nh_p + i]);
            if (NA > 0) w[NA > 0 ? a : 0] = x;
            sum += x;
        }
        const float inv = sum > 0 ? 1.f / (float)sum : 0.f;
        float out = 0.f;
        #pragma unroll UNROLL
        for (int a = 0; a < na; a++) {
            const u32 x = NA > 0 ? w[NA > 0 ? a : 0] : weight(rows[(u64)a * nh_p + i]);
            out = FUSED(sum > 0 ? (float)x * inv : uni, cfv[(u64)slots[a] * nh_max + i], out);
        }
        cfv_n[i] = out;
    }
}

// Evaluation up sweep reading u16 strategy sums (or u8 sqrt / u16 river strategy).
extern "C" __global__ BLOCKS_AT_ONCE(12) void up_action_eval_u16(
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
    __shared__ u32 slots[BLOCK / 32][8]; // the children's, where there are 5 to 8
    u32* shared = slots[threadIdx.x >> 5];
    if (blockIdx.x >= (u32)count || IDLE(nh_p)) return;
    const u32 n = nodes[start + blockIdx.x];
    const int na = node_na[n];
    const bool own = node_player[n] == p;
    const u32* child = children + node_children_start[n];
    const long long loff = lock_off[n];
    const u64 doff = node_data_off[n];
    const bool river = river_mode != 0 && node_street[n] >= 2;
    float* cfv_n = cfv + (u64)cfv_slot[n] * nh_max;
    if (na == 1 || !own || loff >= 0) {
        // (a locked strategy is fixed for the best responder too)
        const float* sig = own && loff >= 0 ? lock_sigma + loff : 0;
        up_action_pass(na, sig, child, cfv_slot, shared, cfv, cfv_n, nh_p, nh_max);
        return;
    }
    if (mode == 0 && loff != -2) {
        BY_MENU(na, up_action_best, na, child, cfv_slot, shared, cfv, cfv_n, nh_p, nh_max);
        return;
    }
    // mode 1, or a running least-exploitable fit (loff == -2): the lock it will
    // become is its average strategy, fixed for the best responder too
    if (river && river_mode == 1) {
        BY_MENU(na, up_action_average, na, strat_rv_p + doff, child, cfv_slot, shared, cfv, cfv_n, nh_p, nh_max);
    } else {
        const u16* rows = river ? (const u16*)strat_rv_p : strat_p;
        BY_MENU(na, up_action_average, na, rows + doff, child, cfv_slot, shared, cfv, cfv_n, nh_p, nh_max);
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
    if (e >= count || IDLE(max(nh0, nh1))) return;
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

// A hand in one word: its two cards and the opponent's same hand (0xffff: none).
#define HAND_WORD(i) (pc1[i] | (pc2[i] << 8) | (same_p[i] << 16))
__device__ __forceinline__ float fold_value(u32 hand, float amount, float total, const float* s, const float* ro)
{
    const float same_r = hand >> 16 != 0xffffu ? ro[hand >> 16] : 0.f;
    const float valid = (total - s[hand & 0xffu] - s[(hand >> 8) & 0xffu]) + same_r;
    return amount * valid;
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
    extern __shared__ float ro[]; // the opponent's reach, nh_o entries
    __shared__ float s[52];       // and its sum over the hands with a card
    __shared__ float total_parts[BLOCK];
    __shared__ float total;
    const int t = threadIdx.x, at = start + blockIdx.x;
    if (blockIdx.x >= (u32)count) return;
    const u32* rsrc_o = p == 0 ? rsrc1 : rsrc0;
    if (t >= BLOCK - 32) ask_ahead(nodes, at, start + count, node_player, node_twin, node_tlose, rsrc_o, cfv_slot);
    const u32 n = nodes[at];
    const u16* row = (p == 0 ? reach1 : reach0) + (u64)rsrc_o[n] * nh_o;

    // After the reaches the first 64 threads have the 52 cards, and the others the
    // hands: they read what they will need while the reaches come in.
    const bool cards = t < 64;
    u32 k = 0, end = 0; // the card's list
    u32 hand[5];        // the thread's first hands
    float amount = 0.f;
    float* cfv_n = cfv;
    if (cards) {
        if (t < 52) {
            k = card_off[t];
            end = card_off[t + 1];
        }
    } else {
        amount = node_player[n] == p ? node_tlose[n] : node_twin[n];
        cfv_n += (u64)cfv_slot[n] * nh_max;
    }
    float partial = 0.f;
    {
        u16 r[3];
        #pragma unroll
        for (int h = 0; h < 3; h++) r[h] = t + h * BLOCK < nh_o ? row[t + h * BLOCK] : 0;
        if (!cards) {
            #pragma unroll
            for (int h = 0; h < 5; h++) {
                const int i = t - 64 + h * 64;
                hand[h] = i < nh_p ? HAND_WORD(i) : 0u;
            }
        }
        #pragma unroll
        for (int h = 0; h < 3; h++) {
            const float x = decode_reach_u16(r[h]);
            if (t + h * BLOCK < nh_o) ro[t + h * BLOCK] = x;
            partial = PLAIN_SUM(partial, x);
        }
    }
    #pragma unroll 1
    for (int j = t + 3 * BLOCK; j < nh_o; j += BLOCK) {
        const float x = load_reach(row, j);
        ro[j] = x;
        partial = PLAIN_SUM(partial, x);
    }
    total_parts[t] = partial;
    __syncthreads();
    if (t < 52) {
        // The card's list in its order: what is over eight first, all of it
        // asked for at once, then eight by eight.
        float sum = 0.f;
        const int over = (end - k) & 7;
        #pragma unroll
        for (int h = 0; h < 7; h++) sum += h < over ? ro[card_idx[k + h]] : 0.f;
        #pragma unroll 1
        for (k += over; k < end; k += 8) {
            #pragma unroll
            for (int h = 0; h < 8; h++) sum += ro[card_idx[k + h]];
        }
        s[t] = sum;
    } else if (t >= 64 && t < 96) {
        // The threads' parts in pairs: t with t + 64, then + 32, 16, 8, ...
        const float* x4 = total_parts + (t & 31);
        float x = (x4[0] + x4[64]) + (x4[32] + x4[96]);
        #pragma unroll
        for (int o = 16; o > 0; o >>= 1) x += __shfl_down_sync(0xffffffffu, x, o);
        if (t == 64) total = x;
    }
    __syncthreads();
    if (cards) return;
    const float all = total;
    #pragma unroll
    for (int h = 0; h < 5; h++) {
        const int i = t - 64 + h * 64;
        if (i < nh_p) cfv_n[i] = fold_value(hand[h], amount, all, s, ro);
    }
    #pragma unroll 1
    for (int i = t - 64 + 5 * 64; i < nh_p; i += 64) cfv_n[i] = fold_value(HAND_WORD(i), amount, all, s, ro);
}

// O(m_o + m_p) showdown kernel for sqrt-companded u16 opponent reach.
//
// Shared memory from the host has the opponent's reach three times: by hand
// (ro, nh_o words), by strength (by_rank, m_o words, then their running sum in
// place) and, 2 * m_o words on, by card (by_card, the lists of the 52 cards
// behind each other, 2 * m_o words, then the running sum of each in place).
// The rest is here:
struct __attribute__((aligned(8))) CardSum { u32 first; float total; };
struct __attribute__((aligned(16))) ShowSums {
    CardSum card[52];       // where a card's list starts in by_card, and its sum
    float chunk[BLOCK + 1]; // the threads' parts of the sum by strength, then what is before each
    u32 seen[BLOCK / 32];   // by warp: 0 if the opponent gets here with none of its hands
    U4 at;                  // the node's p_off, p_cnt, cfv_slot and o_off
    F4 pay;                 // what a win, a loss and a tie pay
};

// T: so many threads of the block work, whole warps. The others have left.
template<int T>
__device__ __forceinline__ void up_show_node(
    float* ro, ShowSums& sums, u32 n,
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
    const int t = threadIdx.x, lane = t & 31;
    int m_o, lo_k, hi_k; // the thread's chunk by strength: lo_k to hi_k
    u32 card_base;
    u32 idx[4], pos[4];  // the first four entries it needs of o_idx and o_card_pos
    {
        const u32 slot = node_river_slot[n], src = rsrc_o[n];
        F4 pay;
        U4 of_node;
        if (t == 0) {
            pay.x = node_twin[n];
            pay.y = node_tlose[n];
            pay.z = node_ttie[n];
            pay.w = 0.f;
            of_node.z = cfv_slot[n];
        }
        const u16* row = reach_o_buf + (u64)src * nh_o + t;
        const u32* off = o_card_off + (u64)slot * 53;
        u16 r[4];
        #pragma unroll
        for (int h = 0; h < 4; h++) r[h] = t + h * T < nh_o ? row[h * T] : 0;
        m_o = o_cnt[slot];
        const u32 ob = o_off[slot];
        card_base = off[0];
        const u32 first = t < 52 ? off[t] : 0;
        if (t == 0) {
            of_node.x = p_off[slot];
            of_node.y = p_cnt[slot];
            of_node.w = ob;
            sums.at = of_node;
            sums.pay = pay;
        }
        // (chunks for BLOCK threads whatever T is: the order of the sum)
        const int chunk = (m_o + BLOCK - 1) / BLOCK;
        lo_k = t * chunk;
        hi_k = min(lo_k + chunk, m_o);
        const u32* by_strength = o_idx + (ob + lo_k);
        #pragma unroll
        for (int h = 0; h < 4; h++) idx[h] = lo_k + h < hi_k ? by_strength[h] : 0u;
        if (t < 52) sums.card[t].first = first - card_base;
        // whether the opponent gets here with none of the warp's hands (a win
        // that costs something would give the zeros a sign: no shortcut then)
        bool none = t != 0 || (int)__float_as_uint(pay.x) >= 0;
        #pragma unroll
        for (int h = 0; h < 4; h++) {
            if (t + h * T < nh_o) ro[t + h * T] = decode_reach_u16(r[h]);
            none &= r[h] == 0;
        }
        #pragma unroll 1
        for (int j = 4 * T; t + j < nh_o; j += T) {
            const u16 x = row[j];
            ro[t + j] = decode_reach_u16(x);
            none &= x == 0;
        }
        none = __all_sync(0xffffffffu, none);
        if (lane == 0) sums.seen[t >> 5] = none ? 0u : 1u;
        const u32* list = o_card_pos + (card_base + t);
        #pragma unroll
        for (int h = 0; h < 4; h++) pos[h] = t + h * T < 2 * m_o ? list[h * T] : 0u;
    }
    SYNC(T);

    float* by_rank = ro + nh_o;
    float* by_card = by_rank + 2 * m_o;
    {
        // zero my full cfv span (hands missing from this river's sorted list stay 0)
        float* cfv_n = cfv + (u64)sums.at.z * nh_max;
        #pragma unroll 1
        for (int i = t; i < nh_p; i += T) cfv_n[i] = 0.f;
        u32 any_seen = sums.seen[0];
        if (T > 32) any_seen |= sums.seen[1];
        if (T > 64) any_seen |= sums.seen[2];
        if (T > 96) any_seen |= sums.seen[3];
        if (any_seen == 0u) return;
        float acc = 0.f;
        #pragma unroll
        for (int h = 0; h < 4; h++)
            if (lo_k + h < hi_k) {
                const float r = ro[idx[h]];
                by_rank[lo_k + h] = r;
                acc += r;
            }
        #pragma unroll 1
        for (int k = lo_k + 4; k < hi_k; k++) {
            const float r = ro[o_idx[sums.at.w + k]];
            by_rank[k] = r;
            acc += r;
        }
        sums.chunk[t + 1] = acc;
    }
    SYNC(T);
    #pragma unroll
    for (int h = 0; h < 4; h++)
        if (t + h * T < 2 * m_o) by_card[t + h * T] = by_rank[pos[h]];
    #pragma unroll 1
    for (int j = t + 4 * T; j < 2 * m_o; j += 2 * T) {
        const u32* list = o_card_pos + (card_base + j);
        const bool two = j + T < 2 * m_o;
        const u32 pos0 = list[0], pos1 = two ? list[T] : 0u;
        by_card[j] = by_rank[pos0];
        if (two) by_card[j + T] = by_rank[pos1];
    }
    // the first hand's tables, on their way while the sums are made
    const int m_p = sums.at.y;
    const u32 pb = sums.at.x;
    const bool any = t < m_p;
    u32 i = any ? p_idx[pb + t] : 0u;
    u32 rb = any ? p_rank_bounds[pb + t] : 0u;
    u32 cb = any ? p_card_bounds[pb + t] : 0u;
    if (t < 32) {
        // what is before each chunk: a running sum over T chunks, four a lane
        const bool ok = lane < T / 4;
        const int base4 = lane * 4 + 1;
        const float v0 = ok ? sums.chunk[base4] : 0.f;
        const float v1 = ok ? v0 + sums.chunk[base4 + 1] : 0.f;
        const float v2 = ok ? v1 + sums.chunk[base4 + 2] : 0.f;
        const float v3 = ok ? v2 + sums.chunk[base4 + 3] : 0.f;
        float w = v3;
        #pragma unroll
        for (int o = 1; o < 32; o <<= 1) {
            const float other = __shfl_up_sync(0xffffffffu, w, o);
            if (lane >= o) w += other;
        }
        float prev = __shfl_up_sync(0xffffffffu, w, 1);
        if (lane == 0) {
            prev = 0.f;
            sums.chunk[0] = 0.f;
        }
        if (ok) {
            sums.chunk[base4]     = prev + v0;
            sums.chunk[base4 + 1] = prev + v1;
            sums.chunk[base4 + 2] = prev + v2;
            sums.chunk[base4 + 3] = prev + v3;
        }
    }
    SYNC(T);

    u32 cards = any ? (pc1[i] | (pc2[i] << 8)) : 0u;
    {
        const float base = sums.chunk[t];
        float acc = 0.f;
        #pragma unroll 1
        for (int k = lo_k; k < hi_k; k++) {
            acc += by_rank[k];
            by_rank[k] = acc + base;
        }
    }
    if (t < 52) {
        // a card's running sum, four words at a time where they are aligned
        float* x = by_card + sums.card[t].first;
        float* end = t < 51 ? by_card + sums.card[t + 1].first : by_card + 2 * m_o;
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
    SYNC(T);

    const float total = m_o > 0 ? by_rank[m_o - 1] : 0.f;
    #pragma unroll 1
    for (int k = t; k < m_p; k += T) {
        if (k != t) {
            i = p_idx[pb + k];
            rb = p_rank_bounds[pb + k];
            cb = p_card_bounds[pb + k];
            cards = pc1[i] | (pc2[i] << 8);
        }
        // the opponent's reach below and above the hand: first with one of its
        // two cards, then all of it less that
        float lower, higher, tot_c;
        {
            const CardSum c = sums.card[cards & 0xffu];
            const float* clist = by_card + c.first;
            const u32 l1 = cb & 0xffu, u1 = (cb >> 8) & 0xffu;
            lower = l1 > 0 ? clist[l1 - 1] : 0.f;
            higher = c.total - (u1 > 0 ? clist[u1 - 1] : 0.f);
            tot_c = c.total;
        }
        {
            const CardSum c = sums.card[cards >> 8];
            const float* clist = by_card + c.first;
            const u32 l2 = (cb >> 16) & 0xffu, u2 = cb >> 24;
            const float low2 = l2 > 0 ? clist[l2 - 1] : 0.f;
            const float high2 = c.total - (u2 > 0 ? clist[u2 - 1] : 0.f);
            lower += low2;
            higher += high2;
            tot_c += c.total;
        }
        {
            const u32 lb = rb & 0xffffu, ub = rb >> 16;
            const float low = lb > 0 ? by_rank[lb - 1] : 0.f;
            const float high = total - (ub > 0 ? by_rank[ub - 1] : 0.f);
            lower = low - lower;
            higher = high - higher;
        }
        const F4 pay = sums.pay;
        float v = FUSED(pay.x, lower, pay.y * higher);
        if (pay.z != 0.f) {
            const u32 sc = same_p[i];
            const float same_r = sc != SENTINEL ? ro[sc] : 0.f;
            const float valid = total - tot_c + same_r;
            const float tied = valid - lower - higher;
            v = FUSED(pay.z, tied, v);
        }
        cfv[(u64)sums.at.z * nh_max + i] = v;
    }
}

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
    extern __shared__ F4 shraw[];
    __shared__ ShowSums sums;
    // (the warps with a hand or with one of the 52 cards)
    const int most = max(max(nh_p, nh_o), 52);
    if (blockIdx.x >= (u32)count || (MAY_LEAVE && IDLE(most))) return;
    #define NODE(T) up_show_node<T>((float*)shraw, sums, nodes[start + blockIdx.x], \
        node_twin, node_tlose, node_ttie, node_river_slot, rsrc_o, reach_o_buf, \
        p_off, p_cnt, p_idx, p_rank_bounds, p_card_bounds, \
        o_off, o_cnt, o_idx, o_card_off, o_card_pos, \
        same_p, pc1, pc2, cfv_slot, cfv, nh_p, nh_o, nh_max)
    if (MAY_LEAVE && most <= 64) NODE(64);
    else if (MAY_LEAVE && most <= 96) NODE(96);
    else NODE(BLOCK);
    #undef NODE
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
