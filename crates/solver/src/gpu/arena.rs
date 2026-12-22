//! Exact host mapping for GPU arenas containing only visited action nodes.
use std::sync::Arc;

use cudarc::driver::{CudaSlice, CudaStream};
use rayon::prelude::*;

use super::{
    e,
    plan::{GpuPlan, HuRiverMode},
    write_arena, DevRiverStrat,
};
use crate::{cfr::Solver, store::Store, tree::KIND_ACTION};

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

pub(super) struct ArenaLayout {
    compact: bool,
    len: usize,
    nh: usize,
    river_mode: HuRiverMode,
    rv_len: usize,
    active: Vec<ActiveBlock>,
    rv_active: Vec<ActiveBlock>,
    copies: Vec<CopySpan>,
    inactive: Vec<InactiveBlock>,
    initial: [Vec<f32>; 2],
    zeros: Vec<f32>,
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
        let len = plan.arena_elements[p];
        let nh = solver.spot.hands[p].len();
        let river_mode = plan.river_mode;
        let river_compact = river_mode.is_compact();
        let rv_len = plan.rv_elements[p];
        let compact = river_compact
            || len != solver.spot.tree.data_size[p] as usize
            || solver.spot.tree.nodes.iter().enumerate().any(|(i, n)| {
                n.kind == KIND_ACTION
                    && n.player as usize == p
                    && plan.node_data_off[i] != n.data_offset
            });
        let mut layout = Self {
            compact,
            len,
            nh,
            river_mode,
            rv_len,
            active: Vec::new(),
            rv_active: Vec::new(),
            copies: Vec::new(),
            inactive: Vec::new(),
            initial: [Vec::new(), Vec::new()],
            zeros: Vec::new(),
        };
        if compact {
            let mut max_inactive = 0;
            for (i, node) in solver.spot.tree.nodes.iter().enumerate() {
                if node.kind != KIND_ACTION || node.player as usize != p {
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
                } else if river_compact && node.street >= 2 {
                    layout.rv_active.push(ActiveBlock {
                        node: i as u32,
                        host: node.data_offset,
                        device: off as usize,
                        len: count,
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

    #[allow(dead_code)]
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
            let device = stream.alloc_zeros::<f32>(self.len).map_err(e)?;
            stream.synchronize().map_err(e)?;
            return Ok(device);
        }
        if !self.compact {
            if let Store::F32(b) = store {
                return stream.clone_htod(b.as_slice()).map_err(e);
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
                    if node.kind == KIND_ACTION && node.player as usize == p {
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
            let device = stream.clone_htod(&data[..]).map_err(e)?;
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
        let device = stream.clone_htod(&packed[..]).map_err(e)?;
        // The same pinned allocation stages the next upload and all downloads.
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
        store: &Store,
        staging: &mut [f32],
    ) -> Result<CudaSlice<f32>, String> {
        let data = &mut staging[..self.len];
        if !self.compact {
            if let Store::F32(b) = store {
                return stream.clone_htod(b.as_slice()).map_err(e);
            }
            let nh = solver.spot.hands[p].len();
            for (i, node) in solver.spot.tree.nodes.iter().enumerate() {
                if node.kind == KIND_ACTION && node.player as usize == p {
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

    /// Direct upload of compressed i16 regrets + per-node scales (no f32 decode).
    pub(super) fn upload_i16_compact(
        &self,
        stream: &Arc<CudaStream>,
        solver: &Solver,
        store: &Store,
        check: Option<&ZeroCheck<'_>>,
    ) -> Result<(CudaSlice<i16>, CudaSlice<i8>, CudaSlice<f32>), String> {
        let num_nodes = solver.spot.tree.nodes.len();
        let rv_alloc = if self.river_mode.is_compact() {
            self.rv_len.max(1)
        } else {
            1
        };
        if check.is_some_and(|c| c.positive_for(store) == Some(true)) {
            let dq = stream.alloc_zeros::<i16>(self.len.max(1)).map_err(e)?;
            let drv = stream.alloc_zeros::<i8>(rv_alloc).map_err(e)?;
            let ds = stream.alloc_zeros::<f32>(num_nodes).map_err(e)?;
            stream.synchronize().map_err(e)?;
            return Ok((dq, drv, ds));
        }
        let Store::I16 { q, scale } = store else {
            return Err("quantized GPU regret arena requires Storage::Compressed".into());
        };
        let dq = if !self.compact {
            stream.clone_htod(q.as_slice()).map_err(e)?
        } else {
            let mut packed = vec![0i16; self.len.max(1)];
            for span in &self.copies {
                let host = span.host as usize;
                packed[span.device..span.device + span.len]
                    .copy_from_slice(&q.as_slice()[host..host + span.len]);
            }
            stream.clone_htod(&packed).map_err(e)?
        };
        let drv = if self.river_mode.is_compact() && !self.rv_active.is_empty() {
            let mut rv_buf = vec![0i8; rv_alloc];
            let nh = self.nh;
            let sc_slice = scale.as_slice();
            let mut fbuf = Vec::new();
            for block in &self.rv_active {
                let ni = block.node as usize;
                let max_v = sc_slice[ni];
                if !(max_v > 0.0) || !max_v.is_finite() {
                    continue;
                }
                let na = solver.spot.tree.nodes[ni].num_children as usize;
                fbuf.resize(block.len, 0.0);
                unsafe {
                    store.read_f32(block.node, block.host, block.len, &mut fbuf);
                }
                for a in 0..na {
                    for i in 0..nh {
                        let v = fbuf[a * nh + i];
                        if v != 0.0 && v.is_finite() {
                            let ratio = (v.abs() / max_v).min(1.0);
                            let q8 = (ratio.sqrt() * 127.0).round().clamp(0.0, 127.0) as i8;
                            rv_buf[block.device + a * nh + i] = if v > 0.0 { q8 } else { -q8 };
                        }
                    }
                }
            }
            stream.clone_htod(&rv_buf).map_err(e)?
        } else {
            stream.alloc_zeros::<i8>(rv_alloc).map_err(e)?
        };
        let ds = stream.clone_htod(scale.as_slice()).map_err(e)?;
        stream.synchronize().map_err(e)?;
        Ok((dq, drv, ds))
    }

    /// Direct upload of compressed u16 strategy sums + per-node scales (no f32 decode).
    pub(super) fn upload_u16_compact(
        &self,
        stream: &Arc<CudaStream>,
        solver: &Solver,
        store: &Store,
        check: Option<&ZeroCheck<'_>>,
    ) -> Result<(CudaSlice<u16>, DevRiverStrat, CudaSlice<f32>), String> {
        let num_nodes = solver.spot.tree.nodes.len();
        let rv_alloc = if self.river_mode.is_compact() {
            self.rv_len.max(1)
        } else {
            1
        };
        if check.is_some_and(|c| c.positive_for(store) == Some(true)) {
            let dq = stream.alloc_zeros::<u16>(self.len.max(1)).map_err(e)?;
            let drv = if self.river_mode.uses_u16_strat() {
                DevRiverStrat::U16(stream.alloc_zeros::<u16>(rv_alloc).map_err(e)?)
            } else {
                DevRiverStrat::U8(stream.alloc_zeros::<u8>(rv_alloc).map_err(e)?)
            };
            let ds = stream.alloc_zeros::<f32>(num_nodes).map_err(e)?;
            stream.synchronize().map_err(e)?;
            return Ok((dq, drv, ds));
        }
        let Store::U16 { q, scale } = store else {
            return Err("quantized GPU strategy arena requires Storage::Compressed".into());
        };
        let dq = if !self.compact {
            stream.clone_htod(q.as_slice()).map_err(e)?
        } else {
            let mut packed = vec![0u16; self.len.max(1)];
            for span in &self.copies {
                let host = span.host as usize;
                packed[span.device..span.device + span.len]
                    .copy_from_slice(&q.as_slice()[host..host + span.len]);
            }
            stream.clone_htod(&packed).map_err(e)?
        };
        let drv = if !self.river_mode.is_compact() || self.rv_active.is_empty() {
            if self.river_mode.uses_u16_strat() {
                DevRiverStrat::U16(stream.alloc_zeros::<u16>(rv_alloc).map_err(e)?)
            } else {
                DevRiverStrat::U8(stream.alloc_zeros::<u8>(rv_alloc).map_err(e)?)
            }
        } else if self.river_mode.uses_u16_strat() {
            let mut rv_buf = vec![0u16; rv_alloc];
            let q_slice = q.as_slice();
            for block in &self.rv_active {
                let host = block.host as usize;
                rv_buf[block.device..block.device + block.len]
                    .copy_from_slice(&q_slice[host..host + block.len]);
            }
            DevRiverStrat::U16(stream.clone_htod(&rv_buf).map_err(e)?)
        } else {
            let mut rv_buf = vec![0u8; rv_alloc];
            let nh = self.nh;
            let sc_slice = scale.as_slice();
            let mut fbuf = Vec::new();
            for block in &self.rv_active {
                let ni = block.node as usize;
                let max_v = sc_slice[ni];
                if !(max_v > 0.0) || !max_v.is_finite() {
                    continue;
                }
                let na = solver.spot.tree.nodes[ni].num_children as usize;
                fbuf.resize(block.len, 0.0);
                unsafe {
                    store.read_f32(block.node, block.host, block.len, &mut fbuf);
                }
                for a in 0..na {
                    for i in 0..nh {
                        let v = fbuf[a * nh + i];
                        if v > 0.0 && v.is_finite() {
                            let ratio = (v / max_v).min(1.0);
                            let q8 = (ratio.sqrt() * 255.0).round().clamp(0.0, 255.0) as u8;
                            rv_buf[block.device + a * nh + i] = q8;
                        }
                    }
                }
            }
            DevRiverStrat::U8(stream.clone_htod(&rv_buf).map_err(e)?)
        };
        let ds = stream.clone_htod(scale.as_slice()).map_err(e)?;
        stream.synchronize().map_err(e)?;
        Ok((dq, drv, ds))
    }

    pub(super) fn write_i16_compact(
        &self,
        store: &Store,
        data: &[i16],
        rv_data: &[i8],
        scales: &[f32],
        nh: usize,
    ) {
        let Store::I16 { q, scale } = store else {
            unreachable!("expected Store::I16");
        };
        if !self.compact {
            unsafe { q.slice(0, data.len()) }.copy_from_slice(data);
            unsafe { scale.slice(0, scales.len()) }.copy_from_slice(scales);
            return;
        }
        self.copies.par_iter().for_each(|span| {
            unsafe { q.slice(span.host, span.len) }
                .copy_from_slice(&data[span.device..span.device + span.len]);
        });
        self.active.par_iter().for_each(|block| unsafe {
            scale.write_at(block.node as usize, scales[block.node as usize]);
        });
        if self.river_mode.is_compact() && !self.rv_active.is_empty() {
            self.rv_active.par_iter().for_each(|block| {
                let max_v = scales[block.node as usize];
                let na = block.len / nh;
                let mut fbuf = vec![0.0f32; block.len];
                if max_v > 0.0 && max_v.is_finite() {
                    for a in 0..na {
                        for i in 0..nh {
                            let q8 = rv_data[block.device + a * nh + i];
                            let t = q8 as f32 * (1.0 / 127.0);
                            fbuf[a * nh + i] = t * t.abs() * max_v;
                        }
                    }
                }
                unsafe {
                    store.write_f32(block.node, block.host, block.len, &fbuf);
                }
            });
        }
        self.inactive.par_iter().for_each(|block| unsafe {
            let start = block.initial[0];
            if start == usize::MAX {
                q.slice(block.host, block.len).fill(0);
                scale.write_at(block.node as usize, 0.0);
            } else {
                store.write_f32(
                    block.node,
                    block.host,
                    block.len,
                    &self.initial[0][start..start + block.len],
                );
            }
        });
    }

    pub(super) fn write_u16_compact(
        &self,
        store: &Store,
        data: &[u16],
        rv_u8: &[u8],
        rv_u16: &[u16],
        scales: &[f32],
        nh: usize,
    ) {
        let Store::U16 { q, scale } = store else {
            unreachable!("expected Store::U16");
        };
        if !self.compact {
            unsafe { q.slice(0, data.len()) }.copy_from_slice(data);
            unsafe { scale.slice(0, scales.len()) }.copy_from_slice(scales);
            return;
        }
        self.copies.par_iter().for_each(|span| {
            unsafe { q.slice(span.host, span.len) }
                .copy_from_slice(&data[span.device..span.device + span.len]);
        });
        self.active.par_iter().for_each(|block| unsafe {
            scale.write_at(block.node as usize, scales[block.node as usize]);
        });
        if self.river_mode.is_compact() && !self.rv_active.is_empty() {
            if self.river_mode.uses_u16_strat() {
                self.rv_active.par_iter().for_each(|block| unsafe {
                    q.slice(block.host, block.len)
                        .copy_from_slice(&rv_u16[block.device..block.device + block.len]);
                    scale.write_at(block.node as usize, scales[block.node as usize]);
                });
            } else {
                self.rv_active.par_iter().for_each(|block| {
                    let max_v = scales[block.node as usize];
                    let na = block.len / nh;
                    let mut fbuf = vec![0.0f32; block.len];
                    if max_v > 0.0 && max_v.is_finite() {
                        for a in 0..na {
                            for i in 0..nh {
                                let q8 = rv_u8[block.device + a * nh + i];
                                let t = q8 as f32 * (1.0 / 255.0);
                                fbuf[a * nh + i] = t * t * max_v;
                            }
                        }
                    }
                    unsafe {
                        store.write_f32(block.node, block.host, block.len, &fbuf);
                    }
                });
            }
        }
        self.inactive.par_iter().for_each(|block| unsafe {
            let start = block.initial[1];
            if start == usize::MAX {
                q.slice(block.host, block.len).fill(0);
                scale.write_at(block.node as usize, 0.0);
            } else {
                store.write_f32(
                    block.node,
                    block.host,
                    block.len,
                    &self.initial[1][start..start + block.len],
                );
            }
        });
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
        if !self.compact {
            write_arena(solver, store, p, data);
            return;
        }
        if let Store::F32(buf) = store {
            // Host spans are disjoint, just like parallel CPU CFR arenas.
            self.copies.par_iter().for_each(|span| {
                unsafe { buf.slice(span.host, span.len) }
                    .copy_from_slice(&data[span.device..span.device + span.len]);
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

    fn layout(compact: bool) -> ArenaLayout {
        ArenaLayout {
            compact,
            len: 4,
            nh: 2,
            river_mode: HuRiverMode::Exact16,
            rv_len: 0,
            active: Vec::new(),
            rv_active: Vec::new(),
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
