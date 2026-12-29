//! The little of Metal the solver needs: shared buffers, kernels compiled from
//! source when the program runs, and compute encoders.

use std::{ffi::c_void, ptr::NonNull};

use objc2::{
    rc::{autoreleasepool, Retained},
    runtime::ProtocolObject,
    Message,
};
use objc2_foundation::NSString;
use objc2_metal::{
    MTLBarrierScope, MTLBuffer, MTLCommandBuffer, MTLCommandBufferStatus, MTLCommandEncoder,
    MTLCommandQueue, MTLCompileOptions, MTLComputeCommandEncoder, MTLComputePipelineState,
    MTLCreateSystemDefaultDevice, MTLDevice, MTLDispatchType, MTLGPUFamily, MTLLanguageVersion,
    MTLLibrary, MTLResource, MTLResourceOptions, MTLResourceUsage, MTLSize,
};

const SOURCE: &str = include_str!("kernels.metal");

pub(super) struct Device {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    library: Retained<ProtocolObject<dyn MTLLibrary>>,
}

pub(super) struct Kernel {
    state: Retained<ProtocolObject<dyn MTLComputePipelineState>>,
    group: usize,
}

/// A buffer both the CPU and the GPU see.
pub(super) struct Buf {
    raw: Retained<ProtocolObject<dyn MTLBuffer>>,
    bytes: usize,
}

// SAFETY: a buffer's address and contents may be used from any thread; what is
// read or written there is up to the callers of `slice` and `part`.
unsafe impl Sync for Buf {}

impl Buf {
    pub fn address(&self) -> u64 {
        self.raw.gpuAddress()
    }

    /// # Safety
    /// No kernel that writes the buffer may be queued.
    pub unsafe fn slice<T>(&self) -> &[T] {
        std::slice::from_raw_parts(
            self.raw.contents().as_ptr() as *const T,
            self.bytes / size_of::<T>(),
        )
    }

    /// # Safety
    /// No kernel that uses the buffer may be queued, and nobody else may hold
    /// the same part.
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn part<T>(&self, off: usize, len: usize) -> &mut [T] {
        assert!((off + len) * size_of::<T>() <= self.bytes);
        std::slice::from_raw_parts_mut((self.raw.contents().as_ptr() as *mut T).add(off), len)
    }
}

impl Device {
    /// This Mac's GPU, with the kernels compiled. Apple silicon only: the
    /// kernels use GPU addresses in a plain struct (Metal 3) and shared memory.
    pub fn open() -> Result<Device, String> {
        autoreleasepool(|_| {
            let device = MTLCreateSystemDefaultDevice().ok_or("no Metal device")?;
            if !device.hasUnifiedMemory()
                || !device.supportsFamily(MTLGPUFamily::Apple7)
                || !device.supportsFamily(MTLGPUFamily::Metal3)
            {
                return Err("the Metal solver needs an Apple silicon GPU and macOS 13".into());
            }
            let options = MTLCompileOptions::new();
            // what macOS 13 understands: anything newer fails here, on every Mac
            options.setLanguageVersion(MTLLanguageVersion::Version3_0);
            // No reordering of sums: it costs nothing here, and hands that
            // break even come out as exact ties more often, as on the CPU.
            #[allow(deprecated)] // its successor needs macOS 15
            options.setFastMathEnabled(false);
            let library = device
                .newLibraryWithSource_options_error(&NSString::from_str(SOURCE), Some(&options))
                .map_err(|e| format!("Metal compile: {}", e.localizedDescription()))?;
            let queue = device.newCommandQueue().ok_or("no Metal command queue")?;
            Ok(Device {
                device,
                queue,
                library,
            })
        })
    }

    /// Memory macOS recommends the GPU to use at most, in bytes.
    pub fn working_set(&self) -> u64 {
        self.device.recommendedMaxWorkingSetSize()
    }

