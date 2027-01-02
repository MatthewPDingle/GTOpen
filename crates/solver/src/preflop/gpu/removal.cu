// Blockers (card removal) on the GPU; see preflop/removal.rs for the model
// and the CPU reference (removal_terminal_value).
//
// The ordinary terminal kernels price every terminal with the plain
// product of the other seats' reach masses. With card removal on:
//  1. pf_removal_rank_mass: per reach block, the mass on combos holding one
//     specific card of each rank (13 values).
//  2. pf_removal_heads_up (after pf_terminal): heads-up single-pot showdowns
//     and flop leaves are repriced with the opponent's range conditioned on
//     each hero class's cards, still times the plain reach product.
//  3. pf_removal_scale or pf_removal_three (after the other terminal kernels):
//     each class's
//     value is rescaled from the plain reach product to its own conditioned
//     one, and with folded cards on (`folded_cards`) by how well the hands of
//     the other seats go together, per class with two opponents or one
//     number per terminal with more.
//
// 2 and 3 run in blocks of 192 threads, one for each hand class. Neighbours in
// a list of terminals are neighbours in the tree, where most seats' ranges are
// the same. So in a big game a block takes several terminals: it looks all their
// opponents up at once, 16 threads to a terminal, and 3 works an opponent's
// range out again only where it changes. The blocks left over leave at once.

typedef unsigned int u32;
#define NC 169
#define NR 13
#define DECK_SCALE (1326.0f / 1225.0f)
#define TAKE 12  // terminals to a block at most
#define OTHERS 8 // opponents at most: a table has nine seats

// a * b + c, rounded once
#ifdef __CUDACC_RTC__
#define PF_FMA fmaf
#else
#define PF_FMA __builtin_fmaf
#endif

// Terminals to a block: one where there are few, as those all run at once.
__device__ __forceinline__ u32 pf_removal_take(u32 count)
{
    u32 n = count / 512;
    return n == 0 ? 1 : n < TAKE ? n : TAKE;
}

// x / by from per = 1 / by: to the last bit what the division gives, for
// non-negative finite x (0 or over 1e-30) and finite by >= PF_REMOVAL_TINY
// (not for general signed/overflowing inputs). A division has to look out for
// smaller ones, and takes a slow way round for them and for 0, the reach of
// nearly half the hands. Next to a mass of PF_REMOVAL_TINY they are lost in
// the sums; under it the kernels divide.
#define PF_REMOVAL_TINY 1e-12f
__device__ __forceinline__ float pf_removal_over(float x, float by, float per)
{
    if (by < PF_REMOVAL_TINY) return x / by;
    float q = x * per;
    return PF_FMA(PF_FMA(-by, q, x), per, q);
}

// Reach mass of an opponent compatible with one combo of a hero class, rescaled
// to the 50-card deck (conditioned_mass on the CPU): the whole mass, less that
// on the hero's first and on its second card, plus the hero's own class over
// its combos, which was taken off twice.
__device__ __forceinline__ float pf_removal_mass(
    float mass, float first, float second, float own, float combos, float per_combo)
{
    float both = mass < PF_REMOVAL_TINY ? own / combos : pf_removal_over(own, combos, per_combo);
    return fmaxf(0.f, DECK_SCALE * (mass - first - second + both));
}

