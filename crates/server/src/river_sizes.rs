//! SIZES in an opened hand of My Hands: what each bet size would have earned
//! the user's cards on the river, what the other player folds and calls with
//! against it, and what it earns their whole range.
//!
//! The check itself prices only the sizes on its menu, usually one a street,
//! so it cannot say whether another size would have done better. The river is
//! small enough to ask again: with the ranges the check's solve brings to
//! the user's decision, the river alone solves in hundredths of a second.
//!
//! - It starts AT THE DECISION. When the other player has checked, the range
//!   is the one that checked, and they have no river bet in this tree: from
//!   the start of the river their checking range would move with the user's
//!   sizes, and the values of two sizes could not be compared.
//! - Each size is solved ON ITS OWN, as the one size of the user's range.
//!   With all sizes in one solve the range hardly makes some of them, and
//!   nobody is trained on the reply to a bet that is hardly made.
//! - A size the range hardly makes even then (`rare`) keeps the price of that
//!   solve. Making every hand bet it half the time (`Solver::play_sometimes`,
//!   how the check prices the user's own rare action) is wrong here: the
//!   other player calls a range full of air, and all-in for ten times the pot
//!   earned a straight 30 bb more than any bet a player could really make. As
//!   solved nobody gains by a size the range leaves out, or it would not.
//! - One more solve has every size. It says which hands like which size, and
//!   what a check is worth to someone who may bet any of them. A bet's value
//!   is that plus what the bet earns more than a check IN ITS OWN solve: for
//!   a user who acts first a check is worth something else in each of them.
//!
//! A flop that three players saw is compared in the same way once two of them
//! are left on the river (`two_left` in hands_three.rs). With all three in
//! there is no comparison.
//!
//! Always on the processor, also in a check that uses the graphics card only:
//! a river is done before a card would have started.

use std::collections::BTreeMap;

use solver::{
    query::{ActionView, NodeView},
    reasons::PLAYED,
    tree::BetSize,
};

use super::{
    hands::{chart_cell, kind_of, range_freqs, same_combo, share_bp},
    *,
};

/// The sizes that are compared, in percent of the pot; all-in comes on top.
const MENU: [f64; 5] = [25.0, 50.0, 75.0, 100.0, 150.0];
/// A size over this share of the stack is as good as all-in: left out, unless
/// it is the user's own.
const NEARLY_ALL: f64 = 0.85;
/// From this share of the stack on the user's own bet IS the all-in.
const ALL_IN: f64 = 0.97;
/// The user's own size takes the place of a menu size no further from it than
/// this (as a ratio), else it gets a column of its own.
const NEAR: f64 = 1.42;
/// Accuracy of a river, % of the pot, and the most rounds it gets. Two sizes
/// are often within half a percent of the pot of each other.
const TARGET: f64 = 0.02;
const ROUNDS: u32 = 3000;
/// The weight a hand keeps that the solve never brings to the decision, beside
/// the range's fullest hand: enough to be in the list, too little to matter.
const FAINT: f32 = 1e-4;
/// What a player can do about a bet: the river's own raises, whatever the
/// check's menu had.
const RAISES: [BetSize; 2] = [BetSize::PotPct(60.0), BetSize::AllIn];

/// One size the user could bet.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Size {
    /// In bb.
    to: f64,
    all_in: bool,
    /// The size the user did bet.
    own: bool,
}

/// The sizes to compare, smallest first: the menu's with room under the
/// stack, all-in, and the user's own (`bet`, bb).
fn sizes_for(pot: f64, stack: f64, bet: Option<f64>) -> Vec<Size> {
    let mut out: Vec<Size> = MENU
        .iter()
        .map(|pct| pct / 100.0 * pot)
        .filter(|to| *to < NEARLY_ALL * stack)
        .map(|to| Size {
            to,
            all_in: false,
            own: false,
        })
        .collect();
    let jam = bet.is_some_and(|to| to >= ALL_IN * stack);
    if let Some(to) = bet.filter(|to| !jam && *to > 0.0) {
        let own = Size {
            to,
            all_in: false,
            own: true,
        };
        let far = |s: &Size| (s.to / to).ln().abs();
        match out.iter_mut().min_by(|a, b| far(a).total_cmp(&far(b))) {
            Some(near) if far(near) <= NEAR.ln() => *near = own,
            _ => out.push(own),
        }
        out.sort_by(|a, b| a.to.total_cmp(&b.to));
    }
    out.push(Size {
        to: stack,
        all_in: true,
        own: jam,
    });
    out
}

