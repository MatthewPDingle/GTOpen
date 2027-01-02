//--- Leaves -----------------------------------------------------------------
//
// A leaf costs far more than a decision: every hand of the traverser goes with
// the pairs of hands that share no card with it. Those pairs are
//
//   all of X times all of Y, less those that share a card,
//
// where X and Y are what both opponents hold without a card of the traverser's
// (Pairs::beside). So the kernels need sums by card, and at a showdown those
// sums at each strength of the traverser's.
//
// Memory would be the limit, so a threadgroup values L leaves and keeps their
// reaches and all sums in threadgroup memory; V is one number for each. L is
// what fits there. What a thread does next should not depend on what it reads:
// a jump costs more than some sums nobody wants, which go to a spare place.

#define BARRIER threadgroup_barrier(mem_flags::mem_threadgroup)

#define LEAVES                                                        \
    constant Tables& t [[buffer(0)]], constant Args& g [[buffer(1)]], \
    uint b [[threadgroup_position_in_grid]],                          \
    uint tid [[thread_position_in_threadgroup]],                      \
    uint tn [[threads_per_threadgroup]],                              \
    uint sg [[simdgroup_index_in_threadgroup]],                       \
    uint sgs [[simdgroups_per_threadgroup]],                          \
    uint lane [[thread_index_in_simdgroup]],                          \
    threadgroup V* m [[threadgroup(0)]]

static float lane_of(float v, uint) { return v; }
static float lane_of(float2 v, uint k) { return v[k]; }
static float lane_of(float4 v, uint k) { return v[k]; }
static void set_lane(thread float& v, uint, float to) { v = to; }
static void set_lane(thread float2& v, uint k, float to) { v[k] = to; }
static void set_lane(thread float4& v, uint k, float to) { v[k] = to; }

template <typename V, uint L>
struct Leaves {
    uint table;
    uint count;
    uint out[L];
    V pay[3];
};

// Reads the leaves of a threadgroup and starts to lay out the first opponent's
// reaches by hand in `m`, then those of the second. A hand of zero follows
// each. False where the last batch has no leaves left.
template <typename V, uint L>
static bool begin(constant Tables& t, constant Args& g, uint b, uint tid, uint tn, threadgroup V* m, thread Leaves<V, L>& f)
{
    const Batch batch = t.batches[g.p][g.start + b / (32 / L)];
    const uint first = (b % (32 / L)) * L;
    if (first >= batch.count) return false;
    f.table = batch.table;
    f.count = min(L, batch.count - first);
    uint2 rows[L];
    for (uint k = 0; k < L; k++) {
        // (a leaf too few: the last one again)
        const Leaf leaf = t.leaves[g.p][batch.first + min(first + k, batch.count - 1)];
        f.out[k] = leaf.out;
        rows[k] = uint2(leaf.reach[0], leaf.reach[1]);
        for (uint i = 0; i < 3; i++) set_lane(f.pay[i], k, leaf.pay[i]);
    }
    for (uint i = 0; i < 2; i++) {
        const uint o = other(g.p, i), hands = t.hands[o];
        for (uint h = tid; h < hands / 4; h += tn) {
            V v[4];
            for (uint k = 0; k < L; k++) {
                const float4 w = ((device const float4*)(t.reach[o] + (ulong)rows[k][i] * hands))[h];
                for (uint j = 0; j < 4; j++) set_lane(v[j], k, w[j]);
            }
            for (uint j = 0; j < 4; j++) m[h * 4 + j] = v[j];
        }
        if (tid == 0) m[hands] = V(0.f);
        m += hands + 1;
    }
    return true;
}

template <typename V, uint L>
static void put(constant Tables& t, constant Args& g, thread const Leaves<V, L>& f, uint h, V value)
{
    for (uint k = 0; k < L; k++) t.values[(ulong)f.out[k] * t.hands[g.p] + h] = lane_of(value, k);
}

// How many simdgroups are busy when each thread takes a card.
static uint card_groups(constant Tables& t, uint sgs) { return min(sgs, (t.cards + 31) / 32); }

// A hand of the traverser (`HandTables::mine`).
struct Mine {
    uint hand, a, b, fours, same_x, same_y, pairs;

    Mine(uint4 s)
        : hand(s.x & 2047), a(s.x >> 11 & 63), b(s.x >> 17 & 63), fours(s.x >> 23),
          same_x(s.y & 2047), same_y(s.y >> 11), pairs(s.z) {}
};

