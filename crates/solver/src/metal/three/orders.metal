//--- Prizes -----------------------------------------------------------------
//
// What a leaf is worth beyond the kernels above where prizes are played for,
// because it matters to the traverser which of the other two has the better
// hand (orders.rs). It is added to the values that are there.
//
// Of a pair of the opponents' hands the later one is further from the
// traverser's strength. When that is the first opponent's the pair pays `win`,
// when both tie `tie`.

template <typename V, uint L>
static void add(constant Tables& t, constant Args& g, thread const Leaves<V, L>& f, uint h, V value)
{
    for (uint k = 0; k < f.count; k++) t.values[(ulong)f.out[k] * t.hands[g.p] + h] += lane_of(value, k);
}

// What an opponent's hands weigh up to the last of each strength, by 32 lanes
// with as many hands each. The first sum is that of no hand.
template <typename V>
static void up_to_strengths(device const uint* walk, uint part, uint lane, uint spare, threadgroup const V* of, threadgroup V* to)
{
    V s = 0.f;
    uint low = spare, high = 0;
    for (uint i = lane * part; i < (lane + 1) * part; i++) {
        const uint u = walk[i], so_far = u >> 16, end = so_far ? so_far : spare;
        s += of[u & 0xffff];
        to[end] = s;
        low = min(low, end);
        high = so_far ? end + 1 : high;
    }
    s = simd_prefix_exclusive_sum(s);
    for (uint i = low; i < high; i++) to[i] += s;
    if (lane == 0) to[0] = 0.f;
}