/// The river from the user's decision on.
struct River<'a> {
    /// The check's spot taken up there: the pot, the stacks and the two ranges
    /// of the decision, rake, payouts and side games as they were.
    spot: SpotConfig,
    who: usize,
    want: (u8, u8),
    stop: &'a AtomicBool,
}

/// Hands with their weights as a range's text, the fullest hand 1. `keep`:
/// hands that are in it even where the solve has them nowhere.
pub(crate) fn range_text(hands: &[(u8, u8, f32)], keep: &[(u8, u8)]) -> String {
    let most = hands.iter().fold(0f32, |m, h| m.max(h.2));
    let kept = |c1, c2| keep.iter().any(|want| same_combo((c1, c2), *want));
    let missing = keep
        .iter()
        .filter(|want| !hands.iter().any(|h| same_combo((h.0, h.1), **want)));
    hands
        .iter()
        .copied()
        .chain(missing.map(|&(c1, c2)| (c1, c2, 0.0)))
        .filter_map(|(c1, c2, reach)| {
            let mut w = if most > 0.0 { reach / most } else { 0.0 };
            if kept(c1, c2) {
                w = w.max(FAINT);
            }
            // a millionth of the fullest hand is nobody's range any more
            (w >= 1e-6).then(|| format!("{}:{w:.7}", solver::cards::combo_to_string(c1, c2)))
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// What a player brings to a decision: their hands, each with its reach.
pub(crate) type Reach = Vec<(u8, u8, f32)>;

pub(crate) fn reach_of(view: &NodeView, p: usize) -> Reach {
    let hands = view.players[p].hands.iter();
    hands.map(|h| (h.c1, h.c2, h.reach)).collect()
}

/// `base` taken up where a later street starts: its board, the pot there, and
/// the ranges that come to it (texts). The bet sizes of each street stay.
pub(crate) fn spot_from(
    base: &SpotConfig,
    board: &str,
    pot: f64,
    ranges: [String; 2],
) -> SpotConfig {
    let mut cfg = base.clone();
    let tree = &mut cfg.tree;
    // what each player has put in since `base` starts
    let since = (pot - tree.starting_pot) / 2.0;
    if let Some(icm) = &mut tree.icm {
        let behind = icm.behind_for(2, tree.effective_stack);
        icm.behind = Some(behind.iter().map(|b| b - since).collect());
    }
    tree.starting_pot = pot;
    tree.effective_stack -= since;
    cfg.board = board.to_string();
    [cfg.range_oop, cfg.range_ip] = ranges;
    cfg
}

/// What a solve of the river with some sizes says at the decision.
struct Solved {
    solver: Solver,
    view: NodeView,
    freqs: Vec<f64>,
}

impl River<'_> {
    /// The line from the river's start to the decision: the other player's
    /// check when they act first.
    fn root(&self) -> Vec<PathStep> {
        match self.who {
            0 => Vec::new(),
            _ => vec![PathStep::Action { index: 0 }],
        }
    }

    fn config(&self, sizes: &[Size]) -> SpotConfig {
        let mut cfg = self.spot.clone();
        let tree = &mut cfg.tree;
        let bets = sizes.iter().map(|s| match s.all_in {
            true => BetSize::AllIn,
            false => BetSize::PotPct(s.to / tree.starting_pot * 100.0),
        });
        let mine = StreetSizing {
            bet: bets.collect(),
            raise: RAISES.to_vec(),
            donk: Vec::new(),
        };
        let theirs = StreetSizing {
            // behind the user they may bet once checked to, as in the check
            bet: match self.who {
                0 => std::mem::take(&mut tree.ip[2].bet),
                _ => Vec::new(),
            },
            raise: RAISES.to_vec(),
            donk: Vec::new(),
        };
        // every size as it is: `sizes_for` left out what is all but all-in
        tree.allin_threshold = 1.0;
        tree.add_allin = false;
        let (oop, ip) = match self.who {
            0 => (mine, theirs),
            _ => (theirs, mine),
        };
        tree.oop[2] = oop;
        tree.ip[2] = ip;
        cfg
    }

    /// The river with these sizes, solved to `TARGET`. `None`: STOP arrived.
    fn solve(&self, sizes: &[Size]) -> Result<Option<Solved>, String> {
        let spot = Spot::new_with_limit(self.config(sizes), None)?;
        let mut solver = Solver::with_storage(Arc::new(spot), Storage::F32);
        let (_, pct, _) = report_solve_cpu(&mut solver, ROUNDS, TARGET, self.stop, &|_, _| {});
        if pct < 0.0 {
            return Ok(None);
        }
        solver.ensure_symmetric();
        let view = solver.node_view(&self.root())?;
        if view.actions.len() != sizes.len() + 1 {
            return Err("the river's tree has other sizes than asked for".into());
        }
        let freqs = range_freqs(&view);
        Ok(Some(Solved {
            solver,
            view,
            freqs,
        }))
    }

    /// What each action is worth to the user's cards.
    fn worth(&self, solver: &Solver) -> Result<Vec<f64>, String> {
        solver
            .exploit_view(&self.root(), self.who)?
            .hands
            .iter()
            .find(|h| same_combo((h.c1, h.c2), self.want))
            .and_then(|h| h.evs.as_ref())
            .and_then(|evs| evs.iter().map(|ev| ev.map(f64::from)).collect())
            .ok_or_else(|| "the other player has no hand left".into())
    }
}

/// Fold, call and raise out of a list with one number per reply.
fn three(actions: &[ActionView], shares: impl Fn(usize) -> f64) -> [f64; 3] {
    let mut out = [0f64; 3];
    for (n, a) in actions.iter().enumerate() {
        let k = match a.kind.as_str() {
            "fold" => 0,
            "call" => 1,
            _ => 2,
        };
        out[k] += shares(n);
    }
    out
}

/// Thousandths, as whole numbers.
fn milli(x: f64) -> i64 {
    (x * 1e3).round() as i64
}

/// Weighted sums per kind of hand or chart cell, one list of shares each.
type Tally = BTreeMap<u16, (f64, Vec<f64>)>;

fn add(tally: &mut Tally, key: u16, w: f64, shares: impl Iterator<Item = f64>, n: usize) {
    let (all, sums) = tally.entry(key).or_insert_with(|| (0.0, vec![0.0; n]));
    *all += w;
    for (sum, x) in sums.iter_mut().zip(shares) {
        *sum += w * x;
    }
}

/// `[key, share of the range in hundredths of a percent, then each number as
/// thousandths of the key's hands, ...]`, one after the other; what is under
/// a hundredth of a percent is left out.
fn flat(tally: &Tally) -> Vec<i64> {
    let all: f64 = tally.values().map(|(w, _)| w).sum();
    tally
        .iter()
        .filter(|(_, (w, _))| share_bp(w / all) > 0)
        .flat_map(|(&key, (w, sums))| {
            [key as i64, share_bp(w / all)]
                .into_iter()
                .chain(sums.iter().map(move |s| milli(s / w)))
        })
        .collect()
}

/// The user's river decision with every size compared:
///
/// - `pot`, `stack`: at the decision, bb
/// - `you`: the action the user took, 0 a check, else 1 + its place in `rows`
/// - `check`: what a check is worth to their cards
/// - `rows`, smallest size first: `{to, allin, rare, ev, range, does}`: the
///   bet in bb, what it is worth to their cards, what their whole range makes
///   when this is its one size, how much of the other player's range (as the
///   user's cards meet it) folds, calls and raises, and `rare` for a size the
///   range hardly makes even then
/// - `kinds`: what the other player's kinds of hand (`kind_of`) do, `[kind,
///   share, then fold and call per size (the rest raises), ...]`
/// - `cells`, `own`: which of the user's hands like which size, by chart cell
///   and by kind of hand: `[cell or kind, share, check, then per size, ...]`
///
/// Shares of a range in hundredths of a percent, the rest in thousandths.
/// `null`: no river decision with a bet to make. `{none: "one"}`: all-in is
/// the only bet. `Ok(None)`: STOP arrived.
pub(crate) fn compare(
    spot: &SpotRequest,
    view: &NodeView,
    who: usize,
    want: (u8, u8),
    bet: Option<f64>,
    stop: &AtomicBool,
) -> Result<Option<serde_json::Value>, String> {
    let can_check = view.actions.iter().any(|a| a.kind == "check");
    let base = spot.to_spot_config()?;
    let stack = base.tree.effective_stack - (view.pot - base.tree.starting_pot) / 2.0;
    if view.street != 2 || !can_check || stack <= 1e-6 {
        return Ok(Some(serde_json::Value::Null));
    }
    let here = spot_from(&base, &view.board.concat(), view.pot, Default::default());
    let brings = [0, 1].map(|p| reach_of(view, p));
    compare_from(here, brings, who, want, bet, stop)
}

/// The comparison on `here`, a river that starts where player `who` may check
/// or bet: first to act, or once the other player has checked. `brings`: the
/// two ranges there (`here` has none yet). The rest as in `compare`, never
/// `null`.
pub(crate) fn compare_from(
    mut here: SpotConfig,
    brings: [Reach; 2],
    who: usize,
    want: (u8, u8),
    bet: Option<f64>,
    stop: &AtomicBool,
) -> Result<Option<serde_json::Value>, String> {
    let (pot, stack) = (here.tree.starting_pot, here.tree.effective_stack);
    let sizes = sizes_for(pot, stack, bet);
    if sizes.len() < 2 {
        return Ok(Some(serde_json::json!({ "none": "one" })));
    }
    [here.range_oop, here.range_ip] = [0, 1].map(|p| {
        let keep: &[(u8, u8)] = if p == who { &[want] } else { &[] };
        range_text(&brings[p], keep)
    });
    let board = solver::cards::parse_cards(&here.board)?;
    let river = River {
        spot: here,
        who,
        want,
        stop,
    };
    let strength = |c1: u8, c2: u8| {
        let mut seven = board.clone();
        seven.extend([c1, c2]);
        solver::evaluator::evaluate7(&seven)
    };
    let mine = strength(want.0, want.1);

    let Some(all) = river.solve(&sizes)? else {
        return Ok(None);
    };
    let check = river.worth(&all.solver)?[0];
    let (mut cells, mut own) = (Tally::new(), Tally::new());
    for h in &all.view.players[who].hands {
        let Some(does) = h.strategy.as_ref().filter(|_| h.reach > 0.0) else {
            continue;
        };
        for (tally, key) in [
            (&mut cells, chart_cell(h.c1, h.c2)),
            (&mut own, kind_of(&board, h.c1, h.c2, false)),
        ] {
            let shares = does.iter().map(|x| *x as f64);
            add(tally, key, h.reach as f64, shares, does.len());
        }
    }

    let mut rows = Vec::new();
    let mut kinds = Tally::new();
    for (k, size) in sizes.iter().enumerate() {
        let Some(one) = river.solve(&[*size])? else {
            return Ok(None);
        };
        let mut line = river.root();
        let range = one.solver.exploit_view(&line, who)?.avg_cur_ev;
        let worth = river.worth(&one.solver)?;
        line.push(PathStep::Action { index: 1 });
        let (actions, shares) = one.solver.action_shares(&line, &[want.0, want.1])?;
        if shares.is_empty() {
            return Err("the other player has no hand left".into());
        }
        for h in &one.solver.node_view(&line)?.players[1 - who].hands {
            let blocked = [h.c1, h.c2].iter().any(|c| *c == want.0 || *c == want.1);
            let Some(does) = h.strategy.as_ref().filter(|_| !blocked && h.reach > 0.0) else {
                continue;
            };
            let level = strength(h.c1, h.c2) == mine;
            let [fold, call, _] = three(&actions, |n| does[n] as f64);
            // each size has its own two places in the kind's list, and the
            // range is the same for all of them: count it once
            let at = 2 * k;
            let shares = (0..2 * sizes.len()).map(|n| match n {
                n if n == at => fold,
                n if n == at + 1 => call,
                _ => 0.0,
            });
            let (w, n) = (h.reach as f64, 2 * sizes.len());
            add(&mut kinds, kind_of(&board, h.c1, h.c2, level), w, shares, n);
        }
        rows.push(serde_json::json!({
            "to": size.to,
            "allin": size.all_in,
            "rare": one.freqs[1] < PLAYED as f64,
            "ev": check + worth[1] - worth[0],
            "range": range,
            "does": three(&actions, |n| shares[n]).map(milli),
        }));
    }
    // `w` was added once per size
    for (w, _) in kinds.values_mut() {
        *w /= sizes.len() as f64;
    }
    Ok(Some(serde_json::json!({
        "pot": pot,
        "stack": stack,
        "you": sizes.iter().position(|s| s.own).map_or(0, |k| k + 1),
        "check": check,
        "rows": rows,
        "kinds": flat(&kinds),
        "cells": flat(&cells),
        "own": flat(&own),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcts(pot: f64, stack: f64, bet: Option<f64>) -> Vec<(i64, bool)> {
        sizes_for(pot, stack, bet)
            .iter()
            .map(|s| ((100.0 * s.to / pot).round() as i64, s.own))
            .collect()
    }

    #[test]
    fn the_sizes_are_the_menu_all_in_and_the_users_own() {
        let menu = |all: i64| [25, 50, 75, 100, 150, all].map(|p| (p, false)).to_vec();
        assert_eq!(pcts(20.0, 80.0, None), menu(400));
        // the user's own size stands where the nearest one stood
        let mut own = menu(400);
        own[1] = (45, true);
        assert_eq!(pcts(20.0, 80.0, Some(9.0)), own);
        // far under or over the menu it is one more
        let small = pcts(20.0, 80.0, Some(2.0));
        assert_eq!((small.len(), small[0]), (7, (10, true)));
        let big = pcts(20.0, 80.0, Some(50.0));
        assert_eq!((big.len(), big[5]), (7, (250, true)));
        // all but all-in is all-in, whoever's size it is
        let jam = pcts(20.0, 80.0, Some(79.0));
        assert_eq!((jam.len(), jam[5]), (6, (400, true)));
        assert_eq!(
            pcts(20.0, 22.0, None),
            [25, 50, 75, 110].map(|p| (p, false))
        );
        // nothing left to compare
        assert_eq!(pcts(20.0, 4.0, None).len(), 1);
    }

    /// A river spot of its own: 20 bb in the pot, 60 behind.
    fn spot() -> SpotRequest {
        let sizes = |bet: &str| serde_json::json!({"bet": bet, "raise": "60", "donk": ""});
        let three = |bet: &str| serde_json::json!([sizes("50"), sizes("50"), sizes(bet)]);
        serde_json::from_value(serde_json::json!({
            "board": "AhTc6hAd3d",
            "range_oop": "AKs-A2s,AKo-ATo,KQs,KJs,QJs,TT-55,T9s,98s,87s",
            "range_ip": "AKs-A2s,AKo-A9o,KQs-KTs,QJs,QTs,JTs,TT-66,33,T9s,98s,87s",
            "starting_pot": 20.0,
            "effective_stack": 60.0,
            "oop": three("75"),
            "ip": three("75"),
        }))
        .unwrap()
    }

    /// The comparison for a hand of player `who` at the start of this river
    /// (the other player has checked when `who` acts last).
    fn compared(spot: &SpotRequest, who: usize, hand: &str, bet: Option<f64>) -> serde_json::Value {
        let mut here = spot.clone();
        if who == 1 {
            here.oop[2].bet = String::new();
        }
        let built = Spot::new_with_limit(here.to_spot_config().unwrap(), None).unwrap();
        let solver = Solver::with_storage(Arc::new(built), Storage::F32);
        let path = match who {
            0 => vec![],
            _ => vec![PathStep::Action { index: 0 }],
        };
        let view = solver.node_view(&path).unwrap();
        let c = solver::cards::parse_cards(hand).unwrap();
        let stop = AtomicBool::new(false);
        compare(spot, &view, who, (c[0], c[1]), bet, &stop)
            .unwrap()
            .unwrap()
    }

    fn list(v: &serde_json::Value) -> Vec<i64> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_i64().unwrap())
            .collect()
    }

    #[test]
    fn a_river_decision_compares_every_size() {
        for who in [0, 1] {
            let s = compared(&spot(), who, "TsTd", Some(9.0));
            let rows = s["rows"].as_array().unwrap();
            assert_eq!(rows.len(), 6, "{s}");
            assert_eq!(s["you"], 2, "{s}");
            assert_eq!(rows[1]["to"], 9.0);
            assert_eq!(
                (&rows[5]["to"], &rows[5]["allin"]),
                (&60.0.into(), &true.into())
            );
            // tens full are far ahead: every bet earns more than nothing,
            // and what the other player does about it is all of their range
            for r in rows {
                assert!(r["ev"].as_f64().unwrap() > 15.0, "{s}");
                assert!(r["range"].as_f64().unwrap() > 0.0, "{s}");
                let does = list(&r["does"]);
                assert!((does.iter().sum::<i64>() - 1000).abs() <= 2, "{s}");
            }
            // a bigger bet is called less
            let folds = |k: usize| rows[k]["does"][0].as_i64().unwrap();
            assert!(folds(0) < folds(4) && folds(1) < folds(5), "{s}");
            // the kinds are the whole range, and their folds are its folds
            let kinds = list(&s["kinds"]);
            let kinds: Vec<&[i64]> = kinds.chunks(2 + 2 * rows.len()).collect();
            assert!((kinds.iter().map(|k| k[1]).sum::<i64>() - 10_000).abs() <= 30);
            for k in 0..rows.len() {
                let sum: i64 = kinds.iter().map(|x| x[1] * x[2 + 2 * k]).sum();
                assert!((sum / 10_000 - folds(k)).abs() <= 6, "size {k}: {s}");
            }
            // so are the user's own hands, by cell and by kind
            for name in ["cells", "own"] {
                let all = list(&s[name]);
                let all: Vec<&[i64]> = all.chunks(2 + 1 + rows.len()).collect();
                let whole: i64 = all.iter().map(|x| x[1]).sum();
                assert!((whole - 10_000).abs() <= 60, "{name} {whole}: {s}");
                for x in all {
                    let does: i64 = x[2..].iter().sum();
                    assert!((does - 1000).abs() <= 5, "{name}: {x:?}");
                }
            }
        }
    }

    /// Checked: no size is the user's. A hand the range never brings here is
    /// priced as well, and hardly weighs on the range.
    #[test]
    fn a_check_and_a_hand_out_of_the_range_have_their_sizes() {
        let s = compared(&spot(), 1, "KhQd", None);
        assert_eq!(s["you"], 0);
        assert!(s["rows"][0]["ev"].is_f64(), "{s}");
        let cells = list(&s["cells"]);
        let kqo = chart_cell(
            solver::cards::card_from_str("Kh").unwrap(),
            solver::cards::card_from_str("Qd").unwrap(),
        );
        assert!(
            cells.chunks(3 + 6).all(|c| c[0] != kqo as i64),
            "a hand nobody holds is no part of the chart: {s}"
        );
    }

    /// A range with next to no strong hand hardly bets, whatever the size. Its
    /// one full house then earns a few bb with a bet and not the stack: the
    /// other player is not answering a range that bets everything.
    #[test]
    fn a_size_the_range_hardly_makes_is_no_gold_mine() {
        for who in [0, 1] {
            let mut deep = spot();
            (deep.starting_pot, deep.effective_stack) = (8.0, 200.0);
            let weak = "TT:0.05,KK-JJ,99-77,KQs,KJs,QJs";
            let good = "AA,ATs,AKs-AJs,AKo-AJo,KK-JJ,99-77";
            let (oop, ip) = [(weak, good), (good, weak)][who];
            (deep.range_oop, deep.range_ip) = (oop.into(), ip.into());
            let s = compared(&deep, who, "TsTd", None);
            for r in s["rows"].as_array().unwrap() {
                assert_eq!(r["rare"], true, "{s}");
                assert!(r["ev"].as_f64().unwrap() < 20.0, "{s}");
            }
        }
    }

    /// Stacks and pot of the river as payouts see them: with one prize the
    /// payouts are the chips over again, from the flop's start as well as
    /// from the river's.
    #[test]
    fn payouts_follow_the_chips_to_the_river() {
        let chips = compared(&spot(), 1, "TsTd", None);
        // the same river as the end of a flop: 6 in the pot, 7 more each
        let mut long = spot();
        long.starting_pot = 6.0;
        long.effective_stack = 67.0;
        long.icm = Some(
            serde_json::from_value(serde_json::json!({
                "payouts": [1.0], "behind": [90.0, 67.0], "others": [40.0],
            }))
            .unwrap(),
        );
        let mut river = spot();
        river.oop[2].bet = String::new();
        let built = Spot::new_with_limit(river.to_spot_config().unwrap(), None).unwrap();
        let solver = Solver::with_storage(Arc::new(built), Storage::F32);
        let view = solver.node_view(&[PathStep::Action { index: 0 }]).unwrap();
        let c = solver::cards::parse_cards("TsTd").unwrap();
        let stop = AtomicBool::new(false);
        let paid = compare(&long, &view, 1, (c[0], c[1]), None, &stop)
            .unwrap()
            .unwrap();
        assert_eq!(paid["stack"], 60.0);
        for (a, b) in chips["rows"]
            .as_array()
            .unwrap()
            .iter()
            .zip(paid["rows"].as_array().unwrap())
        {
            let over = |s: &serde_json::Value, r: &serde_json::Value| {
                r["ev"].as_f64().unwrap() - s["check"].as_f64().unwrap()
            };
            let (x, y) = (over(&chips, a), over(&paid, b));
            assert!((x - y).abs() < 0.1, "{x} vs {y}: {a} {b}");
        }
    }

    #[test]
    fn no_sizes_off_the_river_or_facing_a_bet_or_when_stopped() {
        let spot = spot();
        let built = Spot::new_with_limit(spot.to_spot_config().unwrap(), None).unwrap();
        let solver = Solver::with_storage(Arc::new(built), Storage::F32);
        let c = solver::cards::parse_cards("TsTd").unwrap();
        let want = (c[0], c[1]);
        let stop = AtomicBool::new(false);
        // the first player bet 75%: the other one can fold, call or raise
        let bet = solver.node_view(&[PathStep::Action { index: 1 }]).unwrap();
        let facing = compare(&spot, &bet, 1, want, None, &stop).unwrap();
        assert_eq!(facing, Some(serde_json::Value::Null));
        let root = solver.node_view(&[]).unwrap();
        let mut turn = solver.node_view(&[]).unwrap();
        turn.street = 1;
        let early = compare(&spot, &turn, 0, want, None, &stop).unwrap();
        assert_eq!(early, Some(serde_json::Value::Null));
        stop.store(true, Ordering::Relaxed);
        assert_eq!(compare(&spot, &root, 0, want, None, &stop).unwrap(), None);
    }
}
