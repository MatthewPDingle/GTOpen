//! The two answers to a decision the check leaves "not checked": the other
//! player made a bet or raise the solve hardly ever makes there, so nobody
//! was trained on the hands it is made with, and the reply has no value.
//!
//! What the user can do instead is say what the bet is made with. Two kinds
//! of player are worth asking about:
//!
//! - BALANCED: they make the bet with `SHARE` of their hands, and the solve
//!   picks which, value and bluffs (`Solver::add_fit`).
//! - STRONG: they make it with the strongest `SHARE` of their hands only.
//!
//! How often matters little: on 28 hands with 5%, 12% and 25% no clear fold
//! became a clear call. Which hands does matter, and that is the point of
//! showing both.
//!
//! Each is a solve of its own, from the start of the street with the ranges
//! the check's solve brings to the bet. What was played on that street before
//! it is held, so all of both ranges arrive at the bet and the accuracy is
//! that of this decision, not of a flop that hardly ever gets there. A flop
//! goes to the graphics card like the check's own; a turn or river is done on
//! the processor before a card would have started.

use std::collections::BTreeMap;

use solver::{
    query::{ActionView, LockMode, NodeView},
    tree::BetSize,
};

use super::*;
use crate::river_sizes::{range_text, reach_of, spot_from};

/// How much of their hands the other player makes the bet with.
const SHARE: f64 = 0.12;
/// Accuracy of a flop and of a later street, % of the pot, and the rounds.
const TARGET: [f64; 2] = [0.1, 0.05];
const ROUNDS: u32 = 1000;

/// One action of a street as it was played.
#[derive(Clone)]
pub(super) struct Played {
    who: usize,
    pot: f64,
    actions: Vec<ActionView>,
    chosen: usize,
}

impl Played {
    pub(super) fn of(view: &NodeView, who: usize, chosen: usize) -> Played {
        Played {
            who,
            pot: view.pot,
            actions: view.actions.clone(),
            chosen,
        }
    }

    fn action(&self) -> &ActionView {
        &self.actions[self.chosen]
    }

    /// Nobody has bet on the street yet.
    fn first_in(&self) -> bool {
        self.actions.iter().any(|a| a.kind == "check")
    }
}

/// A decision to answer: the user's reply to a bet hardly ever made.
pub(super) struct Ask {
    base: SpotConfig,
    street: usize,
    board: String,
    /// The street's actions, the other player's bet last.
    line: Vec<Played>,
    /// What the other player's range does where it made the bet.
    freqs: Vec<f64>,
    /// Both ranges there, hands that are the same but for their suits alike.
    ranges: [Vec<(u8, u8, f32)>; 2],
    /// The other player's strongest hands, `SHARE` of them.
    strongest: Vec<(u8, u8, f32)>,
    who: usize,
    want: (u8, u8),
    /// The user's cards, in every suit that is the same here.
    twins: Vec<(u8, u8)>,
    /// What the user did: the action, and what a bet or raise went to.
    reply: (String, f64),
}

/// The suits of the board that can be swapped after the cards of `path`.
fn swaps(solver: &Solver, path: &[PathStep]) -> Vec<[u8; 4]> {
    let dealt: Vec<u8> = path
        .iter()
        .filter_map(|step| match step {
            PathStep::Card { card } => solver::cards::parse_cards(card).ok(),
            PathStep::Action { .. } => None,
        })
        .flatten()
        .collect();
    let stays = |pm: &&[u8; 4]| {
        let mut cards = dealt.iter();
        cards.all(|&c| solver::cards::permute_card(c, pm) == c)
    };
    solver
        .spot
        .suit_perms
        .iter()
        .filter(stays)
        .copied()
        .collect()
}

fn swapped((c1, c2): (u8, u8), pm: &[u8; 4]) -> (u8, u8) {
    let (a, b) = (
        solver::cards::permute_card(c1, pm),
        solver::cards::permute_card(c2, pm),
    );
    (a.max(b), a.min(b))
}

