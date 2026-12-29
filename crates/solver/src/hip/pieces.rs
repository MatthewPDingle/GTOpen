//! A buffer in the card's memory, in one stretch or in pieces.
//!
//! On Windows `hipMalloc` needs free memory in one stretch. What the desktop, a
//! browser or a game holds lies all over the card, so that can be much less than
//! is free. A block that finds none lies in the computer's own memory, without an
//! error, and the card works ten times slower there.
//!
//! Such a block is made again out of pieces that lie wherever there is room, one
//! after another in the card's addresses. A kernel sees no difference. How much
//! went into 14.5 GB that were free on an RX 9070 XT, by the size of a block or
//! a piece (MB): 6.3 GB by 2,000, 8.6 by 512, 9.1 by 256, 10.9 by 64, 12.6 by 16.

use std::{
    ffi::{c_int, c_void},
    ptr::null_mut,
    sync::OnceLock,
};

use super::{
    card::{self, Card},
    library::{libraries, Handle, Pages, Runtime},
};

/// Small enough for the gaps between what others hold, large enough to be few:
/// a GB of them takes 0.07 s.
const PIECE: usize = 16 << 20;

/// `hipMemLocation`: on the card with this number.
#[repr(C)]
#[derive(Clone, Copy)]
struct Place {
    kind: c_int,
    card: c_int,
}

/// `hipMemAllocationProp`.
#[repr(C)]
pub struct Kind {
    kind: c_int,
    handles: c_int,
    place: Place,
    metadata: *mut c_void,
    flags: [u8; 4],
}

/// `hipMemAccessDesc`.
#[repr(C)]
pub struct Access {
    place: Place,
    flags: c_int,
}

#[derive(Debug)]
pub enum Block {
    Whole(*mut c_void),
    Pieces(Pieces),
}

/// Addresses with memory behind them.
#[derive(Debug)]
pub struct Pieces {
    start: *mut c_void,
    /// Bytes of a piece.
    size: usize,
    count: usize,
    /// Those that have memory so far, and of these the ones it is behind.
    made: Vec<Handle>,
    mapped: usize,
}

impl Block {
    pub fn address(&self) -> u64 {
        match self {
            Block::Whole(start) => *start as u64,
            Block::Pieces(pieces) => pieces.start as u64,
        }
    }

    /// The block `hipMalloc` just gave, or one in pieces if that one is not on
    /// the card. `before`: what [`astray`] said without it.
    pub fn on_the_card(self, card: &Card, bytes: usize, before: Option<u64>) -> Block {
        let more = |before: u64| Some(astray(card, bytes)?.saturating_sub(before));
        if before
            .and_then(more)
            .is_none_or(|more| more < bytes as u64 / 2)
        {
            return self;
        }
        match Pieces::new(card, bytes, PIECE) {
            Ok(pieces) => Block::Pieces(pieces),
            Err(why) => {
                eprintln!(
                    "gpu: {} MB in the computer's memory: {why}",
                    bytes / 1_000_000
                );
                self
            }
        }
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        if let (Block::Whole(start), Ok(runtime)) = (self, card::runtime()) {
            // SAFETY: from hipMalloc, and this is its only owner.
            unsafe { (runtime.hipFree)(*start) };
        }
    }
}

/// Bytes of this program in the computer's memory instead of `card`'s, where a
/// buffer of `bytes` could end up there: a large one, on Windows. (An integrated
/// unit has no other memory.)
pub fn astray(card: &Card, bytes: usize) -> Option<u64> {
    if card.integrated || bytes < PIECE || asked() == Some(0) {
        return None;
    }
    #[cfg(windows)]
    return super::windows::astray(card);
    #[cfg(not(windows))]
    None
}

/// For tests: `SOLVER_PIECES=<KB>` makes every buffer of pieces of that size, and
/// `SOLVER_PIECES=0` none.
fn asked() -> Option<usize> {
    static KB: OnceLock<Option<usize>> = OnceLock::new();
    *KB.get_or_init(|| std::env::var("SOLVER_PIECES").ok()?.parse().ok())
}

