//! The seven-deuce prize of a pot between two players after the flop: who
//! wins it alone holding 7-2 is paid on top of the pot
//! (`TreeConfig.seven_deuce`).
//!
//! The money goes with the winner's cards, so it is no payoff of a terminal,
//! as chips, rake, prizes and the other side games are. Every terminal is
//! priced as if there were no prize, and the prize is added hand by hand
//! afterwards: a 7-2 that wins gets `gain`, and the player it beats loses
//! `pay`. The two differ when players who folded before the flop pay too.
//! A split pot pays nobody and nothing of it is raked.
//!
//! [`Spot::fold_values`] and [`Spot::showdown_values`] do both steps, and
//! every walk over the tree prices its terminals with them, except WHY's
//! hand against hand one ([`HandPrize::pair`]) and the one that takes a river's
//! endings side by side (`river.rs`), which adds the prize to each of them
//! ([`Spot::add_prize`]). The card's version is `gpu/seven_deuce.cu`. The game
//! before the flop has its own (`preflop/seven_deuce.rs`), which knows flops
//! only by a rule.

use serde::{Deserialize, Serialize};

use crate::{
    cards::rank,
    game::{fold_cfv, Dealt, HandInfo, RiverBoardEval, Spot},
    tree::{Node, KIND_TERM_FOLD, SENTINEL},
};

/// The prize as a flop between two players has it, in bb.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SevenDeucePrize {
    /// What a player gets for winning the pot alone with 7-2, from everybody
    /// who pays.
    pub gain: f64,
    /// What the other player of the pot pays of it.
    pub pay: f64,
    /// Suited 7-2 wins it too.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub suited: bool,
}

fn yes() -> bool {
    true
}
fn is_yes(x: &bool) -> bool {
    *x
}

/// The most the prize can be, in bb.
const MAX_GAIN: f64 = 1e6;

impl SevenDeucePrize {
    pub fn validate(&self) -> Result<(), String> {
        if !(self.gain.is_finite() && self.gain > 0.0 && self.gain <= MAX_GAIN) {
            return Err(format!(
                "the seven-deuce prize must be more than 0 bb, got {}",
                self.gain
            ));
        }
        // the other player's payment is part of what the winner gets
        if !(self.pay >= 0.0 && self.pay <= self.gain) {
            return Err(format!(
                "a player cannot pay {} bb of a seven-deuce prize of {} bb",
                self.pay, self.gain
            ));
        }
        Ok(())
    }

    fn won_with(&self, h: &HandInfo) -> bool {
        let (a, b) = (rank(h.c1), rank(h.c2));
        a.max(b) == 5 && a.min(b) == 0 && (self.suited || h.c1 % 4 != h.c2 % 4)
    }
}

/// The prize on a spot: which hands win it.
pub struct HandPrize {
    pub gain: f64,
    pub pay: f64,
    pub suited: bool,
    /// Per player: the hands that win it, by their place in the range.
    hands: [Vec<u16>; 2],
    /// Per player and hand: whether it is one of them.
    wins: [Vec<bool>; 2],
}

impl HandPrize {
    pub(crate) fn new(prize: &SevenDeucePrize, hands: &[Vec<HandInfo>; 2]) -> Self {
        let wins = [0, 1]
            .map(|p: usize| -> Vec<bool> { hands[p].iter().map(|h| prize.won_with(h)).collect() });
        HandPrize {
            gain: prize.gain,
            pay: prize.pay,
            suited: prize.suited,
            hands: [0, 1].map(|p: usize| {
                (0..wins[p].len())
                    .filter(|&i| wins[p][i])
                    .map(|i| i as u16)
                    .collect()
            }),
            wins,
        }
    }

    /// Whether anybody can win it on this spot.
    pub fn in_play(&self) -> bool {
        self.hands.iter().any(|h| !h.is_empty())
    }

    /// What the prize adds for player `p` holding hand `i` against the other
    /// player's hand `j`, when `winner` takes the whole pot.
    pub(crate) fn pair(&self, p: usize, i: usize, j: usize, winner: usize) -> f64 {
        if winner == p {
            if self.wins[p][i] {
                self.gain
            } else {
                0.0
            }
        } else if self.wins[winner][j] {
            -self.pay
        } else {
            0.0
        }
    }
}

/// Reach taken in so far, whole and by card, in f64 like the chip values'.
struct Mass {
    all: f64,
    by_card: [f64; 52],
}

impl Mass {
    fn new() -> Self {
        Mass {
            all: 0.0,
            by_card: [0.0; 52],
        }
    }
    fn add(&mut self, h: &HandInfo, reach: f32) {
        let r = reach as f64;
        self.all += r;
        self.by_card[h.c1 as usize] += r;
        self.by_card[h.c2 as usize] += r;
    }
    /// How much of it can be out there with `h`; `same` is the reach of the
    /// very same two cards in it, which the two cards took off twice.
    fn beside(&self, h: &HandInfo, same: f64) -> f64 {
        self.all - self.by_card[h.c1 as usize] - self.by_card[h.c2 as usize] + same
    }
}

