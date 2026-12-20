//! On-device Leafnet refresh (leafnet.cu): runs `pf_leaf_features`,
//! `pf_leaf_normalize`, tiled SGEMM `pf_leaf_linear`, and `pf_leaf_finalize`
//! directly from `d_reach` / `d_reach_mass` / `d_eq_cache` into `d_leaf_corr`,
//! avoiding full-arena PCIe downloads (`sync_to_cpu`), CPU `leaf_walk`, and
//! CPU MLP inference during GPU Preflop Lab solves.
use super::{super::leafnet::INPUTS, *};

const FEAT_DIM: usize = INPUTS;
const OUT_DIM: usize = 2 * NUM_CLASSES;
/// Maximum leaves processed per GPU scratch chunk (bounds scratch VRAM to
/// ~20-25 MB even on massive 8-9 max trees with tens of thousands of leaves).
const CHUNK_MAX: usize = 2048;

struct GpuLayer {
    rows: usize,
    cols: usize,
    d_w: CudaSlice<f32>,
    d_b: CudaSlice<f32>,
}

struct GpuMember {
    in_dim: usize,
    d_mu: CudaSlice<f32>,
    d_sd: CudaSlice<f32>,
    layers: Vec<GpuLayer>,
}

pub(super) struct LeafNetGpu {
    f_features: CudaFunction,
    f_normalize: CudaFunction,
    f_linear: CudaFunction,
    f_finalize: CudaFunction,
    net_ptr: usize,
    members: Vec<GpuMember>,
    chunk_cap: usize,
    // Per-leaf static metadata (leaf_nterms entries).
    d_meta: CudaSlice<f32>,
    d_room: CudaSlice<f32>,
    d_rake_scale: CudaSlice<f32>,
    // Chunked scratch buffers (sized for chunk_cap leaves).
    d_active: CudaSlice<u32>,
    d_feat: CudaSlice<f32>,
    d_shift: CudaSlice<f32>,
    d_buf_a: CudaSlice<f32>,
    d_buf_b: CudaSlice<f32>,
    d_out: CudaSlice<f32>,
    // Lazily allocated backup of `d_leaf_corr` while measuring a blended solve.
    d_aside: Option<CudaSlice<f32>>,
    // Sync / measurement state between device `d_leaf_corr` and host `s.leaf`.
    corr_host_dirty: bool,
    latest_matches_corr: bool,
    fresh_at: Option<u32>,
    measuring: bool,
    saved_latest_matches_corr: bool,
    saved_fresh_at: Option<u32>,
}

impl LeafNetGpu {
    /// Device bytes needed for weights, static leaf metadata, and chunk scratch.
    pub(super) fn bytes(s: &PreflopSolver) -> usize {
        if !s.leaf_can_run_on_gpu() {
            return 0;
        }
        let Some((nodes, _, _)) = s.leaf_terminals() else {
            return 0;
        };
        let Some(net) = s.leaf_net_arc() else {
            return 0;
        };
        let n = nodes.len();
        let chunk = n.clamp(1, CHUNK_MAX);
        let refs = net.member_refs();
        let mut weight_floats = 0usize;
        let mut max_width = OUT_DIM;
        for m in &refs {
            weight_floats += m.mu.len() + m.sd.len();
            max_width = max_width.max(m.mu.len());
            for l in &m.layers {
                weight_floats += l.w.len() + l.b.len();
                max_width = max_width.max(l.rows).max(l.cols);
            }
        }
        let meta_floats = n * 12; // 10 meta + room + rake_scale
        let shift_floats = if s.cfg.card_removal {
            chunk * OUT_DIM
        } else {
            1
        };
        let scratch_floats =
            chunk + chunk * FEAT_DIM + shift_floats + 2 * chunk * max_width + chunk * OUT_DIM;
        (weight_floats + meta_floats + scratch_floats) * 4
    }

