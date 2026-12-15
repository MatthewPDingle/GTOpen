//! HIP kernel source compatibility prelude for GTOpen's `.cu` kernels.
//!
//! GTOpen's `.cu` files are written in clean, pure f32 SIMT C++ without external
//! `#include` directives. When compiled via AMD's `hiprtc`, almost all constructs
//! work out of the box once the 5 CUDA warp-32 `_sync` primitives are bridged
//! to HIP's width-32 lockstep intrinsics.

/// Sentinel comment embedded in [`HIP_COMPAT_PRELUDE`] so [`prepare_hip_source`]
/// stays idempotent.
const PRELUDE_MARKER: &str = "// __GTOPEN_HIP_COMPAT_PRELUDE__";

/// Source prelude prepended to `.cu` kernel strings before `hiprtcCreateProgram`.
///
/// Why we do NOT pass `-DHIP_ENABLE_WARP_SYNC_BUILTINS`:
/// ROCm 6.2+/7.x `_sync` builtins either stay disabled without that flag or
/// enforce a `static_assert` requiring a 64-bit mask (`uint64_t`), whereas
/// GTOpen's kernels pass 32-bit `0xffffffffu` / `0xffffffff`. Forwarding the
/// 5 width-32 operations directly to `__shfl*(_, _, 32)` and a wave32/wave64-
/// safe `__gtopen_all_32` helper keeps exact 32-lane semantics on both
/// RDNA 3 (RX 7800 XT, wave32) and CDNA/wave64 devices.
pub const HIP_COMPAT_PRELUDE: &str = r#"// __GTOPEN_HIP_COMPAT_PRELUDE__
#ifdef __HIP_PLATFORM_AMD__
#if defined(__SIZE_TYPE__)
typedef __SIZE_TYPE__ size_t;
#endif

__device__ __forceinline__ int __gtopen_all_32(int pred) {
    if (warpSize == 32) {
        return __all(pred);
    }
    unsigned long long half_mask = 0xffffffffULL
        << ((threadIdx.x + blockDim.x * (threadIdx.y + blockDim.y * threadIdx.z)) & 32);
    return (__ballot(pred) & half_mask) == half_mask;
}

#ifdef __shfl_sync
#undef __shfl_sync
#endif
#define __shfl_sync(mask, val, lane) __shfl((val), (lane), 32)

#ifdef __shfl_up_sync
#undef __shfl_up_sync
#endif
#define __shfl_up_sync(mask, val, delta) __shfl_up((val), (delta), 32)

#ifdef __shfl_down_sync
#undef __shfl_down_sync
#endif
#define __shfl_down_sync(mask, val, delta) __shfl_down((val), (delta), 32)

#ifdef __shfl_xor_sync
#undef __shfl_xor_sync
#endif
#define __shfl_xor_sync(mask, val, lane) __shfl_xor((val), (lane), 32)

#ifdef __all_sync
#undef __all_sync
#endif
#define __all_sync(mask, pred) __gtopen_all_32((pred))
#endif
#line 1
"#;

/// Prepends [`HIP_COMPAT_PRELUDE`] to `source` unless already present.
pub fn prepare_hip_source(source: &str) -> String {
    if source.starts_with(PRELUDE_MARKER) || source.contains(PRELUDE_MARKER) {
        source.to_string()
    } else {
        let mut out = String::with_capacity(HIP_COMPAT_PRELUDE.len() + source.len());
        out.push_str(HIP_COMPAT_PRELUDE);
        out.push_str(source);
        out
    }
}
