//! Exact four-player CFR on the graphics card. Keep the CPU arena format,
//! including the original offsets for skipped suit twins. Only the work lists,
//! reaches read at chance and CFV rows use the reduced tree. The CPU solver is
//! the point of exchange for Browse, save/load, editing locks and switching
//! engines. Written for CUDA. An AMD card runs the same code (`crate::device`).

mod plan;
#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    ops::Range,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
};

pub use super::layout::{gpu_bytes, solver_gpu_bytes};
use super::{
    layout::{share_pairs, Item, Layout, Offsets, GROUP_HANDS, PIVOTS, PIVOT_HANDS},
    Mw4Progress, Mw4Solver, Mw4Spot, NP,
};
use crate::{
    cfr::Discounts,
    device::{
        self,
        driver::{
            CudaContext, CudaFunction, CudaModule, CudaSlice, CudaStream, DeviceRepr, LaunchConfig,
            PushKernelArg,
        },
        nvrtc::Ptx,
    },
    store::Store,
    Algorithm, Storage,
};
use plan::Plan;

fn cuda(err: impl std::fmt::Debug) -> String {
    eprintln!("four-player GPU error: {err:?}");
    if device::is_amd() {
        return crate::gpu::e(err); // (in words, with what to do)
    }
    "The NVIDIA graphics card reported an error.".into()
}

fn device() -> Result<Arc<CudaContext>, String> {
    if std::env::var("SOLVER_GPU").as_deref() == Ok("0") {
        return Err("GPU solving is disabled (SOLVER_GPU=0)".into());
    }
    if let Some(why) = device::four_refused() {
        return Err(why);
    }
    static DEVICE: OnceLock<Arc<CudaContext>> = OnceLock::new();
    if let Some(ctx) = DEVICE.get() {
        return Ok(ctx.clone());
    }
    let ctx = match device::is_amd() {
        true => crate::gpu::shared_context()?,
        #[cfg(feature = "gpu")]
        false => nvidia()?,
        #[cfg(not(feature = "gpu"))]
        false => unreachable!("built for AMD cards alone"),
    };
    Ok(DEVICE
        .get_or_init(|| {
            // SAFETY: every solve has its own allocation. All launches, copies
            // and frees of that allocation use the same stream, including STOP.
            unsafe { ctx.disable_event_tracking() };
            ctx
        })
        .clone())
}

// Device ordinals are relative to CUDA_VISIBLE_DEVICES. The base repository
// exposes a WDDM-aware query per context, but no shared device selector.
#[cfg(feature = "gpu")]
fn nvidia() -> Result<Arc<CudaContext>, String> {
    crate::gpu::ensure_cuda()?;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: check dynamic loading before cudarc tries to call the driver.
        if !unsafe { cudarc::driver::sys::is_culib_present() } {
            return Err("The NVIDIA driver is not installed.".to_string());
        }
        let count = cudarc::driver::CudaContext::device_count().map_err(|err| {
            eprintln!("four-player GPU probe failed: {err:?}");
            "Could not find a usable NVIDIA graphics card.".to_string()
        })?;
        (0..count)
            .filter_map(|ordinal| CudaContext::new(ordinal as usize).ok())
            .max_by_key(|ctx| device::memory(ctx).map(|v| v.0))
            .ok_or_else(|| "No NVIDIA graphics card is available.".to_string())
    }))
    .map_err(|_| "The NVIDIA driver could not be started.".to_string())?
}

/// Free and total bytes of the card.
fn memory(ctx: &CudaContext) -> Option<(u64, u64)> {
    let (free, total) = device::memory(ctx)?;
    // (to AMD's driver on Windows what other programs hold is free too)
    Some((free.min(device::left_now().unwrap_or(u64::MAX)), total))
}

fn limit(name: &str, unit: f64) -> Result<u64, String> {
    let Ok(value) = std::env::var(name) else {
        return Ok(u64::MAX);
    };
    value
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite() && *x >= 0.)
        .map(|x| (x * unit) as u64)
        .ok_or_else(|| format!("{name} must be a nonnegative memory limit"))
}

/// Manual caps may lower the physical budget, never raise it. Keep 512 MiB
/// for driver allocations, code and changes in other processes' footprints.
pub fn vram_budget_bytes() -> Result<u64, String> {
    let ctx = device()?;
    let (free, _) = memory(&ctx).ok_or("Could not read free graphics memory.")?;
    Ok(free
        .saturating_sub(512 << 20)
        .min(limit("SOLVER_GPU_MEM_GB", 1e9)?)
        .min(limit("SOLVER_GPU_MEM_MB", 1e6)?))
}

