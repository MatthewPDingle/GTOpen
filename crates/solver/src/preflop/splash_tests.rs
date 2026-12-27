//! Splash pot: money the house puts in the pot before the cards are dealt.
//! Nobody pays it, so the tree and the stacks are those of the game without
//! it and only the pot grows. It is the same game as a big blind ante of
//! that size which the big blind is handed back whatever happens.

use std::sync::{Arc, LazyLock};

use super::{
    equity::{EquityTable, NUM_CLASSES, class_prob},
    *,
};

fn table() -> Arc<EquityTable> {
    static T: LazyLock<Arc<EquityTable>> = LazyLock::new(|| Arc::new(EquityTable::build(200)));
    T.clone()
}

fn cfg(json: serde_json::Value) -> PreflopConfig {
    serde_json::from_value(json).unwrap()
}

fn four(splash: f64, bb_ante: f64) -> PreflopConfig {
    cfg(serde_json::json!({
        "positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.5, 1.0], "stack": 30.0,
        "splash": splash, "bb_ante": bb_ante, "limp": true, "open_raises": [2.5],
        "raise_mults": [3.0], "max_raises": 3, "add_allin": true, "realization": "static",
        "rake_pct": 5.0, "rake_cap": 2.0, "no_flop_no_drop": false
    }))
}

fn step(s: &PreflopSolver, node: usize, label: &str) -> usize {
    let nd = &s.nodes[node];
    let a = nd
        .actions
        .iter()
        .position(|a| a.label.starts_with(label))
        .unwrap_or_else(|| {
            panic!(
                "no {label:?} among {:?}",
                nd.actions.iter().map(|a| &a.label).collect::<Vec<_>>()
            )
        });
    s.child(node, a)
}

