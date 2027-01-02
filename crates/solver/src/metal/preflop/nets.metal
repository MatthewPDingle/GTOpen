// The leaf nets for Apple GPUs: how far the pots of the flops that two and
// three players see are from the plain prices, from the ranges they have there
// under the average strategies. The processor's code is the reference
// (preflop/leaf_model.rs, leafnet.rs, leaf3.rs, leaf_icm.rs); nets.rs beside
// this file says which kernel runs when.
//
// The flops go through a net in batches, and each has a row in `rows` for every
// step: `flops` writes what a net is told, `inputs` makes a member's own inputs
// of that, `layer` runs one of its layers, and `said` turns the members' answers
// into corrections. For two players `payouts` then adds what the prizes change
// and `blocked` what blockers do.

struct Flop {
    uint ranges[3], corr;
    float weight[2], kept, low, high, pot[10];
};

// What a net is told: how often each player has each hand, for two players
// also each hand's share of the pot, and ten numbers about the pot.
inline uint told(uint players) { return (players == 2 ? 4 : 3) * NC + 10; }

// Rows are made of whole fours.
inline uint fours(uint n) { return (n + 3) & ~3u; }

// A thread for hand k of the g.mode players at each flop, one player's after
// the other's. `row` is the flop's in its batch, which starts at g.start.
#define HANDS                                                       \
    const uint players = g.mode, each = players * NC, k = i % each; \
    if (i >= g.count * each) return;                                \
    const uint e = g.first + i / each, row = e - g.start;           \
    device const Flop& flop = t.flops[e];

// Whether they all get there: nothing is said about a flop where one does not.
inline bool reached(constant Tables& t, device const Flop& flop, uint players)
{
    for (uint q = 0; q < players; q++)
        if (!(t.mass[flop.ranges[q]] > 1e-12f)) return false;
    return true;
}

// The balanced model's share of the pot for a hand of one of two players, as
// `heads_up` prices it, and how much of the other's range the hand meets: all
// of it, or what its own cards leave.
inline float2 balanced(constant Tables& t, device const Flop& flop, uint side, uint h, bool blockers)
{
    device const float* r = t.reach + flop.ranges[1 - side] * NC;
    const float weight = flop.weight[side];
    device const float* raw = t.model + h;
    device const float* rel = raw + (weight < 1.f ? 1 : 2) * NC * NC;
    float all = 0.f, eq = 0.f, placed = 0.f;
    for (uint j = 0; j < NC; j++) {
        const float x = blockers ? r[j] * t.deals[j * NC + h] : r[j];
        all += x;
        eq += x * raw[j * NC];
        placed += x * rel[j * NC];
    }
    if (!(all > 0.f)) return 0.f;
    const float blend = min(abs(weight - 1.f) / 0.08f, 1.f);
    return float2(flop.kept * ((eq + blend * (placed - eq)) / all), all);
}

// What the net is told.
kernel void flops(EACH)
{
    HANDS
    const uint side = k / NC, h = k % NC, known = told(players);
    device float* x = t.rows + row * fours(known);
    if (k < 10) x[known - 10 + k] = flop.pot[k];
    if (!reached(t, flop, players)) { // (numbers all the same, for the layers)
        x[k] = 0.f;
        if (players == 2) x[2 * NC + k] = 0.f;
        return;
    }
    // how often, with 1 for the hand played most
    device const float* r = t.reach + flop.ranges[side] * NC;
    float most = 0.f;
    for (uint j = 0; j < NC; j++) most = max(most, r[j] / combos(j));
    const float often = r[h] / combos(h) * (1.f / most);
    // (three decimals for three players, like the ranges their net learned from)
    x[k] = players == 2 ? often : round(often * 1000.f) / 1000.f;
    if (players == 2) x[2 * NC + k] = balanced(t, flop, side, h, false).x;
}

// A member's inputs: what the net is told, counted from the mean in standard
// deviations of what the member learned from. One that was trained with them
// has more, which say how close to never each hand is played (leafnet.rs).
kernel void inputs(EACH)
{
    if (i >= g.count * g.outputs) return;
    const uint row = g.first + i / g.outputs - g.start, k = i % g.outputs;
    const uint known = told(g.mode);
    device const float* x = t.rows + row * fours(known);
    device const float* scale = t.weights + g.weights + k;
    const float v = k < known ? x[k] : exp(-clamp(x[k - known], 0.f, 1.f) / 0.02f);
    t.rows[g.to + row * g.outputs + k] = (v - scale[0]) / scale[g.outputs];
}

