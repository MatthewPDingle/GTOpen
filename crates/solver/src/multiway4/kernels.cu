// Exact four-seat CFR. NVRTC, no toolkit headers. The host checks both
// allocation size and every 32-bit index before uploading the plan.
typedef unsigned long long u64;
typedef unsigned int u32;
typedef unsigned short u16;
#define NONE 0xffffffffu
#define BLOCKED 0xffffffu
// The three scaled reaches sum to <2^22 apiece and a price is at
// most 2^24. Keep the temporary repair tag finite and out of range.
#define REPAIR (-0x1p120f)
#define CHANCE 4u
#define FOLD 5u
#define CHIPS 6u
#define WINNERS 7u
#define ORDERED 8u
#define DEV __device__ __forceinline__
#define FOR_HAND(i, n) for (u32 i = threadIdx.x; i < (n); i += blockDim.x)
#if __CUDA_ARCH__ >= 700 && __CUDACC_VER_MAJOR__ >= 12
#define PARAM const __grid_constant__ Params
#else
#define PARAM const Params
#endif

struct Node {
    u32 reach[4], offset, block, board, first, count, kind, live, price, lock, empty;
    float cost, denom;
};

struct Offsets {
    u64 nodes, deals, work, prices, cards, lookup, neighbors, conflicts, triangles, incident, links,
        groups, ranks, order, mirrors, perms, inv_mass, locks, reaches, values, partials, regrets,
        sums, pred, r_scale, s_scale, p_scale;
};
struct Params {
    Offsets at;
    u32 nh[4], base[4], total, stride, iso, compressed, predictive, cash;
    float chip_unit;
    u32 cross;
};
struct Step {
    u32 p, mode, hand, pivots; // train, average + best response, net terminal probe
    float pos, neg, strat;
};
static_assert(sizeof(Node) == 64 && sizeof(Params) == 280 && sizeof(Step) == 28,
              "bad four-seat ABI");

struct Game {
    char *data;
    const Params &c;
    DEV const Node &node(u32 i) const { return ((const Node *)(data + c.at.nodes))[i]; }
    DEV const float *reach(const Node &n, u32 p) const {
        return (const float *)(data + c.at.reaches) + n.reach[p];
    }
    DEV const u32 *cards(u32 p) const { return (const u32 *)(data + c.at.cards) + c.base[p]; }
    DEV const u32 *ranks(const Node &n, u32 p) const {
        return (const u32 *)(data + c.at.ranks) + (u64)n.board * c.total + c.base[p];
    }
    DEV u32 mirror(const Node &n, u32 p, u32 i) const {
        return c.iso ? ((const u16 *)(data + c.at.mirrors))[(u64)n.board * c.total + c.base[p] + i]
                     : i;
    }
    DEV float *row(u32 id) const {
        return (float *)(data + c.at.values) + (u64)id * (2 * c.stride);
    }
    DEV u32 index(u32 p, u32 a, u32 b) const {
        return ((const u16 *)(data + c.at.lookup))[(52 * p + a) * 52 + b];
    }
    DEV u64 neighbors(u32 p, u32 a) const {
        return ((const u64 *)(data + c.at.neighbors))[52 * p + a];
    }
    DEV float own(const Node &n, u32 p, u32 i) const {
        return n.reach[p] < c.total ? 1.f : reach(n, p)[i];
    }
};

DEV u32 card1(u32 h) { return h & 255; }
DEV u32 card2(u32 h) { return h >> 8; }
DEV u64 mask(u32 h) { return (1ull << card1(h)) | (1ull << card2(h)); }
DEV u32 take_card(u64 &bits) {
    u32 c = __ffsll(bits) - 1;
    bits &= bits - 1;
    return c;
}

struct Policy {
    Game g;
    const Node &n;
    u32 nh;
    float kr, ks, kp;
    bool measure;

    DEV Policy(Game game, const Node &node, Step step)
        : g(game), n(node), nh(game.c.nh[node.kind]), kr(0), ks(0), kp(0), measure(step.mode != 0) {
        if (g.c.compressed) {
            kr = ((const float *)(g.data + g.c.at.r_scale))[n.block] / 32767.f;
            ks = ((const float *)(g.data + g.c.at.s_scale))[n.block] / 65535.f;
            if (g.c.predictive) kp = ((const float *)(g.data + g.c.at.p_scale))[n.block] / 32767.f;
        }
    }
    DEV float signed_at(u64 off, float k, u32 j) const {
        return g.c.compressed ? (float)((const short *)(g.data + off))[(u64)n.offset + j] * k
                              : ((const float *)(g.data + off))[(u64)n.offset + j];
    }
    DEV float regret(u32 j) const { return signed_at(g.c.at.regrets, kr, j); }
    DEV float average(u32 j) const {
        return g.c.compressed ? (float)((const u16 *)(g.data + g.c.at.sums))[(u64)n.offset + j] * ks
                              : ((const float *)(g.data + g.c.at.sums))[(u64)n.offset + j];
    }
    DEV float weight(u32 j, float scale = 1.f) const {
        if (measure) return average(j) * scale;
        float r = fmaxf(regret(j), 0.f) * scale;
        return g.c.predictive ? fmaxf(0.f, r + signed_at(g.c.at.pred, kp, j) * scale) : r;
    }
    DEV float denominator(u32 i) const {
        if (n.lock != NONE) return 0.f;
        float sum = 0.f;
        for (u32 a = 0; a < n.count; ++a) sum += weight(a * nh + i);
        if (sum <= (measure ? 0.f : 1.e-12f)) return 0.f;
        if (isfinite(sum)) return sum;
        // A negative denominator requests common rescaling of both
        // operands when the sum of positive regrets would overflow.
        float scaled = 0.f;
        for (u32 a = 0; a < n.count; ++a) scaled += weight(a * nh + i, 0x1p-64f);
        return -scaled;
    }
    DEV float prob(u32 j, float norm) const {
        if (n.lock != NONE) return ((const float *)(g.data + g.c.at.locks))[(u64)n.lock + j];
        if (!norm) return 1.f / (float)n.count;
        if (norm > 0.f) {
            float x = weight(j);
            // In the unquantized stores a one-ulp shortfall on a pure
            // action can survive the next update. Keep it exactly one.
            // Compressed blocks use the shared reciprocal throughout.
            if (!g.c.compressed && x == norm) return 1.f;
            // A subnormal average need not have a representable inverse.
            return norm > 0x1p-126f && norm < 0x1p126f ? x * (1.f / norm) : x / norm;
        }
        return weight(j, 0x1p-64f) / -norm;
    }
};

extern "C" __global__ void __launch_bounds__(128, 4)
    mw4_down(char *data, PARAM c, Step step, u32 start) {
    Game g{data, c};
    const Node &n = g.node(start + blockIdx.x);
    u32 p = n.kind;
    Node *nodes = (Node *)(data + c.at.nodes);
    if (p == CHANCE) {
        const uint2 *deals = (const uint2 *)(data + c.at.deals) + n.first;
        FOR_HAND(j, n.count) {
            uint2 d = deals[j];
            if (d.y == 0) nodes[d.x].empty = n.empty;
        }
    }
    if (p >= CHANCE) return;
    u32 active = 0;
    Policy play(g, n, step);
    float *out = (float *)(data + c.at.reaches) + c.total + n.offset;
    FOR_HAND(i, play.nh) {
        float norm = play.denominator(i);
        float reach = step.mode == 0 && step.p == p ? g.own(n, p, i) : g.reach(n, p)[i];
        for (u32 a = 0; a < n.count; ++a) {
            u32 j = a * play.nh + i;
            out[j] = reach * (float)play.prob(j, norm);
            if (a < 32 && out[j] != 0.f && g.ranks(n, p)[i] != NONE) active |= 1u << a;
        }
    }
    // A vanished opponent reach makes every descendant CFV exactly zero.
    // Own reach never prunes a counterfactual update, including off-path
    // averages. Extra actions beyond the first word use the normal path.
    __shared__ u32 flags[4];
    for (int k = 16; k; k /= 2) active |= __shfl_xor_sync(NONE, active, k);
    if ((threadIdx.x & 31) == 0) flags[threadIdx.x / 32] = active;
    __syncthreads();
    FOR_HAND(a, n.count) {
        for (u32 j = 0; j < blockDim.x / 32; ++j) active |= flags[j];
        nodes[n.first + a].empty = n.empty | ((a < 32 && !(active & (1u << a))) ? (1u << p) : 0);
    }
}

DEV float3 maxima(float3 v) {
    __shared__ float3 partial[4];
    for (int d = 16; d; d /= 2) {
        v.x = fmaxf(v.x, __shfl_down_sync(NONE, v.x, d));
        v.y = fmaxf(v.y, __shfl_down_sync(NONE, v.y, d));
        v.z = fmaxf(v.z, __shfl_down_sync(NONE, v.z, d));
    }
    if ((threadIdx.x & 31) == 0) partial[threadIdx.x / 32] = v;
    __syncthreads();
    v = partial[0];
    for (u32 i = 1; i < blockDim.x / 32; ++i) {
        v.x = fmaxf(v.x, partial[i].x);
        v.y = fmaxf(v.y, partial[i].y);
        v.z = fmaxf(v.z, partial[i].z);
    }
    return v;
}

// Round to nearest, ties even, then saturate as Rust's 'as' cast does.
// In particular, a subnormal scale can produce an infinite multiplier.
DEV int quant(float x, float mul, int lo, int hi) {
    if (x == 0.f) return 0;
    return __float2int_rn(fminf((float)hi, fmaxf((float)lo, x * mul)));
}

DEV void deal_up(Game g, const Node &n, Step step, float *out) {
    const Params &c = g.c;
    const uint2 *deals = (const uint2 *)(g.data + c.at.deals) + n.first;
    const u16 *perms = (const u16 *)(g.data + c.at.perms);
    FOR_HAND(i, c.nh[step.p]) {
        u32 h = g.mirror(n, step.p, i);
        float avg = 0.f, br = 0.f, ea = 0.f, eb = 0.f;
        for (u32 j = 0; j < n.count; ++j) {
            uint2 d = deals[j];
            u32 k = d.y == 0 ? h : perms[(u64)d.y * c.total + c.base[step.p] + h];
            float *v = g.row(d.x) + k;
            float a = v[0] - ea, t = avg + a;
            ea = (t - avg) - a;
            avg = t;
            if (step.mode) {
                float b = v[c.stride] - eb, u = br + b;
                eb = (u - br) - b;
                br = u;
            }
        }
        out[i] = avg / n.denom;
        if (step.mode) out[c.stride + i] = br / n.denom;
    }
}

extern "C" __global__ void __launch_bounds__(128, 4)
    mw4_up(char *data, PARAM c, Step step, u32 start) {
    Game g{data, c};
    u32 id = start + blockIdx.x, p = step.p;
    const Node &n = g.node(id);
    if (n.kind > CHANCE || (c.cash && !(n.live & (1u << p)))) return;
    float *out = g.row(id);
    if (n.kind == CHANCE) {
        deal_up(g, n, step, out);
        return;
    }
    bool own = n.kind == p, free = n.lock == NONE, update = own && free && !step.mode;
    Policy play(g, n, step);
    float3 peak = make_float3(0.f, 0.f, 0.f);
    FOR_HAND(i, c.nh[p]) {
        float norm = own ? play.denominator(i) : 0.f;
        float mass = own && c.cash ? out[i] : 0.f;
        float ev = 0.f, br = 0.f, magnitude = 0.f;
        for (u32 a = 0; a < n.count; ++a) {
            u32 child = n.first + a;
            const Node &next = g.node(child);
            bool folded = c.cash && !(next.live & (1u << p));
            float *v = g.row(child) + i;
            float cost = own ? next.cost * mass : 0.f;
            float value = (folded ? 0.f : *v) - cost;
            float sigma = own ? (float)play.prob(a * play.nh + i, norm) : 1.f;
            ev += sigma * value;
            if (step.mode) {
                float best = (folded ? 0.f : v[c.stride]) - cost;
                if (own && free)
                    br = a == 0 ? best : fmaxf(br, best);
                else
                    br += sigma * best;
            }
            // Only our own decision needs each child's value again. There
            // is one parent per child and i owns this slot in both rows.
            if (update) {
                magnitude = fmaxf(magnitude, fmaxf(fabsf(value), fabsf(cost)));
                *v = value;
            }
        }
        out[i] = ev;
        if (step.mode) out[c.stride + i] = br;
        if (!update) continue;
        float reach = g.ranks(n, p)[i] == NONE ? 0.f : g.own(n, p, i);
        float inv_mass = ((const float *)(data + c.at.inv_mass))[c.base[p] + i];
        const float limit = __int_as_float(0x7f7ffffe);
        float spread = 0.f;
        for (u32 a = 0; a < n.count; ++a) {
            spread = fmaxf(spread, fabsf(g.row(n.first + a)[i] - ev));
        }
        // An uncalled bet can leave a rounding residual after subtracting
        // its cost. With no positive regret even that can turn a uniform
        // policy into a pure action. Keep it uniform only if ALL actions
        // agree to roundoff on this hand's own CFVs. Allow two
        // float epsilons for the value and cost, plus one per
        // doubling of the number of warps needed by the range.
        int extra = c.stride <= 32 ? 0 : 32 - __clz((c.stride - 1) / 32);
        float resolution = (2 + extra) * 0x1p-23f;
        if (!norm && spread <= resolution * magnitude) inv_mass = 0.f;
        float top = 0.f;
        for (u32 a = 0; a < n.count; ++a) {
            float r = play.regret(a * play.nh + i);
            float d = (g.row(n.first + a)[i] - ev) * inv_mass;
            float old = r * (r > 0.f ? step.pos : step.neg) / c.chip_unit;
            top = fmaxf(top, fmaxf(fabsf(d), fabsf(old + d)));
        }
        float k = top > limit / c.chip_unit ? limit / top : c.chip_unit;
        for (u32 a = 0; a < n.count; ++a) {
            u32 j = a * play.nh + i;
            float *temp = g.row(n.first + a) + i;
            float r = play.regret(j);
            float d = (*temp - ev) * inv_mass;
            float old = r * (r > 0.f ? step.pos : step.neg) / c.chip_unit;
            float delta = fminf(limit, fmaxf(-limit, (float)(d * k)));
            r = fminf(limit, fmaxf(-limit, (float)((old + d) * k)));
            float s = __fadd_rn(__fmul_rn(play.average(j), step.strat),
                                __fmul_rn(reach, play.prob(j, norm)));
            if (c.compressed) {
                // Each child has a single parent. Its two CFV rows and
                // action reach are dead until the next down sweep.
                temp[0] = r;
                temp[c.stride] = s;
                if (c.predictive)
                    ((float *)(data + c.at.reaches))[(u64)c.total + n.offset + j] = delta;
                peak.x = fmaxf(peak.x, fabsf(r));
                peak.y = fmaxf(peak.y, s);
                peak.z = fmaxf(peak.z, fabsf(delta));
            } else {
                ((float *)(data + c.at.regrets))[(u64)n.offset + j] = r;
                ((float *)(data + c.at.sums))[(u64)n.offset + j] = s;
                if (c.predictive) ((float *)(data + c.at.pred))[(u64)n.offset + j] = delta;
            }
        }
    }
    if (!update || !c.compressed) return;
    peak = maxima(peak);
    if (threadIdx.x == 0) {
        ((float *)(data + c.at.r_scale))[n.block] = peak.x;
        ((float *)(data + c.at.s_scale))[n.block] = peak.y;
        if (c.predictive) ((float *)(data + c.at.p_scale))[n.block] = peak.z;
    }
    float rm = peak.x > 0.f ? 32767.f / peak.x : 0.f;
    float sm = peak.y > 0.f ? 65535.f / peak.y : 0.f;
    float pm = peak.z > 0.f ? 32767.f / peak.z : 0.f;
    FOR_HAND(i, play.nh) {
        for (u32 a = 0; a < n.count; ++a) {
            float *temp = g.row(n.first + a) + i;
            u64 j = (u64)n.offset + a * play.nh + i;
            ((short *)(data + c.at.regrets))[j] = (short)quant(temp[0], rm, -32768, 32767);
            ((u16 *)(data + c.at.sums))[j] = (u16)quant(temp[c.stride], sm, 0, 65535);
            if (c.predictive)
                ((short *)(data + c.at.pred))[j] = (short)quant(
                    ((const float *)(data + c.at.reaches))[c.total + j], pm, -32768, 32767);
        }
    }
}

// Use fixed-order warp and block reductions. No value depends on the
// order of atomic updates or the order in which blocks finish.
DEV float sum_block(float v) {
    __shared__ float scratch[8];
    for (int d = 16; d; d /= 2) v += __shfl_xor_sync(NONE, v, d);
    if (blockDim.x == 32) return v;
    __syncthreads();
    if ((threadIdx.x & 31) == 0) scratch[threadIdx.x / 32] = v;
    __syncthreads();
    v = scratch[0];
    for (u32 j = 1; j < blockDim.x / 32; ++j) v += scratch[j];
    return v;
}

