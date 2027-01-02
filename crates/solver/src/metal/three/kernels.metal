// Vector CFR kernels for three players. What they work out is that of
// multiway/solver.rs, multiway/eval.rs and multiway/pairs.rs; how a tree
// becomes lists of work stands in plan.rs, the tables of hands in hands.rs and
// showdowns.rs. The kernels for leaves are in leaves.metal and orders.metal,
// which follow this file.

#include <metal_stdlib>
using namespace metal;

#define NONE 0xFFFFFFFFu

// Field for field as in plan.rs.
struct Act {
    uint from, to; // rows of the player's reaches: here, after the first action
    uint out, kids; // rows of values
    uint actions;
    uint lock; // where the fixed strategy starts
    ulong data; // where regrets and sums start
};
struct Sum {
    uint out, kids, actions;
};
struct Fall {
    uint from, to, card;
};
struct Deal {
    uint out, kids, table, mirror;
    float share;
};
struct Leaf {
    uint out;
    uint reach[2]; // rows of both opponents' reaches
    float pay[3];
};
struct Batch {
    uint first, count, table;
};

// Field for field as in mod.rs.
struct Tables {
    // by player (hands.rs)
    device const ushort* of[3];
    device const uint4* rows[3];
    device const uint* row_fours[3];
    device const ushort* swaps[3];
    device const float* weights[3];
    // by traverser
    device const uint4* holders[3];
    device const uint* holder_fours[3];
    device const uint4* mine[3];
    device const uint4* crossed[3];
    device const ushort* relations[3];
    device const ushort* firsts[3];
    // by river (showdowns.rs)
    device const uint* river_mirror;
    device const uint* one_at;
    device const uint4* one_rows;
    device const uint2* one_walk;
    device const uint2* one_slots;
    device const uint4* one_lists;
    device const uint2* one_hands;
    device const uint* two_at;
    device const ushort4* two_rows;
    device const ushort4* two_places;
    device const uint4* two_moves;
    device const uint2* two_same;
    device const uint* two_slots;
    device const uint2* two_hands;
    device const uint4* two_holdings;
    // by river, traverser and side (orders.rs)
    device const uint* order_at;
    device const ushort4* order_rows;
    device const uint* order_walk;
    device const ushort4* order_hands;
    device const ushort4* order_cards;
    device const uint* order_ranks;
    device const ushort* order_steps;
    device const uint4* order_holdings;
    device const uint* order_slots;
    device const uint2* order_mine;
    device const uchar* order_ahead[3][3]; // by what counts and traverser
    // the work (plan.rs)
    device const Act* acts[3];
    device const Fall* falls[3];
    device const Sum* sums[3];
    device const Deal* deals[3];
    device const Leaf* leaves[3];
    device const Batch* batches[3];
    device const float* payoffs;
    device const uint* deal;
    device const float* locks;
    // what the kernels write
    device float* reach[3];
    device float* regrets[3];
    device float* played[3];
    device float* values;
    device float* roots;
    uint hands[3]; // rounded up to four
    uint pairs[3]; // fours of `crossed`
    uint one_room[3][3]; // states, strengths, slots
    uint two_room[3][3]; // sums, strengths, slots
    uint order_room[3][3]; // the same
    uint cards;
};

struct Args {
    uint start; // first entry of the list
    uint p;     // the traverser, or whose reaches
    uint mode;  // down: 1 = average strategy; eval: 0 best response, 1 average
    uint side;  // heads_up: which opponent is still in; prizes: which side
    uint out;   // where in `roots`
    float pos, neg, strat; // discounts
};

#define ARGS                                                          \
    constant Tables& t [[buffer(0)]], constant Args& g [[buffer(1)]], \
    uint b [[threadgroup_position_in_grid]],                          \
    uint tid [[thread_position_in_threadgroup]],                      \
    uint tn [[threads_per_threadgroup]]

// The opponents of player p, the lower seat first.
static uint other(uint p, uint i) { return p == 0 ? 1 + i : p == 1 ? 2 * i : i; }

