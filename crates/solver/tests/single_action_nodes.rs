//! Single-action nodes (`na == 1`, e.g. forced checks) store no regret or
//! strategy rows, and remaining check-down streets with no betting options
//! collapse into action-free runouts. Every solve must match the legacy layout
//! (`single_action_rows: Some(true)`) exactly.

use std::sync::Arc;

use solver::{
    game::Dealt,
    tree::{
        parse_sizes, StreetSizing, TreeConfig, KIND_ACTION, KIND_CHANCE, KIND_TERM_SHOWDOWN,
        NO_DATA,
    },
    Algorithm, LockMode, PathStep, Solver, Spot, SpotConfig, Storage,
};

fn sizing(bet: &str, raise: &str) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    }
}

fn turn_bench_config(single_action_rows: Option<bool>) -> SpotConfig {
    let mut cfg: SpotConfig = serde_json::from_str(include_str!("../../../bench_spot.json"))
        .expect("bench_spot.json parses");
    cfg.board = "Ks7h2dQh".to_string();
    cfg.tree.single_action_rows = single_action_rows;
    cfg
}

fn flop_small_config(single_action_rows: Option<bool>) -> SpotConfig {
    SpotConfig {
        board: "KsQs2d".to_string(),
        range_oop: "TT,99,88,AKs,AQs,JTs,T9s".to_string(),
        range_ip: "QQ,JJ,TT,AKs,KQs,QJs,98s".to_string(),
        tree: TreeConfig {
            starting_pot: 60.0,
            effective_stack: 180.0,
            oop: [sizing("50", "60"), sizing("75", ""), sizing("75", "")],
            ip: [sizing("50", "60"), sizing("75", ""), sizing("75", "")],
            single_action_rows,
            ..Default::default()
        },
    }
}

fn assert_solvers_match_bit_exact(compact: &mut Solver, legacy: &mut Solver, label: &str) {
    compact.ensure_symmetric();
    legacy.ensure_symmetric();

    let e_c = compact.exploitability();
    let e_l = legacy.exploitability();
    assert_eq!(
        e_c.to_bits(),
        e_l.to_bits(),
        "{label}: exploitability mismatch ({e_c} vs {e_l})"
    );

    // Every action node strategy matches bit-for-bit when the trees share node numbering.
    assert_eq!(compact.spot.tree.nodes.len(), legacy.spot.tree.nodes.len());
    for (i, (nc, nl)) in compact
        .spot
        .tree
        .nodes
        .iter()
        .zip(&legacy.spot.tree.nodes)
        .enumerate()
    {
        assert_eq!(nc.kind, nl.kind, "{label} node {i} kind");
        if nc.kind != KIND_ACTION {
            continue;
        }
        let sc = compact.average_strategy(i as u32, nc);
        let sl = legacy.average_strategy(i as u32, nl);
        assert_eq!(sc.len(), sl.len(), "{label} node {i} strategy len");
        for (k, (a, b)) in sc.iter().zip(&sl).enumerate() {
            assert_eq!(
                a.to_bits(),
                b.to_bits(),
                "{label} node {i} entry {k}: {a} vs {b}"
            );
        }
    }

    // Root EVs match bit-for-bit.
    for p in 0..2 {
        let ev_c = compact.traverse_avg(0, p, &compact.spot.weights[1 - p], Dealt::default());
        let ev_l = legacy.traverse_avg(0, p, &legacy.spot.weights[1 - p], Dealt::default());
        assert_eq!(
            ev_c.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            ev_l.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            "{label} player {p} root EVs"
        );
    }
}

#[test]
fn single_action_nodes_reserve_zero_arena_rows_and_match_legacy_bit_exact() {
    let spot_new = Arc::new(Spot::new(turn_bench_config(None)).unwrap());
    let spot_old = Arc::new(Spot::new(turn_bench_config(Some(true))).unwrap());

    assert_eq!(spot_new.config.tree.single_action_rows, Some(false));
    assert_eq!(spot_old.config.tree.single_action_rows, Some(true));

    let mut single_counts = [0u64; 2];
    for node in &spot_new.tree.nodes {
        if node.kind == KIND_ACTION && node.num_children == 1 {
            assert_eq!(node.data_offset, NO_DATA);
            assert!(!node.has_data());
            single_counts[node.player as usize] += 1;
        } else if node.kind == KIND_ACTION {
            assert!(node.has_data());
        }
    }
    assert!(
        single_counts[0] > 0,
        "bench_spot turn has OOP forced checks (no donk sizes)"
    );
    for p in 0..2 {
        let saved = single_counts[p] * spot_new.hands[p].len() as u64;
        assert_eq!(
            spot_new.tree.data_size[p] + saved,
            spot_old.tree.data_size[p],
            "player {p} arena elements saved must equal exact single-action rows"
        );
    }

    // Verify bit-exact parity across all algorithms and both storage modes.
    for algo in [Algorithm::Dcfr, Algorithm::CfrPlus, Algorithm::PcfrPlus] {
        for storage in [Storage::F32, Storage::Compressed] {
            let mut s_new = Solver::with_storage(spot_new.clone(), storage);
            let mut s_old = Solver::with_storage(spot_old.clone(), storage);
            s_new.algo = algo;
            s_old.algo = algo;
            for _ in 0..12 {
                s_new.iterate();
                s_old.iterate();
            }
            assert_solvers_match_bit_exact(
                &mut s_new,
                &mut s_old,
                &format!("turn_bench {algo:?} {storage:?}"),
            );
        }
    }
}