// Nothing is played for: the weight of all pairs times one amount.
template <typename V, uint L>
kernel void mass(LEAVES)
{
    Leaves<V, L> f;
    if (!begin(t, g, b, tid, tn, m, f)) return;
    BARRIER;
    const uint cards = t.cards;
    threadgroup V* x = m;
    threadgroup V* y = x + t.hands[other(g.p, 0)] + 1;
    threadgroup V* sx = y + t.hands[other(g.p, 1)] + 1;
    threadgroup V* sy = sx + cards;
    threadgroup V* v = sy + cards;
    threadgroup V* part = v + cards; // 3 a simdgroup

    // by card what both hold, and what does not depend on the traverser's hand
    V all_x = 0.f, all_y = 0.f, rest = 0.f;
    for (uint c = tid; c < cards; c += tn) {
        device const uint4* row = t.holders[g.p] + c * 12;
        V a = 0.f, bb = 0.f, same = 0.f;
        for (uint i = 0; i < t.holder_fours[g.p][c]; i++) {
            const uint4 h = row[i], ix = h & 2047, iy = h >> 11 & 2047;
            const V x0 = x[ix.x], x1 = x[ix.y], x2 = x[ix.z], x3 = x[ix.w];
            const V y0 = y[iy.x], y1 = y[iy.y], y2 = y[iy.z], y3 = y[iy.w];
            a += x0 + x1 + x2 + x3;
            bb += y0 + y1 + y2 + y3;
            same += x0 * y0 + x1 * y1 + x2 * y2 + x3 * y3;
        }
        sx[c] = a;
        sy[c] = bb;
        all_x += a;
        all_y += bb;
        rest += 0.5f * same - a * bb;
    }
    all_x = simd_sum(all_x);
    all_y = simd_sum(all_y);
    rest = simd_sum(rest);
    if (lane == 0) {
        part[3 * sg] = all_x;
        part[3 * sg + 1] = all_y;
        part[3 * sg + 2] = rest;
    }
    BARRIER;
    // the pairs in which one hand has the card and they share another
    for (uint c = tid; c < cards; c += tn) {
        device const uint4* row = t.holders[g.p] + c * 12;
        V sum = 0.f;
        for (uint i = 0; i < t.holder_fours[g.p][c]; i++) {
            const uint4 h = row[i], ix = h & 2047, iy = h >> 11 & 2047, d = h >> 22;
            const V x0 = x[ix.x], x1 = x[ix.y], x2 = x[ix.z], x3 = x[ix.w];
            const V y0 = y[iy.x], y1 = y[iy.y], y2 = y[iy.z], y3 = y[iy.w];
            sum += sx[d.x] * y0 + (sy[d.x] - 2.f * y0) * x0;
            sum += sx[d.y] * y1 + (sy[d.y] - 2.f * y1) * x1;
            sum += sx[d.z] * y2 + (sy[d.z] - 2.f * y2) * x2;
            sum += sx[d.w] * y3 + (sy[d.w] - 2.f * y3) * x3;
        }
        v[c] = sum;
    }
    all_x = all_y = rest = 0.f;
    for (uint i = 0; i < card_groups(t, sgs); i++) {
        all_x += part[3 * i];
        all_y += part[3 * i + 1];
        rest += part[3 * i + 2];
    }
    all_x *= 0.5f; // every hand has two cards
    all_y *= 0.5f;
    BARRIER;

    device const uint4* mine = t.mine[g.p] + f.table * t.hands[g.p];
    device const uint4* crossed = t.crossed[g.p];
    for (uint i = tid; i < t.hands[g.p]; i += tn) {
        const Mine h(mine[i]);
        V sum = 0.f;
        for (uint j = h.pairs; j < h.pairs + h.fours; j++) {
            const uint4 two = crossed[j], ix = two & 2047, iy = two >> 11 & 2047;
            sum += x[ix.x] * y[iy.x] + x[ix.y] * y[iy.y] + x[ix.z] * y[iy.z] + x[ix.w] * y[iy.w];
        }
        const V xab = x[h.same_x], yab = y[h.same_y];
        const V xa = sx[h.a] - xab, xb = sx[h.b] - xab, ya = sy[h.a] - yab, yb = sy[h.b] - yab;
        const V pairs = (all_x - xa - xb - xab) * (all_y - ya - yb - yab) + xa * ya + xb * yb + xab * yab
            + (v[h.a] + v[h.b]) + rest - sum;
        put(t, g, f, h.hand, f.pay[0] * pairs);
    }
}

