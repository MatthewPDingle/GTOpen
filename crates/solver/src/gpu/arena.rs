//! Exact host mapping for GPU arenas containing only visited action nodes.
use std::sync::Arc;

use crate::device::driver::{CudaSlice, CudaStream};
use rayon::prelude::*;

use super::{e, plan::GpuPlan, small::SmallLayout, write_arena};
use crate::{cfr::Solver, store::Store};

struct ActiveBlock {
    node: u32,
    host: u64,
    device: usize,
    len: usize,
}

struct CopySpan {
    host: u64,
    device: usize,
    len: usize,
}

struct InactiveBlock {
    node: u32,
    host: u64,
    len: usize,
    // usize::MAX represents a block of positive-zero bits. Signed zero and
    // every other initial bit pattern have an explicit snapshot.
    initial: [usize; 2],
}

/// A host image that many threads fill at once, each its own blocks.
struct Blocks(*mut f32, usize);

// SAFETY: only `block` reads the pointer, and its callers hand every thread
// blocks no other thread touches.
unsafe impl Sync for Blocks {}

impl Blocks {
    fn of(data: &mut [f32]) -> Self {
        Self(data.as_mut_ptr(), data.len())
    }

    /// # Safety
    /// No other reference to the range may be live: blocks handed to
    /// different threads must not overlap.
    #[allow(clippy::mut_from_ref)]
    unsafe fn block(&self, off: usize, len: usize) -> &mut [f32] {
        assert!(off.checked_add(len).is_some_and(|end| end <= self.1));
        std::slice::from_raw_parts_mut(self.0.add(off), len)
    }
}

/// `to.copy_from_slice(from)` for arrays far larger than the caches. On x86 it
/// writes past them, and memory that is overwritten whole is not read first: a
/// third less time where memory is the limit.
pub(super) fn copy_large(to: &mut [f32], from: &[f32]) {
    assert_eq!(to.len(), from.len());
    #[cfg(target_arch = "x86_64")]
    let (to, from) = {
        use std::arch::x86_64::{_mm_loadu_ps, _mm_sfence, _mm_stream_ps};
        let (head, rest) = to.split_at_mut(to.as_ptr().align_offset(16).min(to.len()));
        let (first, from) = from.split_at(head.len());
        head.copy_from_slice(first);
        let (whole, rest) = rest.as_chunks_mut::<4>();
        let (fours, from) = from.as_chunks::<4>();
        for (to, from) in whole.iter_mut().zip(fours) {
            // SAFETY: four numbers each, and `to` lies on a multiple of 16 bytes
            unsafe { _mm_stream_ps(to.as_mut_ptr(), _mm_loadu_ps(from.as_ptr())) };
        }
        // SAFETY: plain call (others see these writes before any later one)
        unsafe { _mm_sfence() };
        (rest, from)
    };
    to.copy_from_slice(from);
}

#[derive(Default)]
pub(super) struct ArenaLayout {
    compact: bool,
    len: usize,
    active: Vec<ActiveBlock>,
    copies: Vec<CopySpan>,
    inactive: Vec<InactiveBlock>,
    initial: [Vec<f32>; 2],
    zeros: Vec<f32>,
    /// Set for a solve in small numbers, which uses nothing above.
    small: Option<SmallLayout>,
}

// A constructor-local proof, tied to an immutable borrow of this exact Store.
// It does not survive initialization or permit a later mutation/traversal.
pub(super) struct ZeroCheck<'a> {
    store: &'a Store,
    positive: bool,
}

impl<'a> ZeroCheck<'a> {
    pub(super) fn new(store: &'a Store) -> Self {
        let zero = match store {
            Store::I16 { q, scale } => {
                scale.as_slice().iter().all(|v| v.to_bits() == 0)
                    && q.as_slice().iter().fold(0u16, |bits, &v| bits | v as u16) == 0
            }
            Store::U16 { q, scale } => {
                scale.as_slice().iter().all(|v| v.to_bits() == 0)
                    && q.as_slice().iter().fold(0u16, |bits, &v| bits | v) == 0
            }
            Store::F32(_) => false,
        };
        Self {
            store,
            positive: zero,
        }
    }

