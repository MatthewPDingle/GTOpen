//! Edits in the Preflop Lab use the same point strategies as player studies.
//! Like Browse, a hand edit replaces just those columns of the current
//! strategy. The other hands at this decision keep their play on a re-solve.
use std::collections::{BTreeMap, VecDeque};

use rayon::prelude::*;
use serde::Deserialize;

use super::{normalize_actions, PreflopSolver, KIND_ACTION, NUM_CLASSES};
use crate::{
    fit::{fit_least_loss, QUICK_TAU_POT},
    query::{normalize_freqs, rake_to_target},
};

#[derive(Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum FrequencyLock {
    Scale { freqs: Vec<f32> },
    LeastLoss { freqs: Vec<f32> },
    Hands { freqs: Vec<f32>, hands: Vec<usize> },
}

// One entry per changed node. Swap it with the live value on Undo/Redo:
// no re-fitting, no f32 re-normalization, and Clear is just one edit.
struct Change {
    node: u32,
    sigma: Option<Vec<f32>>,
    hands: Option<Vec<usize>>,
}

#[derive(Default)]
pub(super) struct PointEdits {
    pub(super) hands: BTreeMap<u32, Vec<usize>>,
    undo: VecDeque<Vec<Change>>,
    redo: Vec<Vec<Change>>,
}

/// A hand with less than this share of the weight of the hand that came to a
/// decision most hardly ever came there while the game was solved.
const NEWCOMER: f32 = 0.05;
/// The weight of a play nobody learned: enough to be one (`strategy_mass`),
/// and going on with the solve outweighs it at once.
const TRACE: f32 = 1e-6;

pub(super) fn validate_point_sigma(idx: u32, na: usize, sigma: &[f32]) -> Result<(), String> {
    if sigma.len() != na * NUM_CLASSES {
        return Err(format!(
            "point lock at node {idx}: sigma has {} entries, expected {na} actions x {NUM_CLASSES} classes = {}",
            sigma.len(),
            na * NUM_CLASSES
        ));
    }
    if let Some(v) = sigma.iter().find(|v| !v.is_finite() || **v < 0.0) {
        return Err(format!(
            "point lock at node {idx}: invalid frequency {v} (must be finite and >= 0)"
        ));
    }
    for h in 0..NUM_CLASSES {
        let sum: f64 = (0..na).map(|a| sigma[a * NUM_CLASSES + h] as f64).sum();
        if (sum - 1.0).abs() > 1e-2 {
            return Err(format!(
                "point lock at node {idx}: class {} frequencies sum to {sum} (expected 1.0)",
                super::equity::class_label(h)
            ));
        }
    }
    Ok(())
}

impl PreflopSolver {
    pub(super) fn set_point_lock(
        &mut self,
        node: u32,
        sigma: Vec<f32>,
        hands: Vec<usize>,
    ) -> Result<(), String> {
        validate_point_sigma(node, self.nodes[node as usize].actions.len(), &sigma)?;
        if self.point_locks.get(&node) == Some(&sigma) {
            return Ok(());
        }
        let old = Change {
            node,
            sigma: self.point_locks.insert(node, sigma),
            hands: self.point_edits.hands.remove(&node),
        };
        if !hands.is_empty() {
            self.point_edits.hands.insert(node, hands);
        }
        self.record_point_edit(vec![old]);
        Ok(())
    }

    pub(super) fn remove_point_locks(&mut self, nodes: &[u32]) -> usize {
        let changes: Vec<_> = nodes
            .iter()
            .filter_map(|&node| {
                Some(Change {
                    node,
                    sigma: Some(self.point_locks.remove(&node)?),
                    hands: self.point_edits.hands.remove(&node),
                })
            })
            .collect();
        let n = changes.len();
        if n > 0 {
            self.record_point_edit(changes);
        }
        n
    }

    fn record_point_edit(&mut self, changes: Vec<Change>) {
        self.note_locks_moved();
        let edits = &mut self.point_edits;
        edits.redo.clear();
        edits.undo.push_back(changes);
        // Keep the latest edit (even a large Clear) and bound older history.
        while edits.undo.len() > 1
            && (edits.undo.len() > 100 || edits.undo.iter().map(Vec::len).sum::<usize>() > 2048)
        {
            edits.undo.pop_front();
        }
    }