    /// `group` threads at most, a multiple of the pipeline's simdgroup.
    pub fn kernel(&self, name: &str, group: usize) -> Result<Kernel, String> {
        let f = self
            .library
            .newFunctionWithName(&NSString::from_str(name))
            .ok_or_else(|| format!("Metal kernel {name} is missing"))?;
        let state = self
            .device
            .newComputePipelineStateWithFunction_error(&f)
            .map_err(|e| format!("Metal kernel {name}: {}", e.localizedDescription()))?;
        let lanes = state.threadExecutionWidth();
        let group = group.min(state.maxTotalThreadsPerThreadgroup()) / lanes * lanes;
        if group == 0 {
            return Err(format!("Metal kernel {name}: no usable threadgroup size"));
        }
        Ok(Kernel { state, group })
    }

    /// A buffer of `len` zeros (never empty: a table may have no entries).
    pub fn zeroed<T>(&self, len: usize) -> Result<Buf, String> {
        let bytes = len.max(1) * size_of::<T>();
        if bytes > self.device.maxBufferLength() {
            return Err(format!(
                "{} MB is more than one Metal buffer holds",
                bytes / 1_000_000
            ));
        }
        let raw = self
            .device
            .newBufferWithLength_options(bytes, MTLResourceOptions::StorageModeShared)
            .ok_or_else(|| format!("no room for a Metal buffer of {} MB", bytes / 1_000_000))?;
        // SAFETY: the buffer is new and `bytes` long.
        unsafe { std::ptr::write_bytes(raw.contents().as_ptr() as *mut u8, 0, bytes) };
        Ok(Buf { raw, bytes })
    }

    pub fn upload<T: Copy>(&self, data: &[T]) -> Result<Buf, String> {
        let buf = self.zeroed::<T>(data.len())?;
        // SAFETY: the buffer is new.
        unsafe { buf.part::<T>(0, data.len()) }.copy_from_slice(data);
        Ok(buf)
    }

    /// A command buffer with one encoder whose dispatches may overlap;
    /// `Encoder::barrier` separates those that must not. The buffers are
    /// tracked, so command buffers run in the order they are committed.
    pub fn encoder<T>(
        &self,
        tables: &T,
        fixed: &[&Buf],
        written: &[&Buf],
    ) -> Result<Encoder, String> {
        autoreleasepool(|_| {
            let commands = self
                .queue
                .commandBuffer()
                .ok_or("no Metal command buffer")?;
            let enc = commands
                .computeCommandEncoderWithDispatchType(MTLDispatchType::Concurrent)
                .ok_or("no Metal encoder")?;
            for (list, usage) in [
                (fixed, MTLResourceUsage::Read),
                (written, MTLResourceUsage::Read | MTLResourceUsage::Write),
            ] {
                let mut raw: Vec<NonNull<ProtocolObject<dyn MTLResource>>> = list
                    .iter()
                    .map(|b| {
                        let r: &ProtocolObject<dyn MTLResource> = ProtocolObject::from_ref(&*b.raw);
                        NonNull::from(r)
                    })
                    .collect();
                // SAFETY: `raw` holds `len` live resources.
                unsafe {
                    enc.useResources_count_usage(
                        NonNull::new(raw.as_mut_ptr()).unwrap(),
                        raw.len(),
                        usage,
                    )
                };
            }
            // SAFETY: Metal copies the bytes (under 4 KB) at once.
            unsafe { enc.setBytes_length_atIndex(NonNull::from(tables).cast(), size_of::<T>(), 0) };
            Ok(Encoder { commands, enc })
        })
    }
}

/// Memory other programs do not need right now, in bytes: free pages, and
/// those macOS gives up without writing to disk.
#[allow(deprecated)] // the libc crate points to `mach2` for two calls
pub(super) fn available_memory() -> Option<u64> {
    // SAFETY: plain counters are written into `stats`, `count` words at most.
    unsafe {
        let mut stats: libc::vm_statistics64 = std::mem::zeroed();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        let got = libc::host_statistics64(
            libc::mach_host_self(),
            libc::HOST_VM_INFO64,
            (&raw mut stats).cast(),
            &mut count,
        );
        let page = libc::sysconf(libc::_SC_PAGESIZE);
        let pages =
            stats.free_count as u64 + stats.inactive_count as u64 + stats.purgeable_count as u64;
        (got == libc::KERN_SUCCESS && page > 0).then(|| pages * page as u64)
    }
}

