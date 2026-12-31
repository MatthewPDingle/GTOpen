//! Solves in small numbers ([`RiverMode`]), for spots too big for the card
//! whole in f32: the device keeps the host's 16-bit regrets and strategy sums as
//! they are, fewer bits on the river, and 16-bit reaches. The kernels are in
//! `kernels_q.cu`. A normal solve uses nothing from this file.
//!
//! The buffers of [`GpuSolver`] stay typed f32 and hold the small numbers
//! packed, so everything that only moves them (copies, resets, staging) is
//! the normal solver's. [`SmallLayout`] knows what lies where.
use std::sync::Arc;

use crate::device::driver::{
    CudaContext, CudaFunction, CudaModule, CudaSlice, CudaStream, PushKernelArg,
};
use rayon::prelude::*;

use super::{
    dptr, e,
    plan::{GpuPlan, LevelSpan, RiverMode, SmallPlan},
    DownArgs, GpuSolver, UpArgs,
};
use crate::{cfr::Solver, store::Store, tree::Node};

/// What a solve in small numbers has besides the normal buffers and kernels.
pub(super) struct Small {
    river: RiverMode,
    /// `GpuPlan::small_parts` of both players.
    parts: [[usize; 2]; 2],
    /// The nodes' streets, and the iteration (it seeds the rounding).
    d_node_street: CudaSlice<u8>,
    d_iter: CudaSlice<u32>,
    down_action_i16: CudaFunction,
    down_action_u16: CudaFunction,
    up_action_q: CudaFunction,
    up_action_fold1: CudaFunction,
    up_action_fold2: CudaFunction,
    up_action_eval_u16: CudaFunction,
    fit_apply_i16: CudaFunction,
    restart_strat_u16: CudaFunction,
}

/// Device addresses of the parts of one packed arena.
struct Parts {
    scale: u64,
    q: u64,
    river: u64,
}

impl Small {
    pub(super) fn new(
        module: &Arc<CudaModule>,
        stream: &Arc<CudaStream>,
        plan: &GpuPlan,
        small: &SmallPlan,
    ) -> Result<Self, String> {
        let func = |name: &str| module.load_function(name).map_err(e);
        Ok(Self {
            river: small.river,
            parts: [plan.small_parts(0), plan.small_parts(1)],
            d_node_street: stream.clone_htod(&small.node_street).map_err(e)?,
            d_iter: stream.alloc_zeros(1).map_err(e)?,
            down_action_i16: func("down_action_i16")?,
            down_action_u16: func("down_action_u16")?,
            up_action_q: func("up_action_q")?,
            up_action_fold1: func("up_action_q_fold1")?,
            up_action_fold2: func("up_action_q_fold2")?,
            up_action_eval_u16: func("up_action_eval_u16")?,
            fit_apply_i16: func("fit_apply_i16")?,
            restart_strat_u16: func("restart_strat_u16")?,
        })
    }

    pub(super) fn river(&self) -> RiverMode {
        self.river
    }

    pub(super) fn num_bytes(&self) -> usize {
        self.d_node_street.num_bytes() + self.d_iter.num_bytes()
    }

    pub(super) fn set_iteration(
        &mut self,
        stream: &Arc<CudaStream>,
        iteration: u32,
    ) -> Result<(), String> {
        stream
            .memcpy_htod(&[iteration], &mut self.d_iter)
            .map_err(e)
    }

    /// Parts of player `p`'s arena at device address `arena`.
    fn parts(&self, p: usize, arena: u64) -> Parts {
        let [q, river] = self.parts[p];
        Parts {
            scale: arena,
            q: arena + q as u64 * 4,
            river: arena + river as u64 * 4,
        }
    }
}

