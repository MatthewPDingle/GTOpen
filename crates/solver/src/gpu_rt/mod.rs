//! Unified GPU runtime abstraction supporting NVIDIA CUDA (`cudarc`) and
//! AMD HIP + hipRTC (dynamic loading via `libloading`).
//!
//! Higher-level solver code targets this module so CUDA and AMD RDNA 3 (e.g.
//! RX 7800 XT on Windows) share one safe API without compile-time SDK lock-in.

use std::{
    fmt,
    ops::{Bound, RangeBounds},
    sync::Arc,
};

#[cfg(feature = "cuda")]
mod cuda;
#[cfg(feature = "hip")]
mod hip;
pub mod prelude;

#[cfg(feature = "cuda")]
use cudarc::driver::{
    CudaContext, CudaEvent, CudaFunction, CudaGraph, CudaModule, CudaSlice, CudaStream, CudaView,
    CudaViewMut, DevicePtr, PushKernelArg as _,
};

#[cfg(feature = "cuda")]
use cuda::CudaBackendError;
#[cfg(feature = "hip")]
use hip::HipError;

/// Active GPU runtime backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuBackend {
    Cuda,
    Hip,
}

impl fmt::Display for GpuBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cuda => f.write_str("CUDA"),
            Self::Hip => f.write_str("HIP"),
        }
    }
}

/// User preference parsed from `GTOPEN_GPU_BACKEND`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendPref {
    Auto,
    Cuda,
    Hip,
}

/// Parses `GTOPEN_GPU_BACKEND` (`auto`, `cuda`, `hip`; empty/unknown -> `Auto`).
pub fn parse_backend_pref(raw: &str) -> BackendPref {
    match raw.trim().to_ascii_lowercase().as_str() {
        "cuda" | "nvidia" => BackendPref::Cuda,
        "hip" | "amd" | "rocm" => BackendPref::Hip,
        _ => BackendPref::Auto,
    }
}

fn backend_pref_from_env() -> BackendPref {
    std::env::var("GTOPEN_GPU_BACKEND")
        .map(|s| parse_backend_pref(&s))
        .unwrap_or(BackendPref::Auto)
}

/// Unified GPU error across CUDA and HIP backends.
#[derive(Debug)]
pub struct GpuError {
    pub backend: Option<GpuBackend>,
    pub is_oom: bool,
    pub message: String,
}

impl GpuError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            backend: None,
            is_oom: false,
            message: message.into(),
        }
    }

    pub fn is_oom(&self) -> bool {
        self.is_oom
    }
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for GpuError {}

impl From<GpuError> for String {
    fn from(err: GpuError) -> Self {
        err.message
    }
}

#[cfg(feature = "cuda")]
impl From<CudaBackendError> for GpuError {
    fn from(err: CudaBackendError) -> Self {
        Self {
            backend: Some(GpuBackend::Cuda),
            is_oom: err.is_oom(),
            message: err.to_string(),
        }
    }
}

#[cfg(feature = "cuda")]
impl From<cudarc::driver::DriverError> for GpuError {
    fn from(err: cudarc::driver::DriverError) -> Self {
        CudaBackendError::Driver(err).into()
    }
}

#[cfg(feature = "hip")]
impl From<HipError> for GpuError {
    fn from(err: HipError) -> Self {
        Self {
            backend: Some(GpuBackend::Hip),
            is_oom: err.is_oom(),
            message: err.to_string(),
        }
    }
}

/// Kernel launch geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaunchConfig {
    pub grid_dim: (u32, u32, u32),
    pub block_dim: (u32, u32, u32),
    pub shared_mem_bytes: u32,
}

