//! Physical free VRAM reporting on Windows WDDM.
//!
//! Under Windows WDDM, `cuMemGetInfo` reports a process-local virtual view that
//! ignores physical VRAM held by other desktop apps (browsers, DWM, games), so
//! a solve sized against `cuMemGetInfo` alone can silently spill into shared
//! system RAM. Combining NVML's physical free VRAM with our own CUDA async
//! mempool's cached (reserved-but-unused) blocks gives the real headroom
//! without double-subtracting memory our previous solve already freed back to
//! the pool.

#[cfg(any(all(feature = "gpu", windows), test))]
fn effective_free_bytes(
    cu_free: u64,
    nvml_free: u64,
    pool_reserved: u64,
    pool_used: u64,
    cu_total: u64,
) -> u64 {
    let pool_cached = pool_reserved.saturating_sub(pool_used);
    let phys_free = nvml_free.saturating_add(pool_cached).min(cu_total);
    cu_free.min(phys_free)
}

#[cfg(any(all(feature = "gpu", windows), test))]
fn fallback_free_bytes(cu_free: u64, cu_total: u64) -> u64 {
    cu_free.min(cu_total.saturating_sub(cu_total / 8))
}

/// Live `(free, total)` VRAM in bytes for `ctx`.
///
/// On non-Windows targets this delegates straight to `ctx.mem_get_info()`.
#[cfg(all(feature = "gpu", not(windows)))]
pub(crate) fn vram_info_bytes_for(ctx: &cudarc::driver::CudaContext) -> Option<(u64, u64)> {
    let (free, total) = ctx.mem_get_info().ok()?;
    Some((free as u64, total as u64))
}

/// Live `(free, total)` VRAM in bytes for `ctx`, bounded by physical free VRAM
/// on Windows WDDM (TCC drivers already report physical VRAM via CUDA).
#[cfg(all(feature = "gpu", windows))]
pub(crate) fn vram_info_bytes_for(ctx: &cudarc::driver::CudaContext) -> Option<(u64, u64)> {
    use cudarc::driver::sys;

    let (cu_free, cu_total) = ctx.mem_get_info().ok()?;
    let (cu_free, cu_total) = (cu_free as u64, cu_total as u64);
    if ctx.attribute(sys::CUdevice_attribute::CU_DEVICE_ATTRIBUTE_TCC_DRIVER) == Ok(1) {
        return Some((cu_free, cu_total));
    }
    let free = match nvml::free_bytes(ctx.cu_device()) {
        Some(nvml_free) => {
            let (pool_reserved, pool_used) = mempool_bytes(ctx);
            effective_free_bytes(cu_free, nvml_free, pool_reserved, pool_used, cu_total)
        }
        None => fallback_free_bytes(cu_free, cu_total),
    };
    Some((free, cu_total))
}

#[cfg(all(feature = "gpu", windows))]
fn mempool_bytes(ctx: &cudarc::driver::CudaContext) -> (u64, u64) {
    use cudarc::driver::sys;

    if !ctx.has_async_alloc() {
        return (0, 0);
    }
    // SAFETY: `ctx.cu_device()` is owned by `ctx`, and both mempool attributes
    // write a single `u64` byte count.
    unsafe {
        let Ok(pool) = cudarc::driver::result::device::get_mem_pool(ctx.cu_device()) else {
            return (0, 0);
        };
        let mut reserved = 0u64;
        let mut used = 0u64;
        let ok_reserved = cudarc::driver::result::mem_pool::get_attribute(
            pool,
            sys::CUmemPool_attribute::CU_MEMPOOL_ATTR_RESERVED_MEM_CURRENT,
            (&mut reserved as *mut u64).cast(),
        )
        .is_ok();
        let ok_used = cudarc::driver::result::mem_pool::get_attribute(
            pool,
            sys::CUmemPool_attribute::CU_MEMPOOL_ATTR_USED_MEM_CURRENT,
            (&mut used as *mut u64).cast(),
        )
        .is_ok();
        if ok_reserved && ok_used {
            (reserved, used)
        } else {
            (0, 0)
        }
    }
}

#[cfg(all(feature = "gpu", windows))]
mod nvml {
    use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
    use std::sync::OnceLock;

    use cudarc::driver::sys;

    type HModule = *mut c_void;
    type FarProc = *const c_void;
    type NvmlReturn = c_uint;
    type NvmlDevice = *mut c_void;

    const NVML_SUCCESS: NvmlReturn = 0;

    type NvmlInitV2 = unsafe extern "C" fn() -> NvmlReturn;
    type NvmlDeviceGetHandleByPciBusIdV2 =
        unsafe extern "C" fn(*const c_char, *mut NvmlDevice) -> NvmlReturn;
    type NvmlDeviceGetMemoryInfoV2 =
        unsafe extern "C" fn(NvmlDevice, *mut NvmlMemoryV2) -> NvmlReturn;
    type NvmlDeviceGetMemoryInfoV1 =
        unsafe extern "C" fn(NvmlDevice, *mut NvmlMemoryV1) -> NvmlReturn;

