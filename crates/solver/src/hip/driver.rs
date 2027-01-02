//! The part of `cudarc::driver` the engines use, on AMD's HIP runtime, under
//! the same names: the host code of the engines is one for both makes
//! (device.rs).
//!
//! Plain where cudarc is clever, since nobody could watch it run while it was
//! written:
//! - Everything goes to the card's own (null) stream, in order; copies return
//!   when they are done.
//! - A "graph" is the list of what was asked for while it was recorded, asked
//!   for again. HIP's graphs are not documented for Windows, and the results
//!   are the same: a kernel gets the same arguments either way.
//! - It waits for the card now and then, so that no piece of work comes near the
//!   time Windows gives one (`Piece`).
//! - After every copy to the host the card has to show that it still works
//!   (`Pulse`).

use std::{
    ffi::{c_int, c_void, CString},
    fmt,
    marker::PhantomData,
    ops::{Bound, RangeBounds},
    ptr::null_mut,
    sync::{atomic::Ordering, Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use super::{
    card::{self, Card, HELD, LOST},
    library::{Handle, Runtime},
    nvrtc::Ptx,
    pieces::{self, Block, Pieces},
};

/// A failed call, in words.
#[derive(Clone, PartialEq, Eq)]
pub struct DriverError(pub String);

impl fmt::Debug for DriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AMD card: {}", self.0)
    }
}

impl From<String> for DriverError {
    fn from(said: String) -> Self {
        DriverError(said)
    }
}

type Done<T = ()> = Result<T, DriverError>;

#[cfg(feature = "gpu")]
pub use cudarc::driver::{DeviceRepr, ValidAsZeroBits};

#[cfg(not(feature = "gpu"))]
pub use plain::{DeviceRepr, ValidAsZeroBits};

#[cfg(not(feature = "gpu"))]
mod plain {
    /// # Safety
    /// The type is the same bytes on the host and in a kernel.
    pub unsafe trait DeviceRepr {}
    /// # Safety
    /// All bits zero is a value of the type.
    pub unsafe trait ValidAsZeroBits {}

    macro_rules! numbers {
        ($($t:ty),*) => {$(
            unsafe impl DeviceRepr for $t {}
            unsafe impl ValidAsZeroBits for $t {}
        )*};
    }
    numbers!(u8, i8, u16, i16, u32, i32, u64, i64, usize, f32, f64);
    unsafe impl<T: DeviceRepr, const N: usize> DeviceRepr for [T; N] {}
}

/// The names of cudarc's `sys` the engines mention: how a CUDA graph is made
/// (here there is one way), and the attribute they set.
#[cfg(not(feature = "gpu"))]
#[allow(non_camel_case_types)]
pub mod sys {
    pub enum CUstreamCaptureMode {
        CU_STREAM_CAPTURE_MODE_THREAD_LOCAL,
    }
    pub enum CUgraphInstantiate_flags {
        CUDA_GRAPH_INSTANTIATE_FLAG_AUTO_FREE_ON_LAUNCH,
    }
    pub enum CUfunction_attribute {
        CU_FUNC_ATTRIBUTE_MAX_DYNAMIC_SHARED_SIZE_BYTES,
    }
}
#[cfg(feature = "gpu")]
pub use cudarc::driver::sys;

pub mod result {
    use super::*;

    /// Page-locked host memory.
    ///
    /// # Safety
    /// Freed with [`free_host`] and not used after.
    pub unsafe fn malloc_host(bytes: usize, flags: u32) -> Done<*mut c_void> {
        let runtime = card::bind(card::card()?)?;
        let mut pointer = null_mut();
        runtime.check(
            &format!("hipHostMalloc of {} MB", bytes / 1_000_000),
            // SAFETY: the pointer goes to a local of ours.
            unsafe { (runtime.hipHostMalloc)(&mut pointer, bytes, flags) },
        )?;
        Ok(pointer)
    }

    /// # Safety
    /// `pointer` came from [`malloc_host`] and is not used again.
    pub unsafe fn free_host(pointer: *mut c_void) -> Done {
        let runtime = card::runtime()?;
        // SAFETY: the caller's word.
        Ok(runtime.check("hipHostFree", unsafe { (runtime.hipHostFree)(pointer) })?)
    }
}

#[derive(Debug)]
pub struct CudaContext {
    card: &'static Card,
}

impl CudaContext {
    /// `_ordinal` is ignored: [`card::card`] picks the card.
    pub fn new(_ordinal: usize) -> Done<Arc<Self>> {
        let card = card::card()?;
        still_works(card)?;
        Ok(Arc::new(CudaContext { card }))
    }

    /// Nothing is tracked here.
    ///
    /// # Safety
    /// None needed; cudarc's is unsafe.
    pub unsafe fn disable_event_tracking(&self) {}

    /// An NVIDIA number, asked for to name an NVIDIA architecture (which
    /// nvrtc.rs ignores).
    pub fn compute_capability(&self) -> Done<(i32, i32)> {
        Ok((0, 0))
    }

    pub fn name(&self) -> Done<String> {
        Ok(self.card.name.clone())
    }

    pub fn bind_to_thread(&self) -> Done {
        card::bind(self.card)?;
        Ok(())
    }

    pub fn mem_get_info(&self) -> Done<(usize, usize)> {
        Ok(card::memory(self.card)?)
    }

    pub fn new_stream(self: &Arc<Self>) -> Done<Arc<CudaStream>> {
        Ok(Arc::new(CudaStream {
            context: self.clone(),
            recorded: Mutex::new(None),
        }))
    }

