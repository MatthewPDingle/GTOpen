//! The heads-up Leafnet refresh on the card (leafnet.cu, net.cu): features
//! from `d_reach` / `d_reach_mass` / `d_eq_cache`, the net, and its output
//! into `d_leaf_corr`, so a refresh neither downloads the solve nor runs the
//! net on the host. The normal plan prices every learned flop after one
//! average-strategy down pass; large-game mode, whose reaches come and go
//! with the parts of the tree, prices each part's while that part is in
//! place (`Refresh`, large_game.rs).
use super::{
    super::leafnet::{LeafNet, INPUTS},
    leaf_icm::PayoutGpu,
    net::NetGpu,
    *,
};

const FEAT_DIM: usize = INPUTS;
const OUT_DIM: usize = 2 * NUM_CLASSES;

/// Which net a pass over the average strategies runs at the learned flops.
#[derive(Clone, Copy, Debug)]
pub(super) enum Refresh {
    /// The heads-up net: its output replaces the corrections, or is blended
    /// into them with `weight`.
    HeadsUp { replace: bool, weight: f32 },
    /// The three-player net (leaf3.rs).
    ThreePlayers,
}

pub(super) struct LeafNetGpu {
    f_features: CudaFunction,
    f_finalize: CudaFunction,
    /// The net the weights on the card came from.
    source: Arc<LeafNet>,
    net: NetGpu,
    // Per-leaf static metadata (leaf_nterms entries).
    d_meta: CudaSlice<f32>,
    d_room: CudaSlice<f32>,
    d_rake_scale: CudaSlice<f32>,
    /// The payout net of a tournament game (leaf_icm.rs).
    payout: Option<PayoutGpu>,
    /// What one chunk's corrections get on top of the net's output: the
    /// blockers' shift and the payout net's (one float without either).
    d_shift: CudaSlice<f32>,
    /// Single-float root-weighted correction shift accumulator (bb) from the last refresh.
    d_drift_bb: CudaSlice<f32>,
    last_drift_bb: f64,
    /// The corrections the solve iterates on, kept in host memory while a
    /// measurement prices with the net's newest output: only a check away
    /// from the refresh schedule needs them kept, and on a big game they are
    /// a gigabyte the card's plan has no room for.
    aside: Option<Vec<f32>>,
    // Sync / measurement state between device `d_leaf_corr` and host `s.leaf`.
    corr_host_dirty: bool,
    latest_matches_corr: bool,
    fresh_at: Option<u32>,
    measuring: bool,
    saved_latest_matches_corr: bool,
    saved_fresh_at: Option<u32>,
}

impl LeafNetGpu {
    fn shift_len(s: &PreflopSolver, chunk: usize) -> usize {
        if s.cfg.card_removal || s.leaf_payout_net().is_some() {
            chunk * OUT_DIM
        } else {
            1
        }
    }

    /// Device bytes of the weights, the leaves' static numbers and one
    /// chunk's scratch (0 when the host has to refresh this game).
    pub(super) fn bytes(s: &PreflopSolver) -> usize {
        if !s.leaf_can_run_on_gpu() {
            return 0;
        }
        let (Some((nodes, _, _)), Some(net)) = (s.leaf_terminals(), s.leaf_net_arc()) else {
            return 0;
        };
        let n = nodes.len();
        let meta = n * 12; // 10 inputs + room + rake_scale
        let shift = Self::shift_len(s, NetGpu::chunk_of(n));
        NetGpu::bytes(&net.member_refs(), FEAT_DIM, OUT_DIM, n)
            + (meta + shift) * 4
            + s.leaf_payout_net().map_or(0, PayoutGpu::bytes)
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
        let Some(source) = s.leaf_net_arc() else {
            return Ok(None);
        };
        let Some((meta, room, rake_scale)) = s.leaf_static_metadata() else {
            return Ok(None);
        };
        let n = nodes.len();
        if n == 0 {
            return Ok(None);
        }
        static PROGRAM: KeptModule = KeptModule::new();
        let module = PROGRAM.get(ctx, arch, include_str!("leafnet.cu"))?;
        let net = NetGpu::new(
            ctx,
            stream,
            &source.member_refs(),
            FEAT_DIM,
            OUT_DIM,
            n,
            arch,
        )?;
        let shift_len = Self::shift_len(s, net.chunk);
        let payout = match s.leaf_payout_net() {
            Some(p) => Some(PayoutGpu::new(ctx, stream, p, arch)?),
            None => None,
        };
        Ok(Some(Self {
            f_features: module.load_function("pf_leaf_features").map_err(e)?,
            f_finalize: module.load_function("pf_leaf_finalize").map_err(e)?,
            source: source.clone(),
            net,
            d_meta: stream.clone_htod(&meta).map_err(e)?,
            d_room: stream.clone_htod(&room).map_err(e)?,
            d_rake_scale: stream.clone_htod(&rake_scale).map_err(e)?,
            payout,
            d_shift: stream.alloc_zeros::<f32>(shift_len).map_err(e)?,
            d_drift_bb: stream.alloc_zeros::<f32>(1).map_err(e)?,
            last_drift_bb: 0.0,
            aside: None,
            corr_host_dirty: false,
            latest_matches_corr: false,
            fresh_at: None,
            measuring: false,
            saved_latest_matches_corr: false,
            saved_fresh_at: None,
        }))
    }