    pub fn can_undo_point_lock(&self) -> bool {
        !self.point_edits.undo.is_empty()
    }

    pub fn can_redo_point_lock(&self) -> bool {
        !self.point_edits.redo.is_empty()
    }

    /// The history belongs to this game. Saves store the locks, not the history.
    pub fn step_point_locks(&mut self, redo: bool) -> bool {
        let edits = &mut self.point_edits;
        let Some(mut changes) = (if redo {
            edits.redo.pop()
        } else {
            edits.undo.pop_back()
        }) else {
            return false;
        };
        for c in &mut changes {
            c.sigma = match c.sigma.take() {
                Some(s) => self.point_locks.insert(c.node, s),
                None => self.point_locks.remove(&c.node),
            };
            c.hands = match c.hands.take() {
                Some(h) => edits.hands.insert(c.node, h),
                None => edits.hands.remove(&c.node),
            };
        }
        if redo {
            edits.undo.push_back(changes);
        } else {
            edits.redo.push(changes);
        }
        self.note_locks_moved();
        true
    }

    /// Make the sums of a decision fit to be played by every hand. One that
    /// hardly ever came there has the play of the first rounds for an average,
    /// which was still random, and a lock further up can bring it along. Its
    /// regrets were learned all the same: it plays as the solve would play it
    /// now. A decision that was locked all through the solve was not learned
    /// at all. It keeps the lock's play, also when the lock is taken off.
    fn settle_sums(&self, node: usize, sums: &mut [f32]) {
        let weigh = |v: &[f32]| {
            let mut w = [0f32; NUM_CLASSES];
            for row in v.as_chunks::<NUM_CLASSES>().0 {
                for (w, x) in w.iter_mut().zip(row) {
                    *w += x.max(0.0);
                }
            }
            w
        };
        let came = weigh(sums);
        let most = came.iter().copied().fold(0.0, f32::max);
        if most <= 1e-12 {
            if let Some(lock) = self.point_locks.get(&(node as u32)) {
                for (s, l) in sums.iter_mut().zip(lock) {
                    *s = l * TRACE;
                }
            }
            return;
        }
        // SAFETY: read-only; callers hold the solver, no traversal is running
        let regrets = unsafe { &self.regrets.slice()[self.nodes[node].data_off..][..sums.len()] };
        let learned = weigh(regrets);
        for h in 0..NUM_CLASSES {
            // (a seat the table froze has no regrets left, and was settled then)
            if came[h] < NEWCOMER * most && learned[h] > 0.0 {
                let weight = came[h].max(TRACE) / learned[h];
                for i in (h..sums.len()).step_by(NUM_CLASSES) {
                    sums[i] = regrets[i].max(0.0) * weight;
                }
            }
        }
    }

    /// The seats in `who` learn nothing from here on, in hero mode or frozen
    /// as solved, and play their averages whatever a lock brings them.
    pub(super) fn settle_averages(&mut self, who: &[bool]) {
        self.nodes.par_iter().enumerate().for_each(|(node, nd)| {
            if nd.kind != KIND_ACTION || !who[nd.actor as usize] {
                return;
            }
            let len = nd.actions.len() * NUM_CLASSES;
            // SAFETY: &mut self, and every decision has a block of its own
            let sums = unsafe { &mut self.strat_sum.slice_mut()[nd.data_off..][..len] };
            self.settle_sums(node, sums);
        });
    }

    /// `average_strategy` as a held seat plays it: what a lock is made from.
    pub(super) fn settled_average(&self, node: usize) -> Vec<f32> {
        if let Some(f) = self.forced_sigma(node) {
            return f;
        }
        let nd = &self.nodes[node];
        // SAFETY: read-only; callers hold the solver, no traversal is running
        let sums = unsafe { &self.strat_sum.slice()[nd.data_off..] };
        let mut play = sums[..nd.actions.len() * NUM_CLASSES].to_vec();
        self.settle_sums(node, &mut play);
        normalize_actions(&mut play);
        play
    }