struct Side {
    Game g;
    u32 p;
    float *w;
    float *sum;
    DEV float get(u32 a, u32 b) const {
        u32 i = g.index(p, a, b);
        return i == 65535 ? 0.f : w[i];
    }
    DEV u64 neighbors(u32 a) const { return g.neighbors(p, a); }
    DEV float incident(u32 a, u64 exclude) const {
        float v = 0.f;
        u64 adj = neighbors(a) & ~exclude;
        while (adj) v += get(a, take_card(adj));
        return v;
    }
    DEV float free_total(u64 dead) const {
        float v = 0.f;
        for (u32 i = 0; i < g.c.nh[p]; ++i)
            if (!(mask(g.cards(p)[i]) & dead)) v += w[i];
        return v;
    }
};

#define CANCELLATION (1.f / 1024.f)
// Bounds on the surviving fraction of the product. They switch
// summation methods, never exclude hands. Cut ranks can lose most of
// the product to one shared card. A price sweep also subtracts highly
// correlated terms from its rank bands, so give it a larger margin.
#define MASS_GUARD (1.f / 32.f)
#define FOLD_GUARD (1.f / 16.f)
#define RANK_GUARD (1.f / 4.f)
#define SPLIT_GUARD (1.f / 3.f)
#define PRICE_GUARD (1.f / 10.f)
#define SWEEP_GUARD (1.f / 4.f)
// A small residual is not zero. Rebuild on the allowed cards, grouping
// x hands by their high card. At most two second cards per group can block
// almost the whole surviving y range. Thus O(52 H) even for extreme priors.
__device__ __noinline__ float remaining(Side x, Side y, u64 dead) {
    float mass = 0.f;
    for (u32 a = 1; a < 52; ++a) {
        u64 bit = 1ull << a;
        if ((dead & bit) || !x.sum[a]) continue;
        u64 adj = x.neighbors(a) & (bit - 1) & ~dead;
        float total = -1.f;
        while (adj) {
            u32 b = take_card(adj);
            float w = x.get(a, b);
            if (!w) continue;
            // The original graph can be dense when just one active
            // hand survived a rank cut. Price Y only for active groups.
            if (total < 0.f) total = y.free_total(dead | bit);
            if (!total) break;
            float m = total - y.incident(b, dead | bit);
            if (m <= CANCELLATION * total) m = y.free_total(dead | bit | (1ull << b));
            mass += w * m;
        }
    }
    return mass;
}

DEV float weight(Game g, const Node &n, u32 p, u32 i, u64 dead, u32 rank, u32 live, float t) {
    u32 r = g.ranks(n, p)[i] & BLOCKED;
    if (r == BLOCKED || (mask(g.cards(p)[i]) & dead)) return 0.f;
    float w = g.reach(n, p)[i];
    if (!(live & (1u << p)) || r < rank) return w;
    return r == rank ? w * t : 0.f;
}

struct TripleMass {
    float mass;
    u64 bit;
};

// A single warp may cover all 52 cards. Use the same tie-break
// regardless of the launch shape. No rounding of the hands themselves.
DEV u64 contested(Side x, Side y, Side z, float3 sum, float share) {
    if (!sum.x || !sum.y || !sum.z) return 0;
    __shared__ u32 pivot;
    if (!threadIdx.x) pivot = 52;
    u32 candidate = 52;
    FOR_HAND(a, 52) {
        u32 n =
            (x.sum[a] >= share * sum.x) + (y.sum[a] >= share * sum.y) + (z.sum[a] >= share * sum.z);
        if (n >= 2) {
            candidate = a;
            break;
        }
    }
    if (!__syncthreads_or(candidate < 52)) return 0;
    if (candidate < 52) atomicMin(&pivot, candidate);
    __syncthreads();
    return 1ull << pivot;
}

// Partition legal triples on one contested card. It belongs to X,
// belongs to Y, or is free for Z (which can also leave it unused).
struct Partition {
    u64 bit;
    u32 take;
    DEV float
    term(Game g, const Node &n, u32 p, u32 i, u64 dead, u32 rank, u32 live, float t, u32 slot)
        const {
        if (bit) {
            if (slot != take)
                dead |= bit;
            else if (take != 2 && !(mask(g.cards(p)[i]) & bit))
                return 0.f;
        }
        return weight(g, n, p, i, dead, rank, live, t);
    }
};

DEV float cross_dot(Side x, Side y, u32 a, u32 b) {
    u64 adj = x.neighbors(a) & y.neighbors(b);
    float v = 0.f;
    while (adj) {
        u32 d = take_card(adj);
        v = __fmaf_rn(x.get(a, d), y.get(b, d), v);
    }
    return v;
}

// Parallel counterpart of pairs.rs. Remove the hero before building the
// two pair tables. The z hand then contributes two more blockers a,b.
// rest, u and g are the constant, linear and cross terms of the expanded
// card-incidence dot product. Only common neighbors can contribute to g.
__device__ __noinline__ float card_triples(Game g,
                                           const Node &n,
                                           u32 x,
                                           u32 y,
                                           u32 z,
                                           u64 dead,
                                           u32 rank,
                                           u32 live,
                                           float t,
                                           float *scratch,
                                           Partition part = {0, 0}) {
    const Params &c = g.c;
    float *u = scratch + 2 * c.stride;
    Side l{g, x, scratch, u + 52}, r{g, y, scratch + c.stride, u + 104};
    __syncthreads();
    float tx = 0.f, ty = 0.f;
    FOR_HAND(i, c.nh[x]) {
        float w = part.term(g, n, x, i, dead, rank, live, t, 0);
        l.w[i] = w;
        tx += w;
    }
    FOR_HAND(i, c.nh[y]) {
        float w = part.term(g, n, y, i, dead, rank, live, t, 1);
        r.w[i] = w;
        ty += w;
    }
    tx = sum_block(tx);
    ty = sum_block(ty);
    if (!tx || !ty) return 0.f;
    __syncthreads();
    FOR_HAND(a, 52) {
        l.sum[a] = l.incident(a, 0);
        r.sum[a] = r.incident(a, 0);
    }
    __syncthreads();
    float rest = 0.f;
    FOR_HAND(a, 52) {
        u64 adj = l.neighbors(a) | r.neighbors(a);
        float v = 0.f, same = 0.f;
        while (adj) {
            u32 b = take_card(adj);
            float wx = l.get(a, b), wy = r.get(a, b);
            v += wx * r.sum[b] + wy * l.sum[b];
            same += wx * wy;
        }
        u[a] = v - 2.f * same;
        rest += 0.5f * same - l.sum[a] * r.sum[a];
    }
    rest = sum_block(rest);
    __syncthreads();
    float cutoff = CANCELLATION * (tx * ty - rest);
    float result = 0.f;
    FOR_HAND(i, c.nh[z]) {
        float w = part.term(g, n, z, i, dead, rank, live, t, 2);
        if (w == 0.f) continue;
        u32 h = g.cards(z)[i], a = card1(h), b = card2(h);
        float wx = l.get(a, b), wy = r.get(a, b);
        float rx = tx - (l.sum[a] + l.sum[b]) + wx;
        float ry = ty - (r.sum[a] + r.sum[b]) + wy;
        float cross = cross_dot(l, r, a, b) + cross_dot(l, r, b, a) - wx * wy;
        float restore = (l.sum[a] - wx) * (r.sum[a] - wy) + (l.sum[b] - wx) * (r.sum[b] - wy);
        float m = rx * ry + rest + (u[a] + u[b] - cross) + restore;
        if (m <= cutoff) m = remaining(l, r, mask(h));
        result += m * w;
    }
    return sum_block(result);
}

// Card form of the same three-event inclusion-exclusion. Three pairwise
// conflicts either share a card, or make a triangle on three different
// cards. An identical combo in all three seats shares two cards.
DEV float card_terms(Side a, Side b, Side d, float td, u32 i, bool first, float acc) {
    if (i >= a.g.c.nh[a.p] || a.w[i] == 0.f) return acc;
    u32 hand = a.g.cards(a.p)[i], u = card1(hand), v = card2(hand);
    float same_b = b.get(u, v), same_d = d.get(u, v);
    float by = b.sum[u] + b.sum[v] - same_b;
    float bz = d.sum[u] + d.sum[v] - same_d;
    float value = by * (bz - td);
    if (first) value = __fmaf_rn(same_b, same_d, value);
    return __fmaf_rn(a.w[i], value, acc);
}

// Reduce three independent totals in a fixed order. Publish the weights
// in shared memory before another lane reads them for its card sums.
DEV float3 totals(float x, float y, float z) {
    __shared__ float3 sum[8];
    for (int d = 16; d; d /= 2) {
        x += __shfl_xor_sync(NONE, x, d);
        y += __shfl_xor_sync(NONE, y, d);
        z += __shfl_xor_sync(NONE, z, d);
    }
    if (blockDim.x == 32) {
        __syncwarp();
        return make_float3(x, y, z);
    }
    if ((threadIdx.x & 31) == 0) sum[threadIdx.x / 32] = make_float3(x, y, z);
    __syncthreads();
    float3 v = sum[0];
    for (u32 j = 1; j < blockDim.x / 32; ++j) {
        v.x += sum[j].x;
        v.y += sum[j].y;
        v.z += sum[j].z;
    }
    return v;
}

// At t=1/2 a split with one opponent is already exact. For each
// pair of ties add one third of its half-weighted mass. This turns
// 1/4 into 1/3 and 1/8 into 1/4. Use the full cubic at broad chops.
struct Ties {
    static constexpr u32 cap = 16;
    // At most 52 choose 2 possible private hands in each range.
    static constexpr u32 words = (1326 + 31) / 32;
    u32 bits[3][words], index[3][cap], count[3];

    // A real rank selects ties. BLOCKED requests all positive weights
    // left in three lists which already exclude the illegal hands.
    DEV bool gather(Game g,
                    const Node &n,
                    u32 seats,
                    u32 h,
                    u32 live,
                    const float *a,
                    const float *b,
                    const float *d) {
        u32 t = threadIdx.x;
#pragma unroll
        for (u32 j = 0; j < 3; ++j) {
            u32 p = (seats >> (2 * j)) & 3;
            const float *w = j == 0 ? a : j == 1 ? b : d;
            for (u32 base = 0; base < g.c.stride; base += blockDim.x) {
                u32 i = base + t;
                u32 hit =
                    __ballot_sync(NONE, (live & (1u << p)) && i < g.c.nh[p] && w[i] &&
                                            (h == BLOCKED || (g.ranks(n, p)[i] & BLOCKED) == h));
                if (!(t & 31) && i < g.c.stride) bits[j][i >> 5] = hit;
            }
        }
        __syncthreads();
        if (t < 3) {
            u32 pos = 0;
            for (u32 j = 0; j * 32 < g.c.stride && pos <= cap; ++j) {
                u32 hits = bits[t][j];
                while (hits && pos <= cap) {
                    if (pos < cap) index[t][pos] = j * 32 + __ffs(hits) - 1;
                    ++pos;
                    hits &= hits - 1;
                }
            }
            count[t] = pos;
        }
        __syncthreads();
        return count[0] <= cap && count[1] <= cap && count[2] <= cap;
    }

    // In a shared table the hero has not yet been removed. Exclude its
    // two cards from both ties and from the third player's free mass.
    template <bool Shared = false>
    DEV float adjust(Side a, Side b, Side d, float3 sum, u32 hero = 0) const {
        u32 xy = count[0] * count[1], yz = count[1] * count[2], zx = count[2] * count[0];
        float total = 0.f;
        u32 first = Shared ? threadIdx.x & 31 : threadIdx.x;
        u32 stride = Shared ? 32 : blockDim.x;
        for (u32 j = first; j < xy + yz + zx; j += stride) {
            u32 p = j < xy ? 0 : j < xy + yz ? 1 : 2;
            u32 q = (p + 1) % 3, k = p == 0 ? j : p == 1 ? j - xy : j - xy - yz;
            u32 l = index[p][k / count[q]], r = index[q][k % count[q]];
            Side x = p == 0   ? a
                     : p == 1 ? b
                              : d,
                 y = p == 0   ? b
                     : p == 1 ? d
                              : a,
                 z = p == 0   ? d
                     : p == 1 ? a
                              : b;
            u32 i = x.g.cards(x.p)[l], h = y.g.cards(y.p)[r];
            if ((mask(i) & mask(h)) || (Shared && (mask(hero) & (mask(i) | mask(h))))) continue;
            u32 u = card1(i), v = card2(i), s = card1(h), t = card2(h);
            float raw = p == 0 ? sum.z : p == 1 ? sum.x : sum.y;
            float m = raw - (z.sum[u] + z.sum[v] + z.sum[s] + z.sum[t]) + z.get(u, v) +
                      z.get(s, t) + z.get(u, s) + z.get(u, t) + z.get(v, s) + z.get(v, t);
            if (Shared) {
                u32 ha = card1(hero), hb = card2(hero);
                m -= z.sum[ha] + z.sum[hb] - z.get(ha, hb);
                m += z.get(ha, u) + z.get(ha, v) + z.get(ha, s) + z.get(ha, t);
                m += z.get(hb, u) + z.get(hb, v) + z.get(hb, s) + z.get(hb, t);
                if (raw > 0.f && m <= CANCELLATION * raw)
                    m = z.free_total(mask(i) | mask(h) | mask(hero));
                total = __fmaf_rn(x.w[l] * y.w[r], fmaxf(0.f, m), total);
            } else {
                if (raw > 0.f && m <= CANCELLATION * raw)
                    m = z.free_total(mask(i) | mask(h));
                total += x.w[l] * y.w[r] * fmaxf(0.f, m);
            }
        }
        if (Shared)
            for (u32 step = 16; step; step /= 2) total += __shfl_down_sync(NONE, total, step);
        return total / 3.f;
    }
};

// When two cuts leave only a few hands, count the legal triples
// directly. Positive terms need no conditioning test or further split.
// A full seat is never truncated to the short-list capacity.
__device__ __noinline__ float sparse_price(Game g,
                                           const Node &n,
                                           Side a,
                                           Side b,
                                           Side d,
                                           Ties &list,
                                           u32 rank,
                                           u32 live,
                                           bool correction) {
    __syncthreads();
    list.gather(g, n, a.p | (b.p << 2) | (d.p << 4), BLOCKED, 15, a.w, b.w, d.w);
    u32 q = list.count[1] > list.count[0] ? 1 : 0;
    if (list.count[2] > list.count[q]) q = 2;
    u32 x = (q + 1) % 3, y = (q + 2) % 3, m = list.count[x], k = list.count[y];
    if (m > Ties::cap || k > Ties::cap || m * k > 32) return -1.f;
    Side l = x == 0 ? a : x == 1 ? b : d;
    Side r = y == 0 ? a : y == 1 ? b : d;
    Side z = q == 0 ? a : q == 1 ? b : d;
    bool full = list.count[q] > Ties::cap;
    u32 limit = full ? g.c.nh[z.p] : list.count[q];
    float sum = 0.f;
    FOR_HAND(t, m * k * limit) {
        u32 row = t / limit, col = t % limit;
        u32 i = list.index[x][row / k], j = list.index[y][row % k],
            u = full ? col : list.index[q][col];
        if (!z.w[u]) continue;
        u64 first = mask(g.cards(l.p)[i]), second = mask(g.cards(r.p)[j]);
        if ((first & second) || ((first | second) & mask(g.cards(z.p)[u]))) continue;
        float product = l.w[i] * r.w[j] * z.w[u];
        if (correction) {
            // With two ties 1/4 becomes 1/3, and with three 1/8 becomes 1/4.
            u32 ties = ((live & (1u << l.p)) && (g.ranks(n, l.p)[i] & BLOCKED) == rank) +
                       ((live & (1u << r.p)) && (g.ranks(n, r.p)[j] & BLOCKED) == rank) +
                       ((live & (1u << z.p)) && (g.ranks(n, z.p)[u] & BLOCKED) == rank);
            product *= ties == 3 ? 2.f : (ties == 2 ? 4.f / 3.f : 1.f);
        }
        sum += product;
    }
    return sum_block(sum);
}

