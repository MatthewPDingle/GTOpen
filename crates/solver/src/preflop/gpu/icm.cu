// ICM payoffs on the GPU (see preflop/icm.rs and gpu/icm.rs).
//
// A seat's ICM value at a terminal is linear in its chance b[t] of holding
// the best hand among each pot's eligible seats:
//
//     V[j] + sum over t < j of b[t] (V[t] - V[t+1])
//
// where V[t] is its average prize change when it first wins pot t (t = j:
// wins nothing). The chip-EV kernels already compute
// sum of amount[t] b[t] - invested, so before each traverser's terminal pass
// pf_icm_prepare overwrites, for that traverser only, every terminal's pot
// amounts with the coefficients V[t] - V[t+1] and its investment with -V[j].
// The chip kernels then return ICM values unchanged. The original amounts
// are not needed again: the chip kernels are their only readers.
//
// With side pots V[t] is less what losing everything is worth when pot t goes to
// somebody who did not win the pot before it, and more V[j] (icm_lost_later() on
// the CPU): the chance to first win a side pot comes off those ways to lose.
//
// A pot that sees the flop with chips behind may end all-in for them
// (preflop/icm.rs StackOff): its value blends in the all-in's win-all and
// lose-all values, still linear in the flop pot share.
//
// When two-player all-ins have a non-zero split-pot correction (non-linear ICM
// payouts, bounties, or a side game), an all-in between two players also
// counts split pots apart (preflop/icm.rs icm_add_split): `split` holds what a split is
// worth beyond half a win and half a loss. pf_icm_split adds it to the
// showdown values of the two players; for a folded seat it is part of the
// constant pf_icm_prepare sets.
//
// A cash game with a side game comes through here as well (IcmTables::
// build_side): V is then chips net of rake plus the side game's money. The
// coefficient V[win] - V[lose] stands for the pot after rake; `gross` is the
// pot before rake over that, for the learned corrections, which are shares
// of the pot before rake (1 in games with payouts, which are not raked).
//
// V[t] weighs how the other pots fall by the other seats' range-against-range
// chances: the product of their heads-up chances, normalized, exactly as
// icm_range_odds() on the CPU. Seats and terminals ask for the same two ranges
// again and again (an eight-handed final table: 413,000 times a check for
// 33,000 pairs), so pf_icm_project works every pair out once, before the first
// traverser, and again only when the range of one of the two has changed.

typedef unsigned int u32;
#define NC 169
#define ICM_SEATS 9
#define ICM_NONE 0xffffffffu
#define ICM_ALL 0xffffffffu
// The kernels that add up over classes run in blocks of 192 threads: thread j
// has class j, so rows of the 169 x 169 tables are padded to that length and a
// warp reads one cache line of them at a time.
#define ICM_ROW 192
#define ICM_WARPS (ICM_ROW / 32)
// Ranges a block works on side by side: they share the reads of a table.
#define ICM_RANGES 8
// a * b + c rounded once, and a * b and a + b rounded each: left to itself the
// compiler picks which product goes into a sum, and the last digits with it.
#ifdef __CUDACC_RTC__
#define PF_FMA fmaf
#define PF_MUL __fmul_rn
#define PF_ADD __fadd_rn
#else
#if defined(__clang__)
#pragma clang fp contract(off)
#endif
#define PF_FMA __builtin_fmaf
#define PF_MUL(a, b) ((a) * (b))
#define PF_ADD(a, b) ((a) + (b))
#endif

// x / by, given per = 1 / by, to the last bit: two corrections of x * per, each
// by what is left of x, end at the nearest number. The division itself has to
// look out for the smallest numbers and takes a slow way round for 0, which is
// what most ranges have for most classes; it is left with what is out of bounds.
__device__ __forceinline__ float icm_over(float x, float by, float per)
{
    if (by < 1e-12f || (x < 1e-30f && x != 0.f)) return x / by;
    float q = PF_MUL(x, per);
    q = PF_FMA(PF_FMA(-by, q, x), per, q);
    return PF_FMA(PF_FMA(-by, q, x), per, q);
}

