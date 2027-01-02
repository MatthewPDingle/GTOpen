//! A flop report's line summaries (`MwSolver::report_lines`) against what
//! Browse shows at the same points.

use std::sync::Arc;

use super::{
    query::{node_view, MwNodeView},
    MwSolver, MwSpot, MwSpotConfig, MwTreeConfig, NP,
};
use crate::{
    query::{LockMode, PathStep},
    report::LineSummary,
    store::Storage,
    tree::parse_sizes,
};

fn act(index: usize) -> PathStep {
    PathStep::Action { index }
}

fn solved(isomorphism: bool, lock: Option<&[PathStep]>) -> MwSolver {
    solved_for(|_| (), isomorphism, lock)
}

/// `game` says what the pots are played for: chips when it changes nothing.
fn solved_for(
    game: impl Fn(&mut MwTreeConfig),
    isomorphism: bool,
    lock: Option<&[PathStep]>,
) -> MwSolver {
    let bets = parse_sizes("75").unwrap();
    let mut tree = MwTreeConfig::uniform(30.0, 60.0, &bets, &[]);
    game(&mut tree);
    let spot = MwSpot::new(MwSpotConfig {
        board: "AhKhQh".into(),
        ranges: ["JJ,AKs", "JJ,AKs,TT", "AA,JJ"].map(String::from),
        tree,
        seats: None,
    });
    let mut s = MwSolver::new(Arc::new(spot.unwrap()), Storage::F32);
    s.use_isomorphism = isomorphism;
    if let Some(path) = lock {
        let freqs = vec![0.0, 1.0];
        s.lock_node(path, LockMode::Range { freqs }, "lock".into())
            .unwrap();
    }
    (0..12).for_each(|_| s.iterate());
    s.ensure_symmetric();
    s
}

/// The views a line pools: its actions on every card.
fn views(s: &MwSolver, key: &str) -> Vec<MwNodeView> {
    let mut paths = vec![Vec::new()];
    for step in key.split(',').filter(|x| !x.is_empty()) {
        paths = match step.strip_prefix('a') {
            Some(k) => paths
                .into_iter()
                .map(|p| [p, vec![act(k.parse().unwrap())]].concat())
                .collect(),
            None => paths
                .into_iter()
                .flat_map(|p| {
                    let cards = node_view(s, &p).unwrap().available_cards.unwrap();
                    cards
                        .into_iter()
                        .map(move |card| [p.clone(), vec![PathStep::Card { card }]].concat())
                })
                .collect(),
        };
    }
    paths.iter().map(|p| node_view(s, p).unwrap()).collect()
}

/// A line's numbers are its views' hands, each counted by how often it is
/// there.
fn check(s: &MwSolver, key: &str, line: &LineSummary) {
    let views = views(s, key);
    let who = views[0].player.unwrap() as usize;
    assert_eq!(line.actor, Some(who as u8));
    assert!((line.pot - views[0].pot).abs() < 1e-6);
    let mean = |p: usize, of: &dyn Fn(&crate::query::HandView) -> Option<f32>| {
        let hands = views.iter().flat_map(|v| &v.players[p].hands);
        let (mut sum, mut mass) = (0.0, 0.0);
        for h in hands {
            if let Some(x) = of(h) {
                let w = h.reach as f64 * h.valid as f64;
                sum += w * x as f64;
                mass += w;
            }
        }
        (sum / mass, mass)
    };
    for (a, &f) in line.freqs.iter().enumerate() {
        let (want, _) = mean(who, &|h| h.strategy.as_ref().map(|x| x[a]));
        assert!((f as f64 - want).abs() < 1e-3, "{key} {f} {want}");
    }
    let chips = s.spot.tree.config.chip_ev();
    let mut evs = 0.0;
    for p in 0..NP {
        let there = &line.players[p];
        assert_eq!(there.out, !views[0].live[p], "{key}");
        if there.out {
            assert!(there.eq.is_none() && there.w == 0.0);
            continue;
        }
        let (ev, mass) = mean(p, &|h| h.ev);
        assert!((there.ev as f64 - ev).abs() < 5e-3, "{key} {there:?} {ev}");
        assert!((there.w as f64 - mass).abs() < 1e-3 * mass.max(1.0));
        evs += there.ev as f64;
        if let Some(eq) = there.eq {
            let (want, _) = mean(p, &|h| h.eq);
            assert!((eq as f64 - want).abs() < 1e-3, "{key}");
            // how much of its share of the pot it gets, or of what that is worth
            assert_eq!(there.eqr.is_some(), want > 1e-9, "{key}");
            let worth = views[0].worth.map_or(line.pot, |worth| worth[p]);
            let got = |eqr: f32| eqr as f64 * worth * want;
            assert!(there.eqr.is_none_or(|x| (got(x) - ev).abs() < 5e-3));
        }
        if let Some(cats) = &there.cats {
            let made: f32 = cats.made.iter().map(|c| c.w).sum();
            assert!((made - there.w).abs() < 1e-2 * there.w.max(1.0));
        }
    }
    assert_eq!(views[0].worth.is_none(), chips);
    // chips without rake: the EVs share the pot
    assert!(!chips || (evs - line.pot).abs() < 0.05, "{key} {evs}");
}