impl LaunchConfig {
    pub fn for_num_elems(n: u32) -> Self {
        const BLOCK: u32 = 256;
        Self {
            grid_dim: (n.div_ceil(BLOCK), 1, 1),
            block_dim: (BLOCK, 1, 1),
            shared_mem_bytes: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureMode {
    Global,
    ThreadLocal,
    Relaxed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphInstantiateFlags {
    AutoFreeOnLaunch,
    UseNodePriority,
}

#[cfg(feature = "cuda")]
pub unsafe trait DeviceRepr: cudarc::driver::DeviceRepr {}
#[cfg(not(feature = "cuda"))]
pub unsafe trait DeviceRepr: Sized {}

#[cfg(feature = "cuda")]
pub unsafe trait ValidAsZeroBits: cudarc::driver::ValidAsZeroBits {}
#[cfg(not(feature = "cuda"))]
pub unsafe trait ValidAsZeroBits: Sized {}

macro_rules! impl_device_scalar {
    ($($t:ty),* $(,)?) => {
        $(
            unsafe impl DeviceRepr for $t {}
            unsafe impl ValidAsZeroBits for $t {}
        )*
    };
}

impl_device_scalar!(i8, u8, i16, u16, i32, u32, i64, u64, isize, usize, f32, f64);

pub(crate) fn resolve_range(bounds: impl RangeBounds<usize>, len: usize) -> (usize, usize) {
    let start = match bounds.start_bound() {
        Bound::Included(&n) => n,
        Bound::Excluded(&n) => n.checked_add(1).expect("range start overflow"),
        Bound::Unbounded => 0,
    };
    let end = match bounds.end_bound() {
        Bound::Included(&n) => n.checked_add(1).expect("range end overflow"),
        Bound::Excluded(&n) => n,
        Bound::Unbounded => len,
    };
    assert!(
        start <= end && end <= len,
        "gpu_rt: range {start}..{end} out of bounds for length {len}"
    );
    (start, end)
}

/// Compiled device kernel module payload (PTX on CUDA, HSACO ELF on HIP).
#[derive(Clone, Debug)]
pub enum CompiledKernel {
    #[cfg(feature = "cuda")]
    Ptx(cudarc::nvrtc::Ptx),
    #[cfg(feature = "hip")]
    Hsaco(Vec<u8>),
}

#[derive(Debug)]
enum GpuContextInner {
    #[cfg(feature = "cuda")]
    Cuda(Arc<CudaContext>),
    #[cfg(feature = "hip")]
    Hip(Arc<hip::HipContext>),
}

/// Active GPU context on a single device ordinal.
#[derive(Debug)]
pub struct GpuContext {
    inner: GpuContextInner,
}

impl PartialEq for GpuContext {
    fn eq(&self, other: &Self) -> bool {
        match (&self.inner, &other.inner) {
            #[cfg(feature = "cuda")]
            (GpuContextInner::Cuda(a), GpuContextInner::Cuda(b)) => a == b,
            #[cfg(feature = "hip")]
            (GpuContextInner::Hip(a), GpuContextInner::Hip(b)) => a == b,
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => false,
        }
    }
}

impl Eq for GpuContext {}

impl GpuContext {
    /// Initializes device `ordinal`, respecting `GTOPEN_GPU_BACKEND` (`auto` tries CUDA then HIP).
    pub fn new(ordinal: usize) -> Result<Arc<Self>, GpuError> {
        match backend_pref_from_env() {
            BackendPref::Cuda => {
                #[cfg(feature = "cuda")]
                {
                    Self::new_cuda(ordinal)
                }
                #[cfg(not(feature = "cuda"))]
                {
                    let _ = ordinal;
                    Err(GpuError::new(
                        "GTOPEN_GPU_BACKEND=cuda requested, but this binary was built without the `cuda` feature",
                    ))
                }
            }
            BackendPref::Hip => {
                #[cfg(feature = "hip")]
                {
                    Self::new_hip(ordinal)
                }
                #[cfg(not(feature = "hip"))]
                {
                    let _ = ordinal;
                    Err(GpuError::new(
                        "GTOPEN_GPU_BACKEND=hip requested, but this binary was built without the `hip` feature",
                    ))
                }
            }
            BackendPref::Auto => {
                #[cfg(all(feature = "cuda", feature = "hip"))]
                {
                    match Self::new_cuda(ordinal) {
                        Ok(ctx) => Ok(ctx),
                        Err(cuda_err) => match Self::new_hip(ordinal) {
                            Ok(ctx) => Ok(ctx),
                            Err(hip_err) => Err(GpuError::new(format!(
                                "no GPU runtime available ({}; {})",
                                cuda_err, hip_err
                            ))),
                        },
                    }
                }
                #[cfg(all(feature = "cuda", not(feature = "hip")))]
                {
                    Self::new_cuda(ordinal)
                }
                #[cfg(all(feature = "hip", not(feature = "cuda")))]
                {
                    Self::new_hip(ordinal)
                }
            }
        }
    }

    #[cfg(feature = "cuda")]
    pub fn new_cuda(ordinal: usize) -> Result<Arc<Self>, GpuError> {
        let ctx = cuda::new_context(ordinal)?;
        Ok(Arc::new(Self {
            inner: GpuContextInner::Cuda(ctx),
        }))
    }

    #[cfg(feature = "hip")]
    pub fn new_hip(ordinal: usize) -> Result<Arc<Self>, GpuError> {
        let ctx = hip::HipContext::new(ordinal)?;
        Ok(Arc::new(Self {
            inner: GpuContextInner::Hip(ctx),
        }))
    }

    pub fn backend(&self) -> GpuBackend {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuContextInner::Cuda(_) => GpuBackend::Cuda,
            #[cfg(feature = "hip")]
            GpuContextInner::Hip(_) => GpuBackend::Hip,
        }
    }

    pub fn bind_to_thread(&self) -> Result<(), GpuError> {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuContextInner::Cuda(c) => Ok(c.bind_to_thread()?),
            #[cfg(feature = "hip")]
            GpuContextInner::Hip(h) => Ok(h.bind_to_thread()?),
        }
    }

    pub fn device_name(&self) -> Result<String, GpuError> {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuContextInner::Cuda(c) => Ok(c.name()?),
            #[cfg(feature = "hip")]
            GpuContextInner::Hip(h) => Ok(h.device_name()?),
        }
    }

    pub fn compute_capability(&self) -> Result<(i32, i32), GpuError> {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuContextInner::Cuda(c) => Ok(c.compute_capability()?),
            #[cfg(feature = "hip")]
            GpuContextInner::Hip(h) => Ok(h.compute_capability()?),
        }
    }

    pub fn mem_get_info(&self) -> Result<(usize, usize), GpuError> {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuContextInner::Cuda(c) => Ok(c.mem_get_info()?),
            #[cfg(feature = "hip")]
            GpuContextInner::Hip(h) => Ok(h.mem_get_info()?),
        }
    }

    pub unsafe fn disable_event_tracking(&self) {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuContextInner::Cuda(c) => unsafe { c.disable_event_tracking() },
            #[cfg(feature = "hip")]
            GpuContextInner::Hip(_) => {}
        }
    }

    pub fn supports_graphs(&self) -> bool {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuContextInner::Cuda(_) => true,
            #[cfg(feature = "hip")]
            GpuContextInner::Hip(h) => h.supports_graphs(),
        }
    }

    #[cfg(feature = "hip")]
    pub fn hip_loaded_libraries(&self) -> Option<(&'static str, &'static str)> {
        match &self.inner {
            GpuContextInner::Hip(h) => Some(h.loaded_libraries()),
            #[cfg(feature = "cuda")]
            GpuContextInner::Cuda(_) => None,
        }
    }

    pub fn new_stream(self: &Arc<Self>) -> Result<Arc<GpuStream>, GpuError> {
        let inner = match &self.inner {
            #[cfg(feature = "cuda")]
            GpuContextInner::Cuda(c) => GpuStreamInner::Cuda(c.new_stream()?),
            #[cfg(feature = "hip")]
            GpuContextInner::Hip(h) => GpuStreamInner::Hip(h.new_stream()?),
        };
        Ok(Arc::new(GpuStream {
            inner,
            ctx: self.clone(),
        }))
    }

    pub fn new_event(self: &Arc<Self>) -> Result<GpuEvent, GpuError> {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuContextInner::Cuda(c) => Ok(GpuEvent {
                inner: GpuEventInner::Cuda(
                    c.new_event(Some(cudarc::driver::sys::CUevent_flags::CU_EVENT_DEFAULT))?,
                ),
            }),
            #[cfg(feature = "hip")]
            GpuContextInner::Hip(h) => Ok(GpuEvent {
                inner: GpuEventInner::Hip(h.new_event()?),
            }),
        }
    }

    pub fn compile_kernel(&self, name: &str, source: &str) -> Result<CompiledKernel, GpuError> {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuContextInner::Cuda(c) => {
                let _ = name;
                Ok(CompiledKernel::Ptx(cuda::compile_kernel(c, source)?))
            }
            #[cfg(feature = "hip")]
            GpuContextInner::Hip(h) => Ok(CompiledKernel::Hsaco(h.compile_kernel(name, source)?)),
        }
    }

    pub fn load_module(self: &Arc<Self>, compiled: CompiledKernel) -> Result<Arc<GpuModule>, GpuError> {
        let inner = match (&self.inner, compiled) {
            #[cfg(feature = "cuda")]
            (GpuContextInner::Cuda(c), CompiledKernel::Ptx(ptx)) => {
                GpuModuleInner::Cuda(c.load_module(ptx)?)
            }
            #[cfg(feature = "hip")]
            (GpuContextInner::Hip(h), CompiledKernel::Hsaco(hsaco)) => {
                GpuModuleInner::Hip(h.load_module(&hsaco)?)
            }
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => {
                return Err(GpuError::new(
                    "gpu_rt: compiled kernel payload does not match context backend",
                ))
            }
        };
        Ok(Arc::new(GpuModule { inner }))
    }
}