    pub(super) fn new(
        ctx: &Arc<CudaContext>,
        stream: &Arc<CudaStream>,
        s: &PreflopSolver,
        arch: &'static str,
    ) -> Result<Option<Self>, String> {
        if !s.leaf_can_run_on_gpu() {
            return Ok(None);
        }
        let Some((nodes, _, _)) = s.leaf_terminals() else {
            return Ok(None);
        };
        let Some(net) = s.leaf_net_arc() else {
            return Ok(None);
        };
        let Some((meta, room, rake_scale)) = s.leaf_static_metadata() else {
            return Ok(None);
        };
        let n = nodes.len();
        if n == 0 {
            return Ok(None);
        }
        static PTX: std::sync::OnceLock<Result<cudarc::nvrtc::Ptx, String>> =
            std::sync::OnceLock::new();
        let ptx = PTX
            .get_or_init(|| {
                cudarc::nvrtc::compile_ptx_with_opts(
                    include_str!("leafnet.cu"),
                    cudarc::nvrtc::CompileOptions {
                        arch: Some(arch),
                        ..Default::default()
                    },
                )
                .map_err(e)
            })
            .clone()?;
        let module = ctx.load_module(ptx).map_err(e)?;

        let refs = net.member_refs();
        let mut max_width = OUT_DIM;
        let mut members = Vec::with_capacity(refs.len());
        for m in refs {
            max_width = max_width.max(m.mu.len());
            let mut layers = Vec::with_capacity(m.layers.len());
            for l in m.layers {
                max_width = max_width.max(l.rows).max(l.cols);
                layers.push(GpuLayer {
                    rows: l.rows,
                    cols: l.cols,
                    d_w: stream.clone_htod(l.w).map_err(e)?,
                    d_b: stream.clone_htod(l.b).map_err(e)?,
                });
            }
            members.push(GpuMember {
                in_dim: m.mu.len(),
                d_mu: stream.clone_htod(m.mu).map_err(e)?,
                d_sd: stream.clone_htod(m.sd).map_err(e)?,
                layers,
            });
        }

        let chunk_cap = n.clamp(1, CHUNK_MAX);
        let shift_len = if s.cfg.card_removal {
            chunk_cap * OUT_DIM
        } else {
            1
        };
        Ok(Some(Self {
            f_features: module.load_function("pf_leaf_features").map_err(e)?,
            f_normalize: module.load_function("pf_leaf_normalize").map_err(e)?,
            f_linear: module.load_function("pf_leaf_linear").map_err(e)?,
            f_finalize: module.load_function("pf_leaf_finalize").map_err(e)?,
            net_ptr: Arc::as_ptr(net) as usize,
            members,
            chunk_cap,
            d_meta: stream.clone_htod(&meta).map_err(e)?,
            d_room: stream.clone_htod(&room).map_err(e)?,
            d_rake_scale: stream.clone_htod(&rake_scale).map_err(e)?,
            d_active: stream.alloc_zeros::<u32>(chunk_cap).map_err(e)?,
            d_feat: stream.alloc_zeros::<f32>(chunk_cap * FEAT_DIM).map_err(e)?,
            d_shift: stream.alloc_zeros::<f32>(shift_len).map_err(e)?,
            d_buf_a: stream
                .alloc_zeros::<f32>(chunk_cap * max_width)
                .map_err(e)?,
            d_buf_b: stream
                .alloc_zeros::<f32>(chunk_cap * max_width)
                .map_err(e)?,
            d_out: stream.alloc_zeros::<f32>(chunk_cap * OUT_DIM).map_err(e)?,
            d_aside: None,
            corr_host_dirty: false,
            latest_matches_corr: false,
            fresh_at: None,
            measuring: false,
            saved_latest_matches_corr: false,
            saved_fresh_at: None,
        }))
    }

    fn matches_net(&self, s: &PreflopSolver) -> bool {
        s.leaf_net_arc()
            .is_some_and(|arc| Arc::as_ptr(arc) as usize == self.net_ptr)
    }