// 4 warps (128 threads) per block, one warp per reach block: coalesced loads
// into shared memory, then two warps add up the 13 ranks of two reach blocks
// each. A lane adds in ascending class order: its rank's column of the 13 x 13
// classes down to the diagonal, its row, the rest of the column.
// Launch contract: requires blockDim.x == 128.
extern "C" __global__ __launch_bounds__(128) void pf_removal_rank_mass(
    const float* __restrict__ reach, u32 blocks, float* rank_mass)
{
    __shared__ float rs[4][NC];
    u32 warp = threadIdx.x >> 5;
    u32 lane = threadIdx.x & 31;
    u32 b = blockIdx.x * 4;
    if (b + warp < blocks) {
        const float* r = reach + (size_t)(b + warp) * NC;
        float x[6]; // on their way together
        #pragma unroll
        for (u32 k = 0; k < 6; k++)
            if (lane + 32 * k < NC) x[k] = r[lane + 32 * k];
        // Combos of a class holding one specific card of a rank, over the
        // class's combos: pairs 3/6, suited 1/4, offsuit 3/12. The pairs (every
        // 14th class) are stored twofold, so that a quarter is right for all.
        #pragma unroll
        for (u32 k = 0; k < 6; k++)
            if (lane + 32 * k < NC)
                rs[warp][lane + 32 * k] = ((lane + 32 * k) % (NR + 1) == 0 ? 2.f : 1.f) * x[k];
    }
    __syncthreads();
    u32 mine = 2 * warp + lane / NR, rank = lane % NR;
    if (mine >= 4 || lane >= 2 * NR || b + mine >= blocks) return;
    const float* column = rs[mine] + rank;
    const float* row = rs[mine] + rank * NR - rank;
    float sum = 0.f;
    #pragma unroll
    for (u32 t = 0; t < 2 * NR - 1; t++) {
        const float* at = t < NR ? (t < rank ? column + t * (NR - 1) : row)
                                 : (t - NR < rank ? row : column + (t - NR) * (NR - 1));
        sum += 0.25f * at[t];
    }
    rank_mass[(size_t)(b + mine) * NR + rank] = sum;
}