// What a hand's weight changes by, from the two bits of a change (`One::rows`).
template <typename V>
static V change_of(uint how, V tie_lose, V win_tie)
{
    return float(how & 1) * tie_lose + float(how >> 1 & 1) * win_tie;
}

// A showdown against one opponent, in which the hands of the one who folded
// still block cards. The opponent's hands count as what the traverser wins or
// loses against them, which changes from each strength to the next.
template <typename V, uint L>
kernel void heads_up(LEAVES)
{
    Leaves<V, L> f;
    if (!begin(t, g, b, tid, tn, m, f)) return;
    BARRIER;
    const uint q = other(g.p, 0), r = other(g.p, 1), gone = g.side ? q : r;
    const uint x_at = 11 * g.side, y_at = 11 - x_at, cards = t.cards;
    threadgroup V* both[2] = {m, m + t.hands[q] + 1};
    threadgroup V* x = both[g.side];
    threadgroup V* y = both[1 - g.side]; // of the one who folded
    threadgroup V* sy = both[1] + t.hands[r] + 1;
    threadgroup V* part = sy + cards;
    threadgroup V* states = part + sgs;
    threadgroup V* sums = states + t.one_room[g.p][0]; // 2 a strength
    threadgroup V* slots = sums + 2 * t.one_room[g.p][1];
    const uint spare_state = t.one_room[g.p][0] - 1, spare = t.one_room[g.p][1] - 1, spare_slot = t.one_room[g.p][2] - 1;
    V all = 0.f;
    for (uint c = tid; c < cards; c += tn) {
        device const uint4* row = t.rows[gone] + c * 12;
        V sum = 0.f;
        for (uint i = 0; i < t.row_fours[gone][c]; i++) {
            const uint4 h = row[i];
            sum += y[h.x] + y[h.y] + y[h.z] + y[h.w];
        }
        sy[c] = sum;
        all += sum;
    }
    all = simd_sum(all);
    if (lane == 0) part[sg] = all;
    BARRIER;

    // By card and state what the opponent's hands count for, and by slot that
    // times what of the other's is not beside them.
    device const uint* at = t.one_at + ((f.table * 3 + g.p) * 2 + g.side) * 8;
    const V lose = f.pay[2], tie_lose = f.pay[1] - lose, win_tie = f.pay[0] - f.pay[1];
    for (uint i = sg; i < at[1]; i += sgs) {
        device const uint4* piece = t.one_rows + ((at[0] + i) * 32 + lane) * 2;
        const uint4 u0 = piece[0], u1 = piece[1];
        const V mine = sy[u0.y & 63];
        V s = 0.f, e = 0.f, whole = 0.f, whole_e = 0.f;
#define READ(k, u)                                                                        \
        const V x##k = x[u & 2047], beside##k = mine + sy[u >> 22 & 63] - 2.f * y[u >> 11 & 2047];
#define ADD(k, u)                                                                         \
        const uint how##k = u >> 28 & 3;                                                  \
        const V change##k = x##k * change_of(how##k, tie_lose, win_tie);                  \
        const V once##k = x##k * float(how##k != 2);                                      \
        s += change##k;                                                                   \
        e += change##k * beside##k;                                                       \
        whole += once##k;                                                                 \
        whole_e += once##k * beside##k;                                                   \
        const V s##k = s, e##k = e;
        READ(0, u0.z) READ(1, u0.w) READ(2, u1.x) READ(3, u1.y) READ(4, u1.z) READ(5, u1.w)
        ADD(0, u0.z) ADD(1, u0.w) ADD(2, u1.x) ADD(3, u1.y) ADD(4, u1.z) ADD(5, u1.w)
        // from the lanes before that have the same card; all hands beat the
        // traverser's to begin with
        const ushort first = u0.y >> 6 & 31, last = u0.y >> 11 & 31;
        const V p = simd_prefix_exclusive_sum(s), pe = simd_prefix_exclusive_sum(e);
        const V w = simd_prefix_inclusive_sum(whole), we = simd_prefix_inclusive_sum(whole_e);
        s = p - simd_shuffle(p, first) + lose * (simd_shuffle(w, last) - simd_shuffle(w - whole, first));
        e = pe - simd_shuffle(pe, first) + lose * (simd_shuffle(we, last) - simd_shuffle(we - whole_e, first));
        uint state = u0.x & 0xffff, slot = u0.x >> 16;
#define WRITE(k, u)                                                                       \
        {                                                                                 \
            const uint to_state = u >> 30 & 1, to_slot = u >> 31;                         \
            states[to_state ? state : spare_state] = s + s##k;                            \
            slots[to_slot ? slot : spare_slot] = e + e##k;                                \
            state += to_state;                                                            \
            slot += to_slot;                                                              \
        }
        WRITE(0, u0.z) WRITE(1, u0.w) WRITE(2, u1.x) WRITE(3, u1.y) WRITE(4, u1.z) WRITE(5, u1.w)
    }
    if (sg == sgs - 1) {
        // the same by strength for all cards together
        device const uint4* walk = (device const uint4*)(t.one_walk + at[2] + lane * at[3]);
        V s = 0.f, e = 0.f, whole = 0.f, whole_e = 0.f;
        uint low = spare, high = 0;
#define STEP(k, u, c)                                                                     \
        const V x##k = x[u & 2047], beside##k = sy[c & 63] + sy[c >> 6 & 63] - y[u >> 11 & 2047];
#define TAKE(k, u, c)                                                                     \
        {                                                                                 \
            const uint how = u >> 22 & 3, on = c >> 31, to = on ? c >> 12 & 1023 : spare; \
            const V change = x##k * change_of(how, tie_lose, win_tie), once = x##k * float(how != 2); \
            s += change;                                                                  \
            e += change * beside##k;                                                      \
            whole += once;                                                                \
            whole_e += once * beside##k;                                                  \
            sums[2 * to] = s;                                                             \
            sums[2 * to + 1] = e;                                                         \
            low = min(low, to);                                                           \
            high = on ? to + 1 : high;                                                    \
        }
        for (uint i = 0; i < at[3] / 2; i += 2) {
            const uint4 u0 = walk[i], u1 = walk[i + 1];
            STEP(0, u0.x, u0.y) STEP(1, u0.z, u0.w) STEP(2, u1.x, u1.y) STEP(3, u1.z, u1.w)
            TAKE(0, u0.x, u0.y) TAKE(1, u0.z, u0.w) TAKE(2, u1.x, u1.y) TAKE(3, u1.z, u1.w)
        }
        s = simd_prefix_exclusive_sum(s) + lose * simd_sum(whole);
        e = simd_prefix_exclusive_sum(e) + lose * simd_sum(whole_e);
        for (uint i = low; i < high; i++) {
            sums[2 * i] += s;
            sums[2 * i + 1] += e;
        }
    }
    BARRIER;

    // of the hands the other one folded, those with a card of the traverser's
    for (uint i = tid; i < at[5]; i += tn) {
        const uint2 slot = t.one_slots[at[4] + i];
        device const uint4* row = t.one_lists + at[6] + (slot.x & 0xfffff);
        V sum = slots[slot.y];
        for (uint j = 0; j < slot.x >> 20; j++) {
            const uint4 h = row[j], iy = h & 2047, s = h >> 11;
            sum += y[iy.x] * states[s.x] + y[iy.y] * states[s.y] + y[iy.z] * states[s.z] + y[iy.w] * states[s.w];
        }
        slots[slot.y] = sum;
    }
    all = 0.f;
    for (uint i = 0; i < card_groups(t, sgs); i++) all += part[i];
    all *= 0.5f; // every hand has two cards
    BARRIER;

    device const uint4* mine = t.mine[g.p] + t.river_mirror[f.table] * t.hands[g.p];
    device const uint2* on = t.one_hands + at[7];
    device const uint4* crossed = t.crossed[g.p];
    device const ushort* relations = t.relations[g.p] + f.table * t.pairs[g.p];
    for (uint i = tid; i < t.hands[g.p]; i += tn) {
        const Mine h(mine[i]);
        const uint2 o = on[i];
        const uint strength = o.x >> 26 | (o.y >> 24) << 6, k = min(strength, spare);
        V sum = 0.f;
        for (uint j = h.pairs; j < h.pairs + h.fours; j++) {
            const uint4 two = crossed[j], ix = two >> x_at & 2047, iy = two >> y_at & 2047;
            const uint4 how = uint4(relations[j]) >> (uint4(0, 4, 8, 12) + 2 * g.side);
            sum += x[ix.x] * y[iy.x] * (lose + change_of(how.x, tie_lose, win_tie));
            sum += x[ix.y] * y[iy.y] * (lose + change_of(how.y, tie_lose, win_tie));
            sum += x[ix.z] * y[iy.z] * (lose + change_of(how.z, tie_lose, win_tie));
            sum += x[ix.w] * y[iy.w] * (lose + change_of(how.w, tie_lose, win_tie));
        }
        const uint same_x = g.side ? h.same_y : h.same_x, same_y = g.side ? h.same_x : h.same_y;
        const V xab = f.pay[1] * x[same_x], yab = y[same_y]; // the same two cards tie
        const V ya = sy[h.a], yb = sy[h.b], sab = states[o.x & 8191] + states[o.x >> 13 & 8191];
        const V value = (all - ya - yb + yab) * (sums[2 * k] - sab + xab) - sums[2 * k + 1]
            + (slots[o.y & 4095] + slots[o.y >> 12 & 4095] - sum) - yab * sab - xab * (ya + yb - 3.f * yab);
        put(t, g, f, h.hand, select(value, V(0.f), strength == 1023));
    }
}

