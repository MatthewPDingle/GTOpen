//! Action translation: what to make of a bet the tree does not have.
//!
//! A tree holds a few bet sizes; at the table any amount can come. Rounding to
//! the nearest size can be exploited: a bet a little over halfway between two
//! sizes is answered like the bigger one, that answer folds too much, and
//! betting this amount with any two cards makes money. So a bet `x` between
//! the sizes `A` and `B` is read as `A` part of the time and as `B` the rest,
//! by the pseudo-harmonic mapping (Ganzfried and Sandholm, "Action Translation
//! in Extensive-Form Games with Large Action Spaces", IJCAI 2013):
//!
//! ```text
//! p_A = (B - x)(1 + A) / ((B - A)(1 + x)),    p_B = 1 - p_A
//! ```
//!
//! # Sizes
//!
//! A size is a share of the pot after the call, as on the tree's menus
//! (`PotBefore::size`): `to / pot` for a bet, `(to - facing) / (pot + to_call)`
//! for a raise, 0 for a check or a call. `1 + size` is then the pot with the
//! bet in it over a pot that is the same for every size, so the weights follow
//! from the pots alone. They do not depend on the unit, and a raise measured
//! against the pot before the call gets the same ones.
//!
//! # What the mapping keeps
//!
//! Against an opening bet of `x` pots, `1 / (1 + x)` of a range has to go on,
//! or bluffs make money; the mapping keeps just that:
//! `p_A / (1 + A) + p_B / (1 + B) = 1 / (1 + x)`. Between two raises `A` and
//! `B` facing a bet `c` into pot `P`, minimum defense is `k / (1 + x)` with
//! `k = P / (P + c)` and the mapping keeps that exact factor too. Under the
//! smallest raise (`translate_action` with `A = Call`), however, `Call` ends
//! the street rather than facing a bet, so the `Call` anchor continues 100%
//! (over-defending by `p_A * c / (P + c)` while still keeping bluffs
//! unprofitable, as in Ganzfried and Sandholm, 2013).
//!
//! # Under the smallest size
//!
//! `translate_action` counts a check or call as a bet of 0, so a tiny bet is
//! mostly no bet at all. The part of the answer that comes from there never
//! folds: a check stands for a call and a bet for a raise. `translate_bet`
//! reads a bet as bets only and stops at the smallest. Neither ever reads a bet
//! as a fold.
//!
//! # The answer to the bet
//!
//! `Solver::translated_node_view` puts it together from the two answers the
//! tree has:
//! - each hand answers as to `A` for `p_A` and as to `B` for `p_B`;
//! - the bettor holds the range that bets `A` and the one that bets `B` in the
//!   same parts, each counted as a whole range;
//! - a call costs what it costs at the table, and both players keep the share of
//!   the pot they have in the tree. Where that ends the betting in the tree too
//!   (a fold, a call on the river or of its all-in) it is the real price, exact
//!   in chips with any rake, and exact for additive side games (`side_gains`
//!   and `seven_deuce`) since their fixed prize component is independent of
//!   bet size. Tournament ICM payouts are interpolated between two sizes and
//!   estimated over the largest;
//! - where play goes on it is an estimate. Each part of the range is played out
//!   behind the size it bets (behind the other it has no solved play), and a
//!   raise is worth the same share of the pot.
//!
//! Both players' EVs add up to the real pot (less rake). A bet over the largest
//! size gets the answer to that size, which calls too much, and is taken to
//! come from the range that bets that size.
//!
//! # A whole hand
//!
//! Once a bet was translated, the tree's pot is not the table's any more. Carry
//! the size over, not the chips: `solver.pot_before(&path)?.amount(size)`, with
//! the size taken from the table's own `PotBefore`.

use serde::Serialize;

use crate::{
    cards::{card_to_string, combo_to_string},
    cfr::Solver,
    query::{ActionView, HandView, PathStep, PlayerView, Walk},
    tree::{Action, BetSize, Node, TreeConfig, KIND_ACTION, KIND_CHANCE, SENTINEL},
};

/// Sizes this close, over the pot with the bet in it, are the same size.
const SAME: f64 = 1e-9;
/// Amounts this close are the same bet, as in the tree.
const SAME_CHIPS: f64 = 1e-6;
/// Minimum share of incoming range pairs for a tree bet size to count as played
/// (clears F32 DCFR iteration-1 decay dust and aligns F32 with U16 storage).
const MIN_PLAYED: f64 = 1e-6;

/// How much of a bet of `x` goes to the smaller size when the tree has the
/// sizes `a` and `b` on either side of it (shares of the pot, `0 <= a < b`);
/// `b` gets the rest. 1 at `a`, 0 at `b`, and falling all the way between. A
/// bet outside the two goes to the near one whole.
pub fn pseudo_harmonic(a: f64, b: f64, x: f64) -> Result<f64, String> {
    if [a, b, x].iter().any(|s| !s.is_finite() || *s < 0.0) || a >= b {
        return Err(format!("no bet of {x} pots between {a} and {b}"));
    }
    if x <= a {
        return Ok(1.0);
    }
    if x >= b {
        return Ok(0.0);
    }
    // both factors are between 0 and 1: nothing here can overflow
    Ok((b - x) / (b - a) * ((1.0 + a) / (1.0 + x)))
}

/// The chips a bet or raise goes into.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PotBefore {
    /// In the middle before it, this street's bets included.
    pub pot: f64,
    /// What the bettor already has in on this street.
    pub mine: f64,
    /// What the other player has in on this street, the bet to raise. The
    /// same as `mine` when there is nothing to call.
    pub facing: f64,
}

impl PotBefore {
    pub fn after_call(&self) -> f64 {
        self.pot + self.facing - self.mine
    }

    /// The size of a bet or raise to `to` (the street total, as in
    /// `Action::Bet` and `Action::Raise`).
    pub fn size(&self, to: f64) -> f64 {
        (to - self.facing) / self.after_call()
    }

    /// The street total a size comes to: `size` the other way round.
    pub fn amount(&self, size: f64) -> f64 {
        self.facing + size * self.after_call()
    }

    fn validate(&self) -> Result<(), String> {
        let after = self.after_call();
        let chips = [self.pot, self.mine, self.facing, self.facing - self.mine];
        // the last digit of a sum of chips can be off: a 0 comes out as -1e-15
        let least = -SAME * self.pot;
        if self.pot > 0.0
            && after.is_finite()
            && after > 0.0
            && self.mine + self.facing <= self.pot * (1.0 + SAME)
            && chips.iter().all(|c| c.is_finite() && *c >= least)
        {
            return Ok(());
        }
        Err(format!("no bet can be measured here: {self:?}"))
    }
}

