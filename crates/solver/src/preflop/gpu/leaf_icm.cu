// The payout net on the card (preflop/leaf_icm.rs is the reference): what
// tournament payouts and bounties change about each learned flop, as a share
// of the pot. Runs between the leaf net and pf_leaf_finalize (leafnet.cu) and
// adds to the shift that pf_leaf_finalize adds to the clamped output.
//
// WIDTH and POOL, the net's layer sizes, are defined in front of this text.

typedef unsigned int u32;
#define NC 169
#define FEAT_DIM 686
#define OUT_DIM 338
#define HAND 8
#define TABLE 13
#define ADDS 6
#define PER_SIDE 24 // table, adds, gap (2), bounds (2), the all-in chance
#define HEAD (HAND + 2 * POOL + TABLE)
// one member's weights: every layer's (input by input), then its biases
#define HAND0 0
#define HAND1 (HAND0 + (HAND + 1) * WIDTH)
#define HEAD0 (HAND1 + (WIDTH + 1) * POOL)
#define HEAD1 (HEAD0 + (HEAD + 1) * WIDTH)
#define HEAD2 (HEAD1 + (WIDTH + 1) * WIDTH)
#define MEMBER (HEAD2 + (WIDTH + 1) * (ADDS + 1))
#define THREADS 192
#define WARPS (THREADS / 32)

// out = bias + x * w for a layer of `rows` inputs and `cols` outputs.
template <int rows, int cols>
__device__ __forceinline__ void dense(const float* __restrict__ w, const float* x, float* out)
{
    for (int j = 0; j < cols; j++) out[j] = w[rows * cols + j];
    for (int i = 0; i < rows; i++) {
        float v = x[i];
        if (v == 0.f) continue;
        for (int j = 0; j < cols; j++) out[j] += v * w[i * cols + j];
    }
}

