// Preflop solver CUDA kernels: level-synchronous CFR over the 169-class
// lattice, mirroring the CPU traversal in preflop/mod.rs exactly (the
// GPU-vs-CPU equivalence test depends on it).
//
// Layouts:
//  - reach: compact blocks; reach_src[node*np+q] names the current block.
//    Roots use blocks 0..np; each non-root node has one new actor block.
//  - val:   traverser values: val[val_slot[node]*169 + h]; terminals stay
//           persistent, action scratch alternates between tree depths
//  - arenas (regrets/strat): node.data_off + a*169 + h
//
// mode: 0 = update pass (sigma from regrets), 1 = average-strategy
// evaluation, 2 = best response vs the average strategy.

typedef unsigned int u32;
#define NC 169
#define MAX_NA 16
// The lanes of a block when a launch has many of them (`cfg` in gpu.rs; when it
// has few, every hand class gets a lane). Lane h then has the classes h, h + 64
// and, below 41, h + 128, and the kernels that read the most take the three at
// once: they wait for memory together and not one after the other.
#define PF_WIDE 64

// sigma for one (node, hand) from regrets (mode 0: max(r,0)/sum) or from
// strategy sums (modes 1/2), uniform when the sum vanishes — identical to
// current_strategy()/average_strategy() on the CPU.
__device__ __forceinline__ void node_sigma(
    const float* __restrict__ src, u32 off, int na, int h, float* out)
{
    float sum = 0.f;
    for (int a = 0; a < na; a++) {
        float v = src[off + (u32)a * NC + h];
        out[a] = v;
        sum += v;
    }
    if (sum > 1e-12f) {
        for (int a = 0; a < na; a++) out[a] /= sum;
    } else {
        float u = 1.f / (float)na;
        for (int a = 0; a < na; a++) out[a] = u;
    }
}

__device__ __forceinline__ void node_sigma_regret(
    const float* __restrict__ regrets, u32 off, int na, int h, float* out)
{
    float sum = 0.f;
    for (int a = 0; a < na; a++) {
        float v = regrets[off + (u32)a * NC + h];
        v = v > 0.f ? v : 0.f;
        out[a] = v;
        sum += v;
    }
    if (sum > 1e-12f) {
        for (int a = 0; a < na; a++) out[a] /= sum;
    } else {
        float u = 1.f / (float)na;
        for (int a = 0; a < na; a++) out[a] = u;
    }
}

// Root reach = class probability for every player.
extern "C" __global__ void pf_init_root(
    const float* __restrict__ cprob, float* reach, int np)
{
    int i = blockIdx.x * blockDim.x + threadIdx.x;
    int stride = gridDim.x * blockDim.x;
    int tot = np * NC;
    for (int k = i; k < tot; k += stride) reach[k] = cprob[k % NC];
}

// Per-node reach/value blocks are addressed in 64-bit (size_t): n * np * 169
// floats passes 2^32 on 40 GB cards long before the VRAM budget refuses the
// tree. Arena offsets stay u32 (the host refuses arenas beyond 2^32 entries).
// Down sweep over the action nodes of one level: compute sigma for
// this node, then write each child's actor reach. Other seats share their
// unchanged ancestor blocks through reach_src.
// src: 0 = learning node (regrets in the update pass, strategy sums when
// evaluating), 1 = frozen actor (strategy sums always — its average IS its
// play), 2 = forced sigma (point lock / profile) read from forced[foff..].
template<int NA>
__device__ __forceinline__ void pf_down_impl(
    u32 nd, int act, int runtime_na, u32 off, u32 cs, int src,
    const u32* __restrict__ children,
    const float* __restrict__ regrets, const float* __restrict__ strat,
    const u32* __restrict__ foff_arr, const float* __restrict__ forced,
    const u32* __restrict__ reach_src,
    float* reach, int np, int mode)
{
    const int na = NA == 0 ? runtime_na : NA;
    // The actor's reach here, and the blocks its reach at the children goes to.
    size_t own = (size_t)reach_src[(size_t)nd * np + act] * NC;
    u32 to[NA == 0 ? MAX_NA : NA];
    for (int a = 0; a < na; a++) to[a] = reach_src[(size_t)children[cs + a] * np + act];
    for (int h = threadIdx.x; h < NC; h += blockDim.x) {
        float r = reach[own + h];
        // A hand that does not get here gets to no child either. Often that is
        // true of a whole warp, which then reads no regrets.
        if (r == 0.f) {
            for (int a = 0; a < na; a++) reach[(size_t)to[a] * NC + h] = r;
            continue;
        }
        float sig[NA == 0 ? MAX_NA : NA];
        if (src == 2) {
            u32 fo = foff_arr[nd];
            for (int a = 0; a < na; a++) sig[a] = forced[fo + (u32)a * NC + h];
        } else if (src == 1 || mode != 0) {
            node_sigma(strat, off, na, h, sig);
        } else {
            node_sigma_regret(regrets, off, na, h, sig);
        }
        for (int a = 0; a < na; a++) reach[(size_t)to[a] * NC + h] = r * sig[a];
    }
}

extern "C" __global__ void pf_down(
    const u32* __restrict__ nodes, int start, int count,
    const int* __restrict__ actor_arr, const int* __restrict__ na_arr,
    const u32* __restrict__ off_arr, const u32* __restrict__ cstart_arr,
    const u32* __restrict__ children,
    const float* __restrict__ regrets, const float* __restrict__ strat,
    const int* __restrict__ src_arr, const u32* __restrict__ foff_arr,
    const float* __restrict__ forced,
    const u32* __restrict__ reach_src,
    float* reach, int np, int mode)
{
    if (blockIdx.x >= (u32)count) return;
    // Everything about the node is read before the branch on its actions.
    u32 nd = nodes[start + blockIdx.x];
    int act = actor_arr[nd], na = na_arr[nd], src = src_arr[nd];
    u32 off = off_arr[nd], cs = cstart_arr[nd];
    if (na == 2) pf_down_impl<2>(nd, act, na, off, cs, src, children, regrets, strat, foff_arr, forced, reach_src, reach, np, mode);
    else if (na == 3) pf_down_impl<3>(nd, act, na, off, cs, src, children, regrets, strat, foff_arr, forced, reach_src, reach, np, mode);
    else if (na == 4) pf_down_impl<4>(nd, act, na, off, cs, src, children, regrets, strat, foff_arr, forced, reach_src, reach, np, mode);
    else pf_down_impl<0>(nd, act, na, off, cs, src, children, regrets, strat, foff_arr, forced, reach_src, reach, np, mode);
}

// Compute each reach total using the original 256-lane addition tree. Only 169
// inputs exist, so one warp does it without barriers: the tree's first three
// steps (128, 64 and 32 lanes apart) join up to six inputs of a lane, and
// shuffles are the steps 16/8/4/2/1. Launch with 128 lanes: the other three
// warps leave at once.
extern "C" __global__ void pf_reach_mass(
    const float* __restrict__ reach, float* mass)
{
    u32 h = threadIdx.x;
    if (h >= 32) return;
    const float* r = reach + (size_t)blockIdx.x * NC + h;
    float last = 0.f;
    if (h + 160 < NC) last += r[160];
    // (0.f + x is the tree's own first step: it turns a negative zero positive)
    float a = (0.f + r[0]) + (0.f + r[128]), b = (0.f + r[32]) + last;
    float c = 0.f + r[64], d = 0.f + r[96];
    float sum = (a + c) + (b + d);
    #pragma unroll
    for (int step = 16; step > 0; step >>= 1) {
        float add = __shfl_down_sync(0xffffffff, sum, step);
        if (h < (u32)step) sum += add;
    }
    if (h == 0) mass[blockIdx.x] = sum;
}