/// A bet read as one or two actions, by their place in the list it was read
/// against. `p_a` and `p_b` add up to 1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Translation {
    /// The action under the bet, and how much of the bet it takes.
    pub a: usize,
    pub p_a: f64,
    /// The one over it, and the rest. `a` again, with 0, when one action takes
    /// the whole bet.
    pub b: usize,
    pub p_b: f64,
}

impl Translation {
    fn whole(index: usize) -> Translation {
        Translation {
            a: index,
            p_a: 1.0,
            b: index,
            p_b: 0.0,
        }
    }

    /// The action that takes more of the bet (the smaller of equals), for a
    /// line that can follow only one. The two change places at a size of
    /// `(A + B + 2AB) / (A + B + 2)`, short of halfway. No way to play: one
    /// fixed choice gives a best reply as much as rounding does.
    pub fn likelier(&self) -> usize {
        if self.p_a >= self.p_b {
            self.a
        } else {
            self.b
        }
    }

    /// One of the two by lot, `u` being a random number from 0 up to 1.
    pub fn draw(&self, u: f64) -> usize {
        if u < self.p_a {
            self.a
        } else {
            self.b
        }
    }
}

/// Reads a bet or raise to `to` as the bets and raises in `actions` and nothing
/// else: under the smallest it is the smallest, over the largest the largest.
pub fn translate_bet(
    actions: &[Action],
    before: &PotBefore,
    to: f64,
) -> Result<Translation, String> {
    translate(actions, before, to, false)
}

/// The same with the check or call as a bet of 0: under the smallest size the
/// bet is part that size and part no bet.
pub fn translate_action(
    actions: &[Action],
    before: &PotBefore,
    to: f64,
) -> Result<Translation, String> {
    translate(actions, before, to, true)
}

/// The street total of a bet or raise.
fn raised_to(action: &Action) -> Option<f64> {
    match action {
        Action::Bet(to) | Action::Raise(to) => Some(*to),
        _ => None,
    }
}

/// Size of an action a bet can be read as; `None` for a fold, always.
fn size_of(action: &Action, before: &PotBefore) -> Option<f64> {
    match action {
        Action::Fold => None,
        other => Some(raised_to(other).map_or(0.0, |to| before.size(to))),
    }
}

fn translate(
    actions: &[Action],
    before: &PotBefore,
    to: f64,
    passive: bool,
) -> Result<Translation, String> {
    before.validate()?;
    let x = before.size(to);
    let same = SAME * (1.0 + x.abs());
    // a bet of 0 is the check or call itself
    if !x.is_finite() || x < -same || (!passive && x <= same) {
        return Err(format!("{to} is no bet or raise here"));
    }
    let has_valid_bet = actions.iter().any(|a| {
        a.is_aggressive() && size_of(a, before).is_some_and(|s| s.is_finite() && s > SAME)
    });
    if !has_valid_bet {
        return Err("a bet or raise the tree has no room for".to_string());
    }
    if x <= same {
        // to == before.facing (size 0): only matches an explicit Check/Call
        return actions
            .iter()
            .position(|a| matches!(a, Action::Check | Action::Call(_)))
            .map(Translation::whole)
            .ok_or_else(|| format!("{to} is no bet or raise here"));
    }
    let (mut under, mut over) = (None::<(usize, f64)>, None::<(usize, f64)>);
    for (i, action) in actions.iter().enumerate() {
        if !passive && !action.is_aggressive() {
            continue;
        }
        let Some(size) = size_of(action, before) else {
            continue;
        };
        if !size.is_finite() || (action.is_aggressive() && size <= SAME) {
            continue;
        }
        if (size - x).abs() <= same {
            return Ok(Translation::whole(i));
        }
        if size < x && under.is_none_or(|(_, s)| size > s) {
            under = Some((i, size));
        }
        if size > x && over.is_none_or(|(_, s)| size < s) {
            over = Some((i, size));
        }
    }
    match (under, over) {
        (Some((a, small)), Some((b, big))) => {
            let p_a = pseudo_harmonic(small, big, x)?;
            Ok(Translation {
                a,
                p_a,
                b,
                p_b: 1.0 - p_a,
            })
        }
        (Some((i, _)), None) | (None, Some((i, _))) => Ok(Translation::whole(i)),
        (None, None) => Err(format!("{to} cannot be read here")),
    }
}

/// The bet or raise nearest to `to` in chips, the smaller of equals: what plain
/// rounding takes.
pub fn nearest_bet(actions: &[Action], to: f64) -> Option<usize> {
    if !to.is_finite() {
        return None;
    }
    let mut best: Option<(usize, f64, f64)> = None;
    for (i, action) in actions.iter().enumerate() {
        if let Some(x) = raised_to(action).filter(|x| x.is_finite()) {
            let off = (x - to).abs();
            if best.is_none_or(|(_, bx, b)| off < b || (off == b && x < bx)) {
                best = Some((i, x, off));
            }
        }
    }
    best.map(|(i, _, _)| i)
}

/// A bet or raise of the table, read at one decision of the tree.
#[derive(Debug, Clone, Serialize)]
pub struct TranslatedAction {
    /// Who bets.
    pub player: u8,
    /// The street total in chips, all-in at most, and as a size.
    pub amount: f64,
    pub size: f64,
    /// The decision's actions the bet is read as.
    pub translation: Translation,
    /// The sizes of `a` and `b`. `size` is over both when the tree has no bet
    /// that big: the answer is then one to a smaller bet and calls too much.
    pub sizes: [f64; 2],
    /// How often the bettor's range takes `a` and `b`. Under `reasons::PLAYED`
    /// the tree's answer was hardly trained: `Solver::play_sometimes` and
    /// solving on trains it.
    pub freqs: [f64; 2],
    /// What `nearest_bet` takes.
    pub nearest: usize,
}

/// The answer to a bet the tree does not have (see the module notes).
#[derive(Debug, Clone, Serialize)]
pub struct TranslatedReply {
    pub bet: TranslatedAction,
    /// Who answers.
    pub player: u8,
    pub street: u8,
    pub board: Vec<String>,
    /// With the real bet in it.
    pub pot: f64,
    /// Fold, call, then the raises from small to large, in the amounts of the
    /// table. A raise only one of the two sizes is answered with is among them,
    /// at the same share of the pot.
    pub actions: Vec<ActionView>,
    /// How often the answering range takes each, by reach (0 for all when no
    /// hand of it gets here).
    pub freqs: Vec<f64>,
    /// The same with the bet rounded to the nearest size.
    pub nearest_freqs: Vec<f64>,
    /// Both players' hands, as in `NodeView::players`.
    pub players: [PlayerView; 2],
}