/// The small-number kernels, compiled the first time a solve needs them and
/// kept with the shared context (a failure is not kept, as there).
pub(super) fn module(ctx: &Arc<CudaContext>) -> Result<Arc<CudaModule>, String> {
    #[cfg(feature = "rocm")] // as in `shared_context_and_module`
    crate::hip::check::passed(crate::hip::check::Kernels::Small)?;
    static MODULE: std::sync::Mutex<Option<Arc<CudaModule>>> = std::sync::Mutex::new(None);
    let mut slot = MODULE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(module) = slot.as_ref() {
        return Ok(module.clone());
    }
    super::ensure_cuda()?;
    let (major, minor) = ctx.compute_capability().map_err(e)?;
    let arch = Box::leak(format!("compute_{major}{minor}").into_boxed_str());
    let options = crate::device::nvrtc::CompileOptions {
        arch: Some(arch),
        ..Default::default()
    };
    let ptx = crate::device::nvrtc::compile_ptx_with_opts(include_str!("kernels_q.cu"), options);
    let module = ctx.load_module(ptx.map_err(e)?).map_err(e)?;
    *slot = Some(module.clone());
    Ok(module)
}

/// The action-node launches of [`GpuSolver`]'s sweeps, in small numbers.
impl GpuSolver {
    pub(super) fn small_down_action(
        &self,
        small: &Small,
        a: &DownArgs,
        sp: LevelSpan,
    ) -> Result<(), String> {
        let (start, count) = (sp.start as i32, sp.count as i32);
        let [p0, p1] = [0, 1].map(|p| small.parts(p, a.arenas[p]));
        let kernel = if a.sums {
            &small.down_action_u16
        } else {
            &small.down_action_i16
        };
        unsafe {
            self.stream
                .launch_builder(kernel)
                .arg(&self.d_action_nodes)
                .arg(&start)
                .arg(&count)
                .arg(&self.d_node_player)
                .arg(&self.d_node_na)
                .arg(&small.d_node_street)
                .arg(&small.river.kernel_code())
                .arg(&self.d_node_data_off)
                .arg(&self.d_node_children_start)
                .arg(&self.d_children)
                .arg(&self.d_rsrc[0])
                .arg(&self.d_rsrc[1])
                .arg(&p0.q)
                .arg(&p1.q)
                .arg(&p0.river)
                .arg(&p1.river)
                .arg(&a.locks)
                .arg(&self.d_lock_sigma)
                .arg(&a.reach[0])
                .arg(&a.reach[1])
                .arg(&a.nh[0])
                .arg(&a.nh[1])
                .launch(Self::cfg(sp.count, 0))
                .map_err(e)?;
        }
        Ok(())
    }

    /// The CFR update of a level's action nodes, or their evaluation.
    pub(super) fn small_up_action(
        &self,
        small: &Small,
        a: &UpArgs,
        sp: LevelSpan,
    ) -> Result<(), String> {
        let (start, count) = (sp.start as i32, sp.count as i32);
        let (p, pi) = (a.p, a.p as i32);
        let river = small.river.kernel_code();
        let strat = small.parts(p, a.strat);
        let Some(mode) = a.eval else {
            let regrets = small.parts(p, a.regrets);
            unsafe {
                self.stream
                    .launch_builder(&small.up_action_q)
                    .arg(&self.d_action_nodes)
                    .arg(&start)
                    .arg(&count)
                    .arg(&pi)
                    .arg(&self.d_node_player)
                    .arg(&self.d_node_na)
                    .arg(&small.d_node_street)
                    .arg(&river)
                    .arg(&self.d_node_data_off)
                    .arg(&self.d_node_children_start)
                    .arg(&self.d_children)
                    .arg(&regrets.q)
                    .arg(&regrets.scale)
                    .arg(&strat.q)
                    .arg(&strat.scale)
                    .arg(&regrets.river)
                    .arg(&strat.river)
                    .arg(&self.d_rsrc[p])
                    .arg(&a.own_reach)
                    .arg(&a.locks)
                    .arg(&self.d_lock_sigma)
                    .arg(&self.d_cfv_slot)
                    .arg(&self.d_cfv)
                    .arg(&self.d_disc)
                    .arg(&small.d_iter)
                    .arg(&self.nh[p])
                    .arg(&self.nh_max)
                    .launch(Self::cfg(sp.count, 0))
                    .map_err(e)?;
            }
            return Ok(());
        };
        unsafe {
            self.stream
                .launch_builder(&small.up_action_eval_u16)
                .arg(&self.d_action_nodes)
                .arg(&start)
                .arg(&count)
                .arg(&pi)
                .arg(&mode)
                .arg(&self.d_node_player)
                .arg(&self.d_node_na)
                .arg(&small.d_node_street)
                .arg(&river)
                .arg(&self.d_node_data_off)
                .arg(&self.d_node_children_start)
                .arg(&self.d_children)
                .arg(&strat.q)
                .arg(&strat.river)
                .arg(&a.locks)
                .arg(&self.d_lock_sigma)
                .arg(&self.d_cfv_slot)
                .arg(&self.d_cfv)
                .arg(&self.nh[p])
                .arg(&self.nh_max)
                .launch(Self::cfg(sp.count, 0))
                .map_err(e)?;
        }
        Ok(())
    }