    #[repr(C)]
    #[allow(dead_code)] // FFI layout matching nvmlMemory_v2_t in nvml.h
    pub(super) struct NvmlMemoryV2 {
        version: u32,
        total: u64,
        reserved: u64,
        pub(super) free: u64,
        used: u64,
    }

    #[repr(C)]
    #[allow(dead_code)] // FFI layout matching nvmlMemory_t in nvml.h
    pub(super) struct NvmlMemoryV1 {
        total: u64,
        free: u64,
        used: u64,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryA(name: *const c_char) -> HModule;
        fn GetProcAddress(module: HModule, proc_name: *const c_char) -> FarProc;
        fn FreeLibrary(module: HModule) -> c_int;
    }

    struct Nvml {
        device_by_pci: NvmlDeviceGetHandleByPciBusIdV2,
        mem_info_v2: Option<NvmlDeviceGetMemoryInfoV2>,
        mem_info_v1: Option<NvmlDeviceGetMemoryInfoV1>,
    }

    fn proc_addr(module: HModule, name: &CStr) -> Option<FarProc> {
        // SAFETY: `module` is a live handle from `LoadLibraryA` and `name` is NUL-terminated.
        let ptr = unsafe { GetProcAddress(module, name.as_ptr()) };
        (!ptr.is_null()).then_some(ptr)
    }

    fn load() -> Option<Nvml> {
        // SAFETY: `LoadLibraryA` accepts NUL-terminated ASCII library names/paths.
        let mut module = unsafe { LoadLibraryA(c"nvml.dll".as_ptr()) };
        if module.is_null() {
            module = unsafe {
                LoadLibraryA(c"C:\\Program Files\\NVIDIA Corporation\\NVSMI\\nvml.dll".as_ptr())
            };
        }
        if module.is_null() {
            return None;
        }
        // SAFETY: each symbol name matches the exact C ABI function pointer type in nvml.h.
        let Some(init) = proc_addr(module, c"nvmlInit_v2")
            .map(|p| unsafe { std::mem::transmute::<FarProc, NvmlInitV2>(p) })
        else {
            unsafe { FreeLibrary(module) };
            return None;
        };
        let Some(device_by_pci) = proc_addr(module, c"nvmlDeviceGetHandleByPciBusId_v2")
            .map(|p| unsafe { std::mem::transmute::<FarProc, NvmlDeviceGetHandleByPciBusIdV2>(p) })
        else {
            unsafe { FreeLibrary(module) };
            return None;
        };
        let mem_info_v2 = proc_addr(module, c"nvmlDeviceGetMemoryInfo_v2")
            .map(|p| unsafe { std::mem::transmute::<FarProc, NvmlDeviceGetMemoryInfoV2>(p) });
        let mem_info_v1 = proc_addr(module, c"nvmlDeviceGetMemoryInfo")
            .map(|p| unsafe { std::mem::transmute::<FarProc, NvmlDeviceGetMemoryInfoV1>(p) });
        if mem_info_v2.is_none() && mem_info_v1.is_none() {
            unsafe { FreeLibrary(module) };
            return None;
        }
        // Initialize NVML once for the lifetime of the process (never shutdown in a loop).
        if unsafe { init() } != NVML_SUCCESS {
            unsafe { FreeLibrary(module) };
            return None;
        }
        Some(Nvml {
            device_by_pci,
            mem_info_v2,
            mem_info_v1,
        })
    }