/// One of the sizes a bet is read as, and the tree behind it.
struct Side {
    index: usize,
    /// How much of the answer comes from here.
    p: f64,
    /// Its weight on the straight line through both sides.
    line: f64,
    /// Where the size leads.
    node: u32,
    /// The pot the answer there is given at.
    before: PotBefore,
    /// The answers there and where each leads.
    answers: Vec<(Action, u32)>,
    /// How often each hand gives them, one answer after the other.
    sigma: Vec<f32>,
    /// Its part of the bettor's range, and the pairs of hands that makes with
    /// the other player's.
    range: Vec<f32>,
    pairs: f64,
}

/// An answer at the table.
struct Answer {
    action: Action,
    /// Per side, the tree's answers that come to this one.
    from: [Vec<usize>; 2],
}

impl Answer {
    fn new(action: Action) -> Answer {
        Answer {
            action,
            from: Default::default(),
        }
    }

    /// The answer of side `s` that play goes on behind. For a raise the side
    /// does not have it is its raise nearest in size, or else its call. Only a
    /// fold can be missing, where nothing is bet.
    fn at(&self, s: usize, side: &Side, table: &PotBefore) -> Option<usize> {
        if let Some(&i) = self.from[s].last() {
            return Some(i);
        }
        let size = table.size(raised_to(&self.action)?);
        let off = |(i, (action, _)): (usize, &(Action, u32))| {
            Some((i, (side.before.size(raised_to(action)?) - size).abs()))
        };
        let raises = side.answers.iter().enumerate().filter_map(off);
        let nearest = raises.min_by(|a, b| a.1.total_cmp(&b.1));
        // with no raise there the call is the last answer
        Some(nearest.map_or(side.answers.len() - 1, |(i, _)| i))
    }
}

/// Takes EVs behind an answer from the pot it is given at in the tree to the
/// one at the table, for the player who gives it and the one who bet: each keeps
/// the share of the pot (`net` of rake), and a call costs what it costs there.
fn reprice(
    net: impl Fn(f64) -> f64,
    tree: &PotBefore,
    table: &PotBefore,
    answer: &Action,
) -> [impl Fn(f64) -> f64; 2] {
    let [(paid, was), (pays, is)] = [tree, table].map(|before| {
        let call = before.facing - before.mine;
        match answer {
            // the bettor has the pot, and what nobody called of the bet
            Action::Fold => (0.0, net(before.pot - call) + call),
            Action::Check | Action::Call(_) => (call, net(before.pot + call)),
            // what a raise wins and what it costs both grow with the pot
            Action::Bet(_) | Action::Raise(_) => (0.0, net(before.pot)),
        }
    });
    [(paid, pays), (0.0, 0.0)].map(|(paid, pays)| move |ev: f64| (ev + paid) * (is / was) - pays)
}

/// What the tree takes off a pot.
fn rake(config: &TreeConfig, pot: f64) -> f64 {
    let rake = config.rake_pct * pot;
    if config.rake_cap > 0.0 {
        rake.min(config.rake_cap)
    } else {
        rake
    }
}

/// How often a range takes an action its hands take `often`.
fn by_reach(reach: &[f32], often: impl Fn(usize) -> f64) -> f64 {
    let all: f64 = reach.iter().map(|&r| r as f64).sum();
    let takes = reach.iter().enumerate().map(|(i, &r)| r as f64 * often(i));
    if all > 1e-12 {
        takes.sum::<f64>() / all
    } else {
        0.0
    }
}

/// Lines the answers of both sides up as answers to the real bet. `table`: the
/// pot they are given at, `all_in` and `threshold` as in the tree's rules,
/// `raise_menu` the responder's raise rules (`sizing.raise`, plus `AllIn` when
/// `add_allin` is set).
fn line_up(
    sides: &[Side],
    table: &PotBefore,
    all_in: f64,
    threshold: f64,
    raise_menu: &[BetSize],
) -> Vec<Answer> {
    let mut fold = Answer::new(Action::Fold);
    let mut call = Answer::new(Action::Call(table.facing));
    let mut jam = Answer::new(Action::Raise(all_in));
    // Two bets are raised off one menu, so every side raise is matched back to
    // the BetSize rule(s) that produced it and evaluated at `table` identically
    // to `TreeBuilder::legal_actions` (preserving min-raise transitions,
    // threshold snaps, and PrevMult/PotPct crossings). Under the smallest bet,
    // Check's bets and the smallest bet's raises come off two different menus
    // and each keeps its share of the pot.
    let one_menu = sides
        .iter()
        .all(|side| side.before.facing > side.before.mine);
    let snap = |raw: f64, b: &PotBefore| -> f64 {
        let min_to = 2.0 * b.facing - b.mine;
        let to = raw.max(min_to);
        if to >= all_in - SAME_CHIPS || to >= threshold.min(1.0) * all_in - SAME_CHIPS {
            all_in
        } else {
            to
        }
    };
    let eval_rule = |rule: BetSize, b: &PotBefore| -> f64 {
        let raw = match rule {
            BetSize::PotPct(pct) => b.facing + pct / 100.0 * b.after_call(),
            BetSize::PrevMult(m) => b.facing * m,
            BetSize::AllIn => all_in,
        };
        snap(raw, b)
    };
    let mut raises: Vec<(f64, Answer)> = Vec::new();
    let mut add_raise = |s: usize, i: usize, to: f64| {
        if to >= all_in - SAME_CHIPS {
            jam.from[s].push(i);
            return;
        }
        let same = |(other, _): &(f64, Answer)| (other - to).abs() <= SAME_CHIPS;
        let at = raises.iter().position(same).unwrap_or_else(|| {
            raises.push((to, Answer::new(Action::Raise(to))));
            raises.len() - 1
        });
        raises[at].1.from[s].push(i);
    };
    for (s, side) in sides.iter().enumerate() {
        for (i, (action, _)) in side.answers.iter().enumerate() {
            match raised_to(action) {
                None if *action == Action::Fold => fold.from[s].push(i),
                None => call.from[s].push(i),
                Some(to_s) if one_menu => {
                    let mut targets: Vec<f64> = raise_menu
                        .iter()
                        .filter(|&&rule| (eval_rule(rule, &side.before) - to_s).abs() <= SAME_CHIPS)
                        .map(|&rule| eval_rule(rule, table))
                        .collect();
                    let target = if targets.is_empty() {
                        if to_s >= all_in - SAME_CHIPS {
                            all_in
                        } else {
                            snap(table.amount(side.before.size(to_s)), table)
                        }
                    } else if to_s >= all_in - SAME_CHIPS
                        && targets.iter().any(|&t| t >= all_in - SAME_CHIPS)
                    {
                        all_in
                    } else {
                        let size_s = side.before.size(to_s);
                        targets.sort_by(f64::total_cmp);
                        *targets
                            .iter()
                            .min_by(|&&a, &&b| {
                                (table.size(a) - size_s)
                                    .abs()
                                    .total_cmp(&(table.size(b) - size_s).abs())
                            })
                            .unwrap()
                    };
                    add_raise(s, i, target);
                }
                Some(to_s) => {
                    let target = if to_s >= all_in - SAME_CHIPS {
                        all_in
                    } else {
                        snap(table.amount(side.before.size(to_s)), table)
                    };
                    add_raise(s, i, target);
                }
            }
        }
    }
    raises.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, raise) in &mut raises {
        for from in &mut raise.from {
            from.sort_unstable();
        }
    }
    for from in &mut jam.from {
        from.sort_unstable();
    }
    if table.facing >= all_in - SAME_CHIPS {
        // nobody can raise an all-in: what raised the tree's bet calls it,
        // keeping the side's own Call last so `Answer::at` prices behind Call
        for (s, from) in jam.from.iter_mut().enumerate() {
            call.from[s].splice(0..0, from.drain(..));
        }
    }
    let raises = raises.into_iter().map(|(_, raise)| raise);
    let answers = [fold, call].into_iter().chain(raises).chain([jam]);
    let given = |a: &Answer| a.from.iter().any(|from| !from.is_empty());
    answers.filter(given).collect()
}

