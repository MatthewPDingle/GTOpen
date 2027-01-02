// Level-synchronous vector CFR kernels for Apple GPUs. The arithmetic is that
// of gpu/kernels.cu (32-bit arenas); see there and gpu/plan.rs for the layout.
//
// Differences from the CUDA kernels:
//  - every table hangs off one constant struct of GPU addresses (`Tables`,
//    mirrored field by field in metal/mod.rs);
//  - a level's action nodes are listed player 0's first, so a dispatch only
//    holds nodes of one actor;
//  - the river tables are padded to one fixed stride per river, with the hands
//    the board blocks after the sorted ones, so each value is written once;
//  - the seven-deuce prize has no kernel of its own: folds and showdowns have the
//    sums it takes and add it, in versions for a spot with the prize (PRIZE).
//
// One threadgroup works on one node; its threads stride over the hands.

#include <metal_stdlib>
using namespace metal;

#define SENTINEL 0xFFFFFFFFu

struct Tables {
    device const uint* action_nodes;
    device const uint* edge_parents;
    device const uint* edge_children;
    device const uint* edge_cards;
    device const uint* chance_nodes;
    device const uint* fold_nodes;
    device const uint* show_nodes;
    device const int* node_player;
    device const int* node_na;
    device const ulong* node_data_off;
    device const uint* children_start;
    device const uint* children;
    device const float* twin[2];
    device const float* tlose[2];
    device const float* ttie[2];
    device const long* lock_off;   // -1: the node is not locked
    device const float* lock_sigma;
    device const float* cdiv;
    device const int* river_slot;
    device const uint* cc_start;
    device const uint* cc_count;
    device const uint* cc_card;
    device const uint* cc_child;
    device const uint* cc_perm;
    device const uint* hand_perm[2];
    device const uint* rsrc[2];
    device const uint* c1[2];
    device const uint* c2[2];
    device const ulong* mask[2];
    device const uint* same[2];
    device const uint* fold_off[2];
    device const uint* fold_idx[2];
    device const float* weights[2];
    device const uint* riv_cnt[2];
    device const uint* riv_idx[2];
    device const uint* riv_rank[2];
    device const uint* riv_bounds[2];
    device const uint* riv_card_off[2];
    device const uint* riv_card_hand[2];
    device const uint* cfv_slot;
    device float* cfv;
    device float* reach[2];
    device float* regrets[2];
    device float* strat[2];
    device float* roots;
    uint nh[2];
    uint nh_max;
    uint pad;
    device const uint* sevens[2]; // from here on: only with PRIZE
    device const uint* fold_sevens[2];
    device const uint* show_sevens[2];
    float gain, pay;
};

struct Args {
    uint start; // first entry of the work list
    uint p;     // traverser (up), actor (down)
    uint mode;  // down: 1 = average strategy; eval: 0 best response, 1 average
    uint out;   // copy_out: where in `roots`
    float pos, neg, strat; // discounts
};

#define NODE_ARGS                                                     \
    constant Tables& t [[buffer(0)]], constant Args& g [[buffer(1)]], \
    uint b [[threadgroup_position_in_grid]],                          \
    uint tid [[thread_position_in_threadgroup]],                      \
    uint tn [[threads_per_threadgroup]]

// Root reaches = the range weights.
kernel void copy_root(NODE_ARGS)
{
    for (uint i = tid; i < t.nh[g.p]; i += tn) t.reach[g.p][i] = t.weights[g.p][i];
}

// Root values out, so that several evaluations fit in one submission.
kernel void copy_out(NODE_ARGS)
{
    for (uint i = tid; i < t.nh[g.p]; i += tn) t.roots[g.out + i] = t.cfv[i];
}