// The weight of an opponent's hands with a card, up to each of them in the order
// of the table (`ByCard`).
template <typename V>
static void add_up(device const ushort4* rows, uint count, uint sg, uint sgs, uint lane, threadgroup const V* x, threadgroup V* upto)
{
    for (uint i = sg; i < count; i += sgs) {
        device const ushort4* piece = rows + (i * 32 + lane) * 4;
        const ushort4 u0 = piece[0], u1 = piece[1], u2 = piece[2], u3 = piece[3];
        const V s0 = x[u0.z], s1 = s0 + x[u0.w], s2 = s1 + x[u1.x], s3 = s2 + x[u1.y], s4 = s3 + x[u1.z],
                s5 = s4 + x[u1.w], s6 = s5 + x[u2.x], s7 = s6 + x[u2.y], s8 = s7 + x[u2.z], s9 = s8 + x[u2.w],
                s10 = s9 + x[u3.x], s11 = s10 + x[u3.y], s12 = s11 + x[u3.z], s13 = s12 + x[u3.w];
        V p = simd_prefix_exclusive_sum(s13);
        p -= simd_shuffle(p, ushort(u0.y & 255));
        const uint to = u0.x, last = to + (u0.y >> 8) - 1;
        upto[to] = p + s0;
        upto[min(to + 1, last)] = p + s1;
        upto[min(to + 2, last)] = p + s2;
        upto[min(to + 3, last)] = p + s3;
        upto[min(to + 4, last)] = p + s4;
        upto[min(to + 5, last)] = p + s5;
        upto[min(to + 6, last)] = p + s6;
        upto[min(to + 7, last)] = p + s7;
        upto[min(to + 8, last)] = p + s8;
        upto[min(to + 9, last)] = p + s9;
        upto[min(to + 10, last)] = p + s10;
        upto[min(to + 11, last)] = p + s11;
        upto[min(to + 12, last)] = p + s12;
        upto[min(to + 13, last)] = p + s13;
    }
}