/// The same number for hands that are the same but for their suits. A solve
/// on the graphics card leaves them a hair apart, and a range that is not
/// alike costs the next solve its short cut over such boards.
fn alike(hands: Vec<(u8, u8, f32)>, swaps: &[[u8; 4]]) -> Vec<(u8, u8, f32)> {
    let of: BTreeMap<(u8, u8), f32> = hands
        .iter()
        .map(|&(c1, c2, x)| ((c1.max(c2), c1.min(c2)), x))
        .collect();
    hands
        .iter()
        .map(|&(c1, c2, x)| {
            let twins = swaps.iter().filter_map(|pm| of.get(&swapped((c1, c2), pm)));
            let (sum, n) = twins.fold((0f64, 0u32), |(s, n), x| (s + *x as f64, n + 1));
            let mean = if n > 0 { (sum / n as f64) as f32 } else { x };
            (c1, c2, mean)
        })
        .collect()
}

/// The strongest `share` of a range, by how often each hand wins: the last
/// ones to fit in are in it in part. `wins` is in the range's order.
fn strongest(range: &[(u8, u8, f32)], wins: &[f32], share: f64) -> Vec<(u8, u8, f32)> {
    let mut order: Vec<usize> = (0..range.len()).filter(|&i| range[i].2 > 0.0).collect();
    order.sort_by(|&a, &b| wins[b].total_cmp(&wins[a]));
    let mut room = share * order.iter().map(|&i| range[i].2 as f64).sum::<f64>();
    let mut out = Vec::new();
    // hands that win equally often come in together
    for group in order.chunk_by(|&a, &b| (wins[a] - wins[b]).abs() < 1e-5) {
        let all: f64 = group.iter().map(|&i| range[i].2 as f64).sum();
        let part = (room / all).min(1.0) as f32;
        out.extend(group.iter().map(|&i| {
            let (c1, c2, w) = range[i];
            (c1, c2, w * part)
        }));
        room -= all;
        if room <= 0.0 {
            break;
        }
    }
    out
}

impl Ask {
    /// The decision after the last action of `line`, a bet or raise hardly
    /// ever made at `view` (`path`). `None` when it is no bet, or when the
    /// user had nothing to decide after it.
    pub(super) fn of(
        solver: &Solver,
        job: &HandJob,
        path: &[PathStep],
        view: &NodeView,
        line: Vec<Played>,
        next: Option<&Step>,
    ) -> Option<Ask> {
        let bet = line.last()?;
        if !matches!(bet.action().kind.as_str(), "bet" | "raise") {
            return None;
        }
        let reply = match next {
            Some(Step::Action { who, action, to }) if *who == job.hero => (action.clone(), *to),
            _ => return None,
        };
        let cards = solver::cards::parse_cards(&job.combo).ok()?;
        let want = (*cards.first()?, *cards.get(1)?);
        let swaps = swaps(solver, path);
        let ranges = [0, 1].map(|p| alike(reach_of(view, p), &swaps));
        let other = 1 - job.hero;
        let wins = view.players[other].hands.iter();
        let wins: Vec<(u8, u8, f32)> = wins.map(|h| (h.c1, h.c2, h.eq.unwrap_or(0.0))).collect();
        let wins: Vec<f32> = alike(wins, &swaps).iter().map(|h| h.2).collect();
        Some(Ask {
            base: job.spot.to_spot_config().ok()?,
            street: view.street as usize,
            board: view.board.concat(),
            freqs: range_freqs(view),
            strongest: strongest(&ranges[other], &wins, SHARE),
            ranges,
            who: job.hero,
            want,
            twins: swaps.iter().map(|pm| swapped(want, pm)).collect(),
            line,
            reply,
        })
    }

    /// The street on its own, with the other player's hands as given. Before
    /// the bet there is one size to bet, the one that was played.
    fn config(&self, theirs: &[(u8, u8, f32)]) -> SpotConfig {
        let mut ranges = [String::new(), String::new()];
        ranges[self.who] = range_text(&self.ranges[self.who], &self.twins);
        ranges[1 - self.who] = range_text(theirs, &[]);
        let pot = self.line[0].pot;
        let mut cfg = spot_from(&self.base, &self.board, pot, ranges);
        let tree = &mut cfg.tree;
        let stack = tree.effective_stack;
        let size = |to: f64| match to >= stack - 1e-6 {
            true => BetSize::AllIn,
            false => BetSize::PotPct(to / pot * 100.0),
        };
        let menus = [&mut tree.oop[self.street], &mut tree.ip[self.street]];
        let last = self.line.len() - 1;
        for (who, menu) in menus.into_iter().enumerate() {
            let acts = self.line.iter().position(|p| p.first_in() && p.who == who);
            match acts {
                Some(n) => {
                    let played = &self.line[n];
                    menu.bet = played
                        .actions
                        .iter()
                        .enumerate()
                        .filter(|(a, act)| act.kind == "bet" && (n == last || *a == played.chosen))
                        .map(|(_, act)| size(act.amount))
                        .collect();
                }
                // behind a check that was not played, unless it is the bet's
                // own alternative
                None if last > 0 => menu.bet.clear(),
                None => {}
            }
        }
        cfg
    }