    pub fn load_module(self: &Arc<Self>, program: Ptx) -> Done<Arc<CudaModule>> {
        let runtime = card::bind(self.card)?;
        let mut module = null_mut();
        // SAFETY: a code object from AMD's compiler, alive during the call.
        runtime.check("hipModuleLoadData", unsafe {
            (runtime.hipModuleLoadData)(&mut module, program.code.as_ptr() as *const c_void)
        })?;
        Ok(Arc::new(CudaModule {
            module,
            _code: program.code,
        }))
    }
}

/// Unloaded with the last of its functions.
#[derive(Debug)]
pub struct CudaModule {
    module: Handle,
    /// HIP keeps no copy of it, and reads it again when a kernel is looked up.
    _code: Arc<Vec<u8>>,
}

// SAFETY: HIP's handles may be used from any thread.
unsafe impl Send for CudaModule {}
unsafe impl Sync for CudaModule {}

impl Drop for CudaModule {
    fn drop(&mut self) {
        if let Ok(runtime) = card::card().and_then(card::bind) {
            // SAFETY: from hipModuleLoadData, and this is its only owner. What
            // still runs may be one of its kernels, so that ends first.
            unsafe {
                (runtime.hipDeviceSynchronize)();
                (runtime.hipModuleUnload)(self.module);
            }
        }
    }
}

impl CudaModule {
    pub fn load_function(self: &Arc<Self>, name: &str) -> Done<CudaFunction> {
        // (a kernel is looked up for the card the thread talks to)
        let runtime = card::bind(card::card()?)?;
        let text = CString::new(name).map_err(|e| e.to_string())?;
        let mut function = null_mut();
        // SAFETY: a loaded module and a terminated name.
        runtime.check(&format!("hipModuleGetFunction {name}"), unsafe {
            (runtime.hipModuleGetFunction)(&mut function, self.module, text.as_ptr())
        })?;
        Ok(CudaFunction {
            function,
            name: name.into(),
            _module: self.clone(),
        })
    }
}

#[derive(Clone, Debug)]
pub struct CudaFunction {
    function: Handle,
    name: Arc<str>,
    _module: Arc<CudaModule>,
}

// SAFETY: as for the module.
unsafe impl Send for CudaFunction {}
unsafe impl Sync for CudaFunction {}

impl CudaFunction {
    /// Whether every launch may ask for `bytes` of shared memory (the one
    /// attribute the engines set). HIP has no such setting, and it would start
    /// a kernel whose fixed arrays no longer fit beside what a launch asks for.
    pub fn set_attribute(&self, _: sys::CUfunction_attribute, bytes: i32) -> Done {
        const SHARED_SIZE_BYTES: c_int = 1; // (driver_types.h)
        let card = card::card()?;
        let runtime = card::bind(card)?;
        let mut fixed = 0;
        // SAFETY: an out-pointer to a local, and a loaded function.
        runtime.check(&format!("hipFuncGetAttribute {}", self.name), unsafe {
            (runtime.hipFuncGetAttribute)(&mut fixed, SHARED_SIZE_BYTES, self.function)
        })?;
        if fixed + bytes > card.shared_memory {
            return Err(format!(
                "{} has {fixed} bytes of its own, and a block can have {}",
                self.name, card.shared_memory
            )
            .into());
        }
        Ok(())
    }
}

/// Device memory of `len` values.
#[derive(Debug)]
pub struct CudaSlice<T> {
    /// 0 when `len` is.
    address: u64,
    len: usize,
    /// None when `len` is 0.
    block: Option<Block>,
    stream: Arc<CudaStream>,
    _of: PhantomData<*const T>,
}

// SAFETY: an address on the card; every use goes through HIP.
unsafe impl<T> Send for CudaSlice<T> {}
unsafe impl<T> Sync for CudaSlice<T> {}

impl<T> Drop for CudaSlice<T> {
    fn drop(&mut self) {
        if self.block.is_none() {
            return;
        }
        // what still runs may use it (a newer hipFree does not wait)
        let _ = self.stream.synchronize();
        self.block = None;
        HELD.fetch_sub(self.len * size_of::<T>(), Ordering::Relaxed);
    }
}

/// Part of a [`CudaSlice`].
#[derive(Debug)]
pub struct CudaView<'a, T> {
    address: u64,
    len: usize,
    _of: PhantomData<&'a T>,
}

#[derive(Debug)]
pub struct CudaViewMut<'a, T> {
    address: u64,
    len: usize,
    _of: PhantomData<&'a mut T>,
}

impl<'a, T> CudaView<'a, T> {
    /// The same memory as `len` values of another type, `None` where it is too
    /// small for them.
    ///
    /// # Safety
    /// Its bytes are such values.
    pub unsafe fn transmute<S>(&self, len: usize) -> Option<CudaView<'a, S>> {
        let fits = len * size_of::<S>() <= self.len * size_of::<T>();
        fits.then_some(CudaView {
            address: self.address,
            len,
            _of: PhantomData,
        })
    }
}
impl<T> CudaViewMut<'_, T> {
    /// # Safety
    /// As [`CudaView::transmute`].
    pub unsafe fn transmute_mut<S>(&mut self, len: usize) -> Option<CudaViewMut<'_, S>> {
        let fits = len * size_of::<S>() <= self.len * size_of::<T>();
        fits.then_some(CudaViewMut {
            address: self.address,
            len,
            _of: PhantomData,
        })
    }
}