// What a block looks up about its ranges: reach blocks, their mass (0 for those
// that are left out) and one over it.
struct IcmRanges {
    u32 src[ICM_RANGES];
    float mass[ICM_RANGES], per[ICM_RANGES];
};

// Room for them: the classes that at least one of the ranges holds, `at` in
// ascending order, and share[i * ICM_RANGES + k], the reach of class at[i] in
// range k over its mass. Then, in the same place, the sums of every range.
struct IcmRoom {
    alignas(16) float share[ICM_RANGES * ICM_ROW];
    u32 at[NC];
    u32 held[ICM_WARPS];
};

__device__ __forceinline__ IcmRanges icm_ranges(
    const u32* __restrict__ keys, int first, int count, const float* __restrict__ reach_mass)
{
    IcmRanges r;
    #pragma unroll
    for (int k = 0; k < ICM_RANGES; k++) {
        u32 key = k < count - first ? keys[first + k] : ICM_NONE;
        r.src[k] = key == ICM_NONE ? 0 : key >> 1;
        r.mass[k] = key == ICM_NONE ? 0.f : reach_mass[r.src[k]];
        r.per[k] = 1.f / r.mass[k];
    }
    return r;
}

// Fills the first half of the room; returns how many classes there are.
__device__ __forceinline__ int icm_shares(
    const IcmRanges& r, const float* __restrict__ reach, IcmRoom& room)
{
    u32 h = threadIdx.x, lane = h & 31, warp = h >> 5;
    float x[ICM_RANGES];
    bool any = false;
    #pragma unroll
    for (int k = 0; k < ICM_RANGES; k++)
        x[k] = h < NC && r.mass[k] > 0.f ? reach[(size_t)r.src[k] * NC + h] : 0.f;
    #pragma unroll
    for (int k = 0; k < ICM_RANGES; k++) {
        if (x[k] != 0.f) x[k] = icm_over(x[k], r.mass[k], r.per[k]);
        any = any || x[k] != 0.f;
    }
    u32 lanes = any ? 1u << lane : 0u;
    for (int o = 16; o > 0; o >>= 1) lanes |= __shfl_xor_sync(ICM_ALL, lanes, o);
    if (lane == 0) room.held[warp] = lanes;
    __syncthreads();
    u32 i = __popc(lanes & ((1u << lane) - 1u));
    int held = 0;
    #pragma unroll
    for (u32 w = 0; w < ICM_WARPS; w++) {
        int n = __popc(room.held[w]);
        if (w < warp) i += n;
        held += n;
    }
    if (any) {
        room.at[i] = h;
        #pragma unroll
        for (int k = 0; k < ICM_RANGES; k++) room.share[i * ICM_RANGES + k] = x[k];
    }
    __syncthreads();
    return held;
}

// sum[n][k] = the sum over the classes h of table n's [h][this thread] times
// range k's share of h. Every sum adds in ascending order of h, as for one range
// alone: a class the range does not hold adds nothing to it.
template <int TABLES>
__device__ __forceinline__ void icm_sums(const float* const (&table)[TABLES], int held,
    const IcmRoom& room, float (&sum)[TABLES][ICM_RANGES])
{
    #pragma unroll
    for (int n = 0; n < TABLES; n++)
        #pragma unroll
        for (int k = 0; k < ICM_RANGES; k++) sum[n][k] = 0.f;
    #ifdef __CUDACC_RTC__
    #pragma unroll 12
    #endif
    for (int i = 0; i < held; i++) {
        u32 at = room.at[i] * ICM_ROW + threadIdx.x;
        #pragma unroll
        for (int n = 0; n < TABLES; n++) {
            float t = table[n][at];
            #pragma unroll
            for (int k = 0; k < ICM_RANGES; k++)
                sum[n][k] = PF_FMA(t, room.share[i * ICM_RANGES + k], sum[n][k]);
        }
    }
}