// One layer for ROWS flops at a time, a thread for four of its outputs. The
// biases come after the weights. Taking the inputs in fours is what makes it
// fast. g.mode: 1 = the member's last layer.
kernel void layer(EACH)
{
    const uint across = g.outputs / 4;
    if (i >= g.count * across) return;
    const uint row = (g.first + i / across) * ROWS;
    device const packed_float4* x = (device const packed_float4*)(t.rows + g.from + row * g.inputs);
    device const packed_float4* w = (device const packed_float4*)(t.weights + g.weights) + i % across;
    device packed_float4* y = (device packed_float4*)(t.rows + g.to + row * g.outputs) + i % across;
    const uint ins = g.inputs / 4;
    float4 sum[ROWS];
    for (uint r = 0; r < ROWS; r++) sum[r] = w[g.inputs * across];
    for (uint k = 0; k < ins; k++) {
        const float4 a = w[0], b = w[across], c = w[2 * across], d = w[3 * across];
        w += 4 * across;
        for (uint r = 0; r < ROWS; r++) {
            const float4 v = x[r * ins + k];
            sum[r] = sum[r] + v.x * a;
            sum[r] = sum[r] + v.y * b;
            sum[r] = sum[r] + v.z * c;
            sum[r] = sum[r] + v.w * d;
        }
    }
    for (uint r = 0; r < ROWS; r++) y[r * across] = g.mode ? sum[r] : max(sum[r], 0.f);
}

// The mean of what g.p members say, within what a hand can lose and win. Each
// has g.inputs rows for its answers.
kernel void said(EACH)
{
    HANDS
    float c = 0.f;
    if (reached(t, flop, players)) {
        float sum = 0.f;
        for (uint m = 0; m < g.p; m++) sum += t.rows[g.from + (m * g.inputs + row) * fours(each) + k];
        const float mean = sum * (1.f / (float)g.p);
        const float plain = players == 2 ? t.rows[row * fours(told(2)) + 2 * NC + k] : 0.f;
        if (isfinite(mean)) c = clamp(mean, flop.low - plain, flop.high - plain);
    }
    t.corrections[flop.corr * NC + k] = c;
}

// With blockers a pot is priced at the share against the range that the hand's
// own cards leave. The net speaks of the plain share, and flops are solved
// around those cards already: the correction counts from the plain share.
kernel void blocked(EACH)
{
    HANDS
    if (!reached(t, flop, players)) return;
    const uint side = k / NC;
    const float2 b = balanced(t, flop, side, k % NC, true);
    if (b.y / t.mass[flop.ranges[1 - side]] > 1e-9f)
        t.corrections[flop.corr * NC + k] += t.rows[row * fours(told(2)) + 2 * NC + k] - b.x;
}

#ifdef WIDTH
// ---- The payout net ----
//
// What prizes and bounties change about a flop of two players, as a share of
// the pot (leaf_icm.rs). A hand becomes POOL numbers in two layers, a range is
// their mean over its hands, and a hand with both ranges and the flop's own
// numbers goes through three layers more. The members come one after another.
//
// A threadgroup has a flop. Four lanes share a hand, each with a quarter of
// what a layer puts out: a lane with all of it would run out of registers, which
// takes several times as long. So there are 48 hands at a time, and TURNS of
// them for a range. (nets.rs defines WIDTH and POOL, the sizes of the layers.)

#define TURNS 4

// In fours: a hand's own numbers, the layers, a lane's part of them, and the
// numbers of a flop.
#define HAND 2
#define WIDE (WIDTH / 4)
#define POOLED (POOL / 4)
#define MY_WIDE (WIDE / 4)
#define MY_POOLED ((POOLED + 3) / 4)
#define TABLE 4
// What the payouts add to winning and losing, and the numbers of one player.
#define ADDS 6
#define SIDE 24

