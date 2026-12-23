//! Practice before the flop: a hand dealt to every seat of a solved game and
//! played by the solve up to one decision of the user's seat.

use std::collections::HashMap;

use crate::cards::{Card, rank, suit};
use crate::datagen::Rng;
use crate::deal::{close_call, draw};

use super::{
    KIND_ACTION, PreflopSolver,
    equity::{NUM_CLASSES, class_index},
};

/// Deals tried for one that reaches the spot asked for.
const TRIES: usize = 40_000;
/// Two actions are close within this many bb, or this share of the pot.
const CLOSE_BB: f64 = 0.15;
const CLOSE_POT: f64 = 0.05;
/// An action the range takes less than this is not solved (`RARE_STEP` in
/// web/js/preflop_reach.js).
const RARE: f32 = 1e-3;

/// Which of the user's decisions to stop at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PfSpot {
    /// Any decision of the hand.
    Any,
    /// Everybody before the user folded.
    First,
    /// One raise in front of a user who has not acted yet.
    Open,
    /// The user opened and one player raised again.
    Threebet,
}

/// A decision before the flop, dealt.
pub struct PfDealt {
    pub seat: usize,
    pub cards: (Card, Card),
    pub path: Vec<usize>,
    /// `PreflopSolver::action_values` at the decision.
    pub evs: Vec<Option<f32>>,
}

/// The 169-class index of two cards.
pub fn class_of(c: (Card, Card)) -> usize {
    class_index(rank(c.0), rank(c.1), suit(c.0) == suit(c.1))
}