/// Static upper bound from total card memory and manual caps, without failing
/// on temporary GPU memory held by background or stopping solves (`#326`).
pub fn vram_static_limit_bytes() -> Result<u64, String> {
    let ctx = device()?;
    let (_, total) = memory(&ctx).ok_or("Could not read graphics memory.")?;
    Ok(total
        .saturating_sub(512 << 20)
        .min(limit("SOLVER_GPU_MEM_GB", 1e9)?)
        .min(limit("SOLVER_GPU_MEM_MB", 1e6)?))
}

fn check_budget(need: u64, budget: u64) -> Result<(), String> {
    if need > budget {
        // A lock may move the spot just a few bytes over the limit.
        // Rounded MB would give the same number on both sides.
        let size = |bytes| {
            if need - budget < 1_000 {
                format!("{bytes} bytes")
            } else {
                format!("{:.3} MB", bytes as f64 / 1e6)
            }
        };
        return Err(format!(
            "Four players need {} of GPU memory. The GPU memory limit allows {}.",
            size(need),
            size(budget)
        ));
    }
    Ok(())
}

pub(crate) const KERNELS: &str = include_str!("kernels.cu");
pub(crate) const NOT_MEASURED: &str = "The GPU could not measure these ranges. Try the CPU.";

// device() retains a single selected context for the process. Auto must
// be able to check readiness without waiting on the compiler's mutex.
static READY: AtomicBool = AtomicBool::new(false);
static WARM_FAILED: AtomicBool = AtomicBool::new(false);

/// A short Auto solve can start immediately on the processor while the
/// first program is loading. A large multi-street tree waits for the card
/// rather than giving up minutes on the processor. A forced GPU solve may
/// retry a failed load.
pub fn auto_cpu_reason(large_tree: bool) -> Option<&'static str> {
    if READY.load(Ordering::Acquire) && device::four_checked() {
        None
    } else if WARM_FAILED.load(Ordering::Acquire) {
        Some("Using the CPU. The four-player GPU program could not be loaded.")
    } else if large_tree {
        None
    } else {
        Some("Using the CPU while the GPU gets ready.")
    }
}

// The packaged PTX is indexed by the exact source and device family.
// Extra compiler flags (even --fmad=false) would bypass the lookup.
fn module(ctx: &Arc<CudaContext>) -> Result<Arc<CudaModule>, String> {
    use crate::device::nvrtc::{compile_ptx_with_opts, CompileOptions};
    struct Program {
        arch: OnceLock<&'static str>,
        ptx: Option<Ptx>,
        module: Option<Arc<CudaModule>>,
    }
    // (one: device() stays with the card it took)
    static PROGRAM: Mutex<Program> = Mutex::new(Program {
        arch: OnceLock::new(),
        ptx: None,
        module: None,
    });
    let mut program = PROGRAM.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = &program.module {
        return Ok(m.clone());
    }
    ctx.bind_to_thread().map_err(cuda)?;
    // Cache successes only. A failed driver load can retry the same PTX.
    if program.ptx.is_none() {
        let (major, minor) = ctx.compute_capability().map_err(cuda)?;
        // cudarc wants a static architecture name.
        let arch = program
            .arch
            .get_or_init(|| Box::leak(format!("compute_{major}{minor}").into_boxed_str()));
        let opts = CompileOptions {
            arch: Some(arch),
            ..Default::default()
        };
        program.ptx = Some(compile_ptx_with_opts(KERNELS, opts).map_err(cuda)?);
    }
    let m = ctx
        .load_module(program.ptx.as_ref().unwrap().clone())
        .map_err(cuda)?;
    program.module = Some(m.clone());
    READY.store(true, Ordering::Release);
    Ok(m)
}

/// The card and its program. An AMD card shows first that it computes what the
/// processor does.
fn ready() -> Result<(Arc<CudaContext>, Arc<CudaModule>), String> {
    #[cfg(feature = "rocm")]
    crate::hip::check::passed(crate::hip::check::Kernels::Four)?;
    let ctx = device()?;
    let module = module(&ctx)?;
    Ok((ctx, module))
}

/// Start the source compiler or the driver's first PTX load during Setup.
/// Don't allocate a solve, block the page, or make a failed warm-up final.
pub fn warm_up() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let thread = std::thread::Builder::new()
            .name("four-player card setup".into())
            .spawn(|| {
                if ready().is_err() {
                    WARM_FAILED.store(true, Ordering::Release);
                }
            });
        if thread.is_err() {
            WARM_FAILED.store(true, Ordering::Release);
        }
    });
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Params {
    at: Offsets,
    nh: [u32; NP],
    base: [u32; NP],
    total: u32,
    stride: u32,
    iso: u32,
    compressed: u32,
    predictive: u32,
    cash: u32,
    chip_unit: f32,
    cross: u32,
}