#[derive(Debug)]
enum GpuStreamInner {
    #[cfg(feature = "cuda")]
    Cuda(Arc<CudaStream>),
    #[cfg(feature = "hip")]
    Hip(Arc<hip::HipStream>),
}

/// Command stream bound to a [`GpuContext`].
#[derive(Debug)]
pub struct GpuStream {
    inner: GpuStreamInner,
    ctx: Arc<GpuContext>,
}

impl GpuStream {
    pub fn context(&self) -> &Arc<GpuContext> {
        &self.ctx
    }

    pub fn synchronize(&self) -> Result<(), GpuError> {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuStreamInner::Cuda(s) => Ok(s.synchronize()?),
            #[cfg(feature = "hip")]
            GpuStreamInner::Hip(s) => Ok(s.synchronize()?),
        }
    }

    pub fn null<T>(self: &Arc<Self>) -> Result<GpuSlice<T>, GpuError> {
        let inner = match &self.inner {
            #[cfg(feature = "cuda")]
            GpuStreamInner::Cuda(s) => GpuSliceInner::Cuda(s.null::<T>()?),
            #[cfg(feature = "hip")]
            GpuStreamInner::Hip(s) => GpuSliceInner::Hip(s.null::<T>()?),
        };
        Ok(GpuSlice { inner })
    }

    pub fn alloc_zeros<T: DeviceRepr + ValidAsZeroBits>(
        self: &Arc<Self>,
        len: usize,
    ) -> Result<GpuSlice<T>, GpuError> {
        let inner = match &self.inner {
            #[cfg(feature = "cuda")]
            GpuStreamInner::Cuda(s) => GpuSliceInner::Cuda(s.alloc_zeros::<T>(len)?),
            #[cfg(feature = "hip")]
            GpuStreamInner::Hip(s) => GpuSliceInner::Hip(s.alloc_zeros::<T>(len)?),
        };
        Ok(GpuSlice { inner })
    }

    pub fn memset_zeros<T: DeviceRepr + ValidAsZeroBits, D: GpuBufMut<T>>(
        self: &Arc<Self>,
        dst: &mut D,
    ) -> Result<(), GpuError> {
        dst.with_mut_buf(|dst_buf| match (&self.inner, dst_buf) {
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(s), BufMutRef::CudaSlice(d)) => Ok(s.memset_zeros::<T, _>(d)?),
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(s), BufMutRef::CudaViewMut(d)) => Ok(s.memset_zeros::<T, _>(d)?),
            #[cfg(feature = "hip")]
            (GpuStreamInner::Hip(s), BufMutRef::Hip(ptr, len, _)) => {
                Ok(s.memset_zeros::<T>(ptr, len)?)
            }
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => Err(GpuError::new("gpu_rt: stream/buffer backend mismatch in memset_zeros")),
        })
    }

    pub fn clone_htod<T: DeviceRepr>(
        self: &Arc<Self>,
        src: &[T],
    ) -> Result<GpuSlice<T>, GpuError> {
        let inner = match &self.inner {
            #[cfg(feature = "cuda")]
            GpuStreamInner::Cuda(s) => GpuSliceInner::Cuda(s.clone_htod(src)?),
            #[cfg(feature = "hip")]
            GpuStreamInner::Hip(s) => GpuSliceInner::Hip(s.clone_htod(src)?),
        };
        Ok(GpuSlice { inner })
    }

    pub fn memcpy_htod<T: DeviceRepr, D: GpuBufMut<T>>(
        self: &Arc<Self>,
        src: &[T],
        dst: &mut D,
    ) -> Result<(), GpuError> {
        dst.with_mut_buf(|dst_buf| match (&self.inner, dst_buf) {
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(s), BufMutRef::CudaSlice(d)) => Ok(s.memcpy_htod(src, d)?),
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(s), BufMutRef::CudaViewMut(d)) => Ok(s.memcpy_htod(src, d)?),
            #[cfg(feature = "hip")]
            (GpuStreamInner::Hip(s), BufMutRef::Hip(ptr, len, _)) => {
                Ok(s.memcpy_htod_raw(src, ptr, len)?)
            }
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => Err(GpuError::new("gpu_rt: stream/buffer backend mismatch in memcpy_htod")),
        })
    }

    pub fn clone_dtoh<T: DeviceRepr + ValidAsZeroBits, S: GpuBuf<T>>(
        self: &Arc<Self>,
        src: &S,
    ) -> Result<Vec<T>, GpuError> {
        match (&self.inner, src.as_ref_buf()) {
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(s), BufRef::CudaSlice(d)) => Ok(s.clone_dtoh(d)?),
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(s), BufRef::CudaView(d)) => Ok(s.clone_dtoh(d)?),
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(s), BufRef::CudaViewMut(d)) => Ok(s.clone_dtoh(d)?),
            #[cfg(feature = "hip")]
            (GpuStreamInner::Hip(s), BufRef::Hip(ptr, len, _)) => Ok(s.clone_dtoh::<T>(ptr, len)?),
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => Err(GpuError::new("gpu_rt: stream/buffer backend mismatch in clone_dtoh")),
        }
    }

    pub fn memcpy_dtoh<T: DeviceRepr, S: GpuBuf<T>>(
        self: &Arc<Self>,
        src: &S,
        dst: &mut [T],
    ) -> Result<(), GpuError> {
        match (&self.inner, src.as_ref_buf()) {
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(s), BufRef::CudaSlice(d)) => Ok(s.memcpy_dtoh(d, dst)?),
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(s), BufRef::CudaView(d)) => Ok(s.memcpy_dtoh(d, dst)?),
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(s), BufRef::CudaViewMut(d)) => Ok(s.memcpy_dtoh(d, dst)?),
            #[cfg(feature = "hip")]
            (GpuStreamInner::Hip(s), BufRef::Hip(ptr, len, _)) => {
                Ok(s.memcpy_dtoh_raw(ptr, len, dst)?)
            }
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => Err(GpuError::new("gpu_rt: stream/buffer backend mismatch in memcpy_dtoh")),
        }
    }

    pub fn memcpy_dtod<T, S: GpuBuf<T>, D: GpuBufMut<T>>(
        self: &Arc<Self>,
        src: &S,
        dst: &mut D,
    ) -> Result<(), GpuError> {
        let src_buf = src.as_ref_buf();
        dst.with_mut_buf(|dst_buf| match (&self.inner, src_buf, dst_buf) {
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(st), BufRef::CudaSlice(s), BufMutRef::CudaSlice(d)) => {
                Ok(st.memcpy_dtod(s, d)?)
            }
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(st), BufRef::CudaSlice(s), BufMutRef::CudaViewMut(d)) => {
                Ok(st.memcpy_dtod(s, d)?)
            }
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(st), BufRef::CudaView(s), BufMutRef::CudaSlice(d)) => {
                Ok(st.memcpy_dtod(s, d)?)
            }
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(st), BufRef::CudaView(s), BufMutRef::CudaViewMut(d)) => {
                Ok(st.memcpy_dtod(s, d)?)
            }
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(st), BufRef::CudaViewMut(s), BufMutRef::CudaSlice(d)) => {
                Ok(st.memcpy_dtod(s, d)?)
            }
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(st), BufRef::CudaViewMut(s), BufMutRef::CudaViewMut(d)) => {
                Ok(st.memcpy_dtod(s, d)?)
            }
            #[cfg(feature = "hip")]
            (GpuStreamInner::Hip(st), BufRef::Hip(sp, sl, _), BufMutRef::Hip(dp, dl, _)) => {
                Ok(st.memcpy_dtod_raw::<T>(sp, sl, dp, dl)?)
            }
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => Err(GpuError::new("gpu_rt: stream/buffer backend mismatch in memcpy_dtod")),
        })
    }

    pub fn begin_capture(&self, mode: CaptureMode) -> Result<(), GpuError> {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuStreamInner::Cuda(s) => Ok(s.begin_capture(cuda::capture_mode(mode))?),
            #[cfg(feature = "hip")]
            GpuStreamInner::Hip(s) => Ok(s.begin_capture(mode)?),
        }
    }

    pub fn end_capture(
        self: &Arc<Self>,
        flags: GraphInstantiateFlags,
    ) -> Result<Option<GpuGraph>, GpuError> {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuStreamInner::Cuda(s) => Ok(s
                .end_capture(cuda::graph_flags(flags))?
                .map(|g| GpuGraph {
                    inner: GpuGraphInner::Cuda(g),
                })),
            #[cfg(feature = "hip")]
            GpuStreamInner::Hip(s) => Ok(s
                .end_capture(flags)?
                .map(|g| GpuGraph {
                    inner: GpuGraphInner::Hip(g),
                })),
        }
    }

    pub fn launch_builder<'a>(&'a self, func: &'a GpuFunction) -> LaunchArgs<'a> {
        let inner = match (&self.inner, &func.inner) {
            #[cfg(feature = "cuda")]
            (GpuStreamInner::Cuda(s), GpuFunctionInner::Cuda(f)) => {
                LaunchArgsInner::Cuda(s.launch_builder(f))
            }
            #[cfg(feature = "hip")]
            (GpuStreamInner::Hip(s), GpuFunctionInner::Hip(f)) => {
                LaunchArgsInner::Hip(s.launch_builder(f))
            }
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => panic!("gpu_rt: stream/function backend mismatch in launch_builder"),
        };
        LaunchArgs { inner }
    }
}