__device__ __noinline__ TripleMass triple_part(Game g,
                                               const Node &n,
                                               u32 x,
                                               u32 y,
                                               u32 z,
                                               u64 dead,
                                               u32 rank,
                                               u32 live,
                                               float t,
                                               float *scratch,
                                               bool correction,
                                               Partition part) {
    const Params &c = g.c;
    float *third = scratch + 2 * c.stride;
    float *u = third + c.stride;
    Side a{g, x, scratch, u}, b{g, y, scratch + c.stride, u + 52}, d{g, z, third, u + 104};
    __syncthreads();
    float wx = 0.f, wy = 0.f, wz = 0.f;
    FOR_HAND(i, c.nh[x]) wx += (a.w[i] = part.term(g, n, x, i, dead, rank, live, t, 0));
    FOR_HAND(i, c.nh[y]) wy += (b.w[i] = part.term(g, n, y, i, dead, rank, live, t, 1));
    FOR_HAND(i, c.nh[z]) wz += (d.w[i] = part.term(g, n, z, i, dead, rank, live, t, 2));
    float3 sum = totals(wx, wy, wz);
    if (!sum.x || !sum.y || !sum.z) return {};
    FOR_HAND(j, 156) {
        u32 slot = j / 52, card = j % 52;
        Side row{g, (slot + x) % 4, slot == 0 ? a.w : slot == 1 ? b.w : d.w, nullptr};
        const u16 *list = (const u16 *)(g.data + c.at.incident) + row.p * 52 + card;
        u32 count = *list;
        float v = 0.f;
        for (u32 k = 1; k <= count; ++k) v += row.w[list[k * 208]];
        u[j] = v;
    }
    __syncthreads();
    float m = 0.f;
    FOR_HAND(i, c.stride) {
        m = card_terms(a, b, d, sum.z, i, true, m);
        m = card_terms(b, d, a, sum.x, i, false, m);
        m = card_terms(d, a, b, sum.y, i, false, m);
    }
    FOR_HAND(i, 52) m = __fmaf_rn(-a.sum[i] * b.sum[i], d.sum[i], m);
    const u64 *triangle = (const u64 *)(g.data + c.at.triangles);
    u32 p = (z + 1) % 4;
    // Four independent accumulators let the warp overlap the table
    // reads. Fused operations in the pair queries round once.
    float terms[4] = {};
    u32 cur = triangle[p] + threadIdx.x, limit = triangle[p + 1];
    for (; cur < limit; cur += 4 * blockDim.x) {
#pragma unroll
        for (u32 j = 0; j < 4; ++j) {
            if (cur + j * blockDim.x < limit) {
                u64 h = triangle[cur + j * blockDim.x];
                terms[j] =
                    __fmaf_rn(a.w[h & 65535] * b.w[(h >> 16) & 65535], d.w[h >> 32], terms[j]);
            }
        }
    }
    m -= (terms[0] + terms[1]) + (terms[2] + terms[3]);
    float all = sum.x * sum.y * sum.z;
    __shared__ Ties ties;
    bool possible =
        !correction || ties.gather(g, n, x | (y << 2) | (z << 4), rank, live, a.w, b.w, d.w);
    if (correction && possible) m += ties.adjust(a, b, d, sum);
    float v = all + sum_block(m);
    if (!all) return {};
    if (v <= SPLIT_GUARD * all && !part.bit) {
        // Split before a dense positive resummation when removing
        // hero leaves two nearly conflicting ranges.
        u64 bit = contested(a, b, d, sum, .5f);
        if (bit) return {0.f, bit};
    }
    if (!possible || v <= MASS_GUARD * all) {
        float direct = sparse_price(g, n, a, b, d, ties, rank, live, correction);
        if (direct >= 0.f) return {direct, 0};
        // If the midpoint lost precision too, rebuild it before
        // combining it with the endpoints in Simpson's rule.
        if (v <= MASS_GUARD * all)
            v = card_triples(g, n, x, y, z, dead, rank, live, t, scratch, part);
        if (correction && v != 0.f) {
            float lo = card_triples(g, n, x, y, z, dead, rank, live, 0.f, scratch, part);
            float hi = card_triples(g, n, x, y, z, dead, rank, live, 1.f, scratch, part);
            return {(lo + 4.f * v + hi) / 6.f, 0};
        }
    }
    return {v, 0};
}

__device__ __noinline__ float triples(Game g,
                                      const Node &n,
                                      u32 x,
                                      u32 y,
                                      u32 z,
                                      u64 dead,
                                      u32 rank,
                                      u32 live,
                                      float t,
                                      float *scratch,
                                      bool correction = false) {
    TripleMass result =
        triple_part(g, n, x, y, z, dead, rank, live, t, scratch, correction, {0, 0});
    if (!result.bit) return result.mass;
    float total = 0.f;
    for (u32 k = 0; k < 3; ++k)
        total +=
            triple_part(g, n, x, y, z, dead, rank, live, t, scratch, correction, {result.bit, k})
                .mass;
    return total;
}

DEV void publish(Game g, u32 id, Step step, float value) {
    if (!threadIdx.x) {
        float *out = g.row(id) + step.hand;
        out[0] = value;
        if (step.mode) out[g.c.stride] = value;
    }
}

DEV u64 disjoint(Game g, u32 a, u32 i, u32 b) {
    return ~((const u64 *)(g.data + g.c.at.conflicts))[g.c.total * b + g.c.base[a] + i];
}

// In a short-range warp, each subset lookup is the sum of legal hands in
// groups of five. All slots hold nonnegative masses, including tiny tails.
struct Table32 {
    float mass[7 * 32];
    DEV void build(float w, u32 count) {
        u32 i = threadIdx.x;
        for (u32 j = 0; j < count; j += 5) {
            float v = 0.f;
#pragma unroll
            for (u32 k = 0; k < 5; ++k) {
                float u = __shfl_sync(NONE, w, (j + k) & 31);
                if ((i >> k) & 1) v += u;
            }
            mass[32 * (j / 5) + i] = v;
        }
    }
    DEV float get(u32 set) const {
        float a = mass[set & 31];
        if (set >> 5) a += mass[32 + ((set >> 5) & 31)];
        if (set >> 10) a += mass[64 + ((set >> 10) & 31)];
        if (set >> 15) a += mass[96 + ((set >> 15) & 31)];
        if (set >> 20) a += mass[128 + ((set >> 20) & 31)];
        if (set >> 25) a += mass[160 + ((set >> 25) & 31)];
        if (set >> 30) a += mass[192 + (set >> 30)];
        return a;
    }
    DEV float partial(u32 set, u32 half) const {
        float v = get(set);
        return (set & half) ? v - 0.5f * get(set & half) : v;
    }
};

struct ShortData {
    Table32 sx, sy, sz;
    float y[32];
    u32 yz[32];
};
struct Eligible {
    u32 keep, half;
    DEV float apply(float w) const {
        u32 bit = 1u << threadIdx.x;
        return !(keep & bit) ? 0.f : ((half & bit) ? w * .5f : w);
    }
};
DEV Eligible eligibility(u32 active, u32 r, u32 h, bool compare, float t) {
    if (!compare) return {active, 0};
    u32 lower = active & __ballot_sync(NONE, r < h), tie = active & __ballot_sync(NONE, r == h);
    return {t == 0.f ? lower : lower | tie, t == .5f ? tie : 0};
}

struct WarpTriples {
    ShortData *data;
    u32 x, y, z;
    u32 rx, ry, rz, mx, my, mz, xy, xz, zx, zy;
    float wx, wy, wz;
    DEV void init(Game g, const Node &n, u32 p, ShortData *s) {
        data = s;
        x = (p + 1) % 4;
        y = (p + 2) % 4;
        z = (p + 3) % 4;
        u32 i = threadIdx.x;
        rx = i < g.c.nh[x] ? g.ranks(n, x)[i] & BLOCKED : BLOCKED;
        ry = i < g.c.nh[y] ? g.ranks(n, y)[i] & BLOCKED : BLOCKED;
        rz = i < g.c.nh[z] ? g.ranks(n, z)[i] & BLOCKED : BLOCKED;
        wx = rx == BLOCKED ? 0.f : g.reach(n, x)[i];
        wy = ry == BLOCKED ? 0.f : g.reach(n, y)[i];
        wz = rz == BLOCKED ? 0.f : g.reach(n, z)[i];
        mx = __ballot_sync(NONE, wx != 0.f);
        my = __ballot_sync(NONE, wy != 0.f);
        mz = __ballot_sync(NONE, wz != 0.f);
        xy = i < g.c.nh[x] ? ~disjoint(g, x, i, y) : 0;
        xz = i < g.c.nh[x] ? disjoint(g, x, i, z) : 0;
        zx = i < g.c.nh[z] ? disjoint(g, z, i, x) : 0;
        zy = i < g.c.nh[z] ? disjoint(g, z, i, y) : 0;
        s->y[i] = wy;
        s->yz[i] = i < g.c.nh[y] ? disjoint(g, y, i, z) : 0;
        s->sx.build(wx, g.c.nh[x]);
        s->sy.build(wy, g.c.nh[y]);
        s->sz.build(wz, g.c.nh[z]);
        __syncwarp();
    }
    // Partition by Z. Include independently legal X,Y hands, then remove
    // each incompatible X,Y edge once, with its compatible Z mass.
    DEV float query(
        Game g, const Node &n, u32 hero, u64 dead, u32 h, u32 live, float t, float *scratch) const {
        u32 p = (z + 1) % 4;
        Eligible a = eligibility(mx & disjoint(g, p, hero, x), rx, h, live & (1u << x), t);
        Eligible b = eligibility(my & disjoint(g, p, hero, y), ry, h, live & (1u << y), t);
        Eligible d = eligibility(mz & disjoint(g, p, hero, z), rz, h, live & (1u << z), t);
        if (!a.keep || !b.keep || !d.keep) return 0.f;
        float upper = 0.f, blocked = 0.f;
        if ((d.keep >> threadIdx.x) & 1)
            upper = d.apply(wz) * data->sx.partial(a.keep & zx, a.half) *
                    data->sy.partial(b.keep & zy, b.half);
        if ((a.keep >> threadIdx.x) & 1) {
            u32 hits = xy & b.keep;
            while (hits) {
                u32 j = __ffs(hits) - 1;
                hits &= hits - 1;
                u32 mask = d.keep & xz & data->yz[j];
                if (mask)
                    blocked += data->y[j] * (((b.half >> j) & 1) ? .5f : 1.f) *
                               data->sz.partial(mask, d.half);
            }
            blocked *= a.apply(wx);
        }
        upper = sum_block(upper);
        float result = upper - sum_block(blocked);
        if ((upper || result < 0.f) && result <= CANCELLATION * upper)
            return card_triples(g, n, x, y, z, dead, h, live, t, scratch);
        return result;
    }
};

template <bool Small>
DEV void
chip_hand(Game g, const Node &n, u32 id, Step step, float *scratch, const WarpTriples &fast) {
    u32 p = step.p, i = g.mirror(n, p, step.hand), packed = g.ranks(n, p)[i];
    if (packed == NONE) {
        publish(g, id, step, 0.f);
        return;
    }
    u32 x = (p + 1) % 4, y = (p + 2) % 4, z = (p + 3) % 4;
    u64 dead = mask(g.cards(p)[i]);
    u32 rank = packed & BLOCKED;
    bool net = step.mode == 2 || (step.mode && !id);
    const float *table = (const float *)(g.data + g.c.at.prices) + n.price;
    float base = n.kind < CHANCE ? 1.f : table[p + ((net || !g.c.cash) ? 0 : 4)];
    float value = 0.f;
    if (g.c.cash && n.kind >= FOLD) {
        for (int j = 0; j < 4; ++j) {
            u32 eligible = (u32)table[12 + j];
            if (!(eligible & (1u << p))) continue;
            float amount = table[8 + j];
            if (__popc(eligible) == 1 || ((packed >> 28) & eligible) == eligible) {
                base += amount / (float)__popc(eligible);
                continue;
            }
            // Simpson's rule integrates t^k exactly for 0..3 tying
            // opponents. With at most one possible tie use the midpoint.
            u32 live = eligible & ~(1u << p);
            bool cubic = __popc(live & (packed >> 24)) >= 2;
            // A folded contributor changes the layer size, but can leave
            // the same players eligible. Reuse that showdown without
            // changing rake, layer amounts or the order of addition.
            float lo = 0.f, mid, hi = 0.f;
            if (!Small) {
                mid = triples(g, n, x, y, z, dead, rank, live, 0.5f, scratch, cubic);
            } else {
                if (cubic) lo = fast.query(g, n, i, dead, rank, live, 0.f, scratch);
                mid = fast.query(g, n, i, dead, rank, live, 0.5f, scratch);
                if (cubic) hi = fast.query(g, n, i, dead, rank, live, 1.f, scratch);
            }
            for (;;) {
                if (Small && cubic) value += amount / 6.f * lo;
                value += amount * (Small && cubic ? 4.f / 6.f : 1.f) * mid;
                if (Small && cubic) value += amount / 6.f * hi;
                if (j == 3 || (u32)table[12 + j + 1] != eligible) break;
                ++j;
                amount = table[8 + j];
            }
        }
    }
    if (base != 0.f)
        value += base * (Small ? fast.query(g, n, i, dead, rank, 0, 1.f, scratch)
                               : triples(g, n, x, y, z, dead, rank, 0, 1.f, scratch));
    publish(g, id, step, value);
}

// One CTA owns a single job and one row, or eight rows when all
// opponents fit in a warp. A traverser's own zero reach never prunes.
extern "C" __global__ void __launch_bounds__(128, 2)
    mw4_chips(char *data, PARAM c, Step step, u32 start) {
    extern __shared__ float scratch[];
    Game g{data, c};
    u32 id = ((const u32 *)(data + c.at.work))[start + blockIdx.y];
    const Node &n = g.node(id);
    step.hand += blockIdx.x;
    if (n.empty & ~(1u << step.p)) {
        publish(g, id, step, 0.f);
        return;
    }
    WarpTriples unused;
    chip_hand<false>(g, n, id, step, scratch, unused);
}

extern "C" __global__ void __launch_bounds__(32, 8)
    mw4_short_chips(char *data, PARAM c, Step step, u32 start) {
    extern __shared__ float scratch[];
    __shared__ ShortData s;
    Game g{data, c};
    u32 id = ((const u32 *)(data + c.at.work))[start + blockIdx.y];
    const Node &n = g.node(id);
    step.hand += blockIdx.x * 8;
    bool empty = (n.empty & ~(1u << step.p)) != 0;
    WarpTriples fp;
    if (!empty) fp.init(g, n, step.p, &s);
    for (u32 j = 0; j < 8 && step.hand < c.nh[step.p]; ++j, ++step.hand) {
        if (empty)
            publish(g, id, step, 0.f);
        else
            chip_hand<true>(g, n, id, step, scratch, fp);
    }
}

// A decision, a fold or a heads-up cash showdown with two folded
// blockers. Share the pair tables across all hero hands at this node.
// Cross i couples opponents i+1, i+2 just as in pairs.rs. Only the sum
// of g[ab] and g[ba] matters, so store one triangle per pair.
struct SharedPairs {
    float g[3][1326], u[3][52], rest[3], hit[52];
    u32 count;
};
// gpu.rs reserves 19 KiB for the fixed part of the pair kernels.
// Count both reduction buffers and the contested card as well.
static_assert(sizeof(SharedPairs) + sizeof(Ties) + 8 * (sizeof(float3) + sizeof(float)) +
                      sizeof(u32) <=
                  19 * 1024,
              "check pair_scratch before enlarging the shared tables");

DEV u32 tri(u32 a, u32 b) {
    u32 top = max(a, b);
    return top * (top - 1) / 2 + min(a, b);
}

// Cross term in the expansion of the card-incidence dot product.
// The two directions share a diagonal correction for the same combo.
DEV float dense_cross(const float *x, const float *y, u32 a, u32 b, u32 k) {
    float t[4] = {};
#pragma unroll 4
    for (u32 c = 0; c < 52; ++c) {
        if (c == a || c == b) continue;
        u32 ac = tri(a, c), bc = tri(b, c);
        t[c & 3] = __fmaf_rn(x[ac], y[bc], t[c & 3]);
        t[c & 3] = __fmaf_rn(y[ac], x[bc], t[c & 3]);
    }
    return __fmaf_rn(-x[k], y[k], (t[0] + t[1]) + (t[2] + t[3]));
}

// Both the cash rank cut and a tournament pivot ask the same question.
// For each hero ab and pivot hand cd, remove all four cards from the
// two accumulated ranges. Keep the ab part outside the loop over cd.
struct PairQuery {
    const float *x, *y, *cross, *sx, *sy, *u;
    float sum_x, sum_y, bias;
    struct Fixed {
        u32 a, b;
        float xa, xb, ya, yb, tx, ty, rest;
    };
    DEV Fixed fix(u32 hand) const {
        u32 a = card1(hand), b = card2(hand), ab = tri(a, b);
        float xa = sx[a] - x[ab], xb = sx[b] - x[ab], ya = sy[a] - y[ab], yb = sy[b] - y[ab];
        float tx = sum_x - xa - sx[b], ty = sum_y - ya - sy[b];
        return {a, b, xa, xb, ya, yb, tx, ty, bias + (u[a] + u[b] - cross[ab])};
    }
    DEV float get(const Fixed &h, u32 hand) const {
        u32 c = card1(hand), d = card2(hand), cd = tri(c, d), ac = tri(h.a, c), ad = tri(h.a, d),
            bc = tri(h.b, c), bd = tri(h.b, d);
        float xc = sx[c] - (x[ac] + x[bc]), xd = sx[d] - (x[ad] + x[bd]);
        float yc = sy[c] - (y[ac] + y[bc]), yd = sy[d] - (y[ad] + y[bd]);
        float nx = h.tx - (xc + xd - x[cd]), ny = h.ty - (yc + yd - y[cd]);
        float restore = __fmaf_rn(h.xa - x[ac] - x[ad], h.ya - y[ac] - y[ad],
                                  (h.xb - x[bc] - x[bd]) * (h.yb - y[bc] - y[bd])) +
                        __fmaf_rn(xc - x[cd], yc - y[cd], (xd - x[cd]) * (yd - y[cd]));
        float sub = cross[ac] + cross[ad] + cross[bc] + cross[bd] + cross[cd];
        return __fmaf_rn(nx, ny, h.rest) + (u[c] + u[d] - sub) + restore;
    }
};