/// Bytes of `data` that macOS does not count as used, by whole pages: nobody
/// has read or written them since they were asked for, or they were squeezed.
pub(crate) fn untouched_bytes<T>(data: &[T]) -> u64 {
    let (from, len) = (data.as_ptr() as usize, size_of_val(data));
    // SAFETY: only asks for a number.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let Ok(page @ 1..) = usize::try_from(page) else {
        return len as u64;
    };
    let (first, last) = (from.div_ceil(page), (from + len) / page);
    let mut there = vec![0; last.saturating_sub(first)];
    if there.is_empty() {
        return 0;
    }
    let (at, bytes) = ((first * page) as *const c_void, there.len() * page);
    // SAFETY: only looks at whole pages of `data`, and writes one entry for each.
    if unsafe { libc::mincore(at, bytes, there.as_mut_ptr()) } != 0 {
        return len as u64;
    }
    let there = there
        .iter()
        .filter(|&&p| i32::from(p) & libc::MINCORE_INCORE != 0);
    (bytes - there.count() * page) as u64
}

pub(super) struct Encoder {
    commands: Retained<ProtocolObject<dyn MTLCommandBuffer>>,
    enc: Retained<ProtocolObject<dyn MTLComputeCommandEncoder>>,
}

impl Encoder {
    /// `count` threadgroups of `kernel`, with `shared` bytes of threadgroup
    /// memory by index.
    pub fn dispatch<A>(&mut self, kernel: &Kernel, args: &A, count: usize, shared: &[usize]) {
        self.enc.setComputePipelineState(&kernel.state);
        // SAFETY: Metal copies the bytes at once.
        unsafe {
            let bytes: NonNull<c_void> = NonNull::from(args).cast();
            self.enc.setBytes_length_atIndex(bytes, size_of::<A>(), 1);
        }
        for (i, len) in shared.iter().enumerate() {
            // SAFETY: a length in multiples of 16 bytes, as Metal asks.
            unsafe {
                self.enc
                    .setThreadgroupMemoryLength_atIndex(len.next_multiple_of(16).max(16), i)
            };
        }
        let size = |width| MTLSize {
            width,
            height: 1,
            depth: 1,
        };
        self.enc
            .dispatchThreadgroups_threadsPerThreadgroup(size(count), size(kernel.group));
    }

    pub fn barrier(&mut self) {
        self.enc.memoryBarrierWithScope(MTLBarrierScope::Buffers);
    }

    pub fn commit(self) -> Pending {
        self.enc.endEncoding();
        self.commands.commit();
        Pending(self.commands.retain())
    }
}

pub(super) struct Pending(Retained<ProtocolObject<dyn MTLCommandBuffer>>);

impl Pending {
    pub fn wait(self) -> Result<(), String> {
        self.0.waitUntilCompleted();
        if self.0.status() == MTLCommandBufferStatus::Error {
            let why = self.0.error().map(|e| e.localizedDescription().to_string());
            return Err(format!("Metal: {}", why.unwrap_or_default()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    /// New memory, then some of it read, then all of it written.
    #[test]
    fn memory_nobody_has_used_is_told_from_the_rest() {
        const MB: usize = 1 << 20;
        // SAFETY: pages of this test's own, given back at its end.
        let all = unsafe {
            let (open, own) = (
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
            );
            let at = libc::mmap(std::ptr::null_mut(), 64 * MB, open, own, -1, 0);
            assert_ne!(at, libc::MAP_FAILED);
            std::slice::from_raw_parts_mut(at.cast::<u8>(), 64 * MB)
        };
        let left = |all: &[u8]| super::untouched_bytes(all) as usize / MB;
        assert_eq!(left(all), 64);
        // (parts of a page at either end count for nothing)
        assert_eq!(super::untouched_bytes(&all[1..100]), 0);
        // macOS hands out a page for a look at it too
        assert!(all[..16 * MB].iter().all(|&b| b == 0));
        assert_eq!(left(all), 48);
        all.fill(1);
        assert_eq!(left(all), 0);
        // SAFETY: nothing points there any more.
        unsafe { libc::munmap(all.as_mut_ptr().cast(), all.len()) };
    }
}
