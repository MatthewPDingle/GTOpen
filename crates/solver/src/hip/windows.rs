//! How much of a card's memory other programs use. HIP counts everything as free
//! that this program has not taken itself, a game's and the desktop's share too.
//! Whoever takes more than there is gets the computer's own memory for the rest,
//! without an error, and the card works many times slower there.
//!
//! Two of Windows' performance counters know it (pdh.h): what is in use on the
//! card, which is the number Task Manager shows, and this program's part of it.
//! They go by the card's LUID, which HIP and DXGI know (dxgi.h).

use std::{
    ffi::c_void,
    ptr::{null, null_mut, NonNull},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use libloading::Library;

use super::{card::Card, library};

const AMD: u32 = 0x1002;

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

const FACTORY: Guid = Guid(
    0x770a_ae78,
    0xf26f,
    0x4dba,
    [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
);

/// `DXGI_ADAPTER_DESC1`.
#[repr(C)]
struct Description {
    name: [u16; 128],
    vendor: u32,
    device: u32,
    subsystem: u32,
    revision: u32,
    dedicated: usize,
    system: usize,
    shared: usize,
    luid_low: u32,
    luid_high: i32,
    flags: u32,
}

/// One of Windows' COM objects, let go when dropped.
struct Object(NonNull<c_void>);

impl Object {
    /// Function `n` of its table.
    ///
    /// # Safety
    /// `F` has to be that function's type.
    unsafe fn call<F: Copy>(&self, n: usize) -> F {
        // SAFETY: a COM object begins with a pointer to its table.
        unsafe {
            let table = *(self.0.as_ptr() as *const *const *const c_void);
            std::mem::transmute_copy(&*table.add(n))
        }
    }

    /// What a call that answers with an object gave.
    fn answered(ask: impl FnOnce(*mut *mut c_void) -> i32) -> Option<Object> {
        let mut object = null_mut();
        let code = ask(&mut object);
        NonNull::new(object).filter(|_| code >= 0).map(Object)
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: IUnknown::Release.
        unsafe {
            let release: unsafe extern "system" fn(*mut c_void) -> u32 = self.call(2);
            release(self.0.as_ptr());
        }
    }
}

/// One of Windows' own libraries.
fn system_library(name: &str) -> Option<Library> {
    let path = library::system_folder()?.join(name);
    // SAFETY: nothing of ours runs when it loads.
    unsafe { Library::new(path) }.ok()
}

/// The LUIDs of the AMD cards DXGI knows, each with its own memory in bytes.
fn luids() -> Option<Vec<((i32, u32), u64)>> {
    type Create = unsafe extern "system" fn(*const Guid, *mut *mut c_void) -> i32;
    type Enumerate = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;
    type Describe = unsafe extern "system" fn(*mut c_void, *mut Description) -> i32;
    // SAFETY: the signatures and the places in the tables are those of dxgi.h.
    // The library outlives its objects.
    unsafe {
        let dxgi = system_library("dxgi.dll")?;
        let create: Create = *dxgi.get(b"CreateDXGIFactory1\0").ok()?;
        let factory = Object::answered(|to| create(&FACTORY, to))?;
        let enumerate: Enumerate = factory.call(12);
        let cards = (0..64)
            .map_while(|n| Object::answered(|to| enumerate(factory.0.as_ptr(), n, to)))
            .filter_map(|card| {
                let mut about: Description = std::mem::zeroed();
                let describe: Describe = card.call(10);
                let amd = describe(card.0.as_ptr(), &mut about) >= 0 && about.vendor == AMD;
                amd.then(|| {
                    let luid = (about.luid_high, about.luid_low);
                    (luid, about.dedicated as u64)
                })
            });
        Some(cards.collect())
    }
}

/// Which of `known` is the `card`: the one it names itself, else the one whose
/// memory is nearest.
fn luid(card: &Card, known: &[((i32, u32), u64)]) -> Option<(i32, u32)> {
    let nearest = known
        .iter()
        .min_by_key(|(_, memory)| card.memory.abs_diff(*memory));
    let named = known.iter().find(|(luid, _)| Some(*luid) == card.luid);
    named.or(nearest).map(|(luid, _)| *luid)
}

type Handle = isize;

/// The counters, open.
struct Counters {
    query: Handle,
    everyone: Handle,
    own: Handle,
    /// This program's part of the computer's memory that cards may use.
    astray: Handle,
    collect: unsafe extern "system" fn(Handle) -> i32,
    value: unsafe extern "system" fn(Handle, u32, *mut u32, *mut Value) -> i32,
}

/// `PDH_FMT_COUNTERVALUE`.
#[repr(C)]
#[derive(Default)]
struct Value {
    status: u32,
    large: i64,
}

impl Counters {
    fn open(card: &Card) -> Option<Counters> {
        type Open = unsafe extern "system" fn(*const u16, usize, *mut Handle) -> i32;
        type Add = unsafe extern "system" fn(Handle, *const u16, usize, *mut Handle) -> i32;
        let (high, low) = luid(card, &luids()?)?;
        let card = format!("luid_0x{high:08X}_0x{low:08X}_phys_0");
        let own = std::process::id();
        let paths = [
            format!("\\GPU Adapter Memory({card})\\Dedicated Usage"),
            format!("\\GPU Process Memory(pid_{own}_{card})\\Dedicated Usage"),
            format!("\\GPU Process Memory(pid_{own}_{card})\\Shared Usage"),
        ];
        // SAFETY: the signatures are those of pdh.h; the library stays loaded.
        unsafe {
            let pdh = system_library("pdh.dll")?;
            let open: Open = *pdh.get(b"PdhOpenQueryW\0").ok()?;
            let add: Add = *pdh.get(b"PdhAddEnglishCounterW\0").ok()?;
            let collect = *pdh.get(b"PdhCollectQueryData\0").ok()?;
            let value = *pdh.get(b"PdhGetFormattedCounterValue\0").ok()?;
            std::mem::forget(pdh);
            let mut query = 0;
            if open(null(), 0, &mut query) != 0 {
                return None;
            }
            let [everyone, own, astray] = paths.map(|path| {
                let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
                let mut counter = 0;
                (add(query, path.as_ptr(), 0, &mut counter) == 0).then_some(counter)
            });
            Some(Counters {
                query,
                everyone: everyone?,
                own: own?,
                astray: astray?,
                collect,
                value,
            })
        }
    }

    /// The numbers of now, one thread at a time.
    fn look<T>(&self, read: impl FnOnce(&Self) -> T) -> Option<T> {
        static LOOKING: Mutex<()> = Mutex::new(());
        let _alone = LOOKING.lock().unwrap_or_else(|p| p.into_inner());
        // SAFETY: an open query.
        let fresh = unsafe { (self.collect)(self.query) } == 0;
        fresh.then(|| read(self))
    }

    /// Bytes other programs use now.
    fn others(&self) -> Option<u64> {
        self.look(|c| {
            // (Windows has no counter for a program that has not taken any memory yet)
            let own = c.read(c.own).unwrap_or(0);
            Some(c.read(c.everyone)?.saturating_sub(own))
        })?
    }

    fn read(&self, counter: Handle) -> Option<u64> {
        const LARGE: u32 = 0x400;
        let mut value = Value::default();
        // SAFETY: a counter of the open query, an out-pointer to a local.
        let answered = unsafe { (self.value)(counter, LARGE, null_mut(), &mut value) == 0 };
        (answered && value.status <= 1).then_some(value.large as u64)
    }
}

/// Those of `card`, the one solves run on. None when Windows has none.
fn counters(card: &Card) -> Option<&'static Counters> {
    static COUNTERS: OnceLock<Option<Counters>> = OnceLock::new();
    COUNTERS.get_or_init(|| Counters::open(card)).as_ref()
}

/// Bytes of this program that lie in the computer's memory and not on `card`,
/// now.
pub fn astray(card: &Card) -> Option<u64> {
    counters(card)?.look(|c| c.read(c.astray).unwrap_or(0))
}

/// Bytes other programs use on `card`. None when Windows does not say. Asked at
/// most once a second.
pub fn others(card: &Card) -> Option<u64> {
    static LAST: Mutex<Option<(Instant, Option<u64>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((when, others)) = *last {
        if when.elapsed() < Duration::from_secs(1) {
            return others;
        }
    }
    let others = counters(card).and_then(Counters::others);
    *last = Some((Instant::now(), others));
    others
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hip::{card, driver::CudaContext};

    #[test]
    fn a_card_goes_by_its_name_before_its_size() {
        let known = [((0, 7), 512 << 20), ((0, 9), 16 << 30), ((1, 9), 16 << 30)];
        let card = |luid, memory| Card {
            luid,
            memory,
            ..Card::default()
        };
        assert_eq!(luid(&card(Some((1, 9)), 1 << 30), &known), Some((1, 9)));
        assert_eq!(luid(&card(Some((0, 5)), 1 << 30), &known), Some((0, 7)));
        assert_eq!(luid(&card(None, 15 << 30), &known), Some((0, 9)));
        assert_eq!(luid(&card(None, 0), &[]), None);
    }

    /// HIP and Windows mean the same card.
    #[test]
    #[ignore = "needs an AMD card"]
    fn windows_knows_the_card_by_the_name_hip_gives() {
        let known = luids().unwrap();
        for card in card::cards().unwrap() {
            println!("{} ({} bytes): {:?}", card.name, card.memory, card.luid);
        }
        println!("DXGI: {known:?}");
        let card = card::card().unwrap();
        assert!(known.iter().any(|(luid, _)| Some(*luid) == card.luid));
        assert_eq!(luid(card, &known), card.luid);
    }

    /// What this program takes itself does not count as somebody else's.
    #[test]
    #[ignore = "needs an AMD card, with 3 GB free"]
    fn own_memory_is_not_others() {
        let ask = || {
            std::thread::sleep(Duration::from_millis(1500));
            let others = others(card::card().unwrap()).unwrap();
            let left = crate::hip::left_now().unwrap();
            println!("others use {others} bytes, {left} are left");
            others
        };
        let stream = CudaContext::new(0).unwrap().new_stream().unwrap();
        // (others may take some or give it back meanwhile)
        let steady = (0..5).any(|_| {
            let before = ask();
            let mine = stream.alloc_zeros::<u8>(2_000_000_000).unwrap();
            stream.synchronize().unwrap();
            let during = ask();
            drop(mine);
            [during, ask()]
                .iter()
                .all(|x| x.abs_diff(before) < 500_000_000)
        });
        assert!(steady);
    }
}
