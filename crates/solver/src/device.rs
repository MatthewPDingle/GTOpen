//! The graphics card as the engines see it: the part of cudarc they use,
//! whatever make the card is.
//!
//! - Feature `gpu` alone: cudarc itself, re-exported. The engines are compiled
//!   against the very types they always were.
//! - Feature `rocm` alone: the same names on AMD's HIP runtime (`hip/`).
//! - Both: one program for either card. Every name holds one of the two, and
//!   the card that is there decides once (an NVIDIA card first).
//!
//! An engine moves onto this by writing `crate::device::` for `cudarc::`.

#[cfg(all(feature = "gpu", feature = "rocm"))]
#[path = "device_either.rs"]
mod either;

#[cfg(all(feature = "rocm", not(feature = "gpu")))]
pub use crate::hip::{driver, nvrtc};
#[cfg(all(feature = "gpu", not(feature = "rocm")))]
pub use cudarc::driver;
#[cfg(all(feature = "gpu", not(feature = "rocm")))]
pub mod nvrtc {
    pub(crate) use crate::gpu::programs::compile_ptx_with_opts;
    pub use cudarc::nvrtc::{CompileOptions, Ptx};
}
#[cfg(all(feature = "gpu", feature = "rocm"))]
pub use either::{driver, nvrtc};

/// Whether the solves of this program run on an AMD card (or would, if there
/// were one).
pub fn is_amd() -> bool {
    #[cfg(all(feature = "gpu", feature = "rocm"))]
    return !either::nvidia();
    #[cfg(not(all(feature = "gpu", feature = "rocm")))]
    return cfg!(feature = "rocm");
}

/// Free and total bytes of the card. On Windows NVIDIA's driver calls free what
/// other programs hold too, and `gpu/wddm.rs` takes that off; for AMD's see
/// `left_now`.
pub(crate) fn memory(ctx: &driver::CudaContext) -> Option<(u64, u64)> {
    #[cfg(all(feature = "gpu", not(feature = "rocm")))]
    return crate::gpu::wddm::vram_info_bytes_for(ctx);
    #[cfg(feature = "rocm")]
    {
        #[cfg(feature = "gpu")]
        if let driver::CudaContext::Nvidia(ctx) = ctx {
            return crate::gpu::wddm::vram_info_bytes_for(ctx);
        }
        let (free, total) = ctx.mem_get_info().ok()?;
        Some((free as u64, total as u64))
    }
}

/// Bytes of the card that no program uses now, where `memory` says something
/// else: on Windows AMD's driver counts everybody else's share as free. In tests
/// `SOLVER_GPU_LEFT_GB` says it.
pub(crate) fn left_now() -> Option<u64> {
    let told = left_as_told();
    #[cfg(feature = "rocm")]
    if is_amd() {
        return told.or_else(crate::hip::left_now);
    }
    told
}

/// Bytes of the card that other programs use now, in the same places.
pub(crate) fn others_now() -> Option<u64> {
    if let Some(left) = left_as_told() {
        let (_, total) = crate::gpu::vram_info_mb()?;
        return Some((total * 1_000_000).saturating_sub(left));
    }
    #[cfg(feature = "rocm")]
    if is_amd() {
        return crate::hip::others_now();
    }
    None
}

fn left_as_told() -> Option<u64> {
    let gb = std::env::var("SOLVER_GPU_LEFT_GB").ok()?;
    Some((gb.parse::<f64>().ok()? * 1e9) as u64)
}

/// The AMD card solves run on, by name; `None` without one.
pub fn amd_card() -> Option<&'static str> {
    #[cfg(feature = "rocm")]
    if is_amd() {
        return crate::hip::card_name();
    }
    None
}

/// Why the AMD card of this computer may not be used, found out if it has to be:
/// one that computes something else than the CPU, for example. `None` on an
/// NVIDIA card, where a solve says itself what is wrong.
pub fn refused() -> Option<String> {
    #[cfg(feature = "rocm")]
    return crate::hip::check::passed(crate::hip::check::Kernels::Normal).err();
    #[cfg(not(feature = "rocm"))]
    None
}

/// The same for solves of three players.
pub fn refused_three() -> Option<String> {
    #[cfg(feature = "rocm")]
    return crate::hip::check::passed(crate::hip::check::Kernels::Three).err();
    #[cfg(not(feature = "rocm"))]
    None
}

/// Why the AMD card that is there is not used, as far as that is known without
/// trying it: for what the page says before a solve.
pub fn trouble() -> Option<String> {
    #[cfg(feature = "rocm")]
    if card_or_crash() {
        return crate::hip::check::trouble();
    }
    None
}

/// The same for the Preflop Lab.
pub fn lab_refused() -> Option<String> {
    #[cfg(feature = "rocm")]
    if card_or_crash() {
        return crate::hip::check::lab_refused();
    }
    None
}

/// The same for three players in small numbers.
pub fn small_three_refused() -> Option<String> {
    #[cfg(feature = "rocm")]
    if card_or_crash() {
        return crate::hip::check::small_three_refused();
    }
    None
}

/// The same for four players.
pub fn four_refused() -> Option<String> {
    #[cfg(feature = "rocm")]
    if card_or_crash() {
        return crate::hip::check::four_refused();
    }
    None
}

/// Whether nothing is left to find out before four players solve on the card: an
/// AMD card has shown that it computes what the CPU does.
pub(crate) fn four_checked() -> bool {
    #[cfg(feature = "rocm")]
    return !is_amd() || crate::hip::check::has_passed(crate::hip::check::Kernels::Four);
    #[cfg(not(feature = "rocm"))]
    true
}

/// Whether there is an AMD card, or a driver for one that crashed before it
/// showed any.
#[cfg(feature = "rocm")]
fn card_or_crash() -> bool {
    amd_card().is_some() || is_amd() && crate::hip::crashed().is_some()
}
