//! Which AMD card there is, what it says about itself, and its memory.

use std::{
    ffi::{c_char, c_int, c_void},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        OnceLock,
    },
};

use super::library::{libraries, Compiler, Runtime};

/// Numbers of `hipDeviceAttribute_t` (hip_runtime_api.h, the same in 7.2 and
/// 7.19). Asked for one by one: the struct that holds all of them changed its
/// layout between versions.
mod attribute {
    pub const INTEGRATED: i32 = 16;
    pub const MAX_THREADS_PER_BLOCK: i32 = 56;
    pub const MAX_SHARED_MEMORY_PER_BLOCK: i32 = 74;
    pub const WARP_SIZE: i32 = 87;
    pub const COMPUTE_UNITS: i32 = 10015;
}

/// An integrated graphics unit smaller than this is slower than the
/// processor beside it, so it is left alone.
const LEAST_INTEGRATED_UNITS: i32 = 32;

#[derive(Clone, Debug, Default)]
pub struct Card {
    pub ordinal: i32,
    pub name: String,
    /// `gfx1201` and the like: what the kernels are compiled for.
    pub arch: String,
    pub memory: u64,
    pub integrated: bool,
    pub units: i32,
    /// Threads the driver says run together. The kernels need 32, which
    /// check.rs asks the compiled code itself about.
    pub wave: i32,
    pub shared_memory: i32,
    pub threads_per_block: i32,
    /// What Windows calls it, the high half and the low. None on Linux.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub luid: Option<(i32, u32)>,
}

/// Bytes in all the buffers there are now. (HIP's own count goes on with what
/// it keeps of freed ones for the next.)
pub static HELD: AtomicUsize = AtomicUsize::new(0);

/// The card does nothing any more (`Pulse` in driver.rs). That lasts until the
/// program ends, whatever HIP says to what it is asked.
pub static LOST: AtomicBool = AtomicBool::new(false);

/// Shown to players, after "AMD card: ".
const NO_ANSWER: &str = "it no longer answers. Windows may have restarted its driver: stop GTOpen \
    and start it again to use the card";

/// The HIP runtime, set up. A failure is kept: a computer does not gain a
/// card while the program runs.
pub fn runtime() -> Result<&'static Runtime, String> {
    static READY: OnceLock<Result<(), String>> = OnceLock::new();
    let runtime = libraries().runtime.as_ref().map_err(Clone::clone)?;
    READY
        // SAFETY: plain call.
        .get_or_init(|| runtime.check("hipInit", unsafe { (runtime.hipInit)(0) }))
        .clone()?;
    Ok(runtime)
}

pub fn compiler() -> Result<&'static Compiler, String> {
    libraries().compiler.as_ref().map_err(Clone::clone)
}

/// What only `hipDeviceProp_tR0600` says: the architecture, empty when that does
/// not read like one, and [`Card::luid`].
fn properties(runtime: &Runtime, ordinal: i32) -> (String, Option<(i32, u32)>) {
    // where they begin in its 1472 bytes (hip_runtime_api.h of 6.0 to 7.2; a
    // layout named R0600 keeps them)
    const LUID: usize = 272;
    const ARCH: usize = 1160;
    // room to spare, and aligned for the struct's 64-bit numbers
    let mut properties = [0u64; 1024];
    // SAFETY: the buffer is larger than the struct.
    let code = unsafe {
        (runtime.hipGetDevicePropertiesR0600)(properties.as_mut_ptr() as *mut c_void, ordinal)
    };
    if code != 0 {
        return (String::new(), None);
    }
    let bytes: Vec<u8> = properties.iter().flat_map(|w| w.to_ne_bytes()).collect();
    let half = |at: usize| u32::from_ne_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
    let luid = (half(LUID + 4) as i32, half(LUID));
    (
        arch_name(&bytes[ARCH..ARCH + 256]),
        Some(luid).filter(|&luid| luid != (0, 0)),
    )
}

/// The architecture in a `gcnArchName` field: `gfx90a:sramecc+:xnack-` is
/// `gfx90a`.
fn arch_name(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0 || b == b':');
    let name = String::from_utf8_lossy(&field[..end.unwrap_or(field.len())]).into_owned();
    let good = name
        .strip_prefix("gfx")
        .is_some_and(|n| (3..=5).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_hexdigit()));
    if good {
        name
    } else {
        String::new()
    }
}

/// Every AMD card HIP shows.
pub fn cards() -> Result<Vec<Card>, String> {
    let runtime = runtime()?;
    let mut count: c_int = 0;
    // SAFETY: out-pointers to locals throughout.
    runtime.check("hipGetDeviceCount", unsafe {
        (runtime.hipGetDeviceCount)(&mut count)
    })?;
    Ok((0..count)
        .map(|ordinal| {
            let of = |which: i32| {
                let mut value: c_int = 0;
                let code = unsafe { (runtime.hipDeviceGetAttribute)(&mut value, which, ordinal) };
                if code == 0 {
                    value
                } else {
                    0
                }
            };
            let mut name = [0 as c_char; 256];
            let mut memory = 0usize;
            let named = unsafe { (runtime.hipDeviceGetName)(name.as_mut_ptr(), 255, ordinal) };
            unsafe { (runtime.hipDeviceTotalMem)(&mut memory, ordinal) };
            let (arch, luid) = properties(runtime, ordinal);
            Card {
                ordinal,
                name: if named == 0 {
                    super::library::text(name.as_ptr())
                } else {
                    "AMD card".into()
                },
                arch,
                memory: memory as u64,
                integrated: of(attribute::INTEGRATED) != 0,
                units: of(attribute::COMPUTE_UNITS),
                wave: of(attribute::WARP_SIZE),
                shared_memory: of(attribute::MAX_SHARED_MEMORY_PER_BLOCK),
                threads_per_block: of(attribute::MAX_THREADS_PER_BLOCK),
                luid,
            }
        })
        .collect())
}

