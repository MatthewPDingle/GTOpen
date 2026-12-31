//! The three-player leaf net on the GPU (leaf3.cu, net.cu): its corrections
//! on the device, the kernel that adds them after the ordinary terminal pass,
//! and the refresh. The CPU reference is `leaf3_correction` and
//! `refresh_leaf3_values` in preflop/leaf3.rs.
//!
//! A refresh runs the net on the card, from the reaches of an
//! average-strategy down pass, so nothing is downloaded but the corrections
//! themselves when a snapshot is published. Where the card has no room for
//! the net, or the trust dial changes the strategies, the caller downloads
//! the solve, refreshes on the host and uploads (`upload_leaf3_corr`). A game
//! without the net has no `Leaf3Gpu`: nothing is compiled, allocated or
//! launched.
use super::{
    super::leaf3::{LeafNet3, INPUTS3, MAX_CORRECTION, META, OUTPUTS3},
    leafnet::Refresh,
    net::NetGpu,
    *,
};

const SEATS: usize = 3;

pub(super) struct Leaf3Gpu {
    f_terminal: CudaFunction,
    f_features: CudaFunction,
    f_finalize: CudaFunction,
    /// The learned terminals' nodes, in tree order.
    d_terms: CudaSlice<u32>,
    /// Their three seats in flop action order.
    d_seats: CudaSlice<i32>,
    /// Corrections, [terminal][seat in flop order][169], fractions of the pot.
    pub(super) d_corr: CudaSlice<f32>,
    count: u32,
    /// The host version (`Leaf3State::version`) the device started from or
    /// was last matched with.
    version: u32,
    /// The net, when a refresh can run here.
    net: Option<OnCard>,
    /// The iteration whose average strategies the corrections are for.
    fresh_at: Option<u32>,
    /// The device has corrections the host has not.
    host_dirty: bool,
}

struct OnCard {
    /// The net the weights on the card came from.
    source: Arc<LeafNet3>,
    net: NetGpu,
    /// The pot's numbers among the inputs, [terminal][10].
    d_pot_inputs: CudaSlice<f32>,
}

impl Leaf3Gpu {
    /// Device bytes of the corrections and their lists, for the VRAM
    /// estimate. The net itself is `net_bytes`.
    pub(super) fn bytes(s: &PreflopSolver) -> usize {
        s.leaf3
            .as_ref()
            .map_or(0, |st| st.nodes.len() * Self::BYTES_PER_TERMINAL)
    }

    /// The node, its three seats and their corrections.
    pub(super) const BYTES_PER_TERMINAL: usize = 4 + SEATS * 4 + SEATS * NUM_CLASSES * 4;

    /// Device bytes of the net: its weights, the terminals' pot numbers and
    /// one chunk's scratch.
    pub(super) fn net_bytes(s: &PreflopSolver) -> usize {
        s.leaf3
            .as_ref()
            .filter(|st| !st.nodes.is_empty())
            .map_or(0, |st| {
                let n = st.nodes.len();
                NetGpu::bytes(&st.net.member_refs(), INPUTS3, OUTPUTS3, n) + n * META * 4
            })
    }

    /// The learned terminals, for the large-game plan's node-ordered lists.
    pub(super) fn nodes(s: &PreflopSolver) -> Vec<u32> {
        s.leaf3.as_ref().map_or(Vec::new(), |st| st.nodes.clone())
    }

    pub(super) fn terminals(&self) -> usize {
        self.count as usize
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
        static PTX: std::sync::OnceLock<Result<crate::device::nvrtc::Ptx, String>> =
            std::sync::OnceLock::new();
        static MODULE: std::sync::Mutex<Option<Arc<crate::device::driver::CudaModule>>> =
            std::sync::Mutex::new(None);
        let module = {
            let mut slot = MODULE.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(m) = slot.as_ref() {
                m.clone()
            } else {
                let ptx = PTX
                    .get_or_init(|| {
                        crate::device::nvrtc::compile_ptx_with_opts(
                            include_str!("leaf3.cu"),
                            crate::device::nvrtc::CompileOptions {
                                arch: Some(arch),
                                ..Default::default()
                            },
                        )
                        .map_err(e)
                    })
                    .clone()?;
                let m = ctx.load_module(ptx).map_err(e)?;
                *slot = Some(m.clone());
                m
            }
        };
        let seats: Vec<i32> = st
            .seats
            .iter()
            .flat_map(|trio| trio.map(|q| q as i32))
            .collect();
        let len = st.nodes.len() * OUTPUTS3;
        // Zero before the first refresh: a plain check-down, as on the CPU.
        let d_corr = if st.corr.len() == len {
            stream.clone_htod(&st.corr).map_err(e)?
        } else {
            stream.alloc_zeros::<f32>(len).map_err(e)?
        };
        Ok(Some(Self {
            f_terminal: module.load_function("pf_leaf3_terminal").map_err(e)?,
            f_features: module.load_function("pf_leaf3_features").map_err(e)?,
            f_finalize: module.load_function("pf_leaf3_finalize").map_err(e)?,
            d_terms: stream.clone_htod(&st.nodes).map_err(e)?,
            d_seats: stream.clone_htod(&seats).map_err(e)?,
            d_corr,
            count: st.nodes.len() as u32,
            version: st.version,
            net: None,
            fresh_at: st.fresh_at,
            host_dirty: false,
        }))
    }

