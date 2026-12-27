//! A solved game's preflop play in a few numbers: how often each seat
//! folds, calls and raises in each kind of spot (first in, facing an open,
//! facing an open and a caller, ...), and how often a hand sees a flop
//! heads-up, three-way or with more players.
//!
//! Made to compare two solves of one game, the way the three-player leaf
//! net ([`super::leaf3`]) is judged: cold calls, overcalls and squeezes
//! are where the value of a three-player flop shows.
use super::{KIND_ACTION, KIND_FOLD_WIN, PreflopSolver, equity::NUM_CLASSES};

/// The kinds of spot a decision is counted under, in the order of
/// [`Shape::rows`]. A decision that fits none (a second limp-raise, a
/// five-bet) is left out.
pub const SPOTS: [&str; 7] = [
    "first in",
    "facing a limp",
    "facing an open",
    "facing an open and a caller",
    "facing a 3-bet, not in yet",
    "opener facing a 3-bet",
    "opener facing a 3-bet and a caller",
];

/// One seat's play in one kind of spot.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ShapeRow {
    pub spot: String,
    pub seat: String,
    /// Chance a dealt hand brings this seat to such a decision.
    pub weight: f64,
    /// Shares of those decisions (they add up to 1): fold, call or check,
    /// raise or jam.
    pub fold: f64,
    pub call: f64,
    pub raise: f64,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Shape {
    /// Every (spot, seat) a hand reaches, spots in the order of [`SPOTS`],
    /// seats in table order.
    pub rows: Vec<ShapeRow>,
    /// Chance a dealt hand ends with no flop (everyone folded to one
    /// player), or with two, three, four or more players seeing one
    /// (all-in pots counted by their players).
    pub flops: [f64; 4],
}

/// What has happened before a decision, as far as [`SPOTS`] asks.
#[derive(Clone, Copy)]
struct Line {
    raises: u8,
    /// Calls since the last raise (limps when nobody has raised).
    callers: u8,
    /// Seats that have called or raised.
    acted: u32,
    opener: u8,
}

impl Line {
    fn spot(&self, actor: usize) -> Option<usize> {
        let fresh = self.acted & (1 << actor) == 0;
        match (self.raises, self.callers, fresh) {
            (0, 0, true) => Some(0),
            (0, _, true) => Some(1),
            (1, 0, true) => Some(2),
            (1, _, true) => Some(3),
            (2, _, true) => Some(4),
            (2, 0, false) if self.opener as usize == actor => Some(5),
            (2, _, false) if self.opener as usize == actor => Some(6),
            _ => None,
        }
    }
}

impl PreflopSolver {
    /// The game's play under the average strategies (see the module text).
    pub fn shape(&self) -> Shape {
        // [spot][seat] -> mass of fold, call, raise
        let mut mass = vec![vec![[0f64; 3]; self.n]; SPOTS.len()];
        let mut flops = [0f64; 4];
        let mut reaches = self.root_reaches();
        let line = Line {
            raises: 0,
            callers: 0,
            acted: 0,
            opener: u8::MAX,
        };
        self.shape_walk(0, &mut reaches, line, &mut mass, &mut flops);
        let mut rows = Vec::new();
        for (spot, seats) in mass.iter().enumerate() {
            for (seat, m) in seats.iter().enumerate() {
                let weight: f64 = m.iter().sum();
                if weight > 0.0 {
                    rows.push(ShapeRow {
                        spot: SPOTS[spot].into(),
                        seat: self.cfg.positions[seat].clone(),
                        weight,
                        fold: m[0] / weight,
                        call: m[1] / weight,
                        raise: m[2] / weight,
                    });
                }
            }
        }
        Shape { rows, flops }
    }

    fn shape_walk(
        &self,
        node: usize,
        reaches: &mut [Vec<f32>],
        line: Line,
        mass: &mut [Vec<[f64; 3]>],
        flops: &mut [f64; 4],
    ) {
        let nd = &self.nodes[node];
        let total = |r: &[f32]| r.iter().map(|&v| v as f64).sum::<f64>();
        if nd.kind != KIND_ACTION {
            let p: f64 = reaches.iter().map(|r| total(r)).product();
            let slot = if nd.kind == KIND_FOLD_WIN {
                0
            } else {
                (nd.live.count_ones() as usize).clamp(2, 4) - 1
            };
            flops[slot] += p;
            return;
        }
        let actor = nd.actor as usize;
        if reaches[actor].iter().all(|&v| v <= 0.0) {
            return;
        }
        let others: f64 = (0..self.n)
            .filter(|&q| q != actor)
            .map(|q| total(&reaches[q]))
            .product();
        let spot = line.spot(actor);
        let sigma = self.average_strategy(node);
        let saved = reaches[actor].clone();
        for (a, action) in nd.actions.iter().enumerate() {
            for h in 0..NUM_CLASSES {
                reaches[actor][h] = saved[h] * sigma[a * NUM_CLASSES + h];
            }
            let mut next = line;
            let kind = match action.kind.as_str() {
                "fold" => 0,
                "raise" | "jam" => {
                    next.raises = line.raises.saturating_add(1);
                    next.callers = 0;
                    next.acted |= 1 << actor;
                    if line.raises == 0 {
                        next.opener = actor as u8;
                    }
                    2
                }
                "call" => {
                    next.callers = line.callers.saturating_add(1);
                    next.acted |= 1 << actor;
                    1
                }
                _ => 1, // a check
            };
            if let Some(s) = spot {
                mass[s][actor][kind] += others * total(&reaches[actor]);
            }
            self.shape_walk(self.child(node, a), reaches, next, mass, flops);
        }
        reaches[actor] = saved;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preflop::{PreflopConfig, equity::EquityTable};
    use std::sync::Arc;

    fn game() -> PreflopSolver {
        let cfg: PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "stack": 40.0, "posts": [0.0, 0.5, 1.0], "limp": true,
            "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3, "add_allin": true,
            "rake_pct": 5.0, "rake_cap": 2.0, "realization": "leafnet",
        }))
        .unwrap();
        PreflopSolver::new(cfg, Arc::new(EquityTable::build(300))).unwrap()
    }

    #[test]
    fn a_solved_game_adds_up() {
        let mut s = game();
        for _ in 0..20 {
            s.iterate();
        }
        let shape = s.shape();
        let ends: f64 = shape.flops.iter().sum();
        assert!(
            (ends - 1.0).abs() < 1e-4,
            "every hand ends somewhere: {ends}"
        );
        assert!(shape.flops[2] > 0.0, "three seats can see a flop together");
        assert_eq!(
            shape.flops[3], 0.0,
            "a three-seat game has no four-way flop"
        );
        for r in &shape.rows {
            assert!((r.fold + r.call + r.raise - 1.0).abs() < 1e-9);
            assert!(r.weight > 0.0 && r.weight <= 1.0 + 1e-6);
        }
        // the first seat always acts first in, and nobody else's first decision can be missing
        let first = &shape.rows[0];
        assert_eq!(
            (first.spot.as_str(), &first.seat),
            ("first in", &s.cfg.positions[0])
        );
        assert!((first.weight - 1.0).abs() < 1e-5);
        // the last seat, facing an open and a caller: the overcall and squeeze spot
        assert!(
            shape
                .rows
                .iter()
                .any(|r| r.spot == "facing an open and a caller" && r.seat == s.cfg.positions[2])
        );
    }
}
