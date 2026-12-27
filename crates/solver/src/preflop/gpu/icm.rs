//! ICM payoffs on the GPU. Before each traverser's terminal pass,
//! `pf_icm_prepare` (icm.cu) rewrites that traverser's pot amounts and
//! investments so the chip-EV terminal kernels return ICM values; see
//! `IcmTables` in preflop/icm.rs for the model and the CPU reference. When
//! two-player all-ins have a non-zero split-pot correction (non-linear ICM
//! payouts, bounties, or a side game), `pf_icm_split` then adds what split
//! all-ins are worth.
use super::*;

pub(super) struct IcmGpu {
    f_prepare: CudaFunction,
    f_split: CudaFunction,
    count: u32,
    d_nodes: CudaSlice<u32>,
    d_kinds: CudaSlice<i32>,
    d_pot_start: CudaSlice<u32>,
    d_masks: CudaSlice<u32>,
    d_sp_base: CudaSlice<u32>,
    d_out_start: CudaSlice<u32>,
    d_winners: CudaSlice<u32>,
    d_values: CudaSlice<f32>,
    d_bal: CudaSlice<f32>,
    d_a_pot_start: CudaSlice<u32>,
    d_a_masks: CudaSlice<u32>,
    d_a_out_start: CudaSlice<u32>,
    d_a_winners: CudaSlice<u32>,
    d_a_values: CudaSlice<f32>,
    d_weight: CudaSlice<f32>,
    d_pot: CudaSlice<f32>,
    /// The pot before rake over the pot after it.
    d_gross: CudaSlice<f32>,
    d_commit: CudaSlice<f32>,
    d_wins: CudaSlice<f32>,
    d_needs_odds: CudaSlice<u32>,
    /// All-ins between two players with a non-zero split-pot correction
    /// (none in affine ICM without bounties).
    pub(super) split_count: u32,
    d_split_terms: CudaSlice<u32>,
    d_split: CudaSlice<f32>,
    /// Chance of a split per pair of classes, the blockers' weights and the
    /// two multiplied, opponent class major.
    d_ties: CudaSlice<f32>,
    d_deals: CudaSlice<f32>,
    d_tied: CudaSlice<f32>,
}

impl IcmGpu {
    /// Device bytes the tables need, for the VRAM estimate.
    pub(super) fn bytes(s: &PreflopSolver) -> usize {
        let Some(t) = s.icm.as_ref() else { return 0 };
        let terms = t.terminal_count();
        terms * (44 + 8 * s.n)
            + t.outcomes() * (4 + 4 * s.n)
            + terms * 16 * 4
            + NUM_CLASSES * NUM_CLASSES * 4
            + if t.has_splits() {
                terms * 4 * (s.n + 1) + 3 * NUM_CLASSES * NUM_CLASSES * 4
            } else {
                0
            }
    }

    /// `sp_terms`/`sp_start` are the side-pot list as uploaded, so each
    /// side-pot terminal knows where its amounts start.
    pub(super) fn new(
        ctx: &Arc<CudaContext>,
        stream: &Arc<CudaStream>,
        s: &PreflopSolver,
        arch: &'static str,
        sp_terms: &[u32],
        sp_start: &[u32],
        sp_count: usize,
    ) -> Result<Option<Self>, String> {
        let Some(tables) = s.icm.as_ref() else {
            return Ok(None);
        };
        let flat = tables
            .flat(s)
            .ok_or("an ICM terminal has more than eight pots")?;
        let mut sp_pos = std::collections::HashMap::new();
        for i in 0..sp_count {
            sp_pos.insert(sp_terms[i], sp_start[i]);
        }
        let mut sp_base = Vec::with_capacity(flat.nodes.len());
        for (t, &node) in flat.nodes.iter().enumerate() {
            sp_base.push(if flat.kinds[t] == 2 {
                *sp_pos
                    .get(&node)
                    .ok_or("side-pot terminal missing from the GPU side-pot list")?
            } else {
                0
            });
        }
        static PTX: std::sync::OnceLock<Result<cudarc::nvrtc::Ptx, String>> =
            std::sync::OnceLock::new();
        let ptx = PTX
            .get_or_init(|| {
                cudarc::nvrtc::compile_ptx_with_opts(
                    include_str!("icm.cu"),
                    cudarc::nvrtc::CompileOptions {
                        arch: Some(arch),
                        ..Default::default()
                    },
                )
                .map_err(e)
            })
            .clone()?;
        let module = ctx.load_module(ptx).map_err(e)?;
        let nonempty = |v: &[u32]| if v.is_empty() { vec![0u32] } else { v.to_vec() };
        let nonempty_f = |v: &[f32]| if v.is_empty() { vec![0f32] } else { v.to_vec() };
        // Tables of 169 x 169 that only a game with split terms reads.
        let (mut ties, mut deals, mut tied) = (vec![0f32], vec![0f32], vec![0f32]);
        if !flat.split_terms.is_empty() {
            ties = crate::preflop::equity::TieTable::standard().t.clone();
            deals = if s.cfg.card_removal {
                crate::preflop::removal::weights_by_opponent().to_vec()
            } else {
                vec![1.0; ties.len()]
            };
            tied = ties.iter().zip(&deals).map(|(t, d)| t * d).collect();
        }
        Ok(Some(Self {
            f_split: module.load_function("pf_icm_split").map_err(e)?,
            split_count: flat.split_terms.len() as u32,
            d_split_terms: stream.clone_htod(&nonempty(&flat.split_terms)).map_err(e)?,
            d_split: stream.clone_htod(&nonempty_f(&flat.split)).map_err(e)?,
            d_ties: stream.clone_htod(&ties).map_err(e)?,
            d_deals: stream.clone_htod(&deals).map_err(e)?,
            d_tied: stream.clone_htod(&tied).map_err(e)?,
            f_prepare: module.load_function("pf_icm_prepare").map_err(e)?,
            count: flat.nodes.len() as u32,
            d_nodes: stream.clone_htod(&nonempty(&flat.nodes)).map_err(e)?,
            d_kinds: stream
                .clone_htod(if flat.kinds.is_empty() {
                    &[0i32][..]
                } else {
                    &flat.kinds
                })
                .map_err(e)?,
            d_pot_start: stream.clone_htod(&flat.pot_start).map_err(e)?,
            d_masks: stream.clone_htod(&nonempty(&flat.masks)).map_err(e)?,
            d_sp_base: stream.clone_htod(&nonempty(&sp_base)).map_err(e)?,
            d_out_start: stream.clone_htod(&flat.out_start).map_err(e)?,
            d_winners: stream.clone_htod(&nonempty(&flat.winners)).map_err(e)?,
            d_values: stream
                .clone_htod(if flat.values.is_empty() {
                    &[0f32][..]
                } else {
                    &flat.values
                })
                .map_err(e)?,
            d_bal: stream.clone_htod(&flat.bal).map_err(e)?,
            d_a_pot_start: stream.clone_htod(&flat.a_pot_start).map_err(e)?,
            d_a_masks: stream.clone_htod(&nonempty(&flat.a_masks)).map_err(e)?,
            d_a_out_start: stream.clone_htod(&flat.a_out_start).map_err(e)?,
            d_a_winners: stream.clone_htod(&nonempty(&flat.a_winners)).map_err(e)?,
            d_a_values: stream.clone_htod(&nonempty_f(&flat.a_values)).map_err(e)?,
            d_weight: stream.clone_htod(&nonempty_f(&flat.weight)).map_err(e)?,
            d_pot: stream.clone_htod(&nonempty_f(&flat.pot)).map_err(e)?,
            d_gross: stream.clone_htod(&nonempty_f(&flat.gross)).map_err(e)?,
            d_commit: stream.clone_htod(&nonempty_f(&flat.commit)).map_err(e)?,
            d_wins: stream.clone_htod(&nonempty_f(&flat.wins)).map_err(e)?,
            d_needs_odds: stream.clone_htod(&nonempty(&flat.needs_odds)).map_err(e)?,
        }))
    }
}