#[derive(Debug)]
enum GpuModuleInner {
    #[cfg(feature = "cuda")]
    Cuda(Arc<CudaModule>),
    #[cfg(feature = "hip")]
    Hip(Arc<hip::HipModule>),
}

/// Loaded kernel module.
#[derive(Debug)]
pub struct GpuModule {
    inner: GpuModuleInner,
}

impl GpuModule {
    pub fn load_function(&self, fn_name: &str) -> Result<GpuFunction, GpuError> {
        let inner = match &self.inner {
            #[cfg(feature = "cuda")]
            GpuModuleInner::Cuda(m) => GpuFunctionInner::Cuda(m.load_function(fn_name)?),
            #[cfg(feature = "hip")]
            GpuModuleInner::Hip(m) => GpuFunctionInner::Hip(m.load_function(fn_name)?),
        };
        Ok(GpuFunction { inner })
    }
}

#[derive(Clone, Debug)]
enum GpuFunctionInner {
    #[cfg(feature = "cuda")]
    Cuda(CudaFunction),
    #[cfg(feature = "hip")]
    Hip(hip::HipFunction),
}

/// Loaded GPU kernel entry point.
#[derive(Clone, Debug)]
pub struct GpuFunction {
    inner: GpuFunctionInner,
}

impl GpuFunction {
    pub fn shared_size_bytes(&self) -> Result<i32, GpuError> {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuFunctionInner::Cuda(f) => Ok(f.shared_size_bytes()?),
            #[cfg(feature = "hip")]
            GpuFunctionInner::Hip(f) => Ok(f.shared_size_bytes()?),
        }
    }

    pub fn set_max_dynamic_shared_size(&self, bytes: usize) -> Result<(), GpuError> {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuFunctionInner::Cuda(f) => Ok(cuda::set_max_dynamic_shared_size(f, bytes)?),
            #[cfg(feature = "hip")]
            GpuFunctionInner::Hip(f) => Ok(f.set_max_dynamic_shared_size(bytes)?),
        }
    }
}

#[derive(Debug)]
enum GpuSliceInner<T> {
    #[cfg(feature = "cuda")]
    Cuda(CudaSlice<T>),
    #[cfg(feature = "hip")]
    Hip(hip::HipSlice<T>),
}

/// Owned GPU buffer allocation.
#[derive(Debug)]
pub struct GpuSlice<T> {
    inner: GpuSliceInner<T>,
}

impl<T> GpuSlice<T> {
    pub fn len(&self) -> usize {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuSliceInner::Cuda(s) => s.len(),
            #[cfg(feature = "hip")]
            GpuSliceInner::Hip(s) => s.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn num_bytes(&self) -> usize {
        self.len() * std::mem::size_of::<T>()
    }

    pub fn device_ptr(&self, stream: &GpuStream) -> u64 {
        match (&self.inner, &stream.inner) {
            #[cfg(feature = "cuda")]
            (GpuSliceInner::Cuda(s), GpuStreamInner::Cuda(st)) => s.device_ptr(st).0,
            #[cfg(feature = "hip")]
            (GpuSliceInner::Hip(s), GpuStreamInner::Hip(_)) => s.device_ptr(),
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => panic!("gpu_rt: stream/slice backend mismatch in device_ptr"),
        }
    }

    pub fn slice(&self, bounds: impl RangeBounds<usize>) -> GpuView<'_, T> {
        let inner = match &self.inner {
            #[cfg(feature = "cuda")]
            GpuSliceInner::Cuda(s) => GpuViewInner::Cuda(s.slice(bounds)),
            #[cfg(feature = "hip")]
            GpuSliceInner::Hip(s) => GpuViewInner::Hip(s.slice(bounds)),
        };
        GpuView { inner }
    }