// The sum over all classes of a range's share times `row`, by one warp and for
// its lane 0; row[w] is for class 32 w + lane. Classes 128 and up go with the
// first 41, then 32 lanes add up in pairs, a class and the one 16 after it
// first, and the four parts in order.
__device__ __forceinline__ float icm_total(
    const float* __restrict__ range, float mass, const float (&row)[ICM_WARPS])
{
    u32 lane = threadIdx.x & 31;
    float per = 1.f / mass, r[ICM_WARPS], x[4];
    #pragma unroll
    for (u32 w = 0; w < ICM_WARPS; w++) r[w] = lane + 32 * w < NC ? range[lane + 32 * w] : 0.f;
    #pragma unroll
    for (int w = 0; w < 4; w++) x[w] = PF_MUL(icm_over(r[w], mass, per), row[w]);
    x[0] = PF_FMA(icm_over(r[4], mass, per), row[4], x[0]);
    if (lane < NC - 160) x[1] = PF_FMA(icm_over(r[5], mass, per), row[5], x[1]);
    // Four trees at once: a lane adds for one half and gives the other away.
    bool high = lane & 16, odd = lane & 8;
    float a = (high ? x[1] : x[0]) + __shfl_xor_sync(ICM_ALL, high ? x[0] : x[1], 16);
    float b = (high ? x[3] : x[2]) + __shfl_xor_sync(ICM_ALL, high ? x[2] : x[3], 16);
    float y = (odd ? b : a) + __shfl_xor_sync(ICM_ALL, odd ? a : b, 8);
    for (int o = 4; o > 0; o >>= 1) y += __shfl_xor_sync(ICM_ALL, y, o);
    // parts 0, 1, 2 and 3 are in lanes 0, 16, 8 and 24
    float total = y;
    total += __shfl_sync(ICM_ALL, y, 16);
    total += __shfl_sync(ICM_ALL, y, 8);
    total += __shfl_sync(ICM_ALL, y, 24);
    return total;
}

// odds[pair] = the chance that the pair's first range beats the second, a split
// counting half: sum_j second[j] sum_h bal[h][j] first[h]; or that they split.
// With blockers the tables include the weight of each legal matchup. Divide
// by the same sum for deals, after both ranges have been taken into account.
// An entry of the work list is a first range (keys: its reach block * 2, + 1 for
// the chance of a split) and the pairs of it to work out. A block takes eight
// entries for the same table (ICM_NONE fills up) and adds up their inner sums
// side by side, then each of its warps takes a pair at a time.
//
// With memory to spare (PF_ICM_PROJECT) the inner sums of every first range are
// kept, `slots` has their place: a block of entries whose second ranges alone
// have changed reads them.
#define SLOT_READ 0x80000000u // all eight entries of a block, or none
#define SLOT_WRITE 0x40000000u // one entry of every first range that has changed
#define SLOT_AT(s) ((s) & 0x3fffffffu)
extern "C" __global__ void __launch_bounds__(192) pf_icm_project(
    int count, const u32* __restrict__ keys, const u32* __restrict__ from,
    const u32* __restrict__ list, const u32* __restrict__ seconds,
    const float* __restrict__ bal, const float* __restrict__ ties,
    const float* __restrict__ deals, int blockers,
#ifdef PF_ICM_PROJECT
    const u32* __restrict__ slots, float* rows,
#endif
    const float* __restrict__ reach, const float* __restrict__ reach_mass, float* odds)
{
    if (count <= 0) return;
    size_t place = (size_t)blockIdx.x * ICM_RANGES;
    if (place >= (size_t)count) return;
    int first = (int)place;
    int end = min(ICM_RANGES, count - first) + first;
    __shared__ IcmRoom room;
    __shared__ float legal[ICM_RANGES * ICM_ROW];
#ifdef PF_ICM_PROJECT
    size_t stride = blockers ? 2 * NC : NC;
    bool kept = slots[first] & SLOT_READ;
#else
    const bool kept = false;
#endif
    if (!kept) {
        IcmRanges r = icm_ranges(keys, first, count, reach_mass);
        int held = icm_shares(r, reach, room);
        const float* table[1] = {(keys[first] & 1) ? ties : bal};
        float sum[1][ICM_RANGES], mass[1][ICM_RANGES];
        icm_sums(table, held, room, sum);
        if (blockers) {
            const float* weights[1] = {deals};
            icm_sums(weights, held, room, mass);
        }
        __syncthreads();
        #pragma unroll
        for (int k = 0; k < ICM_RANGES; k++) {
            room.share[k * ICM_ROW + threadIdx.x] = sum[0][k];
            if (blockers) legal[k * ICM_ROW + threadIdx.x] = mass[0][k];
#ifdef PF_ICM_PROJECT
            u32 slot = r.mass[k] > 0.f ? slots[first + k] : 0;
            if ((slot & SLOT_WRITE) && threadIdx.x < NC) {
                size_t at = SLOT_AT(slot) * stride + threadIdx.x;
                rows[at] = sum[0][k];
                if (blockers) rows[at + NC] = mass[0][k];
            }
#endif
        }
        __syncthreads();
    }
    int e = first;
    for (u32 i = from[first] + (threadIdx.x >> 5); i < from[end]; i += ICM_WARPS) {
        while (i >= from[e + 1]) e++;
        u32 lane = threadIdx.x & 31, pair = list[i], second = seconds[pair];
        float m = reach_mass[second], row[ICM_WARPS], mass[ICM_WARPS];
        // An empty range: some seat never gets there, and nobody reads the pair.
        if (!(reach_mass[keys[e] >> 1] > 0.f && m > 0.f)) continue;
#ifdef PF_ICM_PROJECT
        if (kept) {
            const float* its = rows + SLOT_AT(slots[e]) * stride;
            #pragma unroll
            for (u32 w = 0; w < ICM_WARPS; w++) {
                u32 h = lane + 32 * w;
                row[w] = h < NC ? its[h] : 0.f;
                if (blockers) mass[w] = h < NC ? its[NC + h] : 0.f;
            }
        } else
#endif
        {
            #pragma unroll
            for (u32 w = 0; w < ICM_WARPS; w++) {
                u32 at = (e - first) * ICM_ROW + lane + 32 * w;
                row[w] = room.share[at];
                if (blockers) mass[w] = legal[at];
            }
        }
        float total = icm_total(reach + (size_t)second * NC, m, row);
        if (blockers) total /= icm_total(reach + (size_t)second * NC, m, mass);
        if (lane == 0) odds[pair] = total;
    }
}