impl Solver {
    /// What the tree makes of a bet or raise to `amount` chips at the decision
    /// `path` leads to: the street total, as in `ActionView::amount`, and
    /// all-in when it is more than the stack. The check or call counts as a bet
    /// of 0 (`translate_action`). Whether the rules allow the amount, a raise
    /// under the smallest say, is not checked. Call `ensure_symmetric()` after
    /// solving, as for `node_view`.
    pub fn translated_action(
        &self,
        path: &[PathStep],
        amount: f64,
    ) -> Result<TranslatedAction, String> {
        let walk = self.walk_path(path)?;
        Ok(self.read_bet(&walk, amount)?.0)
    }

    /// The pot the next bet goes into at the decision `path` leads to.
    pub fn pot_before(&self, path: &[PathStep]) -> Result<PotBefore, String> {
        let walk = self.walk_path(path)?;
        self.pot_at(&self.spot.tree.nodes[walk.node_idx as usize])
    }

    fn pot_at(&self, node: &Node) -> Result<PotBefore, String> {
        if node.kind != KIND_ACTION {
            return Err("nobody can bet here".to_string());
        }
        let p = node.player as usize;
        // a call matches what the other player has in on the street; where
        // there is none nobody has bet on it yet
        let call = self.actions_at(node).iter().find_map(|a| match a {
            Action::Call(to) => Some(*to),
            _ => None,
        });
        let facing = call.unwrap_or(0.0);
        Ok(PotBefore {
            pot: node.put[0] + node.put[1],
            mine: facing - (node.put[1 - p] - node.put[p]),
            facing,
        })
    }

    /// The decision's actions.
    fn actions_at(&self, node: &Node) -> &[Action] {
        let first = node.actions_start as usize;
        &self.spot.tree.actions[first..first + node.num_children as usize]
    }

    /// `translated_action` after the walk, with the pot the bet goes into.
    fn read_bet(&self, walk: &Walk, amount: f64) -> Result<(TranslatedAction, PotBefore), String> {
        let node = &self.spot.tree.nodes[walk.node_idx as usize];
        let before = self.pot_at(node)?;
        if !(amount.is_finite() && amount > before.facing) {
            return Err(format!("{amount} is no bet or raise here"));
        }
        let actions = self.actions_at(node);
        let amount = amount.min(self.all_in_at(node, before.mine));
        let translation = translate_action(actions, &before, amount)?;
        let nearest = nearest_bet(actions, amount).ok_or("the tree has no bet here")?;
        if !actions[translation.b].is_aggressive() {
            // too small to tell from the check or call
            return Err(format!("{amount} is no bet or raise here"));
        }

        let reach = &walk.reach[node.player as usize];
        let sigma = self.average_strategy(walk.node_idx, node);
        let read_as = [translation.a, translation.b];
        let bet = TranslatedAction {
            player: node.player,
            amount,
            size: before.size(amount),
            translation,
            sizes: read_as.map(|a| size_of(&actions[a], &before).unwrap_or(0.0)),
            freqs: read_as.map(|a| by_reach(reach, |i| sigma[a * reach.len() + i] as f64)),
            nearest,
        };
        Ok((bet, before))
    }

    /// The street total that puts the player to act all-in, who has `mine` in
    /// on the street. The other player's is the same.
    fn all_in_at(&self, node: &Node, mine: f64) -> f64 {
        let config = &self.spot.tree.config;
        let spent = node.put[node.player as usize] - config.starting_pot / 2.0;
        mine + config.effective_stack - spent
    }

    /// The sizes `bet` is read as, with the bettor's hands behind each. Each
    /// counts as a whole range: how often the solve bets a size says nothing of
    /// how near the bet is to it. A size nobody bets leaves its part of the
    /// range to the other.
    fn sides(&self, walk: &Walk, bet: &TranslatedAction, before: &PotBefore) -> Vec<Side> {
        let node = &self.spot.tree.nodes[walk.node_idx as usize];
        let (p, q) = (node.player as usize, 1 - node.player as usize);
        let nh = self.spot.hands[p].len();
        let sigma = self.average_strategy(walk.node_idx, node);
        let Translation { a, p_a, b, p_b } = bet.translation;
        let read_as = if a == b {
            vec![(a, 1.0, 1.0)]
        } else {
            let line = (bet.size - bet.sizes[0]) / (bet.sizes[1] - bet.sizes[0]);
            vec![(a, p_a, 1.0 - line), (b, p_b, line)]
        };
        let mut sides: Vec<Side> = Vec::new();
        for (index, part, line) in read_as {
            let child = self.spot.tree.children[node.children_start as usize + index];
            let to = raised_to(&self.actions_at(node)[index]).unwrap_or(before.facing);
            let takes = walk.reach[p].iter().zip(&sigma[index * nh..]);
            let range: Vec<f32> = takes.map(|(r, s)| r * s).collect();
            let valid = self.valid_opp_sum(q, &range);
            let meets = walk.reach[q].iter().zip(&valid);
            let pairs = meets.map(|(&r, v)| r as f64 * v.max(0.0)).sum();
            let (answers, sigma) = self.answers_at(child, q);
            sides.push(Side {
                index,
                p: part,
                line,
                node: child,
                before: PotBefore {
                    pot: before.pot + to - before.mine,
                    mine: before.facing,
                    facing: to,
                },
                answers,
                sigma,
                range,
                pairs,
            });
        }
        // whole ranges in the bet's parts, and together as many pairs as the
        // two make on average. Compare against incoming bettor mass so unplayed
        // F32 DCFR decay dust is excluded (matching U16's quantization floor).
        let sum = |range: &[f32]| range.iter().map(|&r| r as f64).sum::<f64>();
        let betting = sum(&walk.reach[p]);
        let answering = sum(&walk.reach[q]);
        let is_bet = |s: &Side| -> bool {
            if answering > 0.0 {
                s.pairs > MIN_PLAYED * answering * betting
            } else {
                sum(&s.range) > MIN_PLAYED * betting
            }
        };
        let bets = || sides.iter().filter(|s| is_bet(s));
        let all: f64 = bets().map(|s| s.p).sum();
        if all > 0.0 {
            let weight_of = |s: &Side| {
                if answering > 0.0 {
                    s.pairs
                } else {
                    sum(&s.range)
                }
            };
            let mean: f64 = bets().map(|s| s.p / all * weight_of(s)).sum();
            for side in &mut sides {
                let w = weight_of(side);
                let scale = if is_bet(side) && w > 0.0 {
                    side.p / all * mean / w
                } else {
                    0.0
                };
                side.range
                    .iter_mut()
                    .for_each(|r| *r = (*r as f64 * scale) as f32);
            }
        } else {
            for side in &mut sides {
                side.range.fill(0.0);
            }
        }
        sides
    }