    pub(super) fn reset_on_host_upload(&mut self) {
        self.corr_host_dirty = false;
        self.latest_matches_corr = false;
        self.fresh_at = None;
        self.measuring = false;
    }
}

impl PreflopGpu {
    /// True when Leafnet refreshes and measurements can run directly on the
    /// device without downloading arenas to the CPU.
    pub fn can_refresh_leaf_gpu(&self, s: &PreflopSolver) -> bool {
        self.large.is_none()
            && self.rnr.is_none()
            && self.leaf_nterms > 0
            && s.leaf_can_run_on_gpu()
            && self.leaf_gpu.as_ref().is_some_and(|lg| lg.matches_net(s))
    }

    /// Run Leafnet inference directly from the current device `d_reach` /
    /// `d_reach_mass` / `d_eq_cache` into `self.d_leaf_corr`.
    /// Caller must have just run `self.down(1, -1)`.
    fn eval_leaf_net_into_corr(&mut self, replace: bool, weight: f32) -> Result<(), String> {
        let total = self.leaf_nterms as usize;
        if total == 0 {
            return Ok(());
        }
        let use_removal = i32::from(self.removal.is_some());
        let (eq_w, rank_mass) = match &self.removal {
            Some(r) => (&r.d_eq_w, &r.d_rank_mass),
            None => (&self.d_eq, &self.d_reach_mass),
        };
        let lg = self
            .leaf_gpu
            .as_mut()
            .ok_or_else(|| "GPU Leafnet not initialized".to_string())?;
        let chunk_cap = lg.chunk_cap;
        let n_members = lg.members.len() as i32;
        let rep_flag = i32::from(replace);

        let mut start = 0usize;
        while start < total {
            let count = (total - start).min(chunk_cap);
            let count_u32 = count as u32;
            let count_i32 = count as i32;

            let terms = self.d_leaf_terms.slice(start..start + count);
            let seats = self.d_leaf_seats.slice(2 * start..2 * (start + count));
            let meta = lg.d_meta.slice(10 * start..10 * (start + count));
            let rake_scale = lg.d_rake_scale.slice(start..start + count);
            let room = lg.d_room.slice(start..start + count);
            let mut corr_slice = self
                .d_leaf_corr
                .slice_mut(start * OUT_DIM..(start + count) * OUT_DIM);

            unsafe {
                self.stream
                    .launch_builder(&lg.f_features)
                    .arg(&terms)
                    .arg(&seats)
                    .arg(&meta)
                    .arg(&rake_scale)
                    .arg(&count_u32)
                    .arg(&self.np)
                    .arg(&self.d_rw)
                    .arg(&self.d_cprob)
                    .arg(&self.d_eq)
                    .arg(&self.d_reach_src)
                    .arg(&self.d_reach)
                    .arg(&self.d_reach_mass)
                    .arg(&self.d_eq_slots)
                    .arg(&self.d_eq_cache)
                    .arg(&self.use_eq_cache)
                    .arg(&self.eq_cache_stride)
                    .arg(&use_removal)
                    .arg(eq_w)
                    .arg(rank_mass)
                    .arg(&mut lg.d_active)
                    .arg(&mut lg.d_feat)
                    .arg(&mut lg.d_shift)
                    .launch(LaunchConfig {
                        grid_dim: (count_u32, 1, 1),
                        block_dim: (192, 1, 1),
                        shared_mem_bytes: 0,
                    })
                    .map_err(e)?;

                for (mi, member) in lg.members.iter().enumerate() {
                    let in_dim = member.in_dim as i32;
                    self.stream
                        .launch_builder(&lg.f_normalize)
                        .arg(&lg.d_active)
                        .arg(&lg.d_feat)
                        .arg(&member.d_mu)
                        .arg(&member.d_sd)
                        .arg(&count_u32)
                        .arg(&in_dim)
                        .arg(&mut lg.d_buf_a)
                        .launch(LaunchConfig {
                            grid_dim: (count_u32, 1, 1),
                            block_dim: (256, 1, 1),
                            shared_mem_bytes: 0,
                        })
                        .map_err(e)?;

                    let mut src_is_a = true;
                    let n_layers = member.layers.len();
                    for (li, layer) in member.layers.iter().enumerate() {
                        let is_last = li + 1 == n_layers;
                        let k = layer.rows as i32;
                        let n = layer.cols as i32;
                        let relu = i32::from(!is_last);
                        let accumulate = i32::from(is_last && mi > 0);
                        let cfg = LaunchConfig {
                            grid_dim: ((layer.cols as u32).div_ceil(64), count_u32.div_ceil(64), 1),
                            block_dim: (16, 16, 1),
                            shared_mem_bytes: 0,
                        };
                        if is_last {
                            let src = if src_is_a { &lg.d_buf_a } else { &lg.d_buf_b };
                            self.stream
                                .launch_builder(&lg.f_linear)
                                .arg(src)
                                .arg(&layer.d_w)
                                .arg(&layer.d_b)
                                .arg(&mut lg.d_out)
                                .arg(&count_i32)
                                .arg(&k)
                                .arg(&n)
                                .arg(&relu)
                                .arg(&accumulate)
                                .launch(cfg)
                                .map_err(e)?;
                        } else if src_is_a {
                            self.stream
                                .launch_builder(&lg.f_linear)
                                .arg(&lg.d_buf_a)
                                .arg(&layer.d_w)
                                .arg(&layer.d_b)
                                .arg(&mut lg.d_buf_b)
                                .arg(&count_i32)
                                .arg(&k)
                                .arg(&n)
                                .arg(&relu)
                                .arg(&accumulate)
                                .launch(cfg)
                                .map_err(e)?;
                        } else {
                            self.stream
                                .launch_builder(&lg.f_linear)
                                .arg(&lg.d_buf_b)
                                .arg(&layer.d_w)
                                .arg(&layer.d_b)
                                .arg(&mut lg.d_buf_a)
                                .arg(&count_i32)
                                .arg(&k)
                                .arg(&n)
                                .arg(&relu)
                                .arg(&accumulate)
                                .launch(cfg)
                                .map_err(e)?;
                        }
                        src_is_a = !src_is_a;
                    }
                }

                self.stream
                    .launch_builder(&lg.f_finalize)
                    .arg(&lg.d_active)
                    .arg(&lg.d_feat)
                    .arg(&lg.d_out)
                    .arg(&lg.d_shift)
                    .arg(&room)
                    .arg(&count_u32)
                    .arg(&n_members)
                    .arg(&use_removal)
                    .arg(&rep_flag)
                    .arg(&weight)
                    .arg(&mut corr_slice)
                    .launch(LaunchConfig {
                        grid_dim: (count_u32, 1, 1),
                        block_dim: (192, 1, 1),
                        shared_mem_bytes: 0,
                    })
                    .map_err(e)?;
            }

            start += count;
        }
        Ok(())
    }