#[cfg(feature = "gpu")] // for device_either.rs
impl<T> CudaView<'_, T> {
    pub(crate) fn again(&self) -> CudaView<'_, T> {
        CudaView {
            address: self.address,
            len: self.len,
            _of: PhantomData,
        }
    }
}
#[cfg(feature = "gpu")]
impl<T> CudaViewMut<'_, T> {
    pub(crate) fn as_view(&self) -> CudaView<'_, T> {
        CudaView {
            address: self.address,
            len: self.len,
            _of: PhantomData,
        }
    }
    pub(crate) fn again_mut(&mut self) -> CudaViewMut<'_, T> {
        CudaViewMut {
            address: self.address,
            len: self.len,
            _of: PhantomData,
        }
    }
}

/// First byte offset and length of `bounds` in `len` values of `T`. Panics
/// outside them, as cudarc does.
fn part<T>(len: usize, bounds: impl RangeBounds<usize>) -> (u64, usize) {
    let start = match bounds.start_bound() {
        Bound::Included(&i) => i,
        Bound::Excluded(&i) => i + 1,
        Bound::Unbounded => 0,
    };
    let end = match bounds.end_bound() {
        Bound::Included(&i) => i + 1,
        Bound::Excluded(&i) => i,
        Bound::Unbounded => len,
    };
    assert!(start <= end && end <= len, "{start}..{end} of {len}");
    ((start * size_of::<T>()) as u64, end - start)
}

impl<T> CudaSlice<T> {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn num_bytes(&self) -> usize {
        self.len * size_of::<T>()
    }
    pub fn slice(&self, bounds: impl RangeBounds<usize>) -> CudaView<'_, T> {
        let (offset, len) = part::<T>(self.len, bounds);
        CudaView {
            address: self.address + offset,
            len,
            _of: PhantomData,
        }
    }
    pub fn slice_mut(&mut self, bounds: impl RangeBounds<usize>) -> CudaViewMut<'_, T> {
        let (offset, len) = part::<T>(self.len, bounds);
        CudaViewMut {
            address: self.address + offset,
            len,
            _of: PhantomData,
        }
    }
}

/// Device memory that can be read: its address, and (as cudarc) a guard that
/// does nothing here.
pub trait DevicePtr<T> {
    fn device_ptr<'a>(&'a self, stream: &'a CudaStream) -> (u64, PhantomData<&'a T>);
    fn count(&self) -> usize;
}
pub trait DevicePtrMut<T>: DevicePtr<T> {}

macro_rules! device_ptr {
    ($($t:ty),*) => {$(
        impl<T> DevicePtr<T> for $t {
            fn device_ptr<'a>(&'a self, _: &'a CudaStream) -> (u64, PhantomData<&'a T>) {
                (self.address, PhantomData)
            }
            fn count(&self) -> usize {
                self.len
            }
        }
    )*};
}
device_ptr!(CudaSlice<T>, CudaView<'_, T>, CudaViewMut<'_, T>);
impl<T> DevicePtrMut<T> for CudaSlice<T> {}
impl<T> DevicePtrMut<T> for CudaViewMut<'_, T> {}

/// Host memory a copy can go to or come from.
pub trait HostSlice<T> {
    fn values(&self) -> &[T];
    fn values_mut(&mut self) -> &mut [T];
}

macro_rules! host_slice {
    ($([$($n:tt)*] $t:ty),*) => {$(
        impl<T $($n)*> HostSlice<T> for $t {
            fn values(&self) -> &[T] {
                self
            }
            fn values_mut(&mut self) -> &mut [T] {
                self
            }
        }
    )*};
}
host_slice!([] [T], [] Vec<T>, [, const N: usize] [T; N]);

#[derive(Clone, Copy, Debug)]
pub struct LaunchConfig {
    /// Blocks.
    pub grid_dim: (u32, u32, u32),
    /// Threads of a block.
    pub block_dim: (u32, u32, u32),
    pub shared_mem_bytes: u32,
}

/// The arguments of a launch: their bytes, each argument from a cell of its own
/// on.
#[derive(Clone, Debug, Default)]
struct Arguments {
    cells: Vec<u64>,
    /// The cell each one starts at.
    at: Vec<usize>,
}

impl Arguments {
    fn push<T: DeviceRepr>(&mut self, value: &T) {
        const { assert!(size_of::<T>() > 0 && align_of::<T>() <= 8) };
        let start = self.cells.len();
        self.at.push(start);
        self.cells.resize(start + size_of::<T>().div_ceil(8), 0);
        // SAFETY: as many bytes as the value has, into the cells made for them.
        unsafe {
            std::ptr::copy_nonoverlapping(
                (value as *const T).cast::<u8>(),
                self.cells[start..].as_mut_ptr().cast::<u8>(),
                size_of::<T>(),
            )
        };
    }

    /// Where each argument is, for HIP, which knows their sizes from the kernel.
    fn pointers(&self) -> Vec<*mut c_void> {
        let pointer = |&at: &usize| &self.cells[at] as *const u64 as *mut c_void;
        self.at.iter().map(pointer).collect()
    }
}

/// Something asked of the card, as it can be asked again.
#[derive(Clone, Debug)]
enum Work {
    Launch {
        function: CudaFunction,
        config: LaunchConfig,
        arguments: Arguments,
    },
    Copy {
        to: u64,
        from: u64,
        bytes: usize,
    },
    Zero {
        at: u64,
        bytes: usize,
    },
}

/// Work the card was sent and nobody has waited for yet. One for all streams,
/// which are the card's one.
struct Piece {
    blocks: u64,
    since: Option<Instant>,
    /// Blocks of threads after which the program waits for the card.
    most: u64,
    /// The longest a piece took, for hip-check.
    longest: Duration,
}

