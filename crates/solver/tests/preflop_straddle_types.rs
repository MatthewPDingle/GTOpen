//! Straddle set-ups beyond the single UTG straddle (`PreflopConfig::straddle`):
//! several straddles from UTG, a straddle from the button or another seat,
//! and both orders of action around a button straddle.
//!
//! cargo test --release -p solver --test preflop_straddle_types

use std::sync::{Arc, LazyLock};

use solver::preflop::{
    PreflopConfig, PreflopSolver, StraddleSetup, equity::EquityTable, estimate_tree,
};

fn eq() -> Arc<EquityTable> {
    static TABLE: LazyLock<Arc<EquityTable>> = LazyLock::new(|| {
        let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../cache/preflop_eq169.bin");
        let b = std::fs::read(p).unwrap();
        Arc::new(EquityTable::load_or_build(
            p,
            u32::from_le_bytes(b[..4].try_into().unwrap()),
        ))
    });
    TABLE.clone()
}

const SIX: [&str; 6] = ["UTG", "HJ", "CO", "BTN", "SB", "BB"];
const BTN: usize = 3;

/// Six players, 40 bb, limps allowed. `straddles` is (seat, amount) in
/// posting order; opens are double the last straddle.
fn config(straddles: &[(usize, f64)], utg_first: bool) -> PreflopConfig {
    let mut posts = vec![0.0, 0.0, 0.0, 0.0, 0.5, 1.0];
    for &(seat, amount) in straddles {
        posts[seat] = amount;
    }
    let open = 2.0 * straddles[straddles.len() - 1].1;
    let seats: Vec<usize> = straddles.iter().map(|s| s.0).collect();
    serde_json::from_value(serde_json::json!({
        "positions": SIX, "posts": posts, "stack": 40,
        "straddle": {"seats": seats, "utg_first": utg_first},
        "limp": true, "open_raises": [open], "raise_mults": [2], "max_raises": 2,
        "add_allin": false, "realization": "raw"}))
    .unwrap()
}

fn step(s: &PreflopSolver, path: &mut Vec<usize>, kind: &str, to: f64) {
    let v = s.node_view(path).unwrap();
    let action = v
        .actions
        .iter()
        .position(|a| a.kind == kind && (kind == "fold" || (a.to - to).abs() < 1e-9))
        .unwrap_or_else(|| panic!("missing {kind} {to}: {:?}", v.actions));
    path.push(action);
}

fn actor(s: &PreflopSolver, path: &[usize]) -> usize {
    s.node_view(path).unwrap().actor.expect("a seat to act")
}

/// Everyone limps round to the last straddler: returns the seats in the
/// order they acted and leaves `path` at the last straddler's option.
fn limp_round(s: &PreflopSolver, path: &mut Vec<usize>, to: f64) -> Vec<usize> {
    let mut order = Vec::new();
    for _ in 0..s.n - 1 {
        order.push(actor(s, path));
        step(s, path, "call", to);
    }
    order.push(actor(s, path));
    order
}

