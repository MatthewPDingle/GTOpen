// A leaf net on the card, run on a chunk of terminals at a time: the shared
// middle of the two learned refreshes (leafnet.cu for flops two players see,
// leaf3.cu for three). Both build one feature row per terminal before it and
// turn the members' summed output into corrections after it.
//
//  1. pf_net_normalize: expand the features to one ensemble member's inputs
//     (the heads-up net may add 338 "near zero" ones) and apply `(v - mu) / sd`.
//  2. pf_net_linear: tiled 64x64x16 FP32 GEMM + bias + optional ReLU +
//     optional accumulate across ensemble members.

typedef unsigned int u32;
#define NEAR_ZERO_TAU 0.02f

// Normalize the features for one ensemble member. Inputs past the features
// (in_dim > feat_dim) are "near zero" flags of the first ones, the ranges.
// Grid: (count, 1, 1), block: (256, 1, 1).
extern "C" __global__ void pf_net_normalize(
    const u32* __restrict__ active,
    const float* __restrict__ feat,
    const float* __restrict__ mu,
    const float* __restrict__ sd,
    u32 count, int feat_dim, int in_dim,
    float* h0_out)
{
    u32 i = blockIdx.x;
    if (i >= count) return;
    u32 is_act = active[i];
    const float* x = feat + (size_t)i * feat_dim;
    float* dst = h0_out + (size_t)i * in_dim;
    for (int j = (int)threadIdx.x; j < in_dim; j += (int)blockDim.x) {
        if (!is_act) {
            dst[j] = 0.f;
            continue;
        }
        float v;
        if (j < feat_dim) {
            v = x[j];
        } else {
            float w = fminf(fmaxf(x[j - feat_dim], 0.f), 1.f);
            v = expf(-w / NEAR_ZERO_TAU);
        }
        dst[j] = (v - mu[j]) / sd[j];
    }
}

// Tiled 64x64x16 FP32 GEMM: Y[M, N] = X[M, K] * W[K, N] + bias[N],
// with optional ReLU and optional accumulation into Y (for ensemble summing).
// Launch: block = (16, 16, 1), grid = ((N + 63) / 64, (M + 63) / 64, 1).
extern "C" __global__ void pf_net_linear(
    const float* __restrict__ X,
    const float* __restrict__ W,
    const float* __restrict__ bias,
    float* Y,
    int M, int K, int N,
    int relu, int accumulate)
{
    __shared__ float As[64][17];
    __shared__ float Bs[16][64];

    int tx = (int)threadIdx.x;
    int ty = (int)threadIdx.y;
    int tid = ty * 16 + tx;
    int row_block = (int)blockIdx.y * 64;
    int col_block = (int)blockIdx.x * 64;

    float acc[4][4];
    #pragma unroll
    for (int i = 0; i < 4; i++)
        #pragma unroll
        for (int j = 0; j < 4; j++)
            acc[i][j] = 0.f;

    int a_row0 = tid >> 4;   // 0..15
    int a_col  = tid & 15;   // 0..15
    int b_row0 = tid >> 6;   // 0..3
    int b_col  = tid & 63;   // 0..63
    int gc_b   = col_block + b_col;

    for (int kb = 0; kb < K; kb += 16) {
        int gk_a = kb + a_col;
        #pragma unroll
        for (int s = 0; s < 64; s += 16) {
            int lr = a_row0 + s;
            int gr = row_block + lr;
            As[lr][a_col] = (gr < M && gk_a < K) ? X[(size_t)gr * K + gk_a] : 0.f;
        }
        #pragma unroll
        for (int s = 0; s < 16; s += 4) {
            int lr = b_row0 + s;
            int gk = kb + lr;
            Bs[lr][b_col] = (gk < K && gc_b < N) ? W[(size_t)gk * N + gc_b] : 0.f;
        }
        __syncthreads();

        #pragma unroll
        for (int kk = 0; kk < 16; kk++) {
            float a0 = As[ty * 4 + 0][kk];
            float a1 = As[ty * 4 + 1][kk];
            float a2 = As[ty * 4 + 2][kk];
            float a3 = As[ty * 4 + 3][kk];
            float b0 = Bs[kk][tx * 4 + 0];
            float b1 = Bs[kk][tx * 4 + 1];
            float b2 = Bs[kk][tx * 4 + 2];
            float b3 = Bs[kk][tx * 4 + 3];
            acc[0][0] += a0 * b0; acc[0][1] += a0 * b1; acc[0][2] += a0 * b2; acc[0][3] += a0 * b3;
            acc[1][0] += a1 * b0; acc[1][1] += a1 * b1; acc[1][2] += a1 * b2; acc[1][3] += a1 * b3;
            acc[2][0] += a2 * b0; acc[2][1] += a2 * b1; acc[2][2] += a2 * b2; acc[2][3] += a2 * b3;
            acc[3][0] += a3 * b0; acc[3][1] += a3 * b1; acc[3][2] += a3 * b2; acc[3][3] += a3 * b3;
        }
        __syncthreads();
    }

    float bv[4];
    #pragma unroll
    for (int j = 0; j < 4; j++) {
        int gc = col_block + tx * 4 + j;
        bv[j] = gc < N ? bias[gc] : 0.f;
    }
    #pragma unroll
    for (int i = 0; i < 4; i++) {
        int gr = row_block + ty * 4 + i;
        if (gr >= M) continue;
        #pragma unroll
        for (int j = 0; j < 4; j++) {
            int gc = col_block + tx * 4 + j;
            if (gc >= N) continue;
            float v = acc[i][j] + bv[j];
            if (relu && v < 0.f) v = 0.f;
            size_t out_idx = (size_t)gr * N + gc;
            if (accumulate) Y[out_idx] += v;
            else Y[out_idx] = v;
        }
    }
}
