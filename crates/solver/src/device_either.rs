//! device.rs for a program with both makes built in: every type is one of the
//! two, every call goes to the same call of the one it is.

use std::{fmt, sync::OnceLock};

/// Whether this computer has an NVIDIA card: asked once, and of the driver
/// only, so a card that is busy or full for a moment still counts.
pub fn nvidia() -> bool {
    static NVIDIA: OnceLock<bool> = OnceLock::new();
    *NVIDIA.get_or_init(|| {
        // cudarc panics on a driver without the calls it needs
        std::panic::catch_unwind(|| {
            // SAFETY: loads NVIDIA's library by its name, as cudarc does.
            let present = unsafe { cudarc::driver::sys::is_culib_present() };
            present && cudarc::driver::CudaContext::device_count().is_ok_and(|n| n > 0)
        })
        .unwrap_or(false)
    })
}

macro_rules! either_error {
    ($name:ident, $nvidia:ty, $amd:ty) => {
        #[derive(Clone)]
        pub enum $name {
            Nvidia($nvidia),
            Amd($amd),
        }
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self {
                    Self::Nvidia(e) => write!(f, "cuda: {e:?}"),
                    Self::Amd(e) => write!(f, "{e:?}"),
                }
            }
        }
        impl From<$nvidia> for $name {
            fn from(e: $nvidia) -> Self {
                Self::Nvidia(e)
            }
        }
        impl From<$amd> for $name {
            fn from(e: $amd) -> Self {
                Self::Amd(e)
            }
        }
    };
}

pub mod nvrtc {
    use super::*;
    use crate::hip::nvrtc as amd;
    use cudarc::nvrtc as nv;

    pub use nv::CompileOptions;

    #[derive(Clone)]
    pub enum Ptx {
        Nvidia(nv::Ptx),
        Amd(amd::Ptx),
    }

    either_error!(
        CompileError,
        crate::gpu::programs::CompileError,
        amd::CompileError
    );

    pub fn compile_ptx_with_opts<S: AsRef<str>>(
        source: S,
        options: CompileOptions,
    ) -> Result<Ptx, CompileError> {
        Ok(if nvidia() {
            Ptx::Nvidia(crate::gpu::programs::compile_ptx_with_opts(
                source, options,
            )?)
        } else {
            Ptx::Amd(amd::compile_ptx_with_opts(source, Default::default())?)
        })
    }
}

pub mod driver {
    use std::{ops::RangeBounds, sync::Arc};

    use super::*;
    use crate::hip::driver as amd;
    use cudarc::driver as nv;

    use amd::PushKernelArg as _;
    use nv::PushKernelArg as _;

    pub use amd::HostSlice;
    pub use nv::{sys, DeviceRepr, LaunchConfig, ValidAsZeroBits};

    either_error!(DriverError, nv::DriverError, amd::DriverError);
    type Done<T = ()> = Result<T, DriverError>;

    /// Two things of one solve that are of different makes: cannot happen,
    /// since [`nvidia`] is asked once.
    fn mixed() -> ! {
        unreachable!("an NVIDIA and an AMD card in one solve")
    }

    fn amd_config(c: LaunchConfig) -> amd::LaunchConfig {
        amd::LaunchConfig {
            grid_dim: c.grid_dim,
            block_dim: c.block_dim,
            shared_mem_bytes: c.shared_mem_bytes,
        }
    }

    pub mod result {
        use super::*;
        use std::ffi::c_void;

        /// # Safety
        /// Freed with [`free_host`] and not used after.
        pub unsafe fn malloc_host(bytes: usize, flags: u32) -> Done<*mut c_void> {
            // SAFETY: the caller's word, for this and the ones below.
            Ok(if nvidia() {
                unsafe { nv::result::malloc_host(bytes, flags) }?
            } else {
                unsafe { amd::result::malloc_host(bytes, flags) }?
            })
        }

        /// # Safety
        /// `pointer` came from [`malloc_host`] and is not used again.
        pub unsafe fn free_host(pointer: *mut c_void) -> Done {
            if nvidia() {
                unsafe { nv::result::free_host(pointer) }?;
            } else {
                unsafe { amd::result::free_host(pointer) }?;
            }
            Ok(())
        }
    }