// One normalized equity vector per distinct required opponent reach block.
// Each hero dot product keeps the original opponent-class accumulation order.
//
// Classes the opponent does not hold would add zero. In a launch of many blocks
// the first warp lists the others and the products run over the list, as
// strategies that are being learned leave most classes out of most ranges. In a
// launch of few the card has lanes to spare, and the list would only cost time.
extern "C" __global__ void pf_equities(
    const u32* __restrict__ work, u32 start,
    const u32* __restrict__ blocks, const float* __restrict__ eqtab,
    const float* __restrict__ reach, const float* __restrict__ mass,
    float* cache)
{
    u32 slot = work[start + blockIdx.x];
    u32 block = blocks[slot];
    float total = mass[block];
    float* out = cache + (size_t)slot * NC;
    if (!(total > 0.f)) {
        for (u32 h = threadIdx.x; h < NC; h += blockDim.x) out[h] = 0.f;
        return;
    }
    __shared__ float rq[NC];
    u32 h = threadIdx.x;
    if (blockDim.x != PF_WIDE) {
        for (u32 j = h; j < NC; j += blockDim.x) rq[j] = reach[(size_t)block * NC + j];
        __syncthreads();
        for (; h < NC; h += blockDim.x) {
            float d = 0.f;
            #pragma unroll 8
            for (u32 j = 0; j < NC; j++) d += eqtab[j * NC + h] * rq[j];
            out[h] = d / total;
        }
        return;
    }
    // The classes held, in order: their reach and their row in the table.
    __shared__ u32 row[NC];
    __shared__ u32 held;
    if (h < 32) {
        u32 before = 0;
        for (u32 tile = 0; tile < NC; tile += 32) {
            u32 j = tile + h;
            float r = j < NC ? reach[(size_t)block * NC + j] : 0.f;
            u32 upto = r != 0.f; // of this tile's classes up to this lane's, those held
            #pragma unroll
            for (int step = 1; step < 32; step <<= 1) {
                u32 add = __shfl_up_sync(0xffffffff, upto, step);
                if (h >= (u32)step) upto += add;
            }
            if (r != 0.f) {
                rq[before + upto - 1] = r;
                row[before + upto - 1] = j * NC;
            }
            before += __shfl_sync(0xffffffff, upto, 31);
        }
        if (h == 0) held = before;
    }
    __syncthreads();
    const bool third = h + 2 * PF_WIDE < NC;
    float d = 0.f, d1 = 0.f, d2 = 0.f;
    for (u32 i = 0; i < held; i++) {
        const float* line = eqtab + row[i] + h;
        float r = rq[i];
        d += line[0] * r;
        d1 += line[PF_WIDE] * r;
        if (third) d2 += line[2 * PF_WIDE] * r;
    }
    out[h] = d / total;
    out[h + PF_WIDE] = d1 / total;
    if (third) out[h + 2 * PF_WIDE] = d2 / total;
}

// Reset the scratch before each traverser. No host readback or dynamic launch.
extern "C" __global__ void pf_multiway_clear_active(u32* active, u32 count)
{
    u32 slot = blockIdx.x * blockDim.x + threadIdx.x;
    if (slot < count) active[slot] = 0;
}

// Counterfactual probability excludes p, but includes folded opponents.
// Zero own reach MUST NOT prune a counterfactual value/regret update.
extern "C" __global__ void pf_multiway_prepare(
    const u32* __restrict__ terms, u32 count, int p, int np,
    const int* __restrict__ live, const u32* __restrict__ reach_src,
    const float* __restrict__ reach_mass, const u32* __restrict__ slots,
    u32* active, float* terminal_prob, int gate)
{
    u32 index = blockIdx.x * blockDim.x + threadIdx.x;
    if (index >= count) return;
    u32 nd = terms[index];
    int lv = live[nd];
    if (!((lv >> p) & 1)) { terminal_prob[index] = 0.f; return; }
    float prob = 1.f;
    // Identical order and float arithmetic to the former per-batch calculation.
    for (int q = 0; q < np; q++) {
        if (q == p) continue;
        u32 source = reach_src[(size_t)nd * np + q];
        prob *= reach_mass[source];
    }
    terminal_prob[index] = prob;
    if (prob <= 0.f || !gate) return;
    for (int q = 0; q < np; q++) {
        if (q == p || !((lv >> q) & 1)) continue;
        u32 source = reach_src[(size_t)nd * np + q];
        // Multiple terminals may need a slot. Atomic writes avoid a data race.
        atomicExch(active + slots[source], 1u);
    }
}

// Keep the original f32 division, but perform it once per needed reach/hand
// rather than once per particle. No approximate reciprocal or fast-divide intrinsic.
extern "C" __global__ void pf_multiway_normalize(
    const u32* __restrict__ work, u32 start, const u32* __restrict__ blocks,
    const float* __restrict__ reach, const float* __restrict__ mass,
    const u32* __restrict__ active, int gate, int compact, float* normalized)
{
    u32 slot = work[start + blockIdx.x];
    if (gate && !active[slot]) return;
    u32 block = blocks[slot];
    if (mass[block] <= 0.f) return;
    for (u32 h = threadIdx.x; h < NC; h += blockDim.x) {
        normalized[(size_t)(compact ? blockIdx.x : slot) * NC + h] = reach[(size_t)block * NC + h] / mass[block];
    }
}

// Inclusive scan in particle rank order, cached as an exclusive 170-entry
// CDF. 4 independent warps handle 4 particles for the same reach.
extern "C" __global__ void pf_multiway_cdf(
    const u32* __restrict__ work, u32 start,
    const u32* __restrict__ blocks, const u32* __restrict__ order,
    const float* __restrict__ normalized, const float* __restrict__ mass,
    const u32* __restrict__ active, int gate, int compact,
    float* cdf, u32 sample_start, u32 sample_count, u32 batch_capacity)
{
    u32 slot = work[start + blockIdx.x];
    if (gate && !active[slot]) return;
    u32 block = blocks[slot];
    u32 local = blockIdx.y * 4 + threadIdx.x / 32;
    if (local >= sample_count || mass[block] <= 0.f) return;
    u32 particle = sample_start + local;
    u32 lane = threadIdx.x & 31;
    size_t base = ((size_t)(compact ? blockIdx.x : slot) * batch_capacity + local) * (NC + 1);
    if (lane == 0) cdf[base] = 0.f;
    float carry = 0.f;
    for (u32 tile = 0; tile < NC; tile += 32) {
        u32 index = tile + lane;
        float value = index < NC
            ? normalized[(size_t)(compact ? blockIdx.x : slot) * NC + order[(size_t)particle * NC + index]] : 0.f;
        #pragma unroll
        for (int step = 1; step < 32; step <<= 1) {
            float add = __shfl_up_sync(0xffffffff, value, step);
            if (lane >= (u32)step) value += add;
        }
        if (index < NC) cdf[base + index + 1] = carry + value;
        carry += __shfl_sync(0xffffffff, value, 31);
    }
}