    /// `blank`: the caller knows the store is as it was made, all +0.0.
    pub(super) fn known(store: &'a Store, blank: bool) -> Self {
        if blank {
            Self {
                store,
                positive: true,
            }
        } else {
            Self::new(store)
        }
    }

    fn positive_for(&self, store: &Store) -> Option<bool> {
        std::ptr::eq(self.store, store).then_some(self.positive)
    }
}

impl ArenaLayout {
    pub(super) fn new(solver: &Solver, plan: &GpuPlan, p: usize) -> Self {
        if let Some(small) = &plan.small {
            return Self {
                small: Some(SmallLayout::new(solver, plan, small, p)),
                ..Self::default()
            };
        }
        let len = plan.arena_elements[p];
        let compact = len != solver.spot.tree.data_size[p] as usize
            || solver.spot.tree.nodes.iter().enumerate().any(|(i, n)| {
                n.has_data() && n.player as usize == p && plan.node_data_off[i] != n.data_offset
            });
        let mut layout = Self {
            compact,
            len,
            active: Vec::new(),
            copies: Vec::new(),
            inactive: Vec::new(),
            initial: [Vec::new(), Vec::new()],
            zeros: Vec::new(),
            small: None,
        };
        if compact {
            let nh = solver.spot.hands[p].len();
            let mut max_inactive = 0;
            for (i, node) in solver.spot.tree.nodes.iter().enumerate() {
                if !node.has_data() || node.player as usize != p {
                    continue;
                }
                let count = node.num_children as usize * nh;
                let off = plan.node_data_off[i];
                if off == u64::MAX {
                    max_inactive = max_inactive.max(count);
                    layout.inactive.push(InactiveBlock {
                        node: i as u32,
                        host: node.data_offset,
                        len: count,
                        initial: [usize::MAX; 2],
                    });
                } else {
                    layout.active.push(ActiveBlock {
                        node: i as u32,
                        host: node.data_offset,
                        device: off as usize,
                        len: count,
                    });
                }
            }
            layout.zeros.resize(max_inactive, 0.0);
            for block in &layout.active {
                if let Some(last) = layout.copies.last_mut() {
                    if last.host + last.len as u64 == block.host
                        && last.device + last.len == block.device
                    {
                        last.len += block.len;
                        continue;
                    }
                }
                layout.copies.push(CopySpan {
                    host: block.host,
                    device: block.device,
                    len: block.len,
                });
            }
        }
        layout
    }

    /// Copies to the host write what the device holds and nothing else: for a
    /// host whose other blocks are blank and to be filled another way.
    pub(super) fn leave_the_rest(&mut self) {
        self.inactive.clear();
    }

    fn can_upload_zeros(&self, store: &Store, which: usize) -> bool {
        // Both inputs must prove positive-zero decoded bits: a negative q
        // with +0 scale, or a zero q with -0 scale, can decode to -0.0.
        // Check scales first so a warm arena can reject this path cheaply.
        self.can_upload_prechecked(store, which, &ZeroCheck::new(store))
    }

    fn can_upload_prechecked(&self, store: &Store, which: usize, check: &ZeroCheck<'_>) -> bool {
        let zero = check.positive_for(store) == Some(true);
        // Keep previously captured inactive state on the existing path if a
        // layout is reused. Fresh layouts already have the zero sentinels.
        zero && self.initial[which].is_empty()
            && self
                .inactive
                .iter()
                .all(|block| block.initial[which] == usize::MAX)
    }

    /// The small-number layout; None for a normal solve.
    pub(super) fn small(&self) -> Option<&SmallLayout> {
        self.small.as_ref()
    }

    pub(super) fn upload(
        &mut self,
        stream: &Arc<CudaStream>,
        solver: &Solver,
        p: usize,
        which: usize,
        staging: &mut [f32],
    ) -> Result<CudaSlice<f32>, String> {
        self.upload_prechecked(stream, solver, p, which, staging, None)
    }