// What a showdown of all three pays beyond what is paid in any case. An
// opponent's hands are given as three weights: of those weaker than the
// traverser's, of those not stronger, and of all.
template <typename V>
struct OnePot {
    // As a share of the pot: a tie halves it, three hands that tie share it by
    // thirds.
    V operator()(V a, V b, V, V c, V d, V) const { return (a * (2.f * c + d) + b * (c + 2.f * d)) * (1.f / 6.f); }
};

template <typename V>
struct Table {
    V c[9]; // (the last is what is paid in any case)

    V operator()(V a, V b, V all, V x, V y, V z) const
    {
        return a * (c[0] * x + c[1] * y + c[2] * z) + b * (c[3] * x + c[4] * y + c[5] * z) + all * (c[6] * x + c[7] * y);
    }
};

// Everyone shows down.
template <bool TABLE, typename V, uint L, typename W>
static void three(constant Tables& t, constant Args& g, uint tid, uint tn, uint sg, uint sgs, uint lane,
    threadgroup V* m, thread const Leaves<V, L>& f, V base, V pot, thread const W& won)
{
    const uint nq = t.hands[other(g.p, 0)], nr = t.hands[other(g.p, 1)], cards = t.cards;
    const uint river = f.table * 3 + g.p, spare = t.two_room[g.p][1] - 1, first_y = nq + 1;
    device const uint* at = t.two_at + river * 12;
    threadgroup V* x = m; // both opponents' hands, one after the other
    threadgroup V* upto = x + first_y + nr + 1;
    threadgroup V* by = upto + t.two_room[g.p][0]; // 5 a strength
    threadgroup V* same = by + 5 * (spare + 1);
    threadgroup V* slots = same + spare + 1;
    threadgroup V* part = slots + t.two_room[g.p][2]; // 6 a simdgroup

    add_up(t.two_rows + at[0] * 128, at[1], sg, sgs, lane, x, upto);
    BARRIER;

    // By strength: both opponents' weights, and what is paid with the pairs of
    // theirs that share a card (less for those, more where it is the same hand
    // of two cards). `share` entries a lane, the last simdgroup does the latter.
    device const ushort4* places = t.two_places + at[2];
    device const ushort4* above = places + at[3] * cards;
    V xl = 0.f, xq = 0.f, yl = 0.f, yq = 0.f, rest = 0.f, plain = 0.f;
    uint low = spare, high = 0;
    const bool pairs_too = sg == sgs - 1;
    if (!pairs_too) {
        const uint lanes = (sgs - 1) * 32, share = (at[5] + lanes - 1) / lanes;
        for (uint i = min(tid * share, at[5]); i < min((tid + 1) * share, at[5]); i++) {
            const uint4 u = t.two_moves[at[4] + i], lo = u & 8191, hi = u >> 13 & 8191;
            const V a0 = upto[lo.x], b0 = upto[hi.x], c0 = upto[lo.y], d0 = upto[hi.y];
            const V a1 = upto[lo.z], b1 = upto[hi.z], c1 = upto[lo.w], d1 = upto[hi.w];
            V ax = 0.f, ay = 0.f;
            if (TABLE) {
                const ushort4 all = above[u.x >> 26];
                ax = upto[all.x];
                ay = upto[all.z];
            }
            xl += a1 - a0;
            xq += b1 - b0;
            yl += c1 - c0;
            yq += d1 - d0;
            rest += won(a0, b0, ax, c0, d0, ay) - won(a1, b1, ax, c1, d1, ay);
            const uint done = u.z >> 26 | (u.w >> 26) << 6, to = min(done, spare);
            threadgroup V* s = by + 5 * to;
            s[0] = xl;
            s[1] = xq;
            s[2] = yl;
            s[3] = yq;
            s[4] = rest;
            low = min(low, to);
            high = done < spare ? to + 1 : high;
        }
        const V p0 = simd_prefix_exclusive_sum(xl), p1 = simd_prefix_exclusive_sum(xq), p2 = simd_prefix_exclusive_sum(yl),
                p3 = simd_prefix_exclusive_sum(yq), p4 = simd_prefix_exclusive_sum(rest);
        if (lane == 31) {
            threadgroup V* s = part + 6 * sg;
            s[0] = p0 + xl;
            s[1] = p1 + xq;
            s[2] = p2 + yl;
            s[3] = p3 + yq;
            s[4] = p4 + rest;
        }
        xl = p0;
        xq = p1;
        yl = p2;
        yq = p3;
        rest = p4;
    } else {
        const V o = 0.f, i1 = 1.f, tied = won(o, i1, i1, o, i1, i1), beaten = won(i1, i1, i1, i1, i1, i1);
        const uint share = (at[7] + 31) / 32;
        V s = 0.f;
        for (uint i = min(lane * share, at[7]); i < min((lane + 1) * share, at[7]); i++) {
            const uint2 u = t.two_same[at[6] + i];
            const uint how = u.x >> 22 & 3, to = min(u.y, spare);
            const V two = x[u.x & 2047] * x[first_y + (u.x >> 11 & 2047)];
            s += two * change_of(how, tied, beaten - tied);
            if (TABLE) plain += two * float(how != 2);
            same[to] = s;
            low = min(low, to);
            high = u.y < spare ? to + 1 : high;
        }
        s = simd_prefix_exclusive_sum(s);
        for (uint i = low; i < high; i++) same[i] += s;
        low = spare;
        high = 0;
    }
    if (TABLE) {
        for (uint c = tid; c < cards; c += tn) plain -= upto[above[c].x] * upto[above[c].z];
        plain = simd_sum(plain);
        if (lane == 0) part[6 * sg + 5] = plain;
    }

    // by slot, the pairs in which one hand has the card and they share another
    for (uint i = tid; i < at[9]; i += tn) {
        const uint slot = t.two_slots[at[8] + i], c = slot & 63, strength = slot >> 6 & 1023;
        const uint weaker = slot >> 16 & 63, tied = slot >> 22;
        device const uint4* row = t.two_holdings + at[11] + c * 12;
        device const ushort4* on = places + strength * cards;
        const uint fours = TABLE ? t.holder_fours[g.p][c] : (tied + 3) / 4;
        V sum = 0.f;
        for (uint j = 0; j < fours; j++) {
            const uint4 h = row[j], ix = h & 2047, iy = first_y + (h >> 11 & 2047), d = h >> 22;
            const uint4 k = j * 4 + uint4(0, 1, 2, 3);
            const float4 lo = select(float4(0.f), float4(1.f), k < weaker), hi = select(float4(0.f), float4(1.f), k < tied);
            const ushort4 p0 = on[d.x], p1 = on[d.y], p2 = on[d.z], p3 = on[d.w];
#define PAIRS(k, i, p)                                                                    \
            {                                                                             \
                const V xh = x[ix[i]], yh = x[iy[i]];                                     \
                const V a = upto[p.x], b_ = upto[p.y], c_ = upto[p.z], d_ = upto[p.w];    \
                if (TABLE) {                                                              \
                    const ushort4 all = above[d[i]];                                      \
                    const V w = lo[i], n = hi[i], one = 1.f;                              \
                    const V paid = xh * won(w, n, one, c_, d_, upto[all.z])               \
                        + yh * won(a, b_, upto[all.x], w, n, one) - 2.f * xh * yh * won(w, n, one, w, n, one); \
                    sum += select(paid, xh * d_ + yh * b_ - 2.f * xh * yh, strength == at[3]); \
                } else {                                                                  \
                    const float u = (2.f * lo[i] + hi[i]) * (1.f / 6.f), v = (lo[i] + 2.f * hi[i]) * (1.f / 6.f); \
                    sum += xh * (u * c_ + v * d_) + yh * (u * a + v * b_) - 2.f * (lo[i] * u + hi[i] * v) * xh * yh; \
                }                                                                         \
            }
            PAIRS(k, 0, p0) PAIRS(k, 1, p1) PAIRS(k, 2, p2) PAIRS(k, 3, p3)
        }
        slots[i] = sum;
    }
    BARRIER;
    // what the simdgroups before have
    if (!pairs_too) {
        for (uint i = 0; i < sg; i++) {
            threadgroup V* s = part + 6 * i;
            xl += s[0];
            xq += s[1];
            yl += s[2];
            yq += s[3];
            rest += s[4];
        }
    }
    for (uint i = low; i < high; i++) {
        threadgroup V* s = by + 5 * i;
        s[0] = 0.5f * (s[0] + xl); // every hand has two cards
        s[1] = 0.5f * (s[1] + xq);
        s[2] = 0.5f * (s[2] + yl);
        s[3] = 0.5f * (s[3] + yq);
        s[4] += rest + same[i];
    }
    if (TABLE) {
        plain = 0.f;
        for (uint i = 0; i < sgs; i++) plain += part[6 * i + 5];
    }
    BARRIER;

    device const uint4* mine = t.mine[g.p] + t.river_mirror[f.table] * t.hands[g.p];
    device const uint2* on = t.two_hands + at[10];
    device const uint4* crossed = t.crossed[g.p];
    device const ushort* relations = t.relations[g.p] + f.table * t.pairs[g.p];
    const V all_x = by[5 * at[3]], all_y = by[5 * at[3] + 2];
    if (!TABLE) plain = by[5 * at[3] + 4];
    for (uint i = tid; i < t.hands[g.p]; i += tn) {
        const Mine h(mine[i]);
        const uint2 o = on[i];
        const uint strength = o.x >> 24 | (o.y >> 24) << 8, k = min(strength, at[3]);
        V sum = 0.f;
        for (uint j = h.pairs; j < h.pairs + h.fours; j++) {
            const uint4 two = crossed[j], ix = two & 2047, iy = first_y + (two >> 11 & 2047);
            const uint4 how = uint4(relations[j]) >> uint4(0, 4, 8, 12);
            // of the first opponent's hand and the second's: is it not stronger, is it weaker
            const float4 n = float4(how & 1), w = float4(how >> 1 & 1), n2 = float4(how >> 2 & 1), w2 = float4(how >> 3 & 1);
            if (TABLE) {
                const V one = 1.f;
                sum += x[ix.x] * x[iy.x] * (base + won(V(w.x), V(n.x), one, V(w2.x), V(n2.x), one));
                sum += x[ix.y] * x[iy.y] * (base + won(V(w.y), V(n.y), one, V(w2.y), V(n2.y), one));
                sum += x[ix.z] * x[iy.z] * (base + won(V(w.z), V(n.z), one, V(w2.z), V(n2.z), one));
                sum += x[ix.w] * x[iy.w] * (base + won(V(w.w), V(n.w), one, V(w2.w), V(n2.w), one));
            } else {
                const float4 share = (w * (2.f * w2 + n2) + n * (w2 + 2.f * n2)) * (1.f / 6.f);
                sum += x[ix.x] * x[iy.x] * (base + pot * share.x);
                sum += x[ix.y] * x[iy.y] * (base + pot * share.y);
                sum += x[ix.z] * x[iy.z] * (base + pot * share.z);
                sum += x[ix.w] * x[iy.w] * (base + pot * share.w);
            }
        }
        // both opponents' hands with either card, without the traverser's own
        const V xab = x[h.same_x], yab = x[first_y + h.same_y], o0 = 0.f;
        const ushort4 ea = above[h.a], eb = above[h.b];
        const V xa = upto[ea.x] - xab, ya = upto[ea.z] - yab, xb = upto[eb.x] - xab, yb = upto[eb.z] - yab;
        const V x0 = all_x - xa - xb - xab, y0 = all_y - ya - yb - yab;
        const V all = x0 * y0 + xa * ya + xb * yb + xab * yab + plain + slots[o.y & 4095] + slots[o.y >> 12 & 4095];
        // and those among them that the traverser's hand beats or ties
        const ushort4 pa = places[k * cards + h.a], pb = places[k * cards + h.b];
        threadgroup V* s = by + 5 * k;
        const V la = upto[pa.x], qa = upto[pa.y] - xab, ma = upto[pa.z], ra = upto[pa.w] - yab;
        const V lb = upto[pb.x], qb = upto[pb.y] - xab, mb = upto[pb.z], rb = upto[pb.w] - yab;
        const V paid = won(s[0] - la - lb, s[1] - qa - qb - xab, x0, s[2] - ma - mb, s[3] - ra - rb - yab, y0)
            + won(la, qa, xa, ma, ra, ya) + won(lb, qb, xb, mb, rb, yb) + won(o0, xab, xab, o0, yab, yab)
            + s[4] + slots[o.x & 4095] + slots[o.x >> 12 & 4095];
        put(t, g, f, h.hand, select(base * all + pot * paid - sum, V(0.f), strength == 1023));
    }
}