#[test]
fn symmetric_flop_with_forced_checks_matches_legacy_and_roundtrips_saves() {
    let spot_new = Arc::new(Spot::new(flop_small_config(None)).unwrap());
    let spot_old = Arc::new(Spot::new(flop_small_config(Some(true))).unwrap());

    assert!(spot_new.tree.data_size[0] < spot_old.tree.data_size[0]);

    let mut s_new = Solver::with_storage(spot_new.clone(), Storage::Compressed);
    let mut s_old = Solver::with_storage(spot_old.clone(), Storage::Compressed);
    for _ in 0..15 {
        s_new.iterate();
        s_old.iterate();
    }
    assert_solvers_match_bit_exact(&mut s_new, &mut s_old, "symmetric flop compressed");

    // Full save & small save round-trip cleanly.
    let pid = std::process::id();
    let full_path = std::env::temp_dir().join(format!("gto_single_act_full_{pid}.gto"));
    let small_path = std::env::temp_dir().join(format!("gto_single_act_small_{pid}.gto"));
    s_new.save(full_path.to_str().unwrap()).unwrap();
    s_new
        .save_small(small_path.to_str().unwrap(), Some(0.5))
        .unwrap();

    let mut loaded_full =
        Solver::load_with_storage(full_path.to_str().unwrap(), Storage::Compressed).unwrap();
    assert_eq!(loaded_full.spot.config.tree.single_action_rows, Some(false));
    assert_eq!(loaded_full.spot.tree.data_size, spot_new.tree.data_size);
    assert_solvers_match_bit_exact(&mut loaded_full, &mut s_new, "full save reload");

    let loaded_small =
        Solver::load_with_storage(small_path.to_str().unwrap(), Storage::Compressed).unwrap();
    assert_eq!(
        loaded_small.spot.config.tree.single_action_rows,
        Some(false)
    );
    assert!((loaded_small.exploitability() - s_new.exploitability()).abs() < 0.05);

    // Warm start from a compact solve into another compact solve works cleanly.
    let warm_src = s_new.warm_source();
    let mut warm_dst = Solver::with_storage(spot_new.clone(), Storage::Compressed);
    let stats = warm_dst.warm_start(&warm_src, 20).unwrap();
    assert!(stats.decisions > 0 && (stats.share - 1.0).abs() < 1e-6);

    // Best-reply policy / traverse_reply_against agrees with traverse_br.
    let policy = s_new.best_reply_policy(&[0], 0, &[&spot_new.weights[1]], Dealt::default());
    let br = s_new.traverse_br(0, 0, &spot_new.weights[1], Dealt::default());
    let hands: Vec<u32> = (0..spot_new.hands[0].len() as u32).collect();
    let against = s_new.traverse_reply_against(
        0,
        0,
        &hands,
        &spot_new.weights[1],
        Dealt::default(),
        &policy,
    );
    let nh_o = spot_new.hands[1].len();
    for (h, &v) in br.iter().enumerate() {
        let sum: f64 = against[h * nh_o..(h + 1) * nh_o].iter().sum();
        assert!((sum - v as f64).abs() < 1e-3, "hand {h}: {sum} vs {v}");
    }

    std::fs::remove_file(full_path).ok();
    std::fs::remove_file(small_path).ok();
}

