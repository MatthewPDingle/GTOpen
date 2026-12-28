//! Diagnostics of existing terminal pricing, not a replacement value model.
use serde::Serialize;

use super::{PreflopSolver, KIND_POT_SHARE, NUM_CLASSES};

#[derive(Debug, Clone, Serialize)]
pub struct ContinuationPlayerValue {
    pub position: String,
    /// Gross-pot-share convention: future play is modeled; preflop sunk
    /// investment is not subtracted. This is not a solved postflop value.
    pub value_bb: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContinuationEstimate {
    pub model: String,
    pub players: Vec<ContinuationPlayerValue>,
    pub pot_bb: f64,
    pub total_value_bb: f64,
    /// Pot minus both modeled values. May include approximation error;
    /// never label this as measured or expected rake.
    pub unallocated_bb: f64,
    pub requested_rake_pct: f64,
    pub requested_rake_cap_bb: f64,
    pub rake_on_starting_pot_bb: f64,
    pub requested_rake_applied: bool,
    pub note: String,
}

impl PreflopSolver {
    /// Read-only one-action deviations. By default, use the saved average
    /// strategy at every later decision. Values are in original bb relative
    /// to folding here, conditioned on opponents reaching this node (using
    /// blocker-adjusted chances when `card_removal` is enabled).
    /// `best_response` optimizes only the acting player's later decisions;
    /// opponents keep their saved policies. Useful for unused branches where
    /// the hero's average continuation may be poorly accumulated.
    pub fn diagnostic_action_evs(
        &self,
        path: &[usize],
        best_response: bool,
    ) -> Result<Vec<Vec<f64>>, String> {
        let (node, mut reaches) = self.walk(path)?;
        let nd = &self.nodes[node];
        if nd.kind != super::KIND_ACTION {
            return Err("expected an action node".into());
        }
        if self.stop_requested() {
            return Err("evaluation cancelled".into());
        }
        let p = nd.actor as usize;
        for r in &mut reaches {
            let mass: f32 = r.iter().sum();
            if !mass.is_finite() || mass <= 0.0 {
                return Err("unreachable node".into());
            }
            for v in r {
                *v /= mass;
            }
        }
        let mut mass = [1f64; NUM_CLASSES];
        if self.cfg.card_removal {
            super::removal::reach_chances(p, &reaches, &mut mass);
        } else {
            let plain: f64 = reaches
                .iter()
                .enumerate()
                .filter(|(q, _)| *q != p)
                .map(|(_, r)| r.iter().sum::<f32>() as f64)
                .product();
            mass = [plain; NUM_CLASSES];
        }
        let mut result = Vec::new();
        for a in 0..nd.actions.len() {
            let values = self.traverse(
                self.child(node, a),
                p,
                &mut reaches.clone(),
                if best_response { 2 } else { 1 },
                0,
            );
            if self.stop_requested() {
                return Err("evaluation cancelled".into());
            }
            result.push(
                values
                    .into_iter()
                    .enumerate()
                    .map(|(h, v)| {
                        if mass[h] > 1e-12 {
                            v as f64 / mass[h] + nd.invested[p]
                        } else {
                            0.0
                        }
                    })
                    .collect(),
            );
        }
        Ok(result)
    }