impl Params {
    fn threads(&self) -> u32 {
        self.stride.next_multiple_of(32).min(128)
    }
}

#[derive(Clone, Copy, Default)]
#[repr(C)]
struct Step {
    p: u32,
    mode: u32,
    hand: u32,
    // Payout partials per job or hands per cash repair block.
    pivots: u32,
    pos: f32,
    neg: f32,
    strat: f32,
}

// SAFETY: C layout of numeric fields only, shared with kernels.cu.
unsafe impl DeviceRepr for Params {}
unsafe impl DeviceRepr for Step {}
unsafe impl DeviceRepr for Item {}
const _: () =
    assert!(size_of::<Params>() == 280 && size_of::<Step>() == 28 && size_of::<Item>() == 64);

struct Memory {
    stream: Arc<CudaStream>,
    data: CudaSlice<u64>,
}

impl Memory {
    // The CUDA slice covers the whole solve. A bounds check on the slice
    // alone would let one table overwrite the next. Check the planned
    // region including its padding, also for tables omitted at this width.
    fn table<T: DeviceRepr>(&mut self, region: Range<u64>, values: &[T]) -> Result<(), String> {
        let bytes = (size_of_val(values) as u64).next_multiple_of(8);
        if !region.start.is_multiple_of(8)
            || region.start.checked_add(bytes) != Some(region.end)
            || region.end > self.data.len() as u64 * 8
        {
            return Err("four-player table disagrees with its GPU memory estimate".into());
        }
        self.put(region.start, values)
    }

    // A row of floats can start halfway through a u64. Transfers here
    // must use the aligned table base. Never round an offset down.
    fn word<T>(&self, offset: u64, values: &[T]) -> Result<usize, String> {
        if !offset.is_multiple_of(8)
            || align_of::<T>() > 8
            || offset
                .checked_add(size_of_val(values) as u64)
                .is_none_or(|end| end > self.data.len() as u64 * 8)
        {
            return Err("invalid four-player GPU transfer range".into());
        }
        Ok((offset / 8) as usize)
    }

    fn put<T: DeviceRepr>(&mut self, offset: u64, values: &[T]) -> Result<(), String> {
        if values.is_empty() {
            return Ok(());
        }
        let word = self.word(offset, values)?;
        let mut tail = self.data.slice_mut(word..);
        // SAFETY: each region starts on an eight-byte boundary. Layout only
        // stores plain data of alignment <= 8. cudarc checks the slice size.
        let mut to =
            unsafe { tail.transmute_mut::<T>(values.len()) }.ok_or("invalid GPU upload size")?;
        self.stream.memcpy_htod(values, &mut to).map_err(cuda)
    }

    fn get<T: DeviceRepr>(&self, offset: u64, values: &mut [T]) -> Result<(), String> {
        if values.is_empty() {
            return Ok(());
        }
        let tail = self.data.slice(self.word(offset, values)?..);
        // SAFETY: only reading back numerical arrays at their original offsets.
        let from =
            unsafe { tail.transmute::<T>(values.len()) }.ok_or("invalid GPU download size")?;
        self.stream.memcpy_dtoh(&from, values).map_err(cuda)
    }

    fn upload(&mut self, data: u64, scales: u64, store: &Store) -> Result<(), String> {
        match store {
            Store::F32(v) => self.put(data, v.as_slice()),
            Store::I16 { q, scale } => {
                self.put(data, q.as_slice())?;
                self.put(scales, scale.as_slice())
            }
            Store::U16 { q, scale } => {
                self.put(data, q.as_slice())?;
                self.put(scales, scale.as_slice())
            }
        }
    }

    fn download(&self, data: u64, scales: u64, store: &mut Store) -> Result<(), String> {
        match store {
            Store::F32(v) => self.get(data, v.as_mut_slice()),
            Store::I16 { q, scale } => {
                self.get(data, q.as_mut_slice())?;
                self.get(scales, scale.as_mut_slice())
            }
            Store::U16 { q, scale } => {
                self.get(data, q.as_mut_slice())?;
                self.get(scales, scale.as_mut_slice())
            }
        }
    }
}

