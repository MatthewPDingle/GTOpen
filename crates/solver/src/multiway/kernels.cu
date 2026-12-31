// Level-synchronous three-player CFR kernels.
//
// Conventions:
//  - reachK (K = 0, 1, 2): player K's reaches, a vector of nhK entries per slot.
//  - cfv: counterfactual values of the current traverser p, nh_max floats
//    per slot (levels alternate between two halves, so a level's values live
//    until its parent level has read them).
//  - Arenas are action-major per node: regrets[off + a * nh + i].
//  - A block works out one node, and reads all that is to know about it in one
//    record (act_t, deal_t, edge_t here and end_t in ends.cu; gpu.rs makes them).
//  - What the hands come to where they end is in ends.cu, which follows this
//    file in the program.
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

// A player's hands as a thread of a block goes through them: `first`, `first` + `step`
// and so on below `n`. A slot of values has `room` numbers. (Asked for once, at the start
// of a kernel: on an AMD card a question for the block's shape can be a call.)
struct hands_t {
    int first, step, n, room;
};
#define HANDS(n, room) {(int)threadIdx.x, (int)blockDim.x, n, room}

// Player k's of three.
template <class T> __device__ __forceinline__ T* pick(T* x0, T* x1, T* x2, int k) {
    return k == 0 ? x0 : (k == 1 ? x1 : x2);
}
__device__ __forceinline__ int pick(int x0, int x1, int x2, int k) { return k == 0 ? x0 : (k == 1 ? x1 : x2); }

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

// ---------------------------------------------------------------------------
// Cards.

// A branch below a dealt card: a player's reach there is the one before without the
// hands that hold the card.
struct edge_t {
    u32 from[3], to[3]; // slots of the players' reaches
    u32 card, spare;
};

// Down sweep: for all three players, or only player `only`.
extern "C" __global__ void mw_down_chance(
    const edge_t* __restrict__ edges, int start, int count, int only,
    const u64* __restrict__ m0, const u64* __restrict__ m1, const u64* __restrict__ m2,
    reach_t* reach0, reach_t* reach1, reach_t* reach2, int nh0, int nh1, int nh2)
{
    const int b = blockIdx.x, step = blockDim.x;
    if (b >= count) return;
    const edge_t e = edges[start + b];
    const u64 card = 1ull << e.card;
    const int lo = only <= 0 ? 0 : (only == 1 ? nh0 : nh0 + nh1);
    const int hi = only == 0 ? nh0 : (only == 1 ? nh0 + nh1 : nh0 + nh1 + nh2);
    for (int t = lo + threadIdx.x; t < hi; t += step) {
        const int k = t < nh0 ? 0 : (t < nh0 + nh1 ? 1 : 2), i = t - (k == 0 ? 0 : (k == 1 ? nh0 : nh0 + nh1));
        const int nh = pick(nh0, nh1, nh2, k);
        reach_t* reach = pick(reach0, reach1, reach2, k);
        reach_t r = reach[(u64)e.from[k] * nh + i]; // (copied as it is, without a detour over f32)
        if (pick(m0, m1, m2, k)[i] & card) r = 0.f;
        reach[(u64)e.to[k] * nh + i] = r;
    }
}

// A node where a card is dealt, and what follows each of its cards.
struct deal_t {
    u32 value, avg;   // slots of its values, of the average ones
    float part;       // one card's share, for a hand that is still possible
    u32 first, count; // its cards in the list
    u32 all;          // how many cards they stand for
};
struct alignas(16) card_t {
    u32 value, avg;   // slots of the values below it (avg SENT: the hand ends there,
                      // and has one value for both)
    u32 how;          // card | suit swap << 8 | cards it stands for << 16
    u32 spare;
};

// Up sweep: a hand's value is the average over the cards it does not hold.
//  - Under suit isomorphism the branch may be that of the card's twin: hand i's value
//    is then that of the hand with the suits swapped, hp[swap * nh_p + i].
//  - Where one card is solved for each group of similar ones (a first pass), it counts
//    for all of them. A hand that holds it misses the whole group, so its average is
//    taken over the cards it does see; else those are all but its own two.
// Eight cards at a time, and one kind of load after the other: mixed, each card would
// wait for the one before.
template <bool BOTH> __device__ __forceinline__ void deal_rows(
    const deal_t& d, const card_t* cards, const u64* mp_, const u32* hp, float* cfv, float* cfv_avg, const hands_t h)
{
    const int n = d.count, nh = h.n;
    for (int i = h.first; i < nh; i += h.step) {
        const u64 held = mp_[i];
        float v = 0.f, va = 0.f;
        int seen = 0;
        for (int c = 0; c < n; c += 8) {
            card_t to[8];
            u32 j[8], swaps = 0u;
            float x[8], y[8];
            #pragma unroll
            for (int k = 0; k < 8; k++) {
                if (c + k < n) to[k] = cards[d.first + c + k];
                else { to[k].value = d.value; to[k].avg = SENT; to[k].how = 0u; }
            }
            #pragma unroll
            for (int k = 0; k < 8; k++) { j[k] = i; swaps |= to[k].how >> 8 & 255u; }
            if (swaps) {
                #pragma unroll
                for (int k = 0; k < 8; k++) {
                    const u32 swap = to[k].how >> 8 & 255u;
                    if (swap) j[k] = hp[(u64)swap * nh + i];
                }
            }
            #pragma unroll
            for (int k = 0; k < 8; k++) {
                const bool active = c + k < n;
                x[k] = active ? cfv[(u64)to[k].value * h.room + j[k]] : 0.f;
                if (BOTH && active && to[k].avg != SENT) y[k] = cfv_avg[(u64)to[k].avg * nh + j[k]];
            }
            #pragma unroll
            for (int k = 0; k < 8; k++) {
                const int of = (held >> (to[k].how & 63u) & 1ull) ? 0 : (int)(to[k].how >> 16);
                if (of == 0) continue;
                seen += of;
                v += (float)of * x[k];
                if (BOTH) va += (float)of * (to[k].avg != SENT ? y[k] : x[k]);
            }
        }
        const float scale = seen > 0 ? (float)((int)d.all - 2) / (float)seen : 0.f;
        cfv[(u64)d.value * h.room + i] = v * d.part * scale;
        if (BOTH) cfv_avg[(u64)d.avg * nh + i] = va * d.part * scale;
    }
}

