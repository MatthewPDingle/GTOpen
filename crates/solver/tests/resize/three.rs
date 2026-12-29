use super::{act, card};
use solver::{
    cfr::Algorithm,
    multiway::{
        query::{node_view, walk, MwNodeView},
        tree::*,
        MwSolver, MwSpot, MwSpotConfig,
    },
    parse_sizes,
    query::LockMode,
    tree::{Action, SENTINEL},
    Storage,
};
use std::sync::Arc;

#[path = "three_models.rs"]
mod models;

fn config(board: &str) -> MwSpotConfig {
    let mut tree = MwTreeConfig::uniform(
        30.0,
        100.0,
        &parse_sizes("50").unwrap(),
        &parse_sizes("2.5x").unwrap(),
    );
    tree.stacks = [100.0, 22.0, 80.0];
    tree.allin_threshold = 1.0;
    MwSpotConfig {
        tree,
        board: board.into(),
        ranges: [
            "AA,JJ,88:0.6,AQs,JTs",
            "KK,QQ,77,AKs,T9s:0.7",
            "AA,TT,99,AJs,76s",
        ]
        .map(str::to_string),
        seats: Some(["SB", "BB", "BTN"].map(str::to_string)),
    }
}

fn game(c: MwSpotConfig) -> MwSolver {
    MwSolver::new(Arc::new(MwSpot::new(c).unwrap()), Storage::F32)
}

fn same(a: &MwSpot, i: u32, b: &MwSpot, j: u32) {
    let (x, y) = (&a.tree.nodes[i as usize], &b.tree.nodes[j as usize]);
    assert_eq!(
        (x.kind, x.player, x.street, x.live, x.put),
        (y.kind, y.player, y.street, y.live, y.put)
    );
    assert_eq!(x.num_children, y.num_children);
    if x.kind == KIND_ACTION {
        assert_eq!(a.tree.node_actions(x), b.tree.node_actions(y));
    }
    if x.kind == KIND_TERM_FOLD || x.kind == KIND_TERM_SHOWDOWN {
        for p in 0..NP {
            assert_eq!(a.payoff_table(x, p), b.payoff_table(y, p));
        }
    }
    for k in 0..x.num_children as usize {
        let (u, v) = (a.tree.child(x, k), b.tree.child(y, k));
        if u == SENTINEL {
            assert_eq!(v, SENTINEL);
        } else {
            same(a, u, b, v);
        }
    }
}