struct PairMass {
    Game g;
    SharedPairs *w;
    float *buf;
    u32 seats;
    float3 total;
    DEV u32 pos(u32 i) const { return (seats >> (2 * i)) & 3; }
    DEV Side side(u32 i) const {
        return Side{g, pos(i), buf + i * g.c.stride, buf + 3 * g.c.stride + 52 * i};
    }
    DEV const u16 *list(u32 p, u32 c) const {
        return (const u16 *)(g.data + g.c.at.incident) + p * 52 + c;
    }
    DEV float *parts() const { return buf + 3 * g.c.stride + 156; }
    // A sorted pivot uses two words. Don't cast an odd stride to u64*.
    DEV float *indices() const { return parts() + 2 * g.c.stride; }
    // When two ranges are concentrated on one card, subtraction
    // can bury the entire answer. Split once per table instead of
    // repeatedly recovering the same low-weight tail for each hero.
    DEV u64 split() const { return contested(side(0), side(1), side(2), total, .75f); }
    DEV float value(u32 k) const { return k == 0 ? total.x : k == 1 ? total.y : total.z; }
    DEV float scale() const { return total.x * total.y * total.z; }
    // Pair mass excluding ab or abc. A final subtraction close to zero
    // is checked on the support before we trust this result.
    template <bool More> DEV float pair(u32 slot, u32 a, u32 b, u32 c) const {
        u32 j = (slot + 1) % 3, k = (slot + 2) % 3;
        Side lhs = side(j), rhs = side(k);
        float x = lhs.get(a, b), y = rhs.get(a, b);
        float tx = value(j), ty = value(k), xa = lhs.sum[a], xb = lhs.sum[b], ya = rhs.sum[a],
              yb = rhs.sum[b];
        float lin = w->u[slot][a] + w->u[slot][b];
        float cross = w->g[slot][tri(a, b)];
        tx -= xa + xb - x;
        ty -= ya + yb - y;
        xa -= x;
        xb -= x;
        ya -= y;
        yb -= y;
        float v = 0.f;
        if (More) {
            float xac = lhs.get(a, c), xbc = lhs.get(b, c), yac = rhs.get(a, c),
                  ybc = rhs.get(b, c);
            float xc = lhs.sum[c] - xac - xbc, yc = rhs.sum[c] - yac - ybc;
            tx -= xc;
            ty -= yc;
            xa -= xac;
            ya -= yac;
            xb -= xbc;
            yb -= ybc;
            lin += w->u[slot][c];
            cross += w->g[slot][tri(a, c)] + w->g[slot][tri(b, c)];
            v = xc * yc;
        }
        float result = __fmaf_rn(tx, ty, w->rest[slot]) + (lin - cross) +
                       __fmaf_rn(xb, yb, __fmaf_rn(xa, ya, v));
        return fmaxf(result, 0.f);
    }
    DEV void prepare(const Node &n,
                     bool one_pair,
                     bool support,
                     u32 rank = 0,
                     u32 live = 0,
                     float t = 1.f,
                     Partition part = {0, 0}) {
        load(n, support, rank, live, t, part);
        tables(n, one_pair);
    }
    DEV void load(const Node &n,
                  bool support,
                  u32 rank = 0,
                  u32 live = 0,
                  float t = 1.f,
                  Partition part = {0, 0}) {
        float x = 0.f, y = 0.f, z = 0.f;
        for (u32 j = 0; j < 3; ++j) {
            Side o = side(j);
            float acc = 0.f;
            FOR_HAND(i, g.c.nh[o.p]) {
                float v = part.term(g, n, o.p, i, 0, rank, live, t, j);
                acc += (o.w[i] = support ? (v > 0.f) : v);
            }
            if (!j)
                x = acc;
            else if (j == 1)
                y = acc;
            else
                z = acc;
        }
        total = totals(x, y, z);
    }
    DEV void tables(const Node &n, bool one_pair) {
        if (!total.x || !total.y || !total.z) return;
        FOR_HAND(j, 156) {
            u32 slot = j / 52, a = j % 52;
            Side o = side(slot);
            const u16 *l = list(o.p, a);
            u32 len = *l;
            float v = 0.f;
            for (u32 k = 1; k <= len; ++k) v += o.w[l[208 * k]];
            o.sum[a] = v;
        }
        __syncthreads();
        // Cache Z once in ascending rank order. No compatible hand
        // above the comparison can contribute. A sentinel sorts after
        // all ranks, including the cut that accepts every live card.
        if (one_pair) {
            Side z = side(0);
            const u16 *order =
                (const u16 *)(g.data + g.c.at.order) + (u64)n.board * g.c.total + g.c.base[z.p];
            FOR_HAND(k, g.c.nh[z.p]) {
                u32 j = order[k];
                u64 packed = (u64)(BLOCKED + 1) << 32;
                if (j != 65535)
                    packed =
                        ((u64)(g.ranks(n, z.p)[j] & BLOCKED) << 32) | (j << 16) | g.cards(z.p)[j];
                parts()[k] = __uint_as_float((u32)packed);
                parts()[g.c.stride + k] = __uint_as_float((u32)(packed >> 32));
            }
        }
        bool dense = one_pair && g.c.stride >= 768;
        if (g.c.cross) {
            const u32 *links = (const u32 *)(g.data + g.c.at.links);
            FOR_HAND(j, (one_pair ? 1 : 3) * 1344) {
                u32 slot = j / 1344, row = j % 1344;
                if (row >= 1326) continue;
                Side x = side((slot + 1) % 3), y = side((slot + 2) % 3);
                u32 key = 1344 * tri(x.p, y.p) + row;
                const float *lo = x.p < y.p ? x.w : y.w, *hi = x.p < y.p ? y.w : x.w;
                u32 desc = links[key], ab = links[key + 6 * 1344];
                u32 i = ab & 1023, h = (ab >> 10) & 1023, k = ab >> 20;
                float l = i == 1023 ? 0.f : lo[i], r = h == 1023 ? 0.f : hi[h];
                float v = 0.f;
                for (u32 a = 0; a < (desc >> 24); ++a) {
                    u32 ix = links[(desc & 0xffffff) + 32 * a];
                    v = __fmaf_rn(lo[ix & 65535], hi[ix >> 16], v);
                }
                w->g[slot][k] = __fmaf_rn(-l, r, v);
                if (one_pair) {
                    w->g[1][k] = x.p < y.p ? l : r;
                    w->g[2][k] = x.p < y.p ? r : l;
                }
            }
        } else
            FOR_HAND(j, (one_pair ? 1 : 3) * 1326) {
                u32 slot = j / 1326, k = j % 1326;
                // k = choose(a, 2) + b, a > b, 0 <= k < 1326.
                u32 a = (u32)(0.5f + sqrtf(0.25f + 2.f * k)), b = k - a * (a - 1) / 2;
                Side x = side((slot + 1) % 3), y = side((slot + 2) % 3);
                if (!dense)
                    w->g[slot][k] =
                        cross_dot(x, y, a, b) + cross_dot(x, y, b, a) - x.get(a, b) * y.get(a, b);
                // Reuse two spare cross tables for the X,Y weights.
                if (one_pair) {
                    w->g[1][k] = x.get(a, b);
                    w->g[2][k] = y.get(a, b);
                }
            }
        // At high density both directed dot products can read the
        // cached hands directly. Skip the diagonal (not a private hand).
        if (dense) {
            __syncthreads();
            FOR_HAND(k, 1326) {
                u32 a = (u32)(0.5f + sqrtf(0.25f + 2.f * k)), b = k - a * (a - 1) / 2;
                w->g[0][k] = dense_cross(w->g[1], w->g[2], a, b, k);
            }
        }
        // The same triangular rows used in hero queries also contain
        // both opponents' hands. Finish writing them before reusing them.
        if (one_pair && !dense) __syncthreads();
        FOR_HAND(j, (one_pair ? 1 : 3) * 52) {
            u32 slot = j / 52, a = j % 52;
            Side x = side((slot + 1) % 3), y = side((slot + 2) % 3);
            u64 adj = x.neighbors(a) | y.neighbors(a);
            float v = 0.f, same = 0.f;
            while (adj) {
                u32 b = take_card(adj);
                float l = one_pair ? w->g[1][tri(a, b)] : x.get(a, b);
                float r = one_pair ? w->g[2][tri(a, b)] : y.get(a, b);
                v = __fmaf_rn(r, x.sum[b], __fmaf_rn(l, y.sum[b], v));
                same = __fmaf_rn(l, r, same);
            }
            w->u[slot][a] = v - 2.f * same;
        }
        __syncthreads();
        for (u32 slot = 0; slot < (one_pair ? 1 : 3); ++slot) {
            Side x = side((slot + 1) % 3), y = side((slot + 2) % 3);
            float rest = 0.f;
            FOR_HAND(i, g.c.nh[x.p]) {
                u32 h = g.cards(x.p)[i], a = card1(h), b = card2(h);
                rest = __fmaf_rn(
                    -x.w[i], y.sum[a] + y.sum[b] - (one_pair ? w->g[2][tri(a, b)] : y.get(a, b)),
                    rest);
            }
            rest = sum_block(rest);
            if (!threadIdx.x) w->rest[slot] = rest;
        }
        __syncthreads();
    }
    // For each allowed Z hand cd, exclude abcd from the X,Y pair.
    // Heads-up, compare Z to hero here. A rank of BLOCKED uses the
    // whole table, including any rank cuts already applied in prepare.
    // Return -1 if there is no Z hand beside hero in the requested cut.
    DEV float beside_hero(
        const Node &n, u32 h, u32 rank, u32 last = BLOCKED, float *reference = nullptr) const {
        Side z = side(0);
        PairQuery query{w->g[1], w->g[2], w->g[0], side(1).sum, side(2).sum,
                        w->u[0], total.y, total.z, w->rest[0]};
        auto fixed = query.fix(h);
        float value = 0.f, eligible = 0.f;
        bool active = false;
        u32 limit = min(rank, last);
        for (u32 k = threadIdx.x & 31; k < g.c.nh[z.p]; k += 32) {
            u32 code = __float_as_uint(parts()[k]);
            u32 r = __float_as_uint(parts()[g.c.stride + k]);
            if (r > limit) break;
            u32 j = (code >> 16) & 65535, u = code & 65535;
            float wt = z.w[j];
            if (!wt || (mask(u) & mask(h))) continue;
            active = true;
            float m = query.get(fixed, u);
            wt = r == rank ? wt * 0.5f : wt;
            value = __fmaf_rn(fmaxf(m, 0.f), wt, value);
            if (reference) eligible += wt;
        }
        bool any = __any_sync(NONE, active);
        for (u32 d = 16; d; d /= 2) value += __shfl_down_sync(NONE, value, d);
        if (reference) {
            for (u32 d = 16; d; d /= 2) eligible += __shfl_down_sync(NONE, eligible, d);
            *reference = eligible * (total.y * total.z);
        }
        return any ? value : -1.f;
    }
    // Each triple uses exactly one edge per opponent. Sum one of
    // these partitions, and collect every card's incident mass.
    DEV float build() {
        float all = 0.f;
        for (u32 slot = 0; slot < 3; ++slot) {
            Side x = side(slot);
            __syncthreads();
            FOR_HAND(i, g.c.nh[x.p]) {
                u32 h = g.cards(x.p)[i], a = card1(h), b = card2(h);
                float mass = x.w[i] * pair<false>(slot, a, b, 0);
                if (slot == 0) all += mass;
                parts()[i] = mass;
            }
            __syncthreads();
            FOR_HAND(a, 52) {
                const u16 *l = list(x.p, a);
                u32 len = *l;
                float s = 0.f;
                for (u32 k = 1; k <= len; ++k) s += parts()[l[208 * k]];
                w->hit[a] = s + (slot ? w->hit[a] : 0.f);
            }
        }
        return sum_block(all);
    }
    // Remove hits on a, then those on b which avoid a. Each such
    // edge bc needs just one pair query excluding a, b and c.
    DEV float unranked(u32 h, float all) const {
        u32 a = card1(h), b = card2(h), lane = threadIdx.x & 31;
        float blocked = 0.f;
        const u16 *l0 = list(pos(0), b), *l1 = list(pos(1), b), *l2 = list(pos(2), b);
        u32 n0 = *l0, n1 = n0 + *l1, n2 = n1 + *l2;
        for (u32 s = lane; s < n2; s += 32) {
            u32 i = s < n0 ? 0 : s < n1 ? 1 : 2;
            u32 j = s < n0   ? l0[(s + 1) * 208]
                    : s < n1 ? l1[(s - n0 + 1) * 208]
                             : l2[(s - n1 + 1) * 208];
            Side x = side(i);
            float wt = x.w[j];
            if (!wt) continue;
            u32 hand = g.cards(x.p)[j], c = card1(hand) ^ card2(hand) ^ b;
            if (c != a) blocked = __fmaf_rn(wt, pair<true>(i, b, c, a), blocked);
        }
        for (u32 d = 16; d; d /= 2) blocked += __shfl_down_sync(NONE, blocked, d);
        return all - (w->hit[a] + blocked);
    }
};

// One block for a fold, unranked mass or heads-up chip showdown.
// Each warp prices one hand. Check support for ill-conditioned
// results before sending those hands to the repair pass.
extern "C" __global__ void __launch_bounds__(256)
    mw4_pairs(char *data, PARAM c, Step step, u32 start) {
    extern __shared__ float scratch[];
    __shared__ SharedPairs w;
    Game g{data, c};
    u32 id = ((const u32 *)(data + c.at.work))[start + blockIdx.x];
    const Node &n = g.node(id);
    u32 p = step.p, nh = c.nh[p], t = threadIdx.x;
    bool heads_up = n.kind == CHIPS && (n.live & (1u << p));
    bool net = step.mode == 2 || (step.mode && !id);
    const float *table = (const float *)(data + c.at.prices) + n.price;
    float base = n.kind < CHANCE ? 1.f : table[p + ((net || !c.cash) ? 0 : 4)];
    if (n.kind >= FOLD && c.cash)
        for (int j = 0; j < 4; ++j)
            if ((u32)table[12 + j] == (1u << p)) base += table[8 + j];

    u32 z = heads_up ? __ffs(n.live & ~(1u << p)) - 1 : (p + 1) % 4;
    u32 x = z == (p + 1) % 4 ? (p + 2) % 4 : (p + 1) % 4;
    u32 y = 6 - p - x - z;
    PairMass d{g, &w, scratch, z | (x << 2) | (y << 4), {0.f, 0.f, 0.f}};
    if (!t) w.count = 0;
    bool skip = (n.empty & ~(1u << p)) || (!heads_up && !base);
    if (!skip) {
        d.prepare(n, heads_up, false);
        skip = !d.total.x || !d.total.y || !d.total.z;
    }
    u64 bit = skip ? 0 : d.split();
    float scale = 0.f, all;
    for (u32 pass = 0; pass < (bit ? 3 : 1); ++pass) {
        if (bit) {
            __syncthreads();
            d.prepare(n, heads_up, false, 0, 0, 1.f, {bit, pass});
        }
        bool active = !skip && d.total.x && d.total.y && d.total.z;
        if (active) scale += d.scale();
        all = (!active || heads_up) ? 0.f : d.build();
        for (u32 j = t >> 5; j < nh; j += blockDim.x >> 5) {
            u32 i = g.mirror(n, p, j), packed = g.ranks(n, p)[i], h = g.cards(p)[i];
            bool has = !skip && packed != NONE;
            float mass = -1.f, won = -1.f, cut = 0.f;
            if (has && active && (pass == 2 || !(mask(h) & bit))) {
                if (heads_up) {
                    won = d.beside_hero(n, h, packed & BLOCKED, BLOCKED, &cut);
                    if (base) mass = d.beside_hero(n, h, BLOCKED);
                } else {
                    mass = d.unranked(h, all);
                }
            }
            if (!(t & 31)) {
                // The two output planes hold the two nonnegative
                // subtotals until the last part. Keep -1 for no Z hand.
                if (pass) {
                    float old_mass = g.row(id)[j], old_won = g.row(id)[c.stride + j];
                    if (old_mass >= 0.f) mass = old_mass + fmaxf(mass, 0.f);
                    if (old_won >= 0.f) won = old_won + fmaxf(won, 0.f);
                }
                if (bit && pass != 2) {
                    g.row(id)[j] = mass;
                    g.row(id)[c.stride + j] = won;
                    continue;
                }
                // After a split, test the combined residual against
                // all parts, even if a single rank cut survived.
                float guard = heads_up ? RANK_GUARD : FOLD_GUARD;
                float cutoff = guard * scale;
                if (has && (((!heads_up || mass >= 0.f) && mass <= cutoff) ||
                            (won >= 0.f && won <= (bit ? cutoff : guard * cut))))
                    d.indices()[atomicAdd(&w.count, 1)] = (float)j;
                float v = 0.f;
                if (won > 0.f && c.cash)
                    for (int k = 0; k < 4; ++k)
                        if ((u32)table[12 + k] == n.live) v += table[8 + k] * won;
                if (mass > 0.f) v += base * mass;
                g.row(id)[j] = v;
                if (step.mode) g.row(id)[c.stride + j] = v;
            }
        }
    }
    __syncthreads();
    if (!w.count) return;
    // A unit-weight triple count is exact only while it fits in 24
    // bits. Above that bound skip the shortcut and reprice directly.
    if ((u64)c.nh[z] * c.nh[x] * c.nh[y] > (1u << 24)) {
        FOR_HAND(k, w.count) g.row(id)[(u32)d.indices()[k]] = REPAIR;
        return;
    }
    // Distinguish an empty deal set from a tiny residual. Unit weights
    // and half-ties test support independently of actual reaches.
    // Reprice residuals on the allowed cards, never round away a tail.
    d.prepare(n, heads_up, true);
    all = heads_up ? 0.f : d.build();
    for (u32 k = t >> 5; k < w.count; k += blockDim.x >> 5) {
        u32 j = (u32)d.indices()[k], i = g.mirror(n, p, j), h = g.cards(p)[i];
        float support = heads_up ? d.beside_hero(n, h, base ? BLOCKED : g.ranks(n, p)[i] & BLOCKED)
                                 : d.unranked(h, all);
        if (!(t & 31)) {
            // A temporary tag in the scratch CFV row. No downstream
            // kernel sees it: the repair pass is on the same stream.
            g.row(id)[j] = support > 0.f ? REPAIR : 0.f;
            if (step.mode) g.row(id)[c.stride + j] = 0.f;
        }
    }
}

