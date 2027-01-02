// Same four independent warp scans as pf_multiway_cdf. The low byte of
// each word is the class to accumulate. The upper bits give the rank's
// last prefix within this batch, or zero when no hand reads this prefix.
// Scan every class, including the ones whose prefix is never stored.
// Same arguments as pf_ordinary_static_cdf; encoded rows need no separate
// order, compact flag, batch width or sample offsets.
extern "C" __global__ void pf_side_pot_cdf(
    const u32* __restrict__ work, u32 start, const u32* __restrict__ blocks,
    const u32* /*order*/,
    const float* __restrict__ normalized, const float* __restrict__ mass,
    const u32* __restrict__ active, int gate, int /*compact*/, float* cdf,
    u32 sample_start, u32 sample_count, u32 /*batch_capacity*/, u32 row_stride,
    const u32* __restrict__ prefix, const u32* /*sample_offsets*/)
{
    u32 slot = work[start + blockIdx.x];
    if (gate && !active[slot]) return;
    if (mass[blocks[slot]] <= 0.f) return;
    u32 row = blockIdx.x;
    __shared__ float s_norm[NC];
    for (u32 h = threadIdx.x; h < NC; h += blockDim.x) {
        s_norm[h] = normalized[(size_t)row * NC + h];
    }
    __syncthreads();
    u32 base = row * row_stride;
    u32 lane = threadIdx.x & 31;
    // Ranges often have entire 32-class tiles of zero reach (both during
    // gated training and in converged average-strategy checks).
    const bool check_empty = sample_count >= 16;
    for (u32 local = threadIdx.x / 32; local < sample_count; local += 4) {
        const u32* words = prefix + (sample_start + local) * (NC + 1);
        if (lane == 0) cdf[base + words[0]] = 0.f;
        float carry = 0.f;
        for (u32 tile = 0; tile < NC; tile += 32) {
            u32 index = tile + lane;
            u32 code = index < NC ? words[index + 1] : 0;
            float value = index < NC ? s_norm[code & 255] : 0.f;
            // Still write every requested prefix. Adding either signed
            // zero to the nonnegative carry (initially +0) leaves it intact.
            if (!check_empty || __ballot_sync(0xffffffff, value != 0.f)) {
                #pragma unroll
                for (int step = 1; step < 32; step <<= 1) {
                    float add = __shfl_up_sync(0xffffffff, value, step);
                    if (lane >= (u32)step) value += add;
                }
            }
            if (code >> 8) cdf[base + (code >> 8)] = carry + value;
            carry += __shfl_sync(0xffffffff, value, 31);
        }
    }
}
