//! Side games (stand-up, squid, a prize for one seat): what winning a pot is
//! worth on top of the pot. The tree, the chips and the rake are those of the
//! game without one.

use std::sync::{Arc, OnceLock};

use super::{
    equity::{class_index, class_prob, EquityTable, NUM_CLASSES},
    *,
};
use crate::side_game::SideGame;

fn table() -> Arc<EquityTable> {
    static T: OnceLock<Arc<EquityTable>> = OnceLock::new();
    T.get_or_init(|| Arc::new(EquityTable::build(200))).clone()
}

fn cfg(json: serde_json::Value) -> PreflopConfig {
    serde_json::from_value(json).unwrap()
}

fn with(mut c: PreflopConfig, game: SideGame) -> PreflopConfig {
    c.side_game = Some(game);
    c
}

fn stand_up(amount: f64, standing: &[bool]) -> SideGame {
    SideGame::StandUp {
        amount,
        standing: standing.to_vec(),
    }
}

/// CO, BTN, SB and BB with rake, 30 bb deep.
fn four(realization: &str) -> PreflopConfig {
    cfg(serde_json::json!({
        "positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.5, 1.0], "stack": 30.0,
        "limp": true, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3,
        "add_allin": true, "realization": realization, "card_removal": realization == "leafnet",
        "rake_pct": 5.0, "rake_cap": 2.0, "no_flop_no_drop": false
    }))
}

fn walk(s: &PreflopSolver, path: &[&str]) -> (usize, Vec<usize>) {
    let (mut node, mut steps) = (0, Vec::new());
    for label in path {
        let a = s.nodes[node]
            .actions
            .iter()
            .position(|a| a.label.starts_with(label))
            .unwrap_or_else(|| panic!("no {label:?}"));
        steps.push(a);
        node = s.child(node, a);
    }
    (node, steps)
}

fn weights(n: usize) -> Vec<Vec<f32>> {
    (0..n)
        .map(|p| {
            (0..NUM_CLASSES)
                .map(|h| class_prob(h) * ((h * 7 + p * 17) % 23 + 1) as f32 / 25.0)
                .collect()
        })
        .collect()
}

fn mass(w: &[Vec<f32>], but: usize) -> f64 {
    (0..w.len())
        .filter(|&q| q != but)
        .map(|q| w[q].iter().sum::<f32>() as f64)
        .product()
}

/// Every seat's value at `node`, summed over its hands.
fn totals(s: &PreflopSolver, node: usize, w: &[Vec<f32>]) -> Vec<f64> {
    let mut v = [0f32; NUM_CLASSES];
    (0..w.len())
        .map(|p| {
            s.terminal_value(node, p, w, &mut v);
            (0..NUM_CLASSES).map(|h| v[h] as f64 * w[p][h] as f64).sum()
        })
        .collect()
}

/// A side game for next to nothing is the game without one, on every kind of
/// pot: rake, side pots, flops by formula and by both learned nets.
#[test]
fn a_side_game_for_nothing_changes_nothing() {
    let mut deep = four("leafnet");
    deep.leaf_net_3p = Some("v1".into());
    deep.stack = 60.0;
    let mut short = four("static");
    short.stacks = Some(vec![12.0, 30.0, 6.0, 20.0]);
    let mut ante = four("balanced");
    ante.ante = 0.1;
    ante.card_removal = true;
    for c in [deep, short, ante, four("raw")] {
        let name = format!("{} {:?}", c.realization, c.stacks);
        let mut plain = PreflopSolver::new(c.clone(), table()).unwrap();
        let tiny = with(c.clone(), stand_up(1e-7, &[true, false, true, true]));
        assert_eq!(
            estimate_tree(&tiny).unwrap().nodes,
            estimate_tree(&c).unwrap().nodes
        );
        let mut side = PreflopSolver::new(tiny, table()).unwrap();
        assert_eq!(side.nodes.len(), plain.nodes.len());
        if c.realization == "leafnet" {
            for s in [&mut plain, &mut side] {
                for _ in 0..3 {
                    s.iterate();
                }
                assert!(s.refresh_leaf_values().unwrap().priced > 3);
                assert!(s.refresh_leaf3_values().unwrap().priced > 1);
            }
        }
        let w = weights(4);
        let (mut a, mut b) = ([0f32; NUM_CLASSES], [0f32; NUM_CLASSES]);
        for (node, nd) in plain.nodes.iter().enumerate() {
            if nd.kind == KIND_ACTION {
                continue;
            }
            for p in 0..4 {
                plain.terminal_value(node, p, &w, &mut a);
                side.terminal_value(node, p, &w, &mut b);
                let worst = a
                    .iter()
                    .zip(&b)
                    .map(|(x, y)| (x - y).abs())
                    .fold(0f32, f32::max);
                assert!(
                    worst as f64 <= 2e-5 * nd.pot.max(1.0) * mass(&w, p),
                    "{name}: node {node} seat {p}: {worst}"
                );
            }
        }
    }
}

