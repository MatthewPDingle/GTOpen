//! Safe subgame re-solving gadgets for two-player postflop spots:
//!
//! - [`SafeResolveMode::Resolving`] (Moravcik et al., 2016): per-hand
//!   `{ALT, ENTER}` gadget ensuring no opponent hand exceeds its baseline
//!   alternative value.
//! - [`SafeResolveMode::Maxmargin`] (Brown & Sandholm, 2017): maximizes the
//!   minimum per-hand safety margin `min_j (alt_ev[j] - v_sub_br[j])` via a
//!   gadget where the opponent chooses which hand to enter with.
//! - [`SafeResolveMode::ReachMaxmargin`] (Brown & Sandholm, 2017): Maxmargin
//!   augmented with non-negative per-hand upstream opponent gifts `gifts[j]`
//!   (`alt_eff[j] = alt_values[j] + gifts[j]`), maximizing
//!   `min_j (alt_values[j] + gifts[j] - v_sub_br[j])`.
//!
//! Disabled by default (`Solver::safe_resolve` is `None`), leaving ordinary
//! solves untouched and bit-for-bit identical. In zero-sum ChipEV spots the
//! gadgets solve exact zero-sum minimax problems; on non-zero-sum spots
//! (raked, ICM, knockout, or side games) they solve the corresponding
//! general-sum augmented game rather than a strict zero-sum minimax problem.
//! Compatible with both `Storage::F32` and `Storage::Compressed`.

use serde::{Deserialize, Serialize};

use crate::{
    cfr::{Algorithm, Discounts, Solver},
    game::{fold_cfv, Dealt},
    scratch::Buf,
};

/// Safe subgame re-solving formulation.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SafeResolveMode {
    /// Per-hand `{ALT, ENTER}` gadget (Moravcik et al., 2016).
    Resolving,
    /// Maximize minimum per-hand safety margin across active opponent hands
    /// (Brown & Sandholm, 2017).
    Maxmargin,
    /// Maximize minimum safety margin with non-negative per-hand upstream
    /// opponent gifts `alt_eff[j] = alt_values[j] + gifts[j]`
    /// (Brown & Sandholm, 2017).
    ReachMaxmargin,
}

/// Configuration for safe subgame re-solving against a fixed opponent
/// alternative-value vector.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SafeResolveConfig {
    /// Opponent (villain) seat index (`0` = OOP, `1` = IP). Hero is `1 - villain`.
    pub villain: usize,
    /// Gadget formulation.
    pub mode: SafeResolveMode,
    /// Baseline alternative EV for each hand in `spot.hands[villain]`, in the
    /// solver's internal root-centered utility units (chip delta from an even
    /// pot split in ChipEV, or prize-equivalent bb delta in ICM/bounty spots).
    /// See [`Solver::villain_root_alt_values`] and
    /// [`Solver::safe_resolve_from_display_evs`].
    pub alt_values: Vec<f64>,
    /// Optional non-negative upstream opponent gifts (same length and units as
    /// `alt_values`), used only by [`SafeResolveMode::ReachMaxmargin`]. Empty
    /// means zero gifts (equivalent to [`SafeResolveMode::Maxmargin`]).
    #[serde(default)]
    pub gifts: Vec<f64>,
}

impl SafeResolveConfig {
    /// Construct a [`SafeResolveMode::Resolving`] configuration.
    pub fn resolving(villain: usize, alt_values: Vec<f64>) -> Self {
        Self {
            villain,
            mode: SafeResolveMode::Resolving,
            alt_values,
            gifts: Vec::new(),
        }
    }

    /// Construct a [`SafeResolveMode::Maxmargin`] configuration.
    pub fn maxmargin(villain: usize, alt_values: Vec<f64>) -> Self {
        Self {
            villain,
            mode: SafeResolveMode::Maxmargin,
            alt_values,
            gifts: Vec::new(),
        }
    }

    /// Construct a [`SafeResolveMode::ReachMaxmargin`] configuration with
    /// per-hand non-negative upstream gifts.
    pub fn reach_maxmargin(villain: usize, alt_values: Vec<f64>, gifts: Vec<f64>) -> Self {
        Self {
            villain,
            mode: SafeResolveMode::ReachMaxmargin,
            alt_values,
            gifts,
        }
    }

    /// Attach upstream gifts (for [`SafeResolveMode::ReachMaxmargin`]).
    pub fn with_gifts(mut self, gifts: Vec<f64>) -> Self {
        self.gifts = gifts;
        self
    }
}

/// Safety and convergence diagnostics for a safe-resolved subgame.
///
/// Margins and `baseline_alt_ev` are measured against the effective
/// alternative values `alt_eff[j] = alt_values[j] + gifts[j]` (equal to
/// `alt_values[j]` when `gifts` is empty).
#[derive(Debug, Clone, Serialize)]
pub struct SafeResolveReport {
    pub mode: SafeResolveMode,
    pub hero: usize,
    pub villain: usize,
    /// Minimum safety margin `min_j (alt_eff[j] - villain_br_ev[j])` across
    /// active villain hands (`>= 0` means no hand beats its effective
    /// alternative value).
    pub min_margin: f64,
    /// Maximum gain above effective baseline `max_j (villain_br_ev[j] - alt_eff[j])`
    /// across active villain hands (`<= 0` means strictly safe).
    pub max_villain_gain_over_alt: f64,
    /// Reach-weighted average safety margin across active villain hands.
    pub avg_margin: f64,
    /// Villain's overall best-response EV over the original root ranges
    /// (internal utility units).
    pub villain_br_ev: f64,
    /// Reach-weighted effective alternative EV over the original root ranges
    /// (internal utility units).
    pub baseline_alt_ev: f64,
    /// Exploitability of the gadget game in chips (or bb-equivalents for ICM).
    pub gadget_exploitability: f64,
    /// Per-hand safety margin `alt_eff[j] - villain_br_ev[j]` aligned with
    /// `spot.hands[villain]` (`NaN` for zero-reach or zero-mass hands).
    pub hand_margins: Vec<f64>,
}