// Where the layers of a member start, in fours: each has its weights, then the
// biases.
#define HEAD (HAND + 2 * POOLED + TABLE)
#define HAND_2 ((4 * HAND + 1) * WIDE)
#define HEAD_1 (HAND_2 + (4 * WIDE + 1) * POOLED)
#define HEAD_2 (HEAD_1 + (4 * HEAD + 1) * WIDE)
#define HEAD_3 (HEAD_2 + (4 * WIDE + 1) * WIDE)
#define MEMBER (HEAD_3 + (4 * WIDE + 1) * 2)

// What the k-th four inputs of a layer add to OUT of its ACROSS fours of
// outputs. `w` starts at the weights of the first of these.
template <uint OUT, uint ACROSS>
inline void take(device const float4* w, uint k, float4 x, thread float4* out)
{
    w += 4 * k * ACROSS;
    for (uint j = 0; j < OUT; j++) {
        out[j] = out[j] + x.x * w[j];
        out[j] = out[j] + x.y * w[ACROSS + j];
        out[j] = out[j] + x.z * w[2 * ACROSS + j];
        out[j] = out[j] + x.w * w[3 * ACROSS + j];
    }
}

// The lane's part of a layer after one of WIDTH, of which each lane has its own.
template <uint OUT, uint ACROSS>
inline void dense(device const float4* w, thread const float4* x, thread float4* out)
{
    for (uint j = 0; j < OUT; j++) out[j] = w[4 * WIDE * ACROSS + j];
    for (uint k = 0; k < WIDE; k++)
        take<OUT, ACROSS>(w, k, quad_broadcast(x[k % MY_WIDE], k / MY_WIDE), out);
}

inline void positive(thread float4* x)
{
    for (uint j = 0; j < MY_WIDE; j++) x[j] = max(x[j], 0.f);
}

// A hand of a player at the flop: its share of the pot and its own numbers.
struct Hand {
    float share;
    float4 x[HAND];
};
inline Hand hand_of(constant Tables& t, device const Flop& flop, device const float* row, uint side, uint h)
{
    device const float4* cards = t.cards + 2 * h;
    const float share = t.corrections[(flop.corr + side) * NC + h] + row[(2 + side) * NC + h];
    return {share, {float4(row[side * NC + h], share - 0.5f, cards[0].xy), float4(cards[0].zw, cards[1].xy)}};
}

