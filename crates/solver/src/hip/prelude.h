// Put in front of the engines' kernels when they are compiled for an AMD card.
//
// The kernels are written for CUDA and stay as they are. AMD's compiler knows
// CUDA's language but none of its names: those are in the headers of HIP, which
// come with AMD's SDK and not with the graphics driver. What the kernels use is
// set here the way HIP 7.2 does it (hip/amd_detail, MIT license), so the driver
// alone is enough. Its compiler makes the same machine code of it as with HIP's
// headers, but for the shuffles. CUDA never sees this file.

#define __global__ __attribute__((global))
#define __device__ __attribute__((device))
#define __shared__ __attribute__((shared))
#define __constant__ __attribute__((constant))
#define __forceinline__ inline __attribute__((always_inline))
// (how many blocks should fit on the card at a time is for NVIDIA's compiler)
#define __launch_bounds__(threads, ...) __attribute__((amdgpu_flat_work_group_size(1, threads)))
// The functions CUDA is told to leave apart become part of their kernels here:
// only then does the compiler see which addresses lie in shared memory, and an
// AMD card is slow at reading one that can lie there or not.
#define __noinline__ __forceinline__
#define GTO_HERE static __device__ __forceinline__

typedef __SIZE_TYPE__ size_t;

struct __attribute__((aligned(8))) uint2 { unsigned int x, y; };
struct float3 { float x, y, z; };
GTO_HERE float3 make_float3(float x, float y, float z) { return {x, y, z}; }

// from the compiler's own library
extern "C" {
__device__ __attribute__((const)) size_t __ockl_get_local_id(unsigned int);
__device__ __attribute__((const)) size_t __ockl_get_group_id(unsigned int);
__device__ __attribute__((const)) size_t __ockl_get_local_size(unsigned int);
__device__ __attribute__((const)) size_t __ockl_get_num_groups(unsigned int);
__device__ __attribute__((const)) unsigned int __ockl_clz_u32(unsigned int);
__device__ __attribute__((const)) bool __ockl_wfall_i32(int);
}

// where a thread is
#define GTO_PLACE(name, ask)                                                                       \
    struct gto_##name {                                                                            \
        __declspec(property(get = get_x)) unsigned int x;                                          \
        __declspec(property(get = get_y)) unsigned int y;                                          \
        __declspec(property(get = get_z)) unsigned int z;                                          \
        GTO_HERE unsigned int get_x() { return ask(0); }                                           \
        GTO_HERE unsigned int get_y() { return ask(1); }                                           \
        GTO_HERE unsigned int get_z() { return ask(2); }                                           \
    };                                                                                             \
    extern const __device__ __attribute__((weak)) gto_##name name;
GTO_PLACE(threadIdx, __ockl_get_local_id)
GTO_PLACE(blockIdx, __ockl_get_group_id)
GTO_PLACE(blockDim, __ockl_get_local_size)
GTO_PLACE(gridDim, __ockl_get_num_groups)

// numbers
GTO_HERE float expf(float x) { return __builtin_expf(x); }
GTO_HERE float logf(float x) { return __builtin_logf(x); }
GTO_HERE float sqrtf(float x) { return __builtin_sqrtf(x); }
GTO_HERE float __fsqrt_rn(float x) { return __builtin_sqrtf(x); }
GTO_HERE float fmaf(float x, float y, float z) { return __builtin_fmaf(x, y, z); }
GTO_HERE float fabsf(float x) { return __builtin_fabsf(x); }
GTO_HERE float floorf(float x) { return __builtin_floorf(x); }
GTO_HERE float roundf(float x) { return __builtin_roundf(x); }
GTO_HERE float rintf(float x) { return __builtin_rintf(x); }
GTO_HERE float fminf(float x, float y) { return __builtin_fminf(x, y); }
GTO_HERE float fmaxf(float x, float y) { return __builtin_fmaxf(x, y); }
GTO_HERE bool isfinite(float x) { return __builtin_isfinite(x); }
GTO_HERE bool isnan(float x) { return __builtin_isnan(x); }
GTO_HERE int abs(int x) { return __builtin_abs(x); }
GTO_HERE int min(int x, int y) { return x < y ? x : y; }
GTO_HERE int max(int x, int y) { return x > y ? x : y; }
GTO_HERE unsigned int min(unsigned int x, unsigned int y) { return x < y ? x : y; }
GTO_HERE unsigned int max(unsigned int x, unsigned int y) { return x > y ? x : y; }
GTO_HERE unsigned int __popc(unsigned int x) { return __builtin_popcount(x); }
GTO_HERE int __clz(int x) { return __ockl_clz_u32((unsigned int)x); }
GTO_HERE int __ffs(unsigned int x) { return (x == 0 ? -1 : __builtin_ctz(x)) + 1; }
GTO_HERE int __ffsll(unsigned long long x) { return (x == 0 ? -1 : __builtin_ctzll(x)) + 1; }
GTO_HERE unsigned int __float_as_uint(float x)
{
    unsigned int bits;
    __builtin_memcpy(&bits, &x, sizeof(bits));
    return bits;
}
GTO_HERE float __uint_as_float(unsigned int bits)
{
    float x;
    __builtin_memcpy(&x, &bits, sizeof(x));
    return x;
}
GTO_HERE float __int_as_float(int bits) { return __uint_as_float((unsigned int)bits); }
GTO_HERE int __float2int_rn(float x) { return (int)__builtin_rintf(x); }
GTO_HERE float frexpf(float x, int* exponent)
{
    *exponent = __builtin_amdgcn_frexp_expf(x);
    return __builtin_amdgcn_frexp_mantf(x);
}
GTO_HERE float ldexpf(float x, int exponent) { return __builtin_amdgcn_ldexpf(x, exponent); }
// Each of these is rounded by itself. Left to the compiler, a product and the
// sum behind it become one operation.
GTO_HERE float __fadd_rn(float x, float y)
{
#pragma clang fp contract(off)
    return x + y;
}
GTO_HERE float __fsub_rn(float x, float y)
{
#pragma clang fp contract(off)
    return x - y;
}
GTO_HERE float __fmul_rn(float x, float y)
{
#pragma clang fp contract(off)
    return x * y;
}
GTO_HERE float __fmaf_rn(float x, float y, float z) { return __builtin_fmaf(x, y, z); }

