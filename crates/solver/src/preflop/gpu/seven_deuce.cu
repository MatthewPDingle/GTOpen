// The seven-deuce prize on the GPU; see preflop/seven_deuce.rs for the model
// and the CPU reference (add_seven_deuce).
//
// Runs after every kernel that prices chips and before blockers rescale the
// values (removal.cu): it adds to each terminal's values, which are still
// times the plain product of the other seats' reach masses, what the prize
// is worth to the traverser.

typedef unsigned int u32;
#define NC 169
#define NR 13
#define DECK_SCALE (1326.0f / 1225.0f)
#define SEATS 9
#define THREADS 192
#define FOLDS 0
#define CARDS 1
#define FLOP 2
#define NO_CHANCE 1e30f
#define THREE 0x80000000u
#define NO_CORR 0xffffffffu

// Sum of x over the block, valid in every thread.
__device__ __forceinline__ float sd_block_sum(float x, float* scratch)
{
    for (int o = 16; o > 0; o >>= 1) x += __shfl_down_sync(0xffffffffu, x, o);
    if ((threadIdx.x & 31) == 0) scratch[threadIdx.x >> 5] = x;
    __syncthreads();
    float total = 0.f;
    for (int w = 0; w < THREADS / 32; w++) total += scratch[w];
    __syncthreads();
    return total;
}

// Reach mass of `block` compatible with one combo of class h, as
// pf_removal_mass (removal.cu).
__device__ __forceinline__ float sd_mass(
    const float* __restrict__ reach, const float* __restrict__ reach_mass,
    const float* __restrict__ rank_mass, u32 block, int h)
{
    int a = h / 13, c = h % 13;
    float combos = a == c ? 6.f : (a > c ? 4.f : 12.f);
    const float* m = rank_mass + (size_t)block * NR;
    float compatible = reach_mass[block] - m[a] - m[c] + reach[(size_t)block * NC + h] / combos;
    return fmaxf(0.f, DECK_SCALE * compatible);
}

__device__ __forceinline__ float sd_odds(float chance)
{
    return chance > 0.f ? (1.f - chance) / chance : NO_CHANCE;
}
__device__ __forceinline__ float sd_from_odds(float against) { return 1.f / (1.f + against); }

// What 7-2 (class c) gains at a flop as a share of the prize: FlopPlay::chances.
__device__ __forceinline__ float sd_worth(
    float best, const float* play, u32 at, int c, const float* corr2, const float* corr3)
{
    float learned = at == NO_CORR ? 0.f : (at & THREE ? corr3[(at & ~THREE) + c] : corr2[at + c]);
    return fminf(1.f, fmaxf(0.f, best + play[0] + play[1] * learned));
}