    /// Scheduled Leafnet refresh completely on the GPU: updates `d_leaf_corr`
    /// in place from the device's average strategies (`d_strat`) without
    /// downloading arenas to the CPU. Returns `Ok(false)` when this game
    /// should use the CPU refresh path.
    pub fn refresh_leaf_on_gpu(
        &mut self,
        s: &mut PreflopSolver,
        iteration: u32,
    ) -> Result<bool, String> {
        if !self.can_refresh_leaf_gpu(s) {
            return Ok(false);
        }
        self.leaf_measure_end_on_gpu(s)?;
        let Some((replace, weight)) = s.leaf_refresh_params() else {
            return Ok(false);
        };
        // Average-strategy down pass fills d_reach, d_reach_mass, rank_mass,
        // and d_eq_cache on the device.
        self.down(1, -1)?;
        self.eval_leaf_net_into_corr(replace, weight)?;
        s.leaf_record_gpu_refresh(iteration);
        self.leaf_version = s.leaf_version();
        if let Some(lg) = self.leaf_gpu.as_mut() {
            lg.corr_host_dirty = true;
            lg.latest_matches_corr = replace;
            lg.fresh_at = Some(iteration);
        }
        Ok(true)
    }

    /// Price the upcoming accuracy measurement with the Leafnet output at
    /// `iteration`'s average strategies directly on the GPU.
    ///
    /// When `d_leaf_corr` already holds the exact unblended output at
    /// `iteration` (the default `weight == 1.0` when a refresh just ran at the
    /// same iteration), this is a zero-cost no-op.
    pub fn leaf_measure_begin_on_gpu(
        &mut self,
        s: &mut PreflopSolver,
        iteration: u32,
    ) -> Result<bool, String> {
        if !self.can_refresh_leaf_gpu(s) {
            return Ok(false);
        }
        let already_fresh = self.leaf_gpu.as_ref().is_some_and(|lg| {
            !lg.measuring && lg.latest_matches_corr && lg.fresh_at == Some(iteration)
        });
        if already_fresh {
            return Ok(true);
        }
        // Save the solve's active (possibly blended) corrections on device.
        let corr_len = self.d_leaf_corr.len();
        if let Some(lg) = self.leaf_gpu.as_mut() {
            if !lg.measuring {
                if lg.d_aside.is_none() {
                    lg.d_aside = Some(self.stream.alloc_zeros::<f32>(corr_len).map_err(e)?);
                }
                let aside = lg.d_aside.as_mut().unwrap();
                self.stream
                    .memcpy_dtod(&self.d_leaf_corr, aside)
                    .map_err(e)?;
                lg.saved_latest_matches_corr = lg.latest_matches_corr;
                lg.saved_fresh_at = lg.fresh_at;
                lg.measuring = true;
            }
        }
        self.down(1, -1)?;
        self.eval_leaf_net_into_corr(true, 1.0)?;
        if let Some(lg) = self.leaf_gpu.as_mut() {
            lg.latest_matches_corr = true;
            lg.fresh_at = Some(iteration);
        }
        Ok(true)
    }

