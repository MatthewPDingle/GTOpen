//! A measured player model's answers, moved with everything about the spot.
//!
//! `stats.dataset` holds one answer per situation, seat and table size. A
//! `SpotRule` moves it with the rest: stacks, sizes, who raised, how many
//! limped or called, whether the player raised before. It is a small network
//! that was fitted to the same hands as the answers. docs/spot_rule.md lists
//! what it sees; whoever fits one must use the same numbers.
use serde::{Deserialize, Serialize};

use super::{
    dataset::DatasetModel, BucketPolicy, PNode, PreflopSolver, BUCKET_SQUEEZE, BUCKET_UNOPENED,
    BUCKET_VS_3BET, BUCKET_VS_LIMPS, BUCKET_VS_RAISE,
};

/// How many numbers describe a spot.
pub const SPOT_INPUTS: usize = 38;
const HANDS: usize = 169;
/// Fold, call (or check, or limp), raise, all-in.
const ACTIONS: usize = 4;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SpotRule {
    pub hidden: usize,
    /// Numbers per hand: a hand's log odds of an action move by the product of
    /// its numbers and the action's.
    pub rank: usize,
    /// `[inputs x hidden] [hidden] [hidden x hidden] [hidden]
    /// [hidden x (actions x rank)] [actions x rank] [169 x rank]`.
    pub weights: Vec<f32>,
}

/// What an answer depends on. Seats as in `DatasetRow`: BTN=0, CO=1, and so
/// on back; SB=-1, BB=-2. Amounts in big blinds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Spot {
    /// Index into the situations of docs/spot_rule.md.
    pub situation: usize,
    pub role: i32,
    pub raiser: Option<i32>,
    /// TO amount faced, never more than the player's own stack; 0 = no raise.
    pub faced: f64,
    /// The smaller of the player's stack and the biggest other live one.
    pub effective: f64,
    /// The player raised earlier in the hand.
    pub raised: bool,
    pub raises: u8,
    pub limpers: u8,
    /// Calls of the latest raise.
    pub callers: u8,
    pub players: usize,
    /// The player's own blind or straddle.
    pub posted: f64,
}

impl Spot {
    pub(super) fn inputs(&self) -> [f32; SPOT_INPUTS] {
        let mut x = [0f64; SPOT_INPUTS];
        let seat = |role: i32| (role.clamp(-2, 4) + 2) as usize;
        x[self.situation] = 1.0;
        x[8 + seat(self.role)] = 1.0;
        x[15] = self.role.max(-1) as f64 / 4.0;
        if let Some(raiser) = self.raiser {
            x[16 + seat(raiser)] = 1.0;
            x[23] = raiser.max(-1) as f64 / 4.0;
        }
        let depth = self.effective.clamp(3.0, 600.0);
        if self.faced > 0.0 {
            let f = (self.faced.clamp(2.0, 300.0) / 2.0).ln();
            let all_in = if self.faced >= 0.9 * depth { 1.0 } else { 0.0 };
            x[24] = f;
            x[25] = f * f / 2.0;
            x[26] = (self.faced / depth).min(1.0);
            x[27] = all_in;
            x[28] = all_in * f;
        }
        let d = (depth / 150.0).ln();
        x[29] = d;
        x[30] = d * d;
        x[31] = if self.raises == 0 { d } else { 0.0 };
        x[32] = self.raised as u8 as f64;
        x[33] = (self.raises > 2) as u8 as f64;
        x[34] = self.limpers.min(3) as f64 / 3.0;
        // who came in for the latest price: before a raise, the limpers
        let in_for_it = if self.raises == 0 {
            self.limpers
        } else {
            self.callers
        };
        x[35] = in_for_it.min(4) as f64 / 3.0;
        x[36] = (self.players.max(5) as f64 - 7.0) / 2.0;
        x[37] = self.posted / 2.0;
        x.map(|v| v as f32)
    }
}

impl SpotRule {
    fn len(hidden: usize, rank: usize) -> usize {
        let out = ACTIONS * rank;
        (SPOT_INPUTS + 1) * hidden + (hidden + 1) * hidden + (hidden + 1) * out + HANDS * rank
    }

    pub fn valid(&self) -> bool {
        (1..=256).contains(&self.hidden)
            && (1..=64).contains(&self.rank)
            && self.weights.len() == Self::len(self.hidden, self.rank)
            && self
                .weights
                .iter()
                .all(|v| v.is_finite() && v.abs() <= 1000.0)
    }

    /// Move a policy's log odds by the spot.
    pub(super) fn apply(&self, policy: &BucketPolicy, spot: &Spot) -> BucketPolicy {
        let (hidden, out) = (self.hidden, ACTIONS * self.rank);
        let mut rest = &self.weights[..];
        let mut layer = |x: &[f32], n: usize, last: bool| -> Vec<f32> {
            let (w, tail) = rest.split_at(x.len() * n);
            let (bias, tail) = tail.split_at(n);
            rest = tail;
            let mut y = bias.to_vec();
            for (x, w) in x.iter().zip(w.chunks_exact(n)).filter(|(x, _)| **x != 0.0) {
                for (y, w) in y.iter_mut().zip(w) {
                    *y += x * w;
                }
            }
            if !last {
                y.iter_mut().for_each(|v| *v = v.max(0.0));
            }
            y
        };
        let y = layer(&spot.inputs(), hidden, false);
        let y = layer(&y, hidden, false);
        let by_action = layer(&y, out, true);
        let mut moved = policy.clone();
        for (h, hand) in rest.chunks_exact(self.rank).enumerate() {
            let (call, raise, jam) = (policy.call[h], policy.raise[h], policy.jam[h]);
            let mut odds = [1.0 - call - raise - jam, call, raise, jam].map(|p| p.max(1e-6).ln());
            for (odds, action) in odds.iter_mut().zip(by_action.chunks_exact(self.rank)) {
                *odds += hand.iter().zip(action).map(|(a, b)| a * b).sum::<f32>();
            }
            let top = odds.iter().copied().fold(f32::MIN, f32::max);
            let odds = odds.map(|z| (z - top).exp());
            let total: f32 = odds.iter().sum();
            moved.call[h] = odds[1] / total;
            moved.raise[h] = odds[2] / total;
            moved.jam[h] = odds[3] / total;
        }
        moved
    }
}