    /// The street's line in `solver`, which has other sizes than the check.
    fn path(&self, solver: &Solver) -> Result<Vec<PathStep>, String> {
        let mut path = Vec::new();
        for played in &self.line {
            let want = played.action();
            let view = solver.node_view(&path)?;
            let index = view
                .actions
                .iter()
                .position(|a| a.kind == want.kind && (a.amount - want.amount).abs() < 1e-3)
                .ok_or_else(|| format!("the street has no {}", want.label))?;
            path.push(PathStep::Action { index });
        }
        Ok(path)
    }

    /// Solves on to `TARGET`, on the card for a flop when the check uses it.
    fn solve<'a>(&self, check: &Check<'a>, mut flop: Flop<'a>) -> Result<Flop<'a>, JobErr> {
        if self.street > 0 {
            let quiet = |_, _| {};
            let (_, pct, _) =
                report_solve_cpu(&mut flop.solver, ROUNDS, TARGET[1], check.stop, &quiet);
            if pct < 0.0 {
                return Err(JobErr::Stopped);
            }
        } else {
            let asked = Check {
                max_iterations: ROUNDS,
                target: TARGET[0],
                // (the check's clock is for the flop of the next hand by now)
                seen: &|_, _| {},
                ..*check
            };
            // another hand's flop may be on the card: this one takes its turn
            flop = match check.batch {
                Some((_, card)) => card.alone(|| solve_job(&asked, flop))?,
                None => solve_job(&asked, flop)?,
            };
        }
        flop.solver.ensure_symmetric();
        Ok(flop)
    }

    /// The user's decision against one kind of player.
    fn against(&self, check: &Check, balanced: bool) -> Result<Against, JobErr> {
        let failed = JobErr::Failed;
        let theirs = match balanced {
            true => &self.ranges[1 - self.who],
            false => &self.strongest,
        };
        let mut flop = set_up(check, self.config(theirs), None)?;
        // worked out for a solve without the play held below
        flop.card = CardStart::default();
        let solver = &mut flop.solver;
        let path = self.path(solver).map_err(failed)?;
        let bet = path.len() - 1;
        for (at, step) in path.iter().enumerate() {
            let PathStep::Action { index } = *step else {
                continue;
            };
            let n = solver.node_view(&path[..at]).map_err(failed)?.actions.len();
            if at == bet && balanced {
                if n != self.freqs.len() {
                    return Err(failed("the street has other sizes than the check".into()));
                }
                let rest = (1.0 - self.freqs[index]).max(1e-9);
                let freqs: Vec<f32> = (0..n)
                    .map(|a| match a == index {
                        true => SHARE,
                        false => self.freqs[a] / rest * (1.0 - SHARE),
                    })
                    .map(|f| f as f32)
                    .collect();
                solver
                    .add_fit(&path[..at], &freqs, String::new())
                    .map_err(failed)?;
                solver.prepare_fits();
            } else if n > 1 {
                let freqs = (0..n).map(|a| f32::from(a == index)).collect();
                solver
                    .lock_node(&path[..at], LockMode::Range { freqs }, String::new())
                    .map_err(failed)?;
            }
        }
        flop = self.solve(check, flop)?;
        flop.solver.materialize_fits().map_err(failed)?;

        let view = flop.solver.node_view(&path).map_err(failed)?;
        let freqs = range_freqs(&view);
        let chosen = pick_action(&view.actions, &self.reply.0, self.reply.1).map_err(failed)?;
        // a reply the range hardly makes has no value yet: as in the walk, it
        // is made to and the solve goes on. A call is wanted in any case, to
        // set beside the fold
        let thin: Vec<usize> = (0..freqs.len())
            .filter(|&a| freqs[a] < PLAYED as f64 && view.actions[a].kind != "fold")
            .filter(|&a| a == chosen || view.actions[a].kind == "call")
            .collect();
        if !thin.is_empty() {
            flop.solver.play_sometimes(&path, &thin).map_err(failed)?;
            flop = self.solve(check, flop)?;
        }
        let mine = |h: &&solver::query::HandView| same_combo((h.c1, h.c2), self.want);
        let held = view.players[self.who].hands.iter().find(mine);
        let evs = flop
            .solver
            .exploit_view(&path, self.who)
            .map_err(failed)?
            .hands
            .into_iter()
            .find(|h| same_combo((h.c1, h.c2), self.want))
            .and_then(|h| h.evs)
            .filter(|evs| evs.iter().all(Option::is_some))
            .ok_or_else(|| failed("your cards leave the other player no such hand".into()))?;
        let does = serde_json::json!({
            "freqs": freqs,
            "evs": evs,
            "eq": held.and_then(|h| h.eq),
            "opp": self.hands_of(&view),
        });
        Ok(Against { view, chosen, does })
    }