impl Spot {
    /// Counterfactual values of player `p` at a fold, for the other player's
    /// reach. Overwrites `out`.
    pub fn fold_values(
        &self,
        node_idx: u32,
        node: &Node,
        p: usize,
        reach_o: &[f32],
        out: &mut [f32],
    ) {
        fold_cfv(
            &self.hands[p],
            &self.hands[1 - p],
            reach_o,
            &self.same_combo[p],
            self.fold_payoff(node_idx, node, p),
            out,
        );
        self.add_prize(node, &Dealt::default(), p, reach_o, out);
    }

    /// Counterfactual values of player `p` at a showdown. `out` must be
    /// zeroed: only the hands possible on this board are written.
    pub fn showdown_values(
        &self,
        node_idx: u32,
        node: &Node,
        dealt: &Dealt,
        p: usize,
        reach_o: &[f32],
        out: &mut [f32],
    ) {
        let (win, lose, tie) = self.showdown_payoffs(node_idx, node, p);
        let pays = [win, lose, tie].map(|x| [x]);
        self.price_showdowns::<1>(dealt, p, reach_o.as_chunks().0, pays, out.as_chunks_mut().0);
        self.add_prize(node, dealt, p, reach_o, out);
    }

    /// Add the prize to player `p`'s values at the end `node`, which do not
    /// count it. `dealt` completes the board of a showdown.
    pub(crate) fn add_prize(
        &self,
        node: &Node,
        dealt: &Dealt,
        p: usize,
        reach_o: &[f32],
        out: &mut [f32],
    ) {
        match &self.prize {
            Some(prize) if node.kind == KIND_TERM_FOLD => {
                self.prize_at_fold(prize, 1 - node.player as usize, p, reach_o, out);
            }
            Some(prize) => self.prize_at_showdown(prize, self.river.get(dealt), p, reach_o, out),
            None => {}
        }
    }

    /// What giving up the pot costs each hand of player `p` in the prize, in
    /// counterfactual values for the other player's reach: the other player
    /// then wins the pot, with 7-2 or without. `None` without a prize.
    pub(crate) fn prize_given_up(&self, p: usize, reach_o: &[f32]) -> Option<Vec<f32>> {
        let prize = self.prize.as_ref()?;
        let mut out = vec![0f32; self.hands[p].len()];
        self.prize_at_fold(prize, 1 - p, p, reach_o, &mut out);
        Some(out)
    }

    fn prize_at_fold(
        &self,
        prize: &HandPrize,
        winner: usize,
        p: usize,
        reach_o: &[f32],
        out: &mut [f32],
    ) {
        let (mine, theirs) = (&self.hands[p], &self.hands[1 - p]);
        let mut mass = Mass::new();
        if winner == p {
            if prize.hands[p].is_empty() {
                return;
            }
            for (h, &r) in theirs.iter().zip(reach_o) {
                mass.add(h, r);
            }
            for &i in &prize.hands[p] {
                let i = i as usize;
                let same = match self.same_combo[p][i] {
                    SENTINEL => 0.0,
                    j => reach_o[j as usize] as f64,
                };
                out[i] += (prize.gain * mass.beside(&mine[i], same)) as f32;
            }
        } else {
            for &j in &prize.hands[1 - p] {
                mass.add(&theirs[j as usize], reach_o[j as usize]);
            }
            if mass.all <= 0.0 {
                return;
            }
            for (i, h) in mine.iter().enumerate() {
                let same = match self.same_combo[p][i] {
                    j if j != SENTINEL && prize.wins[1 - p][j as usize] => {
                        reach_o[j as usize] as f64
                    }
                    _ => 0.0,
                };
                out[i] -= (prize.pay * mass.beside(h, same)) as f32;
            }
        }
    }

    /// The same two cards are never on both sides of a pot that is won, so
    /// nothing has to be put back here.
    fn prize_at_showdown(
        &self,
        prize: &HandPrize,
        eval: &RiverBoardEval,
        p: usize,
        reach_o: &[f32],
        out: &mut [f32],
    ) {
        let (hands, theirs) = (&self.hands[p], &self.hands[1 - p]);
        // both lists run from the weakest hand up
        let (mine, opps) = (&eval.sorted[p], &eval.sorted[1 - p]);
        if !prize.hands[p].is_empty() {
            let mut mass = Mass::new();
            let mut weaker = opps.iter().peekable();
            for &(strength, i) in mine.iter().filter(|h| prize.wins[p][h.1 as usize]) {
                while let Some(&(_, j)) = weaker.next_if(|o| o.0 < strength) {
                    mass.add(&theirs[j as usize], reach_o[j as usize]);
                }
                let i = i as usize;
                out[i] += (prize.gain * mass.beside(&hands[i], 0.0)) as f32;
            }
        }
        if prize.hands[1 - p]
            .iter()
            .all(|&j| reach_o[j as usize] <= 0.0)
        {
            return;
        }
        let mut mass = Mass::new();
        let mut stronger = opps
            .iter()
            .rev()
            .filter(|o| prize.wins[1 - p][o.1 as usize])
            .peekable();
        for &(strength, i) in mine.iter().rev() {
            while let Some(&(_, j)) = stronger.next_if(|o| o.0 > strength) {
                mass.add(&theirs[j as usize], reach_o[j as usize]);
            }
            if mass.all > 0.0 {
                let i = i as usize;
                out[i] -= (prize.pay * mass.beside(&hands[i], 0.0)) as f32;
            }
        }
    }
}
