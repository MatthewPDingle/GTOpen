//! Tournament (ICM) payoffs for postflop solves.
//!
//! With `TreeConfig.icm` set, every terminal pays each player the change in
//! its Malmuth–Harville prize equity instead of its chip delta, in big-blind
//! equivalents (prize change times total chips over total prizes), measured
//! from the root with the pot split evenly. Winner-take-all payouts are
//! linear in chips and reproduce chip EV exactly. ICM makes the game
//! general-sum, so each player gets its own payoff per terminal. With
//! `PostflopIcm.bounties` a terminal also pays the bounties taken in it and
//! a share, by chips, of the ones left (`icm::bounty`).
//!
//! A cash game with a side game (`TreeConfig.side_gains`) uses the same
//! per-player payoffs: chips net of rake, plus what the winner of the pot
//! gains and the other player loses in it.

use serde::{Deserialize, Serialize};

use super::{
    bounty::Bounties, can_price, icm_after_hand, malmuth_harville_groups, many_orders, race::Race,
    Group,
};
use crate::{
    preflop::FieldGroup,
    side_game::Gains,
    tree::{Tree, TreeConfig, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN},
};

/// Tournament payouts for a postflop spot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostflopIcm {
    /// Multiway stacks before any blinds or antes, in postflop seat order.
    /// Only breaks ties between players eliminated together. Older spots
    /// without this information rank them by chips behind at the root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_hand: Option<Vec<f64>>,
    /// Prize for each finishing place among the players still in, first
    /// place first (only ratios matter).
    pub payouts: Vec<f64>,
    /// Chips each player has behind at the root, in bb, in seat order (OOP
    /// first). Each must cover the effective stack; the deeper player's
    /// extra chips are never at risk but count for ICM. Default: the
    /// effective stack for everyone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind: Option<Vec<f64>>,
    /// Stacks of every other player still in the tournament (folded players
    /// at this table and players at other tables), in bb.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<f64>,
    /// More players elsewhere, as counts of equal stacks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_groups: Vec<FieldGroup>,
    /// Bounties of a knockout tournament: `seats` holds the players in the
    /// hand, in seat order (OOP first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounties: Option<Bounties>,
}

impl PostflopIcm {
    /// With only a first prize and no cash bounties, EV is linear in chips.
    pub fn winner_take_all(&self) -> bool {
        self.payouts.iter().skip(1).all(|&x| x == 0.0)
            && self
                .bounties
                .as_ref()
                .is_none_or(|b| b.paid == 0.0 || b.seats.iter().all(|&x| x == 0.0))
    }

    /// Players outside the hand, grouped by stack. Single players are kept
    /// as groups of one, which the grouped DP prices exactly.
    pub fn groups(&self) -> Vec<Group> {
        let mut out: Vec<Group> = Vec::new();
        let all = self
            .others
            .iter()
            .map(|&s| (s, 1))
            .chain(self.field_groups.iter().map(|g| (g.stack, g.count)));
        for (stack, count) in all {
            match out.iter_mut().find(|g| g.stack == stack) {
                Some(g) => g.count = g.count.saturating_add(count),
                None => out.push(Group { stack, count }),
            }
        }
        out.retain(|g| g.count > 0);
        out
    }

    /// Each hand player's chips behind at the root. A stack that differs from
    /// the effective stack by no more than rounding IS the effective stack: the
    /// page used to send `behind` with six places (14.666667 for 14.6666...),
    /// saves hold it so, and a player who is all in must have nothing left or
    /// their bounty is not paid.
    pub fn behind_for(&self, players: usize, effective: f64) -> Vec<f64> {
        let Some(behind) = &self.behind else {
            return vec![effective; players];
        };
        let rounding = 1e-6 * effective.max(1.0);
        let same = |b: f64| (b - effective).abs() <= rounding;
        behind
            .iter()
            .map(|&b| if same(b) { effective } else { b })
            .collect()
    }