    pub(super) fn small_up_action_fold(
        &self,
        small: &Small,
        a: &UpArgs,
        sp: LevelSpan,
    ) -> Result<(), String> {
        let (start, count) = (sp.start as i32, sp.count as i32);
        let (p, pi) = (a.p, a.p as i32);
        let river = small.river.kernel_code();
        let strat = small.parts(p, a.strat);
        let regrets = small.parts(p, a.regrets);
        let shared = 4
            * (self.nh[1 - p] as u32
                + if self.fold_mode == 1 {
                    self.nh[p] as u32
                } else {
                    0
                });
        unsafe {
            self.stream
                .launch_builder(if self.fold_mode == 1 {
                    &small.up_action_fold1
                } else {
                    &small.up_action_fold2
                })
                .arg(&self.d_action_nodes)
                .arg(&start)
                .arg(&count)
                .arg(&pi)
                .arg(&self.d_node_player)
                .arg(&self.d_node_na)
                .arg(&small.d_node_street)
                .arg(&river)
                .arg(&self.d_node_data_off)
                .arg(&self.d_node_children_start)
                .arg(&self.d_children)
                .arg(&regrets.q)
                .arg(&regrets.scale)
                .arg(&strat.q)
                .arg(&strat.scale)
                .arg(&regrets.river)
                .arg(&strat.river)
                .arg(&self.d_rsrc[p])
                .arg(&a.own_reach)
                .arg(&a.locks)
                .arg(&self.d_lock_sigma)
                .arg(&self.d_cfv_slot)
                .arg(&self.d_cfv)
                .arg(&self.d_disc)
                .arg(&small.d_iter)
                .arg(&self.nh[p])
                .arg(&self.nh_max)
                .arg(&self.d_node_twin.slice(p * self.payoff_stride..))
                .arg(&self.d_node_tlose.slice(p * self.payoff_stride..))
                .arg(&self.d_rsrc[1 - p])
                .arg(&a.opp_reach)
                .arg(&self.d_hand_c1[p])
                .arg(&self.d_hand_c2[p])
                .arg(&self.d_fold_card_off[1 - p])
                .arg(&self.d_fold_card_idx[1 - p])
                .arg(&self.d_same[p])
                .arg(&self.nh[1 - p])
                .launch(Self::cfg(sp.count, shared))
                .map_err(e)?;
        }
        Ok(())
    }