// the threads of a block, and of all blocks
GTO_HERE void __syncthreads()
{
    __builtin_amdgcn_fence(__ATOMIC_RELEASE, "workgroup");
    __builtin_amdgcn_s_barrier();
    __builtin_amdgcn_fence(__ATOMIC_ACQUIRE, "workgroup");
}
GTO_HERE void __syncwarp()
{
    __builtin_amdgcn_fence(__ATOMIC_RELEASE, "wavefront");
    __builtin_amdgcn_wave_barrier();
    __builtin_amdgcn_fence(__ATOMIC_ACQUIRE, "wavefront");
}
// (compilers from before ROCm 7 do not know this word and are that careful by themselves)
#if __has_cpp_attribute(clang::atomic)
#define GTO_ANY_MEMORY [[clang::atomic(fine_grained_memory, remote_memory)]]
#else
#define GTO_ANY_MEMORY
#endif
GTO_HERE float atomicAdd(float* to, float x)
{
    GTO_ANY_MEMORY {
        return __hip_atomic_fetch_add(to, x, __ATOMIC_RELAXED, __HIP_MEMORY_SCOPE_AGENT);
    }
}
GTO_HERE unsigned int atomicAdd(unsigned int* to, unsigned int x)
{
    return __hip_atomic_fetch_add(to, x, __ATOMIC_RELAXED, __HIP_MEMORY_SCOPE_AGENT);
}
GTO_HERE unsigned int atomicMin(unsigned int* to, unsigned int x)
{
    return __hip_atomic_fetch_min(to, x, __ATOMIC_RELAXED, __HIP_MEMORY_SCOPE_AGENT);
}
GTO_HERE unsigned int atomicExch(unsigned int* to, unsigned int x)
{
    return __hip_atomic_exchange(to, x, __ATOMIC_RELAXED, __HIP_MEMORY_SCOPE_AGENT);
}
GTO_HERE unsigned int atomicCAS(unsigned int* to, unsigned int was, unsigned int x)
{
    __hip_atomic_compare_exchange_strong(
        to, &was, x, __ATOMIC_RELAXED, __ATOMIC_RELAXED, __HIP_MEMORY_SCOPE_AGENT);
    return was;
}

// The threads of a warp. The mask CUDA wants is not needed: the kernels only
// shuffle and vote with every lane of a 32-wide warp taking part, which is why
// the host refuses a card or a build whose waves are not 32 wide (selftest.cu).
#if !__has_builtin(__builtin_amdgcn_wavefrontsize) // before ROCm 7
#define __builtin_amdgcn_wavefrontsize() __AMDGCN_WAVEFRONT_SIZE
#endif
GTO_HERE int __lane_id() { return __builtin_amdgcn_mbcnt_lo(-1, 0); }
template <class T>
__device__ inline T gto_of(int lane, __attribute__((maybe_undef)) T x)
{
    union {
        int bits;
        T value;
    } it;
    it.value = x;
    it.bits = __builtin_amdgcn_ds_bpermute(lane << 2, it.bits);
    return it.value;
}
// (where there is no such lane, a thread gets its own value)
#define __shfl_sync(mask, x, lane) gto_of((lane) & 31, (x))
#define __shfl_up_sync(mask, x, by) gto_of(__lane_id() < (by) ? __lane_id() : __lane_id() - (by), (x))
#define __shfl_down_sync(mask, x, by) gto_of(__lane_id() + (by) > 31 ? __lane_id() : __lane_id() + (by), (x))
#define __shfl_xor_sync(mask, x, lanes) gto_of(__lane_id() ^ (lanes), (x))
#define __ballot_sync(mask, x) __builtin_amdgcn_ballot_w32((x) != 0)
#define __any_sync(mask, x) (__ballot_sync(mask, x) != 0)
#define __all_sync(mask, x) __ockl_wfall_i32(x)

// Whether any thread of the block says so: the waves write their votes down, one
// word each, and everybody reads them.
GTO_HERE int __syncthreads_or(int x)
{
    __shared__ unsigned int votes[1024 / 32];
    unsigned int threads = blockDim.x * blockDim.y * blockDim.z;
    unsigned int thread = threadIdx.x + blockDim.x * (threadIdx.y + blockDim.y * threadIdx.z);
    __syncthreads(); // (the last votes are read)
    votes[thread / 32] = __ballot_sync(0xffffffffu, x);
    __syncthreads();
    unsigned int any = 0;
    for (unsigned int wave = 0; wave < (threads + 31) / 32; wave++) any |= votes[wave];
    return any != 0;
}
