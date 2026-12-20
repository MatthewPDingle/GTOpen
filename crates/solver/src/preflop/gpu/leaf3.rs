//! The three-player leaf net's corrections on the GPU (research switch
//! `LEAF_NET_3P`): one kernel after the ordinary terminal pass (leaf3.cu).
//! The CPU reference is `leaf3_correction` in preflop/leaf3.rs.
//!
//! The net itself runs on the host (`refresh_leaf3_values`, a few hundred
//! milliseconds every refresh interval); this module only holds its output
//! on the device and adds it to the terminal values. A game without the
//! switch has no `Leaf3Gpu`: nothing is compiled, allocated or launched.
use super::*;

const SEATS: usize = 3;

pub(super) struct Leaf3Gpu {
    f_terminal: CudaFunction,
    /// The learned terminals' nodes, in tree order.
    d_terms: CudaSlice<u32>,
    /// Their three seats in flop action order.
    d_seats: CudaSlice<i32>,
    /// Corrections, [terminal][seat in flop order][169], fractions of the pot.
    d_corr: CudaSlice<f32>,
    count: u32,
    /// The host refresh (`Leaf3State::refreshes`) the device holds.
    version: u32,
}

impl Leaf3Gpu {
    /// Device bytes, for the VRAM estimate.
    pub(super) fn bytes(s: &PreflopSolver) -> usize {
        s.leaf3.as_ref().map_or(0, |st| {
            st.nodes.len() * (4 + SEATS * 4 + SEATS * NUM_CLASSES * 4)
        })
    }

    /// The learned terminals, for the large-game plan's node-ordered lists.
    pub(super) fn nodes(s: &PreflopSolver) -> Vec<u32> {
        s.leaf3.as_ref().map_or(Vec::new(), |st| st.nodes.clone())
    }

    pub(super) fn new(
        ctx: &Arc<CudaContext>,
        stream: &Arc<CudaStream>,
        s: &PreflopSolver,
        arch: &'static str,
    ) -> Result<Option<Self>, String> {
        let Some(st) = s.leaf3.as_ref().filter(|st| !st.nodes.is_empty()) else {
            return Ok(None);
        };
        static PTX: std::sync::OnceLock<Result<cudarc::nvrtc::Ptx, String>> =
            std::sync::OnceLock::new();
        let ptx = PTX
            .get_or_init(|| {
                cudarc::nvrtc::compile_ptx_with_opts(
                    include_str!("leaf3.cu"),
                    cudarc::nvrtc::CompileOptions {
                        arch: Some(arch),
                        ..Default::default()
                    },
                )
                .map_err(e)
            })
            .clone()?;
        let module = ctx.load_module(ptx).map_err(e)?;
        let seats: Vec<i32> = st
            .seats
            .iter()
            .flat_map(|trio| trio.map(|q| q as i32))
            .collect();
        let len = st.nodes.len() * SEATS * NUM_CLASSES;
        // Zero before the host's first refresh: a plain check-down, as on the CPU.
        let d_corr = if st.corr.len() == len {
            stream.clone_htod(&st.corr).map_err(e)?
        } else {
            stream.alloc_zeros::<f32>(len).map_err(e)?
        };
        Ok(Some(Self {
            f_terminal: module.load_function("pf_leaf3_terminal").map_err(e)?,
            d_terms: stream.clone_htod(&st.nodes).map_err(e)?,
            d_seats: stream.clone_htod(&seats).map_err(e)?,
            d_corr,
            count: st.nodes.len() as u32,
            version: st.refreshes,
        }))
    }
}

impl PreflopGpu {
    /// Add the three-player corrections for traverser `p` to the terminals
    /// `first..first + count` of the learned list (all of them on the normal
    /// plan, one part's on the large-game plan). Runs after every kernel
    /// that prices those terminals and before blockers rescale them.
    pub(super) fn leaf3_terminals_in(
        &mut self,
        p: i32,
        first: usize,
        count: usize,
    ) -> Result<(), String> {
        let Some(l) = &self.leaf3 else {
            return Ok(());
        };
        if count == 0 {
            return Ok(());
        }
        let per = SEATS * NUM_CLASSES;
        let terms = l.d_terms.slice(first..first + count);
        let seats = l.d_seats.slice(SEATS * first..SEATS * (first + count));
        let corr = l.d_corr.slice(per * first..per * (first + count));
        let n = count as u32;
        unsafe {
            self.stream
                .launch_builder(&l.f_terminal)
                .arg(&terms)
                .arg(&n)
                .arg(&p)
                .arg(&self.np)
                .arg(&seats)
                .arg(&self.d_potg)
                .arg(&self.d_reach_src)
                .arg(&self.d_reach_mass)
                .arg(&corr)
                .arg(&self.d_val_slot)
                .arg(&mut self.d_val)
                .launch(LaunchConfig {
                    grid_dim: (n, 1, 1),
                    block_dim: (192, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
        }
        Ok(())
    }

    /// `leaf3_terminals_in` for the whole tree.
    pub(super) fn leaf3_terminals(&mut self, p: i32) -> Result<(), String> {
        let count = self.leaf3.as_ref().map_or(0, |l| l.count as usize);
        self.leaf3_terminals_in(p, 0, count)
    }

    /// True when the solve prices three-player flops with the net on this engine.
    pub fn has_leaf3(&self) -> bool {
        self.leaf3.is_some()
    }

    /// Upload the host's three-player corrections after
    /// `refresh_leaf3_values` (no-op when the device already holds that
    /// refresh). The buffer keeps its address, so captured sweeps read the
    /// new values.
    pub fn upload_leaf3_corr(&mut self, s: &PreflopSolver) -> Result<(), String> {
        let (Some(l), Some(st)) = (self.leaf3.as_mut(), s.leaf3.as_ref()) else {
            return Ok(());
        };
        if st.refreshes == l.version || st.corr.is_empty() {
            return Ok(());
        }
        if st.nodes.len() as u32 != l.count || st.corr.len() != l.d_corr.len() {
            return Err("three-player learned terminals changed under the GPU engine".into());
        }
        self.stream
            .memcpy_htod(&st.corr, &mut l.d_corr)
            .map_err(e)?;
        self.stream.synchronize().map_err(e)?;
        l.version = st.refreshes;
        Ok(())
    }
}