static PIECE: Mutex<Piece> = Mutex::new(Piece::NONE);

fn piece() -> MutexGuard<'static, Piece> {
    PIECE.lock().unwrap_or_else(|p| p.into_inner())
}

/// The longest the card has worked without a wait since this was last asked.
pub fn longest_piece() -> Duration {
    std::mem::take(&mut piece().longest)
}

impl Piece {
    const NONE: Piece = Piece {
        blocks: 0,
        since: None,
        most: Piece::FIRST,
        longest: Duration::ZERO,
    };

    /// `most` for a fast card.
    ///
    /// AMD's runtime hands Windows up to 256 launches at once. With the
    /// largest games of the Preflop Lab that is an estimated ten seconds of work
    /// and more, and Windows restarts a driver whose card does not answer for
    /// two. The runtime asks it not to, and Windows can interrupt a launch where
    /// hardware scheduling is on, but nobody has seen either hold here. This
    /// many blocks took an RX 9070 XT up to 0.31 seconds. A wait costs less than
    /// a hundredth of that.
    const MOST: u64 = 2_000_000;

    /// `most` to begin with, before the card has shown how fast it is.
    const FIRST: u64 = Piece::MOST / 8;

    /// What a piece should take at most: after a longer one the next are half as
    /// big, and twice as big after one that took a quarter of it.
    const LONG: Duration = Duration::from_millis(250);

    /// A launch went out. Whether that is enough for now.
    fn add(&mut self, config: &LaunchConfig) -> bool {
        let (x, y, z) = config.grid_dim;
        self.blocks += x as u64 * y as u64 * z as u64;
        self.since.get_or_insert_with(Instant::now);
        self.blocks >= self.most
    }

    /// The card has done everything it was sent.
    fn done(&mut self) {
        if let Some(since) = self.since.take() {
            self.took(since.elapsed());
        }
        self.blocks = 0;
    }

    fn took(&mut self, time: Duration) {
        self.longest = self.longest.max(time);
        if time > Piece::LONG {
            self.most = (self.most / 2).max(Piece::MOST / 64);
        } else if self.blocks >= self.most && time < Piece::LONG / 4 {
            self.most = (self.most * 2).min(Piece::MOST);
        }
    }
}

/// Four bytes of the card's, for the number it writes to show that it did what
/// it was asked before.
///
/// Windows restarts the driver of a card that does not answer for some seconds,
/// and from then on a program's work on it is not done. AMD's runtime told
/// nobody until the end of 2026: a launch, a wait and a copy all succeeded, and
/// the copy gave whatever was there. A solve would have ended "finished" with
/// numbers that nobody had worked out.
struct Pulse {
    /// 0 until the first one. Kept until the program ends.
    address: u64,
    number: u32,
}

static PULSE: Mutex<Pulse> = Mutex::new(Pulse {
    address: 0,
    number: 0,
});

impl Pulse {
    /// The card writes the next number. Whether that is what comes back.
    fn beats(&mut self, runtime: &Runtime) -> Result<bool, String> {
        if self.address == 0 {
            let mut pointer = null_mut();
            // SAFETY: the pointer goes to a local of ours.
            let code = unsafe { (runtime.hipMalloc)(&mut pointer, size_of::<u32>()) };
            runtime.check("hipMalloc of 4 bytes", code)?;
            self.address = pointer as u64;
        }
        self.number = self.number.wrapping_add(1);
        let (sent, mut came) = (self.number, 0u32);
        let at = self.address as *mut c_void;
        let to = &mut came as *mut u32 as *mut c_void;
        // SAFETY: the four bytes above, and a local as large.
        let codes = unsafe {
            [
                (runtime.hipMemsetD32)(at, sent as c_int, 1),
                (runtime.hipMemcpy)(to, at, size_of::<u32>(), Way::ToHost as c_int),
            ]
        };
        Ok(codes == [0, 0] && came == sent)
    }
}

/// An error once the card does nothing any more. That lasts, so when there is
/// none everything it was asked before was done too.
fn still_works(card: &Card) -> Done {
    let runtime = card::bind(card)?;
    let mut pulse = PULSE.lock().unwrap_or_else(|p| p.into_inner());
    if !pulse.beats(runtime)? {
        LOST.store(true, Ordering::Relaxed);
        card::bind(card)?;
    }
    Ok(())
}

/// `still_works` for the card of this computer.
pub(super) fn answers() -> Result<(), String> {
    let asked = card::card().map_err(DriverError).and_then(still_works);
    asked.map_err(|e| format!("{e:?}"))
}

/// `call` answered `code`: an error in words unless it is 0. For a card that
/// does nothing any more they say that, and not which call was the first to fail.
fn check(card: &Card, call: &str, code: c_int) -> Done {
    let Err(said) = card::runtime()?.check(call, code) else {
        return Ok(());
    };
    let _ = still_works(card);
    card::bind(card)?;
    Err(said.into())
}

#[derive(Debug)]
pub struct CudaStream {
    context: Arc<CudaContext>,
    /// Set while a graph is recorded.
    recorded: Mutex<Option<Vec<Work>>>,
}

/// Values of `hipMemcpyKind`.
#[derive(Clone, Copy)]
enum Way {
    ToCard = 1,
    ToHost = 2,
    OnCard = 3,
}

impl CudaStream {
    pub fn context(&self) -> &Arc<CudaContext> {
        &self.context
    }

