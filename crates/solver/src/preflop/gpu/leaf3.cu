// The three-player leaf net's correction on the GPU (research switch
// LEAF_NET_3P); see preflop/leaf3.rs for the model and the CPU reference
// (leaf3_correction() in plain_terminal_value()).
//
// The ordinary kernels price a flop three players see as a check-down. This
// one runs after all of them and before blockers rescale, and adds
//     reach product x gross pot x corr[class]
// for the traverser when it is one of the three seats in the pot.
// corr is terminal-major: [terminal][seat in flop action order][169].
// One block per terminal, as pf_leaf_terminal (the heads-up net's kernel).

typedef unsigned int u32;
#define NC 169

extern "C" __global__ void pf_leaf3_terminal(
    const u32* __restrict__ terms, u32 count, int p, int np,
    const int* __restrict__ seats, const float* __restrict__ potg,
    const u32* __restrict__ reach_src, const float* __restrict__ reach_mass,
    const float* __restrict__ corr, const u32* __restrict__ val_slot, float* val)
{
    if (blockIdx.x >= count) return;
    const int* trio = seats + (size_t)blockIdx.x * 3;
    int side = trio[0] == p ? 0 : (trio[1] == p ? 1 : (trio[2] == p ? 2 : -1));
    if (side < 0) return;
    u32 nd = terms[blockIdx.x];
    float prob = 1.f;
    for (int q = 0; q < np; q++)
        if (q != p) prob *= reach_mass[reach_src[(size_t)nd * np + q]];
    if (prob <= 0.f) return;
    const float* c = corr + ((size_t)blockIdx.x * 3 + side) * NC;
    float g = prob * potg[nd];
    float* out = val + (size_t)val_slot[nd] * NC;
    for (int h = threadIdx.x; h < NC; h += blockDim.x) out[h] += g * c[h];
}

// A refresh on the card, after an average-strategy down pass (mode 1):
//  1. pf_leaf3_features: the three seats' ranges at each terminal and the
//     pot's numbers, as LeafNet3::features() builds them on the CPU.
//  2. The net itself (net.cu): 517 features in, the members' summed 507
//     outputs out.
//  3. pf_leaf3_finalize: their mean, cut at `limit` either way, is the
//     correction; zero where one of the three never gets there.
#define META 10
#define FEAT_DIM (3 * NC + META)
#define OUT_DIM (3 * NC)

// One block (192 threads = 6 warps) per terminal of the chunk.
extern "C" __global__ void pf_leaf3_features(
    const u32* __restrict__ terms, const int* __restrict__ seats,
    const float* __restrict__ pot_inputs, u32 count, int np,
    const float* __restrict__ cprob, const u32* __restrict__ reach_src,
    const float* __restrict__ reach, const float* __restrict__ reach_mass,
    u32* active_out, float* feat_out)
{
    u32 i = blockIdx.x;
    if (i >= count) return;
    u32 nd = terms[i];
    const int* trio = seats + (size_t)i * 3;
    u32 blocks[3];
    bool active = true;
    for (int side = 0; side < 3; side++) {
        blocks[side] = reach_src[(size_t)nd * np + trio[side]];
        active = active && reach_mass[blocks[side]] > 1e-12f;
    }
    int h = (int)threadIdx.x;
    if (h == 0) active_out[i] = active;
    if (!active) return;

    // each range scaled so its largest weight is 1
    __shared__ float top[3][6];
    __shared__ float scale[3];
    float freq[3];
    for (int side = 0; side < 3; side++) {
        freq[side] = h < NC ? reach[(size_t)blocks[side] * NC + h] / cprob[h] : 0.f;
        float x = freq[side];
        for (int off = 16; off > 0; off >>= 1)
            x = fmaxf(x, __shfl_down_sync(0xffffffffu, x, off));
        if ((h & 31) == 0) top[side][h >> 5] = x;
    }
    __syncthreads();
    if (h < 3) {
        float m = 0.f;
        for (int w = 0; w < 6; w++) m = fmaxf(m, top[h][w]);
        scale[h] = m > 0.f ? 1.f / m : 0.f;
    }
    __syncthreads();

    float* feat = feat_out + (size_t)i * FEAT_DIM;
    if (h < NC)
        for (int side = 0; side < 3; side++) // three decimals, as the pool's ranges
            feat[side * NC + h] = roundf(freq[side] * scale[side] * 1000.f) / 1000.f;
    if (h < META) feat[3 * NC + h] = pot_inputs[(size_t)i * META + h];
}

extern "C" __global__ void pf_leaf3_finalize(
    const u32* __restrict__ active, const float* __restrict__ out_sum,
    u32 count, int members, float limit, float* corr)
{
    u32 i = blockIdx.x;
    if (i >= count) return;
    bool on = active[i] != 0;
    float inv = 1.f / (float)members;
    const float* sum = out_sum + (size_t)i * OUT_DIM;
    float* out = corr + (size_t)i * OUT_DIM;
    for (int j = threadIdx.x; j < OUT_DIM; j += blockDim.x) {
        float v = on ? sum[j] * inv : 0.f;
        out[j] = isfinite(v) ? fminf(fmaxf(v, -limit), limit) : 0.f;
    }
}