// The heads-up single-pot pot-share terminals; mirrors pf_terminal's pricing.
// eqw is eqtab with every entry [j*NC+h] multiplied by the removal weight
// W[h][j]; the equity cache (when used) was filled from it, so
// cache * mass = sum_j eqw * reach.
// Launch contract: requires blockDim.x == 192.
extern "C" __global__ __launch_bounds__(192) void pf_removal_heads_up(
    const u32* __restrict__ terms, int count, int p, int np,
    const int* __restrict__ live_arr, const float* __restrict__ pots,
    const float* __restrict__ inv, const float* __restrict__ rw,
    const float* __restrict__ potg, const int* __restrict__ calib,
    const float* __restrict__ cbase, float clip_lo, float clip_hi,
    const float* __restrict__ eqw,
    const u32* __restrict__ reach_src, const float* __restrict__ reach,
    const float* __restrict__ reach_mass, const float* __restrict__ rank_mass,
    const u32* __restrict__ eq_slots, const float* __restrict__ eq_cache,
    int use_eq_cache, unsigned long long eq_cache_stride,
    const u32* __restrict__ val_slot, float* val)
{
    __shared__ int s_mode[TAKE]; // -1 where p has folded: pf_terminal wrote -invested
    __shared__ float s_weight[TAKE], s_blend[TAKE], s_pot[TAKE], s_paid[TAKE];
    __shared__ u32 s_slot[TAKE];
    // of the opponent still in (written only when p is live; never read if p folded)
    __shared__ u32 s_block[TAKE], s_cached[TAKE];
    __shared__ float s_live[TAKE];
    __shared__ float s_mass[TAKE][OTHERS];
    if (count <= 0) return;
    u32 take = pf_removal_take((u32)count);
    size_t first = (size_t)blockIdx.x * take;
    if (first >= (size_t)count) return;
    u32 rem = (u32)((size_t)count - first);
    if (take > rem) take = rem;
    // A thread looks up one opponent, the first of a terminal's also the rest.
    u32 t0 = threadIdx.x >> 4, k0 = threadIdx.x & 15;
    if (t0 < take && k0 < OTHERS) {
        u32 nd = terms[first + t0];
        int lv = live_arr[nd];
        float mass = 1.f;
        if ((int)k0 + 1 < np) {
            u32 q = k0 + ((int)k0 >= p);
            u32 block = reach_src[(size_t)nd * np + q];
            mass = reach_mass[block];
            if (((lv >> p) & 1) && ((lv >> q) & 1)) {
                s_block[t0] = block;
                s_live[t0] = mass;
                if (use_eq_cache) s_cached[t0] = eq_slots[block];
            }
        }
        s_mass[t0][k0] = mass;
        if (k0 == 0) {
            float w = rw[(size_t)nd * np + p], paid = inv[(size_t)nd * np + p];
            float pot = pots[nd], gross = potg[nd];
            int mode = calib[nd];
            s_slot[t0] = val_slot[nd];
            s_mode[t0] = (lv >> p) & 1 ? mode : -1;
            s_pot[t0] = mode == 1 ? gross : pot;
            s_paid[t0] = paid;
            s_weight[t0] = w;
            s_blend[t0] = fminf(fabsf(w - 1.f) / 0.08f, 1.f);
        }
    }
    __syncthreads();
    // The threads without a hand go along: the shuffles below want whole warps.
    const bool spare = threadIdx.x >= NC;
    u32 h = spare ? NC - 1 : threadIdx.x;
    u32 a = h / NR, c = h % NR;
    float combos = a == c ? 6.f : (a > c ? 4.f : 12.f), per_combo = 1.f / combos;
    #pragma unroll 1
    for (u32 t = 0; t < take; t++) {
        int mode = s_mode[t];
        if (mode < 0) continue;
        u32 channel = s_weight[t] < 1.f ? 1 : 2;
        const float* range = reach + (size_t)s_block[t] * NC;
        const float* rank = rank_mass + (size_t)s_block[t] * NR;
        float own = range[h], in_first = rank[a], in_second = rank[c];
        float equity = 0.f, relative = 0.f;
        if (use_eq_cache) {
            const float* cached = eq_cache + ((size_t)s_cached[t] * NC + h);
            equity = cached[0];
            if (mode == 2) relative = cached[channel * eq_cache_stride];
        }
        float mass = s_live[t];
        float prob = 1.f;
        #pragma unroll
        for (u32 k = 0; k < OTHERS; k++) prob *= s_mass[t][k];
        if (use_eq_cache) {
            equity *= mass;
            relative *= mass;
        } else if (prob > 0.f) {
            // The sums over the classes the opponent holds, in ascending
            // order: a mask of them for every 32, taken two at a time.
            const float* other = mode == 2 ? eqw + channel * NC * NC : eqw;
            u32 lane = threadIdx.x & 31;
            for (u32 tile = 0; tile < NC; tile += 32) {
                float r = tile + lane < NC ? range[tile + lane] : 0.f;
                u32 held = r != 0.f ? 1u << lane : 0u;
                #pragma unroll
                for (int by = 1; by < 32; by <<= 1) held |= __shfl_xor_sync(0xffffffffu, held, by);
                while (held) {
                    u32 i = __ffs(held) - 1;
                    held &= held - 1;
                    u32 j = held ? __ffs(held) - 1 : i;
                    float ri = __shfl_sync(0xffffffffu, r, i);
                    float rj = held ? __shfl_sync(0xffffffffu, r, j) : 0.f;
                    held &= held - 1;
                    i = (tile + i) * NC + h;
                    j = (tile + j) * NC + h;
                    float ei = eqw[i], ej = eqw[j], oi = other[i], oj = other[j];
                    equity += ei * ri;
                    equity += ej * rj;
                    relative += oi * ri;
                    relative += oj * rj;
                }
            }
        }
        float v = 0.f;
        float cond = pf_removal_mass(mass, in_first, in_second, own, combos, per_combo);
        if (prob > 0.f && cond > 0.f) {
            float per = 1.f / cond;
            equity = pf_removal_over(equity, cond, per);
            relative = pf_removal_over(relative, cond, per);
            float share, pot = s_pot[t];
            if (mode == 2) {
                share = pot * (equity + s_blend[t] * (relative - equity));
            } else if (mode) {
                float r = cbase[h] * s_weight[t];
                r = r < clip_lo ? clip_lo : (r > clip_hi ? clip_hi : r);
                share = pot * equity * r;
            } else {
                share = pot * equity * s_weight[t];
                if (share > pot) share = pot;
            }
            v = prob * (share - s_paid[t]);
        }
        if (!spare) val[(size_t)s_slot[t] * NC + h] = v;
    }
}