pub(crate) struct SafeResolveState {
    pub(crate) config: SafeResolveConfig,
    /// Effective per-hand alternative values `alt_values[j] + gifts[j]`
    /// aligned with `spot.hands[villain]`.
    alt_eff: Vec<f64>,
    /// Active villain hand indices (`weight > 0` and compatible hero mass > 0).
    active: Vec<usize>,
    /// Compatible hero reach mass `M_v[j]` for every villain hand `j`.
    compat_mass: Vec<f64>,
    /// Root `pair_weight_sum` used to keep effective reaches on the same
    /// numeric scale as ordinary solves.
    pair_sum: f64,
    /// True if enabling this gadget disabled `Solver::use_isomorphism`.
    disabled_iso: bool,
    /// Gadget cumulative regrets:
    /// - `Maxmargin` / `ReachMaxmargin`: length `active.len()` (one public
    ///   root decision over active hands).
    /// - `Resolving`: length `2 * active.len()` (`[alt_0, enter_0, ...]`).
    regrets: Vec<f64>,
    /// Gadget cumulative strategy sums (same layout as `regrets`).
    strat_sum: Vec<f64>,
    /// PCFR+ last instantaneous gadget regrets (same layout as `regrets`).
    preds: Vec<f64>,
}

impl SafeResolveState {
    fn new(solver: &Solver, config: SafeResolveConfig) -> Result<(Self, bool), String> {
        if config.villain > 1 {
            return Err(format!(
                "safe resolve villain must be 0 or 1, got {}",
                config.villain
            ));
        }
        let spot = &*solver.spot;
        let v = config.villain;
        let nv = spot.hands[v].len();
        if config.alt_values.len() != nv {
            return Err(format!(
                "alt_values length {} does not match villain hand count {}",
                config.alt_values.len(),
                nv
            ));
        }
        if !config.gifts.is_empty() {
            if config.mode != SafeResolveMode::ReachMaxmargin {
                return Err("gifts are only supported in SafeResolveMode::ReachMaxmargin".into());
            }
            if config.gifts.len() != nv {
                return Err(format!(
                    "gifts length {} does not match villain hand count {}",
                    config.gifts.len(),
                    nv
                ));
            }
            for (j, &g) in config.gifts.iter().enumerate() {
                if !g.is_finite() || g < 0.0 {
                    return Err(format!("gifts[{j}] must be finite and non-negative"));
                }
            }
        }

        let compat_mass = compatible_opponent_mass(solver, v);
        let mut active = Vec::new();
        let mut alt_eff = vec![0.0; nv];
        for j in 0..nv {
            if spot.weights[v][j] > 0.0 && compat_mass[j] > 1e-12 {
                if !config.alt_values[j].is_finite() {
                    return Err(format!("alt_values[{j}] must be finite"));
                }
                let gift = if config.gifts.is_empty() {
                    0.0
                } else {
                    config.gifts[j]
                };
                alt_eff[j] = config.alt_values[j] + gift;
                active.push(j);
            }
        }
        if active.is_empty() {
            return Err("safe resolve requires at least one active villain hand".into());
        }

        let pair_sum = solver.pair_weight_sum();
        if pair_sum <= 0.0 {
            return Err("safe resolve requires positive root pair weight".into());
        }

        // Suit isomorphism assumes orbit-equivalent hands share identical
        // effective alternative values (including any upstream gifts); disable
        // it automatically if `alt_eff` breaks suit symmetry.
        let symmetric = alt_values_suit_symmetric(spot, v, &alt_eff);

        let len = match config.mode {
            SafeResolveMode::Resolving => 2 * active.len(),
            SafeResolveMode::Maxmargin | SafeResolveMode::ReachMaxmargin => active.len(),
        };

        Ok((
            SafeResolveState {
                config,
                alt_eff,
                active,
                compat_mass,
                pair_sum,
                disabled_iso: false,
                regrets: vec![0.0; len],
                strat_sum: vec![0.0; len],
                preds: vec![0.0; len],
            },
            symmetric,
        ))
    }

    pub(crate) fn reset(&mut self, keep_regrets: bool, scale_averages: f32) {
        if scale_averages > 0.0 {
            let s = scale_averages as f64;
            for x in &mut self.strat_sum {
                *x *= s;
            }
        } else {
            self.strat_sum.fill(0.0);
        }
        if !keep_regrets {
            self.regrets.fill(0.0);
            self.preds.fill(0.0);
        }
    }

    /// Current gadget strategy from regret matching (with PCFR+ prediction
    /// when `algo == Algorithm::PcfrPlus`).
    fn current_gadget_probs(&self, algo: Algorithm) -> Vec<f64> {
        let use_pred = algo == Algorithm::PcfrPlus;
        match self.config.mode {
            SafeResolveMode::Resolving => {
                let k = self.active.len();
                let mut enter = vec![0.5; k];
                for idx in 0..k {
                    let r0 = reg_val(self.regrets[2 * idx], self.preds[2 * idx], use_pred);
                    let r1 = reg_val(self.regrets[2 * idx + 1], self.preds[2 * idx + 1], use_pred);
                    let sum = r0 + r1;
                    enter[idx] = if sum > 1e-18 { r1 / sum } else { 0.5 };
                }
                enter
            }
            SafeResolveMode::Maxmargin | SafeResolveMode::ReachMaxmargin => {
                let k = self.active.len();
                let mut probs = vec![0.0; k];
                let mut sum = 0.0;
                for idx in 0..k {
                    let pos = reg_val(self.regrets[idx], self.preds[idx], use_pred);
                    probs[idx] = pos;
                    sum += pos;
                }
                if sum > 1e-18 {
                    let inv = 1.0 / sum;
                    for p in &mut probs {
                        *p *= inv;
                    }
                } else {
                    let u = 1.0 / k as f64;
                    probs.fill(u);
                }
                probs
            }
        }
    }