#[test]
fn double_straddle_from_utg() {
    let cfg = config(&[(0, 2.0), (1, 4.0)], false);
    assert_eq!(cfg.first_to_act(), 2);
    assert_eq!(cfg.preflop_order(), vec![2, 3, 4, 5, 0, 1]);
    assert_eq!(cfg.unraised_winner(), Some(1));
    let s = PreflopSolver::new(cfg, eq()).unwrap();

    // the first straddler has 2 in and faces 4: no free look
    let mut path = vec![];
    for _ in 0..4 {
        step(&s, &mut path, "call", 4.0);
    }
    assert_eq!(actor(&s, &path), 0);
    let v = s.node_view(&path).unwrap();
    assert!(v.actions.iter().any(|a| a.kind == "fold"));
    assert!(v.actions.iter().any(|a| a.kind == "call" && a.to == 4.0));
    assert!(!v.actions.iter().any(|a| a.kind == "check"));

    // the last straddler has the option: check or raise to at least 8
    let mut path = vec![];
    assert_eq!(limp_round(&s, &mut path, 4.0), vec![2, 3, 4, 5, 0, 1]);
    let v = s.node_view(&path).unwrap();
    assert!(v.actions.iter().any(|a| a.kind == "check"));
    assert!(v.actions.iter().any(|a| a.kind == "raise" && a.to == 8.0));
    assert!(!v.actions.iter().any(|a| a.kind == "fold"));
    step(&s, &mut path, "check", 4.0);
    let v = s.node_view(&path).unwrap();
    assert_eq!(v.kind, "pot_share");
    assert!((v.pot - 24.0).abs() < 1e-9);
    // after the flop the blinds act first and nobody else moves
    assert_eq!(s.postflop_order(), vec![4, 5, 0, 1, 2, 3]);
}

#[test]
fn triple_straddle_from_utg() {
    let cfg = config(&[(0, 2.0), (1, 4.0), (2, 8.0)], false);
    assert_eq!(cfg.preflop_order(), vec![3, 4, 5, 0, 1, 2]);
    let s = PreflopSolver::new(cfg, eq()).unwrap();
    let mut path = vec![];
    assert_eq!(limp_round(&s, &mut path, 8.0), vec![3, 4, 5, 0, 1, 2]);
    let v = s.node_view(&path).unwrap();
    assert!(v.actions.iter().any(|a| a.kind == "check"));
    assert!(v.actions.iter().any(|a| a.kind == "raise" && a.to == 16.0));
    // everyone folds: the last straddler wins the blinds and both straddles
    let mut path = vec![];
    for _ in 0..5 {
        step(&s, &mut path, "fold", 0.0);
    }
    let v = s.node_view(&path).unwrap();
    assert_eq!(v.kind, "fold_win");
    assert_eq!(s.nodes[s.walk(&path).unwrap().0].winner, 2);
    assert!((v.pot - 15.5).abs() < 1e-9);
}

#[test]
fn button_straddle_small_blind_acts_first() {
    let cfg = config(&[(BTN, 2.0)], false);
    assert_eq!(cfg.preflop_order(), vec![4, 5, 0, 1, 2, 3]);
    assert_eq!(cfg.unraised_winner(), Some(BTN));
    let s = PreflopSolver::new(cfg, eq()).unwrap();
    let mut path = vec![];
    // the small blind opens the action and may raise first in
    assert_eq!(actor(&s, &path), 4);
    assert!(
        s.node_view(&path)
            .unwrap()
            .actions
            .iter()
            .any(|a| a.kind == "raise" && a.to == 4.0)
    );
    assert_eq!(limp_round(&s, &mut path, 2.0), vec![4, 5, 0, 1, 2, 3]);
    let v = s.node_view(&path).unwrap();
    assert!(v.actions.iter().any(|a| a.kind == "check"));
    assert!(v.actions.iter().any(|a| a.kind == "raise" && a.to == 4.0));
    // the button raises its option: action runs clockwise from the button
    step(&s, &mut path, "raise", 4.0);
    for seat in [4, 5, 0, 1, 2] {
        assert_eq!(actor(&s, &path), seat);
        step(&s, &mut path, "call", 4.0);
    }
    assert_eq!(s.node_view(&path).unwrap().kind, "pot_share");
    // the button is still last after the flop (sorting by post size, as
    // the plain blinds are, would have put it third)
    assert_eq!(s.postflop_order(), vec![4, 5, 0, 1, 2, 3]);

    let mut path = vec![];
    for _ in 0..5 {
        step(&s, &mut path, "fold", 0.0);
    }
    assert_eq!(s.node_view(&path).unwrap().kind, "fold_win");
    assert_eq!(s.nodes[s.walk(&path).unwrap().0].winner as usize, BTN);
}