// Memory-constrained fallback. Keep a separate entry point so the preferred
// normalized kernel pays no runtime branch/register cost for the fallback.
extern "C" __global__ void pf_multiway_cdf_direct(
    const u32* __restrict__ work, u32 start,
    const u32* __restrict__ blocks, const u32* __restrict__ order,
    const float* __restrict__ reach, const float* __restrict__ mass,
    const u32* __restrict__ active, int gate, int compact,
    float* cdf, u32 sample_start, u32 sample_count, u32 batch_capacity)
{
    u32 slot = work[start + blockIdx.x];
    if (gate && !active[slot]) return;
    u32 block = blocks[slot];
    u32 local = blockIdx.y * 4 + threadIdx.x / 32;
    if (local >= sample_count || mass[block] <= 0.f) return;
    u32 particle = sample_start + local;
    u32 lane = threadIdx.x & 31;
    size_t base = ((size_t)(compact ? blockIdx.x : slot) * batch_capacity + local) * (NC + 1);
    if (lane == 0) cdf[base] = 0.f;
    float carry = 0.f;
    for (u32 tile = 0; tile < NC; tile += 32) {
        u32 index = tile + lane;
        float value = index < NC
            ? reach[(size_t)block * NC + order[(size_t)particle * NC + index]] / mass[block] : 0.f;
        #pragma unroll
        for (int step = 1; step < 32; step <<= 1) {
            float add = __shfl_up_sync(0xffffffff, value, step);
            if (lane >= (u32)step) value += add;
        }
        if (index < NC) cdf[base + index + 1] = carry + value;
        carry += __shfl_sync(0xffffffff, value, 31);
    }
}

#ifndef PF_PACKED_SIDE_POTS
// Five-point Gauss-Legendre integration on [0,1]. With at most eight
// opponents the product of (strictly-lower mass + t * tied mass) has degree
// at most eight, so this integrates every tied winner's 1/(ties+1) share.
__constant__ float PF_MW_T[5] = {
    0.046910077030668f, 0.230765344947158f, 0.5f,
    0.769234655052842f, 0.953089922969332f
};
__constant__ float PF_MW_W[5] = {
    0.118463442528095f, 0.239314335249683f, 0.284444444444444f,
    0.239314335249683f, 0.118463442528095f
};
__constant__ float PF_MW_T2[2] = {0.211324865405187f, 0.788675134594813f};
__constant__ float PF_MW_W2[2] = {0.5f, 0.5f};
__constant__ float PF_MW_T3[3] = {0.112701665379258f, 0.5f, 0.887298334620742f};
__constant__ float PF_MW_W3[3] = {0.277777777777778f, 0.444444444444444f, 0.277777777777778f};
__constant__ float PF_MW_T4[4] = {0.069431844202974f, 0.330009478207572f, 0.669990521792428f, 0.930568155797026f};
__constant__ float PF_MW_W4[4] = {0.173927422568727f, 0.326072577431273f, 0.326072577431273f, 0.173927422568727f};

template<int Q, int O>
__device__ __forceinline__ float pf_multiway_sum(
    u32 h, const size_t* opponent_bases, const float* cdf,
    const u32* lower, const u32* upper,
    u32 sample_start, u32 sample_count)
{
    float sum = 0.f;
    for (u32 local = 0; local < sample_count; local++) {
        size_t hand = (size_t)(sample_start + local) * NC + h;
        u32 lo = lower[hand], hi = upper[hand];
        float product[Q];
        #pragma unroll
        for (int t = 0; t < Q; t++) product[t] = 1.f;
        #pragma unroll
        for (int q = 0; q < O; q++) {
            size_t base = opponent_bases[q] + (size_t)local * (NC + 1);
            float less = cdf[base + lo];
            float equal = fmaxf(0.f, cdf[base + hi] - less);
            #pragma unroll
            for (int t = 0; t < Q; t++) {
                float point = Q == 2 ? PF_MW_T2[t] : Q == 3 ? PF_MW_T3[t] : Q == 4 ? PF_MW_T4[t] : PF_MW_T[t];
                product[t] *= less + point * equal;
            }
        }
        #pragma unroll
        for (int t = 0; t < Q; t++) {
            float weight = Q == 2 ? PF_MW_W2[t] : Q == 3 ? PF_MW_W3[t] : Q == 4 ? PF_MW_W4[t] : PF_MW_W[t];
            sum += weight * product[t];
        }
    }
    return sum;
}

extern "C" __global__ void pf_multiway_terminal(
    const u32* __restrict__ terms, int p, int np,
    const int* __restrict__ live, const float* __restrict__ pots,
    const float* __restrict__ invested, const u32* __restrict__ reach_src,
    const float* __restrict__ terminal_prob,
    const u32* __restrict__ slots, const u32* __restrict__ compact_slots,
    u32 union_slots, int compact, const float* __restrict__ cdf,
    const u32* __restrict__ lower, const u32* __restrict__ upper,
    u32 sample_start, u32 sample_count, u32 batch_capacity, u32 samples,
    const u32* __restrict__ val_slot, float* val)
{
    u32 nd = terms[blockIdx.x];
    int lv = live[nd];
    if (!((lv >> p) & 1)) return; // already handled by the ordinary terminal
    __shared__ float prob;
    __shared__ size_t opponent_bases[9];
    __shared__ int nopponents;
    if (threadIdx.x == 0) {
        prob = terminal_prob[blockIdx.x];
        nopponents = 0;
        if (!(prob <= 0.f)) {
            for (int q = 0; q < np; q++) {
                if (q == p || !((lv >> q) & 1)) continue;
                u32 source = reach_src[(size_t)nd * np + q];
                u32 global_slot = slots[source];
                u32 cdf_slot = compact
                    ? compact_slots[(size_t)p * union_slots + global_slot] : global_slot;
                // Cast before multiplying: large CDF caches exceed 32-bit offsets.
                opponent_bases[nopponents++] = (size_t)cdf_slot * batch_capacity * (NC + 1);
            }
        }
    }
    __syncthreads();
    for (u32 h = threadIdx.x; h < NC; h += blockDim.x) {
        size_t at = (size_t)val_slot[nd] * NC + h;
        if (prob <= 0.f) { if (sample_start == 0) val[at] = 0.f; continue; }
        // Q-point Gauss is exact through degree 2Q-1. The degree here is the
        // number of opponents, so common 3/4-player pots need only two points.
        // Live multiway terminals have exactly 2..8 opponents. The switch
        // is block-uniform; each specialization preserves ascending q order.
        float sum;
        switch (nopponents) {
            case 2: sum = pf_multiway_sum<2, 2>(h, opponent_bases, cdf, lower, upper, sample_start, sample_count); break;
            case 3: sum = pf_multiway_sum<2, 3>(h, opponent_bases, cdf, lower, upper, sample_start, sample_count); break;
            case 4: sum = pf_multiway_sum<3, 4>(h, opponent_bases, cdf, lower, upper, sample_start, sample_count); break;
            case 5: sum = pf_multiway_sum<3, 5>(h, opponent_bases, cdf, lower, upper, sample_start, sample_count); break;
            case 6: sum = pf_multiway_sum<4, 6>(h, opponent_bases, cdf, lower, upper, sample_start, sample_count); break;
            case 7: sum = pf_multiway_sum<4, 7>(h, opponent_bases, cdf, lower, upper, sample_start, sample_count); break;
            default: sum = pf_multiway_sum<5, 8>(h, opponent_bases, cdf, lower, upper, sample_start, sample_count); break; // eight opponents
        }
        float increment = prob * pots[nd] * sum / (float)samples;
        if (sample_start == 0)
            val[at] = increment - prob * invested[(size_t)nd * np + p];
        else
            val[at] += increment;
    }
}