fn walk(s: &PreflopSolver, path: &[&str]) -> usize {
    path.iter().fold(0, |node, label| step(s, node, label))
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

#[test]
fn nobody_pays_the_splash_and_the_tree_is_the_same() {
    let c = four(5.0, 0.0);
    let plain = PreflopSolver::new(four(0.0, 0.0), table()).unwrap();
    let s = PreflopSolver::new(c.clone(), table()).unwrap();
    assert_eq!(s.nodes[0].invested, vec![0.0, 0.0, 0.5, 1.0]);
    assert_eq!(s.nodes[0].pot, 6.5);
    assert_eq!(c.left(3, 1.0), 29.0);
    assert_eq!(s.nodes.len(), plain.nodes.len());
    assert_eq!(estimate_tree(&c).unwrap().nodes as usize, s.nodes.len());
    assert_eq!(
        estimate_tree(&c).unwrap().gpu.leaf_terminals,
        estimate_tree(&four(0.0, 0.0)).unwrap().gpu.leaf_terminals
    );
    for (a, b) in s.nodes.iter().zip(&plain.nodes) {
        assert_eq!(a.kind, b.kind);
        assert_eq!(
            a.actions.iter().map(|x| &x.label).collect::<Vec<_>>(),
            b.actions.iter().map(|x| &x.label).collect::<Vec<_>>()
        );
        assert!((a.pot - b.pot - 5.0).abs() < 1e-9);
        assert_eq!(a.invested, b.invested);
        assert!(a.side_pots.is_empty(), "equal stacks never make side pots");
    }
    // A config without a splash is written as it always was.
    let json = serde_json::to_string(&four(0.0, 0.0)).unwrap();
    assert!(!json.contains("splash"), "{json}");
    assert!(
        serde_json::to_string(&c)
            .unwrap()
            .contains("\"splash\":5.0")
    );
}

#[test]
fn the_winner_takes_the_splash_before_the_flop_too_and_it_is_raked() {
    let s = PreflopSolver::new(four(5.0, 0.0), table()).unwrap();
    // BTN opens to 2.5 and takes it: the blinds, the splash and the open.
    // 1.5 of the open was never called; the 7.5 that stays is raked.
    let t = walk(&s, &["Fold", "Raise 2.5", "Fold", "Fold"]);
    let nd = &s.nodes[t];
    assert_eq!((nd.kind, nd.winner, nd.pot), (KIND_FOLD_WIN, 1, 9.0));
    assert!((s.fold_win_rake(nd) - 0.05 * 7.5).abs() < 1e-12);
    let w: Vec<Vec<f32>> = (0..4)
        .map(|_| (0..NUM_CLASSES).map(class_prob).collect())
        .collect();
    let mut v = [0f32; NUM_CLASSES];
    s.terminal_value(t, 1, &w, &mut v);
    // BTN is up the blinds and the splash, less the rake
    assert!((v[0] as f64 - (6.5 - 0.375)).abs() < 1e-5, "{}", v[0]);
    s.terminal_value(t, 3, &w, &mut v);
    assert!((v[0] as f64 + 1.0).abs() < 1e-6);
    // A walk: the big blind collects the splash.
    let t = walk(&s, &["Fold", "Fold", "Fold"]);
    let nd = &s.nodes[t];
    assert_eq!((nd.kind, nd.winner, nd.pot), (KIND_FOLD_WIN, 3, 6.5));
    assert!((s.fold_win_rake(nd) - 0.05 * 6.0).abs() < 1e-12);
    // A flop: the pot the players split, and the rake, count the splash.
    let t = walk(&s, &["Fold", "Raise 2.5", "Fold", "Call"]);
    let nd = &s.nodes[t];
    assert_eq!((nd.kind, nd.pot), (KIND_POT_SHARE, 10.5));
}

/// A splash and a big blind ante of the same size build the same pot over
/// the same stacks. Only the big blind's result differs, by the ante it did
/// not have to pay, whatever happens: so the two solves agree.
#[test]
fn same_game_as_a_big_blind_ante_nobody_had_to_pay() {
    let mut splash = PreflopSolver::new(four(3.0, 0.0), table()).unwrap();
    let mut ante = PreflopSolver::new(four(0.0, 3.0), table()).unwrap();
    assert_eq!(splash.nodes.len(), ante.nodes.len());
    let w = weights(4);
    let (mut a, mut b) = ([0f32; NUM_CLASSES], [0f32; NUM_CLASSES]);
    for node in 0..splash.nodes.len() {
        if splash.nodes[node].kind == KIND_ACTION {
            continue;
        }
        assert!((splash.nodes[node].pot - ante.nodes[node].pot).abs() < 1e-9);
        for p in 0..4 {
            let prob: f64 = (0..4)
                .filter(|&q| q != p)
                .map(|q| w[q].iter().sum::<f32>() as f64)
                .product();
            let shift = prob * if p == 3 { 3.0 } else { 0.0 };
            splash.terminal_value(node, p, &w, &mut a);
            ante.terminal_value(node, p, &w, &mut b);
            for h in 0..NUM_CLASSES {
                assert!(
                    (a[h] as f64 - shift - b[h] as f64).abs() < 1e-5,
                    "node {node} seat {p} class {h}: {} vs {}",
                    a[h],
                    b[h]
                );
            }
        }
    }
    // Regrets are differences between actions, so a constant drops out:
    // step for step the two solves match to float noise, which starts at
    // one part in ten million and grows as near-zero regrets cross at
    // different moments (see bb_ante_tests); this stops well before that.
    splash.prune = false;
    ante.prune = false;
    for _ in 0..12 {
        splash.iterate();
        ante.iterate();
    }
    let (ra, rb) = (splash.arena_snapshot().0, ante.arena_snapshot().0);
    let worst = ra
        .iter()
        .zip(&rb)
        .map(|(x, y)| (x - y).abs())
        .fold(0.0f32, f32::max);
    assert!(worst < 1e-3, "regrets differ beyond float noise: {worst}");
    for node in (0..splash.nodes.len()).filter(|&i| splash.nodes[i].kind == KIND_ACTION) {
        let (x, y) = (splash.average_strategy(node), ante.average_strategy(node));
        let mean = x.iter().zip(&y).map(|(x, y)| (x - y).abs()).sum::<f32>() / x.len() as f32;
        assert!(
            mean < 1e-3,
            "node {node}: strategies differ by {mean} on average"
        );
    }
    let (x, y) = (splash.evs(), ante.evs());
    for p in 0..4 {
        let paid = if p == 3 { 3.0 } else { 0.0 };
        assert!(
            (x[p] - paid - y[p]).abs() < 1e-3,
            "seat {p}: {} vs {}",
            x[p],
            y[p]
        );
    }
}

/// The learned flop values see the pot, the stacks and the ranges, never who
/// put the money in: a splash and a big blind ante get the same corrections.
#[test]
fn learned_values_price_the_splash_as_pot() {
    let corrections = |splash: f64, bb_ante: f64| {
        let mut c = four(splash, bb_ante);
        c.realization = "leafnet".into();
        c.card_removal = true;
        let mut s = PreflopSolver::new(c, table()).unwrap();
        for _ in 0..5 {
            s.iterate();
        }
        assert!(s.refresh_leaf_values().unwrap().priced > 3);
        s.leaf_terminals().unwrap().2.to_vec()
    };
    let (splash, ante) = (corrections(3.0, 0.0), corrections(0.0, 3.0));
    assert!(
        splash.iter().any(|c| c.abs() > 1e-3),
        "the net corrects something"
    );
    let worst = splash
        .iter()
        .zip(&ante)
        .map(|(x, y)| (x - y).abs())
        .fold(0f32, f32::max);
    assert!(worst < 1e-4, "corrections differ by {worst} of the pot");
}

#[test]
fn side_pots_put_the_splash_in_the_main_pot() {
    let three = |stacks: [f64; 3], opens: &[f64]| {
        cfg(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0],
            "stack": stacks.iter().cloned().fold(0.0, f64::max), "stacks": stacks, "splash": 4.0,
            "open_raises": opens, "raise_mults": [3.0], "max_raises": 3,
            "add_allin": true, "realization": "raw"
        }))
    };
    // Everyone all-in: 10 from each plus the splash in the main pot, the
    // rest between the two deep stacks.
    let s = PreflopSolver::new(three([30.0, 10.0, 30.0], &[2.5]), table()).unwrap();
    let nd = &s.nodes[walk(&s, &["All-in 30", "Call all-in 10", "Call 30"])];
    assert_eq!(nd.invested, vec![30.0, 10.0, 30.0]);
    assert_eq!(nd.side_pots, vec![(34.0, 0b111), (40.0, 0b101)]);
    assert_eq!(nd.pot, 74.0);
    // Heads-up with a short big blind: the extra chips come back, the splash stays.
    let c = cfg(serde_json::json!({
        "positions": ["SB", "BB"], "posts": [0.5, 1.0], "stack": 40.0, "stacks": [40.0, 25.0],
        "splash": 4.0, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 2,
        "add_allin": true, "realization": "raw"
    }));
    let s = PreflopSolver::new(c, table()).unwrap();
    let nd = &s.nodes[walk(&s, &["All-in 25", "Call"])];
    assert_eq!((nd.invested.clone(), nd.pot), (vec![25.0, 25.0], 54.0));
    assert!(nd.side_pots.is_empty());
}

