//! ICM payoffs on the GPU. Before each traverser's terminal pass,
//! `pf_icm_prepare` (icm.cu) rewrites that traverser's pot amounts and
//! investments so the chip-EV terminal kernels return ICM values; see
//! `IcmTables` in preflop/icm.rs for the model and the CPU reference. When
//! two-player all-ins have a non-zero split-pot correction (non-linear ICM
//! payouts, bounties, or a side game), `pf_icm_split` then adds what split
//! all-ins are worth.
use super::*;

/// The kernels. With `project` the players' odds against each other are worked
/// out once for all terminals ([`Projection`]).
pub(super) fn kernels(project: bool) -> &'static str {
    if project {
        concat!("#define PF_ICM_PROJECT\n", include_str!("icm.cu"))
    } else {
        include_str!("icm.cu")
    }
}

pub(super) struct IcmGpu {
    f_prepare: CudaFunction,
    projection: Option<(CudaFunction, Projection)>,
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
    /// Chance of a split, the blockers' weights and the two multiplied.
    /// Only the first table is transposed for projected range products.
    d_ties: CudaSlice<f32>,
    d_deals: CudaSlice<f32>,
    d_tied: CudaSlice<f32>,
}

/// One row per (first reach block, win/split table). Group rows by the
/// seat whose policy determines that block, for alternating updates.
struct Projection {
    keys: CudaSlice<u32>,
    slots: CudaSlice<u32>,
    rows: CudaSlice<f32>,
    by_seat: Vec<std::ops::Range<usize>>,
}

impl Projection {
    fn new(
        stream: &Arc<CudaStream>,
        s: &PreflopSolver,
        flat: &crate::preflop::icm::IcmFlat,
        sources: &[u32],
        spare: usize,
    ) -> Option<Self> {
        let blocks = s.nodes.len() + s.n - 1;
        let spare = spare.checked_sub(256 * 1024 * 1024)?;
        if blocks > u32::MAX as usize / 2 || 2 * blocks * 4 > spare {
            return None;
        }
        let mut slots = vec![u32::MAX; 2 * blocks];
        let mut owners = vec![Vec::new(); s.n];
        for (t, &node) in flat.nodes.iter().enumerate() {
            let mut live = s.nodes[node as usize].live;
            let win = flat.needs_odds[t] != 0;
            let split = live.count_ones() == 2
                && !flat.split.is_empty()
                && (0..s.n).any(|p| live & (1 << p) == 0 && flat.split[t * s.n + p] != 0.);
            if !win && !split {
                continue;
            }
            // Pairs are in ascending seat order. Removing a traverser
            // can only shrink this set of possible left operands.
            while live.count_ones() >= 2 {
                let seat = live.trailing_zeros() as usize;
                live &= live - 1;
                let source = sources[node as usize * s.n + seat];
                for (i, needed) in [win, split].into_iter().enumerate() {
                    let key = 2 * source + i as u32;
                    if needed && slots[key as usize] == u32::MAX {
                        slots[key as usize] = 0;
                        owners[seat].push(key);
                    }
                }
            }
        }
        let mut keys = Vec::new();
        let mut by_seat = Vec::with_capacity(s.n);
        for owner in owners {
            let start = keys.len();
            for key in owner {
                slots[key as usize] = keys.len() as u32;
                keys.push(key);
            }
            by_seat.push(start..keys.len());
        }
        let bytes = (slots.len() + keys.len() * (1 + NUM_CLASSES)) * 4;
        if keys.is_empty() || bytes > spare {
            return None;
        }
        Some(Self {
            keys: stream.clone_htod(&keys).ok()?,
            slots: stream.clone_htod(&slots).ok()?,
            rows: stream.alloc_zeros(keys.len() * NUM_CLASSES).ok()?,
            by_seat,
        })
    }
}