    /// What the money of a heads-up flop comes down to for each player, in
    /// bb from an even split of the pot: winning the pot, losing it, winning
    /// it with the stacks in, losing it with the stacks in, and winning with
    /// all but a thousandth of the stacks in, where nobody is out yet (what
    /// is missing there is the bounty). The Preflop Lab's payout model prices
    /// a flop between the first four.
    pub fn flop_prices(&self, pot: f64, stack: f64) -> [[f64; 5]; 2] {
        let half = pot / 2.0;
        let behind = self.behind_for(2, stack);
        let reference: Vec<f64> = behind.iter().map(|b| b + half).collect();
        let pricer = IcmPricer::new(self, reference);
        let stacks = |winner: usize, stake: f64| -> [f64; 2] {
            let mut s = [0.0; 2];
            s[winner] = behind[winner] + pot + stake;
            s[1 - winner] = behind[1 - winner] - stake;
            s
        };
        let after = |winner: usize, stake: f64| pricer.value_heads_up(stacks(winner, stake));
        // Nobody is out at 99.9% of the stack: never award a bounty in `before`.
        let before = |winner: usize| {
            let s = stacks(winner, stack * 0.999);
            pricer.value(&s, |_| 0)[winner]
        };
        let w0 = after(0, 0.0);
        let w1 = after(1, 0.0);
        let a0 = after(0, stack);
        let a1 = after(1, stack);
        [
            [w0[0], w1[0], a0[0], a1[0], before(0)],
            [w1[1], w0[1], a1[1], a0[1], before(1)],
        ]
    }

    /// Prices for a tree of two players, and their stacks with the root pot
    /// split evenly.
    pub(crate) fn heads_up(&self, cfg: &TreeConfig) -> (IcmPricer, [f64; 2]) {
        let half = cfg.starting_pot / 2.0;
        let behind = self.behind_for(2, cfg.effective_stack);
        let reference = [0, 1].map(|p| behind[p] + half);
        (IcmPricer::new(self, reference.to_vec()), reference)
    }

    pub fn validate(&self, players: usize, effective: f64, rake_pct: f64) -> Result<(), String> {
        self.validate_impl(players, effective, rake_pct, true)
    }

    /// With more than two players each stack comes from the tree.
    pub fn validate_multiway(&self, stacks: &[f64], pot: f64, rake_pct: f64) -> Result<(), String> {
        let least = stacks.iter().copied().fold(f64::INFINITY, f64::min);
        self.validate(stacks.len(), least, rake_pct)?;
        if let Some(before) = &self.before_hand {
            // Folded players can account for the rest of the pot.
            let tol = 1e-9_f64.max(1e-12 * before.iter().sum::<f64>());
            let put = before.iter().zip(stacks).map(|(a, b)| a - b);
            if put.clone().any(|x| x < -tol) || put.sum::<f64>() > pot + tol {
                return Err("ICM before_hand stacks do not match the pot and chips behind".into());
            }
        }
        Ok(())
    }

    /// Lenient validation for loading pre-existing saved `.gto` files whose
    /// `behind` stacks may exceed `effective` (e.g. from older turn/river sweeps).
    pub(crate) fn validate_lenient(
        &self,
        players: usize,
        effective: f64,
        rake_pct: f64,
    ) -> Result<(), String> {
        self.validate_impl(players, effective, rake_pct, false)
    }