    macro_rules! either {
        ($($name:ident: $held:ident),*) => {$(
            #[derive(Debug)]
            pub enum $name {
                Nvidia($held<nv::$name>),
                Amd($held<amd::$name>),
            }
        )*};
    }
    type Held<T> = T;
    either!(CudaContext: Arc, CudaStream: Arc, CudaModule: Arc, CudaFunction: Held);

    pub enum CudaGraph {
        Nvidia(nv::CudaGraph),
        Amd(amd::CudaGraph),
    }

    impl CudaContext {
        pub fn new(ordinal: usize) -> Done<Arc<Self>> {
            Ok(Arc::new(if nvidia() {
                Self::Nvidia(nv::CudaContext::new(ordinal)?)
            } else {
                Self::Amd(amd::CudaContext::new(ordinal)?)
            }))
        }

        /// # Safety
        /// As cudarc's.
        pub unsafe fn disable_event_tracking(&self) {
            match self {
                Self::Nvidia(c) => unsafe { c.disable_event_tracking() },
                Self::Amd(c) => unsafe { c.disable_event_tracking() },
            }
        }

        pub fn compute_capability(&self) -> Done<(i32, i32)> {
            Ok(match self {
                Self::Nvidia(c) => c.compute_capability()?,
                Self::Amd(c) => c.compute_capability()?,
            })
        }

        pub fn name(&self) -> Done<String> {
            Ok(match self {
                Self::Nvidia(c) => c.name()?,
                Self::Amd(c) => c.name()?,
            })
        }

        pub fn bind_to_thread(&self) -> Done {
            match self {
                Self::Nvidia(c) => c.bind_to_thread()?,
                Self::Amd(c) => c.bind_to_thread()?,
            }
            Ok(())
        }

        pub fn mem_get_info(&self) -> Done<(usize, usize)> {
            Ok(match self {
                Self::Nvidia(c) => c.mem_get_info()?,
                Self::Amd(c) => c.mem_get_info()?,
            })
        }

        pub fn new_stream(self: &Arc<Self>) -> Done<Arc<CudaStream>> {
            Ok(Arc::new(match &**self {
                Self::Nvidia(c) => CudaStream::Nvidia(c.new_stream()?),
                Self::Amd(c) => CudaStream::Amd(c.new_stream()?),
            }))
        }

        pub fn load_module(self: &Arc<Self>, program: nvrtc::Ptx) -> Done<Arc<CudaModule>> {
            Ok(Arc::new(match (&**self, program) {
                (Self::Nvidia(c), nvrtc::Ptx::Nvidia(p)) => CudaModule::Nvidia(c.load_module(p)?),
                (Self::Amd(c), nvrtc::Ptx::Amd(p)) => CudaModule::Amd(c.load_module(p)?),
                _ => mixed(),
            }))
        }
    }

    impl CudaModule {
        pub fn load_function(self: &Arc<Self>, name: &str) -> Done<CudaFunction> {
            Ok(match &**self {
                Self::Nvidia(m) => CudaFunction::Nvidia(m.load_function(name)?),
                Self::Amd(m) => CudaFunction::Amd(m.load_function(name)?),
            })
        }
    }

    impl CudaFunction {
        pub fn set_attribute(&self, attribute: sys::CUfunction_attribute, value: i32) -> Done {
            match self {
                Self::Nvidia(f) => f.set_attribute(attribute, value)?,
                Self::Amd(f) => f.set_attribute(attribute, value)?,
            }
            Ok(())
        }
    }