    /// Average gadget strategy from cumulative strategy sums.
    fn average_gadget_probs(&self) -> Vec<f64> {
        match self.config.mode {
            SafeResolveMode::Resolving => {
                let k = self.active.len();
                let mut enter = vec![0.5; k];
                for idx in 0..k {
                    let s0 = self.strat_sum[2 * idx].max(0.0);
                    let s1 = self.strat_sum[2 * idx + 1].max(0.0);
                    let sum = s0 + s1;
                    enter[idx] = if sum > 1e-18 { s1 / sum } else { 0.5 };
                }
                enter
            }
            SafeResolveMode::Maxmargin | SafeResolveMode::ReachMaxmargin => {
                let k = self.active.len();
                let mut probs = vec![0.0; k];
                let mut sum = 0.0;
                for idx in 0..k {
                    let s = self.strat_sum[idx].max(0.0);
                    probs[idx] = s;
                    sum += s;
                }
                if sum > 1e-18 {
                    let inv = 1.0 / sum;
                    for p in &mut probs {
                        *p *= inv;
                    }
                } else {
                    let u = 1.0 / k as f64;
                    probs.fill(u);
                }
                probs
            }
        }
    }

    /// Build the effective villain root reach entering the subgame for either
    /// the current or average gadget probabilities.
    fn entering_reach(&self, probs: &[f64], weights_v: &[f32]) -> Vec<f32> {
        let mut reach = vec![0.0f32; weights_v.len()];
        match self.config.mode {
            SafeResolveMode::Resolving => {
                for (idx, &j) in self.active.iter().enumerate() {
                    reach[j] = (weights_v[j] as f64 * probs[idx]) as f32;
                }
            }
            SafeResolveMode::Maxmargin | SafeResolveMode::ReachMaxmargin => {
                for (idx, &j) in self.active.iter().enumerate() {
                    let r = self.pair_sum * probs[idx] / self.compat_mass[j];
                    reach[j] = r as f32;
                }
            }
        }
        reach
    }

    /// Update gadget regrets and strategy sums from the villain subgame
    /// counterfactual values returned by `cfr(0, villain, ...)`.
    fn update_gadget(&mut self, probs: &[f64], subgame_cfv_v: &[f32], disc: &Discounts) {
        let d_pos = disc.pos as f64;
        let d_neg = disc.neg as f64;
        let d_strat = disc.strat as f64;
        match self.config.mode {
            SafeResolveMode::Resolving => {
                for (idx, &j) in self.active.iter().enumerate() {
                    let p_enter = probs[idx];
                    let p_alt = 1.0 - p_enter;
                    let q_alt = self.alt_eff[j] * self.compat_mass[j];
                    let q_enter = subgame_cfv_v[j] as f64;
                    let node_v = p_alt * q_alt + p_enter * q_enter;

                    let d0 = q_alt - node_v;
                    let d1 = q_enter - node_v;
                    let r0 = &mut self.regrets[2 * idx];
                    *r0 = *r0 * if *r0 > 0.0 { d_pos } else { d_neg } + d0;
                    let r1 = &mut self.regrets[2 * idx + 1];
                    *r1 = *r1 * if *r1 > 0.0 { d_pos } else { d_neg } + d1;

                    self.preds[2 * idx] = d0;
                    self.preds[2 * idx + 1] = d1;
                    self.strat_sum[2 * idx] = self.strat_sum[2 * idx] * d_strat + p_alt;
                    self.strat_sum[2 * idx + 1] = self.strat_sum[2 * idx + 1] * d_strat + p_enter;
                }
            }
            SafeResolveMode::Maxmargin | SafeResolveMode::ReachMaxmargin => {
                let k = self.active.len();
                let mut q = vec![0.0f64; k];
                let mut node_v = 0.0;
                for (idx, &j) in self.active.iter().enumerate() {
                    let ev_sub = subgame_cfv_v[j] as f64 / self.compat_mass[j];
                    let val = ev_sub - self.alt_eff[j];
                    q[idx] = val;
                    node_v += probs[idx] * val;
                }
                for idx in 0..k {
                    let delta = q[idx] - node_v;
                    let r = &mut self.regrets[idx];
                    *r = *r * if *r > 0.0 { d_pos } else { d_neg } + delta;
                    self.preds[idx] = delta;
                    self.strat_sum[idx] = self.strat_sum[idx] * d_strat + probs[idx];
                }
            }
        }
    }
}

#[inline]
fn reg_val(regret: f64, pred: f64, use_pred: bool) -> f64 {
    if use_pred {
        (regret.max(0.0) + pred).max(0.0)
    } else {
        regret.max(0.0)
    }
}

fn compatible_opponent_mass(solver: &Solver, p: usize) -> Vec<f64> {
    let spot = &*solver.spot;
    let mut out = vec![0.0f32; spot.hands[p].len()];
    fold_cfv(
        &spot.hands[p],
        &spot.hands[1 - p],
        &spot.weights[1 - p],
        &spot.same_combo[p],
        1.0,
        &mut out,
    );
    out.into_iter().map(f64::from).collect()
}

fn alt_values_suit_symmetric(spot: &crate::game::Spot, v: usize, alt_values: &[f64]) -> bool {
    if spot.suit_perms.len() <= 1 {
        return true;
    }
    for perm in &spot.hand_perm[v][1..] {
        for (j, &pj) in perm.iter().enumerate() {
            if spot.weights[v][j] <= 0.0 {
                continue;
            }
            let a = alt_values[j];
            let b = alt_values[pj as usize];
            if !a.is_finite() || !b.is_finite() || (a - b).abs() > 1e-5 {
                return false;
            }
        }
    }
    true
}