    /// The hands the other player has made the bet with at `view`, as the
    /// user's cards meet them: `{kinds: [kind, share, ...], cells: [cell,
    /// share, ...]}`, shares in hundredths of a percent.
    fn hands_of(&self, view: &NodeView) -> serde_json::Value {
        let board = solver::cards::parse_cards(&self.board).unwrap_or_default();
        let blocked = |c: u8| c == self.want.0 || c == self.want.1;
        let (mut kinds, mut cells) = (BTreeMap::new(), BTreeMap::new());
        let mut all = 0f64;
        for h in &view.players[1 - self.who].hands {
            if blocked(h.c1) || blocked(h.c2) {
                continue;
            }
            let w = h.reach as f64;
            *kinds.entry(kind_of(&board, h.c1, h.c2, false)).or_default() += w;
            *cells.entry(chart_cell(h.c1, h.c2)).or_default() += w;
            all += w;
        }
        let flat = |sums: BTreeMap<u16, f64>| -> Vec<i64> {
            sums.into_iter()
                .map(|(key, w)| (key as i64, share_bp(w / all)))
                .filter(|(_, share)| *share > 0)
                .flat_map(|(key, share)| [key, share])
                .collect()
        };
        serde_json::json!({ "kinds": flat(kinds), "cells": flat(cells) })
    }
}

/// The user's decision against one kind of player.
struct Against {
    view: NodeView,
    chosen: usize,
    does: serde_json::Value,
}