    pub fn slice_mut(&mut self, bounds: impl RangeBounds<usize>) -> GpuViewMut<'_, T> {
        let inner = match &mut self.inner {
            #[cfg(feature = "cuda")]
            GpuSliceInner::Cuda(s) => GpuViewMutInner::Cuda(s.slice_mut(bounds)),
            #[cfg(feature = "hip")]
            GpuSliceInner::Hip(s) => GpuViewMutInner::Hip(s.slice_mut(bounds)),
        };
        GpuViewMut { inner }
    }
}

enum GpuViewInner<'a, T> {
    #[cfg(feature = "cuda")]
    Cuda(CudaView<'a, T>),
    #[cfg(feature = "hip")]
    Hip(hip::HipView<'a, T>),
}

/// Borrowed immutable view into a [`GpuSlice`].
pub struct GpuView<'a, T> {
    inner: GpuViewInner<'a, T>,
}

impl<'a, T> GpuView<'a, T> {
    pub fn len(&self) -> usize {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuViewInner::Cuda(v) => v.len(),
            #[cfg(feature = "hip")]
            GpuViewInner::Hip(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn num_bytes(&self) -> usize {
        self.len() * std::mem::size_of::<T>()
    }

    pub fn device_ptr(&self, stream: &GpuStream) -> u64 {
        match (&self.inner, &stream.inner) {
            #[cfg(feature = "cuda")]
            (GpuViewInner::Cuda(v), GpuStreamInner::Cuda(st)) => v.device_ptr(st).0,
            #[cfg(feature = "hip")]
            (GpuViewInner::Hip(v), GpuStreamInner::Hip(_)) => v.device_ptr(),
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => panic!("gpu_rt: stream/view backend mismatch in device_ptr"),
        }
    }

    pub fn slice(&self, bounds: impl RangeBounds<usize>) -> GpuView<'a, T> {
        let inner = match &self.inner {
            #[cfg(feature = "cuda")]
            GpuViewInner::Cuda(v) => GpuViewInner::Cuda(v.slice(bounds)),
            #[cfg(feature = "hip")]
            GpuViewInner::Hip(v) => GpuViewInner::Hip(v.slice(bounds)),
        };
        GpuView { inner }
    }
}

enum GpuViewMutInner<'a, T> {
    #[cfg(feature = "cuda")]
    Cuda(CudaViewMut<'a, T>),
    #[cfg(feature = "hip")]
    Hip(hip::HipViewMut<'a, T>),
}

/// Borrowed mutable view into a [`GpuSlice`].
pub struct GpuViewMut<'a, T> {
    inner: GpuViewMutInner<'a, T>,
}

impl<'a, T> GpuViewMut<'a, T> {
    pub fn len(&self) -> usize {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuViewMutInner::Cuda(v) => v.len(),
            #[cfg(feature = "hip")]
            GpuViewMutInner::Hip(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn num_bytes(&self) -> usize {
        self.len() * std::mem::size_of::<T>()
    }

    pub fn device_ptr(&self, stream: &GpuStream) -> u64 {
        match (&self.inner, &stream.inner) {
            #[cfg(feature = "cuda")]
            (GpuViewMutInner::Cuda(v), GpuStreamInner::Cuda(st)) => v.device_ptr(st).0,
            #[cfg(feature = "hip")]
            (GpuViewMutInner::Hip(v), GpuStreamInner::Hip(_)) => v.device_ptr(),
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => panic!("gpu_rt: stream/view_mut backend mismatch in device_ptr"),
        }
    }

    pub fn slice(&self, bounds: impl RangeBounds<usize>) -> GpuView<'_, T> {
        let inner = match &self.inner {
            #[cfg(feature = "cuda")]
            GpuViewMutInner::Cuda(v) => GpuViewInner::Cuda(v.slice(bounds)),
            #[cfg(feature = "hip")]
            GpuViewMutInner::Hip(v) => GpuViewInner::Hip(v.slice(bounds)),
        };
        GpuView { inner }
    }

    pub fn slice_mut(&mut self, bounds: impl RangeBounds<usize>) -> GpuViewMut<'_, T> {
        let inner = match &mut self.inner {
            #[cfg(feature = "cuda")]
            GpuViewMutInner::Cuda(v) => GpuViewMutInner::Cuda(v.slice_mut(bounds)),
            #[cfg(feature = "hip")]
            GpuViewMutInner::Hip(v) => GpuViewMutInner::Hip(v.slice_mut(bounds)),
        };
        GpuViewMut { inner }
    }
}

mod sealed {
    #[cfg(feature = "cuda")]
    use super::{CudaSlice, CudaView, CudaViewMut};

    pub enum BufRef<'a, T> {
        #[cfg(feature = "cuda")]
        CudaSlice(&'a CudaSlice<T>),
        #[cfg(feature = "cuda")]
        CudaView(&'a CudaView<'a, T>),
        #[cfg(feature = "cuda")]
        CudaViewMut(&'a CudaViewMut<'a, T>),
        #[cfg(feature = "hip")]
        Hip(u64, usize, std::marker::PhantomData<&'a T>),
    }

    pub enum BufMutRef<'r, 'v, T> {
        #[cfg(feature = "cuda")]
        CudaSlice(&'r mut CudaSlice<T>),
        #[cfg(feature = "cuda")]
        CudaViewMut(&'r mut CudaViewMut<'v, T>),
        #[cfg(feature = "hip")]
        Hip(u64, usize, std::marker::PhantomData<(&'r mut T, &'v ())>),
    }

    pub trait SealedBuf<T> {
        fn as_ref_buf(&self) -> BufRef<'_, T>;
    }

    pub trait SealedBufMut<T>: SealedBuf<T> {
        fn with_mut_buf<R>(
            &mut self,
            f: impl for<'r, 'v> FnOnce(BufMutRef<'r, 'v, T>) -> R,
        ) -> R;
    }
}

use sealed::{BufMutRef, BufRef};

/// Trait implemented by immutable or mutable GPU buffer handles ([`GpuSlice`], [`GpuView`], [`GpuViewMut`]).
pub trait GpuBuf<T>: sealed::SealedBuf<T> {
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn num_bytes(&self) -> usize {
        self.len() * std::mem::size_of::<T>()
    }
    fn device_ptr(&self, stream: &GpuStream) -> u64;
}

/// Trait implemented by mutable GPU buffer handles ([`GpuSlice`], [`GpuViewMut`]).
pub trait GpuBufMut<T>: GpuBuf<T> + sealed::SealedBufMut<T> {}

impl<T> sealed::SealedBuf<T> for GpuSlice<T> {
    fn as_ref_buf(&self) -> BufRef<'_, T> {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuSliceInner::Cuda(s) => BufRef::CudaSlice(s),
            #[cfg(feature = "hip")]
            GpuSliceInner::Hip(s) => BufRef::Hip(s.device_ptr(), s.len(), std::marker::PhantomData),
        }
    }
}

impl<T> sealed::SealedBufMut<T> for GpuSlice<T> {
    fn with_mut_buf<R>(&mut self, f: impl for<'r, 'v> FnOnce(BufMutRef<'r, 'v, T>) -> R) -> R {
        match &mut self.inner {
            #[cfg(feature = "cuda")]
            GpuSliceInner::Cuda(s) => f(BufMutRef::CudaSlice(s)),
            #[cfg(feature = "hip")]
            GpuSliceInner::Hip(s) => {
                f(BufMutRef::Hip(s.device_ptr(), s.len(), std::marker::PhantomData))
            }
        }
    }
}

impl<T> GpuBuf<T> for GpuSlice<T> {
    fn len(&self) -> usize {
        GpuSlice::len(self)
    }
    fn device_ptr(&self, stream: &GpuStream) -> u64 {
        GpuSlice::device_ptr(self, stream)
    }
}

impl<T> GpuBufMut<T> for GpuSlice<T> {}

impl<'a, T> sealed::SealedBuf<T> for GpuView<'a, T> {
    fn as_ref_buf(&self) -> BufRef<'_, T> {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuViewInner::Cuda(v) => BufRef::CudaView(v),
            #[cfg(feature = "hip")]
            GpuViewInner::Hip(v) => BufRef::Hip(v.device_ptr(), v.len(), std::marker::PhantomData),
        }
    }
}

