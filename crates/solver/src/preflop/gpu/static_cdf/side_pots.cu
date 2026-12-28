// Packed counterpart of pf_side_pot_multiway. pf_side_pot_terminal has
// already set the investment and priced the 1/2-way pots, including the
// folded traverser's constant. Add each eligible multiway pot in the
// original pot order, with this traverser's ICM coefficient. No 3-way
// lookup table, alias table or cohort map is active in this layout.
extern "C" __global__ void pf_ordinary_static_side_pots(
    const u32* terms, int p, int np, const u32* start,
    const float* amount, const int* mask, const u32* reach_src,
    const float* terminal_prob, const u32* slots, const u32* compact_slots,
    u32 union_slots, const float* cdf, const u32* hand,
    u32 stride, const u32* offsets, u32 sample_start, u32 sample_count, u32 samples,
    const u32* val_slot, float* val)
{
    // pf_multiway_prepare assigns zero to folded seats and multiplies
    // every other seat's mass in the same order as pf_side_pot_multiway.
    float prob = terminal_prob[blockIdx.x];
    if (prob <= 0.f) return;
    u32 nd = terms[blockIdx.x];
    __shared__ u32 bases[8];
    for (u32 k = start[blockIdx.x]; k < start[blockIdx.x + 1]; k++) {
        u32 opponents = (u32)mask[k] & ~(1u << p);
        int n = __popc(opponents);
        if (!((mask[k] >> p) & 1) || n < 2) continue;
        __syncthreads();
        int q = threadIdx.x;
        if (q < np && ((opponents >> q) & 1)) {
            u32 slot = slots[reach_src[(size_t)nd * np + q]];
            u32 index = __popc(opponents & ((1u << q) - 1));
            bases[index] = compact_slots[(size_t)p * union_slots + slot] * stride;
        }
        __syncthreads();
        u32 h = threadIdx.x;
        if (h >= NC) continue;
        float sum;
        // Same ascending q, sample and Gauss loops as pf_side_pot_sum.
        // The packed reader obtains hi as lo + 1; it never reads upper.
        #define PRICE(Q,O) pf_static_init<Q,O>(h, bases, cdf, hand, nullptr, sample_start, sample_count, 0.f, offsets)
        switch (n) {
            case 2: sum = PRICE(2,2); break;
            case 3: sum = PRICE(2,3); break;
            case 4: sum = PRICE(3,4); break;
            case 5: sum = PRICE(3,5); break;
            case 6: sum = PRICE(4,6); break;
            case 7: sum = PRICE(4,7); break;
            default: sum = PRICE(5,8); break;
        }
        #undef PRICE
        float scale = prob * amount[k];
        val[(size_t)val_slot[nd] * NC + h] += scale * sum / (float)samples;
    }
}