#[test]
fn button_straddle_utg_acts_first() {
    let cfg = config(&[(BTN, 2.0)], true);
    assert_eq!(cfg.first_to_act(), 0);
    assert_eq!(cfg.preflop_order(), vec![0, 1, 2, 4, 5, 3]);
    assert_eq!(cfg.unraised_winner(), Some(BTN));
    let s = PreflopSolver::new(cfg, eq()).unwrap();

    // limped round: the button is passed over and acts after the blinds
    let mut path = vec![];
    assert_eq!(limp_round(&s, &mut path, 2.0), vec![0, 1, 2, 4, 5, 3]);
    assert!(
        s.node_view(&path)
            .unwrap()
            .actions
            .iter()
            .any(|a| a.kind == "check")
    );
    // the button raises: the others answer in the same order
    step(&s, &mut path, "raise", 4.0);
    for seat in [0, 1, 2, 4, 5] {
        assert_eq!(actor(&s, &path), seat);
        step(&s, &mut path, "call", 4.0);
    }
    assert_eq!(s.node_view(&path).unwrap().kind, "pot_share");

    // UTG opens: still the blinds before the button
    let mut path = vec![];
    step(&s, &mut path, "raise", 4.0);
    for seat in [1, 2, 4, 5, 3] {
        assert_eq!(actor(&s, &path), seat);
        step(&s, &mut path, "call", 4.0);
    }
    assert_eq!(s.node_view(&path).unwrap().kind, "pot_share");

    // the big blind raises the limpers: the button is next, then the rest
    let mut path = vec![];
    for seat in [0, 1, 2, 4] {
        assert_eq!(actor(&s, &path), seat);
        step(&s, &mut path, "call", 2.0);
    }
    assert_eq!(actor(&s, &path), 5);
    step(&s, &mut path, "raise", 4.0);
    for seat in [3, 0, 1, 2, 4] {
        assert_eq!(actor(&s, &path), seat);
        step(&s, &mut path, "call", 4.0);
    }
    assert_eq!(s.node_view(&path).unwrap().kind, "pot_share");
    assert_eq!(s.postflop_order(), vec![4, 5, 0, 1, 2, 3]);
}

#[test]
fn straddle_from_another_seat() {
    // the cutoff straddles: the button acts first, the cutoff last
    let cfg = config(&[(2, 3.0)], false);
    assert_eq!(cfg.preflop_order(), vec![3, 4, 5, 0, 1, 2]);
    let s = PreflopSolver::new(cfg, eq()).unwrap();
    let mut path = vec![];
    assert_eq!(limp_round(&s, &mut path, 3.0), vec![3, 4, 5, 0, 1, 2]);
    assert!(
        s.node_view(&path)
            .unwrap()
            .actions
            .iter()
            .any(|a| a.kind == "raise" && a.to == 6.0)
    );
    // the same seat with UTG starting: it waits for the blinds
    let cfg = config(&[(2, 3.0)], true);
    assert_eq!(cfg.preflop_order(), vec![0, 1, 3, 4, 5, 2]);
    let s = PreflopSolver::new(cfg, eq()).unwrap();
    let mut path = vec![];
    assert_eq!(limp_round(&s, &mut path, 3.0), vec![0, 1, 3, 4, 5, 2]);
}