    fn validate_impl(
        &self,
        players: usize,
        effective: f64,
        rake_pct: f64,
        strict_short: bool,
    ) -> Result<(), String> {
        if self.payouts.is_empty() || self.payouts.iter().any(|p| !p.is_finite() || *p < 0.0) {
            return Err("ICM payouts must be a list of finite, non-negative prizes".into());
        }
        if let Some(before) = &self.before_hand {
            if players < 3
                || before.len() != players
                || before.iter().any(|s| *s <= 0.0)
                || !before.iter().sum::<f64>().is_finite()
            {
                return Err(
                    "ICM before_hand needs one positive finite stack per multiway seat".into(),
                );
            }
        }
        let behind = self.behind_for(players, effective);
        if behind.len() != players {
            return Err(format!("ICM behind needs one stack per player ({players})"));
        }
        let tol = 1e-9_f64.max(1e-12 * effective);
        if !effective.is_finite()
            || behind
                .iter()
                .any(|b| !b.is_finite() || *b < effective - tol)
        {
            return Err("ICM behind stacks must each cover the effective stack".into());
        }
        if strict_short
            && players == 2
            && self.behind.is_some()
            && behind[0].min(behind[1]) > effective + tol
        {
            return Err("with payouts, the shorter player's chips behind must be the effective stack: change both together".into());
        }
        let mut total = players
            .checked_add(self.others.len())
            .ok_or_else(|| "this ICM field has too many players".to_string())?;
        for g in &self.field_groups {
            total = total
                .checked_add(g.count)
                .ok_or_else(|| "this ICM field has too many players".to_string())?;
        }
        let groups = self.groups();
        if groups
            .iter()
            .any(|g| !g.stack.is_finite() || g.stack <= 0.0)
        {
            return Err("ICM stacks of other players must be positive".into());
        }
        let chips = behind.iter().sum::<f64>()
            + groups.iter().map(|g| g.stack * g.count as f64).sum::<f64>();
        if !chips.is_finite() || chips <= 0.0 {
            return Err("ICM total chips must be positive and finite".into());
        }
        let prizes: f64 = self.payouts.iter().take(total).sum();
        if !prizes.is_finite() || prizes <= 0.0 {
            return Err(
                "ICM payouts must pay a finite positive amount to the players still in".into(),
            );
        }
        if !can_price(players, &groups, self.payouts.len()) {
            return Err("this ICM field is too large to price exactly: give the other players fewer distinct stacks".into());
        }
        if rake_pct != 0.0 {
            return Err("ICM spots have no rake: set rake to 0".into());
        }
        let pool = match &self.bounties {
            Some(b) => {
                b.validate(players)?;
                b.pool()
            }
            None => 0.0,
        };
        if !(prizes + pool).is_finite() {
            return Err("ICM payouts and bounties must have a finite total".into());
        }
        Ok(())
    }
}

/// Prices final stacks for the players in a hand.
pub struct IcmPricer {
    before_hand: Option<Vec<f64>>,
    reference: Vec<f64>,
    groups: Vec<Group>,
    payouts: Vec<f64>,
    bounties: Option<Bounties>,
    /// Multiway trees store puts in `f32`, so a busted player's residual stack
    /// can sit up to `~1e-6 * reference[q]` above zero; heads-up trees and
    /// `flop_prices` keep exact `f64` puts.
    f32_puts: bool,
    /// All the chips in the tournament.
    chips: f64,
    /// Each hand player's prize equity at the root, bounties included.
    start_equity: Vec<f64>,
    /// Big blinds per unit of prize (bounties included).
    pub scale: f64,
    /// Prices the stacks where there are many of their own.
    race: Option<Race>,
}

impl IcmPricer {
    /// `reference`: each hand player's stack with the root pot split evenly.
    pub fn new(icm: &PostflopIcm, reference: Vec<f64>) -> Self {
        let groups = icm.groups();
        let players = reference.len() + groups.iter().map(|g| g.count).sum::<usize>();
        let prizes: f64 = icm.payouts.iter().take(players).sum();
        let chips = reference.iter().sum::<f64>()
            + groups.iter().map(|g| g.stack * g.count as f64).sum::<f64>();
        let race = many_orders(reference.len(), &groups, &icm.payouts).then(|| {
            let chips = reference.iter().sum();
            Race::new(reference.len(), chips, &groups, &icm.payouts)
        });
        let mut start_equity = match &race {
            Some(race) => {
                let elsewhere = players - reference.len();
                race.after_hand(&reference, &reference, elsewhere, &icm.payouts)
            }
            None => malmuth_harville_groups(&reference, &groups, &icm.payouts).0,
        };
        let pool = icm.bounties.as_ref().map_or(0.0, Bounties::pool);
        for (e, stack) in start_equity.iter_mut().zip(&reference) {
            *e += pool * stack / chips;
        }
        IcmPricer {
            before_hand: icm.before_hand.clone(),
            reference,
            groups,
            payouts: icm.payouts.clone(),
            bounties: icm.bounties.clone(),
            f32_puts: false,
            chips,
            start_equity,
            scale: chips / (prizes + pool),
            race,
        }
    }