extern "C" __global__ void mw_up_chance(
    const deal_t* __restrict__ deals, int start, int count, const card_t* __restrict__ cards,
    const u64* __restrict__ mp_, const u32* __restrict__ hp, float* cfv, int nh_p, int nh_max)
{
    const int b = blockIdx.x;
    const hands_t h = HANDS(nh_p, nh_max);
    if (b >= count) return;
    const deal_t d = deals[start + b];
    deal_rows<false>(d, cards, mp_, hp, cfv, 0, h);
}

extern "C" __global__ void mw_up_chance_both(
    const deal_t* __restrict__ deals, int start, int count, const card_t* __restrict__ cards,
    const u64* __restrict__ mp_, const u32* __restrict__ hp, float* cfv, float* cfv_avg, int nh_p, int nh_max)
{
    const int b = blockIdx.x;
    const hands_t h = HANDS(nh_p, nh_max);
    if (b >= count) return;
    const deal_t d = deals[start + b];
    deal_rows<true>(d, cards, mp_, hp, cfv, cfv_avg, h);
}

// ---------------------------------------------------------------------------
// Decisions.

// One decision, in the order of the work lists: all that the kernels ask of it.
// A node's children lie side by side: the value of action a is in slot
// `value_to` + a, the player's reach after it in `reach_to` + a.
struct act_t {
    u64 off;              // its numbers in the player's arenas (RIVER_BIT: in the river's)
    u32 lock;             // its locked strategy in lock_sigma (SENT: none)
    u32 node;             // its number: for its scales and its rounding
    u32 who;              // player | number of actions << 8
    u32 ends;             // bit a: the hand ends with action a
    u32 value, value_to;  // slots of values: its own, its first child's
    u32 reach, reach_to;  // the same of the player's reach
    u32 avg, avg_to;      // the same of average values: actions that end the hand have none
};

// A warp waits for the card's memory far longer than it computes. So a hand's
// numbers of four actions are all asked for before the first of them is used,
// and a node of up to four actions (most are) asks for each of its numbers once.
// With more actions four at a time follow each other, read again for every pass.

// How a player's numbers are kept. now() and avg() are what an action weighs in
// the strategy of this round and in the average one, before the division by the
// sum of the node's actions; share() and pass() divide.
struct full_t {
    float *reg, *prd, *str;
    __device__ __forceinline__ float learned(u64 k) const { return reg[k]; }
    __device__ __forceinline__ float weight(float r, u64 k) const {
        r = fmaxf(r, 0.f);
        return prd ? fmaxf(r + prd[k], 0.f) : r;
    }
    __device__ __forceinline__ float now(u64 k) const { return weight(reg[k], k); }
    __device__ __forceinline__ float avg(u64 k) const { return str[k]; }
    __device__ __forceinline__ float share(float w, float sum) const { return w / sum; }
    __device__ __forceinline__ float pass(float r, float w, float sum) const { return r * (w / sum); }
    __device__ __forceinline__ float even(float r, int na) const { return r * (1.f / na); }
};

// The down sweep at one decision: the player's reach after each action.
template <class S> __device__ __forceinline__ void down_rows(
    const S s, u64 off, bool avg, float least, const reach_t* src, reach_t* dst, int na, const hands_t h)
{
    const int nh = h.n;
    for (int i = h.first; i < nh; i += h.step) {
        const float r = src[i];
        const u64 k = off + i;
        float x[4], sum = 0.f;
        for (int a = 0; a < na; a += 4) {
            #pragma unroll
            for (int j = 0; j < 4; j++)
                x[j] = a + j < na ? (avg ? s.avg(k + (u32)((a + j) * nh)) : s.now(k + (u32)((a + j) * nh))) : 0.f;
            #pragma unroll
            for (int j = 0; j < 4; j++) sum += x[j];
        }
        const bool ok = sum > least;
        // from the last four back: they are still here
        for (int a = (na - 1) & ~3; a >= 0; a -= 4) {
            if (a + 4 < na) {
                #pragma unroll
                for (int j = 0; j < 4; j++)
                    x[j] = avg ? s.avg(k + (u32)((a + j) * nh)) : s.now(k + (u32)((a + j) * nh));
            }
            #pragma unroll
            for (int j = 0; j < 4; j++)
                if (a + j < na) dst[(u32)((a + j) * nh) + i] = ok ? s.pass(r, x[j], sum) : s.even(r, na);
        }
    }
}

