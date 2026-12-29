//! Every next card of a three-player solve (`query::MwRunoutsReport`).

use std::{collections::HashMap, sync::Arc};

use super::{
    query::{node_view, runout_cards, strategy_view, MwNodeView, MwRunoutRow, MwRunoutsReport},
    MwSolver, MwSpot, MwSpotConfig, MwTreeConfig, NP,
};
use crate::{
    cards::{card_from_str, card_to_string, permute_card},
    query::{LockMode, PathStep},
    store::Storage,
    tree::parse_sizes,
};

fn act(index: usize) -> PathStep {
    PathStep::Action { index }
}

fn card(card: &str) -> PathStep {
    PathStep::Card { card: card.into() }
}

fn then(path: &[PathStep], card_: &str) -> Vec<PathStep> {
    [path, &[card(card_)]].concat()
}

/// A board whose other three suits mirror each other.
fn mirrored(board: &str, range: &str, isomorphism: bool, rounds: u32) -> MwSolver {
    let bets = parse_sizes("75").unwrap();
    let spot = MwSpot::new(MwSpotConfig {
        board: board.into(),
        ranges: [range; 3].map(String::from),
        tree: MwTreeConfig::uniform(30.0, 60.0, &bets, &[]),
        seats: None,
    });
    let mut s = MwSolver::new(Arc::new(spot.unwrap()), Storage::F32);
    s.use_isomorphism = isomorphism;
    (0..rounds).for_each(|_| s.iterate());
    s.ensure_symmetric();
    s
}

fn turn_after(isomorphism: bool, rounds: u32) -> MwSolver {
    mirrored("AhKhQh2h", "AA,KK,QQ,AKs,QJs", isomorphism, rounds)
}

fn turn(isomorphism: bool) -> MwSolver {
    turn_after(isomorphism, 40)
}

fn report(s: &MwSolver, path: &[PathStep]) -> MwRunoutsReport {
    let mut out = MwRunoutsReport::new();
    for c in runout_cards(s, path).unwrap() {
        out.add(&c, &node_view(s, &then(path, &c)).unwrap());
    }
    out
}

/// A range's mean over its hands: how often each is there times its number.
fn mean(v: &MwNodeView, p: usize, of: impl Fn(usize) -> Option<f32>) -> Option<f64> {
    let mut rows = Vec::new();
    for (i, h) in v.players[p].hands.iter().enumerate() {
        if let Some(x) = of(i) {
            rows.push((h.reach as f64 * h.valid as f64, x as f64));
        }
    }
    let mass: f64 = rows.iter().map(|r| r.0).sum();
    (mass > 0.0).then(|| rows.iter().map(|r| r.0 * r.1).sum::<f64>() / mass)
}

fn close(a: Option<f32>, b: Option<f64>, eps: f64) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => (a as f64 - b).abs() < eps,
        _ => false,
    }
}

fn near(a: Option<f32>, b: Option<f32>, eps: f32) -> bool {
    a.zip(b).map_or(a == b, |(a, b)| (a - b).abs() < eps)
}

/// Each row says what Browse shows after that card.
fn check_rows(s: &MwSolver, path: &[PathStep]) -> MwRunoutsReport {
    let rep = report(s, path);
    let at = node_view(s, path).unwrap();
    let mut cards: Vec<_> = rep.rows.iter().map(|r| r.card.clone()).collect();
    cards.reverse();
    assert_eq!(Some(&cards), at.available_cards.as_ref());
    for r in &rep.rows {
        let v = node_view(s, &then(path, &r.card)).unwrap();
        assert_eq!(rep.player, v.player);
        assert_eq!(rep.actions.len(), v.actions.len());
        assert_eq!(rep.pot, v.pot);
        let who = v.player.unwrap() as usize;
        for (a, &f) in r.freqs.iter().enumerate() {
            let strategy = |i: usize| v.players[who].hands[i].strategy.as_ref().map(|x| x[a]);
            assert!(close(Some(f), mean(&v, who, strategy), 1e-5), "{}", r.card);
        }
        assert!((r.freqs.iter().sum::<f32>() - 1.0).abs() < 1e-4);
        for p in 0..NP {
            let hands = &v.players[p].hands;
            assert!(close(r.ev[p], mean(&v, p, |i| hands[i].ev), 1e-4));
            assert!(close(r.eq[p], mean(&v, p, |i| hands[i].eq), 1e-5));
            assert_eq!(r.ev[p].is_some(), v.live[p], "a folded player has no EV");
        }
        // no rake: the three (or two) EVs share the pot, the equities all of it
        let live = (0..NP).filter(|&p| v.live[p]);
        let evs: f32 = r.ev.iter().flatten().sum();
        let eqs: f32 = live.map(|p| r.eq[p].unwrap()).sum();
        let folded = (0..NP).any(|p| !v.live[p]);
        // (a player who folded still blocks cards, so the pair of the others
        // is not weighted alike from both sides to the last digit)
        let slack = if folded { 0.02 } else { 1e-3 };
        assert!((evs as f64 - v.pot).abs() < v.pot * slack, "{evs}");
        assert!((eqs as f64 - 1.0).abs() < slack, "{eqs}");
    }
    rep
}