impl PreflopSolver {
    /// The spot at an action node, as a measured model sees it.
    pub(super) fn spot(&self, node: usize) -> Spot {
        let nd: &PNode = &self.nodes[node];
        let seat = nd.actor as usize;
        let cold = self.is_cold(nd);
        let free = nd.actions.iter().any(|a| a.kind == "check");
        let situation = match nd.bucket {
            BUCKET_UNOPENED => 0,
            BUCKET_VS_LIMPS if free => 2,
            BUCKET_VS_LIMPS => 1,
            BUCKET_VS_RAISE | BUCKET_SQUEEZE if !cold => 7,
            BUCKET_VS_RAISE => 3,
            BUCKET_SQUEEZE => 4,
            BUCKET_VS_3BET if cold => 6,
            _ => 5,
        };
        let raiser = (nd.raises > 0 && (nd.aggressor as usize) < self.n)
            .then(|| DatasetModel::role_of(&self.cfg, nd.aggressor as usize));
        Spot {
            situation,
            role: DatasetModel::role_of(&self.cfg, seat),
            raiser,
            faced: if raiser.is_some() {
                self.faced_to(node).min(self.cfg.stack_of(seat))
            } else {
                0.0
            },
            effective: self.plays_for(node),
            raised: nd.raised & (1 << seat) != 0,
            raises: nd.raises,
            limpers: nd.limpers,
            callers: nd.callers,
            players: self.n,
            posted: self.cfg.posts[seat],
        }
    }

    /// What moved a model's answer at a node, for the line under its range.
    pub(super) fn spot_words(&self, node: usize) -> String {
        let spot = self.spot(node);
        let many = |n: u8, one: &str| match n {
            0 => String::new(),
            1 => format!(", 1 {one}"),
            n => format!(", {n} {one}s"),
        };
        let raise = match spot.raiser {
            Some(_) => format!(
                "{} raised to {:.1} bb, ",
                self.cfg.positions[self.nodes[node].aggressor as usize], spot.faced
            ),
            None => String::new(),
        };
        format!(
            "Moved to fit this spot: {raise}{:.0} bb effective{}{}.",
            spot.effective,
            many(spot.limpers, "limper"),
            many(spot.callers, "caller"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot() -> Spot {
        Spot {
            situation: 4,
            role: 0,
            raiser: Some(3),
            faced: 5.0,
            effective: 300.0,
            raised: false,
            raises: 1,
            limpers: 0,
            callers: 2,
            players: 8,
            posted: 0.0,
        }
    }

    fn even() -> BucketPolicy {
        BucketPolicy {
            raise_multiples: vec![],
            raise_sizes: vec![],
            call: vec![0.25; HANDS],
            raise: vec![0.25; HANDS],
            jam: vec![0.25; HANDS],
            raise_size: "max".into(),
        }
    }

    /// The numbers come from a separate implementation of docs/spot_rule.md, on
    /// the same made-up weights.
    #[test]
    fn a_rule_follows_the_written_steps() {
        let (hidden, rank) = (3, 2);
        let weights = (0..SpotRule::len(hidden, rank))
            .map(|i| ((i * 37 % 101) as f32 - 50.0) / 60.0)
            .collect();
        let rule = SpotRule {
            hidden,
            rank,
            weights,
        };
        assert!(rule.valid());
        let p = rule.apply(&even(), &spot());
        let want = [
            (0, 0.717622, 0.163903, 0.072753),
            (50, 0.093874, 0.489043, 0.290729),
            (168, 0.068242, 0.119925, 0.274915),
        ];
        for (h, call, raise, jam) in want {
            for (got, want) in [(p.call[h], call), (p.raise[h], raise), (p.jam[h], jam)] {
                assert!((got - want).abs() < 1e-5, "hand {h}: {got} is not {want}");
            }
        }
    }

    #[test]
    fn a_rule_of_zeros_changes_nothing() {
        let rule = SpotRule {
            hidden: 4,
            rank: 2,
            weights: vec![0.0; SpotRule::len(4, 2)],
        };
        let p = rule.apply(&even(), &spot());
        for h in 0..HANDS {
            assert!((p.call[h] - 0.25).abs() < 1e-6 && (p.jam[h] - 0.25).abs() < 1e-6);
        }
    }

    #[test]
    fn a_damaged_rule_is_refused() {
        let good = SpotRule {
            hidden: 4,
            rank: 2,
            weights: vec![0.5; SpotRule::len(4, 2)],
        };
        assert!(good.valid());
        let mut short = good.clone();
        short.weights.pop();
        let mut broken = good.clone();
        broken.weights[3] = f32::NAN;
        assert!(!short.valid() && !broken.valid() && !SpotRule::default().valid());
    }
}
