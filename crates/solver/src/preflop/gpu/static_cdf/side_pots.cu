// Packed counterpart of pf_side_pot_multiway. pf_side_pot_terminal has
// already set the investment and priced the 1/2-way pots, including the
// folded traverser's constant. Add each eligible multiway pot in the
// original pot order, with this traverser's ICM coefficient. Pots of three
// are left to pf_three_way where the exact 3-way table prices them (`table`).
// No alias table or cohort map is active in this layout.
extern "C" __global__ void pf_ordinary_static_side_pots(
    const u32* terms, int p, int np, const u32* start,
    const float* amount, const int* mask, const u32* reach_src,
    const float* terminal_prob, const u32* slots, const u32* compact_slots,
    u32 union_slots, const float* cdf, const u32* hand,
    u32 stride, const u32* offsets, u32 sample_start, u32 sample_count, u32 samples,
    int table, const u32* val_slot, float* val)
{
    // pf_multiway_prepare assigns zero to folded seats and multiplies
    // every other seat's mass in the same order as pf_side_pot_multiway.
    float prob = terminal_prob[blockIdx.x];
    if (prob <= 0.f) return;
    u32 nd = terms[blockIdx.x];
    u32 first = start[blockIdx.x], end = start[blockIdx.x + 1];
    u32 own = 1u << p;
    if (first == end || !(mask[first] & own)) return;
    u32 opponents = (u32)mask[first] & ~own;
    const int fewest = table ? 3 : 2;
    if (__popc(opponents) < fewest) return;
    __shared__ u32 rows[9][8];
    u32 h = threadIdx.x;
    if (h < (u32)np && ((opponents >> h) & 1)) {
        u32 slot = slots[reach_src[(size_t)nd * np + h]];
        u32 base = compact_slots[(size_t)p * union_slots + slot] * stride;
        pf_pot_rows(h, own, first, end, mask, base, rows);
    }
    // The second warp fetches this batch's offsets (at most 32)
    // while the first follows the seat-to-slot mappings.
    __shared__ u32 batch_offsets[32];
    u32 j = h - 32;
    if (j < sample_count)
        batch_offsets[j] = offsets[sample_start + j] - offsets[sample_start];
    __syncthreads();
    if (h >= NC) return;
    size_t at = (size_t)val_slot[nd] * NC + h;
    float value = val[at];
    for (u32 k = first; k < end; k++) {
        int n = __popc((u32)mask[k]) - 1;
        if (!(mask[k] & own) || n < fewest) break;
        const u32* bases = rows[k - first];
        float scale = prob * amount[k];
        float sum;
        // Same ascending q, sample and Gauss loops as pf_side_pot_sum.
        // The packed reader obtains hi as lo + 1; it never reads upper.
        #define PRICE(Q,O) pf_static_init<Q,O>(h, bases, cdf, hand, nullptr, sample_start, sample_count, 0.f, batch_offsets)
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
        value += scale * sum / (float)samples;
    }
    val[at] = value;
}