//--- The way down -----------------------------------------------------------
//
// A threadgroup works on one entry of a list, each thread on four hands at a
// time.

kernel void copy_root(ARGS)
{
    device const float4* from = (device const float4*)t.weights[g.p];
    device float4* to = (device float4*)t.reach[g.p];
    for (uint i = tid; i < t.hands[g.p] / 4; i += tn) to[i] = from[i];
}

// What a hand plays, from its regrets or from what it has played so far.
static float4 share(float4 of, float4 sum, float even)
{
    return select(float4(even), max(of, 0.f) / sum, sum > 1e-12f);
}

// A player's decisions: the reach of an action is that of the node times how
// often it is played.
kernel void down_act(ARGS)
{
    const Act act = t.acts[g.p][g.start + b];
    const uint n = t.hands[g.p] / 4;
    device const float4* from = (device const float4*)t.reach[g.p] + (ulong)act.from * n;
    device float4* to = (device float4*)t.reach[g.p] + (ulong)act.to * n;
    if (act.lock != NONE) {
        device const float4* fixed = (device const float4*)(t.locks + act.lock);
        for (uint i = tid; i < n; i += tn)
            for (uint a = 0; a < act.actions; a++) to[a * n + i] = from[i] * fixed[a * n + i];
        return;
    }
    device const float4* of = (device const float4*)((g.mode ? t.played[g.p] : t.regrets[g.p]) + act.data);
    const float even = 1.f / (float)act.actions;
    for (uint i = tid; i < n; i += tn) {
        float4 sum = 0.f;
        for (uint a = 0; a < act.actions; a++) sum += max(of[a * n + i], 0.f);
        const float4 reach = from[i];
        for (uint a = 0; a < act.actions; a++) to[a * n + i] = reach * share(of[a * n + i], sum, even);
    }
}

// A card falls: the hands that hold it drop out.
kernel void down_fall(ARGS)
{
    const Fall fall = t.falls[g.p][g.start + b];
    const uint n = t.hands[g.p];
    device const float* from = t.reach[g.p] + (ulong)fall.from * n;
    device float* to = t.reach[g.p] + (ulong)fall.to * n;
    device const ushort* of = t.of[g.p];
    for (uint i = tid; i < n; i += tn) {
        const uint two = of[i];
        to[i] = (two & 255) == fall.card || two >> 8 == fall.card ? 0.f : from[i];
    }
}

//--- The way up -------------------------------------------------------------

// Chance nodes: the mean over the cards. A card that mirrors another reads its
// values through the suit swap, and a hand that mirrors another those of that
// one: added up in another order they could end in another digit.
kernel void up_deal(ARGS)
{
    const Deal deal = t.deals[g.p][g.start + b];
    const uint n = t.hands[g.p];
    device const uint* cards = t.deal + deal.table * 52;
    device const ushort* of = t.of[g.p];
    device const ushort* first = t.firsts[g.p] + deal.mirror * n;
    device const float* kids = t.values + (ulong)deal.kids * n;
    device float* out = t.values + (ulong)deal.out * n;
    for (uint i = tid; i < n; i += tn) {
        const uint h = first[i];
        const uint two = of[h];
        float sum = 0.f;
        for (uint c = 0; c < 52; c++) {
            const uint kid = cards[c];
            if (kid == NONE) continue;
            const uint seat = kid & 255, swap = kid >> 16;
            if ((two & 255) == seat || two >> 8 == seat) continue;
            const uint j = swap ? t.swaps[g.p][swap * n + h] : h;
            sum += kids[(ulong)(kid >> 8 & 255) * n + j];
        }
        out[i] = sum * deal.share;
    }
}