    /// Put the net on the card (`net_bytes`): refreshes run there from now on.
    pub(super) fn add_net(
        &mut self,
        ctx: &Arc<CudaContext>,
        stream: &Arc<CudaStream>,
        s: &PreflopSolver,
        arch: &'static str,
    ) -> Result<(), String> {
        let (Some(st), Some(pot_inputs)) = (s.leaf3.as_ref(), s.leaf3_pot_inputs()) else {
            return Ok(());
        };
        self.net = Some(OnCard {
            source: st.net.clone(),
            net: NetGpu::new(
                ctx,
                stream,
                &st.net.member_refs(),
                INPUTS3,
                OUTPUTS3,
                st.nodes.len(),
                arch,
            )?,
            d_pot_inputs: stream.clone_htod(&pot_inputs).map_err(e)?,
        });
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn corrections(&self) -> &CudaSlice<f32> {
        &self.d_corr
    }

    /// An engine that had no room for the net.
    #[cfg(test)]
    pub(super) fn drop_net(&mut self) {
        self.net = None;
    }

    fn check_terminals(&self, s: &PreflopSolver) -> Result<(), String> {
        match s.leaf3.as_ref() {
            Some(st) if st.nodes.len() == self.terminals() => Ok(()),
            _ => Err("three-player learned terminals changed under the GPU engine".into()),
        }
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
        let terms = l.d_terms.slice(first..first + count);
        let seats = l.d_seats.slice(SEATS * first..SEATS * (first + count));
        let corr = l.d_corr.slice(OUTPUTS3 * first..OUTPUTS3 * (first + count));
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
        let count = self.leaf3.as_ref().map_or(0, |l| l.terminals());
        self.leaf3_terminals_in(p, 0, count)
    }

    /// True when the solve prices three-player flops with the net on this engine.
    pub fn has_leaf3(&self) -> bool {
        self.leaf3.is_some()
    }

    /// True when a three-player refresh runs on the card
    /// (`refresh_leaf3_on_gpu`) and not on the host after a download.
    pub fn can_refresh_leaf3_gpu(&self, s: &PreflopSolver) -> bool {
        let on_card = self.leaf3.as_ref().and_then(|l| l.net.as_ref());
        self.rnr.is_none()
            && on_card.is_some_and(|c| {
                s.leaf3
                    .as_ref()
                    .is_some_and(|st| Arc::ptr_eq(&st.net, &c.source))
            })
    }

    /// The net's output for the learned terminals `first..first + total`
    /// into the corrections, from the reaches and totals of an
    /// average-strategy down pass.
    pub(super) fn eval_leaf3_net(&mut self, first: usize, total: usize) -> Result<(), String> {
        if total == 0 {
            return Ok(());
        }
        let l = self
            .leaf3
            .as_mut()
            .ok_or_else(|| "no three-player leaf net on the GPU".to_string())?;
        let c = l
            .net
            .as_mut()
            .ok_or_else(|| "the three-player leaf net is not on the card".to_string())?;
        let members = c.net.members();
        for start in (first..first + total).step_by(c.net.chunk) {
            let count = (first + total - start).min(c.net.chunk);
            let end = start + count;
            let n = count as u32;
            let terms = l.d_terms.slice(start..end);
            let seats = l.d_seats.slice(SEATS * start..SEATS * end);
            let pot_inputs = c.d_pot_inputs.slice(META * start..META * end);
            let mut corr = l.d_corr.slice_mut(OUTPUTS3 * start..OUTPUTS3 * end);
            let per_terminal = || LaunchConfig {
                grid_dim: (n, 1, 1),
                block_dim: (192, 1, 1),
                shared_mem_bytes: 0,
            };
            unsafe {
                self.stream
                    .launch_builder(&l.f_features)
                    .arg(&terms)
                    .arg(&seats)
                    .arg(&pot_inputs)
                    .arg(&n)
                    .arg(&self.np)
                    .arg(&self.d_cprob)
                    .arg(&self.d_reach_src)
                    .arg(&self.d_reach)
                    .arg(&self.d_reach_mass)
                    .arg(&mut c.net.d_active)
                    .arg(&mut c.net.d_feat)
                    .launch(per_terminal())
                    .map_err(e)?;
            }
            c.net.run(&self.stream, count)?;
            unsafe {
                self.stream
                    .launch_builder(&l.f_finalize)
                    .arg(&c.net.d_active)
                    .arg(&c.net.d_out)
                    .arg(&n)
                    .arg(&members)
                    .arg(&MAX_CORRECTION)
                    .arg(&mut corr)
                    .launch(per_terminal())
                    .map_err(e)?;
            }
        }
        Ok(())
    }

    /// Refresh the three-player corrections on the card for the average
    /// strategies it holds at `iteration`. The host's copy follows with the
    /// next published snapshot (`sync_leaf_corr_to_cpu`). False when this
    /// engine cannot: the caller downloads the solve, refreshes on the host
    /// and uploads. Call it between rounds only.
    pub fn refresh_leaf3_on_gpu(
        &mut self,
        s: &mut PreflopSolver,
        iteration: u32,
    ) -> Result<bool, String> {
        if !self.can_refresh_leaf3_gpu(s) {
            return Ok(false);
        }
        self.refresh_learned_flops(Refresh::ThreePlayers)?;
        if let Some(l) = self.leaf3.as_mut() {
            l.fresh_at = Some(iteration);
            l.host_dirty = true;
        }
        Ok(true)
    }

    /// The strategies moved without the iteration count moving: the
    /// corrections no longer belong to them (`leaf_mark_moved`).
    pub(super) fn leaf3_mark_moved(&mut self) {
        if let Some(l) = self.leaf3.as_mut() {
            l.fresh_at = None;
        }
    }

    /// Give the host the corrections of refreshes on the card it has not seen.
    pub(super) fn sync_leaf3_corr_to_cpu(&mut self, s: &mut PreflopSolver) -> Result<(), String> {
        let Some(l) = self.leaf3.as_mut().filter(|l| l.host_dirty) else {
            return Ok(());
        };
        l.check_terminals(s)?;
        let corr = self.stream.clone_dtoh(&l.d_corr).map_err(e)?;
        s.leaf3_apply_gpu_snapshot(corr, l.fresh_at);
        l.version = s.leaf3.as_ref().map_or(l.version, |st| st.version);
        l.host_dirty = false;
        Ok(())
    }

    /// When a solve ends: the corrections for its final average strategies,
    /// here and on the host, so `leaf3_settle` finds nothing to do. Leaves it
    /// to the host where a refresh cannot run on the card.
    pub(super) fn leaf3_settle_on_gpu(
        &mut self,
        s: &mut PreflopSolver,
        iteration: u32,
    ) -> Result<(), String> {
        let stale = self
            .leaf3
            .as_ref()
            .is_some_and(|l| l.fresh_at != Some(iteration));
        if stale && iteration > 0 {
            self.refresh_leaf3_on_gpu(s, iteration)?;
        }
        self.sync_leaf3_corr_to_cpu(s)
    }

    /// Upload the host's three-player corrections after
    /// `refresh_leaf3_values` (no-op when the device already holds that
    /// refresh). The buffer keeps its address, so captured sweeps read the
    /// new values.
    pub fn upload_leaf3_corr(&mut self, s: &PreflopSolver) -> Result<(), String> {
        let (Some(l), Some(st)) = (self.leaf3.as_mut(), s.leaf3.as_ref()) else {
            return Ok(());
        };
        if st.version == l.version || st.corr.is_empty() {
            return Ok(());
        }
        l.check_terminals(s)?;
        if st.corr.len() != l.d_corr.len() {
            return Err("three-player corrections changed shape under the GPU engine".into());
        }
        self.stream
            .memcpy_htod(&st.corr, &mut l.d_corr)
            .map_err(e)?;
        self.stream.synchronize().map_err(e)?;
        l.version = st.version;
        l.fresh_at = st.fresh_at;
        l.host_dirty = false;
        Ok(())
    }
}