/// Cards that mirror each other read alike, hand for hand.
fn check_twins(s: &MwSolver, path: &[PathStep], rep: &MwRunoutsReport, eps: f32) {
    let mut seen = 0;
    let view = |r: &MwRunoutRow| {
        (
            r.card.clone(),
            strategy_view(s, &then(path, &r.card)).unwrap(),
        )
    };
    let views: HashMap<_, _> = rep.rows.iter().map(view).collect();
    let row = |c: &str| rep.rows.iter().find(|r| r.card == c).unwrap();
    for perm in s.spot.suit_perms.iter().skip(1) {
        let twin = |c: u8| permute_card(c, perm);
        for r in &rep.rows {
            let other = card_to_string(twin(card_from_str(&r.card).unwrap()));
            if other == r.card {
                continue;
            }
            seen += 1;
            let q = row(&other);
            let pairs = r.freqs.iter().zip(&q.freqs);
            assert!(pairs.into_iter().all(|(a, b)| (a - b).abs() < eps));
            for p in 0..NP {
                assert!(near(r.ev[p], q.ev[p], 30.0 * eps) && near(r.eq[p], q.eq[p], eps));
            }
            let (a, b) = (&views[&r.card], &views[&other]);
            assert_eq!(a.locked, b.locked);
            let who = a.player.unwrap() as usize;
            for h in &a.players[who].hands {
                let mut want = [twin(h.c1), twin(h.c2)];
                want.sort();
                let there = |x: &&crate::query::HandView| {
                    let mut at = [x.c1, x.c2];
                    at.sort();
                    at == want
                };
                let g = b.players[who].hands.iter().find(there).unwrap();
                assert!((h.reach - g.reach).abs() < eps);
                if h.reach > 0.01 {
                    let (x, y) = (h.strategy.as_ref().unwrap(), g.strategy.as_ref().unwrap());
                    assert!(x.iter().zip(y).all(|(a, b)| (a - b).abs() < eps));
                }
            }
        }
    }
    assert!(seen > 0, "the board has mirrored cards");
}

#[test]
fn a_row_is_the_node_after_its_card() {
    // three players see the river, and two of them after a bet and a fold
    let all = [act(0), act(0), act(0)];
    let two = [act(1), act(0), act(1)];
    let [with, without] = [true, false].map(turn);
    for path in [&all[..], &two] {
        let a = check_rows(&with, path);
        check_twins(&with, path, &a, 1e-4);
        assert_eq!(a.rows.len(), 48);
        check_rows(&without, path);
    }
    // Without the suit folding the same sums are added in another order. That
    // changes no row in the first two rounds. Later a hand that wins as much
    // either way plays on the last digits, and the two solves drift apart: at
    // the end they are as good, and worth the same to everybody.
    let early = [true, false].map(|iso| turn_after(iso, 2));
    let mut chosen = false;
    for path in [&all[..], &two] {
        let [a, b] = early.each_ref().map(|s| check_rows(s, path));
        for (x, y) in a.rows.iter().zip(&b.rows) {
            assert_eq!(x.card, y.card);
            chosen |= (x.freqs[0] - 0.5).abs() > 0.1;
            let mut play = x.freqs.iter().zip(&y.freqs);
            assert!(play.all(|(a, b)| (a - b).abs() < 1e-4), "{x:?} {y:?}");
            for p in 0..NP {
                let same = near(x.ev[p], y.ev[p], 1e-3) && near(x.eq[p], y.eq[p], 1e-4);
                assert!(same, "{x:?} {y:?}");
            }
        }
    }
    assert!(chosen, "by then not every action is played alike");
    let [x, y] = [&with, &without].map(|s| s.progress(0.0));
    assert!(x.exploit_pct_pot.max(y.exploit_pct_pot) < 1.0);
    let mut worth = x.evs.iter().zip(&y.evs);
    assert!(worth.all(|(a, b)| (a - b).abs() < 0.05), "{x:?} {y:?}");
    assert!(runout_cards(&with, &[act(0)])
        .unwrap_err()
        .contains("chance"));
}