/// Everybody checks the flop; a bet and one fold; and a river.
const LINES: [&str; 7] = [
    "",
    "a0",
    "a1",
    "a1,a0",
    "a0,a0,a0,c",
    "a1,a0,a1,c",
    "a1,a0,a1,c,a0,a0,c",
];

#[test]
fn a_line_is_what_browse_shows_there() {
    for isomorphism in [true, false] {
        let s = solved(isomorphism, None);
        let lines = s.report_lines();
        // (the river pools 2352 pairs of cards: once will do)
        for key in &LINES[..if isomorphism { 7 } else { 6 }] {
            check(&s, key, &lines[*key]);
        }
        // the flop and the turn's first decisions have equities and classes
        for key in &LINES[..6] {
            let seat = lines[*key].players.iter().find(|p| !p.out).unwrap();
            assert!(seat.eq.is_some() && seat.cats.is_some(), "{key}");
        }
        // every action leads to a line of its own, whoever folded
        for (key, line) in &lines {
            for a in 0..line.actions.len() {
                let next = match key.as_str() {
                    "" => format!("a{a}"),
                    key => format!("{key},a{a}"),
                };
                let deep = line.street == 2 && key.rsplit(",").next() != Some("c");
                assert!(deep || lines.contains_key(&next), "{next}");
            }
        }
        assert_eq!(lines["a1,a0,a0"].kind, "terminal_fold");
        // the turn split by its card, a number per player
        let turn = &lines["a0,a0,a0,c"];
        assert_eq!(turn.turns.len(), 6);
        assert!(turn.turns.iter().any(|t| t.cards > 0 && t.w.len() == NP));
    }
}