// The same with a locked strategy.
__device__ __forceinline__ void down_locked(const float* sigma, const reach_t* src, reach_t* dst, int na, const hands_t h) {
    for (int i = h.first; i < h.n; i += h.step) {
        const float r = src[i];
        for (int a = 0; a < na; a++) dst[(u64)a * h.n + i] = r * sigma[(u64)a * h.n + i];
    }
}

// Where another player decides, a hand's value is the sum of its values after
// every action. `c`: the children's values, one after the other.
__device__ __forceinline__ void sum_rows(const float* c, float* out, int na, const hands_t h) {
    for (int i = h.first; i < h.n; i += h.step) {
        float v = 0.f;
        for (int a = 0; a < na; a += 4) {
            float x[4];
            #pragma unroll
            for (int j = 0; j < 4; j++) x[j] = a + j < na ? c[(u32)((a + j) * h.room) + i] : 0.f;
            #pragma unroll
            for (int j = 0; j < 4; j++) v += x[j];
        }
        out[i] = v;
    }
}

// What the player's own hands come to without learning anything: with a locked
// strategy (`sigma`), a best response (mode 1) or the average strategy (mode 2).
template <class S> __device__ __forceinline__ void value_rows(
    const S s, u64 off, const float* sigma, int mode, const float* c, float* out, int na, const hands_t h)
{
    const int nh = h.n;
    for (int i = h.first; i < nh; i += h.step) {
        const u64 k = off + i;
        float x[4], w[4], sum = 0.f;
        for (int a = 0; a < na && !sigma && mode == 2; a += 4) {
            #pragma unroll
            for (int j = 0; j < 4; j++) w[j] = a + j < na ? s.avg(k + (u32)((a + j) * nh)) : 0.f;
            #pragma unroll
            for (int j = 0; j < 4; j++) sum += w[j];
        }
        const bool best = !sigma && mode == 1, ok = sum > 0.f;
        float v = 0.f;
        for (int a = 0; a < na; a += 4) {
            #pragma unroll
            for (int j = 0; j < 4; j++) {
                x[j] = a + j < na ? c[(u32)((a + j) * h.room) + i] : 0.f;
                w[j] = a + j < na && !best ? (sigma ? sigma[(u32)((a + j) * nh) + i] : s.avg(k + (u32)((a + j) * nh))) : 0.f;
            }
            #pragma unroll
            for (int j = 0; j < 4; j++) {
                if (a + j >= na) continue;
                if (best) v = (a + j == 0) ? x[j] : fmaxf(v, x[j]);
                else v += (sigma ? w[j] : (na == 1 ? 1.f : (ok ? s.share(w[j], sum) : 1.f / na))) * x[j];
            }
        }
        out[i] = v;
    }
}

// The traverser's own decision in a round: its hands' values with the strategy
// of this round, and what the regrets and the average learn from them.
__device__ __forceinline__ void learn_rows(
    const full_t s, u64 off, const reach_t* rp, const float* disc, const float* c, float* out, int na, const hands_t h)
{
    const int nh = h.n;
    const float dpos = disc[0], dneg = disc[1], dstr = disc[2];
    const float uni = 1.f / na;
    const bool few = na <= 4;
    for (int i = h.first; i < nh; i += h.step) {
        const u64 k = off + i;
        const float rr = rp[i];
        float g[4], x[4], t[4], w[4], sum = 0.f, v = 0.f;
        for (int a = 0; a < na; a += 4) {
            #pragma unroll
            for (int j = 0; j < 4; j++) {
                const bool on = a + j < na;
                const u64 at = k + (u32)((a + j) * nh);
                g[j] = on ? s.reg[at] : 0.f;
                x[j] = on && few ? c[(u32)(j * h.room) + i] : 0.f;
                t[j] = on && few ? s.str[at] : 0.f;
            }
            #pragma unroll
            for (int j = 0; j < 4; j++) {
                w[j] = a + j < na ? s.weight(g[j], k + (u32)((a + j) * nh)) : 0.f;
                sum += w[j];
            }
        }
        const bool ok = sum > 1e-12f;
        for (int a = 0; a < na; a += 4) {
            if (!few) {
                #pragma unroll
                for (int j = 0; j < 4; j++) {
                    w[j] = a + j < na ? s.now(k + (u32)((a + j) * nh)) : 0.f;
                    x[j] = a + j < na ? c[(u32)((a + j) * h.room) + i] : 0.f;
                }
            }
            #pragma unroll
            for (int j = 0; j < 4; j++) {
                w[j] = ok ? s.share(w[j], sum) : uni;
                v += w[j] * x[j];
            }
        }
        out[i] = v;
        for (int a = 0; a < na; a += 4) {
            if (!few) {
                #pragma unroll
                for (int j = 0; j < 4; j++) {
                    const bool on = a + j < na;
                    const u64 at = k + (u32)((a + j) * nh);
                    g[j] = on ? s.reg[at] : 0.f;
                    x[j] = on ? c[(u32)((a + j) * h.room) + i] : 0.f;
                    t[j] = on ? s.str[at] : 0.f;
                    w[j] = on ? s.weight(g[j], at) : 0.f;
                }
                #pragma unroll
                for (int j = 0; j < 4; j++) w[j] = ok ? s.share(w[j], sum) : uni;
            }
            #pragma unroll
            for (int j = 0; j < 4; j++) {
                if (a + j >= na) continue;
                const u64 at = k + (u32)((a + j) * nh);
                const float d = x[j] - v;
                s.reg[at] = g[j] * (g[j] > 0.f ? dpos : dneg) + d;
                s.str[at] = fmaf(rr, w[j], t[j] * dstr);
                if (s.prd) s.prd[at] = d;
            }
        }
    }
}