/// The bytes of a piece, if every buffer has to be made of them.
pub fn always() -> Option<usize> {
    asked().filter(|&kb| kb > 0).map(|kb| kb << 10)
}

impl Pieces {
    /// At least `bytes`, in pieces of `size`.
    pub fn new(card: &Card, bytes: usize, size: usize) -> Result<Pieces, String> {
        let runtime = card::bind(card)?;
        let pages = libraries().pages.as_ref().map_err(Clone::clone)?;
        let count = bytes.div_ceil(size);
        let mut pieces = Pieces {
            start: null_mut(),
            size,
            count,
            made: Vec::with_capacity(count),
            mapped: 0,
        };
        pieces.make(runtime, pages, card)?;
        pieces.prove(runtime)?;
        Ok(pieces)
    }

    fn at(&self, piece: usize) -> *mut c_void {
        self.start.wrapping_byte_add(piece * self.size)
    }

    fn make(&mut self, runtime: &Runtime, pages: &Pages, card: &Card) -> Result<(), String> {
        const DEVICE: c_int = 1;
        const PINNED: c_int = 1;
        const READ_WRITE: c_int = 3;
        let place = Place {
            kind: DEVICE,
            card: card.ordinal,
        };
        let kind = Kind {
            kind: PINNED,
            handles: 0,
            place,
            metadata: null_mut(),
            flags: [0; 4],
        };
        let access = Access {
            place,
            flags: READ_WRITE,
        };
        let whole = self.count * self.size;
        // SAFETY: the structs of hip_runtime_api.h, out-pointers to fields of
        // ours, and addresses inside what was reserved first.
        unsafe {
            let code = (pages.hipMemAddressReserve)(&mut self.start, whole, 0, null_mut(), 0);
            runtime.check("hipMemAddressReserve", code)?;
            for piece in 0..self.count {
                let mut handle = null_mut();
                let code = (pages.hipMemCreate)(&mut handle, self.size, &kind, 0);
                runtime.check("hipMemCreate", code)?;
                self.made.push(handle);
                let code = (pages.hipMemMap)(self.at(piece), self.size, 0, handle, 0);
                runtime.check("hipMemMap", code)?;
                self.mapped += 1;
            }
            let code = (pages.hipMemSetAccess)(self.start, whole, &access, 1);
            runtime.check("hipMemSetAccess", code)
        }
    }

    /// That each piece is memory of its own: all get a number, and only then the
    /// first and the last word of each are read.
    fn prove(&self, runtime: &Runtime) -> Result<(), String> {
        const TO_HOST: c_int = 2;
        let words = self.size / size_of::<u32>();
        for piece in 0..self.count {
            // SAFETY: inside the buffer, which nobody else has yet.
            let code = unsafe { (runtime.hipMemsetD32)(self.at(piece), piece as c_int + 1, words) };
            runtime.check("hipMemsetD32 of a piece", code)?;
        }
        for piece in 0..self.count {
            for word in [0, words - 1] {
                let mut came = 0u32;
                let from = self.at(piece).wrapping_byte_add(word * size_of::<u32>());
                let to = &mut came as *mut u32 as *mut c_void;
                // SAFETY: as above, to a local as large.
                let code = unsafe { (runtime.hipMemcpy)(to, from, size_of::<u32>(), TO_HOST) };
                runtime.check("hipMemcpy of a piece", code)?;
                if came as usize != piece + 1 {
                    return Err(format!("piece {piece} of the card's memory holds {came}"));
                }
            }
        }
        Ok(())
    }
}

impl Drop for Pieces {
    fn drop(&mut self) {
        let (Ok(_), Ok(pages)) = (card::runtime(), &libraries().pages) else {
            return;
        };
        // SAFETY: what `make` got, each given back once. Nothing on the card
        // uses it any more: whoever owns the buffer waited for that.
        unsafe {
            for piece in 0..self.mapped {
                (pages.hipMemUnmap)(self.at(piece), self.size);
            }
            for &handle in &self.made {
                (pages.hipMemRelease)(handle);
            }
            if !self.start.is_null() {
                (pages.hipMemAddressFree)(self.start, self.count * self.size);
            }
        }
    }
}