    /// Restore the solve's iterating corrections after a GPU measurement.
    pub fn leaf_measure_end_on_gpu(&mut self, _s: &mut PreflopSolver) -> Result<(), String> {
        let Some(lg) = self.leaf_gpu.as_mut() else {
            return Ok(());
        };
        if !lg.measuring {
            return Ok(());
        }
        if let Some(aside) = lg.d_aside.as_ref() {
            self.stream
                .memcpy_dtod(aside, &mut self.d_leaf_corr)
                .map_err(e)?;
        }
        lg.latest_matches_corr = lg.saved_latest_matches_corr;
        lg.fresh_at = lg.saved_fresh_at;
        lg.measuring = false;
        Ok(())
    }

    /// Invalidate cached GPU Leafnet freshness when a pass was cut short
    /// without advancing the iteration counter (mirrors `PreflopSolver::leaf_mark_moved`).
    pub fn leaf_mark_moved(&mut self) {
        if let Some(lg) = self.leaf_gpu.as_mut() {
            lg.fresh_at = None;
        }
    }

    /// Copy the device's current `d_leaf_corr` into the host `PreflopSolver`
    /// when a snapshot is published (checkpoint, preview, stop, or fallback).
    pub fn sync_leaf_corr_to_cpu(&mut self, s: &mut PreflopSolver) -> Result<(), String> {
        let Some(lg) = self.leaf_gpu.as_mut() else {
            return Ok(());
        };
        if !lg.corr_host_dirty || self.leaf_nterms == 0 {
            return Ok(());
        }
        let corr = self.stream.clone_dtoh(&self.d_leaf_corr).map_err(e)?;
        s.leaf_apply_gpu_snapshot(corr, lg.latest_matches_corr, lg.fresh_at);
        lg.corr_host_dirty = false;
        Ok(())
    }