    pub fn synchronize(&self) -> Done {
        let runtime = card::bind(self.context.card)?;
        // SAFETY: plain call.
        let code = unsafe { (runtime.hipDeviceSynchronize)() };
        check(self.context.card, "hipDeviceSynchronize", code)?;
        piece().done();
        Ok(())
    }

    fn recorded(&self) -> std::sync::MutexGuard<'_, Option<Vec<Work>>> {
        self.recorded.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Do `work`, or note it down while a graph is recorded.
    fn submit(&self, work: Work) -> Done {
        if let Some(list) = self.recorded().as_mut() {
            list.push(work);
            return Ok(());
        }
        card::bind(self.context.card)?;
        self.run(&work)
    }

    /// The card must be bound to the thread.
    fn run(&self, work: &Work) -> Done {
        let runtime = card::runtime()?;
        match work {
            Work::Launch {
                function,
                config,
                arguments,
            } => {
                let mut pointers = arguments.pointers();
                let (grid, block) = (config.grid_dim, config.block_dim);
                // SAFETY: whoever launched vouches for the arguments
                // (`LaunchArgs::launch`); HIP reads them during the call.
                let code = unsafe {
                    (runtime.hipModuleLaunchKernel)(
                        function.function,
                        grid.0,
                        grid.1,
                        grid.2,
                        block.0,
                        block.1,
                        block.2,
                        config.shared_mem_bytes,
                        null_mut(),
                        pointers.as_mut_ptr(),
                        null_mut(),
                    )
                };
                if code != 0 {
                    let call = format!(
                        "kernel {} ({} blocks of {} threads, {} bytes shared)",
                        function.name, grid.0, block.0, config.shared_mem_bytes
                    );
                    check(self.context.card, &call, code)?;
                }
                let enough = piece().add(config);
                if enough {
                    self.synchronize()?;
                }
                Ok(())
            }
            &Work::Copy { to, from, bytes } => {
                self.copy(to as *mut c_void, from as *const c_void, bytes, Way::OnCard)
            }
            &Work::Zero { at, bytes } => {
                if bytes == 0 {
                    return Ok(());
                }
                // SAFETY: a live range of the card.
                let code = unsafe { (runtime.hipMemset)(at as *mut c_void, 0, bytes) };
                check(self.context.card, "hipMemset", code)
            }
        }
    }

    fn copy(&self, to: *mut c_void, from: *const c_void, bytes: usize, way: Way) -> Done {
        if bytes == 0 {
            return Ok(());
        }
        let runtime = card::bind(self.context.card)?;
        // SAFETY: live ranges of at least `bytes` on both sides (the callers).
        // A copy on the card may return early; what follows it waits.
        let code = unsafe { (runtime.hipMemcpy)(to, from, bytes, way as c_int) };
        check(
            self.context.card,
            &format!("hipMemcpy of {bytes} bytes"),
            code,
        )?;
        if matches!(way, Way::ToHost) {
            still_works(self.context.card)?;
            piece().done();
        }
        Ok(())
    }

    fn not_recording(&self, what: &str) -> Done {
        match self.recorded().is_some() {
            true => Err(format!("{what} while a graph is recorded").into()),
            false => Ok(()),
        }
    }

    /// Memory with whatever is in it.
    ///
    /// # Safety
    /// Written before it is read.
    pub unsafe fn alloc<T: DeviceRepr>(self: &Arc<Self>, len: usize) -> Done<CudaSlice<T>> {
        card::bind(self.context.card)?;
        let bytes = len * size_of::<T>();
        let block = match bytes {
            0 => None,
            _ => Some(self.block(bytes)?),
        };
        HELD.fetch_add(bytes, Ordering::Relaxed);
        Ok(CudaSlice {
            address: block.as_ref().map_or(0, Block::address),
            len,
            block,
            stream: self.clone(),
            _of: PhantomData,
        })
    }

    fn block(&self, bytes: usize) -> Done<Block> {
        let card = self.context.card;
        let runtime = card::bind(card)?;
        // Windows gives system memory once the card is full, and a solve in there
        // crawls: a full card is an error here.
        let (free, _) = card::memory(card)?;
        let megabytes = |bytes: usize| bytes / 1_000_000;
        if bytes > free {
            still_works(card)?;
            return Err(format!(
                "out of memory: a buffer of {} MB, {} MB free",
                megabytes(bytes),
                megabytes(free)
            )
            .into());
        }
        if let Some(size) = pieces::always() {
            return Ok(Block::Pieces(Pieces::new(card, bytes, size)?));
        }
        let call = format!(
            "hipMalloc of {} MB ({} MB free)",
            megabytes(bytes),
            megabytes(free)
        );
        let astray = pieces::astray(card, bytes);
        let mut pointer = null_mut();
        // SAFETY: the pointer goes to a local of ours.
        let code = unsafe { (runtime.hipMalloc)(&mut pointer, bytes) };
        check(card, &call, code)?;
        if pointer.is_null() {
            still_works(card)?;
            return Err("hipMalloc gave no memory".to_string().into());
        }
        Ok(Block::Whole(pointer).on_the_card(card, bytes, astray))
    }

    /// No memory at all, for a kernel that will not look at it.
    pub fn null<T>(self: &Arc<Self>) -> Done<CudaSlice<T>> {
        Ok(CudaSlice {
            address: 0,
            len: 0,
            block: None,
            stream: self.clone(),
            _of: PhantomData,
        })
    }

    pub fn alloc_zeros<T: DeviceRepr + ValidAsZeroBits>(
        self: &Arc<Self>,
        len: usize,
    ) -> Done<CudaSlice<T>> {
        // SAFETY: zeroed next.
        let mut memory = unsafe { self.alloc(len) }?;
        self.memset_zeros(&mut memory)?;
        Ok(memory)
    }