// Three weight vectors, 156 incidence sums, two words per sorted
// pivot (or a mass vector) and a hand-index list. After the three
// flop cards at most C(49, 2) hands remain, even on a full range.
// Allow 19 KiB for the fixed tables on top of the dynamic storage.
const MAX_HANDS: u32 = 49 * 48 / 2;
const _: () = assert!(pair_scratch(MAX_HANDS) + 19 * 1024 <= 48 * 1024);
const fn pair_scratch(stride: u32) -> u32 {
    4 * (6 * stride + 3 * 52)
}

// Root weights originate as f32. The largest scaled weight lies in
// [1024, 2048). Even a full-deck triple fits below 2^66 before pricing.
fn reach_factor(row: &[f64]) -> f64 {
    let peak = row.iter().copied().fold(0., f64::max);
    if peak == 0. {
        return 1.;
    }
    let exponent = (peak.to_bits() >> 52) as i32 - 1023;
    2f64.powi((10 - exponent).min(1023))
}

/// A resident four-player solve. Every launch and transfer uses one stream.
pub struct Mw4GpuSolver {
    spot: Arc<Mw4Spot>,
    algo: Algorithm,
    storage: Storage,
    iso: bool,
    locks: HashMap<u32, Vec<f32>>,
    iteration: u32,
    has_prediction: bool,
    chip_unit: f64,
    mass_scale: [f64; NP],
    params: Params,
    levels: Vec<Range<u32>>,
    jobs: [[Range<u32>; plan::LISTS]; NP],
    mem: Memory,
    down: CudaFunction,
    up: CudaFunction,
    chips: CudaFunction,
    chip_threads: u32,
    pairs: CudaFunction,
    use_pairs: bool,
    ranked: CudaFunction,
    floor: CudaFunction,
    share_ranks: [bool; NP],
    groups: [u32; NP],
    repair: CudaFunction,
    prizes: CudaFunction,
    winners: CudaFunction,
    #[cfg(test)]
    nodes: Vec<Item>,
    #[cfg(test)]
    origins: Vec<(usize, usize)>,
}

impl Mw4GpuSolver {
    pub fn from_solver(s: &Mw4Solver) -> Result<Self, String> {
        Self::with_budget(s, s.algo, u64::MAX)
    }