    pub(super) fn upload_prechecked(
        &mut self,
        stream: &Arc<CudaStream>,
        solver: &Solver,
        p: usize,
        which: usize,
        staging: &mut [f32],
        check: Option<&ZeroCheck<'_>>,
    ) -> Result<CudaSlice<f32>, String> {
        let store = if which == 0 {
            &solver.regrets[p]
        } else {
            &solver.strat[p]
        };
        let zero = match check {
            Some(check) => self.can_upload_prechecked(store, which, check),
            None => self.can_upload_zeros(store, which),
        };
        if zero {
            // Fresh compressed arenas need neither f32 host decoding nor a
            // host-to-device copy. Inactive positive-zero sentinels stay intact.
            let len = self.small.as_ref().map_or(self.len, |s| s.words(which));
            let device = super::acquire_device_zeros(stream, len)?;
            stream.synchronize().map_err(e)?;
            return Ok(device);
        }
        if let Some(small) = &self.small {
            return Self::upload_small(small, stream, store, which, staging);
        }
        if !self.compact {
            if let Store::F32(b) = store {
                return super::acquire_device_htod(stream, b.as_slice());
            }
            // Decode directly into the reusable pinned allocation. A full
            // temporary f32 image would duplicate this buffer for each upload.
            let data = &mut staging[..self.len];
            let nh = solver.spot.hands[p].len();
            // Every node owns its own range of the image (as in write_arena),
            // so the decoding runs on every core: an arena that already holds
            // a solve (a warm start, a RE-SOLVE) is decoded whole here.
            let image = Blocks::of(data);
            solver
                .spot
                .tree
                .nodes
                .par_iter()
                .enumerate()
                .for_each(|(i, node)| {
                    if node.has_data() && node.player as usize == p {
                        let len = node.num_children as usize * nh;
                        unsafe {
                            store.read_f32(
                                i as u32,
                                node.data_offset,
                                len,
                                image.block(node.data_offset as usize, len),
                            );
                        }
                    }
                });
            let device = super::acquire_device_htod(stream, &data[..])?;
            stream.synchronize().map_err(e)?;
            return Ok(device);
        }
        let packed = &mut staging[..self.len];
        // Active blocks have their own device ranges, and copy spans are runs
        // of them: both fill the image on every core.
        let image = Blocks::of(packed);
        if let Store::F32(buf) = store {
            self.copies.par_iter().for_each(|span| {
                let host = span.host as usize;
                unsafe { image.block(span.device, span.len) }
                    .copy_from_slice(&buf.as_slice()[host..host + span.len]);
            });
        } else {
            self.active.par_iter().for_each(|block| unsafe {
                store.read_f32(
                    block.node,
                    block.host,
                    block.len,
                    image.block(block.device, block.len),
                );
            });
        }
        // Which inactive blocks hold anything is found on every core; the
        // few that do are then snapshotted in order, as before.
        let held: Vec<usize> = self
            .inactive
            .par_iter()
            .enumerate()
            .map_init(
                || vec![0.0f32; self.zeros.len()],
                |scratch, (i, block)| {
                    let values = if let Store::F32(buf) = store {
                        let host = block.host as usize;
                        &buf.as_slice()[host..host + block.len]
                    } else {
                        let values = &mut scratch[..block.len];
                        unsafe {
                            store.read_f32(block.node, block.host, block.len, values);
                        }
                        &values[..]
                    };
                    // A bitwise OR reduction can vectorize the cold zero-block
                    // scan; comparison by bits still preserves -0.0 and
                    // non-finite payloads.
                    (values.iter().fold(0u32, |bits, v| bits | v.to_bits()) != 0).then_some(i)
                },
            )
            .flatten_iter()
            .collect();
        let mut scratch = vec![0.0; self.zeros.len()];
        for i in held {
            let block = &mut self.inactive[i];
            let values = if let Store::F32(buf) = store {
                let host = block.host as usize;
                &buf.as_slice()[host..host + block.len]
            } else {
                let values = &mut scratch[..block.len];
                unsafe {
                    store.read_f32(block.node, block.host, block.len, values);
                }
                &values[..]
            };
            block.initial[which] = self.initial[which].len();
            self.initial[which].extend_from_slice(values);
        }
        // These snapshots are immutable for the engine's lifetime. CPU
        // queries can materialize suit siblings between downloads; a later
        // sync must restore exactly what the former full GPU arena held.
        self.initial[which].shrink_to_fit();
        let device = super::acquire_device_htod(stream, &packed[..])?;
        // The same pinned allocation stages the next upload and all downloads.
        stream.synchronize().map_err(e)?;
        Ok(device)
    }