    pub(super) fn small_fit_apply(
        &self,
        small: &Small,
        a: &UpArgs,
        sp: LevelSpan,
    ) -> Result<(), String> {
        let (start, count) = (sp.start as i32, sp.count as i32);
        let p = a.p;
        let regrets = small.parts(p, a.regrets);
        unsafe {
            self.stream
                .launch_builder(&small.fit_apply_i16)
                .arg(&self.d_fit_order)
                .arg(&start)
                .arg(&count)
                .arg(&self.d_fit_node)
                .arg(&self.d_fit)
                .arg(&self.d_node_na)
                .arg(&small.d_node_street)
                .arg(&small.river.kernel_code())
                .arg(&self.d_node_data_off)
                .arg(&self.d_node_children_start)
                .arg(&self.d_children)
                .arg(&regrets.q)
                .arg(&regrets.river)
                .arg(&self.d_rsrc[p])
                .arg(&a.own_reach)
                .arg(&self.d_cfv_slot)
                .arg(&self.d_cfv)
                .arg(&self.nh[p])
                .arg(&self.nh_max)
                .launch(Self::cfg(sp.count, 0))
                .map_err(e)?;
        }
        Ok(())
    }

    /// Player `p`'s strategy sums times `keep` (`restart_strat`).
    pub(super) fn small_restart_strat(
        &self,
        small: &Small,
        p: usize,
        keep: f32,
    ) -> Result<(), String> {
        let (count, pi) = (self.d_action_nodes.len() as i32, p as i32);
        let strat = small.parts(p, dptr(&self.d_strat[p], &self.stream));
        unsafe {
            self.stream
                .launch_builder(&small.restart_strat_u16)
                .arg(&self.d_action_nodes)
                .arg(&count)
                .arg(&pi)
                .arg(&self.d_node_player)
                .arg(&self.d_node_na)
                .arg(&small.d_node_street)
                .arg(&small.river.kernel_code())
                .arg(&self.d_node_data_off)
                .arg(&self.d_lock_off)
                .arg(&strat.q)
                .arg(&strat.river)
                .arg(&strat.scale)
                .arg(&self.nh[p])
                .arg(&keep)
                .launch(Self::cfg((count.max(1) as u32).min(65_535), 0))
                .map_err(e)?;
        }
        Ok(())
    }
}

/// An action node's numbers in the host store and in their part of the
/// packed arena.
struct Block {
    node: u32,
    host: usize,
    device: usize,
    len: usize,
}

/// Where one player's numbers lie in his packed arenas (`GpuPlan::small_parts`).
/// Nodes the solve never visits (suit twins of others) are not packed, and
/// their host numbers stay as they are.
pub(super) struct SmallLayout {
    river: RiverMode,
    /// f32 words before the 16-bit part and before the river part.
    parts: [usize; 2],
    /// f32 words of the regrets and of the strategy sums.
    words: [usize; 2],
    /// Nodes in the 16-bit part and in the river part.
    sixteen: Vec<Block>,
    rivers: Vec<Block>,
}

impl SmallLayout {
    pub(super) fn new(solver: &Solver, plan: &GpuPlan, small: &SmallPlan, p: usize) -> Self {
        let nh = solver.spot.hands[p].len();
        let (mut sixteen, mut rivers) = (Vec::new(), Vec::new());
        for (i, node) in solver.spot.tree.nodes.iter().enumerate() {
            let device = plan.node_data_off[i];
            if !node.has_data() || node.player as usize != p || device == u64::MAX {
                continue;
            }
            let block = Block {
                node: i as u32,
                host: node.data_offset as usize,
                device: device as usize,
                len: node.num_children as usize * nh,
            };
            if small.river.is_compact() && node.street >= 2 {
                rivers.push(block);
            } else {
                sixteen.push(block);
            }
        }
        Self {
            river: small.river,
            parts: plan.small_parts(p),
            words: [plan.arena_words(p, 0), plan.arena_words(p, 1)],
            sixteen,
            rivers,
        }
    }

    pub(super) fn words(&self, which: usize) -> usize {
        self.words[which]
    }