    pub fn memset_zeros<T: DeviceRepr + ValidAsZeroBits, Dst: DevicePtrMut<T>>(
        self: &Arc<Self>,
        dst: &mut Dst,
    ) -> Done {
        self.submit(Work::Zero {
            at: dst.device_ptr(self).0,
            bytes: dst.count() * size_of::<T>(),
        })
    }

    pub fn clone_htod<T: DeviceRepr, Src: HostSlice<T> + ?Sized>(
        self: &Arc<Self>,
        src: &Src,
    ) -> Done<CudaSlice<T>> {
        // SAFETY: filled next.
        let mut memory = unsafe { self.alloc(src.values().len()) }?;
        self.memcpy_htod(src, &mut memory)?;
        Ok(memory)
    }

    pub fn memcpy_htod<T: DeviceRepr, Src: HostSlice<T> + ?Sized, Dst: DevicePtrMut<T>>(
        self: &Arc<Self>,
        src: &Src,
        dst: &mut Dst,
    ) -> Done {
        let src = src.values();
        assert!(dst.count() >= src.len());
        self.not_recording("a copy from the host")?;
        self.copy(
            dst.device_ptr(self).0 as *mut c_void,
            src.as_ptr() as *const c_void,
            size_of_val(src),
            Way::ToCard,
        )
    }

    pub fn clone_dtoh<T: DeviceRepr, Src: DevicePtr<T>>(
        self: &Arc<Self>,
        src: &Src,
    ) -> Done<Vec<T>> {
        let len = src.count();
        let mut values: Vec<T> = Vec::with_capacity(len);
        self.not_recording("a copy to the host")?;
        self.copy(
            values.as_mut_ptr() as *mut c_void,
            src.device_ptr(self).0 as *const c_void,
            len * size_of::<T>(),
            Way::ToHost,
        )?;
        // SAFETY: just filled; any bits are a value (`DeviceRepr` numbers).
        unsafe { values.set_len(len) };
        Ok(values)
    }

    pub fn memcpy_dtoh<T: DeviceRepr, Src: DevicePtr<T>, Dst: HostSlice<T> + ?Sized>(
        self: &Arc<Self>,
        src: &Src,
        dst: &mut Dst,
    ) -> Done {
        let dst = dst.values_mut();
        assert!(dst.len() >= src.count());
        self.not_recording("a copy to the host")?;
        self.copy(
            dst.as_mut_ptr() as *mut c_void,
            src.device_ptr(self).0 as *const c_void,
            src.count() * size_of::<T>(),
            Way::ToHost,
        )
    }

    pub fn memcpy_dtod<T, Src: DevicePtr<T>, Dst: DevicePtrMut<T>>(
        self: &Arc<Self>,
        src: &Src,
        dst: &mut Dst,
    ) -> Done {
        assert!(dst.count() >= src.count());
        self.submit(Work::Copy {
            to: dst.device_ptr(self).0,
            from: src.device_ptr(self).0,
            bytes: src.count() * size_of::<T>(),
        })
    }

    pub fn begin_capture(&self, _mode: sys::CUstreamCaptureMode) -> Done {
        self.not_recording("a graph")?;
        *self.recorded() = Some(Vec::new());
        Ok(())
    }

    pub fn end_capture(
        self: &Arc<Self>,
        _flags: sys::CUgraphInstantiate_flags,
    ) -> Done<Option<CudaGraph>> {
        Ok(self.recorded().take().map(|work| CudaGraph {
            stream: self.clone(),
            work,
        }))
    }

    pub fn launch_builder<'a>(&'a self, function: &'a CudaFunction) -> LaunchArgs<'a> {
        LaunchArgs {
            stream: self,
            function,
            arguments: Arguments::default(),
        }
    }
}

/// Recorded work. As with CUDA's, the buffers it names must outlive it.
#[derive(Debug)]
pub struct CudaGraph {
    stream: Arc<CudaStream>,
    work: Vec<Work>,
}

impl CudaGraph {
    pub fn launch(&self) -> Done {
        card::bind(self.stream.context.card)?;
        self.work.iter().try_for_each(|work| self.stream.run(work))
    }
}

/// A launch being put together.
#[derive(Debug)]
pub struct LaunchArgs<'a> {
    stream: &'a CudaStream,
    function: &'a CudaFunction,
    arguments: Arguments,
}

/// # Safety
/// The argument is what the kernel expects in its place.
pub unsafe trait PushKernelArg<T> {
    fn arg(&mut self, arg: T) -> &mut Self;
}

unsafe impl<'b, T: DeviceRepr> PushKernelArg<&'b T> for LaunchArgs<'_> {
    fn arg(&mut self, arg: &'b T) -> &mut Self {
        self.arguments.push(arg);
        self
    }
}

macro_rules! device_arguments {
    ($($t:ty),*) => {$(
        unsafe impl<T> PushKernelArg<$t> for LaunchArgs<'_> {
            fn arg(&mut self, arg: $t) -> &mut Self {
                self.arguments.push(&arg.address);
                self
            }
        }
    )*};
}
device_arguments!(
    &CudaSlice<T>,
    &mut CudaSlice<T>,
    &CudaView<'_, T>,
    &mut CudaViewMut<'_, T>
);