impl Card {
    /// Whether a solve is faster on it than on the processor.
    fn worth_it(&self) -> bool {
        !self.integrated || self.units >= LEAST_INTEGRATED_UNITS
    }
}

/// Whether all there is are small units like that. To a player such a computer
/// has no graphics card, although AMD's driver is there.
pub fn only_small() -> bool {
    cards().is_ok_and(|cards| !cards.is_empty() && !cards.iter().any(Card::worth_it))
}

/// The card to solve on: a real graphics card before an integrated one, then
/// the one with the most memory. A desktop Ryzen has a small unit of its own,
/// which HIP may list first.
fn best(cards: Vec<Card>) -> Result<Card, String> {
    let shown: Vec<String> = cards.iter().map(|c| c.name.clone()).collect();
    cards
        .into_iter()
        .filter(Card::worth_it)
        .max_by_key(|c| (!c.integrated, c.memory, std::cmp::Reverse(c.ordinal)))
        .ok_or_else(|| match shown.is_empty() {
            true => "HIP shows no AMD card".into(),
            false => format!(
                "only a small integrated AMD unit was found ({}), which is slower than the processor",
                shown.join(", ")
            ),
        })
}

/// [`best`] of this computer, found once.
pub fn card() -> Result<&'static Card, String> {
    static CARD: OnceLock<Result<Card, String>> = OnceLock::new();
    CARD.get_or_init(|| best(cards()?))
        .as_ref()
        .map_err(Clone::clone)
}

/// Make `card` the one this thread talks to: HIP keeps that per thread. An
/// error for one that was lost.
pub fn bind(card: &Card) -> Result<&'static Runtime, String> {
    if LOST.load(Ordering::Relaxed) {
        return Err(NO_ANSWER.into());
    }
    let runtime = runtime()?;
    // SAFETY: plain call.
    runtime.check("hipSetDevice", unsafe {
        (runtime.hipSetDevice)(card.ordinal)
    })?;
    Ok(runtime)
}

/// Free and total memory in bytes. On Windows all that this program has not
/// taken counts as free (see windows.rs).
pub fn memory(card: &Card) -> Result<(usize, usize), String> {
    let runtime = bind(card)?;
    let (mut free, mut total) = (0usize, 0usize);
    // SAFETY: out-pointers to locals.
    runtime.check("hipMemGetInfo", unsafe {
        (runtime.hipMemGetInfo)(&mut free, &mut total)
    })?;
    if cfg!(windows) && card.integrated {
        // There a buffer counts twice once it lies in the memory the unit shares
        // with the computer (`Device::globalFreeMemory` of HIP's PAL side).
        free = total.saturating_sub(HELD.load(Ordering::Relaxed));
    }
    Ok((free, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(name: &str, integrated: bool, units: i32, memory: u64) -> Card {
        Card {
            name: name.into(),
            integrated,
            units,
            memory,
            ..Default::default()
        }
    }

    #[test]
    fn the_graphics_card_is_taken_not_the_processors_small_unit() {
        // the small unit may show half the system's memory as its own
        let small = card("AMD Radeon(TM) Graphics", true, 2, 32 << 30);
        let real = card("AMD Radeon RX 9070 XT", false, 64, 16 << 30);
        for order in [
            vec![small.clone(), real.clone()],
            vec![real.clone(), small.clone()],
        ] {
            assert_eq!(best(order).unwrap().name, real.name);
        }
        let said = best(vec![small]).unwrap_err();
        assert!(said.contains("integrated") && said.contains("Graphics"));
        assert!(best(Vec::new()).unwrap_err().contains("no AMD card"));
        let large = card("Radeon 8060S", true, 40, 96 << 30);
        assert!(best(vec![large]).is_ok());
    }

    #[test]
    fn an_architecture_is_read_only_when_it_looks_like_one() {
        let field = |text: &str| {
            let mut bytes = [0u8; 256];
            bytes[..text.len()].copy_from_slice(text.as_bytes());
            arch_name(&bytes)
        };
        assert_eq!(field("gfx1201"), "gfx1201");
        assert_eq!(field("gfx90a:sramecc+:xnack-"), "gfx90a");
        for other in ["", "RX 9070", "gfx", "gfx12 01", "gfx--march"] {
            assert_eq!(field(other), "", "{other}");
        }
        assert_eq!(arch_name(&[b'g'; 256]), "");
    }
}