impl Solver {
    /// Enable or disable safe subgame re-solving. `None` restores ordinary
    /// subgame solving (bit-for-bit identical to default).
    ///
    /// On a warm solver (`iteration > 0`), switching safe-resolve modes resets
    /// the arenas cold (`reset_cold`) so stale regrets, PCFR+ predictions, and
    /// unsymmetrized chance branches from a different game cannot leak into
    /// the gadget solve.
    pub fn set_safe_resolve(&mut self, config: Option<SafeResolveConfig>) -> Result<(), String> {
        let Some(cfg) = config else {
            if let Some(prev) = self.safe_resolve.take() {
                if self.iteration > 0 {
                    self.reset_cold();
                }
                if prev.disabled_iso {
                    self.use_isomorphism = true;
                }
            }
            return Ok(());
        };
        if self.trust.is_some() {
            return Err("safe resolve cannot be combined with the trust dial".into());
        }
        if !self.fits.is_empty() {
            return Err("safe resolve cannot be combined with least-exploitable fits".into());
        }
        let (mut state, symmetric) = SafeResolveState::new(self, cfg)?;
        let prev_disabled_iso = self
            .safe_resolve
            .as_ref()
            .map(|s| s.disabled_iso)
            .unwrap_or(false);
        if self.iteration > 0 {
            self.reset_cold();
        }
        if prev_disabled_iso {
            self.use_isomorphism = true;
        }
        if !symmetric && self.use_isomorphism {
            self.use_isomorphism = false;
            state.disabled_iso = true;
        }
        self.safe_resolve = Some(Box::new(state));
        Ok(())
    }

    /// Active safe-resolve configuration, if any.
    pub fn safe_resolve_config(&self) -> Option<SafeResolveConfig> {
        self.safe_resolve.as_ref().map(|s| s.config.clone())
    }

    /// Extract per-hand root EVs for `villain` under this solver's current
    /// average strategy, in the internal utility units expected by
    /// [`SafeResolveConfig::alt_values`]. Works for ChipEV, raked, ICM and
    /// knockout spots.
    pub fn villain_root_alt_values(&self, villain: usize) -> Result<Vec<f64>, String> {
        if villain > 1 {
            return Err(format!("villain must be 0 or 1, got {villain}"));
        }
        let spot = &*self.spot;
        let hero = 1 - villain;
        let cfv = self.traverse_avg(0, villain, &spot.weights[hero], Dealt::default());
        let mass = compatible_opponent_mass(self, villain);
        Ok(cfv
            .into_iter()
            .zip(mass)
            .map(|(c, m)| if m > 1e-12 { c as f64 / m } else { 0.0 })
            .collect())
    }

    /// Convert per-hand display EVs ("EV over giving up the root pot", as
    /// returned by [`crate::query::HandView::ev`]) into a [`SafeResolveConfig`]
    /// in internal utility units. Works for ChipEV, ICM/bounty, and seven-deuce
    /// spots.
    pub fn safe_resolve_from_display_evs(
        &self,
        villain: usize,
        mode: SafeResolveMode,
        display_evs: &[f64],
    ) -> Result<SafeResolveConfig, String> {
        if villain > 1 {
            return Err(format!("villain must be 0 or 1, got {villain}"));
        }
        let nv = self.spot.hands[villain].len();
        if display_evs.len() != nv {
            return Err(format!(
                "display_evs length {} does not match villain hand count {}",
                display_evs.len(),
                nv
            ));
        }
        let hero = 1 - villain;
        let loss = self.given_up(0, villain);
        let prize = self.spot.prize_given_up(villain, &self.spot.weights[hero]);
        let mass = prize
            .as_ref()
            .map(|_| compatible_opponent_mass(self, villain));
        let alt_values = display_evs
            .iter()
            .enumerate()
            .map(|(j, &ev)| match (&prize, &mass) {
                (Some(pr), Some(m)) if m[j] > 1e-12 => {
                    let pot = (loss as f32 as f64 * m[j]) as f32;
                    ev + (pot + pr[j]) as f64 / m[j]
                }
                _ => ev + loss,
            })
            .collect();
        Ok(SafeResolveConfig {
            villain,
            mode,
            alt_values,
            gifts: Vec::new(),
        })
    }

    /// One alternating CFR iteration of the safe-resolve gadget game.
    pub(crate) fn iterate_safe_resolve(&mut self, disc: &Discounts) {
        let Some(sr) = self.safe_resolve.as_ref() else {
            return;
        };
        let v = sr.config.villain;
        let h = 1 - v;
        let nh_h = self.spot.hands[h].len();
        let nh_v = self.spot.hands[v].len();

        for p in 0..2usize {
            let probs = self
                .safe_resolve
                .as_ref()
                .expect("safe_resolve active")
                .current_gadget_probs(self.algo);
            let enter_v = self
                .safe_resolve
                .as_ref()
                .expect("safe_resolve active")
                .entering_reach(&probs, &self.spot.weights[v]);
            if p == h {
                let mut out = Buf::zeroed(nh_h);
                self.cfr(
                    0,
                    h,
                    &self.spot.weights[h],
                    &enter_v,
                    Dealt::default(),
                    disc,
                    false,
                    &mut out,
                );
            } else {
                let mut out = Buf::zeroed(nh_v);
                self.cfr(
                    0,
                    v,
                    &enter_v,
                    &self.spot.weights[h],
                    Dealt::default(),
                    disc,
                    false,
                    &mut out,
                );
                if let Some(sr_mut) = self.safe_resolve.as_deref_mut() {
                    sr_mut.update_gadget(&probs, &out, disc);
                }
            }
        }
    }