// The accuracy check's walk at one decision: the values if the player answers
// best (`out`) and if it plays its average (`avg_out`), in one go. An action
// that ends the hand has one value for both, among the first.
template <class S> __device__ __forceinline__ void both_rows(
    const S s, const act_t& d, u64 off, bool own, const float* sigma, const float* c, const float* ca,
    float* out, float* avg_out, const hands_t h)
{
    const int na = d.who >> 8, nh = h.n;
    const bool best = own && !sigma, few = na <= 4;
    const float uni = 1.f / (float)na;
    for (int i = h.first; i < nh; i += h.step) {
        const u64 k = off + i;
        float b[4], x[4], w[4], sum = 0.f;
        float vb = 0.f, va = 0.f;
        // twice over the actions if their weights have to be added up first
        for (int pass = best && !few ? 0 : 1; pass < 2; pass++) {
            for (int a = 0; a < na; a += 4) {
                #pragma unroll
                for (int j = 0; j < 4; j++) {
                    const bool on = a + j < na;
                    w[j] = !on ? 0.f : (best ? s.avg(k + (u32)((a + j) * nh)) : (sigma ? sigma[(u32)((a + j) * nh) + i] : 1.f));
                    if (pass == 0) continue;
                    b[j] = on ? c[(u32)((a + j) * h.room) + i] : 0.f;
                    const int before = __popc(d.ends & ((1u << (a + j)) - 1u));
                    x[j] = on && !(d.ends >> (a + j) & 1u) ? ca[(u32)((a + j - before) * nh) + i] : 0.f;
                }
                if (pass == 0 || (best && few)) {
                    #pragma unroll
                    for (int j = 0; j < 4; j++) sum += w[j];
                }
                if (pass == 0) continue;
                const bool ok = sum > 0.f;
                #pragma unroll
                for (int j = 0; j < 4; j++) {
                    if (a + j >= na) continue;
                    if (best) w[j] = na == 1 ? 1.f : (ok ? s.share(w[j], sum) : uni);
                    vb = best ? ((a + j == 0) ? b[j] : fmaxf(vb, b[j])) : vb + w[j] * b[j];
                    va += w[j] * ((d.ends >> (a + j) & 1u) ? b[j] : x[j]);
                }
            }
        }
        out[i] = vb;
        avg_out[i] = va;
    }
}

extern "C" __global__ void mw_down_action(
    const act_t* __restrict__ acts, int start, int count, int mode,
    float* reg0, float* reg1, float* reg2,
    float* prd0, float* prd1, float* prd2,
    float* str0, float* str1, float* str2,
    const float* __restrict__ lock_sigma,
    reach_t* reach0, reach_t* reach1, reach_t* reach2,
    int nh0, int nh1, int nh2)
{
    const int b = blockIdx.x;
    if (b >= count) return;
    const act_t d = acts[start + b];
    const int k = d.who & 255, na = d.who >> 8;
    const hands_t h = HANDS(pick(nh0, nh1, nh2, k), 0);
    const int nh = h.n;
    reach_t* reach = pick(reach0, reach1, reach2, k);
    const reach_t* src = reach + (u64)d.reach * nh;
    reach_t* dst = reach + (u64)d.reach_to * nh;
    if (d.lock != SENT) return down_locked(lock_sigma + d.lock, src, dst, na, h);
    const full_t s = {pick(reg0, reg1, reg2, k), pick(prd0, prd1, prd2, k), pick(str0, str1, str2, k)};
    down_rows(s, d.off, mode != 0, mode == 0 ? 1e-12f : 0.f, src, dst, na, h);
}

