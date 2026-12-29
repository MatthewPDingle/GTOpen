//! Seats that may not limp in a game with limps (`no_limp_seats`): with no
//! raise in, they raise or fold. The usual case is a tournament where only the
//! small blind limps.

use super::{
    cold_call_tests::{game, menu, seat_a_station, table, walk},
    equity::NUM_CLASSES,
    *,
};

/// 6-max with a big blind ante. `barred` seats may not limp.
fn six(limp: bool, barred: &[usize]) -> PreflopConfig {
    serde_json::from_value(serde_json::json!({
        "positions": ["UTG", "HJ", "CO", "BTN", "SB", "BB"],
        "posts": [0.0, 0.0, 0.0, 0.0, 0.5, 1.0], "stack": 30.0, "bb_ante": 1.0, "limp": limp,
        "open_raises": [2.2], "raise_mults": [3.0], "limper_extra": 1.0,
        "max_raises": 3, "add_allin": true, "realization": "static", "no_limp_seats": barred
    }))
    .unwrap()
}

/// Three players and short stacks, few enough to solve.
fn three(barred: &[usize]) -> PreflopConfig {
    serde_json::from_value(serde_json::json!({
        "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 20.0, "bb_ante": 1.0,
        "limp": true, "open_raises": [2.2], "raise_mults": [3.0], "max_raises": 3,
        "add_allin": true, "realization": "static", "no_limp_seats": barred
    }))
    .unwrap()
}

const SB_ONLY: [usize; 4] = [0, 1, 2, 3];