impl PreflopSolver {
    /// Deal hands until the user's seat (`seat`, or any seat that is solved)
    /// has a decision of the kind asked for. The other seats, and the user's
    /// own earlier decisions, play as the solve does with their cards.
    /// `close`: only cards for which the two best actions are worth about
    /// the same.
    pub fn deal_decision(
        &self,
        seat: Option<usize>,
        spot: PfSpot,
        close: bool,
        rng: &mut Rng,
    ) -> Result<PfDealt, String> {
        let seats: Vec<usize> = match seat {
            Some(s) if s < self.n => vec![s],
            Some(_) => return Err("the game has no such seat".into()),
            None => (0..self.n).filter(|&i| self.live_seats()[i]).collect(),
        };
        if seats.is_empty() {
            return Err("every seat of this game plays a fixed model".into());
        }
        // most hands begin with the same folds: each node's strategy is read once
        let mut known: HashMap<usize, Vec<f32>> = HashMap::new();
        for _ in 0..TRIES {
            let hero = seats[rng.below(seats.len() as u64) as usize];
            let mut deck: Vec<Card> = (0..52).collect();
            for i in 0..2 * self.n {
                let j = i + rng.below((52 - i) as u64) as usize;
                deck.swap(i, j);
            }
            let class = |i: usize| class_of((deck[2 * i], deck[2 * i + 1]));
            let mut node = 0usize;
            let mut path: Vec<usize> = Vec::new();
            // raises and limps so far, and whether the user made the last raise
            let (mut raises, mut limps, mut acted, mut mine) = (0, 0, false, false);
            let mut found: Option<Vec<usize>> = None;
            let mut seen = 0u64;
            while self.nodes[node].kind == KIND_ACTION {
                let nd = &self.nodes[node];
                let actor = nd.actor as usize;
                if actor == hero {
                    let here = match spot {
                        PfSpot::Any => true,
                        PfSpot::First => raises == 0 && limps == 0 && !acted,
                        PfSpot::Open => raises == 1 && !acted,
                        PfSpot::Threebet => raises == 2 && acted && mine,
                    };
                    // one of the hand's decisions, each as likely as the others
                    if here {
                        seen += 1;
                        if rng.below(seen) == 0 {
                            found = Some(path.clone());
                        }
                        if spot != PfSpot::Any {
                            break;
                        }
                    }
                }
                let sigma = known
                    .entry(node)
                    .or_insert_with(|| self.average_strategy(node));
                let na = nd.actions.len();
                let c = class(actor);
                let Some(a) = draw((0..na).map(|a| sigma[a * NUM_CLASSES + c] as f64), rng) else {
                    break;
                };
                let kind = nd.actions[a].kind.as_str();
                match kind {
                    "raise" | "jam" => raises += 1,
                    "call" if raises == 0 => limps += 1,
                    _ => {}
                }
                if actor == hero {
                    acted = true;
                    mine = matches!(kind, "raise" | "jam") && raises == 1;
                    if kind == "fold" {
                        break;
                    }
                }
                path.push(a);
                node = self.child(node, a);
            }
            let Some(path) = found else {
                continue;
            };
            let (at, reaches) = self.walk(&path)?;
            if self.strategy_note(at, &None).is_some() {
                continue;
            }
            let mut cards = (deck[2 * hero], deck[2 * hero + 1]);
            let evs = self.action_values(&path)?;
            if close {
                let nd = &self.nodes[at];
                let na = nd.actions.len();
                let freqs = self.action_freqs(at, &reaches);
                let gap = CLOSE_BB.max(CLOSE_POT * nd.pot);
                let weights: Vec<f64> = (0..NUM_CLASSES)
                    .map(|h| {
                        let worth: Vec<Option<f32>> =
                            (0..na).map(|a| evs[a * NUM_CLASSES + h]).collect();
                        if close_call(&worth, |a| freqs[a].freq >= RARE, gap) {
                            reaches[hero][h] as f64
                        } else {
                            0.0
                        }
                    })
                    .collect();
                // no close hand at this decision: deal another
                let Some(want) = draw(weights.iter().copied(), rng) else {
                    continue;
                };
                let combos: Vec<(Card, Card)> = (0..52u8)
                    .flat_map(|a| (0..a).map(move |b| (a, b)))
                    .filter(|&c| class_of(c) == want)
                    .collect();
                cards = combos[rng.below(combos.len() as u64) as usize];
            }
            // the higher card first, as they are written
            if rank(cards.0) < rank(cards.1) {
                cards = (cards.1, cards.0);
            }
            return Ok(PfDealt {
                seat: hero,
                cards,
                path,
                evs,
            });
        }
        Err("the solve hardly ever gets there".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preflop::PreflopConfig;
    use crate::preflop::equity::EquityTable;
    use std::sync::Arc;

    fn game() -> PreflopSolver {
        let cfg: PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.5, 1.0], "stack": 30.0,
            "limp": true, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3,
            "add_allin": true, "realization": "static"
        }))
        .unwrap();
        let mut s = PreflopSolver::new(cfg, Arc::new(EquityTable::build(200))).unwrap();
        for _ in 0..40 {
            s.iterate();
        }
        s
    }

    // the kinds of action on the way to a decision, with who took them
    fn line(s: &PreflopSolver, path: &[usize]) -> Vec<(usize, String)> {
        let mut node = 0;
        path.iter()
            .map(|&a| {
                let nd = &s.nodes[node];
                let step = (nd.actor as usize, nd.actions[a].kind.clone());
                node = s.child(node, a);
                step
            })
            .collect()
    }

    #[test]
    fn each_spot_is_the_one_asked_for() {
        let s = game();
        let mut rng = Rng::new(5);
        let raises = |l: &[(usize, String)]| {
            l.iter()
                .filter(|x| x.1 == "raise" || x.1 == "jam")
                .map(|x| x.0)
                .collect::<Vec<_>>()
        };
        for _ in 0..40 {
            let d = s
                .deal_decision(None, PfSpot::First, false, &mut rng)
                .unwrap();
            assert!(line(&s, &d.path).iter().all(|x| x.1 == "fold"));
            assert_eq!(d.path.len(), d.seat, "everybody before the seat folded");

            let d = s
                .deal_decision(Some(3), PfSpot::Open, false, &mut rng)
                .unwrap();
            let l = line(&s, &d.path);
            assert_eq!(d.seat, 3);
            assert_eq!(raises(&l).len(), 1);
            assert!(l.iter().all(|x| x.0 != 3));

            let d = s
                .deal_decision(Some(1), PfSpot::Threebet, false, &mut rng)
                .unwrap();
            let l = line(&s, &d.path);
            let r = raises(&l);
            assert_eq!(r.len(), 2);
            assert_eq!(r[0], 1, "the open was the user's");

            let d = s.deal_decision(None, PfSpot::Any, true, &mut rng).unwrap();
            let (node, _) = s.walk(&d.path).unwrap();
            assert_eq!(s.nodes[node].actor as usize, d.seat);
            assert!(rank(d.cards.0) >= rank(d.cards.1));
        }
        assert!(
            s.deal_decision(Some(9), PfSpot::Any, false, &mut rng)
                .is_err()
        );
    }

    #[test]
    fn close_hands_leave_out_the_easy_ones() {
        let s = game();
        let mut rng = Rng::new(8);
        for _ in 0..60 {
            let d = s
                .deal_decision(Some(1), PfSpot::First, true, &mut rng)
                .unwrap();
            // aces first in are never a close call
            assert_ne!(class_of(d.cards), class_index(12, 12, false));
            let h = class_of(d.cards);
            let mut worth: Vec<f32> = d.evs.chunks(NUM_CLASSES).filter_map(|row| row[h]).collect();
            worth.sort_by(|a, b| b.total_cmp(a));
            assert!(worth.len() > 1);
        }
    }
}