// Down sweep, nodes where player g.p acts: child reach = reach x strategy.
kernel void down_action(NODE_ARGS)
{
    const uint p = g.p;
    const uint n = t.action_nodes[g.start + b];
    const uint na = t.node_na[n];
    const uint nh = t.nh[p];
    device const float* regs = (g.mode ? t.strat[p] : t.regrets[p]) + t.node_data_off[n];
    device const uint* kids = t.children + t.children_start[n];
    device const uint* rsrc = t.rsrc[p];
    device float* reach = t.reach[p];
    device const float* parent = reach + (ulong)rsrc[n] * nh;
    if (t.lock_off[n] >= 0) {
        device const float* fixed = t.lock_sigma + t.lock_off[n];
        for (uint i = tid; i < nh; i += tn) {
            const float pr = parent[i];
            for (uint a = 0; a < na; a++)
                reach[(ulong)rsrc[kids[a]] * nh + i] = pr * fixed[a * nh + i];
        }
        return;
    }
    if (na == 1) { // one action: always played, nothing stored
        device float* child = reach + (ulong)rsrc[kids[0]] * nh;
        for (uint i = tid; i < nh; i += tn) child[i] = parent[i];
        return;
    }
    const float even = 1.f / (float)na;
    for (uint i = tid; i < nh; i += tn) {
        float sum = 0.f;
        for (uint a = 0; a < na; a++) sum += max(regs[a * nh + i], 0.f);
        const float pr = parent[i];
        for (uint a = 0; a < na; a++) {
            const float s = sum > 1e-12f ? max(regs[a * nh + i], 0.f) / sum : even;
            reach[(ulong)rsrc[kids[a]] * nh + i] = pr * s;
        }
    }
}

// Down sweep, chance edges, player g.p: hands with the dealt card drop out.
kernel void down_chance(NODE_ARGS)
{
    const uint p = g.p;
    const uint e = g.start + b;
    const ulong card = 1ul << t.edge_cards[e];
    const uint nh = t.nh[p];
    device float* reach = t.reach[p];
    device const float* from = reach + (ulong)t.rsrc[p][t.edge_parents[e]] * nh;
    device float* to = reach + (ulong)t.rsrc[p][t.edge_children[e]] * nh;
    device const ulong* mask = t.mask[p];
    for (uint i = tid; i < nh; i += tn) to[i] = (mask[i] & card) ? 0.f : from[i];
}

// The seven-deuce prize goes with the winner's cards: `gain` for a 7-2 that wins,
// `-pay` for the hand it beats. seven_deuce.rs is the processor's version; keep the
// two in step. A word for each hand says which of the other player's 7-2s beat it,
// a bit for each (16 at most, one per pair of suits), and whether it wins the prize
// itself (OWN). `PrizeTables` in mod.rs makes them.
#define OWN 0x10000u

// The reach of the other player's 7-2s: of the first four every choice of them
// (16 sums), then of the next four and so on.
static void sum_sevens(threadgroup float* held, device const uint* sevens,
    device const float* ro, uint tid, uint tn)
{
    for (uint x = tid; x < 64; x += tn) {
        float sum = 0.f;
        for (uint q = 0; q < 4; q++)
            if (x >> q & 1) sum += ro[sevens[x / 16 * 4 + q]];
        held[x] = sum;
    }
}

// The reach of the 7-2s in a hand's word.
static float held_by(threadgroup const float* held, uint word)
{
    return held[word & 15] + held[16 + (word >> 4 & 15)]
        + held[32 + (word >> 8 & 15)] + held[48 + (word >> 12 & 15)];
}

// Fold terminals: cfv = amount x compatible opponent reach.
template <bool PRIZE>
kernel void up_fold(NODE_ARGS, threadgroup float* s [[threadgroup(0)]])
{
    const uint p = g.p, o = 1 - p;
    const uint n = t.fold_nodes[g.start + b];
    device const float* ro = t.reach[o] + (ulong)t.rsrc[o][n] * t.nh[o];
    device const uint* off = t.fold_off[o];
    device const uint* idx = t.fold_idx[o];
    for (uint c = tid; c < 52; c += tn) {
        float sum = 0.f;
        for (uint k = off[c]; k < off[c + 1]; k++) sum += ro[idx[k]];
        s[c] = sum;
    }
    threadgroup float held[64];
    if (PRIZE) sum_sevens(held, t.sevens[p], ro, tid, tn);
    threadgroup_barrier(mem_flags::mem_threadgroup);
    // every hand is in the sums of its two cards
    float total = 0.f;
    for (uint c = 0; c < 52; c++) total += s[c];
    total *= 0.5f;
    const bool folded = t.node_player[n] == (int)p;
    const float amount = folded ? t.tlose[p][n] : t.twin[p][n];
    device float* cfv = t.cfv + (ulong)t.cfv_slot[n] * t.nh_max;
    const uint nh = t.nh[p];
    for (uint i = tid; i < nh; i += tn) {
        const uint sc = t.same[p][i];
        const float same = sc != SENTINEL ? ro[sc] : 0.f;
        const float met = (total - s[t.c1[p][i]] - s[t.c2[p][i]]) + same;
        float value = amount * met;
        if (PRIZE) {
            const uint word = t.fold_sevens[p][i];
            if (folded) value -= t.pay * held_by(held, word);
            else if (word & OWN) value += t.gain * met;
        }
        cfv[i] = value;
    }
}
template [[host_name("up_fold")]] kernel decltype(up_fold<false>) up_fold<false>;
template [[host_name("up_fold_prize")]] kernel decltype(up_fold<true>) up_fold<true>;