// Chance that every other seat gets to node nd: the product of their ranges'
// masses in seat order, looked up together.
__device__ __forceinline__ float icm_reached(u32 nd, int p, int np,
    const u32* __restrict__ reach_src, const float* __restrict__ reach_mass)
{
    u32 block[ICM_SEATS];
    float mass[ICM_SEATS], prob = 1.f;
    #pragma unroll
    for (int q = 0; q < ICM_SEATS; q++) block[q] = q < np ? reach_src[(size_t)nd * np + q] : 0;
    #pragma unroll
    for (int q = 0; q < ICM_SEATS; q++) mass[q] = q < np && q != p ? reach_mass[block[q]] : 1.f;
    #pragma unroll
    for (int q = 0; q < ICM_SEATS; q++) prob = PF_MUL(prob, mass[q]);
    return prob;
}

// The steps of pf_icm_prepare: gpu/icm.rs (Steps) lists them once for all the
// terminals and seats that go the same way about it. The low six bits name a pair
// of live seats, in the order (first, second), (first, third), ... (second,
// third) ..., or for STEP_WON a seat's product that was kept.
#define STEP_ITEM(s) ((s) & 63u)
#define STEP_SECOND 64u // the second seat of the pair: 1 - its odds
#define STEP_KIND(s) (((s) >> 7) & 7u)
#define STEP_LOOK 0u // one more opponent that a seat has to beat
#define STEP_SEAT 1u // its last one: keep the product, it counts for the pot
#define STEP_POT 2u // the same for the last seat that can win the pot
#define STEP_WON 3u // the pot falls to a seat: one more factor for this way
#define STEP_SURE 4u // no pot to weigh
#define STEP_KEEP(s) (((s) >> 10) & 31u) // where a product is kept, a pot's sum next; the sum
#define STEP_LATER(s) (((s) >> 15) & 7u) // it wins nothing and this side pot of its own falls
#define STEP_LAST 64u // with STEP_WAY: and its last one goes to the only other seat in it
#define STEP_DEPTH(s) (((s) >> 18) & 7u) // how many pots fell before this one
#define STEP_WAY (1u << 21) // all pots have fallen: the prize this way
#define STEP_VALUE (1u << 22) // that was the last way: the average prize
#define STEP_PRIZE(s) ((s) >> 23)
#define STEP_WEIGHED 0x80000000u // of a program: it looks at pairs
#define ICM_KEPT 28
#define ICM_PAIRS 36
#define ICM_LATER 7