// Minimum-memory compatibility entry: no active/probability/normalization metadata.
extern "C" __global__ void pf_multiway_terminal_minimal(
    const u32* __restrict__ terms, int p, int np,
    const int* __restrict__ live, const float* __restrict__ pots,
    const float* __restrict__ invested, const u32* __restrict__ reach_src,
    const float* __restrict__ reach_mass,
    const u32* __restrict__ slots, const u32* __restrict__ compact_slots,
    u32 union_slots, int compact, const float* __restrict__ cdf,
    const u32* __restrict__ lower, const u32* __restrict__ upper,
    u32 sample_start, u32 sample_count, u32 batch_capacity, u32 samples,
    const u32* __restrict__ val_slot, float* val)
{
    u32 nd = terms[blockIdx.x];
    int lv = live[nd];
    if (!((lv >> p) & 1)) return; // already handled by the ordinary terminal
    __shared__ float prob;
    __shared__ size_t opponent_bases[9];
    __shared__ int nopponents;
    if (threadIdx.x == 0) {
        // Same ascending opponent order as original/prepared probability.
        // Includes folded opponents, never own reach; refreshed every batch.
        prob = 1.f;
        for (int q = 0; q < np; q++) {
            if (q == p) continue;
            prob *= reach_mass[reach_src[(size_t)nd * np + q]];
        }
        nopponents = 0;
        if (!(prob <= 0.f)) {
            for (int q = 0; q < np; q++) {
                if (q == p || !((lv >> q) & 1)) continue;
                u32 source = reach_src[(size_t)nd * np + q];
                u32 global_slot = slots[source];
                u32 cdf_slot = compact
                    ? compact_slots[(size_t)p * union_slots + global_slot] : global_slot;
                // Cast before multiplying: large CDF caches exceed 32-bit offsets.
                opponent_bases[nopponents++] = (size_t)cdf_slot * batch_capacity * (NC + 1);
            }
        }
    }
    __syncthreads();
    for (u32 h = threadIdx.x; h < NC; h += blockDim.x) {
        size_t at = (size_t)val_slot[nd] * NC + h;
        if (prob <= 0.f) { if (sample_start == 0) val[at] = 0.f; continue; }
        // Q-point Gauss is exact through degree 2Q-1. The degree here is the
        // number of opponents, so common 3/4-player pots need only two points.
        // Live multiway terminals have exactly 2..8 opponents. The switch
        // is block-uniform; each specialization preserves ascending q order.
        float sum;
        switch (nopponents) {
            case 2: sum = pf_multiway_sum<2, 2>(h, opponent_bases, cdf, lower, upper, sample_start, sample_count); break;
            case 3: sum = pf_multiway_sum<2, 3>(h, opponent_bases, cdf, lower, upper, sample_start, sample_count); break;
            case 4: sum = pf_multiway_sum<3, 4>(h, opponent_bases, cdf, lower, upper, sample_start, sample_count); break;
            case 5: sum = pf_multiway_sum<3, 5>(h, opponent_bases, cdf, lower, upper, sample_start, sample_count); break;
            case 6: sum = pf_multiway_sum<4, 6>(h, opponent_bases, cdf, lower, upper, sample_start, sample_count); break;
            case 7: sum = pf_multiway_sum<4, 7>(h, opponent_bases, cdf, lower, upper, sample_start, sample_count); break;
            default: sum = pf_multiway_sum<5, 8>(h, opponent_bases, cdf, lower, upper, sample_start, sample_count); break; // eight opponents
        }
        float increment = prob * pots[nd] * sum / (float)samples;
        if (sample_start == 0)
            val[at] = increment - prob * invested[(size_t)nd * np + p];
        else
            val[at] += increment;
    }
}

#endif

// Terminal values for traverser p. kind: 1 = fold win, 2 = pot share.
// One block per terminal; threads stride over the 169 classes.
// calib[nd] != 0 marks a heads-up pot-share terminal with chips behind
// priced by the calibrated realization fit (terminal_value() on the CPU):
// share = GROSS pot x equity x clamp(cbase[h] * rw, clip_lo, clip_hi) — no
// rake deduction (the fit is net-of-rake already) and no pot cap.
template<int NP>
__device__ __forceinline__ void pf_terminal_impl(
    const u32* __restrict__ terms, int count, int p, int runtime_np,
    const int* __restrict__ kind_arr, const int* __restrict__ live_arr,
    const int* __restrict__ winner_arr,
    const float* __restrict__ potf, const float* __restrict__ pots,
    const float* __restrict__ inv, const float* __restrict__ rw,
    const float* __restrict__ potg, const int* __restrict__ calib,
    const float* __restrict__ cbase, float clip_lo, float clip_hi,
    const float* __restrict__ eqtab,
    const u32* __restrict__ reach_src,
    const float* __restrict__ reach,
    const float* __restrict__ reach_mass,
    const u32* __restrict__ eq_slots, const float* __restrict__ eq_cache,
    int use_eq_cache, unsigned long long eq_cache_stride, int use_multiway, const u32* __restrict__ val_slot, float* val)
{
    const int np = NP == 0 ? runtime_np : NP;
    if (blockIdx.x >= (u32)count) return;
    u32 nd = terms[blockIdx.x];
    int k = kind_arr[nd];
    int lv = live_arr[nd];
    // Bit 0: coupled multiway kernel fills live 3+ way terminals.
    // Bit 1: card removal (or side-pot) kernel immediately overwrites live HU pot-share terminals.
    // Bit 2: exact 3-way table (or side-pot) kernel immediately overwrites live 3-way pot-share terminals.
    if ((use_multiway & 1) && k == 2 && __popc((u32)lv) >= 3 && ((lv >> p) & 1)) return;
    if ((use_multiway & 2) && k == 2 && __popc((u32)lv) == 2 && ((lv >> p) & 1)) return;
    if ((use_multiway & 4) && k == 2 && __popc((u32)lv) == 3 && ((lv >> p) & 1)) return;
    // Generic seat counts otherwise spill dynamically indexed masses.
    // Keep the faster direct-register path for the specialized 2/6/8 kernels.
    __shared__ float block_mass[10];
    __shared__ float block_prob;
    float private_mass[NP == 0 ? 1 : NP];
    float* mass = NP == 0 ? block_mass : private_mass;
    float prob;
    if (NP == 0) {
        if (threadIdx.x == 0) {
            for (int q = 0; q < np; q++)
                if (q != p) mass[q] = reach_mass[reach_src[(size_t)nd * np + q]];
            float value = 1.f;
            for (int q = 0; q < np; q++)
                if (q != p) value *= mass[q];
            block_prob = value;
        }
        __syncthreads();
        prob = block_prob;
    } else {
        for (int q = 0; q < np; q++)
            if (q != p) mass[q] = reach_mass[reach_src[(size_t)nd * np + q]];
        prob = 1.f;
        for (int q = 0; q < np; q++)
            if (q != p) prob *= mass[q];
    }
    float invp = inv[(size_t)nd * np + p];
    for (int h = threadIdx.x; h < NC; h += blockDim.x) {
        float v;
        if (prob <= 0.f) {
            v = 0.f;
        } else if (k == 1) {
            v = prob * ((winner_arr[nd] == p) ? (potf[nd] - invp) : -invp);
        } else if (!((lv >> p) & 1)) {
            v = prob * (-invp);
        } else {
            float eqp = 1.f;
            for (int q = 0; q < np; q++) {
                if (q == p || !((lv >> q) & 1) || mass[q] <= 0.f) continue;
                u32 block = reach_src[(size_t)nd * np + q];
                float equity;
                if (use_eq_cache) {
                    equity = eq_cache[(size_t)eq_slots[block] * NC + h];
                } else {
                    const float* rq = reach + (size_t)block * NC;
                    float d = 0.f;
                    for (int j = 0; j < NC; j++) d += eqtab[(u32)j * NC + h] * rq[j];
                    equity = d / mass[q];
                }
                if (calib[nd] == 2) {
                    float w = rw[(size_t)nd * np + p];
                    int channel = w < 1.f ? 1 : 2;
                    float relative;
                    if (use_eq_cache) {
                        relative = eq_cache[(size_t)channel*eq_cache_stride + (size_t)eq_slots[block]*NC+h];
                    } else {
                        const float* rq = reach + (size_t)block*NC;
                        const float* table = eqtab + channel*NC*NC;
                        float d=0.f;
                        for (int j=0;j<NC;j++) d += table[j*NC+h]*rq[j];
                        relative=d/mass[q];
                    }
                    float blend=fminf(fabsf(w-1.f)/0.08f,1.f);
                    equity += blend*(relative-equity);
                }
                eqp *= equity;
            }
            float w = rw[(size_t)nd * np + p];
            float share;
            if (calib[nd] == 2) {
                share = pots[nd] * eqp;
            } else if (calib[nd]) {
                float r = cbase[h] * w;
                r = r < clip_lo ? clip_lo : (r > clip_hi ? clip_hi : r);
                share = potg[nd] * eqp * r;
            } else {
                float pe = pots[nd];
                share = pe * eqp * w;
                if (share > pe) share = pe;
            }
            v = prob * (share - invp);
        }
        val[(size_t)val_slot[nd] * NC + h] = v;
    }
}