#[test]
fn postflop_export_keeps_every_seat_in_its_place() {
    for utg_first in [false, true] {
        let s = PreflopSolver::new(config(&[(BTN, 2.0)], utg_first), eq()).unwrap();
        // small blind against the button: the button has position
        let mut path = vec![];
        loop {
            let seat = actor(&s, &path);
            match seat {
                4 => step(&s, &mut path, "call", 2.0),
                BTN => break,
                _ => step(&s, &mut path, "fold", 0.0),
            }
        }
        step(&s, &mut path, "check", 2.0);
        let ex = s.export_spot(&path).unwrap();
        assert_eq!((ex.oop_pos.as_str(), ex.ip_pos.as_str()), ("SB", "BTN"));
        assert_eq!(ex.pot_bb, 5.0);
        assert_eq!(ex.eff_stack_bb, 38.0);
        // UTG against the button: the button still has position
        let mut path = vec![];
        loop {
            let seat = actor(&s, &path);
            match seat {
                0 => step(&s, &mut path, "call", 2.0),
                BTN => break,
                _ => step(&s, &mut path, "fold", 0.0),
            }
        }
        step(&s, &mut path, "check", 2.0);
        let ex = s.export_spot(&path).unwrap();
        assert_eq!((ex.oop_pos.as_str(), ex.ip_pos.as_str()), ("UTG", "BTN"));
    }
}

#[test]
fn validates_seats_amounts_and_opens() {
    let ok = config(&[(0, 2.0), (1, 4.0)], false);
    assert!(estimate_tree(&ok).is_ok());
    let bad = |edit: &dyn Fn(&mut PreflopConfig)| {
        let mut cfg = ok.clone();
        edit(&mut cfg);
        estimate_tree(&cfg).unwrap_err()
    };
    // both ways of writing a straddle at once
    bad(&|c| c.utg_straddle = true);
    // a blind cannot straddle, a seat cannot straddle twice, somebody must
    for seats in [vec![0, 4], vec![5], vec![0, 0], vec![], vec![6]] {
        bad(&|c| c.straddle.as_mut().unwrap().seats = seats.clone());
    }
    // one straddle on the first seat has its own, older setting
    for utg_first in [false, true] {
        let err = bad(&|c| {
            c.posts[1] = 0.0;
            c.open_raises = vec![4.0];
            c.straddle = Some(StraddleSetup {
                seats: vec![0],
                utg_first,
            });
        });
        assert!(err.contains("utg_straddle"), "{err}");
    }
    // UTG can only start the action around a single straddle
    bad(&|c| c.straddle.as_mut().unwrap().utg_first = true);
    // each straddle is at least double the post before it
    assert!(bad(&|c| c.posts[0] = 1.5).contains("at least 2"));
    assert!(bad(&|c| c.posts[1] = 3.0).contains("at least 4"));
    bad(&|c| c.posts[1] = f64::NAN);
    // no other posts, blinds in the last two seats
    bad(&|c| c.posts[2] = 1.0);
    bad(&|c| c.posts[4] = 0.0);
    bad(&|c| c.posts[4] = 1.5);
    // a first raise is at least double the last straddle (or all-in)
    assert!(bad(&|c| c.open_raises = vec![6.0]).contains("at least 8"));
    bad(&|c| c.open_raises_by_seat = Some(vec![vec![], vec![], vec![7.0], vec![], vec![], vec![]]));
    // an uncapped straddle is fine
    let mut big = ok.clone();
    big.posts[1] = 10.0;
    big.open_raises = vec![20.0];
    assert!(estimate_tree(&big).is_ok());
    // three players: the only straddle seat is the first, the older setting
    let three: PreflopConfig = serde_json::from_value(serde_json::json!({
        "positions": ["BTN", "SB", "BB"], "posts": [2, 0.5, 1], "stack": 40,
        "straddle": {"seats": [0]}, "limp": true, "open_raises": [4], "raise_mults": [2],
        "max_raises": 2, "add_allin": false, "realization": "raw"}))
    .unwrap();
    assert!(estimate_tree(&three).is_err());
}