impl<'a, T> GpuBuf<T> for GpuView<'a, T> {
    fn len(&self) -> usize {
        GpuView::len(self)
    }
    fn device_ptr(&self, stream: &GpuStream) -> u64 {
        GpuView::device_ptr(self, stream)
    }
}

impl<'a, T> sealed::SealedBuf<T> for GpuViewMut<'a, T> {
    fn as_ref_buf(&self) -> BufRef<'_, T> {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuViewMutInner::Cuda(v) => BufRef::CudaViewMut(v),
            #[cfg(feature = "hip")]
            GpuViewMutInner::Hip(v) => {
                BufRef::Hip(v.device_ptr(), v.len(), std::marker::PhantomData)
            }
        }
    }
}

impl<'a, T> sealed::SealedBufMut<T> for GpuViewMut<'a, T> {
    fn with_mut_buf<R>(&mut self, f: impl for<'r, 'v> FnOnce(BufMutRef<'r, 'v, T>) -> R) -> R {
        match &mut self.inner {
            #[cfg(feature = "cuda")]
            GpuViewMutInner::Cuda(v) => f(BufMutRef::CudaViewMut(v)),
            #[cfg(feature = "hip")]
            GpuViewMutInner::Hip(v) => {
                f(BufMutRef::Hip(v.device_ptr(), v.len(), std::marker::PhantomData))
            }
        }
    }
}

impl<'a, T> GpuBuf<T> for GpuViewMut<'a, T> {
    fn len(&self) -> usize {
        GpuViewMut::len(self)
    }
    fn device_ptr(&self, stream: &GpuStream) -> u64 {
        GpuViewMut::device_ptr(self, stream)
    }
}

impl<'a, T> GpuBufMut<T> for GpuViewMut<'a, T> {}

enum LaunchArgsInner<'a> {
    #[cfg(feature = "cuda")]
    Cuda(cudarc::driver::LaunchArgs<'a>),
    #[cfg(feature = "hip")]
    Hip(hip::HipLaunchArgs<'a>),
}

/// Builder for kernel arguments prior to launching.
pub struct LaunchArgs<'a> {
    inner: LaunchArgsInner<'a>,
}

/// Trait for kernel arguments accepted by [`LaunchArgs::arg`].
pub unsafe trait PushKernelArg<T> {
    fn arg(&mut self, arg: T) -> &mut Self;
}

unsafe impl<'a, 'b: 'a, T: DeviceRepr> PushKernelArg<&'b T> for LaunchArgs<'a> {
    #[inline(always)]
    fn arg(&mut self, arg: &'b T) -> &mut Self {
        match &mut self.inner {
            #[cfg(feature = "cuda")]
            LaunchArgsInner::Cuda(l) => {
                l.arg(arg);
            }
            #[cfg(feature = "hip")]
            LaunchArgsInner::Hip(l) => {
                l.push_raw_arg(arg as *const T as *mut std::ffi::c_void);
            }
        }
        self
    }
}

unsafe impl<'a, 'b: 'a, T> PushKernelArg<&'b GpuSlice<T>> for LaunchArgs<'a> {
    #[inline(always)]
    fn arg(&mut self, arg: &'b GpuSlice<T>) -> &mut Self {
        match (&mut self.inner, &arg.inner) {
            #[cfg(feature = "cuda")]
            (LaunchArgsInner::Cuda(l), GpuSliceInner::Cuda(s)) => {
                l.arg(s);
            }
            #[cfg(feature = "hip")]
            (LaunchArgsInner::Hip(l), GpuSliceInner::Hip(s)) => {
                l.push_raw_arg(s.ptr_arg());
            }
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => panic!("gpu_rt: stream/slice backend mismatch in LaunchArgs::arg"),
        }
        self
    }
}

unsafe impl<'a, 'b: 'a, T> PushKernelArg<&'b mut GpuSlice<T>> for LaunchArgs<'a> {
    #[inline(always)]
    fn arg(&mut self, arg: &'b mut GpuSlice<T>) -> &mut Self {
        match (&mut self.inner, &mut arg.inner) {
            #[cfg(feature = "cuda")]
            (LaunchArgsInner::Cuda(l), GpuSliceInner::Cuda(s)) => {
                l.arg(s);
            }
            #[cfg(feature = "hip")]
            (LaunchArgsInner::Hip(l), GpuSliceInner::Hip(s)) => {
                l.push_raw_arg(s.ptr_arg());
            }
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => panic!("gpu_rt: stream/slice_mut backend mismatch in LaunchArgs::arg"),
        }
        self
    }
}