    /// Settle the solve on the GPU when finishing or stopping: leaves both
    /// `d_leaf_corr` and the host `PreflopSolver` priced with the exact
    /// unblended Leafnet output at `iteration`, so `s.leaf_settle(false)` is a
    /// no-op.
    pub fn leaf_settle_on_gpu(
        &mut self,
        s: &mut PreflopSolver,
        iteration: u32,
    ) -> Result<bool, String> {
        if !self.can_refresh_leaf_gpu(s) {
            return Ok(false);
        }
        self.leaf_measure_end_on_gpu(s)?;
        let need_eval = self
            .leaf_gpu
            .as_ref()
            .is_some_and(|lg| !lg.latest_matches_corr || lg.fresh_at != Some(iteration));
        if need_eval {
            self.down(1, -1)?;
            self.eval_leaf_net_into_corr(true, 1.0)?;
            if let Some(lg) = self.leaf_gpu.as_mut() {
                lg.latest_matches_corr = true;
                lg.fresh_at = Some(iteration);
                lg.corr_host_dirty = true;
            }
        }
        self.sync_leaf_corr_to_cpu(s)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preflop::{
        equity::EquityTable,
        leafnet::{pot_type_for_raises, LeafNet, LeafSpot, NEAR_ZERO_TAU},
        PreflopConfig,
    };

    /// Exact host mirror of `pf_leaf_normalize`, tiled 64x64x16 `pf_leaf_linear`
    /// and `pf_leaf_finalize` (verifies kernel tiling, bounds checks, near-zero
    /// expansion, and ensemble averaging without requiring a local GPU).
    #[allow(clippy::too_many_arguments, clippy::needless_range_loop)]
    fn simulate_gpu_net_chunk(
        net: &LeafNet,
        active: &[u32],
        feat: &[f32],
        shift: &[f32],
        room: &[f32],
        use_removal: bool,
        replace: bool,
        weight: f32,
        corr: &mut [f32],
    ) {
        let count = active.len();
        let refs = net.member_refs();
        let n_members = refs.len();
        let mut out_sum = vec![0.0f32; count * OUT_DIM];

        for (mi, member) in refs.iter().enumerate() {
            let in_dim = member.mu.len();
            let mut cur = vec![0.0f32; count * in_dim];
            // pf_leaf_normalize
            for i in 0..count {
                if active[i] == 0 {
                    continue;
                }
                let x = &feat[i * FEAT_DIM..(i + 1) * FEAT_DIM];
                let dst = &mut cur[i * in_dim..(i + 1) * in_dim];
                for j in 0..in_dim {
                    let v = if j < FEAT_DIM {
                        x[j]
                    } else {
                        let w = x[j - FEAT_DIM].clamp(0.0, 1.0);
                        (-w / NEAR_ZERO_TAU).exp()
                    };
                    dst[j] = (v - member.mu[j]) / member.sd[j];
                }
            }
            // pf_leaf_linear (tiled 64x64x16)
            for (li, layer) in member.layers.iter().enumerate() {
                let is_last = li + 1 == member.layers.len();
                let relu = !is_last;
                let accumulate = is_last && mi > 0;
                let (m, k, n) = (count, layer.rows, layer.cols);
                let mut next = if is_last {
                    Vec::new()
                } else {
                    vec![0.0f32; m * n]
                };
                let y: &mut [f32] = if is_last { &mut out_sum } else { &mut next };

                for row_block in (0..m).step_by(64) {
                    for col_block in (0..n).step_by(64) {
                        let mut tile_acc = vec![0.0f32; 64 * 64];
                        for kb in (0..k).step_by(16) {
                            let mut a_s = [[0.0f32; 16]; 64];
                            let mut b_s = [[0.0f32; 64]; 16];
                            for lr in 0..64 {
                                let gr = row_block + lr;
                                if gr < m {
                                    for kc in 0..16 {
                                        let gk = kb + kc;
                                        if gk < k {
                                            a_s[lr][kc] = cur[gr * k + gk];
                                        }
                                    }
                                }
                            }
                            for lr in 0..16 {
                                let gk = kb + lr;
                                if gk < k {
                                    for bc in 0..64 {
                                        let gc = col_block + bc;
                                        if gc < n {
                                            b_s[lr][bc] = layer.w[gk * n + gc];
                                        }
                                    }
                                }
                            }
                            for lr in 0..64 {
                                for kk in 0..16 {
                                    let a = a_s[lr][kk];
                                    for bc in 0..64 {
                                        tile_acc[lr * 64 + bc] += a * b_s[kk][bc];
                                    }
                                }
                            }
                        }
                        for lr in 0..64 {
                            let gr = row_block + lr;
                            if gr >= m {
                                continue;
                            }
                            for bc in 0..64 {
                                let gc = col_block + bc;
                                if gc >= n {
                                    continue;
                                }
                                let mut v = tile_acc[lr * 64 + bc] + layer.b[gc];
                                if relu && v < 0.0 {
                                    v = 0.0;
                                }
                                let idx = gr * n + gc;
                                if accumulate {
                                    y[idx] += v;
                                } else {
                                    y[idx] = v;
                                }
                            }
                        }
                    }
                }
                if !is_last {
                    cur = next;
                }
            }
        }

        // pf_leaf_finalize
        let inv_m = if n_members > 1 {
            1.0f32 / n_members as f32
        } else {
            1.0f32
        };
        for i in 0..count {
            let bal = &feat[i * FEAT_DIM + 2 * NUM_CLASSES..i * FEAT_DIM + 4 * NUM_CLASSES];
            let sum_row = &out_sum[i * OUT_DIM..(i + 1) * OUT_DIM];
            let dst = &mut corr[i * OUT_DIM..(i + 1) * OUT_DIM];
            if active[i] == 0 {
                if replace {
                    dst.fill(0.0);
                }
                continue;
            }
            let r = room[i];
            for j in 0..OUT_DIM {
                let mut v = sum_row[j];
                if n_members > 1 {
                    v *= inv_m;
                }
                let b = bal[j];
                let mut c = if v.is_finite() {
                    v.clamp(-r - b, 1.0 + r - b)
                } else {
                    0.0
                };
                if use_removal {
                    c += shift[i * OUT_DIM + j];
                }
                dst[j] = if replace {
                    c
                } else {
                    (1.0 - weight) * dst[j] + weight * c
                };
            }
        }
    }

    fn eq_table() -> Arc<EquityTable> {
        static T: std::sync::OnceLock<Arc<EquityTable>> = std::sync::OnceLock::new();
        T.get_or_init(|| Arc::new(EquityTable::build(300))).clone()
    }

    #[test]
    fn tiled_gpu_net_mirror_matches_shipped_v1_and_v4_cpu() {
        for name in ["v1", "v4"] {
            let net = LeafNet::load_named(Some(name)).expect("shipped net must load");
            // Non-tile-aligned batch size (71) to exercise edge tiles on M, K, and N.
            let count = 71usize;
            let mut feat = Vec::with_capacity(count * FEAT_DIM);
            let mut active = vec![1u32; count];
            active[13] = 0;
            active[70] = 0;
            let room: Vec<f32> = (0..count).map(|i| 1.5 + (i % 7) as f32).collect();
            for i in 0..count {
                let r0: Vec<f32> = (0..NUM_CLASSES)
                    .map(|h| (((i * 17 + h * 31) % 100) as f32) / 100.0)
                    .collect();
                let r1: Vec<f32> = (0..NUM_CLASSES)
                    .map(|h| (((i * 23 + h * 13) % 100) as f32) / 100.0)
                    .collect();
                let b0: Vec<f32> = (0..NUM_CLASSES)
                    .map(|h| 0.2 + 0.6 * (h as f32 / NUM_CLASSES as f32))
                    .collect();
                let b1: Vec<f32> = (0..NUM_CLASSES).map(|h| 0.95 - b0[h]).collect();
                let spot = LeafSpot {
                    range: [&r0, &r1],
                    balanced: [&b0, &b1],
                    pot_bb: 6.5 + (i % 5) as f64 * 4.0,
                    stack_bb: 40.0 + (i % 4) as f64 * 15.0,
                    rake_frac: 0.05,
                    rake_cap_bb: 3.0,
                    pot_type: i % 4,
                };
                feat.extend_from_slice(&LeafNet::features(&spot));
            }
            let cpu_raw = net.residual_batch(&feat);
            let mut gpu_corr = vec![0.123f32; count * OUT_DIM];
            let shift = vec![0.0f32; count * OUT_DIM];
            simulate_gpu_net_chunk(
                &net,
                &active,
                &feat,
                &shift,
                &room,
                false,
                true,
                1.0,
                &mut gpu_corr,
            );
            for i in 0..count {
                let bal = &feat[i * FEAT_DIM + 2 * NUM_CLASSES..i * FEAT_DIM + 4 * NUM_CLASSES];
                for j in 0..OUT_DIM {
                    let got = gpu_corr[i * OUT_DIM + j];
                    if active[i] == 0 {
                        assert_eq!(got, 0.0);
                        continue;
                    }
                    let want =
                        cpu_raw[i * OUT_DIM + j].clamp(-room[i] - bal[j], 1.0 + room[i] - bal[j]);
                    let diff = (got - want).abs();
                    assert!(
                        diff < 1e-4,
                        "net {name} leaf {i} out {j}: gpu={got} cpu={want} diff={diff}"
                    );
                }
            }
        }
    }

    #[test]
    fn leaf_static_metadata_matches_leafspot_features() {
        let cfg: PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "stack": 30.0, "posts": [0.0, 0.5, 1.0],
            "limp": true, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3,
            "add_allin": true, "rake_pct": 5.0, "rake_cap": 2.0, "realization": "leafnet",
        }))
        .unwrap();
        let s = PreflopSolver::new(cfg, eq_table()).unwrap();
        let (nodes, seats, _) = s.leaf_terminals().unwrap();
        let (meta, room, rake_scale) = s.leaf_static_metadata().unwrap();
        assert_eq!(meta.len(), nodes.len() * 10);
        assert_eq!(room.len(), nodes.len());
        assert_eq!(rake_scale.len(), nodes.len());
        let dummy = vec![0.5f32; NUM_CLASSES];
        for (k, &node) in nodes.iter().enumerate() {
            let nd = &s.nodes[node as usize];
            let stack = seats[k]
                .iter()
                .map(|&q| s.cfg.left(q as usize, nd.invested[q as usize]))
                .fold(f64::MAX, f64::min);
            let spot = LeafSpot {
                range: [&dummy, &dummy],
                balanced: [&dummy, &dummy],
                pot_bb: nd.pot,
                stack_bb: stack,
                rake_frac: s.cfg.rake_pct / 100.0,
                rake_cap_bb: s.cfg.rake_cap,
                pot_type: pot_type_for_raises(nd.raises),
            };
            let f = LeafNet::features(&spot);
            assert_eq!(&meta[k * 10..(k + 1) * 10], &f[4 * NUM_CLASSES..]);
            assert!((room[k] - (stack / nd.pot) as f32).abs() < 1e-6);
            assert!((rake_scale[k] - ((nd.pot - s.rake_of(nd.pot)) / nd.pot) as f32).abs() < 1e-6);
        }
    }
}