/// The winner's gain and everybody else's loss at a pot won before the flop.
#[test]
fn a_pot_won_before_the_flop_sits_the_winner_down() {
    let c = with(four("balanced"), stand_up(3.0, &[true, true, false, true]));
    let s = PreflopSolver::new(c, table()).unwrap();
    let w: Vec<Vec<f32>> = (0..4)
        .map(|_| (0..NUM_CLASSES).map(class_prob).collect())
        .collect();
    let value = |node: usize, p: usize| {
        let mut v = [0f32; NUM_CLASSES];
        s.terminal_value(node, p, &w, &mut v);
        v[0] as f64
    };
    // BTN takes the blinds, less the rake: three of four stand and one sits
    // down, so 4 x 3 / 3 for BTN and half that from the other two standing
    let (node, _) = walk(&s, &["Fold", "Raise 2.5", "Fold", "Fold"]);
    let rake = s.fold_win_rake(&s.nodes[node]);
    for (p, want) in [(0, -2.0), (1, 1.5 - rake + 4.0), (2, -0.5), (3, -1.0 - 2.0)] {
        assert!((value(node, p) - want).abs() < 1e-5, "seat {p}");
    }
    // SB sits already: its pot changes nothing for anyone
    let (node, _) = walk(&s, &["Fold", "Fold", "Raise", "Fold"]);
    let nd = &s.nodes[node];
    assert_eq!((nd.kind, nd.winner), (KIND_FOLD_WIN, 2));
    assert!((value(node, 0)).abs() < 1e-6 && (value(node, 3) + 1.0).abs() < 1e-6);
}

/// All in for the pot: a split pot sits nobody down.
#[test]
fn a_split_all_in_pays_nobody() {
    let c = with(four("balanced"), stand_up(6.0, &[true; 4]));
    let s = PreflopSolver::new(c, table()).unwrap();
    let (node, _) = walk(&s, &["Fold", "All-in", "Fold", "Call"]);
    let only = |class: usize| {
        let mut v = vec![0f32; NUM_CLASSES];
        v[class] = 1.0;
        v
    };
    let any: Vec<f32> = (0..NUM_CLASSES).map(class_prob).collect();
    // aces against aces: the pot after rake is split, and nearly nothing else happens
    let (aces, kings) = (class_index(12, 12, false), class_index(11, 11, false));
    let nd = &s.nodes[node];
    let half = (nd.pot - s.rake_of(nd.pot)) / 2.0 - 30.0;
    let w = vec![any.clone(), only(aces), any.clone(), only(aces)];
    let mut v = [0f32; NUM_CLASSES];
    s.terminal_value(node, 1, &w, &mut v);
    assert!(
        (v[aces] as f64 - half).abs() < 0.35,
        "{} vs {half}",
        v[aces]
    );
    s.terminal_value(node, 0, &w, &mut v); // folded: loses 2 bb whenever somebody wins
    assert!(v[0] > -0.15, "{}", v[0]);
    // aces against kings: 6 for the winner, 2 less for the loser
    let w = vec![any.clone(), only(aces), any, only(kings)];
    s.terminal_value(node, 1, &w, &mut v);
    let won = (v[aces] as f64 - half) / (nd.pot - s.rake_of(nd.pot) + 8.0) + 0.5;
    // half + (win - 1/2) (pot + 8) + 2 for the middle of the gain and the loss
    assert!((won - 0.82 - 2.0 / 67.0).abs() < 0.02, "{won}");
    s.terminal_value(node, 0, &w, &mut v);
    assert!((v[0] + 2.0).abs() < 0.05, "{}", v[0]);
}