// Do not serialize an entire row on one CTA when rare compatible deals
// survive for many hands. Check one tile, and only reprice tagged rows.
extern "C" __global__ void __launch_bounds__(128, 2)
    mw4_repair(char *data, PARAM c, Step step, u32 start) {
    extern __shared__ float scratch[];
    __shared__ u32 todo;
    Game g{data, c};
    u32 id = ((const u32 *)(data + c.at.work))[start + blockIdx.y];
    u32 t = threadIdx.x, first = blockIdx.x * step.pivots;
    if (t < 32) {
        u32 i = first + t;
        bool mark = t < step.pivots && i < c.nh[step.p] && g.row(id)[i] == REPAIR;
        u32 mask = __ballot_sync(NONE, mark);
        if (!t) todo = mask;
    }
    __syncthreads();
    WarpTriples unused;
    for (u32 bits = todo; bits; bits &= bits - 1) {
        step.hand = first + __ffs(bits) - 1;
        chip_hand<false>(g, g.node(id), id, step, scratch, unused);
    }
}

// Lower bound on the winning rank in a common cash pot. All
// opponents must have a legal hand. A folded hand has no rank cut.
extern "C" __global__ void __launch_bounds__(128, 4)
    mw4_floor(char *data, PARAM c, Step step, u32 start) {
    Game g{data, c};
    u32 id = ((const u32 *)(data + c.at.work))[start + blockIdx.x];
    Node &n = ((Node *)(data + c.at.nodes))[id];
    u32 t = threadIdx.x;
    __shared__ u32 lo[3][4];
    for (u32 j = 0; j < 3; ++j) {
        u32 q = (step.p + 1 + j) % 4, low = BLOCKED;
        FOR_HAND(i, c.nh[q]) {
            if (g.reach(n, q)[i]) low = min(low, g.ranks(n, q)[i] & BLOCKED);
        }
        for (u32 d = 16; d; d /= 2) low = min(low, __shfl_down_sync(NONE, low, d));
        if ((t & 31) == 0) lo[j][t / 32] = low;
    }
    __syncthreads();
    if (!t) {
        u32 rank = 0;
        for (u32 j = 0; j < 3; ++j) {
            u32 q = (step.p + 1 + j) % 4;
            u32 r = min(min(lo[j][0], lo[j][1]), min(lo[j][2], lo[j][3]));
            if (r == BLOCKED || (n.live & (1u << q))) rank = max(rank, r);
        }
        n.first = rank;
    }
}

// A common eligible set gives all heroes of the same rank the same
// three cut ranges before card removal. Build the pair table once per
// rank and apply each hero's own two blockers in its warp. Each
// (board, seat) row lists disjoint spans of indices sorted by rank.
extern "C" __global__ void __launch_bounds__(256, 2)
    mw4_ranked(char *data, PARAM c, Step step, u32 start) {
    extern __shared__ float scratch[];
    __shared__ SharedPairs w;
    Game g{data, c};
    u32 id = ((const u32 *)(data + c.at.work))[start + blockIdx.y];
    const Node &n = g.node(id);
    u32 p = step.p, nh = c.nh[p], t = threadIdx.x;
    const u32 *groups =
        (const u32 *)(data + c.at.groups) + 2 * ((u64)n.board * c.total + c.base[p]);
    u32 span = groups[blockIdx.x];
    if (!span) return;
    u32 first = span & 65535, count = (span >> 16) - first;
    const u32 *indices = groups + nh + first;
    u32 packed = g.ranks(n, p)[indices[0]];
    if (packed == NONE || (n.empty & ~(1u << p))) {
        FOR_HAND(k, count) {
            g.row(id)[indices[k]] = 0.f;
            if (step.mode) g.row(id)[c.stride + indices[k]] = 0.f;
        }
        return;
    }
    const float *table = (const float *)(data + c.at.prices) + n.price;
    bool simple = n.kind == CHIPS && step.mode != 2 && !(step.mode && !id) && table[4 + p] == 0.f &&
                  (n.live & (1u << p));
    for (int j = 0; j < 4; ++j) {
        u32 seats = (u32)table[12 + j];
        if ((seats & (1u << p)) && seats != n.live) simple = false;
    }
    // Net probes, returned chips or a side pot with different eligibility
    // use the ordinary layer-by-layer pricer, one block per hand.
    if (!simple) {
        FOR_HAND(k, count) g.row(id)[indices[k]] = REPAIR;
        return;
    }
    u32 rank = packed & BLOCKED, live = n.live & ~(1u << p);
    if (rank < n.first) {
        FOR_HAND(k, count) {
            g.row(id)[indices[k]] = 0.f;
            if (step.mode) g.row(id)[c.stride + indices[k]] = 0.f;
        }
        return;
    }
    // The pair is queried for every eligible Z hand. Put a live
    // opponent first so that the hero's rank can cut this list.
    u32 z = (p + 1) % 4, x = (p + 2) % 4, y = (p + 3) % 4;
    if ((live & (1u << x)) && (!(live & (1u << z)) || c.nh[x] < c.nh[z])) {
        u32 prev = z;
        z = x;
        x = prev;
    }
    if ((live & (1u << y)) && (!(live & (1u << z)) || c.nh[y] < c.nh[z])) {
        u32 prev = z;
        z = y;
        y = prev;
    }
    PairMass d{g, &w, scratch, z | (x << 2) | (y << 4), {0.f, 0.f, 0.f}};
    // Most cuts reject an entire seat after a few rounds. Do
    // this before enumerating ties or building any blocker table.
    d.load(n, false, rank, live, .5f);
    if (!d.total.x || !d.total.y || !d.total.z) {
        FOR_HAND(k, count) {
            g.row(id)[indices[k]] = 0.f;
            if (step.mode) g.row(id)[c.stride + indices[k]] = 0.f;
        }
        return;
    }
    bool multiple = __popc(live & (packed >> 24)) >= 2;
    __shared__ Ties ties;
    bool correct = multiple && ties.gather(g, n, d.seats, rank, live, g.reach(n, z), g.reach(n, x),
                                           g.reach(n, y));
    // Two-point Gauss quadrature integrates all four tie fractions
    // exactly: the weighted deal count is cubic in the tie weight.
    // Avoid a full per-hand recovery on broad board chops.
    bool suspect = false;
    bool twice = multiple && !correct;
    for (u32 pass = 0; pass < (twice ? 2u : 1u); ++pass) {
        float cut = twice ? (pass ? .78867513459f : .21132486541f) : .5f;
        if (twice) {
            __syncthreads();
            d.prepare(n, true, false, rank, live, cut);
        } else {
            d.tables(n, true);
        }
        // A single card can account for most of a cut range. Use
        // the wider guard when removing it may expose a second
        // collision between X and Y. The Z weight in ref already
        // excludes hero's cards.
        bool heavy = false;
        if (d.total.x && d.total.y && d.total.z) {
            Side l = d.side(1), r = d.side(2);
            FOR_HAND(a, 52) heavy |= l.sum[a] >= .75f * d.total.y || r.sum[a] >= .75f * d.total.z;
        }
        float guard = __syncthreads_or(heavy) ? RANK_GUARD : MASS_GUARD;
        float total = d.scale();
        for (u32 k = t >> 5; k < count; k += blockDim.x >> 5) {
            u32 j = indices[k], h = g.cards(p)[g.mirror(n, p, j)];
            float ref = 0.f;
            float win = total ? d.beside_hero(n, h, BLOCKED, rank, &ref) : -1.f;
            if (correct && win >= 0.f)
                win += ties.adjust<true>(d.side(0), d.side(1), d.side(2), d.total, h);
            if ((t & 31) == 0) {
                float v = 0.f;
                bool repair = win >= 0.f && win <= guard * ref;
                if (win > 0.f && !repair) {
                    for (int r = 0; r < 4; ++r)
                        if ((u32)table[12 + r] == n.live) v += table[8 + r] * win;
                }
                if (pass) {
                    float prior = g.row(id)[j];
                    repair = repair || prior == REPAIR;
                    v = .5f * (prior + v);
                }
                suspect |= repair;
                g.row(id)[j] = repair ? REPAIR : v;
                if (step.mode) g.row(id)[c.stride + j] = v;
            }
        }
    }
    if (!__syncthreads_or(suspect)) return;
    // Every fixed Z and hero removes at most four cards. On unit
    // weights the two remaining ranges have at most 1326 squared
    // deals, an exact integer in FP32. We only need a nonempty sum.
    d.prepare(n, true, true, rank, live, 1.f);
    for (u32 k = t >> 5; k < count; k += blockDim.x >> 5) {
        u32 j = indices[k];
        int marked = (t & 31) == 0 && g.row(id)[j] == REPAIR;
        if (!__shfl_sync(NONE, marked, 0)) continue;
        u32 h = g.cards(p)[g.mirror(n, p, j)];
        float count_xy = d.beside_hero(n, h, BLOCKED, rank);
        if ((t & 31) == 0 && count_xy <= 0.f) {
            g.row(id)[j] = 0.f;
            if (step.mode) g.row(id)[c.stride + j] = 0.f;
        }
    }
}

// Tournament prizes need the weak order even when hero has folded. Split
// at the two fixed ranks H,Q. A third rank belongs to one of five bands:
// below both, tied lower, between, tied upper, above both. For H==Q only
// bands 0,2,4 are used. Merging the other two sorted lists in each direction
// adds the last comparison R vs S. Seat order never breaks a payout tie.
DEV int band(u32 s, u32 h, u32 q) { return (s > h) + (s >= h) + (s > q) + (s >= q); }

struct Prize {
    const float *table;
    u32 p, q, r, s, live, kind;
    DEV float value(u32 h, u32 a, u32 b, int j, int rs) const {
        int ph = h < a ? 1 : (h == a ? 2 : 3);
        int qh = 4 - ph;
        u32 hp = (h > a) + (h > b) + (j < ph);
        u32 aq = (a > h) + (a > b) + (j < qh);
        u32 br = (b > h) + (b > a) + (rs > 0);
        u32 ds = (j > ph) + (j > qh) + (rs < 0);
        u32 key;
        if (kind == ORDERED) {
            key = (hp << (2 * p)) | (aq << (2 * q)) | (br << (2 * r)) | (ds << (2 * s));
        } else {
            // Folded hands have a strength for partitioning but no claim.
            u32 best = max(max((live >> p) & 1 ? hp : 0u, (live >> q) & 1 ? aq : 0u),
                           max((live >> r) & 1 ? br : 0u, (live >> s) & 1 ? ds : 0u));
            key = live & (((hp == best) << p) | ((aq == best) << q) | ((br == best) << r) |
                          ((ds == best) << s));
        }
        return table[4 * key + p];
    }
};

struct Bands {
    float mass[5];
    int count[5];
    DEV void add(int j, float w, int sign) {
#pragma unroll
        for (int k = 0; k < 5; ++k)
            if (j == k) {
                mass[k] += w;
                count[k] += sign;
            }
    }
};

struct Sorted {
    const u16 *order;
    const u32 *ranks;
    const u32 *cards;
    const float *reach;
    int len;
    DEV Sorted(Game g, const Node &n, u32 seat)
        : order((const u16 *)(g.data + g.c.at.order) + (u64)n.board * g.c.total + g.c.base[seat]),
          ranks(g.ranks(n, seat)), cards(g.cards(seat)), reach(g.reach(n, seat)),
          len(g.c.nh[seat]) {
        while (len && order[len - 1] == 65535) --len;
    }
    DEV u32 rank(int i) const { return ranks[i] & BLOCKED; }
    DEV float w(int i, u64 dead) const { return (mask(cards[i]) & dead) ? 0.f : reach[i]; }
};

// Keep at most 12 bits in a plane. Adding up to 1326 terms and
// subtracting any subset is then exact in the 24-bit significand.
DEV float plane(float w, int shift) {
    if (shift == 2048 || !w) return w;
    int exponent = 0;
    float m = frexpf(w, &exponent);
    int d = exponent - shift;
    if (d <= 0 || d > 36) return 0.f;
    if (d > 24) {
        m = ldexpf(m, d - 12);
        m -= floorf(m);
        d = 12;
    }
    float v = floorf(ldexpf(m, d));
    v -= floorf(v / 4096.f) * 4096.f;
    return ldexpf(v, shift);
}

// Each fixed H,Q prices all compatible pairs R,S, not their product.
// Sweep S once, querying its band sums beside each R. Subtract the union
// of R's two incidence lists (at most 101 hands, the identical combo once).
// No loop over private deals. With C cards the bound is O(C H^3) per leaf.
__device__ float ordered_pair(Game g,
                              const Prize &price,
                              const Sorted &left,
                              const Sorted &right,
                              u64 dead,
                              u32 h,
                              u32 q,
                              int shift,
                              bool &rare) {
    float result = 0.f;
    for (int dir = 1; dir >= -1; dir -= 2) {
        Bands totals = {};
        int pos = dir > 0 ? 0 : right.len - 1;
        u32 last = NONE;
        float tie = 0.f;
        int ties = 0;
        for (int ii = 0; ii < left.len; ++ii) {
            int i = left.order[dir > 0 ? ii : left.len - 1 - ii];
            float w = left.w(i, dead);
            if (!w) continue;
            u32 r = left.rank(i);
            if (r != last) {
                if (ties) totals.add(band(last, h, q), tie, ties);
                tie = 0.f;
                ties = 0;
                while (pos >= 0 && pos < right.len) {
                    int j = right.order[pos];
                    u32 s = right.rank(j);
                    if (dir > 0 ? s > r : s < r) break;
                    pos += dir;
                    float z = plane(right.w(j, dead), shift);
                    if (!z) continue;
                    if (s == r) {
                        tie += z;
                        ++ties;
                    } else
                        totals.add(band(s, h, q), z, 1);
                }
                last = r;
            }
            Bands free = totals;
            float split = tie;
            int tied = ties;
            u32 hand = left.cards[i];
#pragma unroll
            for (int end = 0; end < 2; ++end) {
                u32 a = end ? card2(hand) : card1(hand);
                u64 adj = g.neighbors(price.s, a) & ~dead;
                if (end) adj &= ~(1ull << card1(hand));
                while (adj) {
                    u32 j = g.index(price.s, a, take_card(adj));
                    u32 s = right.rank(j);
                    if (s == BLOCKED || (dir > 0 ? s > r : s < r)) continue;
                    float z = plane(right.reach[j], shift);
                    if (!z) continue;
                    if (s == r) {
                        split -= z;
                        --tied;
                    } else
                        free.add(band(s, h, q), -z, -1);
                }
            }
            float net = 0.f;
#pragma unroll
            for (int j = 0; j < 5; ++j)
                if (free.count[j]) {
                    rare |= free.mass[j] <= CANCELLATION * totals.mass[j];
                    net += price.value(h, q, r, j, dir) * free.mass[j];
                }
            // Strictly ordered pairs are counted in their own direction.
            // A tie belongs to the increasing sweep only.
            if (dir > 0 && tied) {
                rare |= split <= CANCELLATION * tie;
                net += price.value(h, q, r, band(r, h, q), 0) * split;
            }
            result += w * net;
        }
    }
    return result;
}