    /// Exploitability of the active safe-resolve gadget game, in chips
    /// (or bb-equivalents for ICM/bounty spots).
    pub(crate) fn safe_resolve_exploitability(&self) -> f64 {
        let Some(sr) = self.safe_resolve.as_deref() else {
            return f64::NAN;
        };
        let spot = &*self.spot;
        let v = sr.config.villain;
        let h = 1 - v;
        let avg_probs = sr.average_gadget_probs();
        let avg_enter_v = sr.entering_reach(&avg_probs, &spot.weights[v]);

        // Hero's best-response gain in the gadget game against villain's
        // average entering reach.
        let br_h = self.traverse_br(0, h, &avg_enter_v, Dealt::default());
        let avg_h = self.traverse_avg(0, h, &avg_enter_v, Dealt::default());
        let gain_h = spot.weights[h]
            .iter()
            .zip(br_h.iter().zip(avg_h.iter()))
            .map(|(&w, (&b, &a))| w as f64 * (b as f64 - a as f64))
            .sum::<f64>()
            / sr.pair_sum;

        // Villain's best-response gain in the gadget game against hero's
        // average strategy.
        let br_v = self.traverse_br(0, v, &spot.weights[h], Dealt::default());
        let avg_v = self.traverse_avg(0, v, &spot.weights[h], Dealt::default());
        let gain_v = match sr.config.mode {
            SafeResolveMode::Resolving => {
                let mut u_br = 0.0;
                let mut u_avg = 0.0;
                for (idx, &j) in sr.active.iter().enumerate() {
                    let w = spot.weights[v][j] as f64;
                    let v_alt = sr.alt_eff[j] * sr.compat_mass[j];
                    let p_e = avg_probs[idx];
                    u_br += w * (br_v[j] as f64).max(v_alt);
                    u_avg += w * (p_e * avg_v[j] as f64 + (1.0 - p_e) * v_alt);
                }
                (u_br - u_avg) / sr.pair_sum
            }
            SafeResolveMode::Maxmargin | SafeResolveMode::ReachMaxmargin => {
                let mut u_br = f64::NEG_INFINITY;
                let mut u_avg = 0.0;
                for (idx, &j) in sr.active.iter().enumerate() {
                    let ev_br = br_v[j] as f64 / sr.compat_mass[j];
                    let ev_avg = avg_v[j] as f64 / sr.compat_mass[j];
                    let q_br = ev_br - sr.alt_eff[j];
                    let q_avg = ev_avg - sr.alt_eff[j];
                    if q_br > u_br {
                        u_br = q_br;
                    }
                    u_avg += avg_probs[idx] * q_avg;
                }
                u_br - u_avg
            }
        };

        ((gain_h.max(0.0) + gain_v.max(0.0)) / 2.0).max(0.0)
    }