unsafe impl<'a, 'b: 'a, 'c: 'b, T> PushKernelArg<&'b GpuView<'c, T>> for LaunchArgs<'a> {
    #[inline(always)]
    fn arg(&mut self, arg: &'b GpuView<'c, T>) -> &mut Self {
        match (&mut self.inner, &arg.inner) {
            #[cfg(feature = "cuda")]
            (LaunchArgsInner::Cuda(l), GpuViewInner::Cuda(v)) => {
                l.arg(v);
            }
            #[cfg(feature = "hip")]
            (LaunchArgsInner::Hip(l), GpuViewInner::Hip(v)) => {
                l.push_raw_arg(v.ptr_arg());
            }
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => panic!("gpu_rt: stream/view backend mismatch in LaunchArgs::arg"),
        }
        self
    }
}

unsafe impl<'a, 'b: 'a, 'c: 'b, T> PushKernelArg<&'b mut GpuViewMut<'c, T>> for LaunchArgs<'a> {
    #[inline(always)]
    fn arg(&mut self, arg: &'b mut GpuViewMut<'c, T>) -> &mut Self {
        match (&mut self.inner, &mut arg.inner) {
            #[cfg(feature = "cuda")]
            (LaunchArgsInner::Cuda(l), GpuViewMutInner::Cuda(v)) => {
                l.arg(v);
            }
            #[cfg(feature = "hip")]
            (LaunchArgsInner::Hip(l), GpuViewMutInner::Hip(v)) => {
                l.push_raw_arg(v.ptr_arg());
            }
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => panic!("gpu_rt: stream/view_mut backend mismatch in LaunchArgs::arg"),
        }
        self
    }
}

impl<'a> LaunchArgs<'a> {
    pub unsafe fn launch(&mut self, cfg: LaunchConfig) -> Result<(), GpuError> {
        match &mut self.inner {
            #[cfg(feature = "cuda")]
            LaunchArgsInner::Cuda(l) => {
                let ccfg = cudarc::driver::LaunchConfig {
                    grid_dim: cfg.grid_dim,
                    block_dim: cfg.block_dim,
                    shared_mem_bytes: cfg.shared_mem_bytes,
                };
                unsafe { l.launch(ccfg)? };
                Ok(())
            }
            #[cfg(feature = "hip")]
            LaunchArgsInner::Hip(l) => Ok(unsafe { l.launch(cfg)? }),
        }
    }
}

enum GpuGraphInner {
    #[cfg(feature = "cuda")]
    Cuda(CudaGraph),
    #[cfg(feature = "hip")]
    Hip(hip::HipGraph),
}

/// Captured replayable GPU graph.
pub struct GpuGraph {
    inner: GpuGraphInner,
}

impl GpuGraph {
    pub fn launch(&self) -> Result<(), GpuError> {
        match &self.inner {
            #[cfg(feature = "cuda")]
            GpuGraphInner::Cuda(g) => Ok(g.launch()?),
            #[cfg(feature = "hip")]
            GpuGraphInner::Hip(g) => Ok(g.launch()?),
        }
    }
}

enum GpuEventInner {
    #[cfg(feature = "cuda")]
    Cuda(CudaEvent),
    #[cfg(feature = "hip")]
    Hip(hip::HipEvent),
}

/// GPU timing / synchronization event.
pub struct GpuEvent {
    inner: GpuEventInner,
}

impl GpuEvent {
    pub fn record(&self, stream: &GpuStream) -> Result<(), GpuError> {
        match (&self.inner, &stream.inner) {
            #[cfg(feature = "cuda")]
            (GpuEventInner::Cuda(ev), GpuStreamInner::Cuda(st)) => Ok(ev.record(st)?),
            #[cfg(feature = "hip")]
            (GpuEventInner::Hip(ev), GpuStreamInner::Hip(st)) => Ok(ev.record(st)?),
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => Err(GpuError::new("gpu_rt: event/stream backend mismatch")),
        }
    }

    pub fn elapsed_ms(&self, end: &GpuEvent) -> Result<f32, GpuError> {
        match (&self.inner, &end.inner) {
            #[cfg(feature = "cuda")]
            (GpuEventInner::Cuda(a), GpuEventInner::Cuda(b)) => Ok(a.elapsed_ms(b)?),
            #[cfg(feature = "hip")]
            (GpuEventInner::Hip(a), GpuEventInner::Hip(b)) => Ok(a.elapsed_ms(b)?),
            #[cfg(all(feature = "cuda", feature = "hip"))]
            _ => Err(GpuError::new("gpu_rt: event backend mismatch in elapsed_ms")),
        }
    }
}

enum PinnedHostBufInner {
    #[cfg(feature = "cuda")]
    Cuda(cuda::CudaPinnedBuf),
    #[cfg(feature = "hip")]
    Hip(hip::HipPinnedBuf),
}

/// Page-locked host staging buffer for `f32` arenas.
pub struct PinnedHostBuf {
    inner: PinnedHostBufInner,
}

impl PinnedHostBuf {
    pub fn new(ctx: &Arc<GpuContext>, len: usize) -> Result<Self, GpuError> {
        let inner = match &ctx.inner {
            #[cfg(feature = "cuda")]
            GpuContextInner::Cuda(c) => PinnedHostBufInner::Cuda(cuda::CudaPinnedBuf::new(c, len)?),
            #[cfg(feature = "hip")]
            GpuContextInner::Hip(h) => PinnedHostBufInner::Hip(hip::HipPinnedBuf::new(h, len)?),
        };
        Ok(Self { inner })
    }