/// Both answers, for the cut of a hand's check:
///
/// - `share`: how much of their hands the other player makes the bet with
/// - `pot`, `actions`, `chosen`: the decision and what the user did
/// - `balanced`, `strong`: `{freqs, evs, eq, opp}`, against either kind of
///   player: how often the user's range takes each action, what each is worth
///   to their cards, how often those win against the hands the bet is made
///   with, and which hands these are (`hands_of`)
///
/// `{failed: why}` when it could not be worked out: the check itself stands.
pub(super) fn answer(check: &Check, ask: &Ask) -> Result<serde_json::Value, JobErr> {
    let both = ask
        .against(check, true)
        .and_then(|balanced| Ok((balanced, ask.against(check, false)?)));
    match both {
        Ok((balanced, strong)) => Ok(serde_json::json!({
            "share": SHARE,
            "pot": balanced.view.pot,
            "actions": balanced.view.actions,
            "chosen": balanced.chosen,
            "balanced": balanced.does,
            "strong": strong.does,
        })),
        Err(JobErr::Stopped) => Err(JobErr::Stopped),
        Err(JobErr::Failed(why) | JobErr::Left(why) | JobErr::NoCard(why)) => {
            Ok(serde_json::json!({ "failed": why }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACE: (u8, u8, f32) = (51, 50, 1.0);

    /// The strongest part of a range takes whole groups of equal hands, and
    /// the last group in part, each hand of it alike.
    #[test]
    fn the_strongest_hands_are_cut_where_the_share_is_full() {
        let range = [
            ACE,
            (47, 46, 1.0),
            (43, 42, 1.0),
            (43, 41, 1.0),
            (39, 38, 0.0),
        ];
        let wins = [0.9, 0.2, 0.5, 0.5, 1.0];
        // half of four hands: the best one, and half of each of the next two
        let got = strongest(&range, &wins, 0.5);
        assert_eq!(got, [ACE, (43, 42, 0.5), (43, 41, 0.5)]);
        assert_eq!(strongest(&range, &wins, 1.0).len(), 4);
    }

    /// Hands a swap of suits turns into each other get one number.
    #[test]
    fn hands_that_differ_by_suit_alone_are_evened_out() {
        // clubs and diamonds may change places: AcKc and AdKd are the same
        let hands = vec![(48, 44, 0.4), (49, 45, 0.6), (50, 46, 0.9)];
        let got = alike(hands.clone(), &[[0, 1, 2, 3], [1, 0, 2, 3]]);
        assert!((got[0].2 - 0.5).abs() < 1e-6 && (got[1].2 - 0.5).abs() < 1e-6);
        assert_eq!(got[2].2, 0.9);
        assert_eq!(alike(hands.clone(), &[[0, 1, 2, 3]]), hands);
    }

    fn check<'a>(stop: &'a AtomicBool, share: &'a share::ShareState) -> Check<'a> {
        Check {
            stop,
            max_iterations: 200,
            target: 0.5,
            cap_mb: 4000.0,
            gpu_only: false,
            share,
            seen: &|_, _| {},
            batch: None,
        }
    }

    /// A bet no range makes: the pairs under the king that only check. The
    /// user's aces play on against both kinds of player and their threes
    /// fold, on the flop and on a later street.
    /// Without the flag the cut has no answer, and it never costs the check.
    #[test]
    fn a_bet_the_solve_never_makes_gets_its_two_answers() {
        let (stop, share) = (AtomicBool::new(false), share::ShareState::default());
        let check = check(&stop, &share);
        let pass =
            |who: usize| serde_json::json!({"kind": "action", "who": who, "action": "check"});
        let flop = vec![
            pass(0),
            serde_json::json!({"kind": "action", "who": 1, "action": "bet", "to": 3.0}),
            serde_json::json!({"kind": "action", "who": 0, "action": "fold"}),
        ];
        let mut turn = vec![
            pass(0),
            pass(1),
            serde_json::json!({"kind": "card", "card": "4h"}),
        ];
        turn.extend(flop.iter().cloned());
        turn[4]["to"] = 4.5.into();
        for (steps, combo) in [(&flop, "AsAd"), (&turn, "AsAd"), (&turn, "3h3d")] {
            let mut job = super::super::tests::job(steps.clone().into(), 0, combo);
            job.spot.range_oop = "AA,KK,77,33,22".into();
            job.spot.range_ip = "JJ-88".into();
            job.answer = true;
            let out = solve_job(&check, set_up_job(&check, &job).ok().unwrap())
                .and_then(|flop| read_job(&check, &job, flop));
            let Ok(out) = out else {
                panic!("the hand was not solved");
            };
            let answer = &out["cut"]["answer"];
            assert_eq!(answer["chosen"], 0, "{out}");
            for player in ["balanced", "strong"] {
                let cells = answer[player]["opp"]["cells"].as_array().unwrap();
                let held: i64 = cells.chunks(2).map(|c| c[1].as_i64().unwrap()).sum();
                assert!((9990..=10010).contains(&held), "{answer}");
                let evs = &answer[player]["evs"];
                let call = evs[1].as_f64().unwrap() - evs[0].as_f64().unwrap();
                match combo {
                    "3h3d" => assert!(call < -1.0, "{player} {combo}: {answer}"),
                    _ => assert!(call > 3.0, "{player} {combo}: {answer}"),
                }
            }
            job.answer = false;
            let Ok(out) = run_job(&stop, &job, 200, 0.5, 4000.0, false, &share) else {
                panic!("the hand was not solved");
            };
            assert!(
                out["cut"]["answer"].is_null() && out["cut"]["who"] == "other",
                "{out}"
            );
        }
    }
}