// One block (192 threads, a class each) per learned leaf in the chunk.
extern "C" __global__ void pf_leaf_icm(
    const u32* __restrict__ active,
    const float* __restrict__ feat,
    const float* __restrict__ out_sum,
    const float* __restrict__ room,
    const float* __restrict__ flops,
    const float* __restrict__ weights,
    const float* __restrict__ cards, // per class: six inputs and its pool weight
    u32 count, int members, int leaf_members, int add,
    float* shift)
{
    u32 i = blockIdx.x;
    if (i >= count || !active[i]) return;
    __shared__ float part[WARPS][2 * POOL + 2];
    __shared__ float both[2 * POOL];
    __shared__ float first[2][WIDTH];

    int h = (int)threadIdx.x;
    bool on = h < NC;
    const float* flop = flops + (size_t)i * 2 * PER_SIDE;
    float x[2][HAND];
    float share[2] = { 0.f, 0.f }, mass[2] = { 0.f, 0.f }, sum[2] = { 0.f, 0.f };
    if (on) {
        const float* row = feat + (size_t)i * FEAT_DIM;
        const float* card = cards + h * (HAND - 1);
        float r = room[i];
        for (int side = 0; side < 2; side++) {
            float b = row[2 * NC + side * NC + h];
            float v = out_sum[(size_t)i * OUT_DIM + side * NC + h];
            if (leaf_members > 1) v *= 1.f / (float)leaf_members;
            share[side] = b + (isfinite(v) ? fminf(fmaxf(v, -r - b), 1.f + r - b) : 0.f);
            x[side][0] = row[side * NC + h];
            x[side][1] = share[side] - 0.5f;
            for (int k = 0; k < HAND - 2; k++) x[side][2 + k] = card[k];
            mass[side] = x[side][0] * card[HAND - 2];
        }
    }

    for (int m = 0; m < members; m++) {
        const float* w = weights + (size_t)m * MEMBER;
        // each range's average over its hands
        float e[2 * POOL + 2];
        for (int k = 0; k < 2 * POOL + 2; k++) e[k] = 0.f;
        if (on) {
            for (int side = 0; side < 2; side++) {
                if (!(mass[side] > 0.f)) continue;
                float a[WIDTH], p[POOL];
                dense<HAND, WIDTH>(w + HAND0, x[side], a);
                for (int j = 0; j < WIDTH; j++) a[j] = fmaxf(a[j], 0.f);
                dense<WIDTH, POOL>(w + HAND1, a, p);
                for (int k = 0; k < POOL; k++) e[side * POOL + k] = mass[side] * p[k];
                e[2 * POOL + side] = mass[side];
            }
        }
        for (int k = 0; k < 2 * POOL + 2; k++) {
            float v = e[k];
            for (int off = 16; off > 0; off >>= 1) v += __shfl_down_sync(0xffffffffu, v, off);
            if ((h & 31) == 0) part[h >> 5][k] = v;
        }
        __syncthreads();
        for (int k = h; k < 2 * POOL; k += THREADS) {
            float v = 0.f, all = 0.f;
            for (int q = 0; q < WARPS; q++) {
                v += part[q][k];
                all += part[q][2 * POOL + k / POOL];
            }
            both[k] = v / fmaxf(all, 1e-6f);
        }
        __syncthreads();
        // the part of the head's first layer that all hands of a player share
        for (int q = h; q < 2 * WIDTH; q += THREADS) {
            int side = q / WIDTH, j = q % WIDTH;
            const float* l = w + HEAD0;
            const float* table = flop + side * PER_SIDE;
            float v = l[HEAD * WIDTH + j];
            for (int k = 0; k < POOL; k++) {
                v += both[side * POOL + k] * l[(HAND + k) * WIDTH + j];
                v += both[(1 - side) * POOL + k] * l[(HAND + POOL + k) * WIDTH + j];
            }
            for (int k = 0; k < TABLE; k++) v += table[k] * l[(HAND + 2 * POOL + k) * WIDTH + j];
            first[side][j] = v;
        }
        __syncthreads();
        if (on) {
            for (int side = 0; side < 2; side++) {
                float a[WIDTH], b[WIDTH], out[ADDS + 1];
                for (int j = 0; j < WIDTH; j++) a[j] = first[side][j];
                for (int k = 0; k < HAND; k++) {
                    float v = x[side][k];
                    for (int j = 0; j < WIDTH; j++) a[j] += v * w[HEAD0 + k * WIDTH + j];
                }
                for (int j = 0; j < WIDTH; j++) a[j] = fmaxf(a[j], 0.f);
                dense<WIDTH, WIDTH>(w + HEAD1, a, b);
                for (int j = 0; j < WIDTH; j++) b[j] = fmaxf(b[j], 0.f);
                dense<WIDTH, ADDS + 1>(w + HEAD2, b, out);
                const float* adds = flop + side * PER_SIDE + TABLE;
                const float* rest = adds + ADDS;
                float all_in = rest[4];
                float gap = rest[0] + rest[1] * share[side];
                float v = 0.f;
                for (int k = 0; k < ADDS; k++) v += out[k] * adds[k];
                float logit = logf(all_in / (1.f - all_in));
                v += (1.f / (1.f + expf(-(logit + out[ADDS]))) - all_in) * gap;
                sum[side] += v;
            }
        }
        __syncthreads();
    }

    if (!on) return;
    for (int side = 0; side < 2; side++) {
        // the difference in money as a difference in share (PayoutFlop::in_share)
        const float* rest = flop + side * PER_SIDE + TABLE + ADDS;
        float all_in = rest[4];
        float slope = 1.f + all_in * rest[1];
        float more = sum[side] / (float)members;
        float worth = share[side] + all_in * (rest[0] + rest[1] * share[side]);
        float v = 0.f;
        if (slope > 1e-6f && isfinite(more)) {
            v = fminf(fmaxf(more, fminf(rest[2] - worth, 0.f)), fmaxf(rest[3] - worth, 0.f)) / slope;
        }
        float* dst = shift + (size_t)i * OUT_DIM + side * NC + h;
        *dst = add ? *dst + v : v;
    }
}