#[test]
fn the_same_menus_keep_the_whole_game_including_side_pots() {
    for case in 0..4 {
        let mut c = config("Ks8s4s2c");
        match case {
            1 => {
                c.tree.rake_pct = 0.05;
                c.tree.rake_cap = 2.0;
            }
            2 => {
                c.tree.icm =
                    Some(serde_json::from_str(r#"{"payouts":[50,30,20],"others":[45]}"#).unwrap())
            }
            3 => {
                c.tree.side_gains = Some(vec![
                    vec![4., -2., -2.],
                    vec![-1., 2., -1.],
                    vec![0., -3., 3.],
                ])
            }
            _ => {}
        }
        let s = game(c);
        for path in [
            vec![act(0)],
            vec![act(0), act(0)],
            vec![act(1)],
            vec![act(1), act(0)],
            vec![act(1), act(2)],
            vec![act(1), act(2), act(1)],
            vec![act(1), act(1), act(1), card("Th")],
            vec![act(1), act(0), act(1), card("Td"), act(0)],
        ] {
            let at = walk(&s, &path).unwrap().0;
            let b = s.branch_at(&path).unwrap();
            let spot = b.spot(None, None).unwrap();
            assert_eq!(spot.config.seats, s.spot.config.seats);
            same(&s.spot, at, &spot, 0);
        }
    }
}

#[test]
fn only_this_seat_changes_and_a_short_raise_does_not_reopen() {
    let mut c = config("Ks8s4s2c7d");
    c.tree.add_allin = true;
    let s = game(c);
    // 15, short all-in to 22, call. The original bettor can no longer raise.
    let b = s.branch_at(&[act(1), act(2), act(1)]).unwrap();
    assert!(b
        .takes(&parse_sizes("a").unwrap())
        .unwrap_err()
        .contains("no bet or raise"));
    let b = s.branch_at(&[act(0)]).unwrap();
    assert!(b.takes(&parse_sizes("3x").unwrap()).is_err());
    assert!(b.spot(Some(&parse_sizes("50").unwrap()), Some(1)).is_err());
    let spot = b.spot(Some(&parse_sizes("25 50").unwrap()), None).unwrap();
    let t = &spot.tree;
    assert_eq!(
        t.node_actions(&t.nodes[0]),
        &[Action::Check, Action::Bet(7.5), Action::Bet(15.)]
    );
    let after = &t.nodes[t.child(&t.nodes[0], 0) as usize];
    assert_eq!(
        t.node_actions(after),
        &[Action::Check, Action::Bet(15.), Action::Bet(80.)]
    );
    let facing = s.branch_at(&[act(1), act(0)]).unwrap();
    let new = facing
        .spot(Some(&parse_sizes("3x").unwrap()), None)
        .unwrap();
    assert_eq!(
        new.tree.node_actions(&new.tree.nodes[0]),
        &[Action::Fold, Action::Call(15.), Action::Raise(45.)]
    );
    assert!(s.branch_at(&[act(0), act(0), act(0)]).is_err());
    assert!(s.branch_at(&[act(8)]).is_err());
}

fn actor_ev(v: &MwNodeView) -> f64 {
    let (mut value, mut total) = (0., 0.);
    for h in &v.players[v.player.unwrap() as usize].hands {
        let w = h.valid as f64 * h.reach as f64;
        total += w;
        value += w * h.ev.unwrap_or_default() as f64;
    }
    value / total
}

#[test]
fn browse_mass_counts_both_opponents_even_after_one_folds() {
    for icm in [false, true] {
        let mut c = config("Ks8s4s2c7d");
        if icm {
            c.tree.icm =
                Some(serde_json::from_str(r#"{"payouts":[55,30,15],"others":[31]}"#).unwrap());
        }
        let mut s = game(c);
        // Unequal reaches give a visible error if valid is scaled by only one range.
        s.lock_node(
            &[],
            LockMode::Range {
                freqs: vec![0.4, 0.6],
            },
            "first".into(),
        )
        .unwrap();
        s.lock_node(
            &[act(1)],
            LockMode::Range {
                freqs: vec![0.3, 0.4, 0.3],
            },
            "second".into(),
        )
        .unwrap();
        s.iterate();
        let path = [act(1), act(0)];
        let before = node_view(&s, &path).unwrap();
        let branch = Arc::new(s.branch_at(&path).unwrap());
        let w = branch.worth(|p, best| branch.value(&s, p, best)).unwrap();
        assert!((actor_ev(&before) - w.ev[2]).abs() < 1e-4);
        let spot = branch
            .spot(Some(&parse_sizes("3x").unwrap()), None)
            .unwrap();
        let mut r = branch.solver(spot, Storage::Compressed);
        for _ in 0..120 {
            r.solver.iterate();
        }
        let v = r.view(&[]).unwrap();
        assert_eq!(v.live, [true, false, true]);
        assert_eq!(
            (v.player, v.put, v.pot, v.history.len()),
            (Some(2), before.put, before.pot, 3)
        );
        for p in 0..NP {
            for h in &v.players[p].hands {
                let was = before.players[p]
                    .hands
                    .iter()
                    .find(|f| f.combo == h.combo)
                    .unwrap();
                assert_eq!(h.weight, was.weight);
                assert!((h.reach - was.reach).abs() < 1e-6);
                assert!(
                    (h.valid - was.valid).abs() < 1e-4,
                    "{} {} {}",
                    h.combo,
                    h.valid,
                    was.valid
                );
            }
        }
        let w = r.worth().unwrap();
        assert!((actor_ev(&v) - w.ev[2]).abs() < 1e-4);
        assert!((w.gap - r.solver.progress(0.).exploit_chips).abs() < 1e-4);
        assert_eq!(r.view(&[act(2)]).unwrap().history.len(), 4);
        assert_eq!(s.iteration, 1);
    }
}

#[test]
fn three_player_locks_move_to_the_same_action_and_suit() {
    let mut s = game(config("Ks8s4s2c"));
    s.iterate();
    let path = |card_name| vec![act(1), act(1), act(1), card(card_name)];
    let lock = LockMode::Range {
        freqs: vec![0.2, 0.8],
    };
    s.lock_node(&path("Th"), lock, "river".into()).unwrap();
    assert!(s.branch_at(&[]).err().unwrap().contains("Solve again"));
    s.iterate();
    s.ensure_symmetric();
    let b = Arc::new(s.branch_at(&[]).unwrap());
    assert!(b
        .takes(&parse_sizes("25").unwrap())
        .unwrap_err()
        .contains("missing"));
    let spot = b.spot(Some(&parse_sizes("25 50").unwrap()), None).unwrap();
    let r = b.solver(spot, Storage::F32);
    let mut moved = path("Th");
    moved[0] = act(2);
    let here = r.view(&moved).unwrap();
    let old = node_view(&s, &path("Th")).unwrap();
    assert!(here.locked && old.locked);
    assert!(!r.view(&path("Th")).unwrap().locked);
    for (a, b) in here.players[0].hands.iter().zip(&old.players[0].hands) {
        assert_eq!(
            (a.combo.as_str(), &a.strategy),
            (b.combo.as_str(), &b.strategy)
        );
    }
    for suit in ["Td", "Th"] {
        let b = Arc::new(s.branch_at(&path(suit)).unwrap());
        assert!(b.takes(&parse_sizes("33").unwrap()).is_err());
        let r = b.solver(b.spot(None, None).unwrap(), Storage::F32);
        assert!(r.view(&[]).unwrap().locked);
    }
}

#[test]
fn a_river_resolved_from_the_root_repeats_the_original_strategy() {
    for algo in [Algorithm::Dcfr, Algorithm::PcfrPlus] {
        let mut s = game(config("Ks8s4s2c7d"));
        s.algo = algo;
        for _ in 0..50 {
            s.iterate();
        }
        let b = Arc::new(s.branch_at(&[]).unwrap());
        let mut r = b.solver(
            b.spot(Some(&parse_sizes("50").unwrap()), None).unwrap(),
            Storage::F32,
        );
        assert_eq!(algo, r.solver.algo);
        for _ in 0..50 {
            r.solver.iterate();
        }
        assert_eq!(s.average_strategy(0), r.solver.average_strategy(0));
        assert_eq!(s.exploitability(), r.solver.exploitability());
    }
}

#[test]
fn a_rare_three_player_step_is_not_a_comparison() {
    let mut s = game(config("Ks8s4s2c7d"));
    s.lock_node(
        &[],
        LockMode::Range {
            freqs: vec![0.99, 0.01],
        },
        "rare".into(),
    )
    .unwrap();
    s.iterate();
    assert!(s.rare_step(&[act(1)]).unwrap().is_some());
    assert!(s.rare_step(&[act(0)]).unwrap().is_none());
}

#[test]
fn three_player_model_is_compared() {
    let mut s = game(config("Ks8s4s2c7d"));
    for _ in 0..40 {
        s.iterate();
    }
    let stats = solver::query::PostflopStats {
        cbet: [55.0, 50.0, 45.0],
        fold_to_bet: [50.0, 55.0, 60.0],
        fold_to_pot: Some(60.0),
        raise_bet: 8.0,
        donk: 10.0,
        lead: Some(8.0),
        stab: Some(25.0),
        bet_size: "min".into(),
        bet_pct: Some(50.0),
        contextual_betting: None,
    };
    s.lock_profile(1, &stats, Some(0)).unwrap();
    for _ in 0..10 {
        s.iterate();
    }
    let branch = Arc::new(s.branch_at(&[]).unwrap());
    assert!(branch.has_model());
    let sizes = parse_sizes("25 100").unwrap();
    let mut r = branch.solver(branch.spot(Some(&sizes), None).unwrap(), Storage::F32);
    for _ in 0..40 {
        r.solver.iterate();
    }
    assert!(r.apply_model().unwrap());
    let counts = r.solver.profile_lock_counts();
    assert!(counts[1] > 0 && counts[0] + counts[2] == 0, "{counts:?}");
    let v = r.view(&[act(2)]).unwrap();
    assert_eq!((v.player, v.locked), (Some(1), true));
}