#[test]
fn estimator_agrees_and_older_games_do_not_carry_the_setting() {
    for cfg in [
        config(&[(0, 2.0), (1, 4.0)], false),
        config(&[(0, 2.0), (1, 4.0), (2, 8.0)], false),
        config(&[(BTN, 2.0)], false),
        config(&[(BTN, 2.0)], true),
        config(&[(2, 3.0)], false),
    ] {
        let estimate = estimate_tree(&cfg).unwrap();
        let s = PreflopSolver::new(cfg.clone(), eq()).unwrap();
        assert_eq!(estimate.nodes, s.nodes.len() as u64);
        let json = serde_json::to_value(&cfg).unwrap();
        assert_eq!(
            serde_json::from_value::<PreflopConfig>(json)
                .unwrap()
                .straddle,
            cfg.straddle
        );
    }
    // a game without the setting is written exactly as before
    let plain: PreflopConfig = serde_json::from_value(serde_json::json!({
        "positions": SIX, "posts": [2, 0, 0, 0, 0.5, 1], "utg_straddle": true, "stack": 40,
        "limp": true, "open_raises": [4], "raise_mults": [2], "max_raises": 2,
        "add_allin": false, "realization": "raw"}))
    .unwrap();
    assert!(plain.straddle.is_none());
    assert!(
        serde_json::to_value(&plain)
            .unwrap()
            .get("straddle")
            .is_none()
    );
    assert_eq!(plain.preflop_order(), vec![1, 2, 3, 4, 5, 0]);
    assert_eq!(plain.straddle_seats(), &[0]);
}

#[test]
fn save_and_reload_keep_the_game() {
    for (i, cfg) in [
        config(&[(0, 2.0), (1, 4.0)], false),
        config(&[(BTN, 2.0)], true),
    ]
    .into_iter()
    .enumerate()
    {
        let path = std::env::temp_dir().join(format!(
            "gtopen-straddle-types-{}-{i}.gtop",
            std::process::id()
        ));
        let first = cfg.first_to_act();
        let mut s = PreflopSolver::new(cfg, eq()).unwrap();
        s.iterate();
        s.save_game(path.to_str().unwrap()).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(b"GTOPREFLOP9\n"));
        let mut loaded = PreflopSolver::load_game(path.to_str().unwrap(), eq()).unwrap();
        assert_eq!(loaded.cfg.straddle, s.cfg.straddle);
        assert_eq!(loaded.arena_snapshot(), s.arena_snapshot());
        assert_eq!(loaded.node_view(&[]).unwrap().actor, Some(first));
        s.iterate();
        loaded.iterate();
        assert_eq!(s.arena_snapshot(), loaded.arena_snapshot());
        // the same bytes under an older format's name are refused
        let mut bad = bytes;
        bad[10] = b'8';
        std::fs::write(&path, bad).unwrap();
        assert!(
            PreflopSolver::load_game(path.to_str().unwrap(), eq())
                .err()
                .unwrap()
                .contains("v9")
        );
        std::fs::remove_file(path).unwrap();
    }
}

/// A solve of each new game settles: nobody can gain much by changing
/// their play, and with no rake the seats' results add up to nothing.
#[test]
fn every_set_up_solves() {
    for cfg in [
        config(&[(0, 2.0), (1, 4.0)], false),
        config(&[(BTN, 2.0)], false),
        config(&[(BTN, 2.0)], true),
    ] {
        let mut cfg = cfg;
        cfg.positions.drain(1..3); // four players keep the solve short
        cfg.posts.drain(1..3);
        let setup = cfg.straddle.as_mut().unwrap();
        if setup.seats == [0, 1] {
            cfg.posts = vec![2.0, 4.0, 0.5, 1.0];
        } else {
            setup.seats = vec![1];
            cfg.posts = vec![0.0, 2.0, 0.5, 1.0];
        }
        cfg.stack = 20.0;
        let mut s = PreflopSolver::new(cfg, eq()).unwrap();
        for _ in 0..150 {
            s.iterate();
        }
        let (gaps, evs) = s.gaps_and_evs();
        assert!(gaps.iter().all(|g| *g < 0.01), "not settled: {gaps:?}");
        assert!(evs.iter().sum::<f64>().abs() < 1e-3, "evs {evs:?}");
    }
}