    fn get() -> Option<&'static Nvml> {
        static NVML: OnceLock<Option<Nvml>> = OnceLock::new();
        NVML.get_or_init(load).as_ref()
    }

    fn pci_bus_id(dev: sys::CUdevice) -> Option<[c_char; 64]> {
        let mut buf = [0 as c_char; 64];
        // SAFETY: `buf` is a 64-byte writable buffer; CUDA writes a NUL-terminated PCI bus ID.
        let rc = unsafe { sys::cuDeviceGetPCIBusId(buf.as_mut_ptr(), buf.len() as c_int, dev) };
        if rc != sys::CUresult::CUDA_SUCCESS || buf[0] == 0 {
            return None;
        }
        buf[buf.len() - 1] = 0;
        Some(buf)
    }

    pub(super) fn free_bytes(dev: sys::CUdevice) -> Option<u64> {
        let nvml = get()?;
        let bus_id = pci_bus_id(dev)?;
        let mut handle: NvmlDevice = std::ptr::null_mut();
        // SAFETY: `bus_id` is NUL-terminated and `handle` is valid writable storage.
        if unsafe { (nvml.device_by_pci)(bus_id.as_ptr(), &mut handle) } != NVML_SUCCESS
            || handle.is_null()
        {
            return None;
        }
        if let Some(get_v2) = nvml.mem_info_v2 {
            let mut info = NvmlMemoryV2 {
                version: (2u32 << 24) | std::mem::size_of::<NvmlMemoryV2>() as u32,
                total: 0,
                reserved: 0,
                free: 0,
                used: 0,
            };
            // SAFETY: `handle` is valid and `info` is tagged with `nvmlMemory_v2`.
            if unsafe { get_v2(handle, &mut info) } == NVML_SUCCESS {
                return Some(info.free);
            }
        }
        if let Some(get_v1) = nvml.mem_info_v1 {
            let mut info = NvmlMemoryV1 {
                total: 0,
                free: 0,
                used: 0,
            };
            // SAFETY: `handle` is valid and `info` matches `nvmlMemory_t`.
            if unsafe { get_v1(handle, &mut info) } == NVML_SUCCESS {
                return Some(info.free);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{effective_free_bytes, fallback_free_bytes};

    const GB: u64 = 1_000_000_000;

    #[test]
    fn rtx_5060_under_browser_load_caps_at_physical_free() {
        // 8 GB WDDM card: CUDA reports 7.2 GB virtual free, while browser + DWM
        // hold 2.7 GB of physical VRAM so NVML sees only 4.5 GB physically free.
        let got = effective_free_bytes(7_200_000_000, 4_500_000_000, 0, 0, 8 * GB);
        assert_eq!(got, 4_500_000_000);
    }

    #[test]
    fn post_first_pass_cached_mempool_is_not_double_subtracted() {
        // After FirstPass drops 1.5 GB of buffers, CUDA's async mempool keeps
        // them reserved (used = 0), so NVML still counts them as allocated.
        let got = effective_free_bytes(6_500_000_000, 3_000_000_000, 1_500_000_000, 0, 8 * GB);
        assert_eq!(got, 4_500_000_000);
    }

    #[test]
    fn active_concurrent_solve_counts_only_unused_pool_cache() {
        // 16 GB card: active solve uses 5 GB out of 6 GB reserved in the pool
        // (1 GB cached); desktop holds 2 GB; NVML sees 8 GB physically free.
        let got = effective_free_bytes(
            9_500_000_000,
            8_000_000_000,
            6_000_000_000,
            5_000_000_000,
            16 * GB,
        );
        assert_eq!(got, 9_000_000_000);

        // When cu_free is already tighter than NVML + cached pool, never exceed cu_free.
        let capped = effective_free_bytes(
            7_500_000_000,
            8_000_000_000,
            6_000_000_000,
            5_000_000_000,
            16 * GB,
        );
        assert_eq!(capped, 7_500_000_000);
    }

    #[test]
    fn idle_rtx_5090_loses_zero_megabytes() {
        // 32 GB idle card: NVML physical free >= cu_free, so 0 MB is lost.
        let cu_free = 30_800_000_000;
        let got = effective_free_bytes(cu_free, 31_100_000_000, 0, 0, 32 * GB);
        assert_eq!(got, cu_free);
    }

    #[test]
    fn overflow_and_skewed_telemetry_clamp_safely() {
        // pool_used > pool_reserved must saturate to 0 without underflow.
        assert_eq!(
            effective_free_bytes(6 * GB, 4 * GB, GB, 2 * GB, 8 * GB),
            4 * GB
        );
        // nvml_free + pool_cached overflowing u64 clamps cleanly to cu_total / cu_free.
        assert_eq!(
            effective_free_bytes(7 * GB, u64::MAX, u64::MAX, 0, 8 * GB),
            7 * GB
        );
        // nvml_free + pool_cached exceeding cu_total clamps to cu_total even if cu_free > cu_total.
        assert_eq!(
            effective_free_bytes(9 * GB, 6 * GB, 4 * GB, 0, 8 * GB),
            8 * GB
        );
        // NVML-unavailable fallback reserves 1/8 of total VRAM without inflating cu_free.
        assert_eq!(fallback_free_bytes(7_800_000_000, 8 * GB), 7 * GB);
        assert_eq!(fallback_free_bytes(4 * GB, 8 * GB), 4 * GB);
    }

    #[cfg(all(feature = "gpu", windows))]
    #[test]
    fn nvml_memory_abi_layout_matches_header() {
        use super::nvml::{NvmlMemoryV1, NvmlMemoryV2};
        assert_eq!(std::mem::size_of::<NvmlMemoryV2>(), 40);
        assert_eq!(core::mem::offset_of!(NvmlMemoryV2, free), 24);
        assert_eq!(std::mem::size_of::<NvmlMemoryV1>(), 24);
    }
}