// A range of at most 64 hands fits in one word. Split S into groups
// of five hands and store 32 nonnegative subset sums of each group.
// A rank interval intersected with ANY blocker mask now costs a bounded
// number of table reads. Sweep R once per H,Q. No fourth private-hand loop.
template <typename Mask> struct Subsets {
    static constexpr u32 width = sizeof(Mask) * 8;
    static constexpr u32 groups = (width + 4) / 5;
    struct Cuts {
        Mask below, equal;
    };
    float mass[groups * 32], w[width], sw[width];
    u32 rank[width], srank[width];
    Mask legal[width];
    Cuts cuts[width], hero[width];

    DEV float get(Mask set) const {
        float a = 0.f;
#pragma unroll
        for (u32 j = 0; j < groups; ++j)
            if (set >> (5 * j)) a += mass[32 * j + ((set >> (5 * j)) & 31)];
        return a;
    }
    DEV float pay(const Prize &pr, Mask set, u32 key) const {
        return set ? pr.table[4 * key + pr.p] * get(set) : 0.f;
    }
    // With no folded opponent, S put in at most as much as Q or R.
    // Every layer contested by S therefore includes both Q and R. Below
    // their higher rank S cannot win, even with PKO. Above it only H can
    // change the winners. Keep H,Q,R in their true relative order so all
    // deeper pots and the winners of each busted player's last pot agree.
    DEV float
    ordered(const Prize &pr, Mask set, u32 h, Cuts hc, u32 q, Cuts qc, u32 r, Cuts rc) const {
        u32 a = 1u << (2 * pr.p), b = 1u << (2 * pr.q), d = 1u << (2 * pr.r), e = 1u << (2 * pr.s);
        u32 base = ((h > q) + (h > r)) * a + ((q > h) + (q > r)) * b + ((r > h) + (r > q)) * d;
        if (!(pr.live & (1u << pr.s))) return pay(pr, set, base + a + b + d);
        u32 top = max(q, r);
        Cuts high = q >= r ? qc : rc;
        Mask tied = set & high.equal;
        Mask above = set & ~(high.below | high.equal);
        float value = pay(pr, set & high.below, base + a + b + d);
        if (h <= top) {
            return value + pay(pr, tied, base + ((h < top) + (q != r)) * e) +
                   pay(pr, above, base + 3 * e);
        }
        return value + pay(pr, tied, base + a + (q != r) * e) +
               pay(pr, above & hc.below, base + a + 2 * e) +
               pay(pr, above & hc.equal, base + 2 * e) +
               pay(pr, above & ~(hc.below | hc.equal), base + 3 * e);
    }
    DEV float
    winners(const Prize &pr, Mask set, u32 h, Cuts hc, u32 q, Cuts qc, u32 r, Cuts rc) const {
        u32 a = 1u << pr.p, b = 1u << pr.q, d = 1u << pr.r, e = 1u << pr.s;
        h = pr.live & a ? h + 1 : 0;
        q = pr.live & b ? q + 1 : 0;
        r = pr.live & d ? r + 1 : 0;
        u32 top = max(h, max(q, r));
        u32 mask = (h == top ? a : 0) | (q == top ? b : 0) | (r == top ? d : 0);
        if (!(pr.live & e)) return pay(pr, set, mask);
        Cuts high = h == top ? hc : (q == top ? qc : rc);
        return pay(pr, set & high.below, mask) + pay(pr, set & high.equal, mask | e) +
               pay(pr, set & ~(high.below | high.equal), e);
    }
};

// Sum over a folded seat first, otherwise use the shortest contribution
// when there are side pots. Break ties by the number of hands in the range.
DEV u32 subset_cost(const Params &c, const Node &n, u32 seat) {
    u32 order = n.kind == ORDERED ? (n.first >> (2 * seat)) & 3 : 0;
    u32 group = n.live & (1u << seat) ? order + 1 : 0;
    return (group << 11) + c.nh[seat];
}
DEV void subset_seats(const Params &c, const Node &n, u32 p, u32 &q, u32 &r, u32 &s) {
    q = (p + 1) % 4;
    r = (p + 2) % 4;
    s = (p + 3) % 4;
    if (subset_cost(c, n, r) < subset_cost(c, n, s)) {
        u32 tmp = r;
        r = s;
        s = tmp;
    }
    if (subset_cost(c, n, q) < subset_cost(c, n, s)) {
        u32 tmp = q;
        q = s;
        s = tmp;
    }
    if (c.nh[q] < c.nh[r]) {
        u32 tmp = q;
        q = r;
        r = tmp;
    }
}

template <typename Mask> DEV void subset_job(char *data, const Params &c, Step step, u32 start) {
    Game g{data, c};
    u32 id = ((const u32 *)(data + c.at.work))[start + blockIdx.y];
    constexpr u32 tile = sizeof(Mask) == 4 ? 8 : 4;
    step.hand += blockIdx.x * tile;
    const Node &n = g.node(id);
    u32 p = step.p;
    if (n.empty & ~(1u << p)) {
        for (u32 j = 0; j < tile && step.hand < c.nh[p]; ++j, ++step.hand)
            publish(g, id, step, 0.f);
        return;
    }
    using Table = Subsets<Mask>;
    using Cuts = typename Table::Cuts;
    __shared__ Table pairs;
    u32 q, r, s;
    subset_seats(c, n, p, q, r, s);
    Prize price{(const float *)(g.data + c.at.prices) + n.price, p, q, r, s, n.live, n.kind};
    u32 t = threadIdx.x;
    u32 a = t < c.nh[q] ? g.ranks(n, q)[t] & BLOCKED : BLOCKED;
    u32 b = t < c.nh[r] ? g.ranks(n, r)[t] & BLOCKED : BLOCKED;
    u32 d = t < c.nh[s] ? g.ranks(n, s)[t] & BLOCKED : BLOCKED;
    float sw = d == BLOCKED ? 0.f : g.reach(n, s)[t];
    float rw = b == BLOCKED ? 0.f : g.reach(n, r)[t];
    float qw = a == BLOCKED ? 0.f : g.reach(n, q)[t];
    __shared__ u32 active[3][2];
    u32 sm = __ballot_sync(NONE, sw != 0.f), rm = __ballot_sync(NONE, rw != 0.f),
        qm = __ballot_sync(NONE, qw != 0.f);
    if (Table::width == 64 && !(t & 31)) {
        active[0][t / 32] = sm;
        active[1][t / 32] = rm;
        active[2][t / 32] = qm;
    }
    pairs.sw[t] = sw;
    pairs.srank[t] = d;
    __syncthreads();
    Mask active_s = Table::width == 32 ? sm : ((u64)active[0][1] << 32) | active[0][0];
    Mask active_r = Table::width == 32 ? rm : ((u64)active[1][1] << 32) | active[1][0];
    Mask active_q = Table::width == 32 ? qm : ((u64)active[2][1] << 32) | active[2][0];
    if (t < c.nh[q]) {
        active_s &= disjoint(g, q, t, s);
        active_r &= disjoint(g, q, t, r);
    }
    for (u32 j = t / 32; j < Table::groups; j += Table::width / 32) {
        float v = 0.f;
#pragma unroll
        for (u32 k = 0; k < 5; ++k)
            if ((t >> k) & 1) v += pairs.sw[(5 * j + k) % Table::width];
        pairs.mass[32 * j + (t & 31)] = v;
    }
    u32 hero = t < c.nh[p] ? g.ranks(n, p)[t] & BLOCKED : BLOCKED;
    Cuts all = {}, qc = {}, rc = {};
    if (n.live & (1u << s))
        for (u32 j = 0; j < c.nh[s]; ++j) {
            u32 v = pairs.srank[j];
            Mask bit = Mask(1) << j;
            all.below |= v < hero ? bit : 0;
            all.equal |= v == hero ? bit : 0;
            qc.below |= v < a ? bit : 0;
            qc.equal |= v == a ? bit : 0;
            rc.below |= v < b ? bit : 0;
            rc.equal |= v == b ? bit : 0;
        }
    pairs.hero[t] = all;
    if (t < c.nh[r]) {
        pairs.rank[t] = b;
        pairs.cuts[t] = rc;
        pairs.legal[t] = disjoint(g, r, t, s);
        pairs.w[t] = rw;
    }
    __syncthreads();
    for (u32 k = 0; k < tile && step.hand < c.nh[p]; ++k, ++step.hand) {
        u32 i = g.mirror(n, p, step.hand), h = g.ranks(n, p)[i] & BLOCKED;
        if (h == BLOCKED) {
            publish(g, id, step, 0.f);
            continue;
        }
        Cuts hc = pairs.hero[i];
        Mask q_ok = active_q & disjoint(g, p, i, q);
        float total = 0.f;
        if ((q_ok >> t) & 1) {
            Mask r_ok = active_r & disjoint(g, p, i, r);
            Mask s_ok = active_s & disjoint(g, p, i, s);
            while (r_ok && s_ok) {
                u32 j = __ffsll(r_ok) - 1;
                r_ok &= r_ok - 1;
                Mask set = s_ok & pairs.legal[j];
                if (!set) continue;
                float v =
                    price.kind == ORDERED
                        ? pairs.ordered(price, set, h, hc, a, qc, pairs.rank[j], pairs.cuts[j])
                        : pairs.winners(price, set, h, hc, a, qc, pairs.rank[j], pairs.cuts[j]);
                total += pairs.w[j] * v;
            }
            total *= qw;
        }
        publish(g, id, step, sum_block(total));
    }
}

extern "C" __global__ void __launch_bounds__(32, 8)
    mw4_prizes32(char *data, PARAM c, Step step, u32 start) {
    subset_job<u32>(data, c, step, start);
}
extern "C" __global__ void __launch_bounds__(64)
    mw4_prizes64(char *data, PARAM c, Step step, u32 start) {
    subset_job<u64>(data, c, step, start);
}

// With at most one short seat, group Q by strength and fix R and S
// below, tied with or above it. Share their pair table across all H.
// Folded seats have no rank constraint, but still block two cards.
struct PotPairs {
    float x[1326], y[1326], g[1326], sx[52], sy[52], u[52];
    float tx, ty, bias;
    // Build the triangular tables from the seats' actual hands. Every
    // pair belongs to just one thread. In a rank band only a subset
    // survives, so intersect two 52-bit masks before each dot product.
    u64 live_x[52], live_y[52];
    DEV float fill(Game game, const Node &n, u32 p, u32 rank, u32 relation, float *values) {
        float total = 0.f;
        FOR_HAND(i, game.c.nh[p]) {
            u32 t = game.ranks(n, p)[i] & BLOCKED;
            if (t == BLOCKED ||
                ((n.live & (1u << p)) && (u32)((t >= rank) + (t > rank)) != relation))
                continue;
            u32 h = game.cards(p)[i];
            float v = game.reach(n, p)[i];
            values[tri(card1(h), card2(h))] = v;
            total += v;
        }
        return total;
    }
    DEV bool prepare(Game game, const Node &n, u32 r, u32 s, u32 rank, u32 left, u32 right) {
        __syncthreads();
        FOR_HAND(k, 1326) {
            x[k] = 0.f;
            y[k] = 0.f;
        }
        __syncthreads();
        float v = fill(game, n, r, rank, left, x);
        float w = fill(game, n, s, rank, right, y);
        float3 sum = totals(v, w, 0.f);
        if (!sum.x || !sum.y) return false;
        u32 t = threadIdx.x;
        if (!t) {
            tx = sum.x;
            ty = sum.y;
        }
        if (t < 104) {
            bool l = t < 52;
            u32 a = l ? t : t - 52;
            const float *e = l ? x : y;
            u64 adj = game.neighbors(l ? r : s, a), hit = 0;
            float acc = 0.f;
            while (adj) {
                u32 b = take_card(adj);
                float wt = e[tri(a, b)];
                if (wt) hit |= 1ull << b;
                acc += wt;
            }
            if (l) {
                live_x[a] = hit;
                sx[a] = acc;
            } else {
                live_y[a] = hit;
                sy[a] = acc;
            }
        }
        __syncthreads();
        float rest = 0.f;
        if (t < 52) {
            float lin = 0.f, common = 0.f;
            u64 adj = live_x[t] | live_y[t];
            while (adj) {
                u32 b = take_card(adj), k = tri(t, b);
                lin = __fmaf_rn(x[k], sy[b], __fmaf_rn(y[k], sx[b], lin));
                common = __fmaf_rn(x[k], y[k], common);
            }
            u[t] = lin - 2.f * common;
            // The product removes hands that share this card. An
            // identical pair shares both cards, so restore half at each.
            rest = .5f * common - sx[t] * sy[t];
        }
        FOR_HAND(k, 1326) {
            u32 a = (u32)(0.5f + sqrtf(0.25f + 2.f * k)), b = k - a * (a - 1) / 2;
            float z = -x[k] * y[k];
            u64 adj = live_x[a] & live_y[b];
            while (adj) {
                u32 j = take_card(adj);
                z = __fmaf_rn(x[tri(a, j)], y[tri(b, j)], z);
            }
            adj = live_y[a] & live_x[b];
            while (adj) {
                u32 j = take_card(adj);
                z = __fmaf_rn(y[tri(a, j)], x[tri(b, j)], z);
            }
            g[k] = z;
        }
        rest = sum_block(rest);
        if (!t) bias = rest;
        __syncthreads();
        return true;
    }
    DEV PairQuery view() const { return {x, y, g, sx, sy, u, tx, ty, bias}; }
};

DEV bool eligible_band(u32 target, u32 relation, u32 available, u32 deep, u32 outer, u32 q) {
    u32 bit = 1u << target;
    if (relation == 0) return true;
    if (relation == 1 && !(bit & available)) return false;
    if (bit & deep) return !((1u << q) & outer) && target > q && relation == 1;
    return bit & outer;
}
DEV float prize(const Prize &pr, u32 h, u32 q, u32 r, u32 s) {
    return pr.value(h, q, r, band(s, h, q), (int)r - (int)s);
}
// Normally Q leads among opponents in the deepest layer. If hero can
// win that layer alone and the short seat outranks Q, compare H to
// the short hand instead. Charge that price to the short pivot, then
// correct the H <= Q case in Q's own pass.
DEV float3 pivot_pay(const Prize &pr, u32 deep, u32 outer, u32 x, u32 y) {
    if (outer & (1u << pr.q)) {
        return make_float3(prize(pr, 1, 2, 0, 0), prize(pr, 2, 2, 0, 0), prize(pr, 3, 2, 0, 0));
    }
    float a = prize(pr, 0, 1, x, y), b = prize(pr, 1, 1, x, y);
    if ((deep & (1u << pr.p)) && (x == 2 || y == 2)) {
        float base = prize(pr, 1, 0, x == 2 ? 2 : 0, y == 2 ? 2 : 0);
        return make_float3(a - base, b - base, 0.f);
    }
    return make_float3(a, b, prize(pr, 2, 1, x, y));
}

static_assert(sizeof(float3) == 12, "float3 must use 12 bytes");
DEV float3 *win_partials(Game g) { return (float3 *)(g.data + g.c.at.partials); }
// Assign a tie for top opponent to the lowest seat. The extra pass
// for a short opponent adds a *price correction*. Its extra mass
// also enters both sides of the conditioning check, never the pot.
// Store disjoint rows for a deterministic reduction in mw4_prizes.
extern "C" __global__ void __launch_bounds__(128, 2)
    mw4_winners(char *data, PARAM c, Step step, u32 start) {
    __shared__ PotPairs pair;
    Game g{data, c};
    u32 id = ((const u32 *)(data + c.at.work))[start + blockIdx.y];
    const Node &n = g.node(id);
    u32 p = step.p;
    if (n.empty & ~(1u << p)) return;
    const float *table = (const float *)(data + c.at.prices) + n.price;
    u32 deep = n.count;
    if (!deep) return;
    u32 outer = n.live ^ deep;
    // This pass always starts at hand zero and fills the whole
    // partial row. Each lane owns the same hands throughout. Keeping
    // both running totals here avoids two variable-index local arrays.
    __shared__ float amount[1326], mass[1326];
    FOR_HAND(hero, c.nh[p]) amount[hero] = mass[hero] = 0.f;
    float scale = 0.f;
    for (u32 index = blockIdx.x; index < 3 * c.stride; index += gridDim.x) {
        u32 q = (p + 1 + index / c.stride) % 4, t = index % c.stride;
        if (t >= c.nh[q] || (!(deep >> q & 1) && (!(outer >> q & 1) || !(deep >> p & 1)))) continue;
        const u16 *order = (const u16 *)(data + c.at.order) + (u64)n.board * c.total + c.base[q];
        const u32 *ranks = g.ranks(n, q);
        u32 j = order[t];
        if (j == 65535) continue;
        u32 rank = ranks[j] & BLOCKED;
        // The order is a valid prefix followed by 65535 padding.
        if (t && (ranks[order[t - 1]] & BLOCKED) == rank) continue;
        u32 end = t;
        float qw = 0.f;
        const float *reach = g.reach(n, q);
        while (end < c.nh[q] && order[end] != 65535 && (ranks[order[end]] & BLOCKED) == rank) {
            qw += reach[order[end]];
            ++end;
        }
        if (!qw) continue;
        u32 r = (q + 1) % 4;
        if (r == p) r = (r + 1) % 4;
        u32 s = 6 - p - q - r;
        Prize pr{table, p, q, r, s, n.live, n.kind};
        u32 available = (ranks[j] >> 24) & n.live;
        for (u32 code = 0; code < 9; ++code) {
            u32 x = code % 3, y = code / 3;
            if (!eligible_band(r, x, available, deep, outer, q) ||
                !eligible_band(s, y, available, deep, outer, q))
                continue;
            if (pair.prepare(g, n, r, s, rank, x, y)) {
                float3 pay = pivot_pay(pr, deep, outer, x, y);
                auto query = pair.view();
                scale += qw * (pair.tx * pair.ty);
                FOR_HAND(hero, c.nh[p]) {
                    u32 i = g.mirror(n, p, hero), h = g.ranks(n, p)[i] & BLOCKED;
                    if (h == BLOCKED) continue;
                    float win = h < rank ? pay.x : h == rank ? pay.y : pay.z;
                    u32 hand = g.cards(p)[i];
                    auto fixed = query.fix(hand);
                    float sum = 0.f;
                    for (u32 a = t; a < end; ++a) {
                        u32 j = order[a], other = g.cards(q)[j];
                        float v = reach[j];
                        if (!(mask(hand) & mask(other)) && v)
                            sum = __fmaf_rn(v, fmaxf(0.f, query.get(fixed, other)), sum);
                    }
                    amount[hero] = __fmaf_rn(sum, win, amount[hero]);
                    mass[hero] += sum;
                }
            }
        }
    }
    FOR_HAND(hero, c.nh[p])
    win_partials(g)[c.stride * ((u64)blockIdx.y * gridDim.x + blockIdx.x) + hero] =
        make_float3(amount[hero], mass[hero], scale);
}