impl PreflopGpu {
    /// Point traverser p's terminal money at its ICM coefficients.
    pub(super) fn icm_prepare(&mut self, p: i32) -> Result<(), String> {
        let Some(icm) = &self.icm else { return Ok(()) };
        if icm.count == 0 {
            return Ok(());
        }
        let has_split = (icm.split_count > 0) as i32;
        unsafe {
            self.stream
                .launch_builder(&icm.f_prepare)
                .arg(&icm.count)
                .arg(&p)
                .arg(&self.np)
                .arg(&icm.d_nodes)
                .arg(&icm.d_kinds)
                .arg(&icm.d_pot_start)
                .arg(&icm.d_masks)
                .arg(&icm.d_sp_base)
                .arg(&icm.d_out_start)
                .arg(&icm.d_winners)
                .arg(&icm.d_values)
                .arg(&icm.d_bal)
                .arg(&self.d_live)
                .arg(&self.d_reach_src)
                .arg(&self.d_reach)
                .arg(&self.d_reach_mass)
                .arg(&icm.d_a_pot_start)
                .arg(&icm.d_a_masks)
                .arg(&icm.d_a_out_start)
                .arg(&icm.d_a_winners)
                .arg(&icm.d_a_values)
                .arg(&icm.d_weight)
                .arg(&icm.d_pot)
                .arg(&icm.d_commit)
                .arg(&icm.d_wins)
                .arg(&has_split)
                .arg(&icm.d_split)
                .arg(&icm.d_ties)
                .arg(&icm.d_gross)
                .arg(&icm.d_needs_odds)
                .arg(&mut self.d_pots)
                .arg(&mut self.d_potg)
                .arg(&mut self.d_inv)
                .arg(&mut self.d_sp_amount)
                .launch(LaunchConfig {
                    grid_dim: (icm.count, 1, 1),
                    block_dim: (128, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
        }
        Ok(())
    }

    /// Add what split all-ins are worth to traverser p, when split-pot
    /// corrections are active. Runs after the showdown kernels, before
    /// blockers rescale.
    pub(super) fn icm_split(&mut self, p: i32) -> Result<(), String> {
        let Some(icm) = &self.icm else { return Ok(()) };
        if icm.split_count == 0 {
            return Ok(());
        }
        let count = icm.split_count as i32;
        unsafe {
            self.stream
                .launch_builder(&icm.f_split)
                .arg(&icm.d_split_terms)
                .arg(&count)
                .arg(&p)
                .arg(&self.np)
                .arg(&icm.d_nodes)
                .arg(&icm.d_split)
                .arg(&self.d_live)
                .arg(&icm.d_deals)
                .arg(&icm.d_tied)
                .arg(&self.d_reach_src)
                .arg(&self.d_reach)
                .arg(&self.d_reach_mass)
                .arg(&self.d_val_slot)
                .arg(&mut self.d_val)
                .launch(LaunchConfig {
                    grid_dim: (icm.split_count, 1, 1),
                    block_dim: (192, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
        }
        Ok(())
    }
}