// If nearly every deal clashes, subtracting two large masses can hide
// the only hands that fit. Count positive terms only, each in the same
// units as the fast path (twelve times a single holding's weight).
__device__ double pf_thin_joint(u32 x, u32 y, const float* a, const float* b)
{
    unsigned long long hero = (1ull << (4 * x)) | (1ull << (4 * y + (x <= y)));
    double joint = 0.0;
    #pragma unroll 1
    for (u32 j = 0; j < NC; j++) {
        if (a[j] == 0.f) continue;
        u32 hi = j / NR, lo = j % NR;
        double weight = (hi == lo ? 2.0 : hi > lo ? 3.0 : 1.0) * a[j];
        #pragma unroll 1
        for (u32 suits = 0; suits < 16; suits++) {
            u32 u = suits >> 2, v = suits & 3;
            if (hi == lo ? u >= v : (hi > lo) != (u == v)) continue;
            unsigned long long hand = (1ull << (4 * hi + u)) | (1ull << (4 * lo + v));
            if (hero & hand) continue;
            unsigned long long free_cards = ~(hero | hand);
            // Four bits per rank. Equal-suit holdings use the intersection.
            double fits = 0.0;
            #pragma unroll 1
            for (u32 k = 0; k < NC; k++) {
                if (b[k] == 0.f) continue;
                u32 r = k / NR, s = k % NR;
                u32 left = (free_cards >> (4 * r)) & 15u;
                u32 right = (free_cards >> (4 * s)) & 15u;
                int n = __popc(left), same = __popc(left & right);
                int ways = r == s ? n * (n - 1) : r > s ? 3 * same : n * __popc(right) - same;
                fits += (double)b[k] * ways;
            }
            joint += weight * fits;
        }
    }
    return joint;
}

// For one card of each rank, let S and O be the weight of the two-card
// holding with equal suits and with different suits. Its four-by-four
// block has diagonal S and off-diagonal O. On the uniform suit vector
// it acts by T = S + 3 O, on the three orthogonal vectors by D = S - O.
// Thus the inner product of two rows with the same suit is (TT+3DD)/4,
// with different suits (TT-DD)/4. On the rank diagonal S is zero.
struct PfRemovalPair {
    double a, b;
};