// Showdown terminals: prefix sums of the opponent's reach in strength order,
// overall and per card, make every hand's value a few lookups.
template <bool PRIZE>
kernel void up_show(NODE_ARGS,
    uint sg [[simdgroup_index_in_threadgroup]],
    uint lane [[thread_index_in_simdgroup]],
    uint lanes [[threads_per_simdgroup]],
    uint sgs [[simdgroups_per_threadgroup]],
    threadgroup float* prefix [[threadgroup(0)]],  // nh_o
    threadgroup float* card_sum [[threadgroup(1)]], // 2 * nh_o
    threadgroup float* card_tot [[threadgroup(2)]], // 52
    threadgroup float* sg_tot [[threadgroup(3)]])   // simdgroups
{
    const uint p = g.p, o = 1 - p;
    const uint n = t.show_nodes[g.start + b];
    const uint slot = t.river_slot[n];
    const uint nh_p = t.nh[p], nh_o = t.nh[o];
    const uint m_o = t.riv_cnt[o][slot], m_p = t.riv_cnt[p][slot];
    device const float* ro = t.reach[o] + (ulong)t.rsrc[o][n] * nh_o;
    device const uint* o_idx = t.riv_idx[o] + slot * nh_o;
    device const uint* card_off = t.riv_card_off[o] + slot * 53;
    device const uint* card_hand = t.riv_card_hand[o] + slot * 2 * nh_o;

    // blocked inclusive scan over the sorted hands; threads are numbered by
    // simdgroup and lane, so the scan inside a simdgroup joins neighbours
    const uint th = sg * lanes + lane;
    const uint chunk = (m_o + tn - 1) / tn;
    const uint lo = min(th * chunk, m_o), hi = min(lo + chunk, m_o);
    float acc = 0.f;
    for (uint k = lo; k < hi; k++) {
        acc += ro[o_idx[k]];
        prefix[k] = acc;
    }
    const float before = simd_prefix_exclusive_sum(acc);
    const float whole = simd_sum(acc);
    if (lane == 0) sg_tot[sg] = whole;
    // each card's hands, in the same order
    for (uint c = tid; c < 52; c += tn) {
        float sum = 0.f;
        for (uint k = card_off[c]; k < card_off[c + 1]; k++) {
            sum += ro[card_hand[k]];
            card_sum[k] = sum;
        }
        card_tot[c] = sum;
    }
    threadgroup float held[64];
    if (PRIZE) sum_sevens(held, t.sevens[p], ro, tid, tn);
    threadgroup_barrier(mem_flags::mem_threadgroup);
    float base = before;
    for (uint q = 0; q < sg; q++) base += sg_tot[q];
    for (uint k = lo; k < hi; k++) prefix[k] += base;
    threadgroup_barrier(mem_flags::mem_threadgroup);

    const float total = m_o > 0 ? prefix[m_o - 1] : 0.f;
    const float win = t.twin[p][n], lose = t.tlose[p][n], tie = t.ttie[p][n];
    device const uint* p_idx = t.riv_idx[p] + slot * nh_p;
    device const uint* rank = t.riv_rank[p] + slot * nh_p;
    device const uint* bounds = t.riv_bounds[p] + slot * nh_p;
    device float* cfv = t.cfv + (ulong)t.cfv_slot[n] * t.nh_max;
    for (uint k = tid; k < nh_p; k += tn) {
        const uint i = p_idx[k];
        if (k >= m_p) { // blocked by the board
            cfv[i] = 0.f;
            continue;
        }
        const uint rb = rank[k], cb = bounds[k];
        const uint lb = rb & 0xffffu, ub = rb >> 16;
        float lower = lb > 0 ? prefix[lb - 1] : 0.f;
        float higher = total - (ub > 0 ? prefix[ub - 1] : 0.f);
        const uint l1 = cb & 0xffu, u1 = (cb >> 8) & 0xffu;
        const uint l2 = (cb >> 16) & 0xffu, u2 = cb >> 24;
        const uint c1 = t.c1[p][i], c2 = t.c2[p][i];
        const uint o1 = card_off[c1], o2 = card_off[c2];
        const float tot1 = card_tot[c1], tot2 = card_tot[c2];
        const float low1 = l1 > 0 ? card_sum[o1 + l1 - 1] : 0.f;
        const float low2 = l2 > 0 ? card_sum[o2 + l2 - 1] : 0.f;
        const float high1 = tot1 - (u1 > 0 ? card_sum[o1 + u1 - 1] : 0.f);
        const float high2 = tot2 - (u2 > 0 ? card_sum[o2 + u2 - 1] : 0.f);
        lower -= low1 + low2;
        higher -= high1 + high2;
        float value = win * lower + lose * higher;
        if (tie != 0.f) { // without rake or payouts a split pot pays 0
            const uint sc = t.same[p][i];
            const float same = sc != SENTINEL ? ro[sc] : 0.f;
            const float valid = total - (tot1 + tot2) + same;
            value += tie * (valid - lower - higher);
        }
        if (PRIZE) {
            const uint word = t.show_sevens[p][slot * nh_p + k];
            if (word & OWN) value += t.gain * lower;
            value -= t.pay * held_by(held, word);
        }
        cfv[i] = value;
    }
}
template [[host_name("up_show")]] kernel decltype(up_show<false>) up_show<false>;
template [[host_name("up_show_prize")]] kernel decltype(up_show<true>) up_show<true>;