// Traverser p's money at every ICM terminal, one thread each.
// kinds: 0 = fold win, 1 = one pot, 2 = side pots (sp_base[t] is where its
// pots start in the side-pot amount list). `order` has the terminals and
// `program` their steps, the longest first and equal ones together, so that a
// warp's lanes keep step.
//
// V[t] is an average over the ways the other pots can fall, each weighed by the
// product of its winners' chances, as icm_v() and icm_range_odds() on the CPU: the
// chance to win a pot is the product of a seat's odds against each other seat that
// can, over the sum of theirs.
extern "C" __global__ void __launch_bounds__(128) pf_icm_prepare(
    int count, int p, int np, const u32* __restrict__ order, const u32* __restrict__ program,
    const u32* __restrict__ step_start, const u32* __restrict__ steps,
    const u32* __restrict__ nodes, const int* __restrict__ kinds,
    const u32* __restrict__ sp_base, const u32* __restrict__ way_start,
    const float* __restrict__ values, const int* __restrict__ live,
    const u32* __restrict__ reach_src, const float* __restrict__ reach_mass,
    const float* __restrict__ weight, const float* __restrict__ flop_pot,
    const float* __restrict__ commit, const float* __restrict__ wins,
    int has_split, const float* __restrict__ split, const float* __restrict__ gross,
    const u32* __restrict__ pair_start, const u32* __restrict__ pairs,
    const u32* __restrict__ tie, const float* __restrict__ odds,
    float* pots, float* potg, float* invested, float* sp_amount)
{
    // a column for each thread: whatever its lanes ask for, a warp never asks
    // one bank of the memory twice
    __shared__ float pair[ICM_PAIRS][128], kept[ICM_KEPT][128], chance[8][128];
    // what the pots are worth; V[j]'s two sums again, only over the ways in which
    // side pot 1, 2, ... falls
    __shared__ float amount[ICM_LATER + 1][128];
    __shared__ float later_num[ICM_LATER][128], later_den[ICM_LATER][128];
    if (count <= 0) return;
    size_t place = (size_t)blockIdx.x * blockDim.x + threadIdx.x;
    if (place >= (size_t)count) return;
    u32 t = order[place], nd = nodes[t];
    size_t ip = (size_t)nd * np + p;
    const float* prize = values + (size_t)way_start[t] * np + p;
    if (kinds[t] == 0) {
        // Fold wins pay a constant; potf is zeroed once on upload.
        invested[ip] = -prize[0];
        return;
    }
    // Every downstream terminal kernel zeroes val when prob <= 0 without
    // reading pots, potg, invested or sp_amount.
    if (icm_reached(nd, p, np, reach_src, reach_mass) <= 0.f) return;
    // From here on no other seat's range is empty, so their pairs are set.
    u32 seats = (u32)live[nd];
    bool in = (seats >> p) & 1, sides = in && kinds[t] == 2;
    u32 which = program[place] & ~STEP_WEIGHED, i = step_start[which], end = step_start[which + 1];
    u32 own = threadIdx.x;
    if (program[place] & STEP_WEIGHED) {
        int n = __popc(seats), all = n * (n - 1) / 2;
        for (int k = 0; k < all; k += 6) {
            u32 number[6];
            #pragma unroll
            for (int m = 0; m < 6; m++) number[m] = k + m < all ? pairs[pair_start[t] + k + m] : ICM_NONE;
            #pragma unroll
            for (int m = 0; m < 6; m++) pair[k + m][own] = number[m] == ICM_NONE ? 0.f : odds[number[m]];
        }
    }
    if (sides) {
        #pragma unroll
        for (int k = 0; k < ICM_LATER; k++) later_num[k][own] = later_den[k][own] = 0.f;
    }
    // The averages as they come: V[0] .. V[j] with side pots; else V[0] (it wins)
    // and V[1] (it loses) or, for a folded seat, V[0] alone, and the same again
    // for the all-in that a flop pot may end in. (They are told apart by hand below:
    // counting through them would put them out of the registers.)
    float v[4] = {0.f, 0.f, 0.f, 0.f}, before = 0.f;
    int done = 0, among = 0;
    u32 fell = 0; // the side pots that fell so far this way, three bits for each depth
    float product = 1.f, total = 0.f, num = 0.f, den = 0.f, q = 1.f;
    for (; i < end; i++) {
        u32 s = steps[i], kind = STEP_KIND(s);
        if (kind <= STEP_POT) {
            float r = pair[STEP_ITEM(s)][own];
            product = PF_MUL(product, (s & STEP_SECOND) ? 1.f - r : r);
            if (kind != STEP_LOOK) {
                kept[STEP_KEEP(s)][own] = product;
                total = PF_ADD(total, product);
                product = 1.f;
                among++;
                if (kind == STEP_POT) {
                    // nobody can win it: all alike
                    kept[STEP_KEEP(s) + 1][own] = total > 0.f ? total : -(float)among;
                    total = 0.f;
                    among = 0;
                }
            }
            continue;
        }
        if (kind == STEP_WON) {
            float all = kept[STEP_KEEP(s)][own];
            q = all > 0.f ? kept[STEP_ITEM(s)][own] / all : -1.f / all;
            u32 depth = STEP_DEPTH(s);
            if (depth) q = PF_MUL(chance[depth - 1][own], q);
            chance[depth][own] = q;
            fell = (fell & ((1u << 3 * depth) - 1)) | STEP_LATER(s) << 3 * depth;
        } else {
            q = 1.f;
            fell = 0;
        }
        if ((s & STEP_WAY) && q > 0.f) {
            float worth = prize[(size_t)STEP_PRIZE(s) * np];
            num = PF_FMA(q, worth, num);
            den = PF_ADD(den, q);
            // (V[j] comes last: then `done` is j)
            u32 also = s & STEP_LAST ? fell << 3 | (u32)(done - 1) : fell;
            for (; also; also >>= 3) {
                u32 k = also & 7u;
                if (!k) continue;
                later_num[k - 1][own] = PF_FMA(q, worth, later_num[k - 1][own]);
                later_den[k - 1][own] = PF_ADD(later_den[k - 1][own], q);
            }
        }
        if (s & STEP_VALUE) {
            float average = den > 0.f ? num / den : 0.f;
            if (sides) {
                if (done) amount[done - 1][own] = before - average;
                before = average;
            } else {
                if (done == 0) v[0] = average;
                else if (done == 1) v[1] = average;
                else if (done == 2) v[2] = average;
                else v[3] = average;
            }
            done++;
            num = den = 0.f;
        }
    }
    if (sides) {
        int own_pots = done - 1;
        for (int k = 1; k < own_pots; k++) {
            float among_them = later_den[k - 1][own];
            if (among_them <= 0.f) continue;
            float more = later_num[k - 1][own] / among_them - before;
            amount[k - 1][own] += more;
            amount[k][own] -= more;
        }
        for (int k = 0; k < own_pots; k++) sp_amount[sp_base[t] + k] = amount[k][own];
        invested[ip] = -before;
        return;
    }
    float base = in ? v[1] : v[0], c = in ? v[0] - v[1] : 0.f;
    // Blend in the stack-off all-in of a flop pot, as on the CPU.
    if (done > 1 + in) {
        float w = weight[t];
        if (in) {
            size_t tp = (size_t)t * np + p;
            float win = v[2], lose = v[3], whole = wins[tp];
            float in_it = PF_FMA(commit[tp] / whole, win - lose, lose);
            base = PF_FMA(1.f - w, base, PF_MUL(w, in_it));
            c = PF_FMA(1.f - w, c, PF_MUL(PF_MUL(w, flop_pot[t]) / whole, win - lose));
        } else {
            base = PF_FMA(1.f - w, base, PF_MUL(w, v[1]));
        }
    }
    if (in) {
        c = fmaxf(c, 0.f);
        pots[nd] = c;
        potg[nd] = c * gross[t];
    } else if (has_split) {
        // A folded seat while the other two are all in: how often they split.
        float extra = split[(size_t)t * np + p];
        float tied = extra != 0.f && __popc(seats) == 2 ? odds[tie[t]] : 0.f;
        base = PF_FMA(tied, extra, base);
    }
    invested[ip] = -base;
}