    /// Check the requested algorithm before changing the live CPU solve.
    /// A caller's additional limit cannot bypass the hardware/owner caps.
    pub fn with_budget(s: &Mw4Solver, algo: Algorithm, cap: u64) -> Result<Self, String> {
        let layout = Layout::of(s, algo);
        check_budget(layout.bytes, cap)?;
        check_budget(layout.bytes, vram_budget_bytes()?)?;
        let (ctx, module) = ready()?;
        ctx.bind_to_thread().map_err(cuda)?;
        let func = |name| module.load_function(name).map_err(cuda);
        let down = func("mw4_down")?;
        let up = func("mw4_up")?;
        let at = layout.at;
        let nh = s.spot.hands.each_ref().map(|h| h.len() as u32);
        let stride = *nh.iter().max().unwrap();
        debug_assert!(stride <= MAX_HANDS);
        let chips = func(if stride <= 32 {
            "mw4_short_chips"
        } else {
            "mw4_chips"
        })?;
        let pairs = func("mw4_pairs")?;
        let repair = func("mw4_repair")?;
        let ranked = func("mw4_ranked")?;
        let winners = func(if stride as usize <= PIVOT_HANDS {
            "mw4_pivots"
        } else {
            "mw4_winners"
        })?;
        let prizes = func(match stride {
            ..=32 => "mw4_prizes32",
            33..=64 => "mw4_prizes64",
            _ => "mw4_prizes",
        })?;
        let mut total = 0;
        let base = nh.map(|n| {
            let b = total;
            total += n;
            b
        });
        // A common power of two per seat keeps even an all-subnormal
        // range in play. Each CFV contains exactly the three opponents'
        // factors. Cancel them in the root normalizer and regret divisor.
        // Store all seats together: a seat can start on an odd float.
        let factors = s.spot.weights.each_ref().map(|w| reach_factor(w));
        let mass_scale = std::array::from_fn(|p| {
            (0..NP)
                .filter(|&q| q != p)
                .map(|q| factors[q])
                .product::<f64>()
        });
        let mut weights = Vec::with_capacity(total as usize);
        let mut inv_mass = Vec::with_capacity(total as usize);
        for p in 0..NP {
            for &w in &s.spot.weights[p] {
                let scaled = (w * factors[p]) as f32;
                if !scaled.is_finite() || (w > 0. && scaled == 0.) {
                    return Err("The weights in these ranges are too far apart for the GPU. Use the CPU for this spot.".into());
                }
                weights.push(scaled);
            }
            for &inv in &s.spot.inv_mass[p] {
                let scaled = (inv / mass_scale[p]) as f32;
                if !scaled.is_finite() || (inv > 0. && scaled == 0.) {
                    return Err("These ranges have extremely small compatible weights. Use the CPU for this spot.".into());
                }
                inv_mass.push(scaled);
            }
        }
        let plan = Plan::new(s, &layout, base, total)?;
        let params = Params {
            at,
            nh,
            base,
            total,
            stride,
            iso: (s.uses_isomorphism() && s.spot.group.len() > 1).into(),
            compressed: (s.storage == Storage::Compressed).into(),
            predictive: (algo == Algorithm::PcfrPlus).into(),
            cash: s.spot.config.tree.icm.is_none().into(),
            chip_unit: plan.chip_unit.min(f64::from(f32::MAX)) as f32,
            cross: (s.spot.config.tree.icm.is_none() && layout.at.links != layout.at.groups).into(),
        };
        let use_pairs = share_pairs(s.spot());
        plan.check_order(&layout, use_pairs)?;
        Plan::check_partials(&layout, s.spot())?;
        let stream = ctx.new_stream().map_err(cuda)?;
        // Recheck after NVRTC/JIT and CPU planning. Serialize the final
        // check/allocation pair between concurrent four-player clients.
        let data = {
            static ALLOCATING: Mutex<()> = Mutex::new(());
            let _guard = ALLOCATING.lock().unwrap_or_else(|p| p.into_inner());
            check_budget(layout.bytes, vram_budget_bytes()?.min(cap))?;
            let words =
                usize::try_from(layout.bytes / 8).map_err(|_| "GPU allocation too large")?;
            let data = stream.alloc_zeros::<u64>(words).map_err(cuda)?;
            stream.synchronize().map_err(cuda)?;
            data
        };
        let mut mem = Memory { stream, data };
        mem.table(at.nodes..at.deals, &plan.nodes)?;
        mem.table(at.deals..at.work, &plan.deals)?;
        mem.table(at.work..at.prices, &plan.work)?;
        mem.table(at.prices..at.cards, &plan.prices)?;
        mem.table(at.cards..at.lookup, &plan.cards)?;
        mem.table(at.lookup..at.neighbors, &plan.lookup)?;
        mem.table(at.neighbors..at.conflicts, &plan.neighbors)?;
        mem.table(
            at.conflicts..at.triangles,
            &super::layout::conflicts(&s.spot),
        )?;
        let (edges, incident) = super::layout::edge_tables(&s.spot, &plan.lookup);
        // Grouping pays off when many heroes share a rank and each would
        // otherwise scan a long triangle list. Check the actual opponent
        // graph: one full seat facing three short ranges is a poor fit.
        let share_ranks = std::array::from_fn(|p| {
            at.groups != at.ranks && nh[p] >= GROUP_HANDS && edges[p + 1] - edges[p] >= 384
        });
        mem.table(at.triangles..at.incident, &edges)?;
        mem.table(at.incident..at.links, &incident)?;
        let links = super::layout::links(&s.spot, &plan.lookup, total);
        mem.table(at.links..at.groups, &links)?;
        let (lists, groups) = if at.groups != at.ranks {
            super::layout::rank_groups(&s.spot, &plan.ranks, base, total)
        } else {
            (vec![], [0; NP])
        };
        mem.table(at.groups..at.ranks, &lists)?;
        mem.table(at.ranks..at.order, &plan.ranks)?;
        mem.table(at.order..at.mirrors, &plan.order)?;
        mem.table(at.mirrors..at.perms, &plan.mirrors)?;
        mem.table(at.perms..at.inv_mass, &plan.perms)?;
        mem.table(at.locks..at.reaches, &plan.locks)?;
        mem.table(at.inv_mass..at.locks, &inv_mass)?;
        mem.put(at.reaches, &weights)?;
        mem.upload(at.regrets, at.r_scale, &s.regrets)?;
        mem.upload(at.sums, at.s_scale, &s.strat)?;
        if let Some(pred) = s.pred.as_ref().filter(|_| params.predictive != 0) {
            mem.upload(at.pred, at.p_scale, pred)?;
        }
        mem.stream.synchronize().map_err(cuda)?;
        Ok(Self {
            spot: s.spot.clone(),
            algo,
            storage: s.storage,
            iso: s.uses_isomorphism(),
            locks: s.locks.clone(),
            iteration: s.iteration,
            has_prediction: s.pred.is_some() && params.predictive != 0,
            params,
            chip_unit: plan.chip_unit,
            mass_scale,
            levels: plan.levels,
            jobs: plan.jobs,
            mem,
            down,
            up,
            chips,
            // Use more warps to scan the triangle list on wider ranges.
            chip_threads: match stride {
                ..=32 => 32,
                33..=320 if params.cash != 0 => 32,
                321..=512 if params.cash != 0 => 64,
                _ => params.threads(),
            },
            pairs,
            use_pairs,
            ranked,
            floor: func("mw4_floor")?,
            share_ranks,
            groups,
            repair,
            prizes,
            winners,
            #[cfg(test)]
            nodes: plan.nodes,
            #[cfg(test)]
            origins: plan.origins,
        })
    }