// One block per terminal with a prize. classes: the hand classes that win it
// (nk of them); beats[k*NC+j]: how often class k of them beats class j
// outright; weight[k*NC+j]: the blockers' weight of the pair (1 without
// blockers). play holds lift, learned, extra and slope per terminal, and
// corr_at where a seat's learned flop correction starts: in corr2 (flops of
// two players), or in corr3 with THREE added, or NO_CORR.
extern "C" __global__ void pf_seven_deuce(
    u32 count, int p, int np, float amount, int nk, int blockers,
    const int* __restrict__ classes, const float* __restrict__ beats,
    const float* __restrict__ weight,
    const u32* __restrict__ nodes, const int* __restrict__ decided,
    const u32* __restrict__ live, const u32* __restrict__ payers,
    const u32* __restrict__ corr_at, const float* __restrict__ corr2,
    const float* __restrict__ corr3, const float* __restrict__ gain,
    const float* __restrict__ pot, const float* __restrict__ play,
    const float* __restrict__ invested,
    const u32* __restrict__ reach_src, const float* __restrict__ reach,
    const float* __restrict__ reach_mass, const float* __restrict__ rank_mass,
    const u32* __restrict__ val_slot, float* val)
{
    u32 t = blockIdx.x;
    if (t >= count) return;
    u32 nd = nodes[t], lv = live[t];
    int in = (int)((lv >> p) & 1u), pays = (int)((payers[t] >> p) & 1u);
    if (!in && !pays) return;
    const u32* src = reach_src + (size_t)nd * np;
    float prob = 1.f;
    for (int q = 0; q < np; q++)
        if (q != p) prob *= reach_mass[src[q]];
    if (!(prob > 0.f)) return;
    int kind = decided[t];
    __shared__ float scratch[THREADS / 32];
    __shared__ float against[2][SEATS];
    int h = threadIdx.x;
    if (kind != FOLDS) {
        // the odds against each 7-2 at a showdown with each seat's range
        for (int r = 0; r < np; r++) {
            if (!((lv >> r) & 1u)) continue;
            float x = h < NC ? reach[(size_t)src[r] * NC + h] : 0.f;
            for (int k = 0; k < nk; k++) {
                float d = h < NC ? x * weight[k * NC + h] : 0.f;
                float all = sd_block_sum(d, scratch);
                float won = sd_block_sum(h < NC ? d * beats[k * NC + h] : 0.f, scratch);
                if (h == 0) against[k][r] = all > 0.f ? sd_odds(won / all) : NO_CHANCE;
            }
        }
        __syncthreads();
    }
    const float* pl = play + (size_t)t * 4;
    const u32* from = corr_at + (size_t)t * np;
    float* out = val + (size_t)val_slot[nd] * NC;
    // the share of the pot this hand is worth in chips, over that of its range
    float edge = 0.f;
    if (kind == FLOP && in) {
        float x = 0.f;
        if (h < NC) {
            edge = (out[h] / prob + invested[(size_t)nd * np + p]) / pot[t];
            x = reach[(size_t)src[p] * NC + h];
        }
        float mean = sd_block_sum(x * edge, scratch), all = sd_block_sum(x, scratch);
        edge -= all > 0.f ? mean / all : 1.f / (float)__popc(lv);
    }
    if (h >= NC) return;
    float v = 0.f;
    if (in) {
        for (int k = 0; k < nk; k++) {
            if (classes[k] != h) continue;
            float share = 1.f;
            if (kind != FOLDS) {
                float odds = 0.f;
                for (int r = 0; r < np; r++)
                    if (r != p && ((lv >> r) & 1u)) odds += against[k][r];
                share = sd_from_odds(odds);
                if (kind == FLOP) share = sd_worth(share, pl, from[p], h, corr2, corr3);
            }
            v += gain[t] * share;
        }
    }
    if (pays) {
        int met = __popc(lv) - 1, others = __popc(payers[t]) - 1;
        for (int q = 0; q < np; q++) {
            if (q == p || !((lv >> q) & 1u)) continue;
            u32 block = src[q];
            float mass = blockers ? sd_mass(reach, reach_mass, rank_mass, block, h) : reach_mass[block];
            if (!(mass > 0.f)) continue;
            for (int k = 0; k < nk; k++) {
                float holds = reach[(size_t)block * NC + classes[k]];
                if (!(holds > 0.f)) continue;
                float chance = 1.f;
                if (kind != FOLDS) {
                    float rest = 0.f;
                    for (int r = 0; r < np; r++)
                        if (r != p && r != q && ((lv >> r) & 1u)) rest += against[k][r];
                    if (kind == CARDS) {
                        chance = sd_from_odds(in ? rest + sd_odds(beats[k * NC + h]) : rest);
                    } else {
                        float best = sd_from_odds(in ? rest + against[k][p] : rest);
                        float worth = sd_worth(best, pl, from[q], classes[k], corr2, corr3);
                        float wins = worth + (1.f - worth) * pl[2];
                        chance = !in ? wins
                            : ((float)others * worth - (float)(others - met) * wins) / (float)met
                                - pl[3] * edge;
                    }
                }
                v -= amount * holds * weight[k * NC + h] / mass * chance;
            }
        }
    }
    out[h] += prob * v;
}