#[test]
fn only_the_small_blind_limps() {
    let s = game(six(true, &SB_ONLY));
    for folds in 0..4 {
        assert_eq!(menu(&s, &vec!["fold"; folds]), ["fold", "raise", "jam"]);
    }
    let folded = ["fold"; 4];
    assert_eq!(menu(&s, &folded), ["fold", "call", "raise", "jam"]);
    let line = |rest: &[&'static str]| [&folded[..], rest].concat();
    // the big blind checks or raises, and the limper may call that
    assert_eq!(menu(&s, &line(&["call"])), ["check", "raise", "jam"]);
    let raised = line(&["call", "raise"]);
    assert_eq!(menu(&s, &raised), ["fold", "call", "raise", "jam"]);
    // a raise is called as ever, by any seat
    assert!(menu(&s, &["raise"]).contains(&"call".into()));
}

/// Everywhere in the tree: a barred seat lacks the call exactly where nobody
/// has raised, and the size estimate counts the same tree.
#[test]
fn only_limps_are_gone_and_the_size_estimate_agrees() {
    let nodes = |limp, barred: &[usize]| {
        let cfg = six(limp, barred);
        let s = game(cfg.clone());
        assert_eq!(estimate_tree(&cfg).unwrap().nodes as usize, s.nodes.len());
        for (i, nd) in s.nodes.iter().enumerate().filter(|(_, nd)| nd.kind == 0) {
            let has = |kind: &str| nd.actions.iter().any(|a| a.kind == kind);
            let me = nd.actor as usize;
            let gone = nd.raises == 0 && (!limp || barred.contains(&me)) && !has("check");
            assert_eq!(gone, !has("call") && !has("check"), "node {i}");
        }
        s.nodes.len()
    };
    let (all, small_blind, none) = (nodes(true, &[]), nodes(true, &SB_ONLY), nodes(false, &[]));
    assert!(all > 5 * small_blind, "{all} {small_blind}");
    // the SB's limp is all it adds to a game without limps
    assert!(small_blind > none && small_blind < none + 50);
    // every seat that could limp barred: a game without limps
    assert_eq!(nodes(true, &[0, 1, 2, 3, 4]), none);
    assert_eq!(nodes(false, &SB_ONLY), none);
    // any other seats: the BTN and the SB
    assert!((small_blind..all).contains(&nodes(true, &[0, 1, 2])));
}

#[test]
fn a_barred_seat_keeps_what_is_not_a_limp() {
    // a stack no bigger than the blind has nothing but its all-in call
    let mut short = six(true, &SB_ONLY);
    short.stacks = Some(vec![1.0, 30.0, 30.0, 30.0, 30.0, 30.0]);
    let s = game(short);
    assert_eq!(menu(&s, &[]), ["fold", "call"]);
    assert_eq!(s.nodes[0].actions[1].label, "Call all-in 1");
    // equal blinds: the SB owes nothing and checks
    let mut equal = three(&[0, 1]);
    equal.posts = vec![0.0, 1.0, 1.0];
    assert_eq!(menu(&game(equal), &["fold"]), ["check", "raise", "jam"]);
}

#[test]
fn settings_nobody_can_open_with_are_refused() {
    let refused = |cfg: PreflopConfig| {
        assert!(estimate_tree(&cfg).is_err());
        PreflopSolver::new(cfg, table()).err().unwrap()
    };
    let err = refused(six(true, &[6]));
    assert!(err.contains("no_limp_seats index 6"), "{err}");
    // no raise, and a limp left only to the big blind, which has nothing to call
    let mut stuck = three(&[0, 1]);
    (stuck.open_raises, stuck.add_allin) = (vec![], false);
    assert!(refused(stuck.clone()).contains("no legal opening actions"));
    stuck.call_only_seats = vec![0, 1, 2];
    assert!(refused(stuck.clone()).contains("no way to enter"));
    // with the SB's limp there is a game, where the BTN can only fold
    (stuck.no_limp_seats, stuck.call_only_seats) = (vec![0], vec![]);
    let mut s = game(stuck);
    assert_eq!(menu(&s, &[]), ["fold"]);
    (0..50).for_each(|_| s.iterate());
    assert!(s.gaps_and_evs().0.iter().all(|g| g.is_finite()));
}

/// A player model that would limp folds those hands, as in a game without limps.
#[test]
fn a_player_model_folds_the_limps_it_may_not_make() {
    let shares = |barred: &[usize]| {
        let mut cfg = six(true, barred);
        // the station is on seat 1 of four
        (cfg.positions, cfg.posts) = (
            ["CO", "BTN", "SB", "BB"].map(String::from).to_vec(),
            vec![0.0, 0.0, 0.5, 1.0],
        );
        let mut s = game(cfg);
        s.iterate();
        seat_a_station(&mut s);
        let node = walk(&s, &["fold"]);
        let sigma = s.average_strategy(node);
        let share = |kind: &str| -> f32 {
            (s.nodes[node].actions.iter().enumerate())
                .filter(|(_, a)| a.kind == kind)
                .map(|(a, _)| sigma[a * NUM_CLASSES..][..NUM_CLASSES].iter().sum::<f32>())
                .sum()
        };
        (share("fold"), share("call"))
    };
    let ((fold, limp), (fold_barred, limp_barred)) = (shares(&[]), shares(&[0, 1]));
    assert!(limp > 10.0 && limp_barred == 0.0, "{limp} {limp_barred}");
    assert!((fold + limp - fold_barred).abs() < 1.0);
}

#[test]
fn it_solves_and_is_not_offered_to_the_pool() {
    let solved = |barred: &[usize]| {
        let mut s = game(three(barred));
        (0..600).for_each(|_| s.iterate());
        let gaps = s.gaps_and_evs().0;
        assert!(gaps.iter().sum::<f64>() < 0.02, "{gaps:?}");
        s
    };
    let share = |s: &PreflopSolver| {
        let mut path = Vec::new();
        for kind in ["fold", "call", "check"] {
            let node = path.iter().fold(0, |n, &a| s.child(n, a));
            let actions = &s.nodes[node].actions;
            path.push(actions.iter().position(|a| a.kind == kind).unwrap());
        }
        s.share_situation(&path)
    };
    assert!(share(&solved(&[])).is_ok());
    let err = share(&solved(&[0])).err().unwrap();
    assert!(err.contains("limp"), "{err}");
}

#[test]
fn saves_in_its_own_format_and_loads_back() {
    let path = std::env::temp_dir().join(format!("gtopen-limps-{}.gtop", std::process::id()));
    let name = path.to_str().unwrap();
    let saved = |cfg: PreflopConfig| {
        let mut s = game(cfg);
        s.iterate();
        s.save_game(name).unwrap();
        (s, std::fs::read(&path).unwrap())
    };
    // with cold calls off as well or not
    for no_cold_call_seats in [vec![], vec![1]] {
        let mut cfg = three(&[0]);
        cfg.no_cold_call_seats = no_cold_call_seats.clone();
        let (mut s, bytes) = saved(cfg);
        assert!(bytes.starts_with(b"GTOPREFLOPI\n"), "older versions refuse");
        let mut back = PreflopSolver::load_game(name, table()).unwrap();
        assert_eq!(back.cfg.no_limp_seats, [0]);
        assert_eq!(back.cfg.no_cold_call_seats, no_cold_call_seats);
        s.iterate();
        back.iterate();
        assert_eq!(s.arena_snapshot(), back.arena_snapshot());
        // the same bytes under an older format's name are refused
        let mut older = bytes;
        older[10] = b'H';
        std::fs::write(&path, older).unwrap();
        let err = PreflopSolver::load_game(name, table()).err().unwrap();
        assert!(err.contains("v18"), "{err}");
    }
    // limps for everyone: the file is the one it always was
    let (_, bytes) = saved(three(&[]));
    assert!(!bytes.starts_with(b"GTOPREFLOPI\n"));
    assert!(!String::from_utf8_lossy(&bytes[..2000]).contains("no_limp"));
    std::fs::remove_file(path).unwrap();
}