/// Whatever the hand, the seats together end up with the splash, less the rake.
#[test]
fn payoffs_hand_out_the_splash_net_of_rake() {
    let c = cfg(serde_json::json!({
        "positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.5, 1.0],
        "stack": 30.0, "stacks": [12.0, 30.0, 6.0, 20.0], "ante": 0.1, "splash": 2.5,
        "limp": true, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3,
        "add_allin": true, "realization": "static",
        "rake_pct": 5.0, "rake_cap": 3.0, "no_flop_no_drop": false
    }));
    let s = PreflopSolver::new(c.clone(), table()).unwrap();
    assert_eq!(estimate_tree(&c).unwrap().nodes as usize, s.nodes.len());
    let w = weights(4);
    let probability: f64 = w.iter().map(|w| w.iter().sum::<f32>() as f64).product();
    let (mut layered, mut folds) = (0, 0);
    let mut v = [0f32; NUM_CLASSES];
    for (node, nd) in s.nodes.iter().enumerate() {
        if nd.kind == KIND_ACTION {
            continue;
        }
        assert!((nd.invested.iter().sum::<f64>() + 2.5 - nd.pot).abs() < 1e-9);
        let rake = match nd.kind {
            KIND_FOLD_WIN => {
                folds += 1;
                s.fold_win_rake(nd)
            }
            _ if !nd.side_pots.is_empty() => {
                layered += 1;
                let in_pots: f64 = nd.side_pots.iter().map(|p| p.0).sum();
                assert!(
                    (in_pots - nd.pot).abs() < 1e-9,
                    "pots {in_pots} vs {}",
                    nd.pot
                );
                s.rake_of(nd.pot)
            }
            // the static skew on other pots is the model's own approximation
            _ => continue,
        };
        let mut total = 0.0;
        for p in 0..4 {
            s.terminal_value(node, p, &w, &mut v);
            total += (0..NUM_CLASSES)
                .map(|h| v[h] as f64 * w[p][h] as f64)
                .sum::<f64>();
        }
        assert!(
            (total - probability * (2.5 - rake)).abs() < 1e-4 * probability.max(1e-3),
            "node {node}: seats net {total}, splash less rake {}",
            probability * (2.5 - rake)
        );
    }
    assert!(layered > 0 && folds > 0);
}