    pub(super) fn continuation_estimate(
        &self,
        node: usize,
        reaches: &[Vec<f32>],
    ) -> Option<ContinuationEstimate> {
        let nd = &self.nodes[node];
        if nd.kind != KIND_POT_SHARE || nd.live.count_ones() != 2 {
            return None;
        }
        // Normalize every seat, including folded seats, to remove path mass
        // without dividing by a potentially tiny product of path probabilities.
        // terminal_value remains the single source of the pricing formula.
        let mut normalized = Vec::with_capacity(self.n);
        for reach in reaches {
            let mass: f32 = reach.iter().sum();
            if !mass.is_finite() || mass <= 0.0 {
                return None;
            }
            normalized.push(reach.iter().map(|v| v / mass).collect::<Vec<_>>());
        }
        let live: Vec<usize> = (0..self.n).filter(|p| nd.live & (1 << p) != 0).collect();
        let left = live
            .iter()
            .map(|&p| self.cfg.left(p, nd.invested[p]))
            .fold(f64::INFINITY, f64::min)
            .max(0.0);
        let all_in = left / nd.pot <= 1e-9;
        let calibrated = self.fit.is_some() && !all_in && self.cfg.realization == "calibrated";
        let model = if all_in {
            "all_in_equity"
        } else if calibrated {
            "calibrated"
        } else if self
            .leaf_correction(node, (0..self.n).find(|q| nd.live & (1 << q) != 0)?)
            .is_some()
        {
            "leafnet"
        } else if super::balanced_family(&self.cfg.realization) {
            "balanced"
        } else if self.cfg.realization == "raw" {
            "raw"
        } else {
            "static"
        };
        // What the hand is worth to seat p from here, over the hands it holds.
        let value_of = |p: usize| -> Option<f64> {
            let mut values = [0.0; NUM_CLASSES];
            self.terminal_value(node, p, &normalized, &mut values);
            let mut prob = [1.0; NUM_CLASSES];
            if self.cfg.card_removal {
                super::removal::reach_chances(p, &normalized, &mut prob);
            } else {
                let plain: f64 = normalized
                    .iter()
                    .enumerate()
                    .filter(|(q, _)| *q != p)
                    .map(|(_, r)| r.iter().sum::<f32>() as f64)
                    .product();
                prob = [plain; NUM_CLASSES];
            }
            let net: f64 = normalized[p]
                .iter()
                .zip(values)
                .map(|(&w, v)| w as f64 * v as f64)
                .sum();
            let denom: f64 = normalized[p]
                .iter()
                .zip(prob)
                .map(|(&w, pr)| w as f64 * pr)
                .sum();
            (denom.is_finite() && denom > 1e-12).then(|| net / denom + nd.invested[p])
        };
        let mut players = Vec::with_capacity(2);
        for p in live {
            players.push(ContinuationPlayerValue {
                position: self.cfg.positions[p].clone(),
                value_bb: value_of(p)?,
            });
        }
        let total_value_bb = players.iter().map(|p| p.value_bb).sum::<f64>();
        // A side game also moves money to and from the players who folded;
        // it adds up to nothing over the table.
        let others_bb: f64 = if self.has_side_game() {
            (0..self.n)
                .filter(|p| nd.live & (1 << p) == 0)
                .map(value_of)
                .sum::<Option<f64>>()?
        } else {
            0.0
        };
        let note = if calibrated {
            "The calibrated model embeds its training rake; this heads-up continuation does not respond to the requested rake. The unallocated amount combines embedded rake and model error, so it is not an expected-rake estimate. Send to postflop setup to solve a selected board with the requested rake."
        } else if model == "leafnet" {
            "Each hand is valued by how it plays after the flop, learned from many thousands of solved flops, for these ranges, pot, stacks and rake. The flop itself is not solved here; send it to postflop setup to solve a board."
        } else if model == "balanced" {
            "A simple estimate: the pot is shared out by how strong each hand is, with the rake taken once from the pot. Play after the flop is not solved here; send it to postflop setup to solve a board."
        } else if all_in {
            "Everyone is all-in, so each hand gets its share of the pot at showdown, less the rake."
        } else {
            "This approximation deducts the requested rake on the starting pot. It does not model how future betting changes rake; positional adjustments and equity sampling can also affect the total. Send to postflop setup for a selected-board solve."
        };
        Some(ContinuationEstimate {
            model: model.into(),
            players,
            pot_bb: nd.pot,
            total_value_bb,
            unallocated_bb: nd.pot - total_value_bb - others_bb,
            requested_rake_pct: self.cfg.rake_pct,
            requested_rake_cap_bb: self.cfg.rake_cap,
            rake_on_starting_pot_bb: self.rake_of(nd.pot),
            requested_rake_applied: !calibrated,
            note: if self.seven_deuce.is_some() {
                format!("{note} The values count the seven-deuce prize, won and paid.")
            } else if self.has_side_game() {
                format!("{note} The values count what winning the pot is worth in the side game.")
            } else {
                note.into()
            },
        })
    }
}