    fn matches_net(&self, s: &PreflopSolver) -> bool {
        let payout = match (&self.payout, s.leaf_payout_net()) {
            (Some(card), Some(host)) => card.is(&host.net),
            (card, host) => card.is_none() && host.is_none(),
        };
        payout
            && s.leaf_net_arc()
                .is_some_and(|arc| Arc::ptr_eq(arc, &self.source))
    }

    pub(super) fn reset_on_host_upload(&mut self) {
        self.corr_host_dirty = false;
        self.latest_matches_corr = false;
        self.fresh_at = None;
        self.measuring = false;
        self.aside = None;
    }
}

impl PreflopGpu {
    /// True when Leafnet refreshes and measurements can run directly on the
    /// device without downloading arenas to the CPU.
    pub fn can_refresh_leaf_gpu(&self, s: &PreflopSolver) -> bool {
        self.rnr.is_none()
            && self.leaf_nterms > 0
            && s.leaf_can_run_on_gpu()
            && self.leaf_gpu.as_ref().is_some_and(|lg| lg.matches_net(s))
    }

    /// Run a net on the average strategies the card holds, at every learned
    /// flop it prices. Returns when the card is done.
    pub(super) fn refresh_learned_flops(&mut self, refresh: Refresh) -> Result<(), String> {
        if self.large.is_some() {
            self.large_refresh(refresh)?;
        } else {
            // Fills d_reach, d_reach_mass, the rank masses and d_eq_cache.
            self.down(1, -1)?;
            match refresh {
                Refresh::HeadsUp { replace, weight } => {
                    let all = self.leaf_nterms as usize;
                    self.eval_leaf_net(0, all, None, replace, weight)?;
                }
                Refresh::ThreePlayers => {
                    let all = self.leaf3.as_ref().map_or(0, |l| l.terminals());
                    self.eval_leaf3_net(0, all)?;
                }
            }
        }
        self.stream.synchronize().map_err(e)
    }

    /// The heads-up net's output for the learned leaves `first..first +
    /// total` into `d_leaf_corr`, from the reaches, totals and equity cache
    /// of an average-strategy down pass. `part`: the slot tables the cache
    /// was filled by, where the tree is worked through in parts.
    pub(super) fn eval_leaf_net(
        &mut self,
        first: usize,
        total: usize,
        part: Option<&large_game::Tables>,
        replace: bool,
        weight: f32,
    ) -> Result<(), String> {
        if total == 0 {
            return Ok(());
        }
        let use_removal = i32::from(self.removal.is_some());
        let (eq_w, rank_mass) = match &self.removal {
            Some(r) => (&r.d_eq_w, &r.d_rank_mass),
            None => (&self.d_eq, &self.d_reach_mass),
        };
        let (eq_slots, eq_stride) = match part {
            Some(t) => (
                self.d_eq_slots.slice(t.slots_at..t.slots_at + t.nblocks),
                (t.union * NUM_CLASSES) as u64,
            ),
            None => (
                self.d_eq_slots.slice(0..self.d_eq_slots.len()),
                self.eq_cache_stride,
            ),
        };
        let lg = self
            .leaf_gpu
            .as_mut()
            .ok_or_else(|| "GPU Leafnet not initialized".to_string())?;
        let members = lg.net.members();
        let rep_flag = i32::from(replace);

        for start in (first..first + total).step_by(lg.net.chunk) {
            let count = (first + total - start).min(lg.net.chunk);
            let count_u32 = count as u32;
            let terms = self.d_leaf_terms.slice(start..start + count);
            let seats = self.d_leaf_seats.slice(2 * start..2 * (start + count));
            let meta = lg.d_meta.slice(10 * start..10 * (start + count));
            let rake_scale = lg.d_rake_scale.slice(start..start + count);
            let room = lg.d_room.slice(start..start + count);
            let mut corr_slice = self
                .d_leaf_corr
                .slice_mut(start * OUT_DIM..(start + count) * OUT_DIM);
            let per_leaf = || LaunchConfig {
                grid_dim: (count_u32, 1, 1),
                block_dim: (192, 1, 1),
                shared_mem_bytes: 0,
            };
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
                    .arg(&eq_slots)
                    .arg(&self.d_eq_cache)
                    .arg(&self.use_eq_cache)
                    .arg(&eq_stride)
                    .arg(&use_removal)
                    .arg(eq_w)
                    .arg(rank_mass)
                    .arg(&mut lg.net.d_active)
                    .arg(&mut lg.net.d_feat)
                    .arg(&mut lg.d_shift)
                    .launch(per_leaf())
                    .map_err(e)?;
            }
            lg.net.run(&self.stream, count)?;
            if let Some(p) = &lg.payout {
                let add = self.removal.is_some();
                p.run(
                    &self.stream,
                    &lg.net,
                    &room,
                    start,
                    count,
                    add,
                    &mut lg.d_shift,
                )?;
            }
            let use_shift = i32::from(self.removal.is_some() || lg.payout.is_some());
            unsafe {
                self.stream
                    .launch_builder(&lg.f_finalize)
                    .arg(&lg.net.d_active)
                    .arg(&lg.net.d_feat)
                    .arg(&lg.net.d_out)
                    .arg(&lg.d_shift)
                    .arg(&room)
                    .arg(&terms)
                    .arg(&seats)
                    .arg(&self.np)
                    .arg(&self.d_potg)
                    .arg(&self.d_reach_src)
                    .arg(&self.d_reach)
                    .arg(&self.d_reach_mass)
                    .arg(&count_u32)
                    .arg(&members)
                    .arg(&use_shift)
                    .arg(&rep_flag)
                    .arg(&weight)
                    .arg(&mut corr_slice)
                    .arg(&mut lg.d_drift_bb)
                    .launch(per_leaf())
                    .map_err(e)?;
            }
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
        if let Some(lg) = self.leaf_gpu.as_mut() {
            self.stream.memset_zeros(&mut lg.d_drift_bb).map_err(e)?;
        }
        self.refresh_learned_flops(Refresh::HeadsUp { replace, weight })?;
        s.leaf_record_gpu_refresh(iteration);
        self.leaf_version = s.leaf_version();
        if let Some(lg) = self.leaf_gpu.as_mut() {
            lg.last_drift_bb = self.stream.clone_dtoh(&lg.d_drift_bb).map_err(e)?[0] as f64;
            lg.corr_host_dirty = true;
            lg.latest_matches_corr = replace;
            lg.fresh_at = Some(iteration);
        }
        Ok(true)
    }