    #[derive(Debug)]
    pub enum CudaSlice<T> {
        Nvidia(nv::CudaSlice<T>),
        Amd(amd::CudaSlice<T>),
    }
    #[derive(Debug)]
    pub enum CudaView<'a, T> {
        Nvidia(nv::CudaView<'a, T>),
        Amd(amd::CudaView<'a, T>),
    }
    #[derive(Debug)]
    pub enum CudaViewMut<'a, T> {
        Nvidia(nv::CudaViewMut<'a, T>),
        Amd(amd::CudaViewMut<'a, T>),
    }

    impl<T> CudaSlice<T> {
        pub fn len(&self) -> usize {
            match self {
                Self::Nvidia(s) => s.len(),
                Self::Amd(s) => s.len(),
            }
        }
        pub fn is_empty(&self) -> bool {
            self.len() == 0
        }
        pub fn num_bytes(&self) -> usize {
            match self {
                Self::Nvidia(s) => s.num_bytes(),
                Self::Amd(s) => s.num_bytes(),
            }
        }
        pub fn slice(&self, bounds: impl RangeBounds<usize>) -> CudaView<'_, T> {
            match self {
                Self::Nvidia(s) => CudaView::Nvidia(s.slice(bounds)),
                Self::Amd(s) => CudaView::Amd(s.slice(bounds)),
            }
        }
        pub fn slice_mut(&mut self, bounds: impl RangeBounds<usize>) -> CudaViewMut<'_, T> {
            match self {
                Self::Nvidia(s) => CudaViewMut::Nvidia(s.slice_mut(bounds)),
                Self::Amd(s) => CudaViewMut::Amd(s.slice_mut(bounds)),
            }
        }
    }