    pub fn iteration(&self) -> u32 {
        self.iteration
    }

    pub fn device_bytes(&self) -> u64 {
        self.mem.data.len() as u64 * 8
    }

    pub fn synchronize(&self) -> Result<(), String> {
        self.mem.stream.synchronize().map_err(cuda)
    }

    pub fn device_name(&self) -> Result<String, String> {
        device()?.name().map_err(cuda)
    }

    fn launch(
        &self,
        func: &CudaFunction,
        step: Step,
        start: u32,
        (x, y): (u32, u32),
        threads: u32,
        shared: u32,
    ) -> Result<(), String> {
        let cfg = LaunchConfig {
            grid_dim: (x, y, 1),
            block_dim: (threads, 1, 1),
            shared_mem_bytes: shared,
        };
        let mut b = self.mem.stream.launch_builder(func);
        b.arg(&self.mem.data)
            .arg(&self.params)
            .arg(&step)
            .arg(&start);
        // SAFETY: work lists only reference valid rows. Each block owns
        // one node, its own pivot row or disjoint hero hands on this stream.
        unsafe { b.launch(cfg) }.map_err(cuda)?;
        Ok(())
    }

    fn terminal(
        &self,
        step: Step,
        start: u32,
        count: u32,
        len: u32,
        kind: usize,
    ) -> Result<(), String> {
        // Adjacent blocks reuse a node's board, reaches and prices.
        // On very short ranges amortize subset tables over eight hands.
        let stride = self.params.stride;
        let threads = self.params.threads();
        let tournament = (plan::PRIZE_SHOWDOWN..plan::SHARED_PAIRS).contains(&kind);
        if tournament && stride > 64 {
            // Partition the scratch rows between the showdowns in this
            // batch. A split hero range always has exactly one showdown.
            debug_assert!(count == 1 || (step.hand == 0 && len == self.params.nh[step.p as usize]));
            debug_assert!(count <= PIVOTS);
            let tiled = kind == plan::PRIZE_SHOWDOWN && stride <= 512;
            let work = if tiled { stride } else { 3 * stride };
            let pivots = (PIVOTS / count).min(work);
            let step = Step { pivots, ..step };
            if step.hand == 0 {
                self.launch(&self.winners, step, start, (pivots, count), 128, 0)?;
            }
            let rows = if tiled { len.div_ceil(32) } else { len };
            // Three lists of PackedDeck::Line. Even on the flop each
            // range excludes the three board cards, leaving at most
            // 1,176 hands. Lists plus fixed scratch fit in 48 KiB.
            let scratch = 3 * 12 * stride;
            return self.launch(&self.prizes, step, start, (rows, count), 64, scratch);
        }
        let grouped = kind == plan::CASH_SHOWDOWN && self.share_ranks[step.p as usize];
        if self.use_pairs && (kind == plan::SHARED_PAIRS || grouped) {
            // No consumer, including STOP or a copy, may observe a
            // temporary tag between these two launches on the same stream.
            debug_assert_eq!(len, self.params.nh[step.p as usize]);
            let (kernel, grid, threads) = if grouped {
                self.launch(&self.floor, step, start, (count, 1), 128, 0)?;
                (&self.ranked, (self.groups[step.p as usize], count), 128)
            } else {
                (&self.pairs, (count, 1), 256)
            };
            self.launch(kernel, step, start, grid, threads, pair_scratch(stride))?;
            // Keep sparse repairs parallel without launching one
            // empty block for every hand of every fold. Use two warps
            // to cover all 52 cards, four for longer triangle lists.
            let tile = 8;
            return self.launch(
                &self.repair,
                Step {
                    pivots: tile,
                    ..step
                },
                start,
                (len.div_ceil(tile), count),
                if stride <= 320 { 64 } else { 128 },
                4 * (3 * stride + 3 * 52),
            );
        }
        let (func, rows, threads, shared) = if tournament {
            let tile = match stride {
                ..=32 => 8,
                33..=64 => 4,
                _ => 1,
            };
            (&self.prizes, len.div_ceil(tile), threads, 0)
        } else {
            let rows = if stride <= 32 { len.div_ceil(8) } else { len };
            let cols = if stride <= 32 { 2 } else { 3 };
            (
                &self.chips,
                rows,
                self.chip_threads,
                4 * (cols * stride + 3 * 52),
            )
        };
        self.launch(func, step, start, (rows, count), threads, shared)
    }

