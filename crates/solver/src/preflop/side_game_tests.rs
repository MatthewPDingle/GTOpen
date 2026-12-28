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
                .unwrap()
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

// ---- seven-deuce: the prize goes with the winner's cards ----

fn seven_deuce(amount: f64, suited: bool, everyone: bool) -> SideGame {
    SideGame::SevenDeuce {
        amount,
        suited,
        everyone,
    }
}

/// 7-2 offsuit and suited.
fn sevens() -> [usize; 2] {
    [class_index(5, 0, false), class_index(5, 0, true)]
}

/// What the prize adds to every hand of seat `p` at `node`, per unit of the
/// others' reach.
fn prize(
    side: &PreflopSolver,
    plain: &PreflopSolver,
    node: usize,
    p: usize,
    w: &[Vec<f32>],
) -> Vec<f64> {
    let (mut a, mut b) = ([0f32; NUM_CLASSES], [0f32; NUM_CLASSES]);
    side.terminal_value(node, p, w, &mut a);
    plain.terminal_value(node, p, w, &mut b);
    let mut prob = [0f64; NUM_CLASSES];
    side.others_reach(p, w, &mut prob);
    (0..NUM_CLASSES)
        .map(|h| (a[h] - b[h]) as f64 / prob[h])
        .collect()
}

fn pair(c: PreflopConfig, game: SideGame) -> (PreflopSolver, PreflopSolver) {
    (
        PreflopSolver::new(with(c.clone(), game), table()).unwrap(),
        PreflopSolver::new(c, table()).unwrap(),
    )
}

/// The winner is paid when it holds 7-2, by everyone dealt in: the players
/// who folded pay by the chance that it does, given their own cards.
#[test]
fn seven_deuce_is_paid_when_everyone_folds() {
    let mut c = four("balanced");
    c.card_removal = true;
    let any: Vec<Vec<f32>> = vec![(0..NUM_CLASSES).map(class_prob).collect(); 4];
    let [off, suited] = sevens();
    for (counts, of) in [(true, 16.0), (false, 12.0)] {
        let (s, plain) = pair(c.clone(), seven_deuce(5.0, counts, true));
        let (node, _) = walk(&s, &["Fold", "Raise 2.5", "Fold", "Fold"]);
        let won = prize(&s, &plain, node, 1, &any);
        assert!((won[off] - 15.0).abs() < 1e-4, "{}", won[off]);
        assert!((won[suited] - if counts { 15.0 } else { 0.0 }).abs() < 1e-4);
        assert!(won[class_index(12, 12, false)].abs() < 1e-4);
        for p in [0, 2, 3] {
            let paid = prize(&s, &plain, node, p, &any);
            // of the 1,225 hands the button can hold beside two aces
            let aces = paid[class_index(12, 12, false)];
            assert!((aces + 5.0 * of / 1225.0).abs() < 1e-4, "seat {p}: {aces}");
            // a seven and a deuce leave it fewer of them
            assert!(paid[off] > 0.75 * aces, "{} {aces}", paid[off]);
        }
    }
    // only players who did not fold pay: nobody is left to
    let (s, plain) = pair(c, seven_deuce(5.0, true, false));
    let (node, _) = walk(&s, &["Fold", "Raise 2.5", "Fold", "Fold"]);
    for p in 0..4 {
        assert!(prize(&s, &plain, node, p, &any).iter().all(|&x| x == 0.0));
    }
}