impl LaunchArgs<'_> {
    /// # Safety
    /// The arguments fit the kernel, and it stays inside their buffers.
    pub unsafe fn launch(&mut self, config: LaunchConfig) -> Done {
        self.stream.submit(Work::Launch {
            function: self.function.clone(),
            config,
            arguments: std::mem::take(&mut self.arguments),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream() -> Arc<CudaStream> {
        static CARD: std::sync::OnceLock<Card> = std::sync::OnceLock::new();
        Arc::new(CudaStream {
            context: Arc::new(CudaContext {
                card: CARD.get_or_init(Card::default),
            }),
            recorded: Mutex::new(None),
        })
    }

    fn slice(address: u64, len: usize, stream: &Arc<CudaStream>) -> CudaSlice<f32> {
        CudaSlice {
            address,
            len,
            block: None,
            stream: stream.clone(),
            _of: PhantomData,
        }
    }

    #[test]
    fn views_start_where_they_should_past_32_bits() {
        let stream = stream();
        let mut whole = slice(1 << 40, 3 << 30, &stream);
        let from = 2usize << 30;
        let view = whole.slice(from..from + 7);
        assert_eq!((view.address, view.len), ((1 << 40) + (8 << 30), 7));
        assert_eq!(whole.slice(from..).len, 1 << 30);
        assert_eq!(whole.slice_mut(..=3).len, 4);
        assert_eq!(whole.num_bytes(), 12 << 30);
        assert!(std::panic::catch_unwind(|| part::<f32>(4, 2..5)).is_err());
        std::mem::forget(whole);
    }

    #[test]
    fn arguments_keep_their_bits_and_a_graph_keeps_the_order() {
        let stream = stream();
        let function = CudaFunction {
            function: null_mut(),
            name: "k".into(),
            _module: Arc::new(CudaModule {
                module: null_mut(),
                _code: Arc::default(),
            }),
        };
        let mut a = slice(0x1_0000_0000, 8, &stream);
        let b = slice(0x2_0000_0000, 8, &stream);
        let config = LaunchConfig {
            grid_dim: (3, 1, 1),
            block_dim: (128, 1, 1),
            shared_mem_bytes: 64,
        };
        #[repr(C)]
        struct Three([u32; 3]);
        // SAFETY: plain numbers.
        unsafe impl DeviceRepr for Three {}
        let flags = (
            sys::CUstreamCaptureMode::CU_STREAM_CAPTURE_MODE_THREAD_LOCAL,
            sys::CUgraphInstantiate_flags::CUDA_GRAPH_INSTANTIATE_FLAG_AUTO_FREE_ON_LAUNCH,
        );
        stream.begin_capture(flags.0).unwrap();
        unsafe {
            stream
                .launch_builder(&function)
                .arg(&a)
                .arg(&-1i32)
                .arg(&1.5f32)
                .arg(&Three([5, 6, 9]))
                .arg(&u64::MAX)
                .arg(&b.slice(2..))
                .arg(&7u8)
                .launch(config)
                .unwrap();
        }
        stream.memcpy_dtod(&b.slice(1..3), &mut a).unwrap();
        stream.memset_zeros(&mut a.slice_mut(4..)).unwrap();
        // what a graph cannot repeat is refused, not done at once
        assert!(stream.clone_dtoh(&b).is_err());
        assert!(stream.memcpy_htod(&[1f32], &mut a).is_err());
        let graph = stream.end_capture(flags.1).unwrap().unwrap();
        assert!(stream.recorded().is_none());
        let [Work::Launch {
            config, arguments, ..
        }, Work::Copy { to, from, bytes }, Work::Zero { at, bytes: zeroed }] = &graph.work[..]
        else {
            panic!("{:?}", graph.work);
        };
        assert_eq!((config.grid_dim.0, config.shared_mem_bytes), (3, 64));
        assert_eq!(
            arguments.cells,
            [
                0x1_0000_0000,
                0xffff_ffff,
                1.5f32.to_bits() as u64,
                0x6_0000_0005,
                9,
                u64::MAX,
                0x2_0000_0008,
                7
            ]
        );
        assert_eq!(arguments.at, [0, 1, 2, 3, 5, 6, 7]);
        assert_eq!((*to, *from, *bytes), (0x1_0000_0000, 0x2_0000_0004, 8));
        assert_eq!((*at, *zeroed), (0x1_0000_0010, 16));
        std::mem::forget((a, b, function, graph));
    }

    #[test]
    fn a_piece_ends_after_so_many_blocks_and_the_next_starts_empty() {
        let launch = |blocks| LaunchConfig {
            grid_dim: (blocks, 8, 1),
            block_dim: (128, 1, 1),
            shared_mem_bytes: 0,
        };
        let mut piece = Piece::NONE;
        let sent = (1..).find(|_| piece.add(&launch(5_000))).unwrap();
        assert_eq!(sent, 7);
        // (all of this can fit between two ticks of the clock)
        std::thread::sleep(Duration::from_millis(2));
        piece.done();
        let longest = piece.longest;
        assert!(piece.since.is_none() && longest > Duration::ZERO);
        assert!(!piece.add(&launch(5_000)));
        // one launch can be more than a piece should be
        assert!(piece.add(&launch(400_000_000)));
        // a wait with nothing before it is none
        piece.done();
        let longest = piece.longest;
        std::thread::sleep(Duration::from_millis(2));
        piece.done();
        assert_eq!(piece.longest, longest);
    }

    #[test]
    fn pieces_grow_on_a_fast_card_and_shrink_on_a_slow_one() {
        let ms = Duration::from_millis;
        let mut piece = Piece::NONE;
        assert_eq!(piece.most, 250_000);
        // `each` milliseconds for a million blocks
        let mut work = |each: u64| {
            for _ in 0..12 {
                piece.blocks = piece.most;
                piece.took(ms(each * piece.most / 1_000_000));
            }
            let end = piece.most;
            piece.blocks = 10;
            piece.took(ms(1)); // a short one that somebody waited for says nothing
            assert_eq!(piece.most, end);
            end
        };
        assert_eq!(work(40), 2_000_000);
        assert_eq!(work(150), 1_000_000);
        assert_eq!(work(800), 250_000);
        assert_eq!(work(100_000), 31_250);
        assert_eq!(work(20), 2_000_000);
    }

    /// `len` numbers in pieces of `size` bytes.
    fn in_pieces(stream: &Arc<CudaStream>, len: usize, size: usize) -> CudaSlice<u32> {
        let bytes = len * size_of::<u32>();
        let pieces = Pieces::new(stream.context.card, bytes, size).unwrap();
        HELD.fetch_add(bytes, Ordering::Relaxed);
        let block = Block::Pieces(pieces);
        CudaSlice {
            address: block.address(),
            len,
            block: Some(block),
            stream: stream.clone(),
            _of: PhantomData,
        }
    }

    const MB: usize = 1 << 20;

    /// What crosses from one piece into the next is where it should be, whoever
    /// wrote it, and the memory is there again afterwards.
    #[test]
    #[ignore = "needs an AMD card"]
    fn a_buffer_in_pieces_holds_what_is_put_into_it() {
        let stream = CudaContext::new(0).unwrap().new_stream().unwrap();
        let free = || stream.context.mem_get_info().unwrap().0;
        let before = free();
        for (len, size) in [(5 * MB / 4 + 3, MB), (300 * MB / 4, 64 * MB), (9, 2 * MB)] {
            let mut buffer = in_pieces(&stream, len, size);
            let mine: Vec<u32> = (0..len as u32)
                .map(|i| i.wrapping_mul(77_777_777))
                .collect();
            stream.memcpy_htod(&mine, &mut buffer).unwrap();
            assert!(stream.clone_dtoh(&buffer).unwrap() == mine);
            let from = len / 3;
            stream
                .memset_zeros(&mut buffer.slice_mut(from..2 * from))
                .unwrap();
            let mut copy = in_pieces(&stream, len, size);
            stream.memcpy_dtod(&buffer, &mut copy).unwrap();
            let mut should = mine;
            should[from..2 * from].fill(0);
            assert!(stream.clone_dtoh(&copy).unwrap() == should);
            assert!(stream.clone_dtoh(&copy.slice(from - 1..)).unwrap() == should[from - 1..]);
        }
        stream.synchronize().unwrap();
        assert!(free() + 100 * MB > before, "{} of {before} free", free());
    }

    /// A kernel starts when the one before it is done, also where the first
    /// wrote into another piece than the one the second is given.
    #[test]
    #[ignore = "needs an AMD card"]
    fn a_kernel_waits_for_what_the_last_one_wrote_into_a_later_piece() {
        const KERNELS: &str = r#"
            extern "C" __global__ void slow_fill(
                unsigned int* to, unsigned long long skip, int n, unsigned int value, int rounds)
            {
                int i = blockIdx.x * blockDim.x + threadIdx.x;
                unsigned int v = value;
                for (int r = 0; r < rounds; r++) v = v * 1664525u + (unsigned int)i;
                if (i < n) to[skip + i] = v;
            }
            extern "C" __global__ void take(const unsigned int* from, unsigned int* to, int n)
            {
                int i = blockIdx.x * blockDim.x + threadIdx.x;
                if (i < n) to[i] = from[i];
            }"#;
        let program =
            super::super::nvrtc::compile_ptx_with_opts(KERNELS, Default::default()).unwrap();
        let context = CudaContext::new(0).unwrap();
        let module = context.load_module(program).unwrap();
        let [fill, take] = ["slow_fill", "take"].map(|name| module.load_function(name).unwrap());
        let stream = context.new_stream().unwrap();
        let (n, rounds) = (1i32 << 14, 20_000i32);
        let config = || LaunchConfig {
            grid_dim: (n as u32 / 256, 1, 1),
            block_dim: (256, 1, 1),
            shared_mem_bytes: 0,
        };
        let mut buffer = in_pieces(&stream, 16 * MB / 4, 2 * MB);
        let mut out = stream.alloc_zeros::<u32>(n as usize).unwrap();
        for turn in 0..40u32 {
            let skip = (1 + turn as usize % 7) * 2 * MB / 4 + 100;
            // SAFETY: the kernels' own arguments, inside the buffers.
            unsafe {
                stream
                    .launch_builder(&fill)
                    .arg(&mut buffer)
                    .arg(&(skip as u64))
                    .arg(&n)
                    .arg(&turn)
                    .arg(&rounds)
                    .launch(config())
                    .unwrap();
                stream
                    .launch_builder(&take)
                    .arg(&buffer.slice(skip..))
                    .arg(&mut out)
                    .arg(&n)
                    .launch(config())
                    .unwrap();
            }
            let came = stream.clone_dtoh(&out).unwrap();
            for i in [0, 1, 255, 256, n as u32 - 1] {
                let should =
                    (0..rounds).fold(turn, |v, _| v.wrapping_mul(1_664_525).wrapping_add(i));
                assert_eq!(came[i as usize], should, "turn {turn}, number {i}");
            }
        }
    }

    #[test]
    fn a_failed_call_reads_as_words() {
        let error = DriverError("hipMalloc failed".into());
        assert_eq!(format!("{error:?}"), "AMD card: hipMalloc failed");
    }
}
