//! Tournament (ICM) payoffs for the Preflop Lab.
//!
//! With `PreflopConfig.icm` set, every terminal pays each seat the change in
//! its Malmuth–Harville prize equity instead of its chip delta. Values are
//! reported in big-blind equivalents: prize equity times total chips over
//! total prizes, so a winner-take-all payout reproduces chip EV exactly.
//!
//! The stacks after a hand depend only on who wins each pot, never on the
//! hole cards, so each terminal's possible outcomes and every seat's prize
//! change in each are computed once when the game is built. During the solve
//! a seat's value for hand class h is
//!
//! ```text
//! sum over t of P(h wins exactly the pots t..j) * V_t
//! ```
//!
//! where the seat is eligible for pots 1..j (main pot first) and `V_t` is
//! its average prize change over the ways the other pots can fall, given
//! that result. The seat's own result is exact under the game's showdown
//! model: it wins pots t..j exactly when it holds the best hand among the
//! seats eligible for pot t but not for pot t-1, and those chances are the
//! side-pot shares the chip-EV game already uses. Who else wins the pots
//! the seat loses is weighted by the other seats' range-against-range
//! chances, which do not depend on the seat's own hand: an approximation
//! that only matters with three or more live seats. Because prize equity is
//! concave in chips (nobody busts in a split pot), half a win and half a loss
//! undervalues a tie; all-ins between two players therefore get a correction,
//! `P(split) * (V_split - (V_win + V_lose) / 2)`, with the exact chance of a
//! split (`TieTable`), whenever the extra value is non-zero (skipped for
//! winner-take-all payouts without bounties). With three or more players all
//! in, and in pots with chips behind, ties still count as fractional wins.
//!
//! Terminals that see a flop with chips behind are priced as a pot lottery:
//! the continuation model's share of the pot becomes the chance of winning
//! the whole pot, and otherwise the seat loses what it put in. This captures
//! the risk premium on the preflop pot but not on the chips still behind.
//!
//! With `IcmConfig.bounties` every outcome also counts the bounties taken in
//! it and a share, by chips, of the ones left (icm/bounty.rs), and the same
//! two-player all-in split-pot correction accounts for the bounties nobody
//! wins in a tie.
//!
//! A cash game with a side game (`PreflopConfig.side_game`) is priced here
//! too (`IcmTables::build_side`): an outcome is then worth each seat's chips,
//! net of rake, plus what the side game pays it when a given seat wins the
//! pot (with side pots, the main pot). The same weights apply, so the chip
//! value of every hand is that of the game without the side game, and the
//! continuation model's share of a flop pot is also the chance of winning
//! it. A split pot pays nobody, which all-ins between two players take apart
//! as they do for bounties.

use std::collections::HashMap;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::{
    equity::{TieTable, NUM_CLASSES},
    reach_mass, removal, PNode, PreflopConfig, PreflopSolver, KIND_FOLD_WIN, KIND_POT_SHARE,
};
pub use crate::icm::bounty::Bounties;
use crate::{
    icm::{icm_after_hand, malmuth_harville_groups, state_count, Group},
    side_game::Gains,
};

/// Tournament payout settings for an ICM game.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IcmConfig {
    /// Prize for each finishing place among the players still in, first
    /// place first, in any currency (only ratios matter). Places past the
    /// number of players are ignored; missing places pay nothing.
    pub payouts: Vec<f64>,
    /// Stacks in bb of players at other tables, who take no part in the
    /// hand but share the remaining places.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field: Vec<f64>,
    /// More players at other tables, as counts of equal stacks (e.g. 144
    /// players of 25bb). Equal stacks price exactly and cheaply.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_groups: Vec<FieldGroup>,
    /// How often a pot that sees the flop with chips behind is played for
    /// them: it ends all-in with chance k / (k + SPR), SPR being the second
    /// largest stack behind over the pot. 0 keeps the plain pot lottery.
    /// The default 0.4 best matched the canonical Range Lab final table and
    /// bubble charts' ICM shifts (BB folds vs a button open) in a sweep.
    #[serde(default = "default_stack_off")]
    pub stack_off: f64,
    /// The same rate for a flop that three or more players see with chips
    /// behind. All of them going all-in is rarer than two of them doing it.
    /// Without it (every game from before it) they count at `stack_off`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack_off_3p: Option<f64>,
    /// Bounties of a knockout tournament, in the payouts' unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounties: Option<Bounties>,
}

pub(crate) fn default_stack_off() -> f64 {
    0.4
}

/// `count` players with `stack` bb each, at other tables.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldGroup {
    pub stack: f64,
    pub count: usize,
}