/// All in: 7-2 is paid as often as it wins the pot alone.
#[test]
fn seven_deuce_all_in_is_paid_by_the_cards() {
    let [off, suited] = sevens();
    let aces = class_index(12, 12, false);
    let only = |class: usize| {
        let mut v = vec![0f32; NUM_CLASSES];
        v[class] = 1.0;
        v
    };
    let any: Vec<f32> = (0..NUM_CLASSES).map(class_prob).collect();
    for (everyone, payers) in [(true, 3.0), (false, 1.0)] {
        let (s, plain) = pair(four("balanced"), seven_deuce(4.0, true, everyone));
        let (node, _) = walk(&s, &["Fold", "All-in", "Fold", "Call"]);
        let w = vec![any.clone(), only(off), any.clone(), only(aces)];
        let won = prize(&s, &plain, node, 1, &w)[off] / (4.0 * payers);
        assert!((0.07..0.16).contains(&won), "7-2 beats aces {won}");
        // the aces and, if they pay, the players who folded lose just that
        let aces_lose = prize(&s, &plain, node, 3, &w)[aces];
        assert!((aces_lose + 4.0 * won).abs() < 1e-3, "{aces_lose}");
        for p in [0, 2] {
            let x = prize(&s, &plain, node, p, &w)[aces];
            assert!((x + if everyone { 4.0 * won } else { 0.0 }).abs() < 1e-3);
        }
        // 7-2 against itself is a split far more often than not
        let w = vec![any.clone(), only(off), any.clone(), only(suited)];
        let won = prize(&s, &plain, node, 1, &w)[off];
        assert!(won < 4.0 * payers * 0.1, "{won}");
    }
    // three players: between what it has against either and against both at once
    let (s, plain) = pair(four("balanced"), seven_deuce(4.0, true, true));
    let (node, _) = walk(&s, &["Fold", "All-in", "Call", "Call"]);
    let kings = class_index(11, 11, false);
    let w = vec![any.clone(), only(off), only(kings), only(aces)];
    let won = prize(&s, &plain, node, 1, &w)[off] / 12.0;
    assert!((0.03..0.12).contains(&won), "{won}");
}

/// What the prize gives one player it takes from the others, on every kind of
/// pot, and at a flop with chips behind 7-2 takes more than its cards win.
#[test]
fn seven_deuce_adds_up_to_nothing() {
    let w = weights(4);
    let all: f64 = w.iter().map(|w| w.iter().sum::<f32>() as f64).product();
    let mut short = four("raw");
    short.stacks = Some(vec![12.0, 30.0, 6.0, 20.0]);
    short.ante = 0.1;
    let mut blockers = four("balanced");
    blockers.card_removal = true;
    for (c, everyone) in [
        (four("raw"), true),
        (short, true),
        (blockers.clone(), true),
        (blockers, false),
    ] {
        let (s, plain) = pair(c, seven_deuce(5.0, true, everyone));
        let (mut two, mut more, mut most) = (0f64, 0f64, 0f64);
        for (node, nd) in s.nodes.iter().enumerate() {
            if nd.kind == KIND_ACTION {
                continue;
            }
            let (a, b) = (totals(&s, node, &w), totals(&plain, node, &w));
            let sum = a.iter().zip(&b).map(|(x, y)| x - y).sum::<f64>().abs() / all;
            let gross = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).sum::<f64>() / all;
            most = most.max(gross);
            if nd.kind == KIND_FOLD_WIN || nd.live.count_ones() == 2 {
                two = two.max(sum);
            } else {
                more = more.max(sum);
            }
        }
        assert!(most > 0.05, "{most}");
        // several players' chances are put together range by range
        // and with blockers a flop's average leaves out the cards 7-2 holds
        let near = if s.cfg.card_removal { 0.02 } else { 1e-4 };
        assert!(two < near * most, "two players: {two} of {most} bb");
        assert!(more < 0.04 * most, "more: {more} of {most} bb");
        if !everyone {
            continue;
        }
        let (flop, _) = walk(&s, &["Fold", "Raise 2.5", "Fold", "Call"]);
        let stake = &s.seven_deuce.as_ref().unwrap().stakes;
        let stake = stake.iter().find(|x| x.node == flop as u32).unwrap();
        if s.cfg.stacks.is_none() {
            assert_eq!(stake.decided, seven_deuce::Decided::Flop);
            let [off, _] = sevens();
            let won = prize(&s, &plain, flop, 1, &w)[off] / 15.0;
            assert!((0.33..0.65).contains(&won), "{won}");
        }
    }
}

