//! Thin CUDA passthrough backend wrapping `cudarc`.

use std::{fmt, sync::Arc};

use cudarc::{
    driver::{sys, CudaContext, CudaFunction, DriverError},
    nvrtc::{compile_ptx_with_opts, CompileError, CompileOptions, Ptx},
};

use super::{CaptureMode, GraphInstantiateFlags};

#[derive(Debug)]
pub enum CudaBackendError {
    Driver(DriverError),
    Nvrtc(CompileError),
    Unavailable(String),
}

impl CudaBackendError {
    pub(crate) fn is_oom(&self) -> bool {
        matches!(
            self,
            Self::Driver(DriverError(sys::CUresult::CUDA_ERROR_OUT_OF_MEMORY))
        )
    }
}

impl fmt::Display for CudaBackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Driver(err) => write!(f, "cuda: {err:?}"),
            Self::Nvrtc(err) => write!(f, "cuda nvrtc: {err:?}"),
            Self::Unavailable(msg) => write!(f, "cuda: {msg}"),
        }
    }
}

impl std::error::Error for CudaBackendError {}

impl From<DriverError> for CudaBackendError {
    fn from(err: DriverError) -> Self {
        Self::Driver(err)
    }
}

impl From<CompileError> for CudaBackendError {
    fn from(err: CompileError) -> Self {
        Self::Nvrtc(err)
    }
}

pub(crate) fn new_context(ordinal: usize) -> Result<Arc<CudaContext>, CudaBackendError> {
    // Without a CUDA driver/runtime installed, cudarc panics inside dynamic-loading init.
    // Catch that so auto-probe falls back cleanly to HIP or CPU.
    match std::panic::catch_unwind(|| CudaContext::new(ordinal)) {
        Ok(Ok(ctx)) => Ok(ctx),
        Ok(Err(err)) => Err(CudaBackendError::Driver(err)),
        Err(_) => Err(CudaBackendError::Unavailable(
            "CUDA runtime/driver unavailable".to_string(),
        )),
    }
}

pub(crate) fn compile_kernel(ctx: &CudaContext, source: &str) -> Result<Ptx, CudaBackendError> {
    let (cc_maj, cc_min) = ctx.compute_capability()?;
    let arch: &'static str = Box::leak(format!("compute_{cc_maj}{cc_min}").into_boxed_str());
    Ok(compile_ptx_with_opts(
        source,
        CompileOptions {
            arch: Some(arch),
            ..Default::default()
        },
    )?)
}

pub(crate) fn set_max_dynamic_shared_size(
    func: &CudaFunction,
    bytes: usize,
) -> Result<(), CudaBackendError> {
    func.set_attribute(
        sys::CUfunction_attribute::CU_FUNC_ATTRIBUTE_MAX_DYNAMIC_SHARED_SIZE_BYTES,
        bytes as i32,
    )?;
    Ok(())
}

pub(crate) fn capture_mode(mode: CaptureMode) -> sys::CUstreamCaptureMode {
    match mode {
        CaptureMode::Global => sys::CUstreamCaptureMode::CU_STREAM_CAPTURE_MODE_GLOBAL,
        CaptureMode::ThreadLocal => sys::CUstreamCaptureMode::CU_STREAM_CAPTURE_MODE_THREAD_LOCAL,
        CaptureMode::Relaxed => sys::CUstreamCaptureMode::CU_STREAM_CAPTURE_MODE_RELAXED,
    }
}

pub(crate) fn graph_flags(flags: GraphInstantiateFlags) -> sys::CUgraphInstantiate_flags {
    match flags {
        GraphInstantiateFlags::AutoFreeOnLaunch => {
            sys::CUgraphInstantiate_flags::CUDA_GRAPH_INSTANTIATE_FLAG_AUTO_FREE_ON_LAUNCH
        }
        GraphInstantiateFlags::UseNodePriority => {
            sys::CUgraphInstantiate_flags::CUDA_GRAPH_INSTANTIATE_FLAG_USE_NODE_PRIORITY
        }
    }
}

pub struct CudaPinnedBuf {
    ptr: *mut f32,
    len: usize,
}

unsafe impl Send for CudaPinnedBuf {}
unsafe impl Sync for CudaPinnedBuf {}

impl CudaPinnedBuf {
    pub fn new(ctx: &Arc<CudaContext>, len: usize) -> Result<Self, CudaBackendError> {
        ctx.bind_to_thread()?;
        let ptr = unsafe { cudarc::driver::result::malloc_host(len.max(1) * 4, 0) }?;
        Ok(Self {
            ptr: ptr as *mut f32,
            len,
        })
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn as_slice(&self) -> &[f32] {
        if self.len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
        }
    }

    pub fn as_mut_slice(&mut self) -> &mut [f32] {
        if self.len == 0 {
            &mut []
        } else {
            unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
        }
    }
}

impl Drop for CudaPinnedBuf {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                let _ = cudarc::driver::result::free_host(self.ptr as *mut std::ffi::c_void);
            }
            self.ptr = std::ptr::null_mut();
        }
    }
}