// Exact compatibility for two opposing ranges. Each lane does just two
// rank dot products and shares both directions with its transposed lane.
// Same arguments as pf_removal_scale, one 192-thread block per terminal.
extern "C" __global__ __launch_bounds__(192) void pf_removal_three(
    const u32* __restrict__ terms, int count, int p, int,
    const u32* __restrict__ src, const float* __restrict__ reach,
    const float* __restrict__ mass, const float*,
    int, const u32* __restrict__ slots, float* val)
{
    if (blockIdx.x >= (u32)count) return;
    u32 node = terms[blockIdx.x];
    __shared__ PfRemovalPair t[NR][NR], d[NR][NR], products[NR][NR], degree[NR];
    __shared__ double beside[NR], identical[NR], common, both, scale;
    __shared__ PfRemovalPair total;
    u32 h = threadIdx.x, x = h / NR, y = h % NR;
    u32 left = src[(size_t)node * 3 + (p == 0 ? 1 : 0)];
    u32 right = src[(size_t)node * 3 + (p == 2 ? 1 : 2)];
    if (mass[left] <= 0.f || mass[right] <= 0.f) return;
    // Work in twelfths of a class to avoid dividing by 4, 6 and 12.
    double a = 0.0, b = 0.0;
    if (h < NC) {
        u32 i = x > y ? h : y * NR + x;
        u32 j = x > y ? y * NR + x : h;
        const float* ra = reach + (size_t)left * NC;
        const float* rb = reach + (size_t)right * NC;
        double sa = x == y ? 0.0 : 3.0 * ra[i];
        double sb = x == y ? 0.0 : 3.0 * rb[i];
        double oa = (x == y ? 2.0 : 1.0) * ra[j];
        double ob = (x == y ? 2.0 : 1.0) * rb[j];
        t[x][y] = {sa + 3.0 * oa, sb + 3.0 * ob};
        d[x][y] = {sa - oa, sb - ob};
        a = x > y ? sa : oa;
        b = x > y ? sb : ob;
    } else if (h == NC) {
        scale = (1326.0 / 1225.0) * (1326.0 / 1128.0)
              / (144.0 * mass[left] * mass[right]);
    }
    __syncthreads();
    if (h < NC) {
        double tt = 0.0, dd = 0.0;
        #pragma unroll
        for (u32 r = 0; r < NR; r++) {
            tt += t[r][x].a * t[r][y].b;
            dd += d[r][x].a * d[r][y].b;
        }
        products[x][y] = {tt, dd};
        if (x == y) identical[x] = 0.25 * (tt + 3.0 * dd);
    } else if (h < NC + NR) {
        double ax = 0.0, bx = 0.0;
        #pragma unroll
        for (u32 r = 0; r < NR; r++) {
            ax += t[r][h - NC].a;
            bx += t[r][h - NC].b;
        }
        degree[h - NC] = {ax, bx};
    }
    __syncthreads();
    if (h < NR) {
        double pair = 0.0;
        #pragma unroll
        for (u32 r = 0; r < NR; r++) {
            pair += t[r][h].a * degree[r].b + t[r][h].b * degree[r].a;
        }
        beside[h] = pair - identical[h];
    } else if (h == NR) {
        double ma = 0.0, mb = 0.0, same = 0.0, met = 0.0;
        #pragma unroll
        for (u32 r = 0; r < NR; r++) {
            ma += degree[r].a;
            mb += degree[r].b;
            same += identical[r];
            met += degree[r].a * degree[r].b;
        }
        total = {2.0 * ma, 2.0 * mb};
        both = 2.0 * same;
        common = 4.0 * met;
    }
    __syncthreads();
    if (h >= NC) return;
    float* out = val + (size_t)slots[node] * NC + h;
    float v = *out;
    if (v == 0.f) return;
    PfRemovalPair u = degree[x], w = degree[y];
    PfRemovalPair first = products[x][y], second = products[y][x];
    double cross = 0.25 * (first.a + second.a
                           + (x > y ? 3.0 : -1.0) * (first.b + second.b));
    double product = (total.a - u.a - w.a + a) * (total.b - u.b - w.b + b);
    // Subtract all shared-card deals that avoid both hero cards, then
    // put back identical hands (each counted as sharing two cards).
    double shared = common - beside[x] - beside[y] + cross
                  - (u.a - a) * (u.b - b) - (w.a - a) * (w.b - b);
    double equal = both - identical[x] - identical[y] + a * b;
    double joint = product - shared + equal;
    if (joint < 1e-8 * total.a * total.b) {
        joint = pf_thin_joint(x, y, reach + (size_t)left * NC, reach + (size_t)right * NC);
    }
    *out = (float)(v * joint * scale);
}