    fn traverse(&self, step: Step, quit: &dyn Fn() -> bool) -> Result<bool, String> {
        if quit() {
            return Ok(false);
        }
        let c = self.params;
        let p = step.p as usize;
        // In measurement the opponents' average reaches serve all four BRs.
        if step.mode == 0 || p == 0 {
            for span in &self.levels {
                self.launch(
                    &self.down,
                    step,
                    span.start,
                    (span.end - span.start, 1),
                    c.threads(),
                    0,
                )?;
                if quit() {
                    return Ok(false);
                }
            }
        }
        let mut pending = 0;
        for (kind, span) in self.jobs[p].iter().enumerate() {
            let tournament = (plan::PRIZE_SHOWDOWN..plan::SHARED_PAIRS).contains(&kind);
            let batched = tournament && c.stride > 64;
            // Bound queued work even on the first round, including just
            // before a large accuracy check. No full-flop synchronization.
            let cost = if tournament {
                c.stride.saturating_mul(c.stride)
            } else {
                c.stride
            };
            let row_cost = u64::from(cost);
            let cost = row_cost * u64::from(c.nh[p]);
            let quota = if batched && kind == plan::PRIZE_SHOWDOWN {
                // A winner mask shares the expensive part over the whole
                // hero range. Don't fall back to a launch per 128 hands
                // above 512. Bound the work between STOP checks as the
                // ranges grow, including a possible ordered repair.
                (64 * cost).clamp(650_000_000, 8_000_000_000)
            } else if batched && c.stride <= 512 {
                650_000_000.max(16 * cost)
            } else if tournament {
                16_000_000
            } else if self.use_pairs && kind == plan::CASH_SHOWDOWN && self.share_ranks[p] {
                60_000_000.max(16 * cost)
            } else if kind == plan::SHARED_PAIRS && self.use_pairs {
                // One block per job. Keep enough blocks to fill the card
                // even on full ranges. Repair tiles are launched immediately.
                60_000_000.max(60 * cost)
            } else {
                60_000_000
            };
            // Keep at least four pivot blocks per batched showdown.
            let cap = if batched { PIVOTS / 4 } else { 65_535 };
            let chunk = (quota / cost.max(1)).clamp(1, u64::from(cap)) as u32;
            // Even a single full-range ordered showdown can be too
            // long for a responsive STOP (and the Windows watchdog).
            let minimum = if batched { 128 } else { 1 };
            let rows = (quota / row_cost).max(minimum).min(u64::from(c.nh[p])) as u32;
            for start in (span.start..span.end).step_by(chunk as usize) {
                let count = (span.end - start).min(chunk);
                for hand in (0..c.nh[p]).step_by(rows as usize) {
                    let len = (c.nh[p] - hand).min(rows);
                    self.terminal(Step { hand, ..step }, start, count, len, kind)?;
                    pending += row_cost * u64::from(len) * u64::from(count);
                    if pending >= quota / 2 {
                        self.synchronize()?;
                        pending = 0;
                    }
                    if quit() {
                        return Ok(false);
                    }
                }
            }
        }
        for span in self.levels.iter().rev() {
            self.launch(
                &self.up,
                step,
                span.start,
                (span.end - span.start, 1),
                c.threads(),
                0,
            )?;
            if quit() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn iterate(&mut self) -> Result<bool, String> {
        self.iterate_until(&|| false)
    }

    /// As on the CPU, a partial round is not counted. On the first round
    /// return to the blank spot, otherwise keep only completed decisions.
    pub fn iterate_until(&mut self, quit: &dyn Fn() -> bool) -> Result<bool, String> {
        let Some(next) = self.iteration.checked_add(1) else {
            return Ok(false);
        };
        // The CPU creates or drops the prediction store before the first
        // cancellable walk. On a DCFR -> PCFR+ switch even a partial first
        // seat can have new predictions worth keeping at iteration > 0.
        self.has_prediction = self.params.predictive != 0;
        let d = Discounts::multiway(self.algo, self.spot.board.len(), next, 0);
        for p in 0..NP {
            let step = Step {
                p: p as u32,
                mode: 0,
                hand: 0,
                pivots: 0,
                pos: d.pos,
                neg: d.neg,
                strat: d.strat,
            };
            if !self.traverse(step, quit)? {
                if self.iteration == 0 {
                    let start = (self.params.at.regrets / 8) as usize;
                    self.mem
                        .stream
                        .memset_zeros(&mut self.mem.data.slice_mut(start..))
                        .map_err(cuda)?;
                    self.has_prediction = false;
                }
                self.synchronize()?;
                return Ok(false);
            }
        }
        self.synchronize()?;
        self.iteration = next;
        Ok(true)
    }

    pub fn progress(&mut self) -> Result<Mw4Progress, String> {
        self.progress_until(&|| false)?
            .ok_or_else(|| "GPU measurement interrupted".into())
    }

    pub fn progress_until(
        &mut self,
        quit: &dyn Fn() -> bool,
    ) -> Result<Option<Mw4Progress>, String> {
        let mut evs = [0.; NP];
        let mut gaps = [0.; NP];
        let cash = self.spot.config.tree.icm.is_none();
        let stride = self.params.stride as usize;
        let mut row = vec![0f32; 2 * stride];
        for p in 0..NP {
            let step = Step {
                p: p as u32,
                mode: 1,
                ..Step::default()
            };
            if !self.traverse(step, quit)? {
                self.synchronize()?;
                return Ok(None);
            }
            self.mem.get(self.params.at.values, &mut row)?;
            self.synchronize()?;
            let dot = |v: &[f32]| {
                v.iter()
                    .zip(&self.spot.weights[p])
                    .map(|(&x, w)| f64::from(x) * w)
                    .sum::<f64>()
                    / (self.spot.root_mass() * self.mass_scale[p])
                    * self.chip_unit
            };
            let ev = dot(&row[..stride]);
            let best = dot(&row[stride..]);
            if !ev.is_finite() || !best.is_finite() {
                return Err(NOT_MEASURED.into());
            }
            gaps[p] = (best - ev).max(0.);
            let direct = self.levels.is_empty();
            evs[p] = if cash && !direct {
                ev - self.spot.config.tree.root_put()
            } else {
                ev
            };
        }
        let exploit_chips = gaps.iter().sum::<f64>() / NP as f64;
        Ok(Some(Mw4Progress {
            iteration: self.iteration,
            evs,
            gaps,
            exploit_chips,
            exploit_pct_pot: 100. * exploit_chips / self.spot.config.tree.starting_pot,
            elapsed_secs: 0.,
        }))
    }

    /// Update the raw arenas in place. Never overwrite a lock edited since
    /// this upload, or attempt to re-compress data on the way back.
    pub fn sync_to_cpu(&self, s: &mut Mw4Solver) -> Result<(), String> {
        if !Arc::ptr_eq(&self.spot, &s.spot)
            || s.storage != self.storage
            || s.uses_isomorphism() != self.iso
            || s.locks != self.locks
        {
            return Err("four-player spot, storage or locks changed during GPU solve".into());
        }
        self.synchronize()?;
        let at = self.params.at;
        // A later DMA can fail after modifying only some of the stores.
        // On error a save must still rebuild every skipped suit twin.
        s.dirty = true;
        if self.has_prediction {
            let pred = s.pred.get_or_insert_with(|| match self.storage {
                Storage::F32 => Store::f32(self.spot.tree.entries),
                Storage::Compressed => {
                    Store::i16(self.spot.tree.entries, self.spot.tree.blocks as usize)
                }
            });
            self.mem.download(at.pred, at.p_scale, pred)?;
        } else {
            s.pred = None;
        }
        self.mem.download(at.regrets, at.r_scale, &mut s.regrets)?;
        self.mem.download(at.sums, at.s_scale, &mut s.strat)?;
        self.synchronize()?;
        s.algo = self.algo;
        s.iteration = self.iteration;
        s.solved_with_locks = !s.locks.is_empty();
        s.dirty = self.iteration > 0 && s.uses_isomorphism() && self.spot.group.len() > 1;
        Ok(())
    }

    pub fn to_cpu(&self) -> Result<Mw4Solver, String> {
        let mut s = Mw4Solver::new(self.spot.clone(), self.storage);
        s.set_use_isomorphism(self.iso)?;
        s.locks.clone_from(&self.locks);
        self.sync_to_cpu(&mut s)?;
        Ok(s)
    }
}
