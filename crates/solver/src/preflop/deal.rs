//! Practice before the flop: a hand dealt to every seat of a solved game and
//! played by the solve up to one decision of the user's seat. And the lines of
//! that game on which two players see a flop, for practice after it.

use std::collections::HashMap;

use crate::cards::{rank, suit, Card};
use crate::datagen::Rng;
use crate::deal::{close_call, draw};

use super::{
    equity::{class_index, NUM_CLASSES},
    PreflopSolver, KIND_ACTION, KIND_POT_SHARE,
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

/// One player's step before the flop.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct PfStep {
    pub seat: usize,
    /// "fold", "check", "call", "raise" or "jam".
    pub kind: String,
    /// All the seat has put in after a raise (bb).
    pub to: f64,
}

/// A line on which two players see a flop with chips behind.
#[derive(Clone, Debug, serde::Serialize)]
pub struct FlopLine {
    pub path: Vec<usize>,
    /// How often a hand goes this way.
    pub share: f64,
    /// The two seats, first to act after the flop first.
    pub seats: [usize; 2],
    pub steps: Vec<PfStep>,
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

    /// The lines on which two players see a flop with chips behind, most
    /// common first, down to those that `least` of all hands take.
    pub fn flop_lines(&self, least: f64) -> Vec<FlopLine> {
        let mut out = Vec::new();
        self.flop_lines_from(
            0,
            &mut self.root_reaches(),
            &mut Vec::new(),
            least,
            &mut out,
        );
        out.sort_by(|a, b| b.share.total_cmp(&a.share));
        out
    }

    fn flop_lines_from(
        &self,
        node: usize,
        reaches: &mut [Vec<f32>],
        path: &mut Vec<usize>,
        least: f64,
        out: &mut Vec<FlopLine>,
    ) {
        let nd = &self.nodes[node];
        let mass = |r: &Vec<f32>| r.iter().map(|&w| w as f64).sum::<f64>();
        let share: f64 = reaches.iter().map(mass).product();
        if share < least || self.strategy_note(node, &None).is_some() {
            return;
        }
        if nd.kind != KIND_ACTION {
            let live = (self.postflop_order().into_iter()).filter(|&i| nd.live & (1 << i) != 0);
            let live: Vec<usize> = live.collect();
            let &[first, last] = live.as_slice() else {
                return;
            };
            let behind = |seat: usize| self.cfg.left(seat, nd.invested[seat]) > 1e-9;
            if nd.kind == KIND_POT_SHARE && nd.side_pots.is_empty() && behind(first) && behind(last)
            {
                out.push(FlopLine {
                    path: path.clone(),
                    share,
                    seats: [first, last],
                    steps: self.steps_of(path),
                });
            }
            return;
        }
        let sigma = self.average_strategy(node);
        let actor = nd.actor as usize;
        let held = reaches[actor].clone();
        for a in 0..nd.actions.len() {
            let taken = &sigma[a * NUM_CLASSES..][..NUM_CLASSES];
            for ((r, &h), &s) in reaches[actor].iter_mut().zip(&held).zip(taken) {
                *r = h * s;
            }
            path.push(a);
            self.flop_lines_from(self.child(node, a), reaches, path, least, out);
            path.pop();
        }
        reaches[actor] = held;
    }

    fn steps_of(&self, path: &[usize]) -> Vec<PfStep> {
        let mut node = 0;
        path.iter()
            .map(|&a| {
                let nd = &self.nodes[node];
                node = self.child(node, a);
                PfStep {
                    seat: nd.actor as usize,
                    kind: nd.actions[a].kind.clone(),
                    to: nd.actions[a].to,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preflop::equity::EquityTable;
    use crate::preflop::PreflopConfig;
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
        let steps = s.steps_of(path).into_iter();
        steps.map(|x| (x.seat, x.kind)).collect()
    }

    /// The lines are the flops the learned model prices, the common ones first.
    #[test]
    fn two_player_flops_are_found_with_how_often_they_come() {
        let s = game();
        let all = s.flop_lines(0.0);
        let leaves = s.hu_flop_leaves();
        assert!(!all.is_empty() && all.len() <= leaves.len());
        for line in &all {
            let (node, _) = s.walk(&line.path).unwrap();
            let leaf = leaves.iter().find(|l| l.node == node).unwrap();
            assert!((leaf.reach - line.share).abs() < 1e-6);
            let seats = line.seats.map(|i| s.cfg.positions[i].clone());
            assert_eq!(seats, leaf.positions);
            assert_eq!(line.steps.len(), line.path.len());
            assert!(s.export_spot(&line.path).is_ok());
        }
        assert!(all.is_sorted_by(|a, b| a.share >= b.share));
        let some = s.flop_lines(0.01);
        let common = all.iter().filter(|l| l.share >= 0.01);
        assert_eq!(some.len(), common.count());
        assert!(!some.is_empty() && some.len() < all.len());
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
        assert!(s
            .deal_decision(Some(9), PfSpot::Any, false, &mut rng)
            .is_err());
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