/// With prizes and with a side game too, where EVs count from giving up the
/// pot and EQR goes by what winning it is worth over that.
#[test]
fn a_line_is_what_browse_shows_with_prizes_and_a_side_game() {
    let icm: crate::icm::postflop::PostflopIcm =
        serde_json::from_str(r#"{"payouts":[50,30],"others":[45.0]}"#).unwrap();
    let gains = vec![
        vec![8.0, -4.0, -4.0],
        vec![-2.0, 3.0, -1.0],
        vec![-3.0, -3.0, 6.0],
    ];
    let prizes = solved_for(|t| t.icm = Some(icm.clone()), true, None);
    let side = solved_for(|t| t.side_gains = Some(gains.clone()), true, None);
    for s in [prizes, side] {
        assert!(!s.spot.tree.config.chip_ev());
        let lines = s.report_lines();
        for key in &LINES[..6] {
            check(&s, key, &lines[*key]);
        }
        // the ribbon's EV where a card comes
        let next = &lines["a0,a0,a0"];
        let views = views(&s, "a0,a0,a0");
        for p in 0..NP {
            let hands = &views[0].players[p].hands;
            let w = |h: &crate::query::HandView| h.reach as f64 * h.valid as f64;
            let mass: f64 = hands.iter().map(w).sum();
            let ev: f64 = hands
                .iter()
                .map(|h| w(h) * h.ev.unwrap_or(0.0) as f64)
                .sum::<f64>()
                / mass;
            assert!((next.players[p].ev as f64 - ev).abs() < 5e-3);
        }
    }
}

/// A hand that cannot lose and has the last check gets all that the pot is
/// worth.
#[test]
fn the_best_hand_gets_what_the_pot_is_worth() {
    let icm = serde_json::from_str(r#"{"payouts":[50,30],"others":[45.0]}"#).unwrap();
    let gains = vec![
        vec![8.0, -4.0, -4.0],
        vec![-2.0, 3.0, -1.0],
        vec![-3.0, -3.0, 6.0],
    ];
    for (icm, side_gains) in [(Some(icm), None), (None, Some(gains))] {
        let side = side_gains.is_some();
        let tree = MwTreeConfig {
            icm,
            side_gains,
            ..MwTreeConfig::uniform(30.0, 60.0, &[], &[])
        };
        let spot = MwSpot::new(MwSpotConfig {
            board: "2c3d7h8sKh".into(),
            ranges: ["QQ", "JJ", "KK"].map(String::from),
            tree,
            seats: None,
        });
        let s = MwSolver::new(Arc::new(spot.unwrap()), Storage::F32);
        let view = node_view(&s, &[act(0), act(0)]).unwrap();
        let worth = view.worth.unwrap();
        let mut hands = view.players[2].hands.iter().filter(|h| h.eq.is_some());
        let kings = hands.next().unwrap();
        assert_eq!(kings.eq, Some(1.0));
        assert!((kings.evs.as_ref().unwrap()[0].unwrap() as f64 - worth[2]).abs() < 1e-4);
        // 30 chips and what winning gains, less what the others' wins cost
        let sums = [30.0 + 8.0 + 2.5, 30.0 + 3.0 + 3.5, 30.0 + 6.0 + 2.5];
        assert!(!side || worth == sums, "{worth:?}");
    }
}

/// Two players' reports give no EQR under 2% equity. Browse gives three
/// players one, and so does their report.
#[test]
fn a_seat_with_hardly_any_equity_has_its_eqr() {
    let bets = parse_sizes("75").unwrap();
    let spot = MwSpot::new(MwSpotConfig {
        board: "Ks7h3d".into(),
        // the first player needs the last two deuces
        ranges: ["22", "77", "KK"].map(String::from),
        tree: MwTreeConfig::uniform(30.0, 60.0, &bets, &[]),
        seats: None,
    });
    let mut s = MwSolver::new(Arc::new(spot.unwrap()), Storage::F32);
    (0..12).for_each(|_| s.iterate());
    s.ensure_symmetric();
    let lines = s.report_lines();
    for key in ["", "a0", "a1"] {
        check(&s, key, &lines[key]);
        let seat = &lines[key].players[0];
        assert!(seat.eq.is_some_and(|eq| eq > 0.0 && eq < 0.02), "{seat:?}");
        assert!(seat.eqr.is_some(), "{key}");
    }
}

#[test]
fn a_line_that_is_never_played_can_still_be_read() {
    // the first player always bets: the rest of a check is empty
    let s = solved(true, Some(&[]));
    let lines = s.report_lines();
    assert_eq!(lines[""].freqs, [0.0, 1.0]);
    check(&s, "", &lines[""]);
    check(&s, "a1", &lines["a1"]);
    let never = &lines["a0,a0,a0,c"];
    assert_eq!(never.actions.len(), 2);
    assert!(never.players.iter().all(|p| p.w == 0.0 && p.ev == 0.0));
}