#[test]
fn refused_where_it_makes_no_sense() {
    let err = |c: PreflopConfig| PreflopSolver::new(c, table()).err().unwrap();
    assert!(err(four(-1.0, 0.0)).contains("splash"));
    let mut nan = four(0.0, 0.0);
    nan.splash = f64::NAN;
    assert!(err(nan).contains("splash"));
    let mut c = cfg(serde_json::json!({
        "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 20.0,
        "splash": 2.0, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3,
        "add_allin": true, "realization": "balanced",
        "icm": {"payouts": [50.0, 30.0, 20.0], "field": [20.0, 20.0]}
    }));
    assert!(err(c.clone()).contains("tournament payouts"));
    c.splash = 0.0;
    assert!(PreflopSolver::new(c, table()).is_ok());
}

#[test]
fn saves_in_its_own_format_and_loads_back() {
    for (i, c) in [four(5.0, 0.0), four(5.0, 1.0)].into_iter().enumerate() {
        let path =
            std::env::temp_dir().join(format!("gtopen-splash-{}-{i}.gtop", std::process::id()));
        let mut s = PreflopSolver::new(c, table()).unwrap();
        s.iterate();
        s.save_game(path.to_str().unwrap()).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(b"GTOPREFLOPA\n"));
        let mut loaded = PreflopSolver::load_game(path.to_str().unwrap(), table()).unwrap();
        assert_eq!(loaded.cfg.splash, 5.0);
        assert_eq!(loaded.nodes[0].pot, s.nodes[0].pot);
        assert_eq!(loaded.arena_snapshot(), s.arena_snapshot());
        s.iterate();
        loaded.iterate();
        assert_eq!(s.arena_snapshot(), loaded.arena_snapshot());
        // the same bytes under an older format's name are refused
        let mut bad = bytes;
        bad[10] = b'9';
        std::fs::write(&path, bad).unwrap();
        assert!(
            PreflopSolver::load_game(path.to_str().unwrap(), table())
                .err()
                .unwrap()
                .contains("v10")
        );
        std::fs::remove_file(path).unwrap();
    }
    // A game without a splash keeps the format it always had.
    let path = std::env::temp_dir().join(format!("gtopen-splash-{}-none.gtop", std::process::id()));
    let s = PreflopSolver::new(four(0.0, 0.0), table()).unwrap();
    s.save_game(path.to_str().unwrap()).unwrap();
    assert!(!std::fs::read(&path).unwrap().starts_with(b"GTOPREFLOPA\n"));
    std::fs::remove_file(path).unwrap();
}

/// A flop sent on to the postflop solver starts from the pot with the splash in it.
#[test]
fn a_flop_sent_postflop_has_the_splash_in_its_pot() {
    let c = cfg(serde_json::json!({
        "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 100.0,
        "splash": 10.0, "limp": true, "open_raises": [3.0], "raise_mults": [3.0],
        "max_raises": 2, "realization": "balanced"
    }));
    let mut s = PreflopSolver::new(c, table()).unwrap();
    for _ in 0..30 {
        s.iterate();
    }
    // BTN raises to 3, SB folds, BB calls: 3 + 3 + 0.5 + the splash.
    let labels = ["Raise 3", "Fold", "Call"];
    let mut path = Vec::new();
    let mut node = 0;
    for label in labels {
        let a = s.nodes[node]
            .actions
            .iter()
            .position(|a| a.label.starts_with(label))
            .unwrap();
        path.push(a);
        node = s.child(node, a);
    }
    let out = s.export_spot(&path).unwrap();
    assert!((out.pot_bb - 16.5).abs() < 1e-9, "{}", out.pot_bb);
    assert!(
        (out.eff_stack_bb - 97.0).abs() < 1e-9,
        "{}",
        out.eff_stack_bb
    );
}