#[test]
fn checkdown_remaining_streets_collapse_to_action_free_runout_with_exact_evs() {
    let mk = |single_action_rows: Option<bool>| SpotConfig {
        board: "Th9h2c".to_string(),
        range_oop: "QQ,JJ,TT,99,AhKh".to_string(),
        range_ip: "AA,KK,AQs,JTs".to_string(),
        tree: TreeConfig {
            starting_pot: 60.0,
            effective_stack: 200.0,
            rake_pct: 0.05,
            rake_cap: 5.0,
            // Flop betting only; turn and river have no betting options.
            oop: [sizing("50", "60"), sizing("", ""), sizing("", "")],
            ip: [sizing("50", "60"), sizing("", ""), sizing("", "")],
            single_action_rows,
            ..Default::default()
        },
    };
    let spot_new = Arc::new(Spot::new(mk(None)).unwrap());
    let spot_old = Arc::new(Spot::new(mk(Some(true))).unwrap());

    // Collapsing turn+river check-downs eliminates all turn/river action nodes.
    assert!(
        spot_new.tree.nodes.len() * 2 < spot_old.tree.nodes.len(),
        "expected >2x fewer nodes: {} vs {}",
        spot_new.tree.nodes.len(),
        spot_old.tree.nodes.len()
    );
    for node in &spot_new.tree.nodes {
        if node.kind == KIND_ACTION {
            assert_eq!(node.street, 0, "no action nodes should exist past the flop");
        }
    }
    // After flop check-check, we land on a turn chance node whose children are
    // river chance nodes leading directly to showdowns.
    let s_walk = Solver::new(spot_new.clone());
    let walk = s_walk
        .walk_path(&[PathStep::Action { index: 0 }, PathStep::Action { index: 0 }])
        .unwrap();
    let turn_chance = &spot_new.tree.nodes[walk.node_idx as usize];
    assert_eq!(turn_chance.kind, KIND_CHANCE);
    let first_turn = spot_new.tree.children[turn_chance.children_start as usize..][..52]
        .iter()
        .copied()
        .find(|&c| c != solver::tree::SENTINEL)
        .unwrap();
    let river_chance = &spot_new.tree.nodes[first_turn as usize];
    assert_eq!(river_chance.kind, KIND_CHANCE);
    let first_river = spot_new.tree.children[river_chance.children_start as usize..][..52]
        .iter()
        .copied()
        .find(|&c| c != solver::tree::SENTINEL)
        .unwrap();
    assert_eq!(
        spot_new.tree.nodes[first_river as usize].kind,
        KIND_TERM_SHOWDOWN
    );

    // Equilibrium exploitability and root strategy/EVs match legacy bit-for-bit.
    let mut s_new = Solver::new(spot_new.clone());
    let mut s_old = Solver::new(spot_old.clone());
    for _ in 0..40 {
        s_new.iterate();
        s_old.iterate();
    }
    assert_eq!(
        s_new.exploitability().to_bits(),
        s_old.exploitability().to_bits()
    );
    assert_eq!(
        s_new.average_strategy(0, &spot_new.tree.nodes[0]),
        s_old.average_strategy(0, &spot_old.tree.nodes[0])
    );
    for p in 0..2 {
        let ev_n = s_new.traverse_avg(0, p, &spot_new.weights[1 - p], Dealt::default());
        let ev_o = s_old.traverse_avg(0, p, &spot_old.weights[1 - p], Dealt::default());
        assert_eq!(
            ev_n.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            ev_o.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
        );
    }
}

#[test]
fn check_through_turn_still_allows_river_oop_lead_when_donk_is_empty() {
    // Flop IP bets and OOP calls (IP is aggressor). Turn has no donk and no IP
    // bets, so turn checks through; on river initiative clears and OOP can bet.
    let cfg = SpotConfig {
        board: "Th9h2c".to_string(),
        range_oop: "QQ,JJ,TT".to_string(),
        range_ip: "AA,KK".to_string(),
        tree: TreeConfig {
            starting_pot: 60.0,
            effective_stack: 200.0,
            oop: [sizing("50", ""), sizing("", ""), sizing("75", "")],
            ip: [sizing("50", ""), sizing("", ""), sizing("", "")],
            ..Default::default()
        },
    };
    let spot = Arc::new(Spot::new(cfg).unwrap());
    let solver = Solver::new(spot.clone());
    // Flop: OOP check, IP bet, OOP call -> turn 5d -> check, check -> river Kc -> OOP leads!
    let path = vec![
        PathStep::Action { index: 0 }, // OOP check
        PathStep::Action { index: 1 }, // IP bet
        PathStep::Action { index: 1 }, // OOP call
        PathStep::Card {
            card: "5d".to_string(),
        },
        PathStep::Action { index: 0 }, // turn OOP check
        PathStep::Action { index: 0 }, // turn IP check
        PathStep::Card {
            card: "Kc".to_string(),
        },
    ];
    let view = solver.node_view(&path).unwrap();
    assert_eq!(view.actions.len(), 2, "river OOP must still have Check+Bet");
    assert_eq!(view.actions[1].kind, "bet");

    // Locking a single-action node (e.g. turn OOP check) still succeeds, and
    // iterating / evaluating the locked single-action path matches unlocked play.
    let turn_path = &path[..4];
    let mut locked = solver.fork().unwrap();
    locked
        .lock_node(turn_path, LockMode::Freeze, "forced check".into())
        .unwrap();
    let mut unlocked = solver.fork().unwrap();
    for _ in 0..5 {
        locked.iterate();
        unlocked.iterate();
    }
    assert_eq!(
        locked.exploitability().to_bits(),
        unlocked.exploitability().to_bits(),
        "freezing a single-action node must not alter exploitability"
    );
    assert!(locked.node_view(turn_path).unwrap().locked);
}
