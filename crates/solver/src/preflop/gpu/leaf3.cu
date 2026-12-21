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

// The reaches the net reads, gathered after an average-strategy down pass
// (mode 1): out[terminal][seat in flop action order][169] = that seat's
// reach block at the terminal. The host runs the net on them
// (refresh_leaf3_from), so a refresh downloads these few numbers instead of
// both arenas.
extern "C" __global__ void pf_leaf3_gather(
    const u32* __restrict__ terms, u32 count, int np,
    const int* __restrict__ seats, const u32* __restrict__ reach_src,
    const float* __restrict__ reach, float* out)
{
    if (blockIdx.x >= count) return;
    u32 nd = terms[blockIdx.x];
    const int* trio = seats + (size_t)blockIdx.x * 3;
    for (int side = 0; side < 3; side++) {
        const float* r = reach + (size_t)reach_src[(size_t)nd * np + trio[side]] * NC;
        float* o = out + ((size_t)blockIdx.x * 3 + side) * NC;
        for (int h = threadIdx.x; h < NC; h += blockDim.x) o[h] = r[h];
    }
}