    /// Packs a compressed store into the first `words(which)` words of `out`.
    pub(super) fn pack(&self, store: &Store, which: usize, out: &mut [f32]) -> Result<(), String> {
        let (host, scale) = numbers(store)?;
        let out = &mut out[..self.words[which]];
        out.fill(0.0);
        let (scales, rest) = out.split_at_mut(self.parts[0]);
        scales.copy_from_slice(scale);
        let (q, river) = rest.split_at_mut(self.parts[1] - self.parts[0]);
        let q = Shared::of(raw_mut::<u16>(q));
        self.sixteen.par_iter().for_each(|b| {
            // SAFETY: blocks do not overlap.
            unsafe { q.block(b.device, b.len) }.copy_from_slice(&host[b.host..b.host + b.len]);
        });
        let width = self.river.river_bytes(which);
        let river = Shared::of(raw_mut::<u8>(river));
        self.rivers.par_iter().for_each(|b| {
            // SAFETY: as above.
            let to = unsafe { river.block(b.device * width, b.len * width) };
            let from = &host[b.host..b.host + b.len];
            self.river.encode(from, which, to);
        });
        Ok(())
    }

    /// Writes a packed arena back into its host store.
    pub(super) fn unpack(&self, store: &Store, which: usize, data: &[f32]) {
        let (scales, rest) = data.split_at(self.parts[0]);
        let (q, river) = rest.split_at(self.parts[1] - self.parts[0]);
        let (q, river) = (raw::<u16>(q), raw::<u8>(river));
        let width = self.river.river_bytes(which);
        // SAFETY (both loops): nothing else uses the host arenas while they
        // are copied back, and blocks do not overlap.
        self.sixteen.par_iter().for_each(|b| unsafe {
            numbers_mut(store, b.host, b.len).copy_from_slice(&q[b.device..b.device + b.len]);
            set_scale(store, b.node as usize, scales[b.node as usize]);
        });
        self.rivers.par_iter().for_each(|b| unsafe {
            let from = &river[b.device * width..(b.device + b.len) * width];
            let to = numbers_mut(store, b.host, b.len);
            self.river.decode(from, which, to);
            set_scale(store, b.node as usize, scales[b.node as usize]);
        });
    }

    /// One action node of an arena on the device: `at` its device offset.
    fn node(&self, which: usize, node: &Node, at: usize, len: usize) -> NodeSpan {
        let river = self.river.is_compact() && node.street >= 2;
        let width = if river {
            self.river.river_bytes(which)
        } else {
            2
        };
        let start = self.parts[river as usize] * 4 + at * width;
        let end = start + len * width;
        NodeSpan {
            river,
            words: start / 4..end.div_ceil(4),
            bytes: start % 4..start % 4 + len * width,
        }
    }

    /// [`SmallLayout::unpack`] of action node `n` alone, from the device.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn download_node(
        &self,
        stream: &Arc<CudaStream>,
        arena: &CudaSlice<f32>,
        store: &Store,
        which: usize,
        (n, node): (u32, &Node),
        at: usize,
        len: usize,
    ) -> Result<(), String> {
        let span = self.node(which, node, at, len);
        let n = n as usize;
        let scale = stream.clone_dtoh(&arena.slice(n..n + 1)).map_err(e)?;
        let words = stream.clone_dtoh(&arena.slice(span.words)).map_err(e)?;
        let from = &raw::<u8>(&words)[span.bytes];
        // SAFETY: as in `unpack`.
        let to = unsafe { numbers_mut(store, node.data_offset as usize, len) };
        if span.river {
            self.river.decode(from, which, to);
        } else {
            for (to, q) in to.iter_mut().zip(from.chunks_exact(2)) {
                *to = u16::from_ne_bytes([q[0], q[1]]);
            }
        }
        // SAFETY: as in `unpack`.
        unsafe { set_scale(store, n, scale[0]) };
        Ok(())
    }

    /// Zeroes action node `n` on the device.
    pub(super) fn clear_node(
        &self,
        stream: &Arc<CudaStream>,
        arena: &mut CudaSlice<f32>,
        which: usize,
        (n, node): (u32, &Node),
        at: usize,
        len: usize,
    ) -> Result<(), String> {
        let span = self.node(which, node, at, len);
        let n = n as usize;
        let mut scale = arena.slice_mut(n..n + 1);
        stream.memset_zeros(&mut scale).map_err(e)?;
        // a word at either end can belong to a neighbour too
        let mut view = arena.slice_mut(span.words);
        let mut words = stream.clone_dtoh(&view).map_err(e)?;
        raw_mut::<u8>(&mut words)[span.bytes].fill(0);
        stream.memcpy_htod(&words, &mut view).map_err(e)?;
        stream.synchronize().map_err(e)
    }
}