    // Freeze and partial edits copy the current policy. An iteration count
    // alone says nothing about a node that used to be forced or unreachable.
    pub(super) fn check_lock_source(
        &self,
        node: usize,
        reaches: &[Vec<f32>],
    ) -> Result<(), String> {
        if reaches.iter().any(|r| r.iter().sum::<f32>() <= 1e-12) {
            return Err("choose a decision with a solved strategy".into());
        }
        if self.forced_sigma(node).is_some() {
            return Ok(());
        }
        // An earlier edit can bring new hands here. Never copy the uniform
        // fallback from average_strategy for a hand that now has reach.
        let nd = &self.nodes[node];
        // SAFETY: read-only query on the idle solver, before the lock write.
        let sums = unsafe { self.strat_sum.slice() };
        for (h, &reach) in reaches[nd.actor as usize].iter().enumerate() {
            if reach > 0.0 && Self::strategy_mass(nd, sums, h).is_none() {
                return Err(format!(
                    "{} has no solved strategy for {} here. Re-solve before locking this decision.",
                    self.cfg.positions[nd.actor as usize],
                    super::equity::class_label(h)
                ));
            }
        }
        Ok(())
    }

    /// Fit a whole reaching range, or give each picked class an exact mix.
    /// No write until the whole request has been validated and priced.
    pub fn lock_point_frequencies(
        &mut self,
        path: &[usize],
        target: FrequencyLock,
    ) -> Result<(), String> {
        use FrequencyLock::*;
        let (node, reaches) = self.walk(path)?;
        let nd = &self.nodes[node];
        if nd.kind != KIND_ACTION {
            return Err("only action nodes can be locked".into());
        }
        let na = nd.actions.len();
        let freqs = match &target {
            Scale { freqs } | LeastLoss { freqs } | Hands { freqs, .. } => {
                normalize_freqs(freqs, na)?
            }
        };
        self.check_lock_source(node, &reaches)?;
        const NO_EVS: &str =
            "Least EV loss needs action EVs at this decision. Use Scale or pick hands.";
        let actor = nd.actor as usize;
        let ev_mass = if matches!(target, LeastLoss { .. }) {
            if self.rnr_active().is_some() {
                return Err("Least EV loss is unavailable with Trust the read (RNR). Use Scale or pick hands.".into());
            }
            // Each range can be reachable while their product is too small
            // to price. Check even the pure and already-matched fast paths.
            let mass = self.opponent_mass(actor, &reaches);
            if mass
                .iter()
                .any(|m| !m.is_finite() || *m <= Self::MIN_EV_MASS)
            {
                return Err(NO_EVS.into());
            }
            Some(mass)
        } else {
            None
        };

        let mut sigma = self.settled_average(node);
        let idx = node as u32;
        if let Hands { hands, .. } = target {
            if hands.is_empty()
                || hands.len() > NUM_CLASSES
                || hands.iter().any(|&h| h >= NUM_CLASSES)
            {
                return Err("pick one or more of the 169 hands".into());
            }
            let mut picked = self
                .point_edits
                .hands
                .get(&idx)
                .cloned()
                .unwrap_or_default();
            for h in hands {
                for (a, &f) in freqs.iter().enumerate() {
                    sigma[a * NUM_CLASSES + h] = f;
                }
                picked.push(h);
            }
            picked.sort_unstable();
            picked.dedup();
            return self.set_point_lock(idx, sigma, picked);
        }

        // walk() already includes the 6/4/12 combo counts. These weights are
        // exactly the ones used by node_view and the list of locks.
        if freqs.iter().filter(|&&f| f > 0.0).count() == 1 {
            // "Always" is exact, even for a hand with a tiny residual
            // chance of a different action. No action values are needed.
            for (row, &f) in sigma
                .as_chunks_mut::<NUM_CLASSES>()
                .0
                .iter_mut()
                .zip(&freqs)
            {
                row.fill(f);
            }
            return self.set_point_lock(idx, sigma, Vec::new());
        }
        let pot = nd.pot;
        let reach = &reaches[actor];
        let shares = |s: &[f32]| {
            let total: f64 = reach.iter().map(|&r| r as f64).sum();
            s.as_chunks::<NUM_CLASSES>()
                .0
                .iter()
                .map(|row| {
                    row.iter()
                        .zip(reach)
                        .map(|(&x, &r)| x as f64 * r as f64)
                        .sum::<f64>()
                        / total
                })
                .collect::<Vec<_>>()
        };
        let matches = |s: &[f32]| {
            shares(s).iter().zip(&freqs).all(|(&x, &f)| {
                if f == 0.0 {
                    x == 0.0
                } else {
                    (x - f as f64).abs() < 1e-6
                }
            })
        };
        if !matches(&sigma) {
            if let Some(valid) = ev_mass {
                // Prices are in bb per hand. As in Browse, card removal
                // changes the EV weight, never the displayed percentage.
                // Earlier edits may have changed the ranges sent to Leafnet
                // without advancing the iteration counter.
                if self.locks_moved() {
                    self.leaf_settle(false);
                }
                // Mode 3 respects every mandatory continuation, even on a
                // frozen or profiled seat whose reported bleed is unrestricted.
                let evs = self
                    .decision_values(node, &reaches, &valid, 3)?
                    .into_iter()
                    .map(|v| v.filter(|x| x.is_finite()).map(f64::from))
                    .collect::<Option<Vec<_>>>()
                    .ok_or(NO_EVS)?;
                sigma = fit_least_loss(
                    &sigma,
                    &evs,
                    &valid,
                    reach,
                    &freqs,
                    pot * QUICK_TAU_POT,
                    na,
                    NUM_CLASSES,
                )
                .0;
            } else {
                rake_to_target(&mut sigma, na, NUM_CLASSES, reach, &freqs);
            }
            // Pure hands can leave no mixed hands to scale. Take just the
            // surplus, pro rata, and split it among the short actions. Also
            // removes the very small residual after a numerical fit.
            let actual = shares(&sigma);
            let short: Vec<_> = freqs
                .iter()
                .zip(&actual)
                .map(|(&f, &x)| (f as f64 - x).max(0.0))
                .collect();
            let missing: f64 = short.iter().sum();
            if missing > 0.0 {
                for h in 0..NUM_CLASSES {
                    let mut spare = 0.0;
                    for a in 0..na {
                        if actual[a] > freqs[a] as f64 {
                            let s = &mut sigma[a * NUM_CLASSES + h];
                            let take = *s as f64 * (1.0 - freqs[a] as f64 / actual[a]);
                            spare += take;
                            *s -= take as f32;
                        }
                    }
                    for a in 0..na {
                        sigma[a * NUM_CLASSES + h] += (spare * short[a] / missing) as f32;
                    }
                }
            }
        }
        if !matches(&sigma) {
            return Err("could not match these frequencies at this decision".into());
        }
        self.set_point_lock(idx, sigma, Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preflop::equity::{self, class_combos, class_index, EquityTable};
    use std::sync::{Arc, OnceLock};

    fn game(rounds: usize) -> PreflopSolver {
        static EQ: OnceLock<Arc<EquityTable>> = OnceLock::new();
        let eq = EQ.get_or_init(|| {
            let path = format!(
                "{}/../../{}",
                env!("CARGO_MANIFEST_DIR"),
                equity::EXACT_PATH
            );
            Arc::new(EquityTable::load_or_build_exact(&path))
        });
        let cfg = serde_json::from_value(serde_json::json!({
            "positions":["SB","BB"],"posts":[0.5,1.],"stack":25.,
            "open_raises":[2.5],"raise_mults":[3.],"max_raises":2,"limp":true,
            "add_allin":false,"realization":"raw","card_removal":true
        }))
        .unwrap();
        let mut s = PreflopSolver::new(cfg, eq.clone()).unwrap();
        for _ in 0..rounds {
            s.iterate();
        }
        s
    }

    fn fold_profile() -> super::super::SeatProfile {
        let zeros = vec![0.; NUM_CLASSES];
        let policy = serde_json::json!({"call":zeros, "raise":zeros, "jam":zeros});
        serde_json::from_value(serde_json::json!({
            "name":"fold", "buckets":vec![policy; super::super::NUM_BUCKETS]
        }))
        .unwrap()
    }

    fn force(s: &mut PreflopSolver, path: &[usize], kind: &str, probability: f32) -> usize {
        let node = s.node_at(path).unwrap();
        let actions = &s.nodes[node].actions;
        let a = actions.iter().position(|a| a.kind == kind).unwrap();
        let mut sigma = vec![0.; actions.len() * NUM_CLASSES];
        for h in 0..NUM_CLASSES {
            sigma[a * NUM_CLASSES + h] = probability;
            sigma[((a + 1) % actions.len()) * NUM_CLASSES + h] = 1. - probability;
        }
        s.lock_point_strategy(path, sigma).unwrap();
        a
    }

    #[test]
    fn least_loss_refuses_rnr_even_with_a_pure_target_but_scale_still_works() {
        let mut s = game(5);
        s.set_table_keep(vec![false; 2], vec![None, Some(fold_profile())])
            .unwrap();
        s.set_hero(Some(0)).unwrap();
        for trust in [0., 0.5, 1.] {
            s.set_trust(Some(trust)).unwrap();
            for _ in 0..3 {
                s.iterate();
            }
            for freqs in [vec![0.4, 0., 0.6], vec![1., 0., 0.]] {
                let err = s
                    .lock_point_frequencies(&[], FrequencyLock::LeastLoss { freqs })
                    .unwrap_err();
                assert!(err.contains("RNR"), "{err}");
                assert!(!s.can_undo_point_lock());
            }
        }
        s.lock_point_frequencies(
            &[],
            FrequencyLock::Scale {
                freqs: vec![0.4, 0., 0.6],
            },
        )
        .unwrap();
    }

    #[test]
    fn least_loss_prices_a_mandatory_fold_even_for_static_seats() {
        for frozen in [true, false] {
            let mut s = game(5);
            s.set_table_keep(
                vec![frozen, false],
                vec![(!frozen).then(fold_profile), None],
            )
            .unwrap();
            let open = force(&mut s, &[], "raise", 0.5);
            let reraise = force(&mut s, &[open], "raise", 1.);
            force(&mut s, &[open, reraise], "fold", 1.);
            // Unrestricted bleed allows AA to call the 3-bet. In the actual
            // game even AA must fold, so opening always costs exactly 2.5.
            assert!(!s.constrained_br(0));
            let aa = open * NUM_CLASSES + 168;
            assert!(s.action_values(&[]).unwrap()[aa].unwrap() > -2.);
            let reaches = s.root_reaches();
            let mass = s.opponent_mass(0, &reaches);
            let ev = s.decision_values(0, &reaches, &mass, 3).unwrap();
            for v in &ev[open * NUM_CLASSES..(open + 1) * NUM_CLASSES] {
                assert!((v.unwrap() + 2.5).abs() < 1e-5);
            }
            // With identical costs and priors the fit treats every hand alike.
            let mut freqs = vec![0.; 3];
            freqs[open] = 0.4;
            freqs[(open + 1) % 3] = 0.6;
            s.lock_point_frequencies(&[], FrequencyLock::LeastLoss { freqs })
                .unwrap();
            let sigma = s.point_lock(&[]).unwrap().unwrap();
            for p in &sigma[open * NUM_CLASSES..(open + 1) * NUM_CLASSES] {
                assert!((*p - 0.4).abs() < 1e-3, "{p}");
            }
        }
    }

    #[test]
    fn least_loss_rejects_missing_prices_on_a_rare_multiway_line() {
        let base = game(0);
        let mut cfg = base.cfg.clone();
        cfg.positions.insert(0, "BTN".into());
        cfg.posts.insert(0, 0.);
        cfg.card_removal = false;
        let mut s = PreflopSolver::new(cfg, base.eq.clone()).unwrap();
        for _ in 0..5 {
            s.iterate();
        }
        let open = force(&mut s, &[], "raise", 1e-7);
        let fold = force(&mut s, &[open], "fold", 1e-7);
        let path = [open, fold];
        assert!(s.action_values(&path).unwrap().iter().all(Option::is_none));
        let freqs = vec![0.6, 0.3, 0.1];
        for freqs in [freqs.clone(), vec![1., 0., 0.]] {
            let err = s
                .lock_point_frequencies(&path, FrequencyLock::LeastLoss { freqs })
                .unwrap_err();
            assert!(err.contains("action EVs"), "{err}");
        }
        assert!(s.point_lock(&path).unwrap().is_none());
        s.lock_point_frequencies(&path, FrequencyLock::Scale { freqs })
            .unwrap();
    }

    #[test]
    fn freeze_needs_a_reachable_strategy_at_this_node() {
        let mut s = game(0);
        force(&mut s, &[], "fold", 1.);
        for _ in 0..4 {
            s.iterate();
        }
        s.unlock_point(&[]).unwrap();
        assert!(s.lock_point(&[], None).is_err());
        assert!(s.point_lock(&[]).unwrap().is_none());
        assert!(s.step_point_locks(false));
        assert!(s.point_lock(&[]).unwrap().is_some());
        let mut s = game(10);
        let open = force(&mut s, &[], "raise", 0.);
        assert!(s.lock_point(&[open], None).is_err());
        assert!(s.point_lock(&[open]).unwrap().is_none());
        s.unlock_point(&[]).unwrap();
        s.lock_point(&[open], None).unwrap();
    }

    #[test]
    fn freeze_requires_mass_for_each_arriving_class_after_an_open_widens() {
        let mut s = game(0);
        let aa = class_index(12, 12, false);
        let kk = class_index(11, 11, false);
        let actions = &s.nodes[0].actions;
        let open = actions.iter().position(|a| a.kind == "raise").unwrap();
        let fold = actions.iter().position(|a| a.kind == "fold").unwrap();
        let mut start = vec![0.; actions.len() * NUM_CLASSES];
        start[fold * NUM_CLASSES..(fold + 1) * NUM_CLASSES].fill(1.);
        start[fold * NUM_CLASSES + aa] = 0.;
        start[open * NUM_CLASSES + aa] = 1.;
        s.lock_point_strategy(&[], start.clone()).unwrap();
        let reraise = force(&mut s, &[open], "raise", 1.);
        let path = [open, reraise];
        for _ in 0..5 {
            s.iterate();
        }
        // KK has no mass but also no reach. AA alone is safe to freeze.
        s.lock_point(&path, None).unwrap();
        s.unlock_point(&path).unwrap();
        start[fold * NUM_CLASSES + kk] = 0.;
        start[open * NUM_CLASSES + kk] = 1.;
        s.lock_point_strategy(&[], start).unwrap();
        let (node, reaches) = s.walk(&path).unwrap();
        assert!(reaches[0][aa] > 0. && reaches[0][kk] > 0.);
        assert_eq!(s.average_strategy(node)[kk], 0.5);
        let err = s.lock_point(&path, None).unwrap_err();
        assert!(err.contains("KK"), "{err}");
        assert!(s.point_lock(&path).unwrap().is_none());
        // The rejected edit did not enter history. A fresh solve supplies KK.
        for _ in 0..5 {
            s.iterate();
        }
        s.lock_point(&path, None).unwrap();
        assert!(s.point_lock(&path).unwrap().is_some());
    }

    #[test]
    fn hands_cannot_copy_a_negative_probability_from_another_class() {
        let mut s = game(3);
        let off = s.nodes[0].data_off;
        // SAFETY: this test exclusively owns the idle solver.
        unsafe {
            let sums = s.strat_sum.slice_mut();
            sums[off] = -0.1;
            sums[off + NUM_CLASSES] = 1.1;
        }
        let err = s
            .lock_point_frequencies(
                &[],
                FrequencyLock::Hands {
                    freqs: vec![0.5, 0., 0.5],
                    hands: vec![168],
                },
            )
            .unwrap_err();
        assert!(err.contains("invalid frequency"), "{err}");
        assert!(!s.can_undo_point_lock());
        assert!(s.point_lock(&[]).unwrap().is_none());
    }

    #[test]
    fn frequency_weight_limits_match_the_preflop_api() {
        let mut s = game(3);
        for weight in [1e-9f32, 1.1e9] {
            assert!(s
                .lock_point_frequencies(
                    &[],
                    FrequencyLock::Scale {
                        freqs: vec![weight, 0., 0.]
                    }
                )
                .is_err());
        }
        assert!(!s.can_undo_point_lock());
        for weight in [1.01e-9f32, 1e9] {
            s.lock_point_frequencies(
                &[],
                FrequencyLock::Scale {
                    freqs: vec![weight, 0., 0.],
                },
            )
            .unwrap();
        }
    }

    #[cfg(feature = "preflop-research")]
    #[test]
    fn compact_refinement_refuses_models_it_cannot_copy_before_gpu_setup() {
        use crate::side_game::SideGame;
        let base = game(0);
        let mut cfg = base.cfg.clone();
        cfg.side_game = Some(SideGame::StandUp {
            amount: 1.,
            standing: vec![true; 2],
        });
        let side = PreflopSolver::new(cfg, base.eq.clone()).unwrap();
        assert!(side.icm.is_some());
        let mut trust = game(0);
        trust.set_trust(Some(0.5)).unwrap();
        let mut cfg = base.cfg.clone();
        cfg.realization = "leafnet".into();
        cfg.leaf_net = Some("v1".into());
        let leaf = PreflopSolver::new(cfg, base.eq.clone()).unwrap();
        assert!(leaf.leaf.is_some());
        for mut s in [side, trust, leaf] {
            let before = s.average_strategy(0);
            let err = s.research_refine_branch_gpu(&[1], 1, 2).unwrap_err();
            assert!(err.contains("does not support"), "{err}");
            assert_eq!(s.average_strategy(0), before);
            assert_eq!(s.iteration, 0);
        }
    }

    fn assert_strategy(sigma: &[f32]) {
        assert!(sigma.iter().all(|&x| (0.0..=1.0).contains(&x)));
        for h in 0..NUM_CLASSES {
            let sum = sigma
                .as_chunks::<NUM_CLASSES>()
                .0
                .iter()
                .map(|row| row[h])
                .sum::<f32>();
            assert!((sum - 1.).abs() < 1e-6, "class {h} sums to {sum}");
        }
    }

    #[test]
    fn fits_weight_the_hands_that_actually_arrive_at_the_second_decision() {
        let mut s = game(50);
        let root = s.node_view(&[]).unwrap();
        let raise = root.actions.iter().position(|a| a.kind == "raise").unwrap();
        let fold = root.actions.iter().position(|a| a.kind == "fold").unwrap();
        let reply = s.node_view(&[raise]).unwrap();
        let reraise = reply
            .actions
            .iter()
            .position(|a| a.kind == "raise")
            .unwrap();
        let path = [raise, reraise];
        // Exactly 6 * 1 + 4 * .25 + 12 * .5 = 13 combos raise.
        let aa = class_index(12, 12, false);
        let aks = class_index(12, 11, true);
        let ako = class_index(12, 11, false);
        let mut start = vec![0.; root.actions.len() * NUM_CLASSES];
        start[fold * NUM_CLASSES..(fold + 1) * NUM_CLASSES].fill(1.);
        for (h, p) in [(aa, 1.), (aks, 0.25), (ako, 0.5)] {
            start[raise * NUM_CLASSES + h] = p;
            start[fold * NUM_CLASSES + h] = 1. - p;
        }
        s.lock_point_strategy(&[], start).unwrap();
        // Begin with only folds. Multipliers alone cannot create a call.
        let freqs = vec![0.37, 0.63];
        s.lock_point_frequencies(
            &path,
            FrequencyLock::Scale {
                freqs: vec![1., 0.],
            },
        )
        .unwrap();
        for target in [
            FrequencyLock::Scale {
                freqs: freqs.clone(),
            },
            FrequencyLock::LeastLoss {
                freqs: freqs.clone(),
            },
        ] {
            s.lock_point_frequencies(&path, target).unwrap();
            let sigma = s.point_lock(&path).unwrap().unwrap();
            assert_strategy(sigma);
            for (row, want) in sigma.as_chunks::<NUM_CLASSES>().0.iter().zip(&freqs) {
                let got = (6. * row[aa] + row[aks] + 6. * row[ako]) / 13.;
                assert!((got - want).abs() < 1e-6, "{got} != {want}");
            }
            assert!(s.step_point_locks(false));
            assert_eq!(s.point_lock(&path).unwrap().unwrap()[aa], 1.);
        }
        // Eliminate every arriving hand. The lock is still listed and
        // removable, but an aggregate percentage would have no denominator.
        s.lock_point_frequencies(
            &[],
            FrequencyLock::Scale {
                freqs: (0..root.actions.len())
                    .map(|i| if i == fold { 1. } else { 0. })
                    .collect(),
            },
        )
        .unwrap();
        let before = s.point_lock(&path).unwrap().unwrap().to_vec();
        assert!(s
            .lock_point_frequencies(&path, FrequencyLock::Scale { freqs })
            .is_err());
        assert_eq!(s.point_lock(&path).unwrap().unwrap(), before);
        assert!(s
            .point_locks_view()
            .iter()
            .any(|v| v.path == path && !v.reachable));
    }

    #[test]
    fn least_loss_uses_decision_values_and_not_just_proportions() {
        let mut s = game(100);
        let evs = s.action_values(&[]).unwrap();
        let score = |sigma: &[f32]| {
            sigma
                .iter()
                .enumerate()
                .map(|(i, &p)| {
                    class_combos(i % NUM_CLASSES) as f64 * p as f64 * evs[i].unwrap() as f64 / 1326.
                })
                .sum::<f64>()
        };
        // At the root there are no earlier actions and each hand has
        // the same card-removal weight. Compare at the exact same target.
        let freqs = vec![0.8, 0.0, 0.2];
        let mut values = Vec::new();
        for target in [
            FrequencyLock::Scale {
                freqs: freqs.clone(),
            },
            FrequencyLock::LeastLoss {
                freqs: freqs.clone(),
            },
        ] {
            s.lock_point_frequencies(&[], target).unwrap();
            let sigma = s.point_lock(&[]).unwrap().unwrap();
            assert_strategy(sigma);
            for (row, want) in sigma.as_chunks::<NUM_CLASSES>().0.iter().zip(&freqs) {
                let got = row
                    .iter()
                    .enumerate()
                    .map(|(h, &p)| class_combos(h) * p)
                    .sum::<f32>()
                    / 1326.;
                assert!((got - want).abs() < 1e-6);
            }
            assert!(sigma[NUM_CLASSES..2 * NUM_CLASSES].iter().all(|&x| x == 0.));
            values.push(score(sigma));
            s.step_point_locks(false);
        }
        assert!(values[1] > values[0] + 1e-4, "{values:?}");
    }

    #[test]
    fn edits_are_bounded_exact_and_only_a_change_replaces_redo() {
        let mut s = game(0);
        let lock = |f| FrequencyLock::Hands {
            freqs: vec![f, 1. - f, 0.],
            hands: vec![168],
        };
        assert!(s.lock_point_frequencies(&[], lock(0.5)).is_err());
        assert!(!s.can_undo_point_lock());
        for _ in 0..5 {
            s.iterate();
        }
        for i in 0..110 {
            s.lock_point_frequencies(&[], lock(i as f32 / 110.))
                .unwrap();
        }
        let last = s.point_lock(&[]).unwrap().unwrap().to_vec();
        let mut count = 0;
        while s.step_point_locks(false) {
            count += 1;
        }
        assert_eq!(count, 100);
        assert!(!s.can_undo_point_lock());
        assert!(s.can_redo_point_lock());
        let again = s.point_lock(&[]).unwrap().unwrap().to_vec();
        s.lock_point(&[], None).unwrap();
        assert!(s.can_redo_point_lock());
        assert_eq!(s.point_lock(&[]).unwrap().unwrap(), again);
        while s.step_point_locks(true) {}
        assert_eq!(s.point_lock(&[]).unwrap().unwrap(), last);
        assert!(s.step_point_locks(false));
        s.lock_point_frequencies(&[], lock(0.01)).unwrap();
        assert!(!s.can_redo_point_lock());
    }
}