/// Whatever the hand, all seats together lose exactly the rake: what the
/// side game gives one it takes from the others. (A flop priced with a lean
/// for position is a shade off for the seats that folded: they take the
/// other two's chances range against range.)
#[test]
fn the_seats_together_pay_the_rake_and_nothing_else() {
    let mut short = four("raw");
    short.stacks = Some(vec![12.0, 30.0, 6.0, 20.0]);
    short.ante = 0.1;
    let games = [
        stand_up(3.0, &[true; 4]),
        stand_up(3.0, &[false, true, true, false]),
        SideGame::Squid {
            amount: 2.0,
            held: vec![0, 2, 0, 0],
            raised_from: 3,
            raised_amount: 5.0,
            pots_left: None,
        },
        SideGame::Squid {
            amount: 2.0,
            held: vec![0, 1, 0, 4],
            raised_from: 0,
            raised_amount: 0.0,
            pots_left: Some(3),
        },
        SideGame::SeatPrize {
            amount: 10.0,
            seat: 2,
        },
    ];
    let w = weights(4);
    let all: f64 = w.iter().map(|w| w.iter().sum::<f32>() as f64).product();
    for c in [four("raw"), short] {
        for game in &games {
            let s = PreflopSolver::new(with(c.clone(), game.clone()), table()).unwrap();
            let plain = PreflopSolver::new(c.clone(), table()).unwrap();
            let (mut worst_two, mut worst_more) = (0f64, 0f64);
            for (node, nd) in s.nodes.iter().enumerate() {
                if nd.kind == KIND_ACTION {
                    continue;
                }
                let rake = match nd.kind {
                    KIND_FOLD_WIN => s.fold_win_rake(nd),
                    _ => s.rake_of(nd.pot),
                };
                let sum = |s: &PreflopSolver| totals(s, node, &w).iter().sum::<f64>() / all;
                if nd.kind == KIND_FOLD_WIN || nd.live.count_ones() == 2 {
                    worst_two = worst_two.max((sum(&s) + rake).abs());
                } else {
                    // the chips of three or more are only as exact as their table
                    worst_more = worst_more.max((sum(&s) - sum(&plain)).abs());
                }
            }
            // three or more: who else wins is range against range, a shade off
            let most = game
                .gains(4)
                .iter()
                .flatten()
                .fold(0f64, |m, x| m.max(x.abs()));
            assert!(worst_two < 2e-3, "{game:?}: {worst_two} bb");
            assert!(worst_more < 0.1 * most, "{game:?}: {worst_more} bb");
        }
    }
}

/// While everyone in the hand stands, without rake, a stand-up game is a
/// splash pot of n x / (s - 1) for everyone, less the same amount whatever a
/// seat does: the learned flop values, the regrets and the strategies agree.
#[test]
fn with_everyone_standing_it_is_a_splash_pot() {
    let mut c = four("leafnet");
    c.leaf_net_3p = Some("v1".into());
    (c.rake_pct, c.stack, c.add_allin) = (0.0, 120.0, false);
    let mut splash = c.clone();
    splash.splash = 8.0;
    let mut splash = PreflopSolver::new(splash, table()).unwrap();
    // 4 x 6 / (4 - 1)
    let mut side = PreflopSolver::new(with(c, stand_up(6.0, &[true; 4])), table()).unwrap();
    assert!(side
        .nodes
        .iter()
        .all(|nd| { nd.kind == KIND_ACTION || nd.invested.iter().all(|&x| x < 119.0) }));
    for s in [&mut splash, &mut side] {
        s.prune = false;
        for _ in 0..12 {
            s.iterate();
        }
        assert!(s.refresh_leaf_values().unwrap().priced > 3);
        assert!(s.refresh_leaf3_values().unwrap().priced > 1);
    }
    let far = |a: &[f32], b: &[f32]| {
        a.iter()
            .zip(b)
            .map(|(x, y)| (x - y).abs())
            .fold(0f32, f32::max)
    };
    let worst = far(
        splash.leaf_terminals().unwrap().2,
        side.leaf_terminals().unwrap().2,
    );
    assert!(worst < 2e-3, "flop values differ by {worst} of the pot");
    for node in (0..side.nodes.len()).filter(|&i| side.nodes[i].kind == KIND_ACTION) {
        let (x, y) = (splash.average_strategy(node), side.average_strategy(node));
        let mean = x.iter().zip(&y).map(|(x, y)| (x - y).abs()).sum::<f32>() / x.len() as f32;
        assert!(mean < 2e-3, "node {node}: {mean} on average");
    }
    let (x, y) = (splash.evs(), side.evs());
    for p in 0..4 {
        // each seat is out 6 bb x 4 / (4 x 3) = 2 bb whenever another wins
        assert!((x[p] - 2.0 - y[p]).abs() < 5e-3, "seat {p}: {x:?} {y:?}");
    }
}