    /// Enable per-player `f32` put-rounding tolerance when detecting busts
    /// (for trees whose terminal puts are stored in `f32`).
    pub fn with_f32_puts(mut self, f32_puts: bool) -> Self {
        self.f32_puts = f32_puts;
        self
    }

    /// Whether `after_q` counts as player `q` having nothing left.
    fn is_busted(&self, q: usize, after_q: f64) -> bool {
        let rel = if self.f32_puts { 1e-6 } else { 1e-12 };
        after_q <= 1e-9_f64.max(rel * self.reference[q])
    }

    /// The hand players left without chips, as a mask of bits, when the game
    /// has bounties (0 without: who took them does not matter then).
    pub fn knocked_out(&self, after: &[f64]) -> u32 {
        if self.bounties.is_none() {
            return 0;
        }
        after
            .iter()
            .enumerate()
            .fold(0, |m, (q, &x)| m | (self.is_busted(q, x) as u32) << q)
    }

    /// Each hand player's prize change, in bb equivalents, for final stacks.
    /// `takers(q)`: who won the pot that held busted player q's last chips,
    /// as a mask of bits (read only with bounties).
    pub fn value(&self, after: &[f64], takers: impl Fn(usize) -> u32) -> Vec<f64> {
        let fin: Vec<f64> = after
            .iter()
            .enumerate()
            .map(|(q, &x)| if self.is_busted(q, x) { 0.0 } else { x })
            .collect();
        // Keep the even pot split for the EV baseline and chip accounting.
        // Only the finishing order of simultaneous busts uses the true stacks.
        let before = self.before_hand.as_deref().unwrap_or(&self.reference);
        let mut eq = match &self.race {
            Some(race) => {
                let elsewhere = self.groups.iter().map(|g| g.count).sum();
                race.after_hand(before, &fin, elsewhere, &self.payouts)
            }
            None => icm_after_hand(before, &fin, &self.groups, &self.payouts).0,
        };
        if let Some(b) = &self.bounties {
            for (e, money) in eq.iter_mut().zip(b.after_hand(&fin, self.chips, takers)) {
                *e += money;
            }
        }
        eq.iter()
            .zip(&self.start_equity)
            .map(|(a, b)| (a - b) * self.scale)
            .collect()
    }

    /// `value` for a pot between two players: either one's bounty can only
    /// go to the other.
    pub fn value_heads_up(&self, after: [f64; 2]) -> [f64; 2] {
        let v = self.value(&after, |q| 1 << (1 - q));
        [v[0], v[1]]
    }

    pub fn start_equity(&self) -> &[f64] {
        &self.start_equity
    }
}

/// Heads-up per-player payoffs: `win[p][n]`, `lose[p][n]`, `tie[p][n]` replace
/// a terminal's `t_win`, `t_lose`, `t_tie` for player p. At fold terminals
/// `lose` is p's value when p folded and `win` when the opponent did.
/// The otherwise unused `lose` slots hold the same give-up value at every
/// other node, so Browse, WHY and the report sweep have a constant-time lookup.
/// With prizes the unused `win` slots hold what p ends with when the other
/// one gives up there (`Solver::pot_worth`).
pub struct HuIcmPayoffs {
    pub win: [Vec<f32>; 2],
    pub lose: [Vec<f32>; 2],
    pub tie: [Vec<f32>; 2],
    pub scale: f64,
    pub start_equity: Vec<f64>,
}