// Medium tournament ranges: condition the two smaller ranges on the
// pivot's *cards* first. Now the only two blockers left belong to hero.
// Form their cross term on demand, avoiding a dense 1326 x 52 sweep
// for every rank. Each thread prices up to three hands.
struct PivotPairs {
    // Three 128-hand tiles and the zero slot used by layout::links.
    float x[385], y[385], sx[52], sy[52], u[104];

    DEV float cut(Game g, const Node &n, u32 seat, u32 i, u32 rank, u32 relation, u64 dead) {
        u32 h = g.ranks(n, seat)[i] & BLOCKED;
        if (h == BLOCKED || (mask(g.cards(seat)[i]) & dead)) return 0.f;
        if ((n.live & (1u << seat)) && (u32)((h >= rank) + (h > rank)) != relation) return 0.f;
        return g.reach(n, seat)[i];
    }

    struct Entry {
        u32 hand, rank;
        float w;
        DEV float take(u64 dead, u32 pivot, u32 eq) const {
            return (mask(hand) & dead) || (eq ? rank != pivot : rank >= pivot) ? 0.f : w;
        }
    };
    DEV Entry input(Game g, const Node &n, u32 p, u32 i) {
        if (i >= g.c.nh[p]) return {0, 0, 0.f};
        u32 rank = g.ranks(n, p)[i] & BLOCKED;
        if (rank == BLOCKED) return {0, 0, 0.f};
        return {g.cards(p)[i], (n.live & (1u << p)) ? rank + 1 : 0, g.reach(n, p)[i]};
    }
    template <u32 N>
    DEV float3 fill(Game g,
                    u32 r,
                    u32 s,
                    u32 rank,
                    u32 ties,
                    u64 dead,
                    const Entry (&left)[N],
                    const Entry (&right)[N]) {
        __syncthreads();
        float tx = 0.f, ty = 0.f;
#pragma unroll
        for (u32 k = 0; k < N; ++k) {
            u32 i = threadIdx.x + 128 * k;
            tx += (x[i] = left[k].take(dead, rank + 1, ties & (1u << r)));
            ty += (y[i] = right[k].take(dead, rank + 1, ties & (1u << s)));
        }
        return sum(g, r, s, tx, ty);
    }
    DEV float3 prepare(Game g, const Node &n, u32 r, u32 s, u32 rank, u32 low, u32 high, u64 dead) {
        __syncthreads();
        float tx = 0.f, ty = 0.f;
        FOR_HAND(i, g.c.nh[r]) tx += (x[i] = cut(g, n, r, i, rank, low, dead));
        FOR_HAND(i, g.c.nh[s]) ty += (y[i] = cut(g, n, s, i, rank, high, dead));
        return sum(g, r, s, tx, ty);
    }
    DEV float3 sum(Game g, u32 r, u32 s, float tx, float ty) {
        // Combine the three reductions at the end. First publish the
        // cut ranges and reject empty cuts with a single block vote.
        if (__syncthreads_or(tx != 0.f) == 0) return {};
        if (__syncthreads_or(ty != 0.f) == 0) return {};
        const u32 *links = (const u32 *)(g.data + g.c.at.links);
        float bias = 0.f;
        u32 t = threadIdx.x;
        u32 a = t % 52;
        bool left = t < 52;
        const u32 *list = links + (left ? 4 * r + s : 4 * s + r) * (52 * 52) + a;
        const float *w = left ? x : y, *other = left ? y : x;
        u32 len = t < 104 ? list[0] : 0;
        float acc = 0.f;
        for (u32 k = 1; k <= len; ++k) acc += w[list[52 * k] & 1023];
        if (t < 52)
            sx[a] = acc;
        else if (t < 104)
            sy[a] = acc;
        __syncthreads();
        if (t < 104) {
            float lin = 0.f, same = 0.f;
            const float *sum = left ? sy : sx;
            for (u32 k = 1; k <= len; ++k) {
                u32 entry = list[52 * k];
                float weight = w[entry & 1023];
                lin = __fmaf_rn(weight, sum[entry >> 20], lin);
                same = __fmaf_rn(weight, other[(entry >> 10) & 1023], same);
            }
            u[t] = lin - same;
            if (left) bias = .5f * same - acc * sy[a];
        }
        return totals(tx, ty, bias);
    }

    DEV float get(Game g, u32 q, u32 p, u32 i, float3 v, u32 hand) {
        u32 a = card1(hand), b = card2(hand);
        const u32 *links = (const u32 *)(g.data + g.c.at.links);
        u32 j = 16 * 52 * 52 + q * g.c.total + g.c.base[p] + i;
        u32 desc = links[j], off = links[j + 4 * g.c.total];
        float wx = x[desc & 1023], wy = y[(desc >> 10) & 1023];
        float cross = -wx * wy;
        for (u32 k = 0; k < (desc >> 20); ++k) {
            u32 term = links[off + 32 * k];
            cross = __fmaf_rn(x[term & 65535], y[term >> 16], cross);
        }
        float restore = (sx[a] - wx) * (sy[a] - wy) + (sx[b] - wx) * (sy[b] - wy);
        float tx = v.x - (sx[a] + sx[b]) + wx, ty = v.y - (sy[a] + sy[b]) + wy;
        float lin = (u[a] + u[a + 52]) + (u[b] + u[b + 52]);
        return fmaxf(0.f, __fmaf_rn(tx, ty, v.z) + (lin - cross) + restore);
    }
};

// For a single contested pot the price depends only on the winner mask.
// Fix the winning opponent (earlier seats own ties). Only the two other
// hands can be tied, so four cuts suffice even on a board that plays.
template <u32 N> DEV void pots(Game g, const Node &n, u32 p, PivotPairs &pair) {
    const Params &c = g.c;
    const float *table = (const float *)(g.data + c.at.prices) + n.price;
    float amount[N] = {}, mass[N] = {}, scale[N] = {};
    u32 index[N], hand[N], h[N];
#pragma unroll
    for (u32 k = 0; k < N; ++k) {
        u32 hero = threadIdx.x + 128 * k;
        index[k] = hero < c.nh[p] ? g.mirror(n, p, hero) : 0;
        hand[k] = g.cards(p)[index[k]];
        h[k] = hero < c.nh[p] ? g.ranks(n, p)[index[k]] & BLOCKED : BLOCKED;
    }
    u32 opp = n.live & ~(1u << p);
    while (opp) {
        u32 q = __ffs(opp) - 1;
        opp &= opp - 1;
        u32 r = (q + 1) % 4;
        if (r == p) r = (r + 1) % 4;
        u32 s = 6 - p - q - r;
        PivotPairs::Entry left[N], right[N];
#pragma unroll
        for (u32 k = 0; k < N; ++k) {
            left[k] = pair.input(g, n, r, threadIdx.x + 128 * k);
            right[k] = pair.input(g, n, s, threadIdx.x + 128 * k);
        }
        for (u32 j = blockIdx.x; j < c.nh[q]; j += gridDim.x) {
            u32 packed = g.ranks(n, q)[j];
            float qw = g.reach(n, q)[j];
            if (!qw || packed == NONE) continue;
            u32 tie = (packed >> 24) & n.live & ~((2u << q) - 1) & ~(1u << p);
            u32 rank = packed & BLOCKED;
            u64 dead = mask(g.cards(q)[j]);
            u32 set = tie;
            for (;;) {
                float3 v = pair.fill(g, r, s, rank, set, dead, left, right);
                if (v.x && v.y) {
                    u32 win = set | (1u << q), hero = (1u << p) & n.live;
                    float low = table[4 * win + p], eq = table[4 * (win | hero) + p],
                          high = hero ? table[4 * hero + p] : low;
#pragma unroll
                    for (u32 k = 0; k < N; ++k) {
                        if (h[k] == BLOCKED || (mask(hand[k]) & dead)) continue;
                        scale[k] += qw * (v.x * v.y);
                        float value = h[k] < rank ? low : h[k] == rank ? eq : high;
                        float w = qw * pair.get(g, q, p, index[k], v, hand[k]);
                        amount[k] += w * value;
                        mass[k] += w;
                    }
                }
                if (!set) break;
                set = (set - 1) & tie;
            }
        }
    }
#pragma unroll
    for (u32 k = 0; k < N; ++k) {
        u32 hero = threadIdx.x + 128 * k;
        if (hero < c.nh[p]) {
            u64 row = (u64)blockIdx.y * gridDim.x + blockIdx.x;
            win_partials(g)[c.stride * row + hero] = make_float3(amount[k], mass[k], scale[k]);
        }
    }
}

// Leave space for the three hand tiles on older targets. The sm_120
// compiler can fit five resident blocks without spilling this kernel.
#if __CUDA_ARCH__ >= 1200
#define PIVOT_BLOCKS 5
#else
#define PIVOT_BLOCKS 4
#endif
extern "C" __global__ void __launch_bounds__(128, PIVOT_BLOCKS)
    mw4_pivots(char *data, PARAM c, Step step, u32 start) {
    __shared__ PivotPairs pair;
    if (!threadIdx.x) pair.x[384] = pair.y[384] = 0.f;
    Game g{data, c};
    u32 id = ((const u32 *)(data + c.at.work))[start + blockIdx.y];
    const Node &n = g.node(id);
    u32 p = step.p, deep = n.count;
    if (!deep || (n.empty & ~(1u << p))) return;
    if (n.kind == WINNERS) {
        if (c.stride <= 128)
            pots<1>(g, n, p, pair);
        else if (c.stride <= 256)
            pots<2>(g, n, p, pair);
        else
            pots<3>(g, n, p, pair);
        return;
    }
    u32 outer = n.live ^ deep;
    const float *table = (const float *)(data + c.at.prices) + n.price;
    float amount[3] = {}, mass[3] = {}, scale[3] = {};
    for (u32 index = blockIdx.x; index < 3 * c.stride; index += gridDim.x) {
        u32 q = (p + 1 + index / c.stride) % 4, j = index % c.stride;
        if (j >= c.nh[q] || (!(deep >> q & 1) && (!(outer >> q & 1) || !(deep >> p & 1)))) continue;
        u32 packed = g.ranks(n, q)[j];
        float qw = g.reach(n, q)[j];
        if (!qw || packed == NONE) continue;
        u32 r = (q + 1) % 4;
        if (r == p) r = (r + 1) % 4;
        u32 s = 6 - p - q - r;
        Prize pr{table, p, q, r, s, n.live, n.kind};
        u32 available = (packed >> 24) & n.live, rank = packed & BLOCKED;
        u64 dead = mask(g.cards(q)[j]);
        for (u32 code = 0; code < 9; ++code) {
            u32 x = code % 3, y = code / 3;
            if (!eligible_band(r, x, available, deep, outer, q) ||
                !eligible_band(s, y, available, deep, outer, q))
                continue;
            float3 v = pair.prepare(g, n, r, s, rank, x, y, dead);
            if (!v.x || !v.y) continue;
            float3 pay = pivot_pay(pr, deep, outer, x, y);
#pragma unroll
            for (u32 k = 0; k < 3; ++k) {
                u32 hero = threadIdx.x + 128 * k;
                if (hero >= c.nh[p]) continue;
                u32 i = g.mirror(n, p, hero), h = g.ranks(n, p)[i] & BLOCKED;
                u32 hand = g.cards(p)[i];
                if (h == BLOCKED || (mask(hand) & dead)) continue;
                scale[k] += qw * (v.x * v.y);
                float value = h < rank ? pay.x : h == rank ? pay.y : pay.z;
                float w = qw * pair.get(g, q, p, i, v, hand);
                amount[k] += w * value;
                mass[k] += w;
            }
        }
    }
#pragma unroll
    for (u32 k = 0; k < 3; ++k) {
        u32 hero = threadIdx.x + 128 * k;
        if (hero < c.nh[p]) {
            u64 row = (u64)blockIdx.y * gridDim.x + blockIdx.x;
            win_partials(g)[c.stride * row + hero] = make_float3(amount[k], mass[k], scale[k]);
        }
    }
}

// Pivot Q is stronger than R, with one of the directions also taking
// their ties. S has the smallest live pot contribution, or folded.
// Hence no pot contested by S can be won by S below Q. Above Q only
// H can still affect that result. Keep the four possible R bands and
// five possible S bands independent of one another, even for bounties.
struct PayBands {
    float r[4], quoted[4], s, same_value, same_mass;
    DEV float product() const { return ((r[0] + r[1]) + (r[2] + r[3])) * s; }
};

struct Allowed {
    u64 exclude, include;
    DEV bool valid(u64 hand) const { return !(hand & exclude) && (!include || (hand & include)); }
    DEV float get(const Sorted &range, u32 j) const {
        return valid(mask(range.cards[j])) ? range.reach[j] : 0.f;
    }
};
DEV Allowed allowed(u64 dead, u32 hero, u32 seat, Partition part) {
    if ((seat + 3 - hero) % 4 != part.take) return {dead | part.bit, 0};
    return {dead, part.take == 2 ? 0 : part.bit};
}
struct DeckCell {
    float r, s;
    u32 rank;
};
struct Deck {
    Game g;
    const Node &n;
    Allowed left, right;
    u32 r, s;
    DEV DeckCell at(u32 a, u32 b) const {
        u32 i = g.index(r, a, b), j = g.index(s, a, b);
        u32 rank = BLOCKED;
        u64 hand = (1ull << a) | (1ull << b);
        if (!(hand & (left.exclude & right.exclude))) {
            if (i != 65535)
                rank = g.ranks(n, r)[i] & BLOCKED;
            else if (j != 65535)
                rank = g.ranks(n, s)[j] & BLOCKED;
        }
        float x = i == 65535 || rank == BLOCKED || !left.valid(hand) ? 0.f : g.reach(n, r)[i];
        float y = j == 65535 || rank == BLOCKED || !right.valid(hand) ? 0.f : g.reach(n, s)[j];
        return {x, y, rank};
    }
};
// Two warps collect each rank-ordered range once, preserving order.
// Q and R exchange roles in the other sweep. S stays in place. There
// are at most C(49, 2) hands per seat in a postflop game, so the three
// rows take at most 42,336 bytes of dynamic shared memory.
struct PackedDeck {
    struct Line {
        u32 hand, rank;
        float w;
    };
    static_assert(sizeof(Line) == 12, "price scratch");
    Line *row[3];
    int count[3];

    DEV bool load(const Sorted &range, u32 k, Allowed allowed) {
        __shared__ u32 span[2];
        u32 t = threadIdx.x;
        u32 size = 0;
        __syncthreads();
        for (u32 base = 0; base < range.len; base += 64) {
            u32 j = base + t;
            u32 i = j < range.len ? range.order[j] : 0;
            float w = j < range.len ? allowed.get(range, i) : 0.f;
            u32 live = __ballot_sync(NONE, w != 0.f);
            if (!(t & 31)) span[t >> 5] = __popc(live);
            __syncthreads();
            if (w) {
                u32 off = size + (t < 32 ? 0 : span[0]) + __popc(live & ((1u << (t & 31)) - 1));
                row[k][off] = {range.cards[i], range.rank(i), w};
            }
            size += span[0] + span[1];
            __syncthreads();
        }
        count[k] = size;
        return size != 0;
    }
};
struct PriceCache {

    PayBands card[53];
    float price[4][5];