    /// True if no action node lies below `idx` (terminal or pure chance to
    /// showdown), without re-walking from the root.
    fn betting_over_at(&self, mut idx: u32) -> Result<bool, String> {
        let tree = &self.spot.tree;
        loop {
            let node = &tree.nodes[idx as usize];
            match node.kind {
                KIND_ACTION => return Ok(false),
                KIND_CHANCE => {
                    let kids = node.children_start as usize;
                    idx = *tree.children[kids..kids + 52]
                        .iter()
                        .find(|&&c| c != SENTINEL)
                        .ok_or("no card is left to deal")?;
                }
                _ => return Ok(true),
            }
        }
    }

    /// What player `q` can answer at `child`, where each answer leads, and how
    /// often each hand gives it.
    fn answers_at(&self, child: u32, q: usize) -> (Vec<(Action, u32)>, Vec<f32>) {
        let tree = &self.spot.tree;
        let node = &tree.nodes[child as usize];
        if node.kind != KIND_ACTION {
            // the check or call ended the street: with a bet of 0 that is a
            // call, which every hand makes
            let nh = self.spot.hands[q].len();
            return (vec![(Action::Call(0.0), child)], vec![1.0; nh]);
        }
        let first = node.children_start as usize;
        let answers = self.actions_at(node).iter().enumerate();
        (
            answers
                .map(|(i, a)| (*a, tree.children[first + i]))
                .collect(),
            self.average_strategy(child, node),
        )
    }