    pub fn len(&self) -> usize {
        match &self.inner {
            #[cfg(feature = "cuda")]
            PinnedHostBufInner::Cuda(b) => b.len(),
            #[cfg(feature = "hip")]
            PinnedHostBufInner::Hip(b) => b.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn as_slice(&self) -> &[f32] {
        match &self.inner {
            #[cfg(feature = "cuda")]
            PinnedHostBufInner::Cuda(b) => b.as_slice(),
            #[cfg(feature = "hip")]
            PinnedHostBufInner::Hip(b) => b.as_slice(),
        }
    }

    pub fn as_mut_slice(&mut self) -> &mut [f32] {
        match &mut self.inner {
            #[cfg(feature = "cuda")]
            PinnedHostBufInner::Cuda(b) => b.as_mut_slice(),
            #[cfg(feature = "hip")]
            PinnedHostBufInner::Hip(b) => b.as_mut_slice(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_backend_pref_variants() {
        assert_eq!(parse_backend_pref(""), BackendPref::Auto);
        assert_eq!(parse_backend_pref("auto"), BackendPref::Auto);
        assert_eq!(parse_backend_pref("AUTO"), BackendPref::Auto);
        assert_eq!(parse_backend_pref("unknown"), BackendPref::Auto);
        assert_eq!(parse_backend_pref("cuda"), BackendPref::Cuda);
        assert_eq!(parse_backend_pref("  CUDA "), BackendPref::Cuda);
        assert_eq!(parse_backend_pref("nvidia"), BackendPref::Cuda);
        assert_eq!(parse_backend_pref("hip"), BackendPref::Hip);
        assert_eq!(parse_backend_pref("HIP"), BackendPref::Hip);
        assert_eq!(parse_backend_pref("amd"), BackendPref::Hip);
        assert_eq!(parse_backend_pref("rocm"), BackendPref::Hip);
    }

    #[test]
    fn prepare_hip_source_bridges_warp32_and_is_idempotent() {
        let raw = "extern \"C\" __global__ void k() { int x = __shfl_up_sync(0xffffffff, 1, 1); }\n";
        let once = prelude::prepare_hip_source(raw);
        assert!(once.contains("#ifdef __HIP_PLATFORM_AMD__"));
        assert!(once.contains("__gtopen_all_32"));
        assert!(once.contains("if (warpSize == 32)"));
        assert!(once.contains("__ballot(pred)"));
        assert!(once.contains("#define __shfl_sync(mask, val, lane) __shfl((val), (lane), 32)"));
        assert!(once.contains("#define __shfl_up_sync(mask, val, delta) __shfl_up((val), (delta), 32)"));
        assert!(once.contains("#define __shfl_down_sync(mask, val, delta) __shfl_down((val), (delta), 32)"));
        assert!(once.contains("#define __shfl_xor_sync(mask, val, lane) __shfl_xor((val), (lane), 32)"));
        assert!(once.contains("#define __all_sync(mask, pred) __gtopen_all_32((pred))"));
        assert!(once.contains("#line 1\nextern \"C\" __global__ void k()"));
        assert!(once.ends_with(raw));

        let twice = prelude::prepare_hip_source(&once);
        assert_eq!(once, twice);
    }

    #[test]
    fn launch_config_and_range_bounds() {
        let cfg = LaunchConfig::for_num_elems(257);
        assert_eq!(cfg.grid_dim, (2, 1, 1));
        assert_eq!(cfg.block_dim, (256, 1, 1));
        assert_eq!(cfg.shared_mem_bytes, 0);
        assert_eq!(LaunchConfig::for_num_elems(0).grid_dim, (0, 1, 1));

        assert_eq!(resolve_range(.., 10), (0, 10));
        assert_eq!(resolve_range(2..=5, 10), (2, 6));
        assert_eq!(resolve_range(3..3, 10), (3, 3));

        let oob = std::panic::catch_unwind(|| resolve_range(5..11, 10));
        assert!(oob.is_err());
        let inverted = std::panic::catch_unwind(|| resolve_range(6..4, 10));
        assert!(inverted.is_err());
    }

    #[test]
    fn gpu_context_new_handles_missing_driver_without_panic() {
        let res = std::panic::catch_unwind(|| GpuContext::new(0));
        assert!(res.is_ok(), "GpuContext::new must never panic");
    }

    #[cfg(feature = "hip")]
    #[test]
    fn hip_discovery_sorts_versions_ranks_dlls_and_pairs_sdks() {
        use std::fs;
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("gtopen_hip_disc_{}_{stamp}", std::process::id()));
        let _ = fs::remove_dir_all(&root);

        let rocm_root = root.join("ROCm");
        let v62 = rocm_root.join("6.2").join("bin");
        let v642 = rocm_root.join("6.4.2").join("bin");
        let v72 = rocm_root.join("7.2").join("bin");
        let v101 = rocm_root.join("10.1").join("bin");
        let custom = root.join("custom").join("bin");
        for d in [&v62, &v642, &v72, &v101, &custom] {
            fs::create_dir_all(d).unwrap();
        }

        // Populate SDK bins and ensure hiprtc-builtins*.dll is ignored.
        fs::write(v62.join("amdhip64_6.dll"), b"").unwrap();
        fs::write(v62.join("hiprtc0602.dll"), b"").unwrap();

        fs::write(v642.join("amdhip64_6.dll"), b"").unwrap();
        fs::write(v642.join("hiprtc0604.dll"), b"").unwrap();
        fs::write(v642.join("hiprtc-builtins0604.dll"), b"").unwrap();

        fs::write(v72.join("amdhip64.dll"), b"").unwrap();
        fs::write(v72.join("amdhip64_6.dll"), b"").unwrap();
        fs::write(v72.join("amdhip64_7.dll"), b"").unwrap();
        fs::write(v72.join("hiprtc.dll"), b"").unwrap();
        fs::write(v72.join("hiprtc0700.dll"), b"").unwrap();
        fs::write(v72.join("hiprtc0702.dll"), b"").unwrap();
        fs::write(v72.join("hiprtc-builtins0702.dll"), b"").unwrap();

        fs::write(v101.join("amdhip64_7.dll"), b"").unwrap();
        fs::write(v101.join("hiprtc1001.dll"), b"").unwrap();

        // Also test standalone custom dir with only hiprtc (no amdhip64 -> not paired).
        fs::write(custom.join("hiprtc0604.dll"), b"").unwrap();

        let env = hip::HipEnv {
            gtopen_hip_dir: Some(custom.parent().unwrap().display().to_string()),
            ..Default::default()
        };
        let plan = hip::discover_hip_candidates_with(&env, None, None, &[&rocm_root], true);

        // Paired list must exclude `custom` (no amdhip64) and order 10.1 > 7.2 > 6.4.2 > 6.2 numerically.
        assert_eq!(
            plan.paired,
            vec![
                (v101.join("amdhip64_7.dll"), v101.join("hiprtc1001.dll")),
                (v72.join("amdhip64_7.dll"), v72.join("hiprtc0702.dll")),
                (v642.join("amdhip64_6.dll"), v642.join("hiprtc0604.dll")),
                (v62.join("amdhip64_6.dll"), v62.join("hiprtc0602.dll")),
            ]
        );

        // Within v72, amdhip64_7 > amdhip64_6 > amdhip64, and hiprtc0702 > hiprtc0700 > hiprtc.
        let v72_hips: Vec<_> = plan
            .hip_candidates
            .iter()
            .filter(|p| p.parent() == Some(v72.as_path()))
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(v72_hips, vec!["amdhip64_7.dll", "amdhip64_6.dll", "amdhip64.dll"]);

        let v72_rtcs: Vec<_> = plan
            .rtc_candidates
            .iter()
            .filter(|p| p.parent() == Some(v72.as_path()))
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(v72_rtcs, vec!["hiprtc0702.dll", "hiprtc0700.dll", "hiprtc.dll"]);

        // Make sure builtins DLL never appears anywhere in rtc_candidates.
        assert!(plan
            .rtc_candidates
            .iter()
            .all(|p| !p.to_string_lossy().contains("builtins")));

        let _ = fs::remove_dir_all(&root);
    }
}
