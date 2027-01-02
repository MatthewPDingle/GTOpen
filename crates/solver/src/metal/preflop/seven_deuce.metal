// The seven-deuce prize for Apple GPUs: who wins the pot with 7-2 is paid by the
// others. The arithmetic is that of the processor (add_seven_deuce in
// preflop/seven_deuce.rs, where the model is); keep the two in step. Only a game
// with the prize is compiled with this file.
//
// The money goes with the winner's cards, so it comes hand by hand on top of what
// `leaves` made of a terminal: its value in chips times the chance of coming there.
// A float2 has a number for 7-2 offsuit and one for 7-2 suited (mod.rs defines
// their classes, OFFSUIT and SUITED).

struct Seven {
    uint live, payers, flop;
    float lift, learned, extra, slope;
    uint corr[3];
};

inline float2 both(device const float* x) { return float2(x[OFFSUIT], x[SUITED]); }

// How often class h and each 7-2 can be dealt together.
inline float2 beside(constant Tables& t, uint h) { return t.blockers ? both(t.deals + h * NC) : float2(1.f); }

// What is left of the range at block b beside a hand of class h, as in `chance`.
inline float left(constant Tables& t, uint b, uint h)
{
    if (!t.blockers) return t.mass[b];
    device const float* r = t.ranks + b * 13;
    const float m = t.mass[b] - r[h / 13] - r[h % 13] + t.reach[b * NC + h] / combos(h);
    return max(0.f, (1326.f / 1225.f) * m);
}

// The odds against winning at a chance, and the chance at such odds.
inline float2 odds(float2 chance) { return select(float2(INFINITY), (1.f - chance) / chance, chance > 0.f); }
inline float2 from_odds(float2 against) { return 1.f / (1.f + against); }

// The seat's own range at its reach block b. A seat with a model under the trust
// dial has two, and the block holds their mixture. g.mode: 0 no such seat, 1 the
// one who learns, 2 the player it was read as.
inline device const float* own_range(constant Tables& t, constant Args& g, uint b)
{
    if (g.mode == 0 || b < t.seats) return t.reach + b * NC;
    return (g.mode == 1 ? t.reach + t.blocks * NC : t.reads) + t.own_rows[b - t.seats] * NC;
}

// The share of the pot a hand is worth in chips, from its value v and the chance c
// of the others coming here.
inline float share_of(Leaf leaf, float v, float c) { return (v / c + leaf.cost) / leaf.chips; }

// One simdgroup for each terminal of seat g.p.
kernel void seven_deuce(constant Tables& t [[buffer(0)]],
    constant Args& g [[buffer(1)]],
    uint b [[threadgroup_position_in_grid]],
    uint lane [[thread_position_in_threadgroup]],
    threadgroup float2* against [[threadgroup(0)]])
{
    const Leaf leaf = t.leaves[g.first + b];
    const uint p = g.p, slot = leaf.slot & ~FOLDED;
    const Seven seven = t.sevens[slot - 1]; // (the first value block is the root's)
    const bool plays = seven.live >> p & 1, pays = seven.payers >> p & 1;
    device const uint* src = t.sources + leaf.node * t.seats;
    if (!(plays || pays) || dead(t, src, p)) return;
    device const float* own = own_range(t, g, src[p]);
    device float* v = t.values + slot * NC;
    const uint players = popcount(seven.live);

    // the odds against 7-2 at a showdown with each player's range
    if (players > 1) {
        for (uint a = seven.live; a; a &= a - 1) {
            const uint q = ctz(a);
            device const float* r = q == p ? own : t.reach + src[q] * NC;
            float2 won = 0.f, all = 0.f;
            for (uint j = lane; j < NC; j += 32) {
                const float2 x = r[j] * beside(t, j);
                all += x;
                won += x * t.beats[j];
            }
            const float2 x = odds(simd_sum(won) / simd_sum(all)); // (nobody there: no chance)
            if (lane == 0) against[q] = x;
        }
        threadgroup_barrier(mem_flags::mem_threadgroup);
    }

    // at a flop: what the seat's whole range is worth
    const bool flop = plays && seven.flop;
    float mean = 0.f;
    if (flop) {
        float2 sum = 0.f;
        for (uint h = lane; h < NC; h += 32) {
            const float c = chance(t, leaf.node, p, h);
            if (c > 0.f) sum += own[h] * float2(share_of(leaf, v[h], c), 1.f);
        }
        sum = simd_sum(sum);
        mean = sum.y > 0.f ? sum.x / sum.y : 1.f / (float)players;
    }

    const float payers = (float)popcount(seven.payers) - 1.f; // for each winner
    const float rest = plays ? 1.f - payers / ((float)players - 1.f) : 1.f;
    for (uint h = lane; h < NC; h += 32) {
        const float c = chance(t, leaf.node, p, h);
        if (!(c > 0.f)) continue;
        const float edge = flop ? share_of(leaf, v[h], c) - mean : 0.f;
        float won = 0.f;
        uint k = 0;
        for (uint a = seven.live; a; a &= a - 1, k++) {
            const uint q = ctz(a); // the one with 7-2
            if (q != p && !pays) continue;
            float2 sum = 0.f;
            for (uint x = seven.live & ~(1u << q); x; x &= x - 1) {
                const uint r = ctz(x);
                sum += r == p && !flop ? odds(t.beats[h]) : against[r];
            }
            const uint corr = k < 3 ? seven.corr[k] : NONE;
            const float2 learned = corr == NONE ? float2(0.f) : both(t.corrections + corr * NC);
            // the part of the prize 7-2 gains, and how much more often it wins it
            const float2 worth = clamp(from_odds(sum) + seven.lift + seven.learned * learned, 0.f, 1.f);
            const float2 more = (1.f - worth) * seven.extra;
            if (q == p) {
                won += payers * dot(t.amounts * worth, float2(uint2(h) == uint2(OFFSUIT, SUITED)));
                continue;
            }
            // Who has folded pays as often as 7-2 wins. The players it meets pay
            // what is left of its gain, less with a hand that is worth more.
            const float2 part = worth + rest * more - seven.slope * edge;
            const float2 holds = both(t.reach + src[q] * NC) * beside(t, h) / left(t, src[q], h);
            won -= dot(t.amounts * holds, part);
        }
        v[h] += c * won;
    }
}