extern "C" __global__ void pf_terminal(
    const u32* __restrict__ terms, int count, int p, int np,
    const int* __restrict__ kind_arr, const int* __restrict__ live_arr,
    const int* __restrict__ winner_arr,
    const float* __restrict__ potf, const float* __restrict__ pots,
    const float* __restrict__ inv, const float* __restrict__ rw,
    const float* __restrict__ potg, const int* __restrict__ calib,
    const float* __restrict__ cbase, float clip_lo, float clip_hi,
    const float* __restrict__ eqtab,
    const u32* __restrict__ reach_src,
    const float* __restrict__ reach,
    const float* __restrict__ reach_mass,
    const u32* __restrict__ eq_slots, const float* __restrict__ eq_cache,
    int use_eq_cache, unsigned long long eq_cache_stride, int use_multiway, const u32* __restrict__ val_slot, float* val)
{
    pf_terminal_impl<0>(terms, count, p, np, kind_arr, live_arr, winner_arr, potf, pots, inv, rw, potg, calib, cbase, clip_lo, clip_hi, eqtab, reach_src, reach, reach_mass, eq_slots, eq_cache, use_eq_cache, eq_cache_stride, use_multiway, val_slot, val);
}

extern "C" __global__ void pf_terminal_2(
    const u32* __restrict__ terms, int count, int p, int np,
    const int* __restrict__ kind_arr, const int* __restrict__ live_arr,
    const int* __restrict__ winner_arr,
    const float* __restrict__ potf, const float* __restrict__ pots,
    const float* __restrict__ inv, const float* __restrict__ rw,
    const float* __restrict__ potg, const int* __restrict__ calib,
    const float* __restrict__ cbase, float clip_lo, float clip_hi,
    const float* __restrict__ eqtab,
    const u32* __restrict__ reach_src,
    const float* __restrict__ reach,
    const float* __restrict__ reach_mass,
    const u32* __restrict__ eq_slots, const float* __restrict__ eq_cache,
    int use_eq_cache, unsigned long long eq_cache_stride, int use_multiway, const u32* __restrict__ val_slot, float* val)
{
    pf_terminal_impl<2>(terms, count, p, np, kind_arr, live_arr, winner_arr, potf, pots, inv, rw, potg, calib, cbase, clip_lo, clip_hi, eqtab, reach_src, reach, reach_mass, eq_slots, eq_cache, use_eq_cache, eq_cache_stride, use_multiway, val_slot, val);
}

extern "C" __global__ void pf_terminal_6(
    const u32* __restrict__ terms, int count, int p, int np,
    const int* __restrict__ kind_arr, const int* __restrict__ live_arr,
    const int* __restrict__ winner_arr,
    const float* __restrict__ potf, const float* __restrict__ pots,
    const float* __restrict__ inv, const float* __restrict__ rw,
    const float* __restrict__ potg, const int* __restrict__ calib,
    const float* __restrict__ cbase, float clip_lo, float clip_hi,
    const float* __restrict__ eqtab,
    const u32* __restrict__ reach_src,
    const float* __restrict__ reach,
    const float* __restrict__ reach_mass,
    const u32* __restrict__ eq_slots, const float* __restrict__ eq_cache,
    int use_eq_cache, unsigned long long eq_cache_stride, int use_multiway, const u32* __restrict__ val_slot, float* val)
{
    pf_terminal_impl<6>(terms, count, p, np, kind_arr, live_arr, winner_arr, potf, pots, inv, rw, potg, calib, cbase, clip_lo, clip_hi, eqtab, reach_src, reach, reach_mass, eq_slots, eq_cache, use_eq_cache, eq_cache_stride, use_multiway, val_slot, val);
}

extern "C" __global__ void pf_terminal_8(
    const u32* __restrict__ terms, int count, int p, int np,
    const int* __restrict__ kind_arr, const int* __restrict__ live_arr,
    const int* __restrict__ winner_arr,
    const float* __restrict__ potf, const float* __restrict__ pots,
    const float* __restrict__ inv, const float* __restrict__ rw,
    const float* __restrict__ potg, const int* __restrict__ calib,
    const float* __restrict__ cbase, float clip_lo, float clip_hi,
    const float* __restrict__ eqtab,
    const u32* __restrict__ reach_src,
    const float* __restrict__ reach,
    const float* __restrict__ reach_mass,
    const u32* __restrict__ eq_slots, const float* __restrict__ eq_cache,
    int use_eq_cache, unsigned long long eq_cache_stride, int use_multiway, const u32* __restrict__ val_slot, float* val)
{
    pf_terminal_impl<8>(terms, count, p, np, kind_arr, live_arr, winner_arr, potf, pots, inv, rw, potg, calib, cbase, clip_lo, clip_hi, eqtab, reach_src, reach, reach_mass, eq_slots, eq_cache, use_eq_cache, eq_cache_stride, use_multiway, val_slot, val);
}