fn transpose(table: &mut [f32]) {
    for j in 0..NUM_CLASSES {
        for h in 0..j {
            table.swap(j * NUM_CLASSES + h, h * NUM_CLASSES + j);
        }
    }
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

    /// `sp` is the side-pot list as uploaded, so each
    /// side-pot terminal knows where its amounts start.
    pub(super) fn new(
        ctx: &Arc<CudaContext>,
        stream: &Arc<CudaStream>,
        s: &PreflopSolver,
        arch: &'static str,
        sp: &SidePots,
        sources: &[u32],
        spare: usize,
    ) -> Result<Option<Self>, String> {
        let Some(tables) = s.icm.as_ref() else {
            return Ok(None);
        };
        let mut flat = tables
            .flat(s)
            .ok_or("an ICM terminal has more than eight pots")?;
        let mut sp_pos = std::collections::HashMap::new();
        for i in 0..sp.count {
            sp_pos.insert(sp.terms[i], sp.start[i]);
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
        let projection = Projection::new(stream, s, &flat, sources, spare);
        static PTX: [std::sync::OnceLock<Result<crate::device::nvrtc::Ptx, String>>; 2] =
            [const { std::sync::OnceLock::new() }; 2];
        let ptx = PTX[projection.is_some() as usize]
            .get_or_init(|| {
                crate::device::nvrtc::compile_ptx_with_opts(
                    kernels(projection.is_some()),
                    crate::device::nvrtc::CompileOptions {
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
            if projection.is_some() {
                transpose(&mut ties);
            }
        }
        let projection = if let Some(plan) = projection {
            transpose(&mut flat.bal);
            Some((module.load_function("pf_icm_project").map_err(e)?, plan))
        } else {
            None
        };
        Ok(Some(Self {
            projection,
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
    /// Walk the kernel's actual seat masks, including branches that the
    /// current strategy never reaches. Each lookup must have the right
    /// owner, otherwise an alternating update can leave that row stale.
    #[cfg(test)]
    pub(super) fn check_icm_lookups(&self, s: &PreflopSolver) {
        let (_, plan) = self.icm.as_ref().unwrap().projection.as_ref().unwrap();
        let keys = self.stream.clone_dtoh(&plan.keys).unwrap();
        let slots = self.stream.clone_dtoh(&plan.slots).unwrap();
        let src = self.stream.clone_dtoh(&self.d_reach_src).unwrap();
        let flat = s.icm.as_ref().unwrap().flat(s).unwrap();
        let (mut pairs, mut folded) = (0, 0);
        for (t, &nd) in flat.nodes.iter().enumerate() {
            let live = s.nodes[nd as usize].live;
            for p in 0..s.n {
                let out = live & (1 << p) == 0;
                let others = live & !(1 << p);
                let win = flat.needs_odds[t] & (1 << p) != 0;
                let split = out
                    && others.count_ones() == 2
                    && !flat.split_terms.is_empty()
                    && flat.split[t * s.n + p] != 0.;
                for q in 0..s.n {
                    let later = (others >> (q + 1)).count_ones();
                    if later == 0 || others & (1 << q) == 0 {
                        continue;
                    }
                    for (i, need) in [win, split].into_iter().enumerate() {
                        if !need {
                            continue;
                        }
                        let key = 2 * src[nd as usize * s.n + q] + i as u32;
                        let slot = slots[key as usize] as usize;
                        assert!(plan.by_seat[q].contains(&slot));
                        assert_eq!(keys[slot], key);
                        pairs += later;
                        if out {
                            folded += later;
                        }
                    }
                }
            }
        }
        eprintln!(
            "ICM dense pairs={pairs} folded={folded} rows={}",
            keys.len()
        );
    }

    #[cfg(test)]
    pub(super) fn icm_rows(&self) -> usize {
        self.icm
            .as_ref()
            .and_then(|i| i.projection.as_ref())
            .map_or(0, |(_, plan)| plan.keys.len())
    }

    // Checks and the first update of a round need every row. Each later
    // update only needs to refresh the previous learning seat's rows.
    pub(super) fn icm_project(&mut self, changed: Option<usize>) -> Result<(), String> {
        #[cfg(test)]
        if self.icm_rows() != 0 {
            self.phase_mark("icm_project", -1)?;
        }
        let Some(icm) = &mut self.icm else {
            return Ok(());
        };
        let Some((project, plan)) = &mut icm.projection else {
            return Ok(());
        };
        let range = changed.map_or(0..plan.keys.len(), |q| plan.by_seat[q].clone());
        if range.is_empty() {
            return Ok(());
        }
        let keys = plan.keys.slice(range.clone());
        let mut rows = plan
            .rows
            .slice_mut(range.start * NUM_CLASSES..range.end * NUM_CLASSES);
        unsafe {
            self.stream
                .launch_builder(project)
                .arg(&keys)
                .arg(&icm.d_bal)
                .arg(&icm.d_ties)
                .arg(&self.d_reach)
                .arg(&self.d_reach_mass)
                .arg(&mut rows)
                .launch(LaunchConfig {
                    grid_dim: (range.len() as u32, 1, 1),
                    block_dim: (192, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
        }
        Ok(())
    }

    /// Point traverser p's terminal money at its ICM coefficients.
    pub(super) fn icm_prepare(&mut self, p: i32) -> Result<(), String> {
        let Some(icm) = &self.icm else { return Ok(()) };
        if icm.count == 0 {
            return Ok(());
        }
        let has_split = (icm.split_count > 0) as i32;
        unsafe {
            let mut prepare = self.stream.launch_builder(&icm.f_prepare);
            prepare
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
                .arg(&icm.d_needs_odds);
            if let Some((_, plan)) = &icm.projection {
                prepare.arg(&plan.slots).arg(&plan.rows);
            }
            prepare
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