    /// Root-weighted correction shift (bb) measured during the last GPU HU Leafnet refresh.
    pub fn last_leaf_drift_bb(&self) -> f64 {
        self.leaf_gpu.as_ref().map_or(0.0, |lg| lg.last_drift_bb)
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
        let Some(lg) = self.leaf_gpu.as_mut() else {
            return Ok(false);
        };
        if !lg.measuring && lg.latest_matches_corr && lg.fresh_at == Some(iteration) {
            return Ok(true);
        }
        // Keep the solve's active (possibly blended) corrections.
        if !lg.measuring {
            lg.aside = Some(self.stream.clone_dtoh(&self.d_leaf_corr).map_err(e)?);
            lg.saved_latest_matches_corr = lg.latest_matches_corr;
            lg.saved_fresh_at = lg.fresh_at;
            lg.measuring = true;
        }
        self.refresh_learned_flops(Refresh::HeadsUp {
            replace: true,
            weight: 1.0,
        })?;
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
        if let Some(aside) = lg.aside.as_ref() {
            self.stream
                .memcpy_htod(aside, &mut self.d_leaf_corr)
                .map_err(e)?;
            self.stream.synchronize().map_err(e)?;
        }
        lg.aside = None;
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
        self.leaf3_mark_moved();
    }

    /// Copy the device's current corrections, both nets', into the host
    /// `PreflopSolver` when a snapshot is published (checkpoint, preview,
    /// stop, or fallback).
    pub fn sync_leaf_corr_to_cpu(&mut self, s: &mut PreflopSolver) -> Result<(), String> {
        self.sync_leaf3_corr_to_cpu(s)?;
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
    /// unblended Leafnet output at `iteration`, and the three-player
    /// corrections with that net's, so `s.leaf_settle(false)` is a no-op.
    /// False when the heads-up net has to be settled on the host.
    pub fn leaf_settle_on_gpu(
        &mut self,
        s: &mut PreflopSolver,
        iteration: u32,
    ) -> Result<bool, String> {
        self.leaf3_settle_on_gpu(s, iteration)?;
        if !self.can_refresh_leaf_gpu(s) {
            return Ok(false);
        }
        self.leaf_measure_end_on_gpu(s)?;
        let need_eval = self
            .leaf_gpu
            .as_ref()
            .is_some_and(|lg| !lg.latest_matches_corr || lg.fresh_at != Some(iteration));
        if need_eval {
            self.refresh_learned_flops(Refresh::HeadsUp {
                replace: true,
                weight: 1.0,
            })?;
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

    /// Exact host mirror of `pf_net_normalize`, tiled 64x64x16 `pf_net_linear`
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
            // pf_net_normalize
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
            // pf_net_linear (tiled 64x64x16)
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