/// A flop goes on with what it is worth to its players, in their order.
#[test]
fn a_flop_sent_postflop_takes_the_side_game_along() {
    let c = with(
        four("balanced"),
        SideGame::SeatPrize {
            amount: 8.0,
            seat: 1,
        },
    );
    let mut s = PreflopSolver::new(c, table()).unwrap();
    for _ in 0..5 {
        s.iterate();
    }
    // the BB acts first after the flop, the button (whose prize it is) last
    let (_, path) = walk(&s, &["Fold", "Raise 2.5", "Fold", "Call"]);
    let out = s.export_spot(&path).unwrap();
    assert_eq!((out.oop_pos.as_str(), out.ip_pos.as_str()), ("BB", "BTN"));
    assert_eq!((out.pot_bb, out.rake_pct), (5.5, 5.0));
    assert_eq!(out.side_gains, Some(vec![vec![0.0, 0.0], vec![-2.0, 6.0]]));
    let (_, path) = walk(&s, &["Fold", "Raise 2.5", "Call", "Call"]);
    let out = s.export_spot_3way(&path).unwrap();
    assert_eq!(
        out.side_gains.unwrap(),
        vec![vec![0.0; 3], vec![0.0; 3], vec![-2.0, -2.0, 6.0]]
    );
    let view = s
        .node_view(&walk(&s, &["Fold", "Raise 2.5", "Fold", "Call"]).1)
        .unwrap();
    let estimate = view.continuation.unwrap();
    let rake = s.rake_of(5.5);
    assert!((estimate.unallocated_bb - rake).abs() < 0.1, "{estimate:?}");
    assert!(estimate.note.contains("side game"));
    // nothing of it in a game without
    let plain = PreflopSolver::new(four("balanced"), table()).unwrap();
    assert!(plain.side.is_none() && plain.icm.is_none());
    assert!(!serde_json::to_string(&plain.cfg)
        .unwrap()
        .contains("side_game"));
}

#[test]
fn saves_in_its_own_format_and_loads_back() {
    let path = std::env::temp_dir().join(format!("gtopen-side-{}.gtop", std::process::id()));
    let name = path.to_str().unwrap();
    let mut c = with(four("balanced"), stand_up(3.0, &[true, false, true, true]));
    c.splash = 2.0;
    let mut s = PreflopSolver::new(c.clone(), table()).unwrap();
    s.iterate();
    s.save_game(name).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"GTOPREFLOPF\n"));
    let mut loaded = PreflopSolver::load_game(name, table()).unwrap();
    assert_eq!(
        (loaded.cfg.side_game.clone(), loaded.cfg.splash),
        (c.side_game, 2.0)
    );
    s.iterate();
    loaded.iterate();
    assert_eq!(s.arena_snapshot(), loaded.arena_snapshot());
    // the same bytes under an older format's name are refused
    for old in *b"9ACDE" {
        let mut bad = bytes.clone();
        bad[10] = old;
        std::fs::write(&path, bad).unwrap();
        assert!(PreflopSolver::load_game(name, table())
            .err()
            .unwrap()
            .contains("v15"));
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn refused_where_it_makes_no_sense() {
    let err = |c: PreflopConfig| PreflopSolver::new(c, table()).err().unwrap();
    assert!(err(with(four("balanced"), stand_up(3.0, &[true; 3]))).contains("4 seats"));
    assert!(err(with(four("balanced"), stand_up(-3.0, &[true; 4]))).contains("amount"));
    let mut prizes = with(four("balanced"), stand_up(3.0, &[true; 4]));
    prizes.rake_pct = 0.0;
    prizes.icm = serde_json::from_value(
        serde_json::json!({"payouts": [50.0, 30.0, 20.0], "field": [20.0, 20.0]}),
    )
    .unwrap();
    assert!(err(prizes).contains("tournament payouts"));
}
