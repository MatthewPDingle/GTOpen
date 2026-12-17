//! How far two solves of one game are from each other, decision by decision.
use serde::Serialize;

use super::{equity::class_prob, PreflopSolver, KIND_ACTION, NUM_CLASSES};

/// Average-strategy distance of a candidate solve from a reference solve.
/// Every decision of a hand class is weighted by how often the reference
/// reaches it (independent ranges, no card removal: a weight, not a deal count).
#[derive(Debug, Clone, Serialize)]
pub struct StrategyDistance {
    /// Decisions (node x hand class) with any reach in the reference.
    pub decisions: usize,
    /// Reach-weighted mean of half the summed absolute frequency differences,
    /// in percentage points: 0 = same play, 100 = never the same action.
    pub mean_points: f64,
    /// Share of the reach weight (percent) where the play differs by more
    /// than 5 and more than 20 percentage points.
    pub over_5_points: f64,
    pub over_20_points: f64,
    /// The same mean over decisions reached at least once in 10,000 hands.
    pub mean_points_common: f64,
}

impl PreflopSolver {
    pub fn strategy_distance(&self, candidate: &PreflopSolver) -> Result<StrategyDistance, String> {
        if self.nodes.len() != candidate.nodes.len() || self.n != candidate.n {
            return Err("the two solves are not the same game".into());
        }
        let mut reach: Vec<Vec<f32>> = (0..self.n).map(|_| vec![1.0; NUM_CLASSES]).collect();
        let mut sum = Sums::default();
        self.distance_walk(candidate, 0, &mut reach, &mut sum)?;
        if sum.weight <= 0.0 {
            return Err("no decision is reached".into());
        }
        Ok(StrategyDistance {
            decisions: sum.decisions,
            mean_points: 100.0 * sum.distance / sum.weight,
            over_5_points: 100.0 * sum.over_5 / sum.weight,
            over_20_points: 100.0 * sum.over_20 / sum.weight,
            mean_points_common: if sum.common_weight > 0.0 {
                100.0 * sum.common_distance / sum.common_weight
            } else {
                0.0
            },
        })
    }

    fn distance_walk(
        &self,
        candidate: &PreflopSolver,
        node: usize,
        reach: &mut Vec<Vec<f32>>,
        sum: &mut Sums,
    ) -> Result<(), String> {
        let nd = &self.nodes[node];
        if nd.kind != KIND_ACTION {
            return Ok(());
        }
        let other = &candidate.nodes[node];
        if other.kind != KIND_ACTION
            || other.actions.len() != nd.actions.len()
            || other.actor != nd.actor
        {
            return Err("the two solves are not the same game".into());
        }
        let actor = nd.actor as usize;
        let na = nd.actions.len();
        let mine = self.average_strategy(node);
        let theirs = candidate.average_strategy(node);
        // How often the others let the hand get here.
        let mut others = 1f64;
        for (p, r) in reach.iter().enumerate() {
            if p != actor {
                others *= (0..NUM_CLASSES)
                    .map(|h| class_prob(h) as f64 * r[h] as f64)
                    .sum::<f64>();
            }
        }
        if others <= 0.0 {
            return Ok(());
        }
        for h in 0..NUM_CLASSES {
            let weight = others * class_prob(h) as f64 * reach[actor][h] as f64;
            if weight <= 0.0 {
                continue;
            }
            let distance = 0.5
                * (0..na)
                    .map(|a| (mine[a * NUM_CLASSES + h] - theirs[a * NUM_CLASSES + h]).abs() as f64)
                    .sum::<f64>();
            sum.decisions += 1;
            sum.weight += weight;
            sum.distance += weight * distance;
            if distance > 0.05 {
                sum.over_5 += weight;
            }
            if distance > 0.20 {
                sum.over_20 += weight;
            }
            if weight >= 1e-4 * class_prob(h) as f64 {
                sum.common_weight += weight;
                sum.common_distance += weight * distance;
            }
        }
        for a in 0..na {
            let kept = reach[actor].clone();
            let mut any = false;
            for h in 0..NUM_CLASSES {
                reach[actor][h] *= mine[a * NUM_CLASSES + h];
                any |= reach[actor][h] > 0.0;
            }
            if any {
                self.distance_walk(candidate, self.child(node, a), reach, sum)?;
            }
            reach[actor] = kept;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Sums {
    decisions: usize,
    weight: f64,
    distance: f64,
    over_5: f64,
    over_20: f64,
    common_weight: f64,
    common_distance: f64,
}