// Up sweep over the action nodes of one level (bottom-up): combine child
// values; at the traverser's LEARNING nodes (src == 0) in mode 0 also apply
// the regret and (reach-weighted) strategy-sum updates. Best response
// (mode 2) still maxes at a frozen/forced traverser's nodes: that gap is
// the seat's bleed against its pinned strategy, as on the CPU. Mode 3
// measures adaptive-profile convergence: deviate only at learning nodes.
template<int NA>
__device__ __forceinline__ void pf_up_impl(
    const u32* __restrict__ nodes, int start, int count, int p, int np, int mode,
    const int* __restrict__ actor_arr, const int* __restrict__ na_arr,
    const u32* __restrict__ off_arr, const u32* __restrict__ cstart_arr,
    const u32* __restrict__ children, const int* __restrict__ src_arr,
    const u32* __restrict__ foff_arr, const float* __restrict__ forced,
    const u32* __restrict__ reach_src,
    const float* __restrict__ reach,
    float* regrets, float* strat, const u32* __restrict__ val_slot, float* val)
{
    if (blockIdx.x >= (u32)count) return;
    u32 nd = nodes[start + blockIdx.x];
    int act = actor_arr[nd];
    const int na = NA == 0 ? na_arr[nd] : NA;
    u32 off = off_arr[nd];
    u32 cs = cstart_arr[nd];
    int src = src_arr[nd];
    int learning = src == 0;
    if (NA != 0 && act != p && blockDim.x == PF_WIDE) {
        // Another seat decides here: the children's values add up.
        const u32 h = threadIdx.x;
        const bool third = h + 2 * PF_WIDE < NC;
        float v[NA == 0 ? 1 : NA], v1[NA == 0 ? 1 : NA], v2[NA == 0 ? 1 : NA];
        for (int a = 0; a < NA; a++) {
            const float* child = val + (size_t)val_slot[children[cs + a]] * NC + h;
            v[a] = child[0];
            v1[a] = child[PF_WIDE];
            v2[a] = third ? child[2 * PF_WIDE] : 0.f;
        }
        float out = 0.f, out1 = 0.f, out2 = 0.f;
        for (int a = 0; a < NA; a++) {
            out += v[a];
            out1 += v1[a];
            out2 += v2[a];
        }
        float* mine = val + (size_t)val_slot[nd] * NC + h;
        mine[0] = out;
        mine[PF_WIDE] = out1;
        if (third) mine[2 * PF_WIDE] = out2;
        return;
    }
    for (int h = threadIdx.x; h < NC; h += blockDim.x) {
        float out;
        if (act == p) {
            if (mode == 2 || (mode == 3 && learning)) {
                out = -3.0e38f;
                for (int a = 0; a < na; a++) {
                    float v = val[(size_t)val_slot[children[cs + a]] * NC + h];
                    if (v > out) out = v;
                }
            } else {
                // This node's arenas have not been updated yet in the up
                // sweep. Recompute the exact down-sweep probabilities here
                // instead of storing a full arena at every player's sweep.
                float sig[NA == 0 ? MAX_NA : NA];
                if (src == 2) {
                    u32 fo = foff_arr[nd];
                    for (int a = 0; a < na; a++) sig[a] = forced[fo + (u32)a * NC + h];
                } else if (src == 1 || mode != 0) {
                    node_sigma(strat, off, na, h, sig);
                } else {
                    node_sigma_regret(regrets, off, na, h, sig);
                }
                float v[NA == 0 ? MAX_NA : NA];
                for (int a = 0; a < na; a++)
                    v[a] = val[(size_t)val_slot[children[cs + a]] * NC + h];
                out = 0.f;
                for (int a = 0; a < na; a++) out += sig[a] * v[a];
                if (mode == 0 && learning) {
                    float rp = reach[(size_t)reach_src[(size_t)nd * np + p] * NC + h];
                    for (int a = 0; a < na; a++) regrets[off + (u32)a * NC + h] += v[a] - out;
                    // A hand that does not get here adds nothing to its sums.
                    if (rp != 0.f)
                        for (int a = 0; a < na; a++) strat[off + (u32)a * NC + h] += rp * sig[a];
                }
            }
        } else {
            out = 0.f;
            for (int a = 0; a < na; a++)
                out += val[(size_t)val_slot[children[cs + a]] * NC + h];
        }
        val[(size_t)val_slot[nd] * NC + h] = out;
    }
}

extern "C" __global__ void pf_up(
    const u32* __restrict__ nodes, int start, int count, int p, int np, int mode,
    const int* __restrict__ actor_arr, const int* __restrict__ na_arr,
    const u32* __restrict__ off_arr, const u32* __restrict__ cstart_arr,
    const u32* __restrict__ children, const int* __restrict__ src_arr,
    const u32* __restrict__ foff_arr, const float* __restrict__ forced,
    const u32* __restrict__ reach_src,
    const float* __restrict__ reach,
    float* regrets, float* strat, const u32* __restrict__ val_slot, float* val)
{
    if (blockIdx.x >= (u32)count) return;
    const int na = na_arr[nodes[start + blockIdx.x]];
    if (na == 2) pf_up_impl<2>(nodes, start, count, p, np, mode, actor_arr, na_arr, off_arr, cstart_arr, children, src_arr, foff_arr, forced, reach_src, reach, regrets, strat, val_slot, val);
    else if (na == 3) pf_up_impl<3>(nodes, start, count, p, np, mode, actor_arr, na_arr, off_arr, cstart_arr, children, src_arr, foff_arr, forced, reach_src, reach, regrets, strat, val_slot, val);
    else if (na == 4) pf_up_impl<4>(nodes, start, count, p, np, mode, actor_arr, na_arr, off_arr, cstart_arr, children, src_arr, foff_arr, forced, reach_src, reach, regrets, strat, val_slot, val);
    else pf_up_impl<0>(nodes, start, count, p, np, mode, actor_arr, na_arr, off_arr, cstart_arr, children, src_arr, foff_arr, forced, reach_src, reach, regrets, strat, val_slot, val);
}

// DCFR discounting, one block per action node (matches iterate() on the
// CPU): regrets always; strategy sums except at a frozen actor's nodes,
// whose sums receive no additions and ARE its play — decaying them would
// underflow the average to uniform. A frozen seat's forced node (point
// lock or profile bucket) has src == 2 rather than 1, so check frozen_mask too.
extern "C" __global__ void pf_discount_nodes(
    const u32* __restrict__ nodes, int count,
    const int* __restrict__ actor_arr, const int* __restrict__ na_arr,
    const u32* __restrict__ off_arr, const int* __restrict__ src_arr,
    u32 frozen_mask,
    float* regrets, float* strat, float pos, float neg, float sd)
{
    if (blockIdx.x >= (u32)count) return;
    u32 nd = nodes[blockIdx.x];
    int len = na_arr[nd] * NC;
    u32 off = off_arr[nd];
    int frozen = (src_arr[nd] == 1) || (((frozen_mask >> actor_arr[nd]) & 1u) != 0);
    for (int k = threadIdx.x; k < len; k += blockDim.x) {
        float r = regrets[off + k];
        regrets[off + k] = r * (r > 0.f ? pos : neg);
        if (!frozen) strat[off + k] *= sd;
    }
}