struct NodeSpan {
    river: bool,
    /// The words of the arena that hold the node, and its bytes in them.
    words: std::ops::Range<usize>,
    bytes: std::ops::Range<usize>,
}

/// Plain numbers that any bits make and that f32's alignment suits.
trait Raw: Copy + Send + Sync {}
impl Raw for u8 {}
impl Raw for u16 {}

/// f32 words as the small numbers packed in them.
fn raw<T: Raw>(words: &[f32]) -> &[T] {
    let len = std::mem::size_of_val(words) / std::mem::size_of::<T>();
    // SAFETY: see `Raw`.
    unsafe { std::slice::from_raw_parts(words.as_ptr().cast(), len) }
}

fn raw_mut<T: Raw>(words: &mut [f32]) -> &mut [T] {
    let len = std::mem::size_of_val(words) / std::mem::size_of::<T>();
    // SAFETY: see `Raw`.
    unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr().cast(), len) }
}

/// A buffer that many threads fill at once, each its own blocks.
struct Shared<T>(*mut T, usize);

// SAFETY: only `block` reads the pointer, and its callers hand every thread
// blocks no other thread touches.
unsafe impl<T: Raw> Sync for Shared<T> {}

impl<T: Raw> Shared<T> {
    fn of(data: &mut [T]) -> Self {
        Self(data.as_mut_ptr(), data.len())
    }

    /// # Safety
    /// No other reference to the range may be live.
    #[allow(clippy::mut_from_ref)]
    unsafe fn block(&self, off: usize, len: usize) -> &mut [T] {
        assert!(off.checked_add(len).is_some_and(|end| end <= self.1));
        std::slice::from_raw_parts_mut(self.0.add(off), len)
    }
}

/// A compressed store's numbers (as raw bits) and scales.
pub(crate) fn numbers(store: &Store) -> Result<(&[u16], &[f32]), String> {
    match store {
        Store::I16 { q, scale } => {
            let q = q.as_slice();
            // SAFETY: i16 and u16 have the same layout.
            let bits = unsafe { std::slice::from_raw_parts(q.as_ptr().cast(), q.len()) };
            Ok((bits, scale.as_slice()))
        }
        Store::U16 { q, scale } => Ok((q.as_slice(), scale.as_slice())),
        Store::F32(_) => Err("small-number GPU arenas need a compressed host store".into()),
    }
}

/// # Safety
/// The range must be in bounds and no other reference to it may be live.
#[allow(clippy::mut_from_ref)]
unsafe fn numbers_mut(store: &Store, at: usize, len: usize) -> &mut [u16] {
    match store {
        Store::I16 { q, .. } => {
            let q = q.slice(at as u64, len);
            std::slice::from_raw_parts_mut(q.as_mut_ptr().cast(), len)
        }
        Store::U16 { q, .. } => q.slice(at as u64, len),
        Store::F32(_) => unreachable!("small numbers come from a compressed store"),
    }
}

/// # Safety
/// `node` must be in bounds and no other reference to its scale may be live.
unsafe fn set_scale(store: &Store, node: usize, v: f32) {
    match store {
        Store::I16 { scale, .. } | Store::U16 { scale, .. } => scale.write_at(node, v),
        Store::F32(_) => unreachable!("small numbers come from a compressed store"),
    }
}