    /// The answer to a bet or raise to `amount` chips at the decision `path`
    /// leads to, whether the tree has that size or not (see the module notes
    /// and `translated_action`). With a size of the tree it is what `node_view`
    /// shows after it. Call `ensure_symmetric()` after solving, as for
    /// `node_view`.
    pub fn translated_node_view(
        &self,
        path: &[PathStep],
        amount: f64,
    ) -> Result<TranslatedReply, String> {
        let spot = &*self.spot;
        let walk = self.walk_path(path)?;
        let (bet, before) = self.read_bet(&walk, amount)?;
        let node = &spot.tree.nodes[walk.node_idx as usize];
        let (p, q) = (bet.player as usize, 1 - bet.player as usize);
        let nh = spot.hands[q].len();
        let reach_q = &walk.reach[q];

        let sides = self.sides(&walk, &bet, &before);
        let table = PotBefore {
            pot: before.pot + bet.amount - before.mine,
            mine: before.facing,
            facing: bet.amount,
        };
        let config = &spot.tree.config;
        let all_in = self.all_in_at(node, before.mine);
        let sizing_q = if q == 0 {
            &config.oop[node.street as usize]
        } else {
            &config.ip[node.street as usize]
        };
        let mut raise_menu = sizing_q.raise.clone();
        if config.add_allin {
            raise_menu.push(BetSize::AllIn);
        }
        let answers = line_up(&sides, &table, all_in, config.allin_threshold, &raise_menu);
        let na = answers.len();
        let net = |pot: f64| pot - rake(config, pot);
        let additive_side =
            config.icm.is_none() && (config.side_gains.is_some() || config.seven_deuce.is_some());

        // how often a hand gives an answer, by one side alone and by both
        let gives = |s: usize, answer: &Answer, h: usize| -> f64 {
            let from = answer.from[s].iter();
            from.map(|i| sides[s].sigma[i * nh + h] as f64).sum()
        };
        let mut mix = vec![0f32; na * nh];
        for (e, answer) in answers.iter().enumerate() {
            for h in 0..nh {
                let parts = (0..sides.len()).map(|s| sides[s].p * gives(s, answer, h));
                mix[e * nh + h] = parts.sum::<f64>() as f32;
            }
        }
        let freqs = (0..na)
            .map(|e| by_reach(reach_q, |h| mix[e * nh + h] as f64))
            .collect();
        let near = sides.iter().position(|side| side.index == bet.nearest);
        let near = near.unwrap_or(0);
        let nearest_freqs = answers
            .iter()
            .map(|answer| by_reach(reach_q, |h| gives(near, answer, h)))
            .collect();

        let mut range = vec![0f32; spot.hands[p].len()];
        for side in &sides {
            range.iter_mut().zip(&side.range).for_each(|(r, s)| *r += s);
        }
        let valid_q = self.valid_opp_sum(q, &range);
        let valid_p = self.valid_opp_sum(p, reach_q);
        let mut evs: Vec<Vec<Option<f32>>> = vec![vec![None; na]; nh];
        let (mut ev_q, mut ev_p) = (vec![0f64; nh], vec![0f64; range.len()]);
        for (e, answer) in answers.iter().enumerate() {
            let gives = &mix[e * nh..(e + 1) * nh];
            let reach: Vec<f32> = reach_q.iter().zip(gives).map(|(r, g)| r * g).collect();
            let meets = self.valid_opp_sum(p, &reach);
            let next: Vec<(&Side, usize)> = (sides.iter().enumerate())
                .filter_map(|(s, side)| Some((side, answer.at(s, side, &table)?)))
                .collect();
            let mut over = true;
            for (side, at) in &next {
                over &= self.betting_over_at(side.answers[*at].1)?;
            }
            // With the betting over both sides are asked about the whole range,
            // and in chips they say the same. Tournament ICM payouts are no
            // share of a pot: they are taken along the straight line instead.
            // Additive side games (`side_gains`, `seven_deuce`) keep their
            // fixed prize term untouched while shifting only the chip pot.
            let both = over && next.len() == 2;
            let on_line = both && config.icm.is_some();
            let side_call =
                over && additive_side && matches!(answer.action, Action::Check | Action::Call(_));
            let eq_q_side = side_call.then(|| self.equity(q, &range, walk.dealt));
            let eq_p_side = side_call.then(|| self.equity(p, &reach, walk.dealt));
            let mut worth = vec![0f64; nh];
            let mut priced_h = vec![false; nh];
            for (side, at) in next {
                let child = side.answers[at].1;
                let part = if both { side.line } else { 1.0 };
                let price = if on_line { &side.before } else { &table };
                let [priced_q, priced_p] = reprice(net, &side.before, price, &answer.action);
                let tree_call = side.before.facing - side.before.mine;
                let table_call = table.facing - table.mine;
                let fold_delta = (net(table.pot - table_call) + table_call)
                    - (net(side.before.pot - tree_call) + tree_call);
                let call_pot_delta = net(table.pot + table_call) - net(side.before.pot + tree_call);
                let call_cost_delta = table_call - tree_call;
                let against = if over { &range } else { &side.range };
                let valid = self.valid_opp_sum(q, against);
                let cfv = self.traverse_avg(child, q, against, walk.dealt);
                let ev = self.display_ev(side.node, q, against);
                for h in (0..nh).filter(|&h| valid[h] > 1e-9 && valid_q[h] > 1e-9) {
                    let raw = ev(cfv[h], h, valid[h]);
                    let adj = if additive_side && answer.action == Action::Fold {
                        raw
                    } else if let Some(eq_q) = &eq_q_side {
                        raw + eq_q[h] as f64 * call_pot_delta - call_cost_delta
                    } else {
                        priced_q(raw)
                    };
                    worth[h] += part * adj * (valid[h] / valid_q[h]);
                    priced_h[h] = true;
                }
                let cfv = self.traverse_avg(child, p, &reach, walk.dealt);
                let ev = self.display_ev(side.node, p, &reach);
                for g in (0..range.len()).filter(|&g| meets[g] > 1e-9) {
                    // how much of the hand makes this side's bet
                    let of_hand = if over {
                        1.0
                    } else if range[g] > 0.0 {
                        side.range[g] as f64 / range[g] as f64
                    } else {
                        side.p
                    };
                    let raw = ev(cfv[g], g, meets[g]);
                    let adj = if additive_side && answer.action == Action::Fold {
                        raw + fold_delta
                    } else if let Some(eq_p) = &eq_p_side {
                        raw + eq_p[g] as f64 * call_pot_delta
                    } else {
                        priced_p(raw)
                    };
                    ev_p[g] += part * of_hand * meets[g] * adj;
                }
            }
            for h in (0..nh).filter(|&h| valid_q[h] > 1e-9 && priced_h[h]) {
                evs[h][e] = Some(worth[h] as f32);
                ev_q[h] += gives[h] as f64 * worth[h];
            }
        }
        for (ev, valid) in ev_p.iter_mut().zip(&valid_p) {
            *ev /= valid.max(1e-9);
        }

        let hands = |who: usize, reach: &[f32], valid: &[f64], ev: &[f64], opp: &[f32]| {
            let eq = self.equity(who, opp, walk.dealt);
            let view = |(i, h): (usize, &crate::game::HandInfo)| HandView {
                combo: combo_to_string(h.c1, h.c2),
                c1: h.c1,
                c2: h.c2,
                weight: h.weight,
                reach: reach[i],
                valid: valid[i] as f32,
                eq: (!eq[i].is_nan()).then_some(eq[i]),
                ev: (valid[i] > 1e-9).then_some(ev[i] as f32),
                strategy: (who == q).then(|| (0..na).map(|e| mix[e * nh + i]).collect()),
                evs: (who == q).then(|| evs[i].clone()),
            };
            PlayerView {
                hands: spot.hands[who].iter().enumerate().map(view).collect(),
            }
        };
        let bettor = hands(p, &range, &valid_p, &ev_p, reach_q);
        let answerer = hands(q, reach_q, &valid_q, &ev_q, &range);
        let players = if p == 0 {
            [bettor, answerer]
        } else {
            [answerer, bettor]
        };

        let mut board: Vec<String> = spot.board.iter().map(|&c| card_to_string(c)).collect();
        let dealt = &walk.dealt.cards[..walk.dealt.len as usize];
        board.extend(dealt.iter().map(|&c| card_to_string(c)));
        let actions = answers
            .iter()
            .map(|answer| {
                let (kind, amount) = match answer.action {
                    Action::Fold => ("fold", 0.0),
                    Action::Check | Action::Call(_) => ("call", bet.amount),
                    Action::Bet(to) | Action::Raise(to) => ("raise", to),
                };
                ActionView {
                    label: answer
                        .action
                        .label(table.pot, amount >= all_in - SAME_CHIPS),
                    kind: kind.to_string(),
                    amount,
                }
            })
            .collect();
        Ok(TranslatedReply {
            player: q as u8,
            street: node.street,
            board,
            pot: table.pot,
            actions,
            freqs,
            nearest_freqs,
            players,
            bet,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{
        tree::{parse_sizes, StreetSizing},
        Spot, SpotConfig,
    };

    /// Pairs of neighbouring sizes, a check among them, close and far apart.
    const PAIRS: [(f64, f64); 9] = [
        (0.0, 0.25),
        (0.0, 1.0),
        (0.25, 1.0),
        (0.33, 1.0),
        (0.5, 0.75),
        (0.75, 0.750001),
        (1.0, 2.5),
        (2.0, 40.0),
        (0.0, 1e9),
    ];
    const STEPS: usize = 200;

    /// `STEPS + 1` sizes from `a` to `b`, both of them exactly.
    fn sizes_between(a: f64, b: f64) -> Vec<f64> {
        let at = |i: usize| a + (b - a) * i as f64 / STEPS as f64;
        let mut sizes: Vec<f64> = (0..STEPS).map(at).collect();
        sizes.push(b);
        sizes
    }

    fn bet(pot: f64) -> PotBefore {
        PotBefore {
            pot,
            mine: 0.0,
            facing: 0.0,
        }
    }

    /// Check, then bets of these shares of a pot of 100.
    fn menu(shares: &[f64]) -> Vec<Action> {
        let bets = shares.iter().map(|s| Action::Bet(s * 100.0));
        std::iter::once(Action::Check).chain(bets).collect()
    }

    #[test]
    fn a_size_of_the_tree_keeps_the_whole_bet_and_between_two_it_moves_over() {
        for (a, b) in PAIRS {
            let f = |x| pseudo_harmonic(a, b, x).unwrap();
            assert_eq!((f(a), f(b)), (1.0, 0.0), "{a} {b}");
            // outside the two the near one has it
            assert_eq!((f(a / 2.0), f(b * 2.0)), (1.0, 0.0), "{a} {b}");
            let weights: Vec<f64> = sizes_between(a, b).into_iter().map(f).collect();
            assert!(weights.iter().all(|w| (0.0..=1.0).contains(w)), "{a} {b}");
            assert!(weights.windows(2).all(|w| w[1] < w[0]), "{a} {b}");
        }
    }

    #[test]
    fn the_weights_are_the_closed_form() {
        let f = |a, b, x| pseudo_harmonic(a, b, x).unwrap();
        let near = |got: f64, want: f64| assert!((got - want).abs() < 1e-15, "{got} {want}");
        // half a pot between a check and a pot: a third is check, two thirds
        // are the pot (by straight distance it would be half and half)
        near(f(0.0, 1.0, 0.5), 1.0 / 3.0);
        near(f(0.25, 1.0, 0.5), 5.0 / 9.0);
        near(f(0.33, 1.0, 0.65), 0.35 * 1.33 / (0.67 * 1.65));
        for (a, b) in PAIRS {
            // where the two change places, always short of halfway
            let even = (a + b + 2.0 * a * b) / (a + b + 2.0);
            assert!((f(a, b, even) - 0.5).abs() < 1e-6, "{a} {b}");
            assert!(even < (a + b) / 2.0, "{a} {b}");
        }
    }

    /// What the mapping is for: as much of the range goes on against `x` as a
    /// bluff of `x` needs to earn nothing, `1 / (1 + x)`. Against two thirds of
    /// the pot that is 60%; rounded to a third it is 75%, and to the pot 50%.
    #[test]
    fn a_bluff_of_any_size_earns_nothing() {
        let stays = |s: f64| 1.0 / (1.0 + s);
        for (a, b) in PAIRS {
            for x in sizes_between(a, b) {
                let p = pseudo_harmonic(a, b, x).unwrap();
                let mixed = p * stays(a) + (1.0 - p) * stays(b);
                assert!((mixed - stays(x)).abs() < 1e-12, "{a} {b} {x}");
            }
        }
    }

    /// Every bet and raise a tree offers measures as the share its menu says and
    /// reads as itself: first bets and raises, on two streets, in pots whose
    /// chips do not add up evenly.
    #[test]
    fn sizes_are_measured_as_the_tree_makes_them() {
        let street = StreetSizing {
            bet: parse_sizes("33 100").unwrap(),
            raise: parse_sizes("50 120").unwrap(),
            donk: parse_sizes("33 100").unwrap(),
        };
        let sizing = || [street.clone(), street.clone(), street.clone()];
        for pot in [5.5, 7.0, 20.0] {
            let spot = Spot::new(SpotConfig {
                board: "Kh9s4c7d".into(),
                range_oop: "AA".into(),
                range_ip: "QQ".into(),
                tree: TreeConfig {
                    starting_pot: pot,
                    effective_stack: 1e5,
                    oop: sizing(),
                    ip: sizing(),
                    max_raises: 2,
                    ..Default::default()
                },
            });
            let solver = Solver::new(Arc::new(spot.unwrap()));
            let (mut bets, mut raises) = (0, 0);
            let nodes = solver.spot.tree.nodes.iter();
            for node in nodes.filter(|n| n.kind == KIND_ACTION) {
                let before = solver.pot_at(node).unwrap();
                let (menu, count) = if before.facing > 0.0 {
                    ([0.5, 1.2], &mut raises)
                } else {
                    ([0.33, 1.0], &mut bets)
                };
                let actions = solver.actions_at(node);
                let offered = actions.iter().enumerate();
                let offered = offered.filter(|(_, a)| a.is_aggressive());
                for ((i, action), share) in offered.zip(menu) {
                    let size = size_of(action, &before).unwrap();
                    assert!((size - share).abs() < 1e-9, "{action:?} at {before:?}");
                    let read = translate_action(actions, &before, before.amount(share));
                    assert_eq!(read, Ok(Translation::whole(i)), "at {before:?}");
                    *count += 1;
                }
            }
            assert!(bets > 1000 && raises > 1000, "{bets} bets, {raises} raises");
        }
    }

    /// A raise reads the same in any unit, and measured over the pot before the
    /// call as over the pot after it.
    #[test]
    fn a_raise_reads_the_same_however_it_is_measured() {
        let facing = PotBefore {
            pot: 150.0,
            mine: 0.0,
            facing: 50.0,
        };
        let actions = [
            Action::Fold,
            Action::Call(50.0),
            Action::Raise(150.0),
            Action::Raise(450.0),
        ];
        // the pot after the call is 200: to 150 is half of it, to 450 twice it
        assert_eq!([150.0, 450.0].map(|to| facing.size(to)), [0.5, 2.0]);
        let raised = translate_action(&actions, &facing, 250.0).unwrap();
        assert_eq!((raised.a, raised.b), (2, 3));
        assert!((raised.p_a - pseudo_harmonic(0.5, 2.0, 1.0).unwrap()).abs() < 1e-15);
        // what the raiser puts in over the pot before the call
        let put_in = |to: f64| to / 150.0;
        let over_pot = pseudo_harmonic(put_in(150.0), put_in(450.0), put_in(250.0)).unwrap();
        assert!((raised.p_a - over_pot).abs() < 1e-15);
        for unit in [1e-6, 0.01, 3.7, 1e12] {
            let small = PotBefore {
                pot: 150.0 * unit,
                mine: 0.0,
                facing: 50.0 * unit,
            };
            let actions = actions.map(|a| match a {
                Action::Call(to) => Action::Call(to * unit),
                Action::Raise(to) => Action::Raise(to * unit),
                other => other,
            });
            let same = translate_action(&actions, &small, 250.0 * unit).unwrap();
            assert_eq!((same.a, same.b), (2, 3));
            assert!((same.p_a - raised.p_a).abs() < 1e-12, "{unit}");
        }
    }

    #[test]
    fn under_the_smallest_size_a_check_or_call_counts_only_when_asked_for() {
        let actions = menu(&[0.33, 1.0]);
        let whole = |i| Ok(Translation::whole(i));
        // 10% of the pot: bets only, or partly no bet
        assert_eq!(translate_bet(&actions, &bet(100.0), 10.0), whole(1));
        let small = translate_action(&actions, &bet(100.0), 10.0).unwrap();
        assert_eq!((small.a, small.b), (0, 1));
        assert!((small.p_a - 0.23 / (0.33 * 1.1)).abs() < 1e-12);
        // over the largest it is the largest either way
        for read in [translate_bet, translate_action] {
            for to in [100.0, 101.0, 1e9] {
                assert_eq!(read(&actions, &bet(100.0), to), whole(2));
            }
            assert_eq!(read(&actions, &bet(100.0), 33.0), whole(1));
        }
        // a small raise is partly a call and never a fold
        let raise = [Action::Fold, Action::Call(50.0), Action::Raise(200.0)];
        let facing = PotBefore {
            pot: 150.0,
            mine: 0.0,
            facing: 50.0,
        };
        let small = translate_action(&raise, &facing, 100.0).unwrap();
        assert_eq!((small.a, small.b), (1, 2));
        assert_eq!(translate_bet(&raise, &facing, 100.0), whole(2));
    }

    #[test]
    fn what_is_no_bet_is_refused() {
        let actions = menu(&[0.5]);
        for read in [translate_bet, translate_action] {
            for to in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
                assert!(read(&actions, &bet(100.0), to).is_err(), "{to}");
            }
            for pot in [0.0, -5.0, f64::NAN, f64::INFINITY] {
                assert!(read(&actions, &bet(pot), 50.0).is_err(), "{pot}");
            }
            // no bet on the menu: a raise is not a call there
            let closed = [Action::Fold, Action::Call(50.0)];
            assert!(read(&closed, &bet(100.0), 80.0).is_err());
            assert!(read(&[], &bet(100.0), 80.0).is_err());
        }
        // a bet of 0 is the check, and no bet
        let check = translate_action(&actions, &bet(100.0), 0.0);
        assert_eq!(check, Ok(Translation::whole(0)));
        assert!(translate_bet(&actions, &bet(100.0), 0.0).is_err());
        // without a Check/Call in the slice, a bet of 0 is rejected (never mapped to Bet)
        assert!(translate_action(&[Action::Bet(50.0)], &bet(100.0), 0.0).is_err());
        // impossible PotBefore (overflow or mine + facing > pot) is rejected
        let overflow = PotBefore {
            pot: 1e308,
            mine: 0.0,
            facing: 1e308,
        };
        assert!(translate_action(&actions, &overflow, 1e308).is_err());
        let impossible = PotBefore {
            pot: 100.0,
            mine: 60.0,
            facing: 60.0,
        };
        assert!(translate_action(&actions, &impossible, 80.0).is_err());
        // malformed aggressive action with to <= facing is skipped
        assert!(translate_action(&[Action::Bet(0.0)], &bet(100.0), 25.0).is_err());
        for (a, b, x) in [
            (0.5, 0.5, 0.5),
            (1.0, 0.5, 0.7),
            (-0.1, 0.5, 0.2),
            (0.0, f64::INFINITY, 1.0),
            (0.0, 1.0, f64::NAN),
        ] {
            assert!(pseudo_harmonic(a, b, x).is_err(), "{a} {b} {x}");
        }
    }

    /// Menus, pots and bets of every scale: two neighbouring sizes, weights
    /// that add up, and never a fold.
    #[test]
    fn any_bet_goes_to_its_neighbours_and_never_to_a_fold() {
        // a small generator, the same numbers every time
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        for round in 0..20_000 {
            let pot = 10f64.powf(random() * 18.0 - 9.0);
            let faces = random() < 0.5;
            let before = PotBefore {
                pot,
                mine: 0.0,
                facing: if faces { pot * random() } else { 0.0 },
            };
            let mut sizes: Vec<f64> = (0..1 + (random() * 5.0) as usize)
                .map(|_| 10f64.powf(random() * 4.0 - 2.0))
                .collect();
            sizes.sort_by(f64::total_cmp);
            let mut actions = if faces {
                vec![Action::Fold, Action::Call(before.facing)]
            } else {
                vec![Action::Check]
            };
            let passive = actions.len() - 1;
            actions.extend(sizes.iter().map(|&s| match faces {
                true => Action::Raise(before.amount(s)),
                false => Action::Bet(before.amount(s)),
            }));
            let x = 10f64.powf(random() * 6.0 - 3.0);
            let to = before.amount(x);
            for (read, lowest) in [
                (translate_action as fn(&_, &_, _) -> _, passive),
                (translate_bet, passive + 1),
            ] {
                let t: Translation = read(&actions[..], &before, to).unwrap();
                let at = format!("round {round}: {t:?} of {actions:?} for {to}");
                assert!((0.0..=1.0).contains(&t.p_a) && t.p_b >= 0.0, "{at}");
                assert!((t.p_a + t.p_b - 1.0).abs() < 1e-12, "{at}");
                assert!(t.a >= lowest && t.b >= lowest, "{at}");
                assert!(t.b == t.a || t.b == t.a + 1, "{at}");
                if t.a != t.b {
                    let size = |i: usize| size_of(&actions[i], &before).unwrap();
                    assert!(size(t.a) < x && x < size(t.b), "{at}");
                }
                assert!([t.a, t.b].contains(&t.likelier()), "{at}");
            }
        }
    }

    #[test]
    fn one_action_at_a_time() {
        let actions = menu(&[0.33, 1.0]);
        // two thirds of the pot is nearer to a third in chips, and more of it
        // is read as the pot
        let t = translate_action(&actions, &bet(100.0), 65.0).unwrap();
        assert_eq!((nearest_bet(&actions, 65.0), t.likelier()), (Some(1), 2));
        assert_eq!(
            nearest_bet(&actions, 66.5),
            Some(1),
            "the smaller of equals"
        );
        assert_eq!(nearest_bet(&actions, 10.0), Some(1), "never a check");
        assert_eq!(nearest_bet(&[Action::Fold, Action::Call(5.0)], 9.0), None);
        // non-finite targets return None; unsorted slices break ties to smaller amount
        assert_eq!(nearest_bet(&actions, f64::NAN), None);
        assert_eq!(nearest_bet(&actions, f64::INFINITY), None);
        assert_eq!(nearest_bet(&actions, f64::NEG_INFINITY), None);
        assert_eq!(
            nearest_bet(&[Action::Bet(100.0), Action::Bet(50.0)], 75.0),
            Some(1),
            "unsorted tie goes to smaller amount"
        );
        // the lot falls as often as the weights say
        let n = 10_000;
        let drawn = (0..n).filter(|i| t.draw(*i as f64 / n as f64) == t.a);
        assert!((drawn.count() as f64 / n as f64 - t.p_a).abs() <= 1.0 / n as f64);
        let whole = Translation::whole(2);
        assert_eq!([0.0, 0.5, 0.999].map(|u| whole.draw(u)), [2; 3]);
    }
}