// ---- Exact 3-way table (three_way_table_v1) --------------------------------
// Stage normalized opponent ranges and their nonzero class indices once per
// block in shared memory. Caller must ensure all threads in the block enter.
__device__ __forceinline__ void pf_three_way_stage(
    const float* __restrict__ ra, float ma, const float* __restrict__ rb, float mb,
    float* s_da, float* s_db, unsigned short* nz_a, unsigned short* nz_b,
    int* na_nz, int* nb_nz)
{
    for (int i = threadIdx.x; i < NC; i += blockDim.x) {
        s_da[i] = ra[i] / ma;
        s_db[i] = rb[i] / mb;
    }
    __syncthreads();
    if (threadIdx.x == 0) {
        int ca = 0, cb = 0;
        for (int i = 0; i < NC; i++) {
            float va = s_da[i];
            if (va != 0.f) {
                nz_a[ca] = (unsigned short)i;
                s_da[ca] = va;
                ca++;
            }
            float vb = s_db[i];
            if (vb != 0.f) {
                nz_b[cb] = (unsigned short)i;
                s_db[cb] = vb;
                cb++;
            }
        }
        *na_nz = ca;
        *nb_nz = cb;
    }
    __syncthreads();
}

// Hero class h's share against staged nonzero opponent distributions, as
// ThreeWayTable::shares() on the CPU: sum_ab A[a] B[b] ew[a,b,h] over the same
// sum with the compatible fractions w. ew/w are 169^3, transposed on upload to
// index (a*169 + b)*169 + h so consecutive warp threads read coalesced memory.
__device__ __forceinline__ float pf_three_way_share(
    int h, const float* __restrict__ ew, const float* __restrict__ w,
    const unsigned short* __restrict__ nz_a, const float* __restrict__ da_arr, int na_nz,
    const unsigned short* __restrict__ nz_b, const float* __restrict__ db_arr, int nb_nz)
{
    float num = 0.f, den = 0.f;
    for (int ia = 0; ia < na_nz; ia++) {
        float da = da_arr[ia];
        size_t plane = (size_t)nz_a[ia] * NC * NC + h;
        float n = 0.f, d = 0.f;
        for (int ib = 0; ib < nb_nz; ib++) {
            float db = db_arr[ib];
            size_t idx = plane + (size_t)nz_b[ib] * NC;
            n += ew[idx] * db;
            d += w[idx] * db;
        }
        num += da * n;
        den += da * d;
    }
    return den > 0.f ? num / den : 1.f / 3.f;
}

// ---- Learned flop correction (realization "leafnet") ------------------------
// Mirrors leaf_correction() in chip_terminal_value(): runs after pf_terminal
// has priced these heads-up terminals as balanced and adds
// prob x gross pot x corr[class] for the traverser when it is one of the two
// live seats. corr is terminal-major: [leaf][oop, ip][169].
extern "C" __global__ void pf_leaf_terminal(
    const u32* __restrict__ terms, u32 count, int p, int np,
    const int* __restrict__ seats, const float* __restrict__ potg,
    const u32* __restrict__ reach_src, const float* __restrict__ reach_mass,
    const float* __restrict__ corr, const u32* __restrict__ val_slot, float* val)
{
    if (blockIdx.x >= count) return;
    int side = seats[2 * blockIdx.x] == p ? 0 : (seats[2 * blockIdx.x + 1] == p ? 1 : -1);
    if (side < 0) return;
    u32 nd = terms[blockIdx.x];
    float prob = 1.f;
    for (int q = 0; q < np; q++)
        if (q != p) prob *= reach_mass[reach_src[(size_t)nd * np + q]];
    if (prob <= 0.f) return;
    const float* c = corr + ((size_t)blockIdx.x * 2 + side) * NC;
    float g = prob * potg[nd];
    float* out = val + (size_t)val_slot[nd] * NC;
    for (int h = threadIdx.x; h < NC; h += blockDim.x) out[h] += g * c[h];
}

// ---- Side pots (unequal stacks) -------------------------------------------
// Mirrors side_pot_value() on the CPU. Expectation is linear in the pots, so
// each pot pays amount x (chance of the best hand among its eligible seats).
// Pot k of side-pot terminal t is amount[k], mask[k] for k in start[t]..start[t+1];
// amounts already carry the terminal's rake scale. Heads-up pots use the
// symmetrized pairwise table (bal), so they conserve chips; 3+ way pots use
// the legacy pairwise product (eqtab) or, when the coupled model is on,
// pf_side_pot_multiway adds them after each particle batch. This kernel runs
// after pf_terminal and overwrites these terminals' values.
extern "C" __global__ void pf_side_pot_terminal(
    const u32* __restrict__ terms, int p, int np,
    const int* __restrict__ live, const float* __restrict__ invested,
    const u32* __restrict__ start, const float* __restrict__ amount,
    const int* __restrict__ mask, const float* __restrict__ bal,
    const float* __restrict__ eqtab, const u32* __restrict__ reach_src,
    const float* __restrict__ reach, const float* __restrict__ reach_mass,
    int coupled, int table, const float* __restrict__ ew, const float* __restrict__ w,
    const u32* __restrict__ val_slot, float* val)
{
    u32 nd = terms[blockIdx.x];
    __shared__ float prob;
    __shared__ float s_won[NC];
    __shared__ float s_da[NC], s_db[NC];
    __shared__ unsigned short nz_a[NC], nz_b[NC];
    __shared__ int na_nz, nb_nz;
    if (threadIdx.x == 0) {
        float value = 1.f;
        for (int q = 0; q < np; q++)
            if (q != p) value *= reach_mass[reach_src[(size_t)nd * np + q]];
        prob = value;
    }
    __syncthreads();
    int lv = live[nd];
    float invp = invested[(size_t)nd * np + p];
    if (prob <= 0.f) {
        for (int h = threadIdx.x; h < NC; h += blockDim.x)
            val[(size_t)val_slot[nd] * NC + h] = 0.f;
        return;
    }
    if (!((lv >> p) & 1)) {
        float v = prob * (-invp);
        for (int h = threadIdx.x; h < NC; h += blockDim.x)
            val[(size_t)val_slot[nd] * NC + h] = v;
        return;
    }
    for (int h = threadIdx.x; h < NC; h += blockDim.x) s_won[h] = 0.f;
    u32 first = start[blockIdx.x], last = start[blockIdx.x + 1];
    for (u32 k = first; k < last; k++) {
        int m = mask[k];
        if (!((m >> p) & 1)) continue;
        int others = __popc((u32)m) - 1;
        if (others == 2 && table) {
            u32 pair[2]; int c = 0;
            for (int q = 0; q < np; q++)
                if (q != p && ((m >> q) & 1)) pair[c++] = reach_src[(size_t)nd * np + q];
            __syncthreads();
            pf_three_way_stage(
                reach + (size_t)pair[0] * NC, reach_mass[pair[0]],
                reach + (size_t)pair[1] * NC, reach_mass[pair[1]],
                s_da, s_db, nz_a, nz_b, &na_nz, &nb_nz);
            float amt = amount[k];
            for (int h = threadIdx.x; h < NC; h += blockDim.x) {
                s_won[h] += amt * pf_three_way_share(h, ew, w, nz_a, s_da, na_nz, nz_b, s_db, nb_nz);
            }
            continue;
        }
        if (others >= 2 && coupled) continue;
        const float* table_ = others == 1 ? bal : eqtab;
        float amt = amount[k];
        for (int h = threadIdx.x; h < NC; h += blockDim.x) {
            float share = 1.f;
            for (int q = 0; q < np; q++) {
                if (q == p || !((m >> q) & 1)) continue;
                u32 block = reach_src[(size_t)nd * np + q];
                const float* rq = reach + (size_t)block * NC;
                float d = 0.f;
                for (int j = 0; j < NC; j++) d += table_[(u32)j * NC + h] * rq[j];
                share *= d / reach_mass[block];
            }
            s_won[h] += amt * share;
        }
    }
    for (int h = threadIdx.x; h < NC; h += blockDim.x) {
        val[(size_t)val_slot[nd] * NC + h] = prob * (s_won[h] - invp);
    }
}