/// A compressed store's numbers, as raw bits.
pub(crate) fn numbers_of(store: &mut Store) -> &mut [u16] {
    let len = match store {
        Store::I16 { q, .. } => q.as_slice().len(),
        Store::U16 { q, .. } => q.as_slice().len(),
        Store::F32(_) => 0,
    };
    if len == 0 {
        return &mut [];
    }
    // SAFETY: the whole store is borrowed for as long as its numbers.
    unsafe { numbers_mut(store, 0, len) }
}

/// The river's numbers between the host's 16-bit fractions of a node's scale
/// and their form on the card (`which` 0: regrets, 1: strategy sums).
impl RiverMode {
    pub(crate) fn encode(self, from: &[u16], which: usize, to: &mut [u8]) {
        if self.river_bytes(which) == 2 {
            for (to, q) in to.chunks_exact_mut(2).zip(from) {
                to.copy_from_slice(&q.to_ne_bytes());
            }
        } else if which == 0 {
            for (to, &q) in to.iter_mut().zip(from) {
                *to = i8_of(q as i16) as u8;
            }
        } else {
            for (to, &q) in to.iter_mut().zip(from) {
                *to = u8_of(q);
            }
        }
    }

    pub(crate) fn decode(self, from: &[u8], which: usize, to: &mut [u16]) {
        static CODES: std::sync::LazyLock<[[u16; 256]; 2]> = std::sync::LazyLock::new(|| {
            let all = |f: fn(u8) -> u16| std::array::from_fn(|code| f(code as u8));
            [all(|code| i16_of(code as i8) as u16), all(u16_of)]
        });
        if self.river_bytes(which) == 2 {
            for (to, q) in to.iter_mut().zip(from.chunks_exact(2)) {
                *to = u16::from_ne_bytes([q[0], q[1]]);
            }
        } else {
            let codes = &CODES[which];
            for (to, &q) in to.iter_mut().zip(from) {
                *to = codes[q as usize];
            }
        }
    }
}

// The river's square-root codes (`decode_i8_sqrt` in kernels_q.cu) and the
// host's 16-bit fractions of the same scale: a node's largest number is the
// largest code of both, so its scale never changes.
fn i8_of(q: i16) -> i8 {
    let code = ((q.unsigned_abs() as f32 / 32767.0).sqrt() * 127.0).round() as i8;
    if q < 0 {
        -code
    } else {
        code
    }
}

fn i16_of(code: i8) -> i16 {
    let t = code as f32 / 127.0;
    (t * t.abs() * 32767.0).round() as i16
}

fn u8_of(q: u16) -> u8 {
    ((q as f32 / 65535.0).sqrt() * 255.0).round() as u8
}