    impl<'a, T> CudaView<'a, T> {
        /// # Safety
        /// As cudarc's: the bytes are values of the new type.
        pub unsafe fn transmute<S>(&self, len: usize) -> Option<CudaView<'a, S>> {
            // SAFETY: the caller's word, for both.
            Some(match self {
                Self::Nvidia(v) => CudaView::Nvidia(unsafe { v.transmute(len) }?),
                Self::Amd(v) => CudaView::Amd(unsafe { v.transmute(len) }?),
            })
        }
    }
    impl<T> CudaViewMut<'_, T> {
        /// # Safety
        /// As [`CudaView::transmute`].
        pub unsafe fn transmute_mut<S>(&mut self, len: usize) -> Option<CudaViewMut<'_, S>> {
            // SAFETY: the caller's word, for both.
            Some(match self {
                Self::Nvidia(v) => CudaViewMut::Nvidia(unsafe { v.transmute_mut(len) }?),
                Self::Amd(v) => CudaViewMut::Amd(unsafe { v.transmute_mut(len) }?),
            })
        }
    }

    /// Device memory that can be read, all of it as a view.
    pub trait DevicePtr<T> {
        fn whole(&self) -> CudaView<'_, T>;

        /// The address, and a guard as cudarc's.
        fn device_ptr<'a>(&'a self, stream: &'a CudaStream) -> (u64, Guard<'a>)
        where
            T: 'a,
        {
            match (self.whole(), stream) {
                (CudaView::Nvidia(v), CudaStream::Nvidia(s)) => {
                    let (address, guard) = v.view_ptr(s);
                    (address, Guard(Some(guard)))
                }
                (CudaView::Amd(v), CudaStream::Amd(s)) => {
                    (amd::DevicePtr::device_ptr(&v, s).0, Guard(None))
                }
                _ => mixed(),
            }
        }
    }
    pub struct Guard<'a>(#[allow(dead_code)] Option<nv::SyncOnDrop<'a>>);

    pub trait DevicePtrMut<T>: DevicePtr<T> {
        fn whole_mut(&mut self) -> CudaViewMut<'_, T>;
    }

    impl<T> DevicePtr<T> for CudaSlice<T> {
        fn whole(&self) -> CudaView<'_, T> {
            match self {
                Self::Nvidia(s) => CudaView::Nvidia(s.as_view()),
                Self::Amd(s) => CudaView::Amd(s.slice(..)),
            }
        }
    }
    impl<T> DevicePtrMut<T> for CudaSlice<T> {
        fn whole_mut(&mut self) -> CudaViewMut<'_, T> {
            match self {
                Self::Nvidia(s) => CudaViewMut::Nvidia(s.as_view_mut()),
                Self::Amd(s) => CudaViewMut::Amd(s.slice_mut(..)),
            }
        }
    }
    impl<T> DevicePtr<T> for CudaView<'_, T> {
        fn whole(&self) -> CudaView<'_, T> {
            match self {
                Self::Nvidia(v) => CudaView::Nvidia(v.slice(..)),
                Self::Amd(v) => CudaView::Amd(v.again()),
            }
        }
    }
    impl<T> DevicePtr<T> for CudaViewMut<'_, T> {
        fn whole(&self) -> CudaView<'_, T> {
            match self {
                Self::Nvidia(v) => CudaView::Nvidia(v.as_view()),
                Self::Amd(v) => CudaView::Amd(v.as_view()),
            }
        }
    }
    impl<T> DevicePtrMut<T> for CudaViewMut<'_, T> {
        fn whole_mut(&mut self) -> CudaViewMut<'_, T> {
            match self {
                Self::Nvidia(v) => CudaViewMut::Nvidia(v.slice_mut(..)),
                Self::Amd(v) => CudaViewMut::Amd(v.again_mut()),
            }
        }
    }

    impl CudaStream {
        pub fn synchronize(&self) -> Done {
            match self {
                Self::Nvidia(s) => s.synchronize()?,
                Self::Amd(s) => s.synchronize()?,
            }
            Ok(())
        }

        pub fn null<T>(self: &Arc<Self>) -> Done<CudaSlice<T>> {
            Ok(match &**self {
                Self::Nvidia(s) => CudaSlice::Nvidia(s.null()?),
                Self::Amd(s) => CudaSlice::Amd(s.null()?),
            })
        }

        pub fn alloc_zeros<T: DeviceRepr + ValidAsZeroBits>(
            self: &Arc<Self>,
            len: usize,
        ) -> Done<CudaSlice<T>> {
            Ok(match &**self {
                Self::Nvidia(s) => CudaSlice::Nvidia(s.alloc_zeros(len)?),
                Self::Amd(s) => CudaSlice::Amd(s.alloc_zeros(len)?),
            })
        }

        pub fn memset_zeros<T: DeviceRepr + ValidAsZeroBits, Dst: DevicePtrMut<T>>(
            self: &Arc<Self>,
            dst: &mut Dst,
        ) -> Done {
            match (&**self, dst.whole_mut()) {
                (Self::Nvidia(s), CudaViewMut::Nvidia(mut d)) => s.memset_zeros(&mut d)?,
                (Self::Amd(s), CudaViewMut::Amd(mut d)) => s.memset_zeros(&mut d)?,
                _ => mixed(),
            }
            Ok(())
        }

        pub fn clone_htod<T: DeviceRepr, Src: HostSlice<T> + ?Sized>(
            self: &Arc<Self>,
            src: &Src,
        ) -> Done<CudaSlice<T>> {
            Ok(match &**self {
                Self::Nvidia(s) => CudaSlice::Nvidia(s.clone_htod(src.values())?),
                Self::Amd(s) => CudaSlice::Amd(s.clone_htod(src.values())?),
            })
        }

        pub fn memcpy_htod<T: DeviceRepr, Src: HostSlice<T> + ?Sized, Dst: DevicePtrMut<T>>(
            self: &Arc<Self>,
            src: &Src,
            dst: &mut Dst,
        ) -> Done {
            match (&**self, dst.whole_mut()) {
                (Self::Nvidia(s), CudaViewMut::Nvidia(mut d)) => {
                    s.memcpy_htod(src.values(), &mut d)?
                }
                (Self::Amd(s), CudaViewMut::Amd(mut d)) => s.memcpy_htod(src.values(), &mut d)?,
                _ => mixed(),
            }
            Ok(())
        }

        pub fn clone_dtoh<T: DeviceRepr, Src: DevicePtr<T>>(
            self: &Arc<Self>,
            src: &Src,
        ) -> Done<Vec<T>> {
            Ok(match (&**self, src.whole()) {
                (Self::Nvidia(s), CudaView::Nvidia(v)) => s.clone_dtoh(&v)?,
                (Self::Amd(s), CudaView::Amd(v)) => s.clone_dtoh(&v)?,
                _ => mixed(),
            })
        }

        pub fn memcpy_dtoh<T: DeviceRepr, Src: DevicePtr<T>, Dst: HostSlice<T> + ?Sized>(
            self: &Arc<Self>,
            src: &Src,
            dst: &mut Dst,
        ) -> Done {
            match (&**self, src.whole()) {
                (Self::Nvidia(s), CudaView::Nvidia(v)) => s.memcpy_dtoh(&v, dst.values_mut())?,
                (Self::Amd(s), CudaView::Amd(v)) => s.memcpy_dtoh(&v, dst.values_mut())?,
                _ => mixed(),
            }
            Ok(())
        }

        pub fn memcpy_dtod<T, Src: DevicePtr<T>, Dst: DevicePtrMut<T>>(
            self: &Arc<Self>,
            src: &Src,
            dst: &mut Dst,
        ) -> Done {
            match (&**self, src.whole(), dst.whole_mut()) {
                (Self::Nvidia(s), CudaView::Nvidia(v), CudaViewMut::Nvidia(mut d)) => {
                    s.memcpy_dtod(&v, &mut d)?
                }
                (Self::Amd(s), CudaView::Amd(v), CudaViewMut::Amd(mut d)) => {
                    s.memcpy_dtod(&v, &mut d)?
                }
                _ => mixed(),
            }
            Ok(())
        }

        pub fn begin_capture(&self, mode: sys::CUstreamCaptureMode) -> Done {
            match self {
                Self::Nvidia(s) => s.begin_capture(mode)?,
                Self::Amd(s) => s.begin_capture(mode)?,
            }
            Ok(())
        }

        pub fn end_capture(
            self: &Arc<Self>,
            flags: sys::CUgraphInstantiate_flags,
        ) -> Done<Option<CudaGraph>> {
            Ok(match &**self {
                Self::Nvidia(s) => s.end_capture(flags)?.map(CudaGraph::Nvidia),
                Self::Amd(s) => s.end_capture(flags)?.map(CudaGraph::Amd),
            })
        }

        pub fn launch_builder<'a>(&'a self, function: &'a CudaFunction) -> LaunchArgs<'a> {
            match (self, function) {
                (Self::Nvidia(s), CudaFunction::Nvidia(f)) => {
                    LaunchArgs::Nvidia(s.launch_builder(f))
                }
                (Self::Amd(s), CudaFunction::Amd(f)) => LaunchArgs::Amd(s.launch_builder(f)),
                _ => mixed(),
            }
        }
    }

    impl CudaGraph {
        pub fn launch(&self) -> Done {
            match self {
                Self::Nvidia(g) => g.launch()?,
                Self::Amd(g) => g.launch()?,
            }
            Ok(())
        }
    }

    pub enum LaunchArgs<'a> {
        Nvidia(nv::LaunchArgs<'a>),
        Amd(amd::LaunchArgs<'a>),
    }

    /// # Safety
    /// The argument is what the kernel expects in its place.
    pub unsafe trait PushKernelArg<T> {
        fn arg(&mut self, arg: T) -> &mut Self;
    }

    unsafe impl<'a, 'b: 'a, T: DeviceRepr> PushKernelArg<&'b T> for LaunchArgs<'a> {
        fn arg(&mut self, arg: &'b T) -> &mut Self {
            match self {
                Self::Nvidia(l) => _ = l.arg(arg),
                Self::Amd(l) => _ = l.arg(arg),
            }
            self
        }
    }

    macro_rules! device_arguments {
        ($([$($life:tt)*] $kind:ident, $t:ty;)*) => {$(
            unsafe impl<'a, 'b: 'a, $($life)* T> PushKernelArg<$t> for LaunchArgs<'a> {
                fn arg(&mut self, arg: $t) -> &mut Self {
                    match (&mut *self, arg) {
                        (Self::Nvidia(l), $kind::Nvidia(s)) => _ = l.arg(s),
                        (Self::Amd(l), $kind::Amd(s)) => _ = l.arg(s),
                        _ => mixed(),
                    }
                    self
                }
            }
        )*};
    }
    device_arguments! {
        [] CudaSlice, &'b CudaSlice<T>;
        [] CudaSlice, &'b mut CudaSlice<T>;
        ['c: 'b,] CudaView, &'b CudaView<'c, T>;
        ['c: 'b,] CudaViewMut, &'b mut CudaViewMut<'c, T>;
    }

    impl LaunchArgs<'_> {
        /// # Safety
        /// The arguments fit the kernel, and it stays inside their buffers.
        pub unsafe fn launch(&mut self, config: LaunchConfig) -> Done {
            match self {
                Self::Nvidia(l) => _ = unsafe { l.launch(config) }?,
                Self::Amd(l) => unsafe { l.launch(amd_config(config)) }?,
            }
            Ok(())
        }
    }
}