// Chance nodes: the mean over the cards, twins read through the suit swap.
kernel void up_chance(NODE_ARGS)
{
    const uint p = g.p;
    const uint n = t.chance_nodes[g.start + b];
    const uint t0 = t.cc_start[n], t1 = t0 + t.cc_count[n];
    const float inv = t.cdiv[n];
    const uint nh = t.nh[p];
    device float* cfv = t.cfv;
    device float* out = cfv + (ulong)t.cfv_slot[n] * t.nh_max;
    for (uint i = tid; i < nh; i += tn) {
        const ulong mine = t.mask[p][i];
        float acc = 0.f;
        for (uint k = t0; k < t1; k++) {
            if ((mine >> t.cc_card[k]) & 1ul) continue;
            const uint perm = t.cc_perm[k];
            const uint j = perm == 0 ? i : t.hand_perm[p][(ulong)perm * nh + i];
            acc += cfv[(ulong)t.cfv_slot[t.cc_child[k]] * t.nh_max + j];
        }
        out[i] = acc * inv;
    }
}

// The opponent's nodes: his strategy is in the reaches already.
kernel void up_sum(NODE_ARGS)
{
    const uint n = t.action_nodes[g.start + b];
    const uint na = t.node_na[n];
    const uint nh = t.nh[g.p];
    device const uint* kids = t.children + t.children_start[n];
    device float* out = t.cfv + (ulong)t.cfv_slot[n] * t.nh_max;
    for (uint i = tid; i < nh; i += tn) {
        float acc = 0.f;
        for (uint a = 0; a < na; a++)
            acc += t.cfv[(ulong)t.cfv_slot[kids[a]] * t.nh_max + i];
        out[i] = acc;
    }
}

// A node with one action is worth what its child is worth. It has no entries in
// the arenas, so nothing there may be read or written for it.
static void single_value(constant Tables& t, uint kid, uint nh, device float* out,
    uint tid, uint tn)
{
    device const float* value = t.cfv + (ulong)t.cfv_slot[kid] * t.nh_max;
    for (uint i = tid; i < nh; i += tn) out[i] = value[i];
}