kernel void payouts(constant Tables& t [[buffer(0)]],
    constant Args& g [[buffer(1)]],
    uint b [[threadgroup_position_in_grid]],
    uint i [[thread_index_in_threadgroup]],
    uint part [[simdgroup_index_in_threadgroup]],
    uint lane [[thread_index_in_simdgroup]],
    uint place [[quadgroup_index_in_threadgroup]],
    uint quarter [[thread_index_in_quadgroup]])
{
    // of each simdgroup and player: the sum of its hands' numbers, and their weight
    threadgroup float4 sums[6][2][POOLED + 1];
    // of each player: what all hands share of the head's first layer
    threadgroup float4 shared[2][WIDE];

    const uint e = g.first + b;
    device const Flop& flop = t.flops[e];
    if (!reached(t, flop, 2)) return;
    device const float* row = t.rows + (e - g.start) * fours(told(2));
    device const float* stakes = t.stakes + 2 * SIDE * e;
    float sum[2 * TURNS] = {};
    for (uint m = 0; m < g.p; m++) {
        device const float4* w = (device const float4*)(t.weights + g.weights) + m * MEMBER;
        for (uint side = 0; side < 2; side++) {
            float4 total[MY_POOLED] = {};
            float all = 0.f;
            for (uint h = place; h < NC; h += 48) {
                const Hand hand = hand_of(t, flop, row, side, h);
                float4 a[MY_WIDE], c[MY_POOLED];
                device const float4* mine = w + quarter * MY_WIDE;
                for (uint j = 0; j < MY_WIDE; j++) a[j] = mine[4 * HAND * WIDE + j];
                for (uint k = 0; k < HAND; k++) take<MY_WIDE, WIDE>(mine, k, hand.x[k], a);
                positive(a);
                dense<MY_POOLED, POOLED>(w + HAND_2 + quarter * MY_POOLED, a, c);
                const float mass = hand.x[0].x * t.cards[2 * h + 1].z;
                for (uint k = 0; k < MY_POOLED; k++) total[k] += mass * c[k];
                all += mass;
            }
            for (uint k = 0; k <= POOLED; k++) {
                const float4 mine = k == POOLED ? all : total[k % MY_POOLED];
                const float4 v = simd_sum(k / MY_POOLED % 4 == quarter ? mine : 0.f);
                if (lane == 0) sums[part][side][k] = v;
            }
        }
        threadgroup_barrier(mem_flags::mem_threadgroup);
        device const float4* head = w + HEAD_1;
        if (i < 2 * WIDE) {
            const uint side = i / WIDE;
            float4 v[1] = {head[4 * HEAD * WIDE + i % WIDE]};
            for (uint k = HAND; k < HEAD; k++) {
                const uint n = k - HAND;
                float4 x;
                if (n < 2 * POOLED) { // the player's own range, then the other's
                    const uint whose = n < POOLED ? side : 1 - side;
                    float4 total = 0.f;
                    float all = 0.f;
                    for (uint q = 0; q < 6; q++) {
                        total += sums[q][whose][n % POOLED];
                        all += sums[q][whose][POOLED].x;
                    }
                    x = total / max(all, 1e-6f);
                } else {
                    device const float* table = stakes + side * SIDE + 4 * (n - 2 * POOLED);
                    x = k + 1 < HEAD ? float4(table[0], table[1], table[2], table[3]) : float4(table[0], 0.f, 0.f, 0.f);
                }
                take<1, WIDE>(head + i % WIDE, k, x, v);
            }
            shared[side][i % WIDE] = v[0];
        }
        threadgroup_barrier(mem_flags::mem_threadgroup);
        for (uint n = 0; n < 2 * TURNS; n++) {
            const uint side = n / TURNS, h = place + n % TURNS * 48;
            if (h >= NC) continue;
            const Hand hand = hand_of(t, flop, row, side, h);
            float4 a[MY_WIDE], c[MY_WIDE], out[2] = {};
            for (uint j = 0; j < MY_WIDE; j++) a[j] = shared[side][quarter * MY_WIDE + j];
            for (uint k = 0; k < HAND; k++) take<MY_WIDE, WIDE>(head + quarter * MY_WIDE, k, hand.x[k], a);
            positive(a);
            dense<MY_WIDE, WIDE>(w + HEAD_2 + quarter * MY_WIDE, a, c);
            positive(c);
            for (uint k = 0; k < MY_WIDE; k++) take<2, 2>(w + HEAD_3, quarter * MY_WIDE + k, c[k], out);
            for (uint j = 0; j < 2; j++) out[j] = quad_sum(out[j]) + w[HEAD_3 + 4 * WIDE * 2 + j];
            // the parts of what the payouts add, and how the chance of an all-in moves
            device const float* adds = stakes + side * SIDE + 13;
            device const float* rest = adds + ADDS;
            const float all_in = rest[4], gap = rest[0] + rest[1] * hand.share;
            for (uint k = 0; k < ADDS; k++) sum[n] += out[k / 4][k % 4] * adds[k];
            const float logit = log(all_in / (1.f - all_in));
            sum[n] += (1.f / (1.f + exp(-(logit + out[1].z))) - all_in) * gap;
        }
    }
    if (quarter) return;
    for (uint n = 0; n < 2 * TURNS; n++) {
        const uint side = n / TURNS, h = place + n % TURNS * 48;
        if (h >= NC) continue;
        // money as a share of the pot (PayoutFlop::in_share)
        device const float* rest = stakes + side * SIDE + 13 + ADDS;
        device float& c = t.corrections[(flop.corr + side) * NC + h];
        const float share = c + row[(2 + side) * NC + h];
        const float all_in = rest[4], more = sum[n] * (1.f / (float)g.p);
        const float slope = 1.f + all_in * rest[1];
        const float worth = share + all_in * (rest[0] + rest[1] * share);
        if (slope > 1e-6f && isfinite(more))
            c += clamp(more, min(rest[2] - worth, 0.f), max(rest[3] - worth, 0.f)) / slope;
    }
}
#endif
