// Pots of three on the GPU: all three hands dealt from one deck. See
// preflop/three_way.rs for the model and the CPU reference (ThreeWay::shares),
// gpu/three_way.rs for the jobs.
//
// The exact 3-way table is read in its short form. An opponent's range becomes
// DIRS numbers (`others`), the products of both opponents' numbers become as
// many of hero's (`core`), and those every class's part of the pot (`hero`).
// That part is divided by how likely the three hands can be dealt together,
// which has a closed form (preflop/three_way/chances.rs). Deals with a pair that
// is much of the opponents' ranges come from the exact table (`told_apart`,
// see preflop/three_way/blocked.rs).
//
// A job is a pot that exactly three seats can win: the only pot of a terminal,
// whose value is written here, or a side pot, whose part is added to the value
// that pf_side_pot_terminal left. This runs after the other showdown kernels
// and before the three-player net's corrections and the blockers.

typedef unsigned int u32;
#define NC 169
#define RANKS 13
#define DIRS 48
#define PAIRS (DIRS * (DIRS + 1) / 2)
#define GROUPS 4 // of threads that add up a part of each of the DIRS numbers
#define ONLY_POT 0xffffffffu
#define NONE 1e-6f // chances.rs: less than this is what 32-bit sums leave of nothing
#define MUCH 0.5f  // blocked.rs, and how many hands have a card of a rank there
#define HANDS (2 * RANKS)

// How likely an opponent has two given cards, by their ranks.
typedef float Ranks[RANKS][RANKS];