// Split pots of an all-in between traverser p and one other player, when
// split-pot corrections are active: `terms` has those p is in with something to
// gain or lose. Runs after their showdown values are written and before blockers
// rescale them (removal.cu). A row of `deals` is the blockers' weight of an
// opponent class against every hero class (1 without blockers), of `tied` that
// times the chance the two split. A block takes eight terminals.
extern "C" __global__ void __launch_bounds__(192) pf_icm_split(
    const u32* __restrict__ terms, int count, int p, int np,
    const u32* __restrict__ nodes, const float* __restrict__ split,
    const int* __restrict__ live, const float* __restrict__ deals,
    const float* __restrict__ tied, const u32* __restrict__ reach_src,
    const float* __restrict__ reach, const float* __restrict__ reach_mass,
    const u32* __restrict__ val_slot, float* val)
{
    if (count <= 0) return;
    size_t place = (size_t)blockIdx.x * ICM_RANGES;
    if (place >= (size_t)count) return;
    int first = (int)place;
    __shared__ IcmRoom room;
    __shared__ float s_mass[ICM_SEATS][16], s_worth[ICM_RANGES];
    __shared__ u32 s_src[ICM_RANGES], s_slot[ICM_RANGES];
    // Sixteen threads look up one terminal: a seat each.
    int mine = threadIdx.x >> 4, q = threadIdx.x & 15;
    if (mine < ICM_RANGES && q < ICM_SEATS) {
        bool there = mine < count - first;
        float mass = there ? 1.f : 0.f;
        if (there && q < np) {
            u32 t = terms[first + mine], nd = nodes[t];
            if (q == p) {
                s_worth[mine] = split[(size_t)t * np + p];
                s_slot[mine] = val_slot[nd];
            } else {
                u32 block = reach_src[(size_t)nd * np + q];
                mass = reach_mass[block];
                if ((live[nd] >> q) & 1) s_src[mine] = block; // p has one opponent
            }
        }
        s_mass[q][mine] = mass;
    }
    __syncthreads();
    if (threadIdx.x < ICM_RANGES) {
        float prob = 1.f;
        #pragma unroll
        for (int k = 0; k < ICM_SEATS; k++) prob = PF_MUL(prob, s_mass[k][threadIdx.x]);
        s_mass[0][threadIdx.x] = prob;
    }
    __syncthreads();
    IcmRanges r;
    u32 slot[ICM_RANGES];
    float worth[ICM_RANGES];
    #pragma unroll
    for (int k = 0; k < ICM_RANGES; k++) {
        float prob = s_mass[0][k];
        bool there = prob > 0.f;
        r.src[k] = there ? s_src[k] : 0;
        r.mass[k] = there ? 1.f : 0.f; // the opponent's reach as it is
        r.per[k] = 1.f;
        slot[k] = there ? s_slot[k] : 0;
        worth[k] = there ? PF_MUL(prob, s_worth[k]) : 0.f;
    }
    int held = icm_shares(r, reach, room);
    // of all the deals, and of those that are split
    const float* table[2] = {deals, tied};
    float sum[2][ICM_RANGES];
    icm_sums(table, held, room, sum);
    #pragma unroll
    for (int k = 0; k < ICM_RANGES; k++)
        if (threadIdx.x < NC && r.mass[k] > 0.f && sum[0][k] > 0.f)
            val[(size_t)slot[k] * NC + threadIdx.x] += worth[k] * sum[1][k] / sum[0][k];
}