impl IcmConfig {
    /// Every off-table player as groups of equal stacks, in first-seen order.
    pub fn groups(&self) -> Vec<Group> {
        let mut out: Vec<Group> = Vec::new();
        let all = self
            .field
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

    /// Players still in the tournament: the table plus every field player.
    pub fn players(&self, table: usize) -> usize {
        self.groups()
            .iter()
            .fold(table, |acc, g| acc.saturating_add(g.count))
    }

    pub(super) fn validate(&self, cfg: &PreflopConfig, n: usize) -> Result<(), String> {
        if self.payouts.is_empty() {
            return Err("ICM needs at least one payout".into());
        }
        if self.payouts.iter().any(|p| !p.is_finite() || *p < 0.0) {
            return Err("ICM payouts must be finite and not negative".into());
        }
        if self
            .field
            .iter()
            .chain(self.field_groups.iter().map(|g| &g.stack))
            .any(|s| !s.is_finite() || *s <= 0.0)
        {
            return Err("ICM field stacks must be positive bb amounts".into());
        }
        let mut players = n
            .checked_add(self.field.len())
            .ok_or_else(|| "this ICM field has too many players".to_string())?;
        for g in &self.field_groups {
            players = players
                .checked_add(g.count)
                .ok_or_else(|| "this ICM field has too many players".to_string())?;
        }
        let groups = self.groups();
        let chips: f64 = (0..n)
            .map(|i| cfg.stack_of(i) + cfg.ante_of(i))
            .sum::<f64>()
            + groups.iter().map(|g| g.stack * g.count as f64).sum::<f64>();
        if !chips.is_finite() || chips <= 0.0 {
            return Err("ICM total chips must be positive and finite".into());
        }
        let prizes: f64 = self.payouts.iter().take(players).sum();
        if !prizes.is_finite() || prizes <= 0.0 {
            return Err(
                "ICM payouts must pay a finite positive amount to the players still in".into(),
            );
        }
        if state_count(n, &groups, self.payouts.len()).is_none() {
            return Err(format!(
                "this ICM field is too large to price exactly: give the players at other tables fewer distinct stacks ({} distinct now)",
                groups.len()
            ));
        }
        for (name, rate) in [
            ("stack_off", Some(self.stack_off)),
            ("stack_off_3p", self.stack_off_3p),
        ] {
            if rate.is_some_and(|k| !k.is_finite() || k < 0.0) {
                return Err(format!("ICM {name} must be 0 or more"));
            }
        }
        if cfg.rake_pct != 0.0 {
            return Err("ICM games have no rake: set rake_pct to 0".into());
        }
        let pool = match &self.bounties {
            Some(b) => {
                b.validate(n)?;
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

/// One terminal's money: its pots and every way they can fall.
struct Term {
    /// (amount, eligible live-seat mask) per pot, main pot first.
    pots: Vec<(f64, u32)>,
    /// Winner seat per pot, and each seat's prize change in bb equivalents.
    outcomes: Vec<(Vec<u8>, Vec<f32>)>,
    /// Flop pots with chips behind: the all-in the hand can turn into.
    stack_off: Option<StackOff>,
    /// All-ins between two players with a non-zero split-pot correction
    /// (non-linear ICM payouts, bounties, or a side game): what a split pot
    /// is worth to each seat beyond half a win and half a loss.
    split: Option<Vec<f32>>,
    /// Bit `p` is set iff at least one `icm_v` evaluation for seat `p` has
    /// two or more structurally compatible outcomes with distinct `value[p]`.
    needs_odds: u16,
}

/// The all-in a flop pot turns into with chance `weight`: every live seat
/// puts in up to the second largest stack behind. A seat that wins its
/// share of the flop pot wins every pot it is eligible for here with the
/// chance that keeps its chip EV unchanged, (b * pot + commit) / wins, so
/// the stack-off moves prize equity, never chips.
struct StackOff {
    weight: f64,
    pot: f64,
    pots: Vec<(f64, u32)>,
    outcomes: Vec<(Vec<u8>, Vec<f32>)>,
    /// Chips each seat adds, and the total of the pots it is eligible for.
    commit: Vec<f64>,
    wins: Vec<f64>,
}

/// Precomputed prize changes for every terminal of an ICM game.
pub(crate) struct IcmTables {
    /// Node index -> term index (u32::MAX for action nodes).
    index: Vec<u32>,
    terms: Vec<Term>,
    /// Whether some all-in takes split pots apart (`Term::split`).
    splits: bool,
    /// Big blinds per unit of prize: total chips over total prizes, bounties
    /// included.
    pub scale: f64,
    /// Each seat's prize equity before the hand (bounties included), in
    /// payout units.
    pub start_equity: Vec<f64>,
    /// Off-table groups and each one's per-player equity before the hand.
    pub groups: Vec<Group>,
    pub group_equity: Vec<f64>,
    /// Symmetrized heads-up equity, `bal[j * 169 + h]` = class h vs class j.
    pub(crate) bal: Vec<f32>,
}

/// One way a hand can end: the stacks after it (by index into the priced
/// ones), and each seat's bounty money when the game has bounties.
struct Ending {
    stacks: usize,
    bounty: Vec<f64>,
}

/// The ways hands can end, each distinct set of stacks kept once.
struct Endings<'a> {
    start: &'a [f64],
    /// All the chips in the tournament.
    chips: f64,
    bounties: Option<&'a Bounties>,
    keys: HashMap<Vec<u64>, usize>,
    stacks: Vec<Vec<f64>>,
}

impl Endings<'_> {
    /// How a hand ends when `pots` fall to the seats in `won` (a mask per
    /// pot, several bits in a split) after each seat has paid `paid`.
    fn end(&mut self, pots: &[(f64, u32)], paid: &[f64], won: &[u32]) -> Ending {
        let mut fin: Vec<f64> = self.start.iter().zip(paid).map(|(s, p)| s - p).collect();
        for (&(amount, _), who) in pots.iter().zip(won) {
            for (q, x) in fin.iter_mut().enumerate() {
                if who & (1 << q) != 0 {
                    *x += amount / who.count_ones() as f64;
                }
            }
        }
        for x in fin.iter_mut() {
            if *x < 1e-9 {
                *x = 0.0;
            }
        }
        let bounty = self.bounties.map_or_else(Vec::new, |b| {
            // a busted seat's last chips are in the last pot it could win
            b.after_hand(&fin, self.chips, |q| {
                let last = pots.iter().rposition(|(_, mask)| mask & (1 << q) != 0);
                last.map_or(0, |k| won[k])
            })
        });
        let key: Vec<u64> = fin.iter().map(|x| x.to_bits()).collect();
        let stacks = *self.keys.entry(key).or_insert_with(|| {
            self.stacks.push(fin);
            self.stacks.len() - 1
        });
        Ending { stacks, bounty }
    }

    /// Every way `pots` can fall to one winner each.
    fn outcomes(&mut self, pots: &[(f64, u32)], paid: &[f64]) -> (Vec<Vec<u8>>, Vec<Ending>) {
        let mut winners = Vec::new();
        enumerate(pots, 0, &mut Vec::new(), &mut winners);
        let ends = winners
            .iter()
            .map(|w| {
                let won: Vec<u32> = w.iter().map(|&q| 1 << q).collect();
                self.end(pots, paid, &won)
            })
            .collect();
        (winners, ends)
    }
}

fn pots_of(nd: &PNode) -> Vec<(f64, u32)> {
    match nd.kind {
        KIND_FOLD_WIN => vec![(nd.pot, 1u32 << nd.winner)],
        _ if nd.side_pots.is_empty() => vec![(nd.pot, nd.live)],
        _ => nd.side_pots.clone(),
    }
}

/// Symmetrized heads-up equity by opponent class: `[j * 169 + h]` is class h
/// against class j.
fn pair_equities(s: &PreflopSolver) -> Vec<f32> {
    let mut bal = vec![0f32; NUM_CLASSES * NUM_CLASSES];
    for j in 0..NUM_CLASSES {
        for h in 0..NUM_CLASSES {
            bal[j * NUM_CLASSES + h] = s.balanced_raw_equity(h, j);
        }
    }
    bal
}

/// Every consistent assignment of a winner to each pot: the winner of a pot
/// also wins every later (smaller) pot it is eligible for.
fn enumerate(pots: &[(f64, u32)], k: usize, cur: &mut Vec<u8>, out: &mut Vec<Vec<u8>>) {
    if k == pots.len() {
        out.push(cur.clone());
        return;
    }
    let mask = pots[k].1;
    if let Some(&prev) = cur.last() {
        if mask & (1 << prev) != 0 {
            cur.push(prev);
            enumerate(pots, k + 1, cur, out);
            cur.pop();
            return;
        }
    }
    for w in 0..32u8 {
        if mask & (1 << w) != 0 {
            cur.push(w);
            enumerate(pots, k + 1, cur, out);
            cur.pop();
        }
    }
}

/// True when Malmuth–Harville prize equity is affine in chips for every chip
/// distribution among `players` remaining players (winner-take-all, heads-up,
/// or any structure where places 2..=`players` all pay the same amount).
fn payouts_affine(payouts: &[f64], players: usize) -> bool {
    if players <= 1 {
        return true;
    }
    let tail = payouts.get(1).copied().unwrap_or(0.0);
    (2..players).all(|k| payouts.get(k).copied().unwrap_or(0.0) == tail)
}

impl IcmTables {
    pub(super) fn build(s: &PreflopSolver, icm: &IcmConfig) -> IcmTables {
        let n = s.n;
        let start: Vec<f64> = (0..n)
            .map(|i| s.cfg.stack_of(i) + s.cfg.ante_of(i))
            .collect();
        let groups = icm.groups();
        let players = icm.players(n);
        let maybe_splits = icm.bounties.is_some() || !payouts_affine(&icm.payouts, players);
        let prizes: f64 = icm.payouts.iter().take(players).sum();
        let chips = start.iter().sum::<f64>()
            + groups.iter().map(|g| g.stack * g.count as f64).sum::<f64>();
        let pool = icm.bounties.as_ref().map_or(0.0, Bounties::pool);
        let scale = chips / (prizes + pool);
        let (mut start_equity, mut group_equity) =
            malmuth_harville_groups(&start, &groups, &icm.payouts);
        if pool > 0.0 {
            // before the hand every bounty is still to be won
            for (e, stack) in start_equity.iter_mut().zip(&start) {
                *e += pool * stack / chips;
            }
            for (e, g) in group_equity.iter_mut().zip(&groups) {
                *e += pool * g.stack / chips;
            }
        }

        let mut index = vec![u32::MAX; s.nodes.len()];
        let mut terms = Vec::new();
        let mut endings = Endings {
            start: &start,
            chips,
            bounties: icm.bounties.as_ref(),
            keys: HashMap::new(),
            stacks: Vec::new(),
        };
        let mut refs: Vec<Vec<Ending>> = Vec::new();
        let mut stack_off_refs: Vec<Option<Vec<Ending>>> = Vec::new();
        let mut split_refs: Vec<Option<Ending>> = Vec::new();
        for (node, nd) in s.nodes.iter().enumerate() {
            if nd.kind != KIND_FOLD_WIN && nd.kind != KIND_POT_SHARE {
                continue;
            }
            let pots = pots_of(nd);
            let (winners, term_refs) = endings.outcomes(&pots, &nd.invested);
            let mut stack_off = None;
            let mut off_refs = None;
            // what the live seats can still play for: the second largest stack behind
            let mut behind: Vec<f64> = (0..n)
                .filter(|&q| nd.live & (1 << q) != 0)
                .map(|q| s.cfg.left(q, nd.invested[q]).max(0.0))
                .collect();
            behind.sort_by(|a, b| b.partial_cmp(a).unwrap());
            let cover = behind.get(1).copied().unwrap_or(0.0);
            // Its own rate only where three can still go all in: when somebody
            // is all in already and two called, those two play on as two do.
            let rate = match icm.stack_off_3p {
                Some(k) if behind.get(2).is_some_and(|&left| left > 1e-9) => k,
                _ => icm.stack_off,
            };
            let all_in =
                maybe_splits && nd.kind == KIND_POT_SHARE && behind.len() == 2 && cover <= 1e-9;
            let split = all_in.then(|| {
                let shared: Vec<u32> = pots.iter().map(|&(_, mask)| mask).collect();
                endings.end(&pots, &nd.invested, &shared)
            });
            if nd.kind == KIND_POT_SHARE
                && nd.side_pots.is_empty()
                && rate > 0.0
                && cover > 1e-9
                && nd.pot > 0.0
            {
                let commit: Vec<f64> = (0..n)
                    .map(|q| {
                        if nd.live & (1 << q) != 0 {
                            s.cfg.left(q, nd.invested[q]).max(0.0).min(cover)
                        } else {
                            0.0
                        }
                    })
                    .collect();
                let paid: Vec<f64> = (0..n).map(|q| nd.invested[q] + commit[q]).collect();
                let a_pots = super::settle_pots(&s.cfg, &paid, nd.live)
                    .map(|(_, p)| p)
                    .filter(|p| !p.is_empty())
                    .unwrap_or_else(|| vec![(paid.iter().sum(), nd.live)]);
                let wins = (0..n)
                    .map(|q| {
                        a_pots
                            .iter()
                            .filter(|(_, m)| m & (1 << q) != 0)
                            .map(|(a, _)| a)
                            .sum()
                    })
                    .collect();
                let (a_winners, a_ids) = endings.outcomes(&a_pots, &paid);
                stack_off = Some(StackOff {
                    weight: rate / (rate + cover / nd.pot),
                    pot: nd.pot,
                    pots: a_pots,
                    outcomes: a_winners.into_iter().map(|w| (w, Vec::new())).collect(),
                    commit,
                    wins,
                });
                off_refs = Some(a_ids);
            }
            index[node] = terms.len() as u32;
            terms.push(Term {
                pots,
                outcomes: winners.into_iter().map(|w| (w, Vec::new())).collect(),
                stack_off,
                split: None,
                needs_odds: 0,
            });
            refs.push(term_refs);
            stack_off_refs.push(off_refs);
            split_refs.push(split);
        }
        let equities: Vec<Vec<f64>> = endings
            .stacks
            .par_iter()
            .map(|fin| icm_after_hand(&start, fin, &groups, &icm.payouts).0)
            .collect();
        let change = |end: &Ending, i: usize| -> f64 {
            let bounty = end.bounty.get(i).copied().unwrap_or(0.0);
            (equities[end.stacks][i] + bounty - start_equity[i]) * scale
        };
        let price = |end: &Ending| -> Vec<f32> { (0..n).map(|i| change(end, i) as f32).collect() };
        for (t, term) in terms.iter_mut().enumerate() {
            for (outcome, end) in term.outcomes.iter_mut().zip(&refs[t]) {
                outcome.1 = price(end);
            }
            if let (Some(a), Some(ends)) = (term.stack_off.as_mut(), &stack_off_refs[t]) {
                for (outcome, end) in a.outcomes.iter_mut().zip(ends) {
                    outcome.1 = price(end);
                }
            }
            if let (Some(split), [a, b]) = (&split_refs[t], &refs[t][..]) {
                let extra: Vec<f64> = (0..n)
                    .map(|i| change(split, i) - 0.5 * (change(a, i) + change(b, i)))
                    .collect();
                let pot: f64 = term.pots.iter().map(|(amt, _)| *amt).sum();
                let tol = (1e-9 * pot).max(1e-12 * chips);
                if extra.iter().any(|x| x.abs() > tol) {
                    term.split = Some(extra.into_iter().map(|x| x as f32).collect());
                }
            }
            term.needs_odds = term_needs_odds(term, n);
        }
        let splits = terms.iter().any(|t| t.split.is_some());
        IcmTables {
            index,
            splits,
            terms,
            scale,
            start_equity,
            groups,
            group_equity,
            bal: pair_equities(s),
        }
    }

    /// The same tables for a cash game with a side game: chips net of rake,
    /// and `gains[w]` when seat w wins the main pot.
    pub(super) fn build_side(s: &PreflopSolver, gains: &Gains) -> IcmTables {
        let n = s.n;
        let mut index = vec![u32::MAX; s.nodes.len()];
        let mut terms = Vec::new();
        for (node, nd) in s.nodes.iter().enumerate() {
            if nd.kind != KIND_FOLD_WIN && nd.kind != KIND_POT_SHARE {
                continue;
            }
            let rake = if nd.kind == KIND_FOLD_WIN {
                s.fold_win_rake(nd)
            } else {
                s.rake_of(nd.pot)
            };
            // rake comes off the whole pot once, shared by the size of each pot
            let kept = if nd.pot > 0.0 {
                (nd.pot - rake) / nd.pot
            } else {
                0.0
            };
            let pots = pots_of(nd);
            let mut winners = Vec::new();
            enumerate(&pots, 0, &mut Vec::new(), &mut winners);
            let outcomes: Vec<(Vec<u8>, Vec<f32>)> = winners
                .into_iter()
                .map(|w| {
                    let mut money: Vec<f64> = nd.invested.iter().map(|x| -x).collect();
                    for (&(amount, _), &q) in pots.iter().zip(&w) {
                        money[q as usize] += amount * kept;
                    }
                    for (m, g) in money.iter_mut().zip(&gains[w[0] as usize]) {
                        *m += g;
                    }
                    let money = money.into_iter().map(|x| x as f32).collect();
                    (w, money)
                })
                .collect();
            let live: Vec<usize> = (0..n).filter(|&q| nd.live & (1 << q) != 0).collect();
            let split = match live[..] {
                [a, b] if nd.kind == KIND_POT_SHARE => {
                    let left = |q: usize| s.cfg.left(q, nd.invested[q]);
                    // half a win and half a loss are the chips of a split pot already
                    (left(a).min(left(b)) <= 1e-9).then(|| {
                        (0..n)
                            .map(|i| (-0.5 * (gains[a][i] + gains[b][i])) as f32)
                            .collect()
                    })
                }
                _ => None,
            };
            index[node] = terms.len() as u32;
            let mut term = Term {
                pots,
                outcomes,
                stack_off: None,
                split,
                needs_odds: 0,
            };
            term.needs_odds = term_needs_odds(&term, n);
            terms.push(term);
        }
        let splits = terms.iter().any(|t| t.split.is_some());
        IcmTables {
            index,
            splits,
            terms,
            scale: 1.0,
            start_equity: Vec::new(),
            groups: Vec::new(),
            group_equity: Vec::new(),
            bal: pair_equities(s),
        }
    }

    /// The tables flattened for the GPU (see `gpu/icm.rs`): one entry per
    /// terminal in node order. `None` when a terminal has more than eight
    /// pots, which the packed winner words cannot hold.
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    pub(crate) fn flat(&self, s: &PreflopSolver) -> Option<IcmFlat> {
        let mut f = IcmFlat::default();
        f.pot_start.push(0);
        f.out_start.push(0);
        f.a_pot_start.push(0);
        f.a_out_start.push(0);
        let pack = |w: &[u8]| {
            w.iter()
                .enumerate()
                .fold(0u32, |acc, (k, &x)| acc | (x as u32) << (4 * k))
        };
        for (node, &ti) in self.index.iter().enumerate() {
            if ti == u32::MAX {
                continue;
            }
            let term = &self.terms[ti as usize];
            if term.pots.len() > 8 || term.stack_off.as_ref().is_some_and(|a| a.pots.len() > 8) {
                return None;
            }
            let nd = &s.nodes[node];
            // the chip kernels add the learned part of a flop on the pot before rake
            let kept = nd.pot - s.rake_of(nd.pot);
            f.gross
                .push(if kept > 0.0 { nd.pot / kept } else { 1.0 } as f32);
            if self.splits {
                if term.split.is_some() {
                    f.split_terms.push(f.nodes.len() as u32);
                }
                match &term.split {
                    Some(v) => f.split.extend_from_slice(v),
                    None => f.split.extend(std::iter::repeat_n(0.0, s.n)),
                }
            }
            f.nodes.push(node as u32);
            f.kinds.push(if nd.kind == KIND_FOLD_WIN {
                0
            } else if nd.side_pots.is_empty() {
                1
            } else {
                2
            });
            match &term.stack_off {
                Some(a) => {
                    f.weight.push(a.weight as f32);
                    f.pot.push(a.pot as f32);
                    f.commit.extend(a.commit.iter().map(|&x| x as f32));
                    f.wins.extend(a.wins.iter().map(|&x| x as f32));
                    f.a_masks.extend(a.pots.iter().map(|&(_, m)| m));
                    for (w, value) in &a.outcomes {
                        f.a_winners.push(pack(w));
                        f.a_values.extend_from_slice(value);
                    }
                }
                None => {
                    f.weight.push(0.0);
                    f.pot.push(0.0);
                    f.commit.extend(std::iter::repeat_n(0.0, s.n));
                    f.wins.extend(std::iter::repeat_n(1.0, s.n));
                }
            }
            f.a_pot_start.push(f.a_masks.len() as u32);
            f.a_out_start.push(f.a_winners.len() as u32);
            f.masks.extend(term.pots.iter().map(|&(_, m)| m));
            f.pot_start.push(f.masks.len() as u32);
            for (w, value) in &term.outcomes {
                f.winners.push(pack(w));
                f.values.extend_from_slice(value);
            }
            f.out_start.push(f.winners.len() as u32);
            f.needs_odds.push(term.needs_odds as u32);
        }
        f.bal = self.bal.clone();
        Some(f)
    }

    /// Whether all-ins between two players take split pots apart.
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    pub(crate) fn has_splits(&self) -> bool {
        self.splits
    }

    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    pub(crate) fn terminal_count(&self) -> usize {
        self.terms.len()
    }

    pub(crate) fn outcomes(&self) -> usize {
        self.terms
            .iter()
            .map(|t| t.outcomes.len() + t.stack_off.as_ref().map_or(0, |a| a.outcomes.len()))
            .sum()
    }
}

/// ICM terminals flattened for the GPU, one entry per terminal.
#[derive(Default)]
#[cfg_attr(not(feature = "card"), allow(dead_code))]
pub(crate) struct IcmFlat {
    pub nodes: Vec<u32>,
    /// 0 = fold win, 1 = one pot, 2 = side pots.
    pub kinds: Vec<i32>,
    /// Eligible-seat mask of each pot, terminal t's at `pot_start[t]..pot_start[t + 1]`.
    pub pot_start: Vec<u32>,
    pub masks: Vec<u32>,
    /// Outcomes of terminal t at `out_start[t]..out_start[t + 1]`: winner of
    /// pot k in bits 4k..4k+4, and each seat's prize change at `values[o * n + q]`.
    pub out_start: Vec<u32>,
    pub winners: Vec<u32>,
    pub values: Vec<f32>,
    pub bal: Vec<f32>,
    /// The pot before rake over the pot after it (1 without rake).
    pub gross: Vec<f32>,
    /// The stack-off all-in of each flop pot (empty ranges elsewhere): its
    /// chance, the flop pot, each seat's added chips and eligible pots
    /// (`[t * n + q]`), and its pots and outcomes laid out as above.
    pub weight: Vec<f32>,
    pub pot: Vec<f32>,
    pub commit: Vec<f32>,
    pub wins: Vec<f32>,
    pub a_pot_start: Vec<u32>,
    pub a_masks: Vec<u32>,
    pub a_out_start: Vec<u32>,
    pub a_winners: Vec<u32>,
    pub a_values: Vec<f32>,
    /// When split-pot corrections are active (non-linear ICM payouts,
    /// bounties, or a side game): what a split pot is worth to each seat
    /// beyond half a win and half a loss (`[t * n + q]`, zeros where nothing
    /// splits), and the terminals t that have one. Empty otherwise.
    pub split: Vec<f32>,
    pub split_terms: Vec<u32>,
    /// Per-terminal seat bitmask (`Term::needs_odds`).
    pub needs_odds: Vec<u32>,
}

/// What an ICM game's values mean, for API readers.
#[derive(Debug, Clone, Serialize)]
pub struct IcmSummary {
    /// Big blinds per unit of prize: EVs are prize-equity changes times this.
    pub bb_per_prize: f64,
    /// Each table seat's prize equity before the hand (its share of the
    /// bounties included), in payout units.
    pub seat_equity: Vec<f64>,
    /// With bounties: what taking each seat's bounty pays in cash, in bb.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub knockout_bb: Vec<f64>,
    /// Players at other tables as (stack, count, per-player prize equity
    /// before the hand in payout units), equal stacks grouped.
    pub field: Vec<(f64, usize, f64)>,
    /// Terminal outcomes priced when the game was built.
    pub outcomes: usize,
}

impl PreflopSolver {
    /// Present when the game pays ICM prizes rather than chips.
    pub fn icm_summary(&self) -> Option<IcmSummary> {
        let bounties = self.cfg.icm.as_ref()?.bounties.as_ref();
        let t = self.icm.as_ref()?;
        Some(IcmSummary {
            bb_per_prize: t.scale,
            seat_equity: t.start_equity.clone(),
            knockout_bb: bounties.map_or_else(Vec::new, |b| {
                b.seats.iter().map(|x| x * b.paid * t.scale).collect()
            }),
            field: t
                .groups
                .iter()
                .zip(&t.group_equity)
                .map(|(g, e)| (g.stack, g.count, *e))
                .collect(),
            outcomes: t.outcomes(),
        })
    }
}

/// Reusable per-thread scratch for `icm_terminal_value` (non-reentrant leaf
/// function) so calls pay neither heap allocations nor ~9 KB stack zeroing.
const MAX_ODDS_CACHE: usize = 32;

struct IcmScratch {
    dists: [[f32; NUM_CLASSES]; 9],
    odds_sets: [u32; MAX_ODDS_CACHE],
    odds_vals: [[f64; 9]; MAX_ODDS_CACHE],
    pairs: [f64; 81],
}

thread_local! {
    static ICM_SCRATCH: std::cell::RefCell<IcmScratch> = const {
        std::cell::RefCell::new(IcmScratch {
            dists: [[0.0; NUM_CLASSES]; 9],
            odds_sets: [0; MAX_ODDS_CACHE],
            odds_vals: [[0.0; 9]; MAX_ODDS_CACHE],
            pairs: [0.0; 81],
        })
    };
}

/// Lazy normalized reach distributions per seat (at most 9 seats), backed by
/// thread-local scratch so unused seats pay zero memset cost.
struct LazyDists<'a> {
    live: u32,
    reaches: &'a [Vec<f32>],
    buf: &'a mut [[f32; NUM_CLASSES]; 9],
    done: u16,
    valid: u16,
}

impl<'a> LazyDists<'a> {
    fn new(live: u32, reaches: &'a [Vec<f32>], buf: &'a mut [[f32; NUM_CLASSES]; 9]) -> Self {
        Self {
            live,
            reaches,
            buf,
            done: 0,
            valid: 0,
        }
    }

    fn ensure(&mut self, q: usize) -> bool {
        let bit = 1u16 << q;
        if self.done & bit == 0 {
            self.done |= bit;
            if self.live & (1u32 << q) != 0 {
                let s = reach_mass(&self.reaches[q]);
                if s > 0.0 {
                    for (d, &r) in self.buf[q].iter_mut().zip(&self.reaches[q]) {
                        *d = r / s;
                    }
                    self.valid |= bit;
                }
            }
        }
        self.valid & bit != 0
    }
}

impl PreflopSolver {
    /// What seat `p` loses in prize money when it wins no part of the pot the hand ends in at
    /// `node`, in bb: the average over who takes it. None in a chip game or where no hand ends.
    pub(super) fn icm_pot_lost(&self, node: usize, p: usize) -> Option<f32> {
        let tables = self.icm.as_ref()?;
        let term = tables.terms.get(tables.index[node] as usize)?;
        let lost: Vec<f32> = (term.outcomes.iter())
            .filter(|(winners, _)| !winners.contains(&(p as u8)))
            .map(|(_, change)| change[p])
            .collect();
        (!lost.is_empty()).then(|| lost.iter().sum::<f32>() / lost.len() as f32)
    }

    /// Chance that a hand from range `a` beats one from range `b` (both
    /// normalized), ties split, from the symmetrized pairwise table.
    /// Exploits `bal[j * 169 + h] + bal[h * 169 + j] == 1.0` to iterate rows
    /// over whichever range has fewer nonzero classes.
    fn icm_pair_odds(tables: &IcmTables, a: &[f32], b: &[f32]) -> f64 {
        let nnz_a = a.iter().filter(|&&x| x != 0.0).count();
        let nnz_b = b.iter().filter(|&&x| x != 0.0).count();
        if nnz_a == 0 || nnz_b == 0 {
            return 0.0;
        }
        let sum = |x: &[f32], y: &[f32]| -> f64 {
            let mut total = 0f32;
            for (j, &dy) in y.iter().enumerate() {
                if dy == 0.0 {
                    continue;
                }
                total += dy * dot(&tables.bal[j * NUM_CLASSES..(j + 1) * NUM_CLASSES], x);
            }
            total as f64
        };
        if nnz_a < nnz_b {
            (1.0 - sum(b, a)).clamp(0.0, 1.0)
        } else {
            sum(a, b)
        }
    }

    /// Range-against-range chance of each seat in `set` holding the best
    /// hand among `set`: the product of its heads-up chances against each
    /// other seat, normalized to sum to one. `pairs[w * 9 + x]` caches the
    /// heads-up chances, guarded by the `pairs_valid` bitmask.
    fn icm_range_odds(
        &self,
        tables: &IcmTables,
        dists: &mut LazyDists<'_>,
        set: u32,
        pairs: &mut [f64; 81],
        pairs_valid: &mut u128,
    ) -> [f64; 9] {
        let mut out = [0.0f64; 9];
        let count = set.count_ones();
        if count == 1 {
            out[set.trailing_zeros() as usize] = 1.0;
            return out;
        }
        for w in 0..self.n {
            if set & (1 << w) == 0 {
                continue;
            }
            let mut v = 1f64;
            for x in 0..self.n {
                if x == w || set & (1 << x) == 0 {
                    continue;
                }
                let wx = w * 9 + x;
                let bit = 1u128 << wx;
                if *pairs_valid & bit == 0 {
                    let r = if dists.ensure(w) && dists.ensure(x) {
                        Self::icm_pair_odds(tables, &dists.buf[w], &dists.buf[x])
                    } else {
                        0.5
                    };
                    let xw = x * 9 + w;
                    pairs[wx] = r;
                    pairs[xw] = 1.0 - r;
                    *pairs_valid |= bit | (1u128 << xw);
                }
                v *= pairs[wx];
            }
            out[w] = v;
        }
        let total: f64 = out[..self.n].iter().sum();
        if total > 0.0 {
            for x in &mut out[..self.n] {
                *x /= total;
            }
        } else if count > 0 {
            let inv = 1.0 / count as f64;
            for (w, slot) in out.iter_mut().enumerate().take(self.n) {
                if set & (1 << w) != 0 {
                    *slot = inv;
                }
            }
        }
        out
    }

    /// Terminal value for traverser `p` in an ICM game, times `prob` (per
    /// class, the product of the other seats' reach mass), as
    /// `terminal_value` returns. With blockers `prob` differs by class and the
    /// chip-EV share is the one against the conditioned range (removal.rs);
    /// who else wins the pots the seat loses stays range against range.
    pub(super) fn icm_terminal_value(
        &self,
        tables: &IcmTables,
        node: usize,
        p: usize,
        reaches: &[Vec<f32>],
        prob: &[f64; NUM_CLASSES],
        out: &mut [f32],
    ) {
        let nd = &self.nodes[node];
        let term = &tables.terms[tables.index[node] as usize];
        if nd.kind == KIND_FOLD_WIN {
            let v = term.outcomes[0].1[p] as f64;
            for (x, prob) in out.iter_mut().zip(prob) {
                *x = (prob * v) as f32;
            }
            return;
        }
        ICM_SCRATCH.with(|cell| {
            let mut scratch = cell.borrow_mut();
            let IcmScratch {
                dists: dist_buf,
                odds_sets,
                odds_vals,
                pairs,
            } = &mut *scratch;
            let mut dists = LazyDists::new(nd.live, reaches, dist_buf);
            let pots = &term.pots;
            let me = 1u32 << p;
            let j = pots.iter().take_while(|(_, mask)| mask & me != 0).count();

            // V[t]: average prize change given the traverser first wins pot t
            // (t = j: wins nothing), over how the other pots fall.
            let use_odds = (term.needs_odds & (1u16 << p)) != 0;
            let mut v_t = [0f64; 10];
            let (mut base, c) = {
                let mut odds_len = 0usize;
                let mut pairs_valid = 0u128;
                let mut odds_of = |set: u32| -> [f64; 9] {
                    if let Some(i) = odds_sets[..odds_len].iter().position(|&s| s == set) {
                        return odds_vals[i];
                    }
                    let v = self.icm_range_odds(tables, &mut dists, set, pairs, &mut pairs_valid);
                    if odds_len < MAX_ODDS_CACHE {
                        odds_sets[odds_len] = set;
                        odds_vals[odds_len] = v;
                        odds_len += 1;
                    }
                    v
                };
                for (t, slot) in v_t.iter_mut().enumerate().take(j + 1) {
                    *slot = icm_v(pots, &term.outcomes, p, t, j, use_odds, &mut odds_of);
                }
                // A flop pot that may end all-in: blend in the all-in's values.
                let (mut base, mut c) = if j == 0 {
                    (v_t[0], 0.0)
                } else {
                    (v_t[1], v_t[0] - v_t[1])
                };
                if let Some(a) = &term.stack_off {
                    let ja = a.pots.iter().take_while(|(_, mask)| mask & me != 0).count();
                    let w = a.weight;
                    if ja == 0 {
                        base = (1.0 - w) * base
                            + w * icm_v(&a.pots, &a.outcomes, p, 0, 0, use_odds, &mut odds_of);
                    } else {
                        let win = icm_v(&a.pots, &a.outcomes, p, 0, ja, use_odds, &mut odds_of);
                        let lose = icm_v(&a.pots, &a.outcomes, p, ja, ja, use_odds, &mut odds_of);
                        base =
                            (1.0 - w) * base + w * (lose + a.commit[p] / a.wins[p] * (win - lose));
                        c = (1.0 - w) * c + w * a.pot / a.wins[p] * (win - lose);
                    }
                }
                (base, c)
            };

            if j == 0 {
                // a folded seat: the other two's split counts range against range
                if let Some(split) = &term.split {
                    let extra = split[p] as f64;
                    if extra != 0.0 {
                        base += Self::icm_split_odds(self.n, &mut dists) * extra;
                    }
                }
                for (x, prob) in out.iter_mut().zip(prob) {
                    *x = (prob * base) as f32;
                }
                return;
            }
            // The value is linear in b[t][h], the chance class h holds the best
            // hand among pot t's seats: V[j] + sum over t < j of b[t] (V[t] - V[t+1]).
            // The GPU prices it with the chip-EV kernels by swapping the pot
            // amounts for those coefficients, so the two must stay identical.
            if nd.side_pots.is_empty() {
                // One pot: b is the chip-EV share, which carries the game's
                // showdown or continuation model (the pot lottery at flop leaves).
                // What the winner takes in chips: the pot, net of rake in a cash game.
                let kept = nd.pot - self.rake_of(nd.pot);
                if kept > 0.0 {
                    let mut chip = [0f32; NUM_CLASSES];
                    self.chip_terminal_value(node, p, reaches, &mut chip);
                    let inv = nd.invested[p];
                    let c = c.max(0.0);
                    for h in 0..NUM_CLASSES {
                        out[h] =
                            (prob[h] * base + (chip[h] as f64 + prob[h] * inv) * c / kept) as f32;
                    }
                } else {
                    for (x, pr) in out.iter_mut().zip(prob) {
                        *x = (pr * base) as f32;
                    }
                }
                self.icm_add_split(term, p, nd.live, reaches, prob, out);
                return;
            }
            let mut value = [v_t[j]; NUM_CLASSES];
            for (t, &(_, mask)) in pots[..j].iter().enumerate() {
                let mut opp_seats = [0usize; 9];
                let mut n_opp = 0usize;
                for q in 0..self.n {
                    if q != p && mask & (1 << q) != 0 && dists.ensure(q) {
                        opp_seats[n_opp] = q;
                        n_opp += 1;
                    }
                }
                let mut opponents: [&[f32]; 9] = [&[]; 9];
                for (dst, &q) in opponents[..n_opp].iter_mut().zip(&opp_seats[..n_opp]) {
                    *dst = &dists.buf[q];
                }
                let b = self.showdown_shares(&opponents[..n_opp]);
                let c = v_t[t] - v_t[t + 1];
                for h in 0..NUM_CLASSES {
                    value[h] += b[h] * c;
                }
            }
            for h in 0..NUM_CLASSES {
                out[h] = (prob[h] * value[h]) as f32;
            }
            self.icm_add_split(term, p, nd.live, reaches, prob, out);
        });
    }

    /// Chance that the two players still in split the pot, range against
    /// range (0 when either has no hand left).
    fn icm_split_odds(n: usize, dists: &mut LazyDists<'_>) -> f64 {
        let mut seats = [0usize; 2];
        let mut count = 0usize;
        for q in 0..n {
            if dists.ensure(q) {
                if count == 2 {
                    return 0.0;
                }
                seats[count] = q;
                count += 1;
            }
        }
        if count != 2 {
            return 0.0;
        }
        let (a, b) = (&dists.buf[seats[0]], &dists.buf[seats[1]]);
        let nnz_a = a.iter().filter(|&&x| x != 0.0).count();
        let nnz_b = b.iter().filter(|&&x| x != 0.0).count();
        if nnz_a == 0 || nnz_b == 0 {
            return 0.0;
        }
        // TieTable is symmetric, so iterate rows over whichever range has fewer nonzeros.
        let (outer, inner) = if nnz_a < nnz_b { (a, b) } else { (b, a) };
        let ties = &TieTable::standard().t;
        let mut total = 0f32;
        for (j, &d) in outer.iter().enumerate() {
            if d == 0.0 {
                continue;
            }
            total += d * dot(&ties[j * NUM_CLASSES..(j + 1) * NUM_CLASSES], inner);
        }
        total as f64
    }

    /// Add what each hand's split pots are worth beyond half a win and half
    /// a loss, in an all-in between `p` and one other player.
    fn icm_add_split(
        &self,
        term: &Term,
        p: usize,
        live: u32,
        reaches: &[Vec<f32>],
        prob: &[f64; NUM_CLASSES],
        out: &mut [f32],
    ) {
        let Some(split) = &term.split else { return };
        let extra = split[p] as f64;
        if extra == 0.0 {
            return;
        }
        let q = (live & !(1 << p)).trailing_zeros() as usize;
        let ties = &TieTable::standard().t; // symmetric: by hero and by opponent alike
        let mut add = |h: usize, tied: f64, all: f64| {
            if all > 0.0 {
                out[h] = (out[h] as f64 + prob[h] * extra * tied / all) as f32;
            }
        };
        if self.cfg.card_removal {
            let w = removal::weights_by_opponent();
            let (all, tied) = super::pairwise::conditioned_share(&reaches[q], w, ties);
            (0..NUM_CLASSES).for_each(|h| add(h, tied[h], all[h]));
        } else {
            let all: f64 = reaches[q].iter().map(|&x| x as f64).sum();
            let tied = super::pairwise::share(&reaches[q], ties);
            (0..NUM_CLASSES).for_each(|h| add(h, tied[h] as f64, all));
        }
    }
}

/// True when `icm_v(pots, outcomes, p, t, j, _)` can depend on opponent range
/// odds (at least two structurally compatible outcomes with distinct `value[p]`).
fn call_needs_odds(
    pots: &[(f64, u32)],
    outcomes: &[(Vec<u8>, Vec<f32>)],
    p: usize,
    t: usize,
    j: usize,
) -> bool {
    let me = 1u32 << p;
    let mut first: Option<u32> = None;
    for (w, value) in outcomes {
        let mut ok = true;
        for (k, &(_, mask)) in pots.iter().enumerate() {
            let wk = w[k] as usize;
            if k > 0 && mask & (1 << w[k - 1]) != 0 {
                if w[k] != w[k - 1] {
                    ok = false;
                    break;
                }
                continue;
            }
            let cand = if mask & me != 0 {
                if k == t {
                    if wk != p {
                        ok = false;
                        break;
                    }
                    continue;
                }
                if t == j {
                    mask & !me
                } else if k < t {
                    mask & !pots[t].1 & !me
                } else {
                    0
                }
            } else {
                mask
            };
            if cand & (1 << wk) == 0 {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        let bits = value[p].to_bits();
        match first {
            None => first = Some(bits),
            Some(prev) if prev != bits => return true,
            Some(_) => {}
        }
    }
    false
}

/// Bitmask over seats `0..n` whose `icm_v` evaluations at `term` depend on
/// opponent range odds.
fn term_needs_odds(term: &Term, n: usize) -> u16 {
    let mut mask = 0u16;
    for p in 0..n {
        let me = 1u32 << p;
        let j = term.pots.iter().take_while(|(_, m)| m & me != 0).count();
        let needed = (0..=j).any(|t| call_needs_odds(&term.pots, &term.outcomes, p, t, j))
            || term.stack_off.as_ref().is_some_and(|a| {
                let ja = a.pots.iter().take_while(|(_, m)| m & me != 0).count();
                if ja == 0 {
                    call_needs_odds(&a.pots, &a.outcomes, p, 0, 0)
                } else {
                    call_needs_odds(&a.pots, &a.outcomes, p, 0, ja)
                        || call_needs_odds(&a.pots, &a.outcomes, p, ja, ja)
                }
            });
        if needed {
            mask |= 1u16 << p;
        }
    }
    mask
}

/// The traverser's average prize change when it first wins pot `t` of
/// `pots` (t = j: wins nothing, j being how many pots it is eligible for),
/// over how the other pots fall by the other seats' range odds.
fn icm_v(
    pots: &[(f64, u32)],
    outcomes: &[(Vec<u8>, Vec<f32>)],
    p: usize,
    t: usize,
    j: usize,
    use_odds: bool,
    odds_of: &mut dyn FnMut(u32) -> [f64; 9],
) -> f64 {
    let me = 1u32 << p;
    let (mut num, mut den) = (0f64, 0f64);
    for (w, value) in outcomes {
        let mut q = 1f64;
        for (k, &(_, mask)) in pots.iter().enumerate() {
            let wk = w[k] as usize;
            if k > 0 && mask & (1 << w[k - 1]) != 0 {
                if w[k] != w[k - 1] {
                    q = 0.0;
                    break;
                }
                continue;
            }
            let cand = if mask & me != 0 {
                if k == t {
                    if wk != p {
                        q = 0.0;
                        break;
                    }
                    continue;
                }
                if t == j {
                    mask & !me
                } else if k < t {
                    mask & !pots[t].1 & !me
                } else {
                    0 // the traverser already won a larger pot it is in
                }
            } else {
                mask
            };
            if cand & (1 << wk) == 0 {
                q = 0.0;
                break;
            }
            if use_odds && cand.count_ones() > 1 {
                q *= odds_of(cand)[wk];
            }
            if q == 0.0 {
                break;
            }
        }
        if q > 0.0 {
            if !use_odds {
                return value[p] as f64;
            }
            num += q * value[p] as f64;
            den += q;
        }
    }
    if den > 0.0 {
        num / den
    } else {
        0.0
    }
}

/// Dot product in eight independent lanes, so it vectorizes.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut acc = [0f32; 8];
    let (ca, ra) = a.as_chunks::<8>();
    let (cb, rb) = b.as_chunks::<8>();
    let tail: f32 = ra.iter().zip(rb).map(|(x, y)| x * y).sum();
    for (x, y) in ca.iter().zip(cb) {
        for i in 0..8 {
            acc[i] += x[i] * y[i];
        }
    }
    acc.iter().sum::<f32>() + tail
}

#[cfg(test)]
mod tests;