// ALL: the traverser has folded, so every pair counts. Else those beyond the
// traverser's strength on one side.
template <bool ALL, typename V, uint L>
static void in_order(constant Tables& t, constant Args& g, uint tid, uint tn, uint sg, uint sgs, uint lane,
    threadgroup V* m, thread const Leaves<V, L>& f)
{
    const uint y_at = t.hands[other(g.p, 0)] + 1, hands = y_at + t.hands[other(g.p, 1)] + 1, cards = t.cards;
    const uint strengths = t.order_room[g.p][1], spare = strengths - 1;
    device const uint* at = t.order_at + ((f.table * 3 + g.p) * 2 + g.side) * 16;
    const V win = f.pay[0], tie = f.pay[1];
    threadgroup V* x = m; // both opponents' hands, one after the other
    threadgroup V* upto = x + hands;
    threadgroup V* first = upto + t.order_room[g.p][0]; // by strength
    threadgroup V* second = first + strengths;
    threadgroup V* paid = second + strengths; // by hand
    threadgroup V* by_card = paid + hands; // ALL: by card, else by slot
    threadgroup V* part = by_card + cards; // ALL: one a simdgroup
    threadgroup V* tails = by_card + t.order_room[g.p][2]; // else by strength
    const uint of_first = at[14], of_second = at[15];

    add_up(t.order_rows + at[0] * 128, at[1], sg, sgs, lane, x, upto);
    if (sg == 0) up_to_strengths(t.order_walk + at[2], at[4], lane, spare, x, first);
    if (sg == sgs - 1) up_to_strengths(t.order_walk + at[3], at[5], lane, spare, x, second);
    BARRIER;

    // what each of their hands wins against all of the other's that go with it
    device const ushort4* on = t.order_hands + at[6] * 2;
    for (uint i = tid; i < hands; i += tn) {
        const ushort4 u = on[2 * i], e = on[2 * i + 1];
        const bool leads = (i < y_at) == (g.side == 0); // of the one whose later hand wins
        threadgroup const V* sums = leads ? second : first;
        const uint k = e.z & 0x7fff;
        const V same = x[e.w];
        const V before = sums[k] - upto[u.x] - upto[u.z];
        const V tied = sums[k + (e.z >> 15)] - upto[u.y] - upto[u.w] + same - before;
        const V all = sums[leads ? of_second : of_first] - upto[e.x] - upto[e.y] + same;
        paid[i] = x[i] * (win * select(all - before - tied, before, leads) + tie * tied);
    }
    BARRIER;

    // the pairs beyond a strength that have a card
    device const uint4* holdings = t.order_holdings + at[10];
    device const ushort4* held = t.order_cards + at[7] * 2;
    device const uint* ranks = t.order_ranks + at[8];
    V all = 0.f;
    if (ALL) {
        for (uint c = tid; c < cards; c += tn) {
            const uint fours = (held[2 * c + 1].z + 3u) / 4;
            V a = 0.f, b = 0.f;
            for (uint i = 0; i < fours; i++) {
                const uint4 h = holdings[c * 12 + i], ix = h & 4095, iy = h >> 12 & 4095;
                a += paid[ix.x] + paid[ix.y] + paid[ix.z] + paid[ix.w];
                b += paid[iy.x] + paid[iy.y] + paid[iy.z] + paid[iy.w];
            }
            by_card[c] = a + b;
            all += a;
        }
        all = simd_sum(all);
        if (lane == 0) part[sg] = all;
    } else {
        if (sg == sgs - 1) up_to_strengths(t.order_walk + at[3], at[5], lane, spare, paid, tails);
        for (uint i = tid; i < at[12]; i += tn) {
            const uint slot = t.order_slots[at[11] + i], c = slot & 63, from = slot >> 16 & 63;
            device const uint* rank = ranks + (slot >> 6 & 1023) * cards;
            const uint fours = (held[2 * c + 1].z + 3u) / 4;
            V sum = 0.f;
            for (uint j = from / 4; j < fours; j++) {
                const uint4 h = holdings[c * 12 + j], ix = h & 4095, iy = h >> 12 & 4095, d = h >> 24;
                const float4 in = select(float4(0.f), float4(1.f), j * 4 + uint4(0, 1, 2, 3) >= from);
                // (less the second's hands before the strength: they pay otherwise)
#define TAIL(k)                                                                           \
                sum += in[k] * (paid[ix[k]] + paid[iy[k]]                                 \
                    + win * x[ix[k]] * upto[held[2 * d[k]].y + (rank[d[k]] >> 16 & 255)]);
                TAIL(0) TAIL(1) TAIL(2) TAIL(3)
            }
            const ushort4 of = held[2 * c];
            const V beyond = upto[of.x + of.z] - upto[of.x + (rank[c] & 255)];
            by_card[i] = sum - win * beyond * (second[slot >> 22] - upto[of.y + (rank[c] >> 16 & 255)]);
        }
    }
    BARRIER;

    if (ALL) {
        all = 0.f;
        for (uint i = 0; i < card_groups(t, sgs); i++) all += part[i];
        all *= 0.5f; // every hand has two cards
    }
    device const uint4* mine = t.mine[g.p] + t.river_mirror[f.table] * t.hands[g.p];
    device const uint2* mine_on = t.order_mine + at[13];
    device const uint4* crossed = t.crossed[g.p];
    device const uchar* ahead = t.order_ahead[ALL ? 2 : g.side][g.p] + f.table * t.pairs[g.p];
    device const ushort* steps = t.order_steps + at[9];
    for (uint i = tid; i < t.hands[g.p]; i += tn) {
        const Mine h(mine[i]);
        uint a = h.a, b = h.b, step, count, k0;
        V sum;
        bool there = true;
        if (ALL) {
            const ushort4 sa = held[2 * a + 1], sb = held[2 * b + 1];
            const bool turn = sb.y < sa.y;
            step = turn ? sb.x : sa.x;
            count = turn ? sb.y : sa.y;
            a = turn ? h.b : h.a;
            b = turn ? h.a : h.b;
            k0 = 0;
            // Pairs in which one hand is the traverser's own two cards have been
            // taken off twice, and the steps below count them as well, against
            // hands that share a card.
            const uint ix = h.same_x, iy = y_at + h.same_y;
            const uint ex = on[2 * ix + 1].z, ey = on[2 * iy + 1].z;
            const uint kx = ex & 0x7fff, ky = ey & 0x7fff;
            const V bx = second[kx], tx = second[kx + (ex >> 15)] - bx;
            const V by = first[ky], ty = first[ky + (ey >> 15)] - by;
            sum = all - by_card[a] - by_card[b] + 2.f * (paid[ix] + paid[iy])
                - x[ix] * (win * bx + tie * tx) - x[iy] * (win * (first[of_first] - by - ty) + tie * ty);
        } else {
            const uint2 o = mine_on[i];
            const bool turn = o.x >> 30 & 1;
            there = o.x >> 31;
            step = o.y >> 20;
            count = o.x >> 24 & 63;
            a = turn ? h.b : h.a;
            b = turn ? h.a : h.b;
            k0 = o.y >> 10 & 1023;
            sum = tails[of_second] - tails[o.y & 1023] - by_card[o.x & 4095] - by_card[o.x >> 12 & 4095];
        }
        // the pairs with a in one hand and b in the other, by the strengths of a's
        const ushort4 at_a = held[2 * a], at_b = held[2 * b];
        const uint ra0 = ranks[k0 * cards + a], rb0 = ranks[k0 * cards + b];
        V xa = upto[at_a.x + (ra0 & 255)], ya = upto[at_a.y + (ra0 >> 16 & 255)];
        const V y0 = upto[at_b.y + (rb0 >> 16 & 255)], x1 = upto[at_b.x + at_b.z];
        for (uint j = step; j < step + count; j++) {
            const uint k = steps[j] * cards, ra = ranks[k + a], rb = ranks[k + b];
            const V xn = upto[at_a.x + (ra >> 8 & 255)], yn = upto[at_a.y + (ra >> 24)];
            const V xl = upto[at_b.x + (rb & 255)], xh = upto[at_b.x + (rb >> 8 & 255)];
            const V yl = upto[at_b.y + (rb >> 16 & 255)], yh = upto[at_b.y + (rb >> 24)];
            sum += (xn - xa) * (win * (yl - y0) + tie * (yh - yl)) + (yn - ya) * (win * (x1 - xh) + tie * (xh - xl));
            xa = xn;
            ya = yn;
        }
        // less those that share a third card
        for (uint j = h.pairs; j < h.pairs + h.fours; j++) {
            const uint4 two = crossed[j], ix = two & 2047, iy = y_at + (two >> 11 & 2047);
            const uint4 how = uint4(ahead[j]) >> uint4(0, 2, 4, 6);
            const float4 w = float4(how & 1), n = float4(how >> 1 & 1);
            sum -= x[ix.x] * x[iy.x] * (win * w.x + tie * n.x);
            sum -= x[ix.y] * x[iy.y] * (win * w.y + tie * n.y);
            sum -= x[ix.z] * x[iy.z] * (win * w.z + tie * n.z);
            sum -= x[ix.w] * x[iy.w] * (win * w.w + tie * n.w);
        }
        add(t, g, f, h.hand, select(V(0.f), sum, there));
    }
}

template <typename V, uint L>
kernel void side_in_order(LEAVES)
{
    Leaves<V, L> f;
    if (!begin(t, g, b, tid, tn, m, f)) return;
    BARRIER;
    in_order<false>(t, g, tid, tn, sg, sgs, lane, m, f);
}

template <typename V, uint L>
kernel void all_in_order(LEAVES)
{
    Leaves<V, L> f;
    if (!begin(t, g, b, tid, tn, m, f)) return;
    BARRIER;
    in_order<true>(t, g, tid, tn, sg, sgs, lane, m, f);
}

SIZES(side_in_order)
SIZES(all_in_order)