impl HuIcmPayoffs {
    pub fn build(tree: &Tree, icm: &PostflopIcm) -> Self {
        let (pricer, reference) = icm.heads_up(&tree.config);
        let n = tree.nodes.len();
        let mut win = [vec![0f32; n], vec![0f32; n]];
        let mut lose = [vec![0f32; n], vec![0f32; n]];
        let tie = [vec![0f32; n], vec![0f32; n]];
        let mut cache: std::collections::HashMap<([u64; 2], bool), [f32; 2]> =
            std::collections::HashMap::new();
        let mut price = |s: [f64; 2], can_knockout: bool| -> [f32; 2] {
            *cache
                .entry(([s[0].to_bits(), s[1].to_bits()], can_knockout))
                .or_insert_with(|| {
                    let v = if can_knockout {
                        pricer.value_heads_up(s)
                    } else {
                        let out = pricer.value(&s, |_| 0);
                        [out[0], out[1]]
                    };
                    v.map(|x| x as f32)
                })
        };
        for (ni, node) in tree.nodes.iter().enumerate() {
            let put = node.put;
            // Player w takes the pot: each loses its own put, w gains both.
            let won_by = |w: usize| -> [f64; 2] {
                let mut s = [reference[0] - put[0], reference[1] - put[1]];
                s[w] += put[0] + put[1];
                s
            };
            match node.kind {
                KIND_TERM_FOLD => {
                    let f = node.player as usize;
                    // A fold can never knock anyone out or award a bounty.
                    let v = price(won_by(1 - f), false);
                    lose[f][ni] = v[f];
                    win[1 - f][ni] = v[1 - f];
                }
                KIND_TERM_SHOWDOWN => {
                    for p in 0..2 {
                        win[p][ni] = price(won_by(p), true)[p];
                        lose[p][ni] = price(won_by(1 - p), true)[p];
                    }
                    // Equal puts: a split returns both to the reference.
                    continue;
                }
                _ => {}
            }
            // Giving up transfers exactly p's contribution to the opponent.
            // Reuse the terminal price cache, including on check-only lines.
            for p in 0..2 {
                if node.kind == KIND_TERM_FOLD && node.player as usize == p {
                    continue;
                }
                let mut after = [reference[0], reference[1]];
                after[p] -= put[p];
                after[1 - p] += put[p];
                let v = price(after, true);
                lose[p][ni] = v[p];
                win[1 - p][ni] = v[1 - p];
            }
        }
        HuIcmPayoffs {
            win,
            lose,
            tie,
            scale: pricer.scale,
            start_equity: pricer.start_equity().to_vec(),
        }
    }

    /// The payoffs of a cash game with a side game: chips, net of rake, and
    /// `gains[w][p]` when player w wins the pot.
    pub fn build_side(tree: &Tree, gains: &Gains) -> Self {
        let n = tree.nodes.len();
        let zeros = || [vec![0f32; n], vec![0f32; n]];
        let (mut win, mut lose, mut tie) = (zeros(), zeros(), zeros());
        for (ni, node) in tree.nodes.iter().enumerate() {
            for p in 0..2 {
                lose[p][ni] = (gains[1 - p][p] - node.put[p]) as f32;
            }
            match node.kind {
                KIND_TERM_FOLD => {
                    let f = node.player as usize;
                    let w = 1 - f;
                    win[w][ni] = (node.t_win + gains[w][w]) as f32;
                }
                KIND_TERM_SHOWDOWN => {
                    for p in 0..2 {
                        win[p][ni] = (node.t_win + gains[p][p]) as f32;
                        lose[p][ni] = (node.t_lose + gains[1 - p][p]) as f32;
                        tie[p][ni] = node.t_tie as f32;
                    }
                }
                _ => {}
            }
        }
        HuIcmPayoffs {
            win,
            lose,
            tie,
            scale: 1.0,
            start_equity: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests;
