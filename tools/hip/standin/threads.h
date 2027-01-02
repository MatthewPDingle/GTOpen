// Put in front of a kernel file to run it on the CPU: the words of CUDA
// the kernels use, and a scheduler that runs the threads of a block in turn,
// each until its next barrier. Compiled by engine.h, not part of GTOpen.
#pragma once
#include <dispatch/dispatch.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <vector>

#define __global__ __attribute__((visibility("default")))
#define __device__
#define __forceinline__ inline __attribute__((always_inline))
#define __shared__ static thread_local
#define __constant__ static const
#define __launch_bounds__(...)
#define __noinline__ __attribute__((noinline))

struct gto_dim { unsigned int x, y, z; };
struct uint2 { unsigned int x, y; };
struct float3 { float x, y, z; };
static inline float3 make_float3(float x, float y, float z) { return {x, y, z}; }
static thread_local gto_dim threadIdx, blockIdx, blockDim, gridDim;
static thread_local char* gto_dynamic;
// The thread's number in its block, row after row: it decides warp and lane.
static thread_local unsigned int gto_number;
static inline void gto_turn_of(unsigned int t)
{
    gto_number = t;
    threadIdx = {t % blockDim.x, t / blockDim.x, 0};
}

// ---- one stack per thread of a block, switched by hand (arm64)
extern "C" void gto_switch(void** save, void* to);
__asm__(R"(
.p2align 2
.private_extern _gto_switch
_gto_switch:
    stp x19, x20, [sp, #-160]!
    stp x21, x22, [sp, #16]
    stp x23, x24, [sp, #32]
    stp x25, x26, [sp, #48]
    stp x27, x28, [sp, #64]
    stp x29, x30, [sp, #80]
    stp d8, d9, [sp, #96]
    stp d10, d11, [sp, #112]
    stp d12, d13, [sp, #128]
    stp d14, d15, [sp, #144]
    mov x9, sp
    str x9, [x0]
    mov sp, x1
    ldp x21, x22, [sp, #16]
    ldp x23, x24, [sp, #32]
    ldp x25, x26, [sp, #48]
    ldp x27, x28, [sp, #64]
    ldp x29, x30, [sp, #80]
    ldp d8, d9, [sp, #96]
    ldp d10, d11, [sp, #112]
    ldp d12, d13, [sp, #128]
    ldp d14, d15, [sp, #144]
    ldp x19, x20, [sp], #160
    ret
)");

enum { GTO_MAX = 1024, GTO_STACK = 128 * 1024 };
enum gto_stop { GTO_DONE, GTO_BARRIER, GTO_SHUFFLE };

struct gto_block {
    void* main = nullptr;
    void* at[GTO_MAX];
    gto_stop stop[GTO_MAX];
    char* stacks = (char*)malloc((size_t)GTO_MAX * GTO_STACK);
    void (*kernel)(void**) = nullptr;
    void** arguments = nullptr;
    alignas(16) uint64_t lane[GTO_MAX];
};
static thread_local gto_block* gto_now;

static __attribute__((noinline)) void gto_wait(gto_stop why)
{
    gto_block* b = gto_now;
    unsigned int t = gto_number;
    b->stop[t] = why;
    gto_switch(&b->at[t], b->main);
    gto_turn_of(t);
}
static void gto_thread()
{
    gto_block* b = gto_now;
    unsigned int t = gto_number;
    b->kernel(b->arguments);
    b->stop[t] = GTO_DONE;
    gto_switch(&b->at[t], b->main);
    abort();
}

static void gto_run_block(const char* name)
{
    gto_block* b = gto_now;
    unsigned int n = blockDim.x * blockDim.y;
    for (unsigned int t = 0; t < n; t++) {
        char* top = b->stacks + (size_t)(t + 1) * GTO_STACK - 160;
        memset(top, 0, 160);
        *(void**)(top + 88) = (void*)&gto_thread;
        b->at[t] = top;
        b->stop[t] = GTO_BARRIER;
    }
    for (bool waiting = true; waiting;) {
        // every warp up to the block's next barrier...
        for (unsigned int w = 0; w < n; w += GTO_WAVE) {
            unsigned int end = w + GTO_WAVE < n ? w + GTO_WAVE : n;
            for (unsigned int t = w; t < end; t++)
                if (b->stop[t] == GTO_BARRIER) b->stop[t] = GTO_SHUFFLE;
            for (unsigned int shuffling = 1; shuffling;) {
                shuffling = 0;
                for (unsigned int t = w; t < end; t++) {
                    if (b->stop[t] != GTO_SHUFFLE) continue;
                    gto_turn_of(t);
                    gto_switch(&b->main, b->at[t]);
                    shuffling += b->stop[t] == GTO_SHUFFLE;
                }
                // ...where a shuffle takes all of a warp's threads
                if (shuffling && shuffling != end - w) {
                    fprintf(stderr, "stand-in: %s: %u threads of a warp shuffle\n", name, shuffling);
                    abort();
                }
            }
        }
        waiting = false;
        for (unsigned int t = 0; t < n; t++) waiting |= b->stop[t] == GTO_BARRIER;
    }
}

static void gto_launch(const char* name, void (*kernel)(void**), void** arguments,
                       const unsigned int* grid, const unsigned int* block, size_t shared)
{
    if (block[0] * block[1] > GTO_MAX || block[2] != 1 || grid[2] != 1) abort();
    gto_dim g = {grid[0], grid[1], 1}, bd = {block[0], block[1], 1};
    const unsigned int blocks = g.x * g.y;
    const char* many = getenv("STANDIN_THREADS");
    const unsigned int workers = many ? atoi(many) : 3, step = 8;
    __block unsigned int next = 0;
    dispatch_apply(blocks <= step ? 1 : workers, DISPATCH_APPLY_AUTO, ^(size_t) {
        if (!gto_now) gto_now = new gto_block;
        std::vector<char> dynamic(shared + 64, (char)0x7f);
        gto_dynamic = dynamic.data();
        gto_now->kernel = kernel;
        gto_now->arguments = arguments;
        gridDim = g;
        blockDim = bd;
        for (;;) {
            unsigned int from = __atomic_fetch_add(&next, step, __ATOMIC_RELAXED);
            if (from >= blocks) break;
            for (unsigned int i = from; i < blocks && i < from + step; i++) {
                blockIdx = {i % g.x, i / g.x, 0};
                gto_run_block(name);
            }
        }
    });
}

// ---- what the kernels call
static inline void __syncthreads() { gto_wait(GTO_BARRIER); }
static inline void __syncwarp() { gto_wait(GTO_SHUFFLE); }
static inline unsigned int __lane_id() { return gto_number % GTO_WAVE; }
#define __builtin_amdgcn_wavefrontsize() GTO_WAVE

// Every thread of a warp lays its value down, then takes that of `lane`; its
// own where there is no such lane.
template <class T>
static inline T gto_shuffle(T value, unsigned int lane)
{
    gto_block* b = gto_now;
    unsigned int t = gto_number;
    memcpy(&b->lane[t], &value, sizeof value);
    __syncwarp();
    T got;
    memcpy(&got, &b->lane[lane < GTO_WAVE ? t - t % GTO_WAVE + lane : t], sizeof got);
    __syncwarp();
    return got;
}
// The mask says which threads take part: here always the whole warp.
static inline void gto_whole(unsigned int mask) { if (mask != 0xffffffffu) abort(); }
template <class T> static inline T __shfl_sync(unsigned int mask, T value, int lane) { gto_whole(mask); return gto_shuffle(value, (unsigned int)lane % GTO_WAVE); }
template <class T> static inline T __shfl_up_sync(unsigned int mask, T value, int delta) { gto_whole(mask); return gto_shuffle(value, __lane_id() - (unsigned int)delta); }
template <class T> static inline T __shfl_down_sync(unsigned int mask, T value, int delta) { gto_whole(mask); return gto_shuffle(value, __lane_id() + (unsigned int)delta); }
template <class T> static inline T __shfl_xor_sync(unsigned int mask, T value, int lanes) { gto_whole(mask); return gto_shuffle(value, __lane_id() ^ (unsigned int)lanes); }
static inline int __all_sync(unsigned int mask, int predicate)
{
    gto_whole(mask);
    gto_block* b = gto_now;
    unsigned int t = gto_number, first = t - t % GTO_WAVE, threads = blockDim.x * blockDim.y;
    b->lane[t] = predicate != 0;
    __syncwarp();
    int all = 1;
    for (unsigned int i = first; i < first + GTO_WAVE && i < threads; i++) all &= (int)b->lane[i];
    __syncwarp();
    return all;
}
static inline unsigned int __ballot_sync(unsigned int mask, int predicate)
{
    gto_whole(mask);
    gto_block* b = gto_now;
    unsigned int t = gto_number, first = t - t % GTO_WAVE, threads = blockDim.x * blockDim.y;
    b->lane[t] = predicate != 0;
    __syncwarp();
    unsigned int all = 0;
    for (unsigned int i = first; i < first + GTO_WAVE && i < threads; i++) all |= (unsigned int)(b->lane[i] != 0) << (i - first);
    __syncwarp();
    return all;
}
static inline int __ffsll(long long x) { return __builtin_ffsll(x); }
static inline int __any_sync(unsigned int mask, int predicate) { return __ballot_sync(mask, predicate) != 0; }
// The whole block votes. A thread that has ended takes no part any more.
static inline int __syncthreads_or(int predicate)
{
    gto_block* b = gto_now;
    unsigned int threads = blockDim.x * blockDim.y;
    b->lane[gto_number] = predicate != 0;
    __syncthreads();
    int any = 0;
    for (unsigned int i = 0; i < threads; i++) any |= b->stop[i] != GTO_DONE && b->lane[i];
    __syncthreads();
    return any;
}
// (these on the card's memory, where blocks meet that run at the same time)
static inline unsigned int atomicExch(unsigned int* at, unsigned int value)
{
    return __atomic_exchange_n(at, value, __ATOMIC_RELAXED);
}
static inline unsigned int atomicCAS(unsigned int* at, unsigned int old, unsigned int value)
{
    __atomic_compare_exchange_n(at, &old, value, false, __ATOMIC_RELAXED, __ATOMIC_RELAXED);
    return old;
}
static inline float __fsqrt_rn(float x) { return sqrtf(x); }
static inline int __popc(unsigned int u) { return __builtin_popcount(u); }
static inline int __ffs(int i) { return __builtin_ffs(i); }
static inline int __clz(int i) { return i ? __builtin_clz((unsigned int)i) : 32; }
// (in shared memory only: the threads of a block take turns)
static inline float atomicAdd(float* at, float value) { float old = *at; *at = old + value; return old; }
static inline unsigned int atomicOr(unsigned int* at, unsigned int bits) { unsigned int old = *at; *at = old | bits; return old; }
static inline unsigned int atomicAdd(unsigned int* at, unsigned int value) { unsigned int old = *at; *at = old + value; return old; }
static inline unsigned int atomicMin(unsigned int* at, unsigned int value) { unsigned int old = *at; if (value < old) *at = value; return old; }
static inline unsigned int __float_as_uint(float f) { unsigned int u; memcpy(&u, &f, 4); return u; }
static inline float __uint_as_float(unsigned int u) { float f; memcpy(&f, &u, 4); return f; }
static inline float __int_as_float(int i) { float f; memcpy(&f, &i, 4); return f; }
static inline int __float2int_rn(float x) { return (int)rintf(x); }
// Sums and products CUDA never joins to one operation, while the compiler here
// may do so with any it can see: it does not see through these.
static inline float gto_alone(float x) { __asm__("" : "+w"(x)); return x; }
static inline float __fadd_rn(float x, float y) { return gto_alone(x) + gto_alone(y); }
static inline float __fsub_rn(float x, float y) { return gto_alone(x) - gto_alone(y); }
static inline float __fmul_rn(float x, float y) { return gto_alone(x * y); }
static inline float __fmaf_rn(float x, float y, float z) { return fmaf(x, y, z); }
static inline int min(int a, int b) { return a < b ? a : b; }
static inline int max(int a, int b) { return a > b ? a : b; }
static inline unsigned int min(unsigned int a, unsigned int b) { return a < b ? a : b; }
static inline unsigned int max(unsigned int a, unsigned int b) { return a > b ? a : b; }
static inline float min(float a, float b) { return fminf(a, b); }
static inline float max(float a, float b) { return fmaxf(a, b); }

// ---- arguments: from the array of pointers a launch gets
template <class... A, size_t... I>
static void gto_call(void (*f)(A...), void** p, std::index_sequence<I...>)
{
    f(*(typename std::remove_const<A>::type*)p[I]...);
}
template <class... A>
static void gto_call(void (*f)(A...), void** p)
{
    gto_call(f, p, std::index_sequence_for<A...>{});
}
/// Sizes of the arguments, 0 at the end.
template <class... A>
static const size_t* gto_sizes(void (*)(A...))
{
    static const size_t sizes[] = {sizeof(A)..., 0};
    return sizes;
}
#define GTO_KERNEL(name)                                                                   \
    static void name##__call(void** p) { gto_call(&name, p); }                              \
    extern "C" __attribute__((visibility("default"))) void name##__launch(                  \
        void** p, const unsigned int* grid, const unsigned int* block, size_t shared)      \
    {                                                                                      \
        gto_launch(#name, &name##__call, p, grid, block, shared);                           \
    }                                                                                      \
    extern "C" __attribute__((visibility("default"))) const size_t* name##__sizes()         \
    {                                                                                      \
        return gto_sizes(&name);                                                           \
    }