// Up sweep. mode 0: a round (the traverser's hands play this round's strategy
// and learn); mode 1: its best response; mode 2: its average strategy.
extern "C" __global__ void mw_up_action(
    const act_t* __restrict__ acts, int start, int count, int p, int mode,
    float* reg, float* prd, float* str, const float* __restrict__ lock_sigma,
    const reach_t* __restrict__ reach_p, const float* __restrict__ disc,
    float* cfv, int nh_p, int nh_max)
{
    const int b = blockIdx.x;
    const hands_t h = HANDS(nh_p, nh_max);
    if (b >= count) return;
    const act_t d = acts[start + b];
    const int na = d.who >> 8;
    const float* c = cfv + (u64)d.value_to * nh_max;
    float* out = cfv + (u64)d.value * nh_max;
    const full_t s = {reg, prd, str};
    if ((int)(d.who & 255) != p) sum_rows(c, out, na, h);
    else if (d.lock != SENT || mode != 0)
        value_rows(s, d.off, d.lock != SENT ? lock_sigma + d.lock : 0, mode, c, out, na, h);
    else learn_rows(s, d.off, reach_p + (u64)d.reach * nh_p, disc, c, out, na, h);
}

extern "C" __global__ void mw_up_action_both(
    const act_t* __restrict__ acts, int start, int count, int p,
    float* str, const float* __restrict__ lock_sigma, float* cfv, float* cfv_avg, int nh_p, int nh_max)
{
    const int b = blockIdx.x;
    const hands_t h = HANDS(nh_p, nh_max);
    if (b >= count) return;
    const act_t d = acts[start + b];
    const bool own = (int)(d.who & 255) == p;
    const full_t s = {0, 0, str};
    both_rows(s, d, d.off, own, own && d.lock != SENT ? lock_sigma + d.lock : 0, cfv + (u64)d.value_to * nh_max,
              cfv_avg + (u64)d.avg_to * nh_p, cfv + (u64)d.value * nh_max, cfv_avg + (u64)d.avg * nh_p, h);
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

// Exact power-of-two boost when a positive finite scale is tiny (< 1e-30, down to FLT_TRUE_MIN):
// multiplying both value and max by 2^64 shifts only the exponent (0 ULP) and keeps top/max finite.
__device__ __forceinline__ float scale_boost(float max_v) {
    return max_v < 1e-30f ? 18446744073709551616.0f : 1.f;
}

// Numbers kept in small: they are divided once for all of a node's actions.
struct packed_t {
    __device__ __forceinline__ float share(float w, float sum) const {
        const float inv = 1.f / sum;
        return isfinite(inv) ? w * inv : w / sum;
    }
    __device__ __forceinline__ float pass(float r, float w, float sum) const {
        return r * share(w, sum);
    }
    __device__ __forceinline__ float even(float r, int na) const { return r / (float)na; }
};

// 16 bits. Without predictions the scale of the regrets does not matter to the
// strategy, and `kr` and `kp` are not needed for it.
struct half_t : packed_t {
    i16 *rq, *pq;
    u16* sq;
    float kr, kp;
    __device__ __forceinline__ float learned(u64 k) const { return (float)rq[k]; }
    __device__ __forceinline__ float weight(float q, u64 k) const {
        q = fmaxf(q, 0.f);
        return pq ? fmaxf(q * kr + (float)pq[k] * kp, 0.f) : q;
    }
    __device__ __forceinline__ float now(u64 k) const { return weight(learned(k), k); }
    __device__ __forceinline__ float avg(u64 k) const { return (float)sq[k]; }
};

#ifdef SMALL_NUMBERS
// The river in 8 bits. A regret is sign * (q / 127)^2 of its node's scale; a
// strategy sum is (q / 255)^2 of it (river_mode 1) or q / 65535 as elsewhere
// (river_mode 2). river_mode 0 keeps the river in the 16-bit arenas.
typedef signed char i8;
typedef unsigned char u8;
// Set in act_t::off where the node's numbers lie in the river arenas.
#define RIVER_BIT (1ull << 63)

struct river_t : packed_t {
    i8* rq;
    u8* sq;
    int mode;
    __device__ __forceinline__ float learned(u64 k) const {
        const int q = rq[k];
        return (float)(q * abs(q));
    }
    __device__ __forceinline__ float weight(float q, u64) const { return fmaxf(q, 0.f); }
    __device__ __forceinline__ float now(u64 k) const { return weight(learned(k), k); }
    // Where strategy sum k lies, in one or in two bytes.
    __device__ __forceinline__ u8* sum(u64 k) const { return sq + (mode == 2 ? 2 * k : k); }
    __device__ __forceinline__ float avg(u64 k) const {
        const u8* at = sum(k);
        if (mode == 2) return (float)*(const u16*)at;
        const int q = *at;
        return (float)(q * q);
    }
};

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

// A node's largest new numbers, which become its scales.
struct most_t {
    float reg, str, prd;
    __device__ __forceinline__ static float over_warp(float x) {
        #pragma unroll
        for (int o = 16; o > 0; o >>= 1) x = fmaxf(x, __shfl_down_sync(0xffffffffu, x, o));
        return x;
    }
    // Over the block. sh: 3 floats for each of its warps.
    __device__ __forceinline__ void over_block(float* sh, const hands_t h) {
        reg = over_warp(reg);
        str = over_warp(str);
        prd = over_warp(prd);
        const int warps = h.step >> 5;
        if ((h.first & 31) == 0) {
            float* mine = sh + 3 * (h.first >> 5);
            mine[0] = reg; mine[1] = str; mine[2] = prd;
        }
        __syncthreads();
        reg = str = prd = 0.f;
        for (int w = 0; w < warps; w++) {
            reg = fmaxf(reg, sh[3 * w]);
            str = fmaxf(str, sh[3 * w + 1]);
            prd = fmaxf(prd, sh[3 * w + 2]);
        }
    }
};

// Writes a node's new numbers, rounded with one threshold for all of them.
struct half_out {
    half_t s;
    float ur, us, rk, sk, pk;
    bool rok, sok, pok;
    most_t m;
    __device__ __forceinline__ half_out(const half_t& of, const most_t& most, u32 n, u32 iteration) : s(of), m(most) {
        const u64 seed = ((u64)iteration << 32) | (u64)n;
        ur = rounding_uniform(seed);
        us = rounding_uniform(seed ^ 0xD1B54A32D192ED03ull);
        rok = m.reg > 0.f && isfinite(m.reg);
        sok = m.str > 0.f && isfinite(m.str);
        pok = m.prd > 0.f && isfinite(m.prd);
        rk = rok ? 32767.f / (m.reg * scale_boost(m.reg)) : 0.f;
        sk = sok ? 65535.f / (m.str * scale_boost(m.str)) : 0.f;
        pk = pok ? 32767.f / (m.prd * scale_boost(m.prd)) : 0.f;
    }
    __device__ __forceinline__ void put(u64 k, int, int, float r, float t, float d) const {
        const float rv = (r * scale_boost(m.reg)) * rk;
        const float sv = (fmaxf(t, 0.f) * scale_boost(m.str)) * sk;
        const float pv = (d * scale_boost(m.prd)) * pk;
        s.rq[k] = !rok || isnan(r) ? 0 : (r == m.reg ? 32767 : (r == -m.reg ? -32767 : (i16)round_unbiased(rv, ur)));
        s.sq[k] = !sok || isnan(t) ? 0 : (t == m.str ? 65535 : (u16)round_unbiased(sv, us));
        if (s.pq) s.pq[k] = !pok || isnan(d) ? 0 : (i16)rintf(pv);
    }
};

#ifdef SMALL_NUMBERS
// The river's numbers are rounded one by one, not with the node's threshold:
// 8-bit steps are wide, and a shared threshold would move all of a node's
// hands the same way.
struct river_out {
    river_t s;
    u32 seed;
    float us, r_sq, s_k;
    bool rok, sok, pok;
    most_t m;
    __device__ __forceinline__ river_out(const river_t& of, const most_t& most, u32 n, u32 iteration) : s(of), m(most) {
        seed = hash32(iteration * 0x9E3779B9u ^ n);
        us = rounding_uniform((((u64)iteration << 32) | (u64)n) ^ 0xD1B54A32D192ED03ull);
        rok = m.reg > 0.f && isfinite(m.reg);
        sok = m.str > 0.f && isfinite(m.str);
        pok = false;
        r_sq = rok ? 16129.0f / (m.reg * scale_boost(m.reg)) : 0.f;
        s_k = sok ? (of.mode == 2 ? 65535.0f : 65025.0f) / (m.str * scale_boost(m.str)) : 0.f;
    }
    __device__ __forceinline__ void put(u64 k, int i, int a, float r, float t, float) const {
        const u32 h = hash32((seed ^ ((u32)i * 0x9E3779B9u)) + (u32)a * 0x85EBCA6Bu);
        const float rb = scale_boost(m.reg), sb = scale_boost(m.str);
        const int c = rok ? round_sqrt_fast(fabsf(r) * rb, m.reg * rb, r_sq, 127, (float)(h & 0xFFFFu) * (1.0f / 65536.0f)) : 0;
        s.rq[k] = (i8)(r < 0.f ? -c : c);
        u8* at = s.sum(k);
        if (s.mode == 2)
            *(u16*)at = !sok || isnan(t) ? 0 : (t >= m.str ? 65535 : (u16)round_unbiased((fmaxf(t, 0.f) * sb) * s_k, us));
        else
            *at = !sok ? 0 : (u8)round_sqrt_fast(t * sb, m.str * sb, s_k, 255, (float)(h >> 16) * (1.0f / 65536.0f));
    }
};
#endif

// learn_rows on small numbers. kr, ks: what a regret and a strategy sum are
// worth, the round's discount of the sums among it.
template <class OUT, class S> __device__ __forceinline__ void learn_packed(
    const S s, const act_t& d, u64 off, float least, float kr, float ks, const float* disc, float* rsc, float* psc, float* ssc,
    const reach_t* rp, const float* c, float* out, const hands_t h, float* sh)
{
    const int na = d.who >> 8, nh = h.n;
    const float dpos = disc[0], dneg = disc[1], uni = 1.f / (float)na;
    const u32 iteration = __float_as_uint(disc[3]);
    const bool few = na <= 4;
    most_t most = {0.f, 0.f, 0.f};
    // Twice over the hands: the largest of the new numbers, then the numbers.
    for (int pass = 0; pass < 2; pass++) {
        const OUT to(s, most, d.node, iteration);
        for (int i = h.first; i < nh; i += h.step) {
            const u64 k = off + i;
            const float rr = rp[i];
            float g[4], x[4], t[4], w[4], sum = 0.f, v = 0.f;
            for (int a = 0; a < na; a += 4) {
                #pragma unroll
                for (int j = 0; j < 4; j++) {
                    const bool on = a + j < na;
                    const u64 at = k + (u32)((a + j) * nh);
                    g[j] = on ? s.learned(at) : 0.f;
                    x[j] = on && few ? c[(u32)(j * h.room) + i] : 0.f;
                    t[j] = on && few ? s.avg(at) : 0.f;
                }
                #pragma unroll
                for (int j = 0; j < 4; j++) {
                    w[j] = a + j < na ? s.weight(g[j], k + (u32)((a + j) * nh)) : 0.f;
                    sum += w[j];
                }
            }
            const bool ok = sum > least;
            for (int a = 0; a < na; a += 4) {
                if (!few) {
                    #pragma unroll
                    for (int j = 0; j < 4; j++) {
                        w[j] = a + j < na ? s.now(k + (u32)((a + j) * nh)) : 0.f;
                        x[j] = a + j < na ? c[(u32)((a + j) * h.room) + i] : 0.f;
                    }
                }
                #pragma unroll
                for (int j = 0; j < 4; j++) {
                    w[j] = ok ? s.share(w[j], sum) : uni;
                    v += w[j] * x[j];
                }
            }
            if (pass == 0) out[i] = v;
            for (int a = 0; a < na; a += 4) {
                if (!few) {
                    #pragma unroll
                    for (int j = 0; j < 4; j++) {
                        const bool on = a + j < na;
                        const u64 at = k + (u32)((a + j) * nh);
                        g[j] = on ? s.learned(at) : 0.f;
                        x[j] = on ? c[(u32)((a + j) * h.room) + i] : 0.f;
                        t[j] = on ? s.avg(at) : 0.f;
                        w[j] = on ? s.weight(g[j], at) : 0.f;
                    }
                    #pragma unroll
                    for (int j = 0; j < 4; j++) w[j] = ok ? s.share(w[j], sum) : uni;
                }
                #pragma unroll
                for (int j = 0; j < 4; j++) {
                    if (a + j >= na) continue;
                    const float d = x[j] - v;
                    const float nr = g[j] * kr * (g[j] > 0.f ? dpos : dneg) + d;
                    const float nt = fmaf(rr, w[j], t[j] * ks);
                    if (pass == 0) {
                        most.reg = fmaxf(most.reg, fabsf(nr));
                        most.str = fmaxf(most.str, nt);
                        most.prd = fmaxf(most.prd, fabsf(d));
                    } else to.put(k + (u32)((a + j) * nh), i, a + j, nr, nt, d);
                }
            }
        }
        if (pass == 0) most.over_block(sh, h);
        else if (h.first == 0) {
            rsc[d.node] = to.rok ? most.reg : 0.f;
            ssc[d.node] = to.sok ? most.str : 0.f;
            if (psc) psc[d.node] = to.pok ? most.prd : 0.f;
        }
    }
}

extern "C" __global__ void mw_down_action_q(
    const act_t* __restrict__ acts, int start, int count, int mode,
    i16* rq0, i16* rq1, i16* rq2, i16* pq0, i16* pq1, i16* pq2, u16* sq0, u16* sq1, u16* sq2,
    const float* rsc0, const float* rsc1, const float* rsc2,
    const float* psc0, const float* psc1, const float* psc2,
    const float* __restrict__ lock_sigma,
    reach_t* reach0, reach_t* reach1, reach_t* reach2,
    int nh0, int nh1, int nh2
#ifdef SMALL_NUMBERS
    , u64 river_mode, i8* rrq0, i8* rrq1, i8* rrq2, u8* rsq0, u8* rsq1, u8* rsq2
#endif
    )
{
    const int b = blockIdx.x;
    if (b >= count) return;
    const act_t d = acts[start + b];
    const int k = d.who & 255, na = d.who >> 8;
    const hands_t h = HANDS(pick(nh0, nh1, nh2, k), 0);
    const int nh = h.n;
    reach_t* reach = pick(reach0, reach1, reach2, k);
    const reach_t* src = reach + (u64)d.reach * nh;
    reach_t* dst = reach + (u64)d.reach_to * nh;
    // (a locked strategy stays f32, on the river too)
    if (d.lock != SENT) return down_locked(lock_sigma + d.lock, src, dst, na, h);
#ifdef SMALL_NUMBERS
    if (d.off & RIVER_BIT) {
        river_t s;
        s.rq = pick(rrq0, rrq1, rrq2, k);
        s.sq = pick(rsq0, rsq1, rsq2, k);
        s.mode = (int)river_mode;
        return down_rows(s, d.off & ~RIVER_BIT, mode != 0, 0.f, src, dst, na, h);
    }
#endif
    half_t s;
    s.rq = pick(rq0, rq1, rq2, k);
    s.pq = pick(pq0, pq1, pq2, k);
    s.sq = pick(sq0, sq1, sq2, k);
    s.kr = s.pq ? pick(rsc0, rsc1, rsc2, k)[d.node] / 32767.f : 0.f;
    s.kp = s.pq ? pick(psc0, psc1, psc2, k)[d.node] / 32767.f : 0.f;
    down_rows(s, d.off, mode != 0, mode == 0 ? 1e-12f : 0.f, src, dst, na, h);
}

// mw_up_action on small numbers.
extern "C" __global__ void __launch_bounds__(128) mw_up_action_q(
    const act_t* __restrict__ acts, int start, int count, int p, int mode,
    i16* rq, i16* pq, u16* sq, float* rsc, float* psc, float* ssc, const float* __restrict__ lock_sigma,
    const reach_t* __restrict__ reach_p, const float* __restrict__ disc,
    float* cfv, int nh_p, int nh_max
#ifdef SMALL_NUMBERS
    , u64 river_mode, i8* rrq, u8* rsq
#endif
    )
{
    __shared__ float sh[96];
    const int b = blockIdx.x;
    const hands_t h = HANDS(nh_p, nh_max);
    if (b >= count) return;
    const act_t d = acts[start + b];
    const int na = d.who >> 8;
    const float* c = cfv + (u64)d.value_to * nh_max;
    float* out = cfv + (u64)d.value * nh_max;
    const reach_t* rp = reach_p + (u64)d.reach * nh_p;
    const float* sigma = d.lock != SENT ? lock_sigma + d.lock : 0;
    if ((int)(d.who & 255) != p) return sum_rows(c, out, na, h);
#ifdef SMALL_NUMBERS
    if (d.off & RIVER_BIT) {
        river_t s;
        s.rq = rrq;
        s.sq = rsq;
        s.mode = (int)river_mode;
        const u64 off = d.off & ~RIVER_BIT;
        if (sigma || mode != 0) return value_rows(s, off, sigma, mode, c, out, na, h);
        return learn_packed<river_out>(s, d, off, 0.f, rsc[d.node] * (1.f / 16129.f),
            ssc[d.node] * disc[2] * (s.mode == 2 ? 1.f / 65535.f : 1.f / 65025.f), disc, rsc, 0, ssc, rp, c, out, h, sh);
    }
#endif
    half_t s;
    s.rq = rq;
    s.pq = pq;
    s.sq = sq;
    s.kr = rsc[d.node] / 32767.f;
    s.kp = pq ? psc[d.node] / 32767.f : 0.f;
    if (sigma || mode != 0) return value_rows(s, d.off, sigma, mode, c, out, na, h);
    learn_packed<half_out>(s, d, d.off, 1e-12f, s.kr, ssc[d.node] / 65535.f * disc[2], disc, rsc, psc, ssc, rp, c, out, h, sh);
}

extern "C" __global__ void mw_up_action_q_both(
    const act_t* __restrict__ acts, int start, int count, int p,
    u16* sq, const float* __restrict__ lock_sigma, float* cfv, float* cfv_avg, int nh_p, int nh_max
#ifdef SMALL_NUMBERS
    , u64 river_mode, i8* rrq, u8* rsq
#endif
    )
{
    const int b = blockIdx.x;
    const hands_t h = HANDS(nh_p, nh_max);
    if (b >= count) return;
    const act_t d = acts[start + b];
    const bool own = (int)(d.who & 255) == p;
    const float* sigma = own && d.lock != SENT ? lock_sigma + d.lock : 0;
    const float *c = cfv + (u64)d.value_to * nh_max, *ca = cfv_avg + (u64)d.avg_to * nh_p;
    float *out = cfv + (u64)d.value * nh_max, *avg_out = cfv_avg + (u64)d.avg * nh_p;
#ifdef SMALL_NUMBERS
    if (d.off & RIVER_BIT) {
        river_t s;
        s.rq = rrq;
        s.sq = rsq;
        s.mode = (int)river_mode;
        return both_rows(s, d, d.off & ~RIVER_BIT, own, sigma, c, ca, out, avg_out, h);
    }
#endif
    half_t s;
    s.rq = 0;
    s.pq = 0;
    s.sq = sq;
    s.kr = s.kp = 0.f;
    both_rows(s, d, d.off, own, sigma, c, ca, out, avg_out, h);
}

// Multiply a float buffer by `k` in place (used for lock-restart scaling of
// strategy arenas or per-node scales).
extern "C" __global__ void mw_scale(float* x, u64 n, float k) {
    for (u64 i = (u64)blockIdx.x * blockDim.x + threadIdx.x; i < n; i += (u64)gridDim.x * blockDim.x)
        x[i] *= k;
}
