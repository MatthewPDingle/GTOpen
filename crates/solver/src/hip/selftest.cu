// Small kernels that check, on the card itself, what the engines' kernels take
// for granted. All but st_far run before the first solve of a process;
// hip-check runs that one too. Compiled after prelude.h.

// Eleven words per thread of one 128-thread block: the wave's width, the lane,
// its number (thread + 1) shuffled in every way the kernels shuffle one, and
// two votes. In the first only the first wave says no, all of it; in the
// second one lane alone does, in the last two waves.
extern "C" __global__ void st_warp(unsigned int* out)
{
    const unsigned int all = 0xffffffffu;
    int t = threadIdx.x;
    unsigned int whole = (unsigned int)t + 1u;
    float mine = (float)whole;
    unsigned int* o = out + 11 * t;
    o[0] = (unsigned int)__builtin_amdgcn_wavefrontsize();
    o[1] = (unsigned int)__lane_id();
    o[2] = (unsigned int)__shfl_up_sync(all, mine, 1);
    o[3] = (unsigned int)__shfl_up_sync(all, mine, 16);
    o[4] = (unsigned int)__shfl_down_sync(all, mine, 1);
    o[5] = (unsigned int)__shfl_down_sync(all, mine, 16);
    o[6] = __shfl_xor_sync(all, whole, 1);
    o[7] = __shfl_xor_sync(all, whole, 16);
    o[8] = (unsigned int)__shfl_sync(all, mine, 31);
    o[9] = __shfl_sync(all, whole, 0);
    o[10] = (__all_sync(all, t >= 32) ? 1u : 0u) | (__all_sync(all, t < 64 || t % 32 != 5) ? 2u : 0u);
}

// Shared memory of a size given at launch next to a fixed array, and barriers:
// every block adds up `n` numbers and writes sum + block number.
extern "C" __global__ void st_shared(const float* in, float* out, int n)
{
    extern __shared__ float st_dynamic[];
    __shared__ float st_parts[256];
    for (int i = threadIdx.x; i < n; i += blockDim.x) st_dynamic[n - 1 - i] = in[i];
    __syncthreads();
    float sum = 0.f;
    for (int i = threadIdx.x; i < n; i += blockDim.x) sum += st_dynamic[i];
    st_parts[threadIdx.x] = sum;
    __syncthreads();
    for (int step = blockDim.x >> 1; step > 0; step >>= 1) {
        if ((int)threadIdx.x < step) st_parts[threadIdx.x] += st_parts[threadIdx.x + step];
        __syncthreads();
    }
    if (threadIdx.x == 0) out[blockIdx.x] = st_parts[0] + (float)blockIdx.x;
}

// Arguments of every width the kernels take, in an order that needs padding.
extern "C" __global__ void st_args(
    unsigned long long* out, int a, const float* p, float b, long long c, int d)
{
    if (blockIdx.x == 0 && threadIdx.x == 0) {
        out[0] = (unsigned long long)(long long)a;
        out[1] = (unsigned long long)p;
        out[2] = (unsigned long long)__float_as_uint(b);
        out[3] = (unsigned long long)c;
        out[4] = (unsigned long long)(long long)d;
        out[5] = sizeof(void*);
    }
}

// Element offsets past 32 bits' worth of bytes: base[off + i] = tag + i.
extern "C" __global__ void st_far(float* base, unsigned long long off, float tag, int n)
{
    for (int i = blockIdx.x * blockDim.x + threadIdx.x; i < n; i += gridDim.x * blockDim.x)
        base[off + (unsigned long long)i] = tag + (float)i;
}