template <typename V, uint L>
kernel void one_pot(LEAVES)
{
    Leaves<V, L> f;
    if (!begin(t, g, b, tid, tn, m, f)) return;
    BARRIER;
    three<false>(t, g, tid, tn, sg, sgs, lane, m, f, f.pay[0], f.pay[1], OnePot<V>());
}

template <typename V, uint L>
kernel void payoff_table(LEAVES)
{
    Leaves<V, L> f;
    if (!begin(t, g, b, tid, tn, m, f)) return;
    BARRIER;
    Table<V> won;
    for (uint k = 0; k < L; k++) {
        device const float* c = t.payoffs + as_type<uint>(lane_of(f.pay[0], k)) * 9;
        for (uint i = 0; i < 9; i++) set_lane(won.c[i], k, c[i]);
    }
    three<true>(t, g, tid, tn, sg, sgs, lane, m, f, won.c[8], V(1.f), won);
}

#define SIZES(name)                                                                       \
    template [[host_name(#name "_1")]] kernel void name<float, 1>(constant Tables&, constant Args&, uint, uint, uint, uint, uint, uint, threadgroup float*); \
    template [[host_name(#name "_2")]] kernel void name<float2, 2>(constant Tables&, constant Args&, uint, uint, uint, uint, uint, uint, threadgroup float2*); \
    template [[host_name(#name "_4")]] kernel void name<float4, 4>(constant Tables&, constant Args&, uint, uint, uint, uint, uint, uint, threadgroup float4*);

SIZES(mass)
SIZES(heads_up)
SIZES(one_pot)
SIZES(payoff_table)