// A locked node plays its fixed strategy and learns nothing; a best response
// cannot leave it either.
static void locked_value(constant Tables& t, device const float* fixed,
    device const uint* kids, uint na, uint nh, device float* out, uint tid, uint tn)
{
    for (uint i = tid; i < nh; i += tn) {
        float value = 0.f;
        for (uint a = 0; a < na; a++)
            value += fixed[a * nh + i] * t.cfv[(ulong)t.cfv_slot[kids[a]] * t.nh_max + i];
        out[i] = value;
    }
}

// The traverser's nodes: node value, then the regret and average updates.
kernel void up_learn(NODE_ARGS)
{
    const uint p = g.p;
    const uint n = t.action_nodes[g.start + b];
    const uint na = t.node_na[n];
    const uint nh = t.nh[p];
    const ulong doff = t.node_data_off[n];
    device float* regs = t.regrets[p] + doff;
    device float* avg = t.strat[p] + doff;
    device const float* rp = t.reach[p] + (ulong)t.rsrc[p][n] * nh;
    device const uint* kids = t.children + t.children_start[n];
    device float* out = t.cfv + (ulong)t.cfv_slot[n] * t.nh_max;
    if (t.lock_off[n] >= 0) {
        locked_value(t, t.lock_sigma + t.lock_off[n], kids, na, nh, out, tid, tn);
        return;
    }
    if (na == 1) {
        single_value(t, kids[0], nh, out, tid, tn);
        return;
    }
    const float even = 1.f / (float)na;
    for (uint i = tid; i < nh; i += tn) {
        float sum = 0.f;
        for (uint a = 0; a < na; a++) sum += max(regs[a * nh + i], 0.f);
        const float reach = rp[i];
        float value = 0.f;
        for (uint a = 0; a < na; a++) {
            const float s = sum > 1e-12f ? max(regs[a * nh + i], 0.f) / sum : even;
            value += s * t.cfv[(ulong)t.cfv_slot[kids[a]] * t.nh_max + i];
            avg[a * nh + i] = avg[a * nh + i] * g.strat + reach * s;
        }
        for (uint a = 0; a < na; a++) {
            const float r = regs[a * nh + i];
            const float v = t.cfv[(ulong)t.cfv_slot[kids[a]] * t.nh_max + i];
            regs[a * nh + i] = r * (r > 0.f ? g.pos : g.neg) + (v - value);
        }
        out[i] = value;
    }
}

// The traverser's nodes in an evaluation: best response or average strategy.
kernel void up_eval(NODE_ARGS)
{
    const uint p = g.p;
    const uint n = t.action_nodes[g.start + b];
    const uint na = t.node_na[n];
    const uint nh = t.nh[p];
    device const float* avg = t.strat[p] + t.node_data_off[n];
    device const uint* kids = t.children + t.children_start[n];
    device float* out = t.cfv + (ulong)t.cfv_slot[n] * t.nh_max;
    if (t.lock_off[n] >= 0) {
        locked_value(t, t.lock_sigma + t.lock_off[n], kids, na, nh, out, tid, tn);
        return;
    }
    if (na == 1) {
        single_value(t, kids[0], nh, out, tid, tn);
        return;
    }
    const float even = 1.f / (float)na;
    for (uint i = tid; i < nh; i += tn) {
        if (g.mode == 0) {
            float best = t.cfv[(ulong)t.cfv_slot[kids[0]] * t.nh_max + i];
            for (uint a = 1; a < na; a++)
                best = max(best, t.cfv[(ulong)t.cfv_slot[kids[a]] * t.nh_max + i]);
            out[i] = best;
        } else {
            float sum = 0.f;
            for (uint a = 0; a < na; a++) sum += max(avg[a * nh + i], 0.f);
            float value = 0.f;
            for (uint a = 0; a < na; a++) {
                const float s = sum > 1e-12f ? max(avg[a * nh + i], 0.f) / sum : even;
                value += s * t.cfv[(ulong)t.cfv_slot[kids[a]] * t.nh_max + i];
            }
            out[i] = value;
        }
    }
}
