// Fused evaluation reader for `large_game::lg_eval_group` (and `cohort_reuse`):
// prices all K live seats (3..=9) of a multiway terminal in one pass per batch,
// loading each live seat's packed CDF row once and forming all leave-one-out
// products via prefix/suffix scans (no division, safe when any factor is zero).
template<int Q, int K>
__device__ __forceinline__ void pf_all_seats_sum(
    u32 h, const u32* bases, u32 active_opp_mask, const float* __restrict__ cdf,
    const u32* __restrict__ hand_tbl, const u32* batch_offsets,
    u32 sample_start, u32 sample_count, float* sum)
{
    #pragma unroll
    for (int j = 0; j < K; j++) sum[j] = 0.f;

    #ifdef __CUDACC_RTC__
    #pragma unroll 1
    #endif
    for (u32 local = 0; local < sample_count; local++) {
        u32 lo = hand_tbl[(sample_start + local) * NC + h];
        u32 off = batch_offsets[local] + lo;
        float less[K], tied[K];
        float any_tied = 0.f;
        #pragma unroll
        for (int j = 0; j < K; j++) {
            if ((active_opp_mask >> j) & 1u) {
                size_t idx = (size_t)bases[j] + off;
                float a = cdf[idx];
                float t = fmaxf(0.f, cdf[idx + 1] - a);
                less[j] = a;
                tied[j] = t;
                any_tied += t;
            } else {
                less[j] = 0.f;
                tied[j] = 0.f;
            }
        }
        if (__all_sync(__activemask(), any_tied == 0.f)) {
            float pref[K];
            pref[0] = 1.f;
            #pragma unroll
            for (int j = 1; j < K; j++) pref[j] = pref[j - 1] * less[j - 1];
            float suff = 1.f;
            #pragma unroll
            for (int j = K - 1; j >= 0; j--) {
                sum[j] += pref[j] * suff;
                suff *= less[j];
            }
        } else {
            #pragma unroll
            for (int t = 0; t < Q; t++) {
                float point = Q == 2 ? PF_MW_T2[t] : Q == 3 ? PF_MW_T3[t]
                            : Q == 4 ? PF_MW_T4[t] : PF_MW_T[t];
                float weight = Q == 2 ? PF_MW_W2[t] : Q == 3 ? PF_MW_W3[t]
                             : Q == 4 ? PF_MW_W4[t] : PF_MW_W[t];
                float pref[K];
                pref[0] = 1.f;
                #pragma unroll
                for (int j = 1; j < K; j++) {
                    pref[j] = pref[j - 1] * (less[j - 1] + point * tied[j - 1]);
                }
                float suff = 1.f;
                #pragma unroll
                for (int j = K - 1; j >= 0; j--) {
                    sum[j] += weight * (pref[j] * suff);
                    suff *= (less[j] + point * tied[j]);
                }
            }
        }
    }
}

extern "C" __global__ void pf_static_terminal_all_seats(
    const u32* __restrict__ terms, int seat_start, int seat_count, int np,
    const int* __restrict__ live, const float* __restrict__ pots,
    const float* __restrict__ invested, const u32* __restrict__ reach_src,
    const unsigned long long* __restrict__ prob_ptrs,
    const u32* __restrict__ slots, const float* __restrict__ cdf,
    const u32* __restrict__ hand_tbl, const u32* __restrict__ aliases,
    u32 row_stride, const u32* __restrict__ sample_offsets,
    u32 sample_start, u32 sample_count, u32 samples,
    const u32* __restrict__ val_slot,
    const unsigned long long* __restrict__ val_ptrs)
{
    u32 nd = terms[blockIdx.x];
    u32 lv = (u32)live[nd];
    int k_live = __popc(lv);
    if (k_live < 3) return;

    __shared__ u32 s_bases[9];
    __shared__ float s_prob[9];
    __shared__ int s_seat[9];
    __shared__ int s_group[9];
    __shared__ u32 batch_offsets[32];

    u32 h = threadIdx.x;
    if (h < (u32)np && ((lv >> h) & 1u)) {
        int idx = __popc(lv & ((1u << h) - 1u));
        u32 slot = slots[reach_src[(size_t)nd * np + h]];
        s_bases[idx] = aliases[slot] * row_stride;
        s_seat[idx] = (int)h;
        int g = (int)h - seat_start;
        if (g >= 0 && g < seat_count) {
            const float* pp = (const float*)prob_ptrs[g];
            s_prob[idx] = pp[blockIdx.x];
            s_group[idx] = g;
        } else {
            s_prob[idx] = 0.f;
            s_group[idx] = -1;
        }
    }
    if (h < sample_count) {
        batch_offsets[h] = sample_offsets[sample_start + h] - sample_offsets[sample_start];
    }
    __syncthreads();
    if (h >= NC) return;

    u32 any_pos = 0u;
    for (int j = 0; j < k_live; j++) {
        if (s_prob[j] > 0.f) any_pos |= (1u << j);
    }
    size_t at = (size_t)val_slot[nd] * NC + h;
    if (any_pos == 0u) {
        if (sample_start == 0u) {
            for (int j = 0; j < k_live; j++) {
                int g = s_group[j];
                if (g >= 0) ((float*)val_ptrs[g])[at] = 0.f;
            }
        }
        return;
    }

    // Seat j's CDF is needed iff some *other* live seat in this group has prob > 0
    // (which guarantees seat j's reach_mass > 0 and its CDF row was written).
    u32 active_opp_mask = 0u;
    for (int j = 0; j < k_live; j++) {
        if (any_pos & ~(1u << j)) active_opp_mask |= (1u << j);
    }

    float sum[9];
    #define RUN_ALL(Q, K) pf_all_seats_sum<Q, K>(h, s_bases, active_opp_mask, cdf, hand_tbl, batch_offsets, sample_start, sample_count, sum)
    switch (k_live) {
        case 3: RUN_ALL(2, 3); break;
        case 4: RUN_ALL(2, 4); break;
        case 5: RUN_ALL(3, 5); break;
        case 6: RUN_ALL(3, 6); break;
        case 7: RUN_ALL(4, 7); break;
        case 8: RUN_ALL(4, 8); break;
        default: RUN_ALL(5, 9); break;
    }
    #undef RUN_ALL

    float pot_inv_samples = pots[nd] / (float)samples;
    for (int j = 0; j < k_live; j++) {
        int g = s_group[j];
        if (g < 0) continue;
        float* vp = (float*)val_ptrs[g];
        float prob = s_prob[j];
        if (prob <= 0.f) {
            if (sample_start == 0u) vp[at] = 0.f;
        } else {
            float inc = prob * pot_inv_samples * sum[j];
            if (sample_start == 0u)
                vp[at] = inc - prob * invested[(size_t)nd * np + s_seat[j]];
            else
                vp[at] += inc;
        }
    }
}