// Every terminal: replace plain reach by its conditioned value. The
// multi-seat approximation follows CardsOut::add in seat order.
// Launch contract: requires blockDim.x == 192.
extern "C" __global__ __launch_bounds__(192) void pf_removal_scale(
    const u32* __restrict__ terms, int count, int p, int np,
    const u32* __restrict__ reach_src, const float* __restrict__ reach,
    const float* __restrict__ reach_mass, const float* __restrict__ rank_mass,
    int folded_cards, const u32* __restrict__ val_slot, float* val)
{
    __shared__ u32 s_block[TAKE][OTHERS];
    __shared__ float s_mass[TAKE][OTHERS], s_per[TAKE][OTHERS];
    __shared__ u32 s_slot[TAKE], s_seen[TAKE];
    __shared__ float s_fit[TAKE]; // of the opponents' hands with each other
    const u32 nobody = 1u << 31;
    if (count <= 0) return;
    u32 take = pf_removal_take((u32)count);
    size_t first = (size_t)blockIdx.x * take;
    if (first >= (size_t)count) return;
    u32 rem = (u32)((size_t)count - first);
    if (take > rem) take = rem;
    // A thread looks up one opponent of one terminal, and whether its range is
    // another one than at the terminal before (a bit for each opponent).
    u32 t0 = threadIdx.x >> 4, k0 = threadIdx.x & 15, seen = 0;
    if (t0 < take && (int)k0 + 1 < np) {
        u32 q = k0 + ((int)k0 >= p);
        u32 nd = terms[first + t0];
        u32 block = reach_src[(size_t)nd * np + q];
        u32 before = t0 ? reach_src[(size_t)terms[first + t0 - 1] * np + q] : ~block;
        float mass = reach_mass[block];
        s_block[t0][k0] = block;
        s_mass[t0][k0] = mass;
        s_per[t0][k0] = 1.f / mass;
        if (k0 == 0) s_slot[t0] = val_slot[nd];
        seen = (block != before ? 1u << k0 : 0u) | (mass > 0.f ? 0u : nobody);
    }
    #pragma unroll
    for (int by = 1; by < 16; by <<= 1) seen |= __shfl_xor_sync(0xffffffffu, seen, by);
    if (t0 < take && k0 == 0) {
        s_seen[t0] = seen;
        s_fit[t0] = 1.f;
    }
    __syncthreads();
    if (folded_cards) {
        // A thread takes one rank: how likely one given card of it is in the
        // hands of the opponents so far, times that for the next one.
        float held = 0.f, met[OTHERS];
        #pragma unroll
        for (u32 k = 0; k < OTHERS; k++) {
            met[k] = 0.f;
            if (t0 >= take || k0 >= NR || (int)k + 1 >= np) continue;
            float holds = pf_removal_over(
                rank_mass[(size_t)s_block[t0][k] * NR + k0], s_mass[t0][k], s_per[t0][k]);
            met[k] = held * holds;
            held += holds;
        }
        // Every thread goes along, as the shuffles want whole warps; `np` is
        // the same for all of them, so they leave the loop together.
        float fit = 1.f;
        #pragma unroll
        for (u32 k = 1; k < OTHERS; k++) {
            if ((int)k + 1 >= np) break;
            #pragma unroll
            for (int by = 1; by < 16; by <<= 1)
                met[k] += __shfl_xor_sync(0xffffffffu, met[k], by);
            fit *= fmaxf(0.f, 1.f + 2.f * ((float)k - 52.f * met[k]) / (float)(25 - (int)k));
        }
        if (t0 < take && k0 == 0) s_fit[t0] = fit;
        __syncthreads();
    }
    u32 h = threadIdx.x;
    if (h >= NC) return;
    u32 a = h / NR, c = h % NR;
    float combos = a == c ? 6.f : (a > c ? 4.f : 12.f), per_combo = 1.f / combos;
    // What is left of each opponent's mass for hero class h, as a share of it;
    // `stale` has a bit for each whose range has changed since.
    float chance[OTHERS];
    #pragma unroll
    for (u32 k = 0; k < OTHERS; k++) chance[k] = 1.f;
    u32 stale = 0;
    #pragma unroll 1
    for (u32 t = 0; t < take; t++) {
        stale |= s_seen[t];
        // Nothing to rescale where an opponent never gets to (every kernel
        // leaves 0 there) or where p folded before it paid.
        if (s_seen[t] & nobody) continue;
        float* out = val + ((size_t)s_slot[t] * NC + h);
        float v = *out;
        if (v == 0.f) continue;
        // Four opponents at a time wait for memory together.
        #pragma unroll
        for (u32 four = 0; four < OTHERS; four += 4) {
            float in_first[4], in_second[4];
            #pragma unroll
            for (u32 i = 0; i < 4; i++) {
                u32 k = four + i;
                if (!((stale >> k) & 1)) continue;
                const float* rank = rank_mass + (size_t)s_block[t][k] * NR;
                in_first[i] = rank[a];
                in_second[i] = rank[c];
                chance[k] = reach[(size_t)s_block[t][k] * NC + h];
            }
            #pragma unroll
            for (u32 i = 0; i < 4; i++) {
                u32 k = four + i;
                if (!((stale >> k) & 1)) continue;
                float mass = s_mass[t][k];
                float cond = pf_removal_mass(
                    mass, in_first[i], in_second[i], chance[k], combos, per_combo);
                chance[k] = pf_removal_over(cond, mass, s_per[t][k]);
            }
        }
        stale = 0;
        float scale = chance[0];
        #pragma unroll
        for (u32 k = 1; k < OTHERS; k++) scale *= chance[k];
        *out = v * (scale * s_fit[t]);
    }
}