/// A prize for next to nothing is the game without one, learned flop values
/// included, and a real one is worth raising 7-2 for.
#[test]
fn seven_deuce_brings_seven_deuce_into_the_pot() {
    let mut c = four("leafnet");
    c.leaf_net_3p = Some("v1".into());
    c.limp = false;
    let solve = |game: Option<SideGame>| {
        let mut c = c.clone();
        c.side_game = game;
        let mut s = PreflopSolver::new(c, table()).unwrap();
        for round in 0..60 {
            if round % 10 == 5 {
                s.refresh_leaf_values().unwrap();
                s.refresh_leaf3_values().unwrap();
            }
            s.iterate();
        }
        s
    };
    let (plain, tiny, five) = (
        solve(None),
        solve(Some(seven_deuce(1e-7, true, true))),
        solve(Some(seven_deuce(5.0, true, true))),
    );
    assert!(tiny.side.is_none() && tiny.icm.is_none());
    let (btn, _) = walk(&plain, &["Fold"]);
    let folds = |s: &PreflopSolver, h: usize| s.average_strategy(btn)[h] as f64;
    for h in 0..NUM_CLASSES {
        assert!(
            (folds(&plain, h) - folds(&tiny, h)).abs() < 1e-3,
            "class {h}"
        );
    }
    let [off, suited] = sevens();
    assert!(folds(&plain, off) > 0.9, "{}", folds(&plain, off));
    assert!(folds(&five, off) < 0.05 && folds(&five, suited) < 0.05);
    let evs = five.evs();
    let paid = plain.evs().iter().sum::<f64>();
    assert!((evs.iter().sum::<f64>() - paid).abs() < 0.05, "{evs:?}");
}

#[test]
fn seven_deuce_saves_exports_and_refuses() {
    let game = seven_deuce(5.0, false, false);
    let text = serde_json::to_string(&game).unwrap();
    assert!(text.contains(r#""kind":"seven_deuce""#), "{text}");
    assert_eq!(serde_json::from_str::<SideGame>(&text).unwrap(), game);
    assert_eq!(
        serde_json::from_str::<SideGame>(r#"{"kind":"seven_deuce","amount":5}"#).unwrap(),
        seven_deuce(5.0, true, true)
    );
    let path = std::env::temp_dir().join(format!("gtopen-72-{}.gtop", std::process::id()));
    let name = path.to_str().unwrap();
    let c = with(four("balanced"), game.clone());
    let mut s = PreflopSolver::new(c, table()).unwrap();
    s.iterate();
    s.save_game(name).unwrap();
    assert!(std::fs::read(&path).unwrap().starts_with(b"GTOPREFLOPF\n"));
    let mut loaded = PreflopSolver::load_game(name, table()).unwrap();
    assert_eq!(loaded.cfg.side_game, Some(game.clone()));
    s.iterate();
    loaded.iterate();
    assert_eq!(s.arena_snapshot(), loaded.arena_snapshot());
    std::fs::remove_file(path).unwrap();
    // a flop takes the prize along: here only the players on it pay
    let (_, steps) = walk(&s, &["Fold", "Raise 2.5", "Fold", "Call"]);
    let out = s.export_spot(&steps).unwrap();
    assert!(out.side_gains.is_none());
    let sent = |gain, suited| {
        Some(crate::seven_deuce::SevenDeucePrize {
            gain,
            pay: 5.0,
            suited,
        })
    };
    assert_eq!(out.seven_deuce, sent(5.0, false));
    let all = with(four("balanced"), seven_deuce(5.0, true, true));
    let all = PreflopSolver::new(all, table()).unwrap();
    assert_eq!(all.export_seven_deuce(), sent(15.0, true));
    let none = PreflopSolver::new(four("balanced"), table()).unwrap();
    assert_eq!(none.export_seven_deuce(), None);
    // the solver for three players does not know it, and the flop says so
    assert!(all.export_side_note().unwrap().contains("seven-deuce"));
    let estimate = s.node_view(&steps).unwrap().continuation.unwrap();
    assert!(estimate.note.contains("seven-deuce"));
    assert!(
        (estimate.unallocated_bb - s.rake_of(5.5)).abs() < 0.1,
        "{estimate:?}"
    );
    let err = |c: PreflopConfig| PreflopSolver::new(c, table()).err().unwrap();
    assert!(err(with(four("balanced"), seven_deuce(0.0, true, true))).contains("amount"));
    let mut prizes = with(four("balanced"), game);
    prizes.rake_pct = 0.0;
    prizes.icm = serde_json::from_value(
        serde_json::json!({"payouts": [50.0, 30.0, 20.0], "field": [20.0, 20.0]}),
    )
    .unwrap();
    assert!(err(prizes).contains("tournament payouts"));
}