    fn upload_small(
        small: &SmallLayout,
        stream: &Arc<CudaStream>,
        store: &Store,
        which: usize,
        staging: &mut [f32],
    ) -> Result<CudaSlice<f32>, String> {
        small.pack(store, which, staging)?;
        let device = super::acquire_device_htod(stream, &staging[..small.words(which)])?;
        stream.synchronize().map_err(e)?;
        Ok(device)
    }

    /// Upload an explicit store of player `p`'s layout (the free villain's
    /// arenas). Inactive blocks are left out: the main upload's snapshots
    /// restore them on download.
    pub(super) fn upload_store(
        &self,
        stream: &Arc<CudaStream>,
        solver: &Solver,
        p: usize,
        which: usize,
        store: &Store,
        staging: &mut [f32],
    ) -> Result<CudaSlice<f32>, String> {
        if let Some(small) = &self.small {
            return Self::upload_small(small, stream, store, which, staging);
        }
        let data = &mut staging[..self.len];
        if !self.compact {
            if let Store::F32(b) = store {
                return super::acquire_device_htod(stream, b.as_slice());
            }
            let nh = solver.spot.hands[p].len();
            for (i, node) in solver.spot.tree.nodes.iter().enumerate() {
                if node.has_data() && node.player as usize == p {
                    let len = node.num_children as usize * nh;
                    let off = node.data_offset as usize;
                    unsafe {
                        store.read_f32(i as u32, node.data_offset, len, &mut data[off..off + len]);
                    }
                }
            }
        } else if let Store::F32(buf) = store {
            for span in &self.copies {
                let host = span.host as usize;
                data[span.device..span.device + span.len]
                    .copy_from_slice(&buf.as_slice()[host..host + span.len]);
            }
        } else {
            for block in &self.active {
                unsafe {
                    store.read_f32(
                        block.node,
                        block.host,
                        block.len,
                        &mut data[block.device..block.device + block.len],
                    );
                }
            }
        }
        let device = stream.clone_htod(&data[..]).map_err(e)?;
        stream.synchronize().map_err(e)?;
        Ok(device)
    }

    pub(super) fn write(&self, solver: &Solver, p: usize, which: usize, data: &[f32]) {
        let store = if which == 0 {
            &solver.regrets[p]
        } else {
            &solver.strat[p]
        };
        self.write_store(solver, p, which, store, data);
    }