#[test]
fn a_lock_shows_on_every_card_that_mirrors_its_own() {
    for isomorphism in [true, false] {
        let mut s = turn(isomorphism);
        let path = [act(0), act(0), act(0)];
        let freqs = vec![0.25, 0.75];
        // set on a card the solver does not visit when it folds the suits
        s.lock_node(&then(&path, "7d"), LockMode::Range { freqs }, "7d".into())
            .unwrap();
        let is_locked = |s: &MwSolver, c: &str| {
            let v = node_view(s, &then(&path, c)).unwrap();
            assert_eq!(v.locked, strategy_view(s, &then(&path, c)).unwrap().locked);
            v.locked
        };
        for solved in [false, true] {
            if solved {
                s.restart_after_locks(s.iteration);
                (0..30).for_each(|_| s.iterate());
            }
            s.ensure_symmetric();
            let rep = check_rows(&s, &path);
            for r in &rep.rows {
                let twin = isomorphism && ["7s", "7c"].contains(&r.card.as_str());
                let locked = r.card == "7d" || twin;
                assert_eq!(is_locked(&s, &r.card), locked, "{}", r.card);
                if locked {
                    // (a lock aims at the range by reach, the row counts blockers too)
                    assert!((r.freqs[1] - 0.75).abs() < 0.03, "{:?}", r.freqs);
                }
            }
            if isomorphism {
                check_twins(&s, &path, &rep, 1e-3);
            }
        }
    }
}

#[test]
fn turn_cards_of_a_flop_solve() {
    let s = mirrored("AhKhQh", "JJ,AKs", true, 3);
    let path = [act(0), act(0), act(0)];
    let rep = check_rows(&s, &path);
    assert_eq!(rep.rows.len(), 49);
    check_twins(&s, &path, &rep, 1e-3);
}

#[test]
fn a_strategy_view_leaves_out_only_the_values() {
    let s = turn(true);
    for path in [
        vec![],
        vec![act(0)],
        vec![act(0), act(0), act(0), card("7d")],
    ] {
        let (full, bare) = (
            node_view(&s, &path).unwrap(),
            strategy_view(&s, &path).unwrap(),
        );
        assert_eq!(full.next, bare.next);
        for (a, b) in full.players.iter().zip(&bare.players) {
            for (x, y) in a.hands.iter().zip(&b.hands) {
                assert_eq!((x.reach, x.valid), (y.reach, y.valid));
                assert_eq!(x.strategy, y.strategy);
                assert!(y.ev.is_none() && y.eq.is_none() && y.evs.is_none());
            }
        }
    }
}

#[test]
fn a_node_says_what_each_action_leads_to() {
    let s = turn(true);
    let next = |path: &[PathStep]| node_view(&s, path).unwrap().next;
    assert_eq!(next(&[]), ["action", "action"]);
    assert_eq!(
        next(&[act(0), act(0)]),
        ["chance", "action"],
        "the last to act checks"
    );
    assert_eq!(
        next(&[act(1)]),
        ["action", "action"],
        "fold, call: the third still acts"
    );
    assert_eq!(next(&[act(1), act(0)]), ["terminal_fold", "chance"]);
    assert!(next(&[act(0), act(0), act(0)]).is_empty());
}