// One block of GROUPS * DIRS threads per job.
extern "C" __global__ void pf_three_way(
    const u32* __restrict__ jobs, u32 count, int p, int np,
    const float* __restrict__ pots, const float* __restrict__ side_pots,
    const float* __restrict__ invested, const float* __restrict__ others,
    const float* __restrict__ core, const float* __restrict__ hero,
    const float* __restrict__ told_apart,
    const u32* __restrict__ reach_src, const float* __restrict__ reach,
    const float* __restrict__ reach_mass, const u32* __restrict__ val_slot, float* val)
{
    if (blockIdx.x >= count) return;
    const u32* job = jobs + (size_t)blockIdx.x * 3;
    u32 nd = job[0], seats = job[1], pot = job[2];
    if (!((seats >> p) & 1)) return; // pf_terminal wrote what a folded seat loses
    const int t = (int)threadIdx.x;
    float* out = val + (size_t)val_slot[nd] * NC;
    float prob = 1.f;
    u32 blocks[2] = {0, 0};
    int found = 0;
    for (int q = 0; q < np; q++) {
        if (q == p) continue;
        u32 block = reach_src[(size_t)nd * np + q];
        prob *= reach_mass[block];
        if ((seats >> q) & 1) blocks[found++] = block;
    }
    if (!(prob > 0.f)) {
        if (pot == ONLY_POT && t < NC) out[t] = 0.f;
        return;
    }

    // The opponents' ranges, by class and by the ranks of two cards of one suit
    // (for one rank that is one card: 0) and of two suits.
    __shared__ float range[2][NC];
    __shared__ Ranks suited[2], offsuit[2];
    if (t < NC) {
        int r = t / RANKS, q = t % RANKS;
        for (int o = 0; o < 2; o++) {
            float x = reach[(size_t)blocks[o] * NC + t] / reach_mass[blocks[o]];
            range[o][t] = x;
            if (r > q) suited[o][r][q] = suited[o][q][r] = x / 4.f;
            else if (r < q) offsuit[o][r][q] = offsuit[o][q][r] = x / 12.f;
            else {
                suited[o][r][r] = 0.f;
                offsuit[o][r][r] = x / 6.f;
            }
        }
    }
    __syncthreads();

    // A range's numbers; how likely it has a given card.
    const int k = t % DIRS, g = t / DIRS;
    __shared__ float part[GROUPS][DIRS];
    __shared__ float mixed[2][DIRS];
    __shared__ float one[2][RANKS];
    {
        const float* from = range[g >> 1];
        float sum = 0.f;
        for (int c = g & 1; c < NC; c += 2) sum += from[c] * others[c * DIRS + k];
        part[g][k] = sum;
        if (t < 2 * RANKS) {
            int o = t / RANKS, r = t % RANKS;
            float x = 0.f;
            for (int q = 0; q < RANKS; q++) x += suited[o][r][q] + 3.f * offsuit[o][r][q];
            one[o][r] = x;
        }
    }
    __syncthreads();
    if (g < 2) mixed[g][k] = part[2 * g][k] + part[2 * g + 1][k];
    // Both opponents have a given card and the same other one; one of them has
    // it, and the other one of its cards.
    __shared__ float twice[RANKS], beside[RANKS];
    if (t < RANKS) {
        float x = 0.f, y = 0.f;
        for (int c = 0; c < RANKS; c++) {
            x += suited[0][t][c] * suited[1][t][c] + 3.f * offsuit[0][t][c] * offsuit[1][t][c];
            y += one[0][c] * (suited[1][t][c] + 3.f * offsuit[1][t][c])
                + one[1][c] * (suited[0][t][c] + 3.f * offsuit[0][t][c]);
        }
        twice[t] = x;
        beside[t] = y - 2.f * x;
    }
    __syncthreads();

    // The products of two numbers, pairs r <= s in the order of three_way.rs.
    __shared__ float product[PAIRS];
    __shared__ float any[2], all;
    for (int s = 0; s < DIRS; s++) {
        int first = s * (s + 1) / 2;
        int r = (t + PAIRS / (GROUPS * DIRS) * GROUPS * DIRS + GROUPS * DIRS - first) % (GROUPS * DIRS);
        if (r <= s) product[first + r] = mixed[0][r] * mixed[1][s] + mixed[0][s] * mixed[1][r];
    }
    if (t == 0) {
        float a = 0.f, b = 0.f, same = 0.f, shared = 0.f;
        for (int c = 0; c < RANKS; c++) {
            a += one[0][c];
            b += one[1][c];
            same += twice[c];
            shared += one[0][c] * one[1][c];
        }
        any[0] = 2.f * a;
        any[1] = 2.f * b;
        all = 2.f * same - 4.f * shared;
    }
    __syncthreads();
    {
        float sum = 0.f;
        for (int at = g; at < PAIRS; at += GROUPS) sum += product[at] * core[at * DIRS + k];
        part[g][k] = sum;
    }
    __syncthreads();
    if (g == 0) mixed[0][k] = (part[0][k] + part[1][k]) + (part[2][k] + part[3][k]);
    __syncthreads();
    if (t >= NC) return;

    float won = 0.f;
    for (int d = 0; d < DIRS; d++) won += mixed[0][d] * hero[d * NC + t];
    // chances() in chances.rs, for hero's cards of ranks r and q
    const int r = t / RANKS, q = t % RANKS;
    const Ranks* hand = r > q ? suited : offsuit;
    float x = hand[0][r][q], y = hand[1][r][q];
    float both = 0.f;
    for (int c = 0; c < RANKS; c++) {
        float sa = suited[0][r][c], sb = suited[1][q][c], ta = suited[0][q][c], tb = suited[1][r][c];
        float oa = offsuit[0][r][c], ob = offsuit[1][q][c], ua = offsuit[0][q][c], ub = offsuit[1][r][c];
        both += r > q
            ? sa * sb + ta * tb + 3.f * (oa * ob + ua * ub)
            : sa * ob + oa * sb + ta * ub + ua * tb + 2.f * (oa * ob + ua * ub);
    }
    float a1 = one[0][r] - x, b1 = one[1][r] - y, a2 = one[0][q] - x, b2 = one[1][q] - y;
    float apart = (any[0] - one[0][r] - a2) * (any[1] - one[1][r] - b2);
    float chance = apart + all + beside[r] + beside[q] - both + a1 * b1 + a2 * b2 + x * y;
    if (!(chance > NONE)) chance = 0.f;

    // put_right() in blocked.rs: what hero wins of the deals with a pair that is
    // much of the opponents' ranges, how likely they are and what the short form
    // says that it wins; and what the opponents have beside them.
    float wins = 0.f, likely = 0.f, said = 0.f, other_a = 1.f, other_b = 1.f;
    bool told = false;
    for (int rank = 0; rank < RANKS; rank++) {
        const int own = rank * (RANKS + 1);
        const float pa = range[0][own], pb = range[1][own];
        if (pa + pb < MUCH) continue;
        if (rank != r && rank != q) {
            won += pa * pb * told_apart[(size_t)RANKS * NC * HANDS * 3 + rank * NC + t];
            continue;
        }
        // the deals with the pairs of both of its cards come with its row's
        const int row = r * (RANKS + 1);
        const bool twice = rank != r && range[0][row] + range[1][row] >= MUCH;
        const float* deal = told_apart + ((size_t)rank * NC * HANDS + (rank == r ? q : RANKS + r)) * 3;
        for (int c = 0; c < NC; c++, deal += HANDS * 3) {
            const float often = c == own ? pa * pb : pa * range[1][c] + pb * range[0][c];
            if (often == 0.f || (twice && c == row)) continue;
            wins += often * deal[0];
            likely += often * deal[1];
            said += often * deal[2];
        }
        other_a -= pa;
        other_b -= pb;
        told = true;
    }
    if (told) {
        const float most = fmaxf(other_a, 0.f) * fmaxf(other_b, 0.f);
        const float rest = fminf(fmaxf(chance - likely, 0.f), most);
        won = wins + fminf(fmaxf(won - said, 0.f), rest);
        chance = likely + rest;
    }
    float share = chance > 0.f ? fminf(fmaxf(won / chance, 0.f), 1.f) : 1.f / 3.f;
    if (pot == ONLY_POT) out[t] = prob * (pots[nd] * share - invested[(size_t)nd * np + p]);
    else out[t] += prob * side_pots[pot] * share;
}