    // Each R band uses only a dot product with five S bands.
    // Apply the 4 x 5 price table once per rank, before visiting
    // individual hands with that rank.
    DEV void project(PayBands &v, const float *weights) const {
        v.s = ((weights[0] + weights[1]) + (weights[2] + weights[3])) + weights[4];
#pragma unroll
        for (u32 j = 0; j < 4; ++j) {
            float term = 0.f;
#pragma unroll
            for (u32 k = 0; k < 5; ++k) term = __fmaf_rn(weights[k], price[j][k], term);
            v.quoted[j] = term;
        }
    }
    DEV float bill(const PayBands &v) const {
        float f = 0.f;
#pragma unroll
        for (u32 j = 0; j < 4; ++j) f = __fmaf_rn(v.r[j], v.quoted[j], f);
        return f;
    }
    template <bool Common>
    DEV void add(PayBands &v, DeckCell key, float sign, u32 h, u32 q, bool allow_equal) const {
        u32 b = key.rank;
        float w = sign * key.r, z = sign * key.s;
        if (b > q || (!allow_equal && b == q)) w = 0.f;
        int rb = b == q ? 3 : (b >= h) + (b > h);
        int sb = b < q ? 0 : b == q ? 1 : 2 + (b >= h) + (b > h);
#pragma unroll
        for (int j = 0; j < 4; ++j)
            if (rb == j) v.r[j] += w;
#pragma unroll
        for (int j = 0; j < 4; ++j) v.quoted[j] = __fmaf_rn(z, price[j][sb], v.quoted[j]);
        v.s += z;
        if (Common) {
            float both = w * key.s;
            v.same_value = __fmaf_rn(both, price[rb][sb], v.same_value);
            v.same_mass += both;
        }
    }

    // Representative weak orders. Q sits at 4. In order, R is
    // below H, level with H or above H while still below Q, or
    // tied with Q. S is below Q, tied, between Q and H, tied
    // with H above Q, or above both. Impossible bins stay empty.
    DEV void paytable(const Prize &pr, u32 h, u32 q) {
        u32 c = threadIdx.x;
        __syncthreads();
        if (c < 20) {
            u32 i = c / 5, j = c % 5;
            u32 x = h < q ? 2 : h == q ? 4 : 6;
            u32 y = i == 0 ? 1 : i == 1 ? x : i == 2 ? 3 : 4;
            u32 z = j == 0 ? 0 : 3 + j;
            price[i][j] = pr.value(x, 4, y, band(z, x, 4), (int)y - (int)z);
        }
        __syncthreads();
    }

    struct Sweep {
        float weak[3], strict[3];
        float tie, overlap;
        float below, equal, above[3];
        int i, j, last;
        // Kahan summation for the moving rank cut. Keep the low
        // part of a long prefix when removing a heavy blocker.
        float weak_error[3], above_error[3], below_error, tie_error, equal_error;
        DEV void add_to(float &sum, float &carry, float v) {
            float y = __fsub_rn(v, carry), t = __fadd_rn(sum, y);
            carry = __fsub_rn(__fsub_rn(t, sum), y);
            sum = t;
        }
        DEV void insert(u32 rank, u32 h, u32 q, float x, float y) {
            if (rank == q) {
                add_to(tie, tie_error, x);
                overlap = __fmaf_rn(x, y, overlap);
            } else {
                int band = (rank >= h) + (rank > h);
#pragma unroll
                for (int k = 0; k < 3; ++k)
                    if (k == band) {
                        add_to(weak[k], weak_error[k], x);
                        strict[k] = __fmaf_rn(x, y, strict[k]);
                    }
            }
        }
        DEV void include(u32 rank, u32 h, float value) {
            int band = (rank >= h) + (rank > h);
#pragma unroll
            for (int k = 0; k < 3; ++k)
                if (k == band) add_to(above[k], above_error[k], value);
        }
    };
    // Lanes 0..51 sweep the two rank lists for one card each.
    // Lane 52 computes their totals. Transfer the previous tie
    // into the strict prefix exactly once when Q advances.
    DEV void collect(
        const Deck &deck, const PackedDeck &packed, int other, Sweep &acc, u32 h, u32 q, bool tie) {
        u32 c = threadIdx.x;
        __syncthreads();
        if (c <= 52) {
            u64 bit = 1ull << c;
            if (acc.last < 0) {
                for (int i = 0; i < packed.count[2]; ++i) {
                    const auto &v = packed.row[2][i];
                    if (c == 52 || (mask(v.hand) & bit)) acc.include(v.rank, h, v.w);
                }
            } else {
#pragma unroll
                for (int i = 0; i < 3; ++i)
                    if (i == acc.last) {
                        acc.add_to(acc.weak[i], acc.weak_error[i], acc.tie);
                        acc.strict[i] += acc.overlap;
                    }
                acc.add_to(acc.below, acc.below_error, acc.equal);
            }
            acc.tie_error = acc.equal_error = 0.f;
            acc.tie = 0.f;
            acc.overlap = 0.f;
            acc.equal = 0.f;
            acc.last = (q >= h) + (q > h);
            while (acc.i < packed.count[other]) {
                const auto &v = packed.row[other][acc.i];
                if (v.rank > q) break;
                ++acc.i;
                if (c < 52 && !(mask(v.hand) & bit)) continue;
                u32 k = deck.g.index(deck.s, card1(v.hand), card2(v.hand));
                float same = k != 65535 && deck.right.valid(mask(v.hand))
                                 ? deck.g.reach(deck.n, deck.s)[k]
                                 : 0.f;
                acc.insert(v.rank, h, q, v.w, same);
            }
            while (acc.j < packed.count[2]) {
                const auto &v = packed.row[2][acc.j];
                if (v.rank > q) break;
                ++acc.j;
                if (c < 52 && !(mask(v.hand) & bit)) continue;
                if (v.rank == q)
                    acc.add_to(acc.equal, acc.equal_error, v.w);
                else
                    acc.add_to(acc.below, acc.below_error, v.w);
                acc.include(v.rank, h, -v.w);
            }
            PayBands v = {};
            float weights[5];
#pragma unroll
            for (int j = 0; j < 3; ++j) {
                v.r[j] = acc.weak[j];
                weights[2 + j] = acc.above[j];
                v.same_value = __fmaf_rn(acc.strict[j], price[j][0], v.same_value);
                v.same_mass += acc.strict[j];
            }
            v.r[3] = tie ? acc.tie : 0.f;
            weights[0] = acc.below;
            weights[1] = acc.equal;
            if (tie) {
                v.same_value = __fmaf_rn(acc.overlap, price[3][1], v.same_value);
                v.same_mass += acc.overlap;
            }
            project(v, weights);
            card[c] = v;
        }
        __syncthreads();
    }
    // Product of the two totals minus products for one common
    // card, plus the same hand (subtracted twice). Exclude Q's
    // two cards from the totals and each incidence row first.
    DEV float3
    pair(const Deck &deck, const PayBands &base, u32 a, u32 b, u32 h, u32 q, bool tie) const {
        u32 c = threadIdx.x;
        PayBands v = base;
        if (c < 52 && c != a && c != b) {
            add<false>(v, deck.at(c, a), -1.f, h, q, tie);
            add<false>(v, deck.at(c, b), -1.f, h, q, tie);
            return make_float3(-bill(v), -v.product(), 0.f);
        }
        if (c == 52) {
#pragma unroll
            for (int j = 0; j < 4; ++j) {
                v.r[j] -= card[a].r[j] + card[b].r[j];
                v.quoted[j] -= card[a].quoted[j] + card[b].quoted[j];
            }
            v.s -= card[a].s + card[b].s;
            v.same_value -= card[a].same_value + card[b].same_value;
            v.same_mass -= card[a].same_mass + card[b].same_mass;
            add<true>(v, deck.at(a, b), 1.f, h, q, tie);
            return make_float3(bill(v) + v.same_value, v.product() + v.same_mass, base.product());
        }
        return make_float3(0.f, 0.f, 0.f);
    }
};
__device__ __noinline__ float3
pivot_prices(Game g, const Node &n, u32 p, u32 i, u32 h, Partition part) {
    __shared__ PriceCache table;
    u32 q, r, s;
    subset_seats(g.c, n, p, q, r, s);
    u64 hero = mask(g.cards(p)[i]);
    extern __shared__ PackedDeck::Line live[];
    PackedDeck packed{{live, live + g.c.stride, live + 2 * g.c.stride}, {}};
    if (!packed.load(Sorted(g, n, q), 0, allowed(hero, p, q, part)) ||
        !packed.load(Sorted(g, n, r), 1, allowed(hero, p, r, part)) ||
        !packed.load(Sorted(g, n, s), 2, allowed(hero, p, s, part)))
        return {};
    float total = 0.f, mass = 0.f, upper = 0.f;
    for (int dir = 0; dir < 2; ++dir) {
        // Q is higher than R. Charge equality in just one orientation.
        bool tie = dir == 0;
        Prize pr{(const float *)(g.data + g.c.at.prices) + n.price, p, q, r, s, n.live, n.kind};
        PriceCache::Sweep acc = {};
        acc.last = -1;
        Deck deck{g, n, allowed(hero, p, r, part), allowed(hero, p, s, part), r, s};
        u32 old = NONE;
        int phase = -1;
        PayBands row = {};
        for (int pos = 0; pos < packed.count[dir]; ++pos) {
            const auto &line = packed.row[dir][pos];
            float w = line.w;
            u32 a = line.rank;
            if (a != old) {
                int relation = (h > a) + (h >= a);
                if (relation != phase) table.paytable(pr, h, a);
                table.collect(deck, packed, 1 - dir, acc, h, a, tie);
                row = table.card[min(threadIdx.x, 52u)];
                phase = relation;
                old = a;
            }
            u32 cards = line.hand;
            float3 value = table.pair(deck, row, card1(cards), card2(cards), h, a, tie);
            total = __fmaf_rn(w, value.x, total);
            mass = __fmaf_rn(w, value.y, mass);
            upper = __fmaf_rn(w, value.z, upper);
        }
        u32 tmp = q;
        q = r;
        r = tmp;
    }
    __syncthreads();
    return totals(total, mass, upper);
}

// Guard the pair subtraction over the whole disjoint partition.
// Detect contested cards *after* removing the two hero blockers.
__device__ __noinline__ u64 disputed(Game g, const Node &n, u32 p, u64 hero) {
    __shared__ float hit[3][52];
    __syncthreads();
    u32 a = threadIdx.x;
    float v[3] = {};
    if (a < 52) {
        for (u32 j = 0; j < 3; ++j) {
            u32 seat = (p + 1 + j) % 4;
            u64 adj = g.neighbors(seat, a) & ~hero;
            if (hero & (1ull << a)) adj = 0;
            float sum = 0.f;
            while (adj) {
                u32 k = g.index(seat, a, take_card(adj));
                if ((g.ranks(n, seat)[k] & BLOCKED) != BLOCKED) sum += g.reach(n, seat)[k];
            }
            hit[j][a] = sum;
            v[j] = sum * .5f;
        }
    }
    float3 all = totals(v[0], v[1], v[2]);
    Side x{g, 0, nullptr, hit[0]}, y{g, 0, nullptr, hit[1]}, z{g, 0, nullptr, hit[2]};
    return contested(x, y, z, all, .5f);
}
DEV bool well_scaled(float3 v, float guard) { return !v.z || v.y > guard * v.z; }

__device__ __noinline__ void reprice(Game g, const Node &n, u32 id, Step step, u32 i, u32 h) {
    u32 p = step.p;
    const Params &c = g.c;
    char *data = g.data;
    // No subtraction is needed to rule out an empty seat. In late
    // all-in lines a single surviving pocket often shares a card with
    // hero; do not start an ordered sweep for that case.
    u64 hero_cards = mask(g.cards(p)[i]);
    for (u32 j = 1; j < 4; ++j) {
        u32 seat = (p + j) % 4;
        bool any = false;
        FOR_HAND(k, c.nh[seat]) {
            any |= g.reach(n, seat)[k] && g.ranks(n, seat)[k] != NONE &&
                   !(mask(g.cards(seat)[k]) & hero_cards);
        }
        if (!__syncthreads_or(any)) {
            publish(g, id, step, 0.f);
            return;
        }
    }
    float3 fast = pivot_prices(g, n, p, i, h, {0, 0});
    if (well_scaled(fast, SWEEP_GUARD)) {
        publish(g, id, step, fast.x);
        return;
    }
    u64 bit = disputed(g, n, p, mask(g.cards(p)[i]));
    if (bit) {
        bool ok = true;
        float value = 0.f;
        for (u32 k = 0; k < 3; ++k) {
            float3 v = pivot_prices(g, n, p, i, h, {bit, k});
            if (!well_scaled(v, SWEEP_GUARD)) {
                ok = false;
                break;
            }
            value += v.x;
        }
        if (ok) {
            publish(g, id, step, value);
            return;
        }
    }
    u32 q = (p + 1) % 4, r = (p + 2) % 4, s = (p + 3) % 4;
    if (c.nh[q] > c.nh[r]) {
        u32 tmp = q;
        q = r;
        r = tmp;
    }
    if (c.nh[q] > c.nh[s]) {
        u32 tmp = q;
        q = s;
        s = tmp;
    }
    Prize price{(const float *)(data + c.at.prices) + n.price, p, q, r, s, n.live, n.kind};
    Sorted left(g, n, r), right(g, n, s);
    u64 hero = mask(g.cards(p)[i]);
    float total = 0.f;
    FOR_HAND(j, c.nh[q]) {
        u32 rank = g.ranks(n, q)[j] & BLOCKED;
        u64 m = mask(g.cards(q)[j]);
        float w = g.reach(n, q)[j];
        if (rank == BLOCKED || !w || (m & hero)) continue;
        bool rare = false;
        float value = ordered_pair(g, price, left, right, hero | m, h, rank, 2048, rare);
        if (rare) {
            value = 0.f;
            int lo = 128, hi = -149;
            for (int k = 0; k < right.len; ++k) {
                float x = right.w(right.order[k], hero | m);
                if (!x) continue;
                int e = 0;
                frexpf(x, &e);
                lo = min(lo, e - 24);
                hi = max(hi, e);
            }
            for (int top = hi; top > lo; top -= 12) {
                value += ordered_pair(g, price, left, right, hero | m, h, rank, top - 12, rare);
            }
        }
        total += w * value;
    }
    publish(g, id, step, sum_block(total));
}

extern "C" __global__ void __launch_bounds__(64, 2)
    mw4_prizes(char *data, PARAM c, Step step, u32 start) {
    Game g{data, c};
    u32 id = ((const u32 *)(data + c.at.work))[start + blockIdx.y];
    const Node &n = g.node(id);
    // A batched pot has only a few partials. Have adjacent lanes
    // collect adjacent hands, repricing only ill-conditioned rows.
    if (n.kind == WINNERS && c.stride <= 512) {
        __shared__ u32 pending, border;
        u32 first = step.hand + blockIdx.x * 32, p = step.p;
        if (threadIdx.x < 32) {
            u32 u = first + threadIdx.x;
            bool need = false, maybe = false;
            if (u < c.nh[p]) {
                u32 h = g.ranks(n, p)[g.mirror(n, p, u)] & BLOCKED;
                float3 z = {};
                if (h != BLOCKED && !(n.empty & ~(1u << p))) {
                    u32 count = step.pivots;
                    for (u32 j = 0; j < count; ++j) {
                        float3 v = win_partials(g)[c.stride * ((u64)blockIdx.y * count + j) + u];
                        z.x += v.x;
                        z.y += v.y;
                        z.z += v.z;
                    }
                    need = !well_scaled(z, PRICE_GUARD);
                    maybe = !need && !well_scaled(z, SWEEP_GUARD);
                }
                g.row(id)[u] = z.x;
                if (step.mode) g.row(id)[c.stride + u] = z.x;
            }
            u32 todo = __ballot_sync(NONE, need);
            u32 check = __ballot_sync(NONE, maybe);
            if (!threadIdx.x) {
                pending = todo;
                border = check;
            }
        }
        __syncthreads();
        // Keep the wider guard when two ranges lean on one card.
        // Test the common ranges once for this group of 32 hands.
        // The recovery itself still excludes each hero's own cards.
        u32 work = pending;
        if (border && disputed(g, n, p, 0)) work |= border;
        for (u32 bits = work; bits; bits &= bits - 1) {
            step.hand = first + __ffs(bits) - 1;
            u32 i = g.mirror(n, p, step.hand);
            reprice(g, n, id, step, i, g.ranks(n, p)[i] & BLOCKED);
            __syncthreads();
        }
        return;
    }
    step.hand += blockIdx.x;
    if (n.empty & ~(1u << step.p)) {
        publish(g, id, step, 0.f);
        return;
    }
    u32 p = step.p, i = g.mirror(n, p, step.hand), h = g.ranks(n, p)[i] & BLOCKED;
    if (h == BLOCKED) {
        publish(g, id, step, 0.f);
        return;
    }
    if (n.count) {
        float win = 0.f, mass = 0.f, upper = 0.f;
        u32 pivots = step.pivots;
        FOR_HAND(j, pivots) {
            float3 v = win_partials(g)[c.stride * ((u64)blockIdx.y * pivots + j) + step.hand];
            win += v.x;
            mass += v.y;
            upper += v.z;
        }
        float3 y = totals(win, mass, upper);
        if (well_scaled(y, SWEEP_GUARD) || (well_scaled(y, PRICE_GUARD) && !disputed(g, n, p, 0))) {
            publish(g, id, step, y.x);
            return;
        }
    }
    reprice(g, n, id, step, i, h);
}