    /// Compute safety margins and villain best-response diagnostics against
    /// the configured baseline `alt_values`.
    pub fn safe_resolve_report(&self) -> Option<SafeResolveReport> {
        let sr = self.safe_resolve.as_deref()?;
        let spot = &*self.spot;
        let v = sr.config.villain;
        let h = 1 - v;
        let br_v = self.traverse_br(0, v, &spot.weights[h], Dealt::default());

        let mut hand_margins = vec![f64::NAN; spot.hands[v].len()];
        let mut min_margin = f64::INFINITY;
        let mut max_gain = f64::NEG_INFINITY;
        let mut weighted_margin = 0.0;
        let mut weighted_br = 0.0;
        let mut weighted_alt = 0.0;

        for &j in &sr.active {
            let mass = sr.compat_mass[j];
            let br_ev = br_v[j] as f64 / mass;
            let alt_ev = sr.alt_eff[j];
            let margin = alt_ev - br_ev;
            hand_margins[j] = margin;
            if margin < min_margin {
                min_margin = margin;
            }
            if -margin > max_gain {
                max_gain = -margin;
            }
            let pair_w = spot.weights[v][j] as f64 * mass;
            weighted_margin += pair_w * margin;
            weighted_br += pair_w * br_ev;
            weighted_alt += pair_w * alt_ev;
        }

        Some(SafeResolveReport {
            mode: sr.config.mode,
            hero: h,
            villain: v,
            min_margin,
            max_villain_gain_over_alt: max_gain,
            avg_margin: weighted_margin / sr.pair_sum,
            villain_br_ev: weighted_br / sr.pair_sum,
            baseline_alt_ev: weighted_alt / sr.pair_sum,
            gadget_exploitability: self.safe_resolve_exploitability(),
            hand_margins,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{atomic::AtomicBool, Arc};

    use super::*;
    use crate::{
        game::{Spot, SpotConfig},
        icm::{bounty::Bounties, postflop::PostflopIcm},
        store::Storage,
        tree::{BetSize, StreetSizing, TreeConfig},
    };

    fn river_spot_asym(
        oop: &str,
        ip: &str,
        oop_bets: Vec<BetSize>,
        ip_bets: Vec<BetSize>,
        icm: Option<PostflopIcm>,
    ) -> Arc<Spot> {
        let oop_river = StreetSizing {
            bet: oop_bets,
            raise: vec![BetSize::PotPct(75.0)],
            donk: vec![],
        };
        let ip_river = StreetSizing {
            bet: ip_bets,
            raise: vec![BetSize::PotPct(75.0)],
            donk: vec![],
        };
        let mut tc = TreeConfig {
            starting_pot: 10.0,
            effective_stack: 20.0,
            oop: [StreetSizing::default(), StreetSizing::default(), oop_river],
            ip: [StreetSizing::default(), StreetSizing::default(), ip_river],
            max_raises: 2,
            icm,
            ..TreeConfig::default()
        };
        tc.carry_aggressor_through_checks = Some(false);
        Arc::new(
            Spot::new(SpotConfig {
                board: "As Kd 7c 4h 2s".into(),
                range_oop: oop.into(),
                range_ip: ip.into(),
                tree: tc,
            })
            .expect("valid spot"),
        )
    }

    fn river_spot(oop: &str, ip: &str, bets: Vec<BetSize>, icm: Option<PostflopIcm>) -> Arc<Spot> {
        river_spot_asym(oop, ip, bets.clone(), bets, icm)
    }

    fn solve_to(solver: &mut Solver, max_iters: u32, target_pct: f64) {
        let opts = crate::cfr::RunOptions {
            max_iterations: max_iters,
            target_exploit_pct: target_pct,
            check_every: 25,
        };
        solver.run(&opts, &AtomicBool::new(false), |_| {});
    }

    #[test]
    fn disabled_safe_resolve_is_bit_exact_identical() {
        let spot = river_spot(
            "AA,KK,QQ,AKs,QJs",
            "AA,KK,JJ,AQs,KQs",
            vec![BetSize::PotPct(50.0)],
            None,
        );
        let mut plain = Solver::new(spot.clone());
        let mut toggled = Solver::new(spot);
        toggled.set_safe_resolve(None).unwrap();

        for _ in 0..40 {
            plain.iterate();
            toggled.iterate();
        }

        assert_eq!(
            plain.exploitability().to_bits(),
            toggled.exploitability().to_bits()
        );
        let p_ev = plain.villain_root_alt_values(1).unwrap();
        let t_ev = toggled.villain_root_alt_values(1).unwrap();
        assert_eq!(
            p_ev.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
            t_ev.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
        );
    }

    #[test]
    fn safe_resolve_modes_prevent_villain_from_beating_blueprint_alt_values() {
        let oop = "AA,KK,QQ,JJ,AKs,AQs,QJs,JTs,98s";
        let ip = "AA,KK,QQ,TT,AKs,KQs,QTs,T9s,87s";
        // Coarse blueprint: single 50% pot bet
        let bp_spot = river_spot(oop, ip, vec![BetSize::PotPct(50.0)], None);
        let mut bp = Solver::new(bp_spot);
        solve_to(&mut bp, 400, 0.05);
        let alt_values = bp.villain_root_alt_values(1).unwrap();

        // Richer re-solve subgame for hero (OOP): 33%, 50%, 75%, 125% pot bets,
        // while villain (IP) keeps the blueprint action set so a safe hero strategy exists.
        let sub_spot = river_spot_asym(
            oop,
            ip,
            vec![
                BetSize::PotPct(33.0),
                BetSize::PotPct(50.0),
                BetSize::PotPct(75.0),
                BetSize::PotPct(125.0),
            ],
            vec![BetSize::PotPct(50.0)],
            None,
        );

        for mode in [
            SafeResolveMode::Resolving,
            SafeResolveMode::Maxmargin,
            SafeResolveMode::ReachMaxmargin,
        ] {
            let mut sub = Solver::new(sub_spot.clone());
            sub.set_safe_resolve(Some(SafeResolveConfig {
                villain: 1,
                mode,
                alt_values: alt_values.clone(),
                gifts: Vec::new(),
            }))
            .unwrap();
            solve_to(&mut sub, 600, 0.05);

            let rep = sub.safe_resolve_report().expect("report present");
            assert_eq!(rep.mode, mode);
            assert_eq!(rep.hero, 0);
            assert_eq!(rep.villain, 1);
            assert!(
                rep.gadget_exploitability < 0.05,
                "{mode:?} gadget exploitability too high: {}",
                rep.gadget_exploitability
            );
            assert!(
                rep.max_villain_gain_over_alt < 0.08,
                "{mode:?} villain beat blueprint alt_values by {}",
                rep.max_villain_gain_over_alt
            );
        }
    }

    #[test]
    fn maxmargin_achieves_strictly_positive_safety_margin_when_slack_exists() {
        let oop = "AA,KK,QQ,AKs,JTs,98s";
        let ip = "AA,KK,JJ,KQs,T9s,87s";
        let spot = river_spot(
            oop,
            ip,
            vec![BetSize::PotPct(50.0), BetSize::PotPct(100.0)],
            None,
        );

        let mut bp = Solver::new(spot.clone());
        solve_to(&mut bp, 400, 0.05);
        let base_alt = bp.villain_root_alt_values(1).unwrap();
        // Give 1.0 chip of positive slack above equilibrium EV
        let loose_alt: Vec<f64> = base_alt.iter().map(|&v| v + 1.0).collect();

        let mut mm = Solver::new(spot.clone());
        mm.set_safe_resolve(Some(SafeResolveConfig::maxmargin(1, loose_alt)))
            .unwrap();
        solve_to(&mut mm, 500, 0.05);

        let mm_rep = mm.safe_resolve_report().unwrap();
        assert!(
            mm_rep.min_margin > 0.85,
            "Maxmargin should capture the ~1.0 chip safety margin, got {}",
            mm_rep.min_margin
        );
        assert!(mm_rep.max_villain_gain_over_alt < -0.85);
        assert!(mm_rep.villain_br_ev < mm_rep.baseline_alt_ev - 0.85);
    }

    #[test]
    fn reach_maxmargin_uses_upstream_gifts_and_handles_positive_slack() {
        // Skewed reach weights (JJ: 1.0 vs 87s: 0.05) plus a rich hero betting
        // spot so we can test both positive slack (no reach-weight inversion)
        // and genuine Brown & Sandholm (2017) upstream opponent gifts.
        let oop = "AA,KK,QQ,QJs,JTs,98s";
        let ip = "JJ:1.0,87s:0.05";
        let spot = river_spot(
            oop,
            ip,
            vec![BetSize::PotPct(50.0), BetSize::PotPct(100.0)],
            None,
        );

        let mut bp = Solver::new(spot.clone());
        solve_to(&mut bp, 500, 0.02);
        let alt_values = bp.villain_root_alt_values(1).unwrap();

        // 1. Positive uniform slack (+1.0) with skewed weights: both JJ and 87s
        // must keep ~1.0 chip safety margin (no inverted alpha distortion).
        let loose_alt: Vec<f64> = alt_values.iter().map(|&v| v + 1.0).collect();
        let mut slack_rmm = Solver::new(spot.clone());
        slack_rmm
            .set_safe_resolve(Some(SafeResolveConfig::reach_maxmargin(
                1,
                loose_alt,
                vec![0.0; alt_values.len()],
            )))
            .unwrap();
        solve_to(&mut slack_rmm, 500, 0.05);
        let slack_rep = slack_rmm.safe_resolve_report().unwrap();
        assert!(
            slack_rep.gadget_exploitability < 0.05,
            "positive-slack ReachMaxmargin exploitability too high: {}",
            slack_rep.gadget_exploitability
        );
        assert!(
            slack_rep.min_margin > 0.85,
            "positive-slack ReachMaxmargin min_margin should be ~1.0 across both JJ and 87s, got {}",
            slack_rep.min_margin
        );
        for (j, &m) in slack_rep.hand_margins.iter().enumerate() {
            if m.is_finite() {
                assert!(
                    m > 0.85,
                    "hand {j} margin collapsed under skewed weights: {m}"
                );
            }
        }

        // 2. Non-zero upstream gifts: balanced villain range (AA vs JJ) where
        // Hero's blueprint must balance between respecting AA and attacking JJ.
        // Giving AA a +3.0 chip upstream gift lets ReachMaxmargin trade away
        // part of AA's gift to push JJ's safety margin strictly positive,
        // strictly outperforming plain Maxmargin (zero gifts).
        let gift_spot = river_spot(
            "AA,KK,QQ,QJs,JTs,98s",
            "AA,JJ",
            vec![BetSize::PotPct(50.0), BetSize::PotPct(100.0)],
            None,
        );
        let mut gift_bp = Solver::new(gift_spot.clone());
        solve_to(&mut gift_bp, 500, 0.02);
        let gift_alt = gift_bp.villain_root_alt_values(1).unwrap();

        let mut plain_mm = Solver::new(gift_spot.clone());
        plain_mm
            .set_safe_resolve(Some(SafeResolveConfig::maxmargin(1, gift_alt.clone())))
            .unwrap();
        solve_to(&mut plain_mm, 600, 0.05);
        let plain_rep = plain_mm.safe_resolve_report().unwrap();

        let gifts: Vec<f64> = gift_spot.hands[1]
            .iter()
            .map(|h| {
                // Gift AA (+3.0 chips), keep JJ un-gifted (0.0)
                if crate::cards::rank(h.c1) == 12 && crate::cards::rank(h.c2) == 12 {
                    3.0
                } else {
                    0.0
                }
            })
            .collect();
        assert!(gifts.contains(&0.0) && gifts.iter().any(|&g| g > 0.0));

        let mut gifted = Solver::new(gift_spot.clone());
        gifted
            .set_safe_resolve(Some(SafeResolveConfig::reach_maxmargin(
                1,
                gift_alt,
                gifts.clone(),
            )))
            .unwrap();
        solve_to(&mut gifted, 600, 0.05);
        let gifted_rep = gifted.safe_resolve_report().unwrap();

        assert!(
            gifted_rep.gadget_exploitability < 0.05,
            "gifted ReachMaxmargin exploitability too high: {}",
            gifted_rep.gadget_exploitability
        );
        assert!(
            gifted_rep.min_margin > plain_rep.min_margin + 0.15,
            "upstream gift should strictly improve safety margin over plain Maxmargin: gifted={} vs plain={}",
            gifted_rep.min_margin,
            plain_rep.min_margin
        );
        // Every un-gifted JJ combo must gain a strictly positive safety margin.
        for (j, &g) in gifts.iter().enumerate() {
            if g == 0.0 && gifted_rep.hand_margins[j].is_finite() {
                assert!(
                    gifted_rep.hand_margins[j] > 0.15,
                    "un-gifted hand {j} did not gain positive safety margin: {}",
                    gifted_rep.hand_margins[j]
                );
            }
        }
    }

    #[test]
    fn warm_turn_solver_asymmetric_alt_disables_iso_without_corrupting_siblings() {
        // 4-club turn board => d, h, s are completely symmetric (6 suit perms)
        let turn_sz = StreetSizing {
            bet: vec![BetSize::PotPct(50.0)],
            raise: vec![],
            donk: vec![],
        };
        let river_sz = StreetSizing {
            bet: vec![BetSize::PotPct(50.0)],
            raise: vec![],
            donk: vec![],
        };
        let mut tc = TreeConfig {
            starting_pot: 10.0,
            effective_stack: 15.0,
            oop: [StreetSizing::default(), turn_sz.clone(), river_sz.clone()],
            ip: [StreetSizing::default(), turn_sz, river_sz],
            max_raises: 1,
            ..TreeConfig::default()
        };
        tc.carry_aggressor_through_checks = Some(false);
        let spot = Arc::new(
            Spot::new(SpotConfig {
                board: "Ac Kc 7c 4c".into(),
                range_oop: "AA,QQ,JJ".into(),
                range_ip: "KK,QQ,TT".into(),
                tree: tc,
            })
            .expect("valid turn spot"),
        );
        assert!(
            spot.suit_perms.len() > 1,
            "expected multi-perm turn board for isomorphism test"
        );

        // Warm-solve with isomorphism enabled so sym_dirty == true and only
        // canonical representative chance branches were populated.
        let mut solver = Solver::new(spot.clone());
        assert!(solver.use_isomorphism);
        for _ in 0..30 {
            solver.iterate();
        }
        assert!(solver.is_sym_dirty());
        let mut alt = solver.villain_root_alt_values(1).unwrap();

        // Break d/h/s symmetry on one combo's alternative value.
        alt[0] += 0.5;
        solver
            .set_safe_resolve(Some(SafeResolveConfig::maxmargin(1, alt)))
            .unwrap();
        assert!(!solver.use_isomorphism);
        assert_eq!(solver.iteration, 0);
        assert!(!solver.is_sym_dirty());

        solve_to(&mut solver, 200, 0.1);
        let rep = solver.safe_resolve_report().unwrap();
        assert!(
            rep.gadget_exploitability < 0.08,
            "warm turn asymmetric safe resolve exploitability too high: {}",
            rep.gadget_exploitability
        );
        assert!(
            rep.max_villain_gain_over_alt < 0.10,
            "warm turn asymmetric safe resolve villain gain too high: {}",
            rep.max_villain_gain_over_alt
        );

        // Disabling safe resolve restores isomorphism cleanly.
        solver.set_safe_resolve(None).unwrap();
        assert!(solver.use_isomorphism);
        assert_eq!(solver.iteration, 0);
    }

    #[test]
    fn icm_pko_and_seven_deuce_display_ev_helper_and_solving() {
        let icm = PostflopIcm {
            payouts: vec![50.0, 30.0, 20.0],
            behind: Some(vec![20.0, 20.0]),
            others: vec![25.0],
            field_groups: vec![],
            bounties: Some(Bounties {
                start: 0.0,
                seats: vec![5.0, 5.0],
                elsewhere: 5.0,
                paid: 0.5,
            }),
        };
        let spot = river_spot(
            "AA,KK,QQ,AKs,JTs",
            "AA,KK,JJ,AQs,T9s",
            vec![BetSize::PotPct(50.0)],
            Some(icm),
        );

        let mut bp = Solver::new(spot.clone());
        solve_to(&mut bp, 400, 0.05);
        let alt_internal = bp.villain_root_alt_values(1).unwrap();

        // Verify display-EV conversion matches internal alt values
        let view = bp.node_view(&[]).unwrap();
        let display_evs: Vec<f64> = view.players[1]
            .hands
            .iter()
            .map(|h| h.ev.unwrap_or(0.0) as f64)
            .collect();
        let cfg_from_display = bp
            .safe_resolve_from_display_evs(1, SafeResolveMode::Maxmargin, &display_evs)
            .unwrap();
        for (a, b) in alt_internal.iter().zip(cfg_from_display.alt_values.iter()) {
            assert!(
                (a - b).abs() < 1e-4,
                "display EV conversion drift: {a} vs {b}"
            );
        }

        let mut sub = Solver::new(spot);
        sub.set_safe_resolve(Some(cfg_from_display)).unwrap();
        solve_to(&mut sub, 500, 0.05);
        let rep = sub.safe_resolve_report().unwrap();
        assert!(
            rep.gadget_exploitability < 0.05,
            "ICM/PKO gadget exploitability too high: {}",
            rep.gadget_exploitability
        );
        assert!(
            rep.max_villain_gain_over_alt < 0.08,
            "ICM/PKO villain gain over alt too high: {}",
            rep.max_villain_gain_over_alt
        );

        // Seven-deuce side game: verify display-EV conversion includes prize_given_up
        let river_sz = StreetSizing {
            bet: vec![BetSize::PotPct(50.0)],
            raise: vec![],
            donk: vec![],
        };
        let mut tc72 = TreeConfig {
            starting_pot: 10.0,
            effective_stack: 20.0,
            oop: [
                StreetSizing::default(),
                StreetSizing::default(),
                river_sz.clone(),
            ],
            ip: [StreetSizing::default(), StreetSizing::default(), river_sz],
            max_raises: 1,
            seven_deuce: Some(crate::seven_deuce::SevenDeucePrize {
                gain: 6.0,
                pay: 3.0,
                suited: true,
            }),
            ..TreeConfig::default()
        };
        tc72.carry_aggressor_through_checks = Some(false);
        let spot72 = Arc::new(
            Spot::new(SpotConfig {
                board: "As Kd 9c 4h 3s".into(),
                range_oop: "AA,KK,72s,72o".into(),
                range_ip: "AA,QQ,72s,72o".into(),
                tree: tc72,
            })
            .expect("valid 72 spot"),
        );
        let mut bp72 = Solver::new(spot72);
        solve_to(&mut bp72, 200, 0.05);
        let alt72 = bp72.villain_root_alt_values(1).unwrap();
        let view72 = bp72.node_view(&[]).unwrap();
        let disp72: Vec<f64> = view72.players[1]
            .hands
            .iter()
            .map(|h| h.ev.unwrap_or(0.0) as f64)
            .collect();
        let cfg72 = bp72
            .safe_resolve_from_display_evs(1, SafeResolveMode::Maxmargin, &disp72)
            .unwrap();
        for (j, (a, b)) in alt72.iter().zip(cfg72.alt_values.iter()).enumerate() {
            assert!(
                (a - b).abs() < 1e-4,
                "7-2 display EV conversion drift at hand {j}: {a} vs {b}"
            );
        }
    }

    #[test]
    fn compressed_storage_validation_and_mutual_exclusion_guards() {
        let spot = river_spot("AA,KK,QQ", "AA,KK,JJ", vec![BetSize::PotPct(50.0)], None);
        let mut solver = Solver::with_storage(spot.clone(), Storage::Compressed);

        // Validation errors: bad villain, bad alt_values length, NaN alt_values
        assert!(solver
            .set_safe_resolve(Some(SafeResolveConfig::maxmargin(2, vec![])))
            .is_err());
        assert!(solver
            .set_safe_resolve(Some(SafeResolveConfig::maxmargin(1, vec![0.0])))
            .is_err());

        let mut alt = vec![0.0; spot.hands[1].len()];
        alt[0] = f64::NAN;
        assert!(solver
            .set_safe_resolve(Some(SafeResolveConfig::maxmargin(1, alt.clone())))
            .is_err());

        // Validation errors for gifts: non-empty on Maxmargin, wrong length, negative, NaN
        alt.fill(0.0);
        assert!(solver
            .set_safe_resolve(Some(
                SafeResolveConfig::maxmargin(1, alt.clone())
                    .with_gifts(vec![0.0; spot.hands[1].len()])
            ))
            .is_err());
        assert!(solver
            .set_safe_resolve(Some(SafeResolveConfig::reach_maxmargin(
                1,
                alt.clone(),
                vec![0.0]
            )))
            .is_err());
        let mut bad_gifts = vec![0.0; spot.hands[1].len()];
        bad_gifts[0] = -0.1;
        assert!(solver
            .set_safe_resolve(Some(SafeResolveConfig::reach_maxmargin(
                1,
                alt.clone(),
                bad_gifts.clone()
            )))
            .is_err());
        bad_gifts[0] = f64::NAN;
        assert!(solver
            .set_safe_resolve(Some(SafeResolveConfig::reach_maxmargin(
                1,
                alt.clone(),
                bad_gifts
            )))
            .is_err());

        // Asymmetric alt values automatically disable isomorphism and still converge on i16 storage
        alt[0] = 0.25;
        solver
            .set_safe_resolve(Some(SafeResolveConfig::maxmargin(1, alt.clone())))
            .unwrap();
        if spot.suit_perms.len() > 1 {
            assert!(!solver.use_isomorphism);
        }
        solve_to(&mut solver, 200, 0.1);
        assert!(solver
            .safe_resolve_report()
            .unwrap()
            .gadget_exploitability
            .is_finite());

        // Mutual exclusion: fork, set_trust, and add_fit must all be rejected while active
        assert!(solver.fork().is_err());
        assert!(solver.set_trust(Some(0.5)).is_err());
        assert!(solver
            .add_fit(&[], &[0.5, 0.5], "test".to_string())
            .is_err());

        // Reverse direction: add_fit active -> set_safe_resolve must be rejected
        solver.set_safe_resolve(None).unwrap();
        solver
            .add_fit(&[], &[0.5, 0.5], "test".to_string())
            .unwrap();
        assert!(solver
            .set_safe_resolve(Some(SafeResolveConfig::maxmargin(1, alt)))
            .is_err());
    }
}