// An opponent's decisions: how often each action is played is in the reaches.
kernel void up_sum(ARGS)
{
    const Sum sum = t.sums[g.p][g.start + b];
    const uint n = t.hands[g.p] / 4;
    device const float4* kids = (device const float4*)t.values + (ulong)sum.kids * n;
    device float4* out = (device float4*)t.values + (ulong)sum.out * n;
    for (uint i = tid; i < n; i += tn) {
        float4 all = kids[i];
        for (uint a = 1; a < sum.actions; a++) all += kids[a * n + i];
        out[i] = all;
    }
}

// The traverser's decisions with a fixed strategy: nothing to learn.
static void locked_value(constant Tables& t, constant Args& g, Act act, uint tid, uint tn)
{
    const uint n = t.hands[g.p] / 4;
    device const float4* fixed = (device const float4*)(t.locks + act.lock);
    device const float4* kids = (device const float4*)t.values + (ulong)act.kids * n;
    device float4* out = (device float4*)t.values + (ulong)act.out * n;
    for (uint i = tid; i < n; i += tn) {
        float4 value = 0.f;
        for (uint a = 0; a < act.actions; a++) value += fixed[a * n + i] * kids[a * n + i];
        out[i] = value;
    }
}

// The traverser's decisions: what each hand is worth, then its regrets and
// what it has played.
kernel void up_learn(ARGS)
{
    const Act act = t.acts[g.p][g.start + b];
    if (act.lock != NONE) return locked_value(t, g, act, tid, tn);
    const uint n = t.hands[g.p] / 4;
    device float4* regrets = (device float4*)(t.regrets[g.p] + act.data);
    device float4* played = (device float4*)(t.played[g.p] + act.data);
    device const float4* reach = (device const float4*)t.reach[g.p] + (ulong)act.from * n;
    device const float4* kids = (device const float4*)t.values + (ulong)act.kids * n;
    device float4* out = (device float4*)t.values + (ulong)act.out * n;
    const float even = 1.f / (float)act.actions;
    for (uint i = tid; i < n; i += tn) {
        float4 sum = 0.f;
        for (uint a = 0; a < act.actions; a++) sum += max(regrets[a * n + i], 0.f);
        const float4 here = reach[i];
        float4 value = 0.f;
        for (uint a = 0; a < act.actions; a++) {
            const float4 s = share(regrets[a * n + i], sum, even);
            value += s * kids[a * n + i];
            played[a * n + i] = played[a * n + i] * g.strat + here * s;
        }
        for (uint a = 0; a < act.actions; a++) {
            const float4 r = regrets[a * n + i];
            regrets[a * n + i] = r * select(float4(g.neg), float4(g.pos), r > 0.f) + (kids[a * n + i] - value);
        }
        out[i] = value;
    }
}

// The same in an accuracy check: the best response, or the average strategy.
kernel void up_eval(ARGS)
{
    const Act act = t.acts[g.p][g.start + b];
    if (act.lock != NONE) return locked_value(t, g, act, tid, tn);
    const uint n = t.hands[g.p] / 4;
    device const float4* played = (device const float4*)(t.played[g.p] + act.data);
    device const float4* kids = (device const float4*)t.values + (ulong)act.kids * n;
    device float4* out = (device float4*)t.values + (ulong)act.out * n;
    const float even = 1.f / (float)act.actions;
    for (uint i = tid; i < n; i += tn) {
        if (g.mode == 0) {
            float4 best = kids[i];
            for (uint a = 1; a < act.actions; a++) best = max(best, kids[a * n + i]);
            out[i] = best;
            continue;
        }
        float4 sum = 0.f, value = 0.f;
        for (uint a = 0; a < act.actions; a++) sum += max(played[a * n + i], 0.f);
        for (uint a = 0; a < act.actions; a++) value += share(played[a * n + i], sum, even) * kids[a * n + i];
        out[i] = value;
    }
}

// Root values out, so that several evaluations fit in one submission.
kernel void copy_out(ARGS)
{
    device const float4* from = (device const float4*)t.values;
    device float4* to = (device float4*)(t.roots + g.out);
    for (uint i = tid; i < t.hands[g.p] / 4; i += tn) to[i] = from[i];
}