    /// `write` into an explicit store of player `p`'s layout (the free
    /// villain's arenas under "trust the read"). Inactive blocks restore the
    /// same snapshots: a device arena never changes them.
    pub(super) fn write_store(
        &self,
        solver: &Solver,
        p: usize,
        which: usize,
        store: &Store,
        data: &[f32],
    ) {
        if let Some(small) = &self.small {
            small.unpack(store, which, data);
            return;
        }
        if !self.compact {
            write_arena(solver, store, p, data);
            return;
        }
        if let Store::F32(buf) = store {
            // Host spans are disjoint, just like parallel CPU CFR arenas.
            self.copies.par_iter().for_each(|span| {
                let to = unsafe { buf.slice(span.host, span.len) };
                copy_large(to, &data[span.device..span.device + span.len]);
            });
            self.inactive.par_iter().for_each(|block| {
                let dst = unsafe { buf.slice(block.host, block.len) };
                let start = block.initial[which];
                if start == usize::MAX {
                    dst.fill(0.0);
                } else {
                    dst.copy_from_slice(&self.initial[which][start..start + block.len]);
                }
            });
            return;
        }
        self.active.par_iter().for_each(|block| unsafe {
            store.write_f32(
                block.node,
                block.host,
                block.len,
                &data[block.device..block.device + block.len],
            );
        });
        self.inactive.par_iter().for_each(|block| {
            let start = block.initial[which];
            let values = if start == usize::MAX {
                &self.zeros[..block.len]
            } else {
                &self.initial[which][start..start + block.len]
            };
            unsafe {
                store.write_f32(block.node, block.host, block.len, values);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_large_copies_any_part() {
        let from: Vec<f32> = (0..40).map(|i| i as f32).collect();
        for start in 0..5 {
            for len in 0..30 {
                let mut to = [-1.0; 40];
                copy_large(&mut to[start..start + len], &from[3..3 + len]);
                let want = |i: usize| match i.checked_sub(start) {
                    Some(at) if at < len => from[3 + at],
                    _ => -1.0,
                };
                assert!(to.iter().enumerate().all(|(i, &v)| v == want(i)));
            }
        }
    }

    fn layout(compact: bool) -> ArenaLayout {
        ArenaLayout {
            compact,
            len: 4,
            active: Vec::new(),
            copies: Vec::new(),
            inactive: if compact {
                vec![InactiveBlock {
                    node: 1,
                    host: 2,
                    len: 2,
                    initial: [usize::MAX; 2],
                }]
            } else {
                Vec::new()
            },
            initial: [Vec::new(), Vec::new()],
            zeros: vec![0.0; 2],
            small: None,
        }
    }

    #[test]
    fn zero_upload_accepts_only_positive_zero_compressed_sources() {
        for compact in [false, true] {
            let layout = layout(compact);
            for store in [Store::i16(4, 2), Store::u16(4, 2)] {
                for which in 0..2 {
                    assert!(layout.can_upload_zeros(&store, which));
                }
                let mut decoded = [f32::NAN; 4];
                unsafe {
                    store.read_f32(0, 0, decoded.len(), &mut decoded);
                }
                assert!(decoded.iter().all(|v| v.to_bits() == 0));
                assert!(layout
                    .inactive
                    .iter()
                    .all(|block| block.initial == [usize::MAX; 2]));
                assert!(layout.initial.iter().all(Vec::is_empty));
            }
            assert!(!layout.can_upload_zeros(&Store::f32(4), 0));
        }
    }

    #[test]
    fn zero_upload_rejects_nonzero_quantized_values_with_zero_scale() {
        let layout = layout(true);
        let mut signed = Store::i16(4, 2);
        for value in [1, -1, i16::MIN, i16::MAX] {
            if let Store::I16 { q, .. } = &mut signed {
                q.as_mut_slice()[3] = value;
            }
            assert!(!layout.can_upload_zeros(&signed, 0));
        }
        let mut unsigned = Store::u16(4, 2);
        for value in [1, u16::MAX] {
            if let Store::U16 { q, .. } = &mut unsigned {
                q.as_mut_slice()[3] = value;
            }
            assert!(!layout.can_upload_zeros(&unsigned, 1));
        }
    }

    #[test]
    fn zero_upload_rejects_signed_zero_nonzero_and_nonfinite_scales() {
        let layout = layout(true);
        let values = [
            -0.0,
            1.0,
            -1.0,
            f32::from_bits(1),
            -f32::from_bits(1),
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::from_bits(0x7fc0_0123),
        ];
        for mut store in [Store::i16(4, 2), Store::u16(4, 2)] {
            for value in values {
                match &mut store {
                    Store::I16 { scale, .. } | Store::U16 { scale, .. } => {
                        scale.as_mut_slice()[1] = value;
                    }
                    Store::F32(_) => unreachable!(),
                }
                assert!(
                    !layout.can_upload_zeros(&store, 0),
                    "scale bits {:08x}",
                    value.to_bits()
                );
            }
        }
    }

    #[test]
    fn zero_upload_preserves_existing_inactive_snapshot_metadata() {
        let mut layout = layout(true);
        let store = Store::i16(4, 2);
        layout.initial[0].push(-0.0);
        assert!(!layout.can_upload_zeros(&store, 0));
        layout.inactive[0].initial[0] = 0;
        assert!(!layout.can_upload_zeros(&store, 0));
        assert!(layout.can_upload_zeros(&store, 1));
        assert_eq!(layout.initial[0][0].to_bits(), (-0.0f32).to_bits());
        assert_eq!(layout.inactive[0].initial, [0, usize::MAX]);
        layout.initial[0].clear();
        assert!(!layout.can_upload_zeros(&store, 0));
    }
    #[test]
    fn scoped_zero_checks_reject_other_stores_and_preserve_all_guards_and_bits() {
        fn image(s: &Store) -> Vec<u32> {
            match s {
                Store::I16 { q, scale } => q
                    .as_slice()
                    .iter()
                    .map(|&x| x as u16 as u32)
                    .chain(scale.as_slice().iter().map(|x| x.to_bits()))
                    .collect(),
                Store::U16 { q, scale } => q
                    .as_slice()
                    .iter()
                    .map(|&x| x as u32)
                    .chain(scale.as_slice().iter().map(|x| x.to_bits()))
                    .collect(),
                Store::F32(b) => b.as_slice().iter().map(|x| x.to_bits()).collect(),
            }
        }
        let mut cases = 0;
        for signed in [false, true] {
            let mut store = if signed {
                Store::i16(257, 4)
            } else {
                Store::u16(257, 4)
            };
            for step in 0..7 {
                if step == 1 {
                    match &mut store {
                        Store::I16 { q, .. } => q.as_mut_slice()[256] = -1,
                        Store::U16 { q, .. } => q.as_mut_slice()[256] = 1,
                        _ => unreachable!(),
                    }
                } else if step >= 2 {
                    let scale_bits =
                        [0x8000_0000, 0x7f80_0000, 0xff80_0000, 0x7fc0_1234, 1][step - 2];
                    match &mut store {
                        Store::I16 { q, scale } => {
                            q.as_mut_slice()[256] = 0;
                            scale.as_mut_slice()[3] = f32::from_bits(scale_bits);
                        }
                        Store::U16 { q, scale } => {
                            q.as_mut_slice()[256] = 0;
                            scale.as_mut_slice()[3] = f32::from_bits(scale_bits);
                        }
                        _ => unreachable!(),
                    }
                }
                let before = image(&store);
                let check = ZeroCheck::new(&store);
                let other = Store::u16(257, 4);
                assert_eq!(check.positive_for(&other), None);
                for compact in [false, true] {
                    let mut arena = layout(compact);
                    for which in 0..2 {
                        assert_eq!(
                            arena.can_upload_prechecked(&store, which, &check),
                            step == 0
                        );
                        assert!(!arena.can_upload_prechecked(&other, which, &check));
                    }
                    arena.initial[0].push(-0.0);
                    assert!(!arena.can_upload_prechecked(&store, 0, &check));
                    assert_eq!(arena.initial[0][0].to_bits(), 0x8000_0000);
                    arena.initial[0].clear();
                    if compact {
                        arena.inactive[0].initial[0] = 0;
                        assert!(!arena.can_upload_prechecked(&store, 0, &check));
                        assert_eq!(arena.inactive[0].initial, [0, usize::MAX]);
                    }
                }
                drop(check);
                assert_eq!(before, image(&store));
                cases += 1;
            }
        }
        let store = Store::f32(257);
        assert_eq!(ZeroCheck::new(&store).positive_for(&store), Some(false));
        assert_eq!(cases + 1, 15);
    }
}