#ifndef PF_PACKED_SIDE_POTS
// One coupled-model pot: sum over this batch's particles of the Gauss-Legendre
// tie-sharing integral, the same formula as pf_multiway_sum.
template<int Q, int O>
__device__ __forceinline__ float pf_side_pot_sum(
    u32 h, const size_t* pot_bases, const float* cdf,
    const u32* lower, const u32* upper, u32 sample_start, u32 sample_count)
{
    float total = 0.f;
    for (u32 i = 0; i < sample_count; i++) {
        size_t hand = (size_t)(sample_start + i) * NC + h;
        u32 lo = lower[hand], hi = upper[hand];
        float product[Q];
        #pragma unroll
        for (int t = 0; t < Q; t++) product[t] = 1.f;
        #pragma unroll
        for (int q = 0; q < O; q++) {
            size_t row = pot_bases[q] + (size_t)i * (NC + 1);
            float less = cdf[row + lo];
            float equal = fmaxf(0.f, cdf[row + hi] - less);
            #pragma unroll
            for (int t = 0; t < Q; t++) {
                float point = Q == 2 ? PF_MW_T2[t] : Q == 3 ? PF_MW_T3[t] : Q == 4 ? PF_MW_T4[t] : PF_MW_T[t];
                product[t] *= less + point * equal;
            }
        }
        #pragma unroll
        for (int t = 0; t < Q; t++) {
            float weight = Q == 2 ? PF_MW_W2[t] : Q == 3 ? PF_MW_W3[t] : Q == 4 ? PF_MW_W4[t] : PF_MW_W[t];
            total += weight * product[t];
        }
    }
    return total;
}

// Adds each 3+ way pot's coupled-model share to the side-pot terminals'
// values, one particle batch at a time. terms/start are the first entries of
// the side-pot list, the terminals with three or more live seats.
extern "C" __global__ void pf_side_pot_multiway(
    const u32* __restrict__ terms, int p, int np,
    const int* __restrict__ live, const u32* __restrict__ start,
    const float* __restrict__ amount, const int* __restrict__ mask,
    const u32* __restrict__ reach_src, const float* __restrict__ reach_mass,
    const u32* __restrict__ slots, const u32* __restrict__ compact_slots,
    u32 union_slots, int compact, const float* __restrict__ cdf,
    const u32* __restrict__ lower, const u32* __restrict__ upper,
    u32 sample_start, u32 sample_count, u32 batch_capacity, u32 samples,
    int table, const u32* __restrict__ val_slot, float* val)
{
    u32 nd = terms[blockIdx.x];
    if (!((live[nd] >> p) & 1)) return;
    __shared__ float prob;
    __shared__ size_t pot_bases[9];
    __shared__ int pot_opponents;
    if (threadIdx.x == 0) {
        float value = 1.f;
        for (int q = 0; q < np; q++)
            if (q != p) value *= reach_mass[reach_src[(size_t)nd * np + q]];
        prob = value;
    }
    __syncthreads();
    if (prob <= 0.f) return;
    for (u32 k = start[blockIdx.x]; k < start[blockIdx.x + 1]; k++) {
        int m = mask[k];
        if (!((m >> p) & 1) || __popc((u32)m) < 3 || (table && __popc((u32)m) == 3)) continue;
        __syncthreads(); // the previous pot's readers are done with pot_bases
        if (threadIdx.x == 0) {
            int c = 0;
            for (int q = 0; q < np; q++) {
                if (q == p || !((m >> q) & 1)) continue;
                u32 global_slot = slots[reach_src[(size_t)nd * np + q]];
                u32 cdf_slot = compact
                    ? compact_slots[(size_t)p * union_slots + global_slot] : global_slot;
                pot_bases[c++] = (size_t)cdf_slot * batch_capacity * (NC + 1);
            }
            pot_opponents = c;
        }
        __syncthreads();
        float scale = prob * amount[k];
        for (u32 h = threadIdx.x; h < NC; h += blockDim.x) {
            float sum;
            switch (pot_opponents) {
                case 2: sum = pf_side_pot_sum<2, 2>(h, pot_bases, cdf, lower, upper, sample_start, sample_count); break;
                case 3: sum = pf_side_pot_sum<2, 3>(h, pot_bases, cdf, lower, upper, sample_start, sample_count); break;
                case 4: sum = pf_side_pot_sum<3, 4>(h, pot_bases, cdf, lower, upper, sample_start, sample_count); break;
                case 5: sum = pf_side_pot_sum<3, 5>(h, pot_bases, cdf, lower, upper, sample_start, sample_count); break;
                case 6: sum = pf_side_pot_sum<4, 6>(h, pot_bases, cdf, lower, upper, sample_start, sample_count); break;
                case 7: sum = pf_side_pot_sum<4, 7>(h, pot_bases, cdf, lower, upper, sample_start, sample_count); break;
                default: sum = pf_side_pot_sum<5, 8>(h, pot_bases, cdf, lower, upper, sample_start, sample_count); break;
            }
            val[(size_t)val_slot[nd] * NC + h] += scale * sum / (float)samples;
        }
    }
}

#endif

// ---- Exact 3-way table: single-pot terminals --------------------------------
// Pot-share terminals with exactly three live seats and one pot. Runs after
// pf_terminal and overwrites the live traverser's values.
extern "C" __global__ void pf_three_way_terminal(
    const u32* __restrict__ terms, int p, int np,
    const int* __restrict__ live, const float* __restrict__ pots,
    const float* __restrict__ invested, const float* __restrict__ ew,
    const float* __restrict__ w, const u32* __restrict__ reach_src,
    const float* __restrict__ reach, const float* __restrict__ reach_mass,
    const u32* __restrict__ val_slot, float* val)
{
    u32 nd = terms[blockIdx.x];
    int lv = live[nd];
    if (!((lv >> p) & 1)) return; // pf_terminal already wrote -invested
    __shared__ float prob;
    __shared__ u32 opp[2];
    __shared__ float s_da[NC], s_db[NC];
    __shared__ unsigned short nz_a[NC], nz_b[NC];
    __shared__ int na_nz, nb_nz;
    if (threadIdx.x == 0) {
        float value = 1.f;
        int c = 0;
        for (int q = 0; q < np; q++) {
            if (q == p) continue;
            u32 block = reach_src[(size_t)nd * np + q];
            value *= reach_mass[block];
            if ((lv >> q) & 1) opp[c++] = block;
        }
        prob = value;
    }
    __syncthreads();
    if (prob > 0.f) {
        pf_three_way_stage(
            reach + (size_t)opp[0] * NC, reach_mass[opp[0]],
            reach + (size_t)opp[1] * NC, reach_mass[opp[1]],
            s_da, s_db, nz_a, nz_b, &na_nz, &nb_nz);
    }
    float invp = invested[(size_t)nd * np + p];
    for (int h = threadIdx.x; h < NC; h += blockDim.x) {
        float v = 0.f;
        if (prob > 0.f) {
            float share = pf_three_way_share(h, ew, w, nz_a, s_da, na_nz, nz_b, s_db, nb_nz);
            v = prob * (pots[nd] * share - invp);
        }
        val[(size_t)val_slot[nd] * NC + h] = v;
    }
}