fn u16_of(code: u8) -> u16 {
    let t = code as f32 / 255.0;
    (t * t * 65535.0).round() as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::{Spot, SpotConfig},
        gpu::plan::PlanOptions,
        store::Storage,
        tree::{parse_sizes, StreetSizing, TreeConfig},
    };

    #[test]
    fn river_codes_survive_the_host_and_keep_the_largest_number() {
        for code in -127..=127i8 {
            assert_eq!(i8_of(i16_of(code)), code);
        }
        for code in 0..=255u8 {
            assert_eq!(u8_of(u16_of(code)), code);
        }
        assert_eq!((i16_of(127), i16_of(-127), i16_of(0)), (32767, -32767, 0));
        assert_eq!((u16_of(255), u16_of(0)), (65535, 0));
        for q in (-32767..=32767i32).step_by(7) {
            // the nearest code: no further off than its neighbours
            let code = i8_of(q as i16);
            let (x, c) = (q as f32 / 32767.0, code.unsigned_abs() as f32);
            let step = |c: f32| (c.max(0.0) / 127.0).powi(2);
            assert!(x.abs() >= step(c - 1.0) && x.abs() <= step(c + 1.0));
            assert!(code == 0 || (q > 0) == (code > 0), "{q} became {code}");
        }
    }

    fn flop(board: &str) -> Solver {
        let sizing = || StreetSizing {
            bet: parse_sizes("50").unwrap(),
            raise: parse_sizes("a").unwrap(),
            donk: vec![],
        };
        let config = SpotConfig {
            board: board.into(),
            range_oop: "AA,KK,QQ,AKs,JTs".into(),
            range_ip: "QQ,TT,77,AQs,KQs".into(),
            tree: TreeConfig {
                starting_pot: 10.0,
                effective_stack: 25.0,
                oop: [sizing(), sizing(), sizing()],
                ip: [sizing(), sizing(), sizing()],
                ..Default::default()
            },
        };
        let spot = Arc::new(Spot::new(config).unwrap());
        Solver::with_storage(spot, Storage::Compressed)
    }

    /// A host solve packed for the card and unpacked again: the flop, the turn
    /// and the scales as they were, the river to the nearest code (exactly,
    /// the second time round), and nothing written outside the swept nodes.
    #[test]
    fn packed_arenas_give_the_host_back() {
        for (board, iso) in [("KsQs2d", true), ("Ks7h2d", false)] {
            let mut solver = flop(board);
            solver.use_isomorphism = iso;
            for _ in 0..6 {
                solver.iterate();
            }
            for river in RiverMode::ALL {
                let options = PlanOptions {
                    terminal_scratch: true,
                    small: Some(river),
                    ..Default::default()
                };
                let plan = GpuPlan::build_with(&solver.spot, iso, &options);
                let small = plan.small.as_ref().unwrap();
                for p in 0..2 {
                    let layout = SmallLayout::new(&solver, &plan, small, p);
                    let stores = [&solver.regrets[p], &solver.strat[p]];
                    for (which, store) in stores.into_iter().enumerate() {
                        let mut packed = vec![0f32; layout.words(which)];
                        layout.pack(store, which, &mut packed).unwrap();
                        let back = flop(board);
                        let to = [&back.regrets[p], &back.strat[p]][which];
                        layout.unpack(to, which, &packed);
                        let mut again = vec![0f32; layout.words(which)];
                        layout.pack(to, which, &mut again).unwrap();
                        let bits = |x: &[f32]| x.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
                        let swept = |n: usize| plan.node_data_off[n] != u64::MAX;
                        let ((a, sa), (b, sb)) = (numbers(store).unwrap(), numbers(to).unwrap());
                        let nh = solver.spot.hands[p].len();
                        let mut entries = 0;
                        for (n, node) in solver.spot.tree.nodes.iter().enumerate() {
                            if !node.has_data() || node.player as usize != p {
                                continue;
                            }
                            let at = node.data_offset as usize;
                            let range = at..at + node.num_children as usize * nh;
                            let (a, b) = (&a[range.clone()], &b[range]);
                            if !swept(n) {
                                assert!(b.iter().all(|&q| q == 0) && sb[n] == 0.0);
                                continue;
                            }
                            entries += a.len();
                            assert_eq!(sa[n], sb[n]);
                            let coarse = river.is_compact() && node.street >= 2;
                            if !coarse || river.river_bytes(which) == 2 {
                                assert_eq!(a, b);
                                continue;
                            }
                            for (&a, &b) in a.iter().zip(b) {
                                let same = match which {
                                    0 => i8_of(a as i16) == i8_of(b as i16),
                                    _ => u8_of(a) == u8_of(b),
                                };
                                assert!(same, "{a} became {b}");
                            }
                        }
                        assert!(entries > 0);
                        // an untouched node's scale stays behind in the arena
                        assert_eq!(
                            bits(&packed[plan.num_nodes..]),
                            bits(&again[plan.num_nodes..])
                        );
                    }
                }
            }
        }
    }
}
