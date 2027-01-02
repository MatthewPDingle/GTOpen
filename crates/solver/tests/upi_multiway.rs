//! Integration tests for three-player `solve-cli upi` sessions.

use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

use solver::{
    cards::{combo_from_index, combo_to_string, NUM_COMBOS},
    cfr::Algorithm,
    icm::postflop::PostflopIcm,
    multiway::{self, MwSolver, MwSpot, MwSpotConfig, MwTreeConfig},
    store::Storage,
    tree::parse_sizes,
    upi::{UpiOptions, UpiSession},
};

struct Chat {
    session: UpiSession,
}

impl Chat {
    fn new() -> Self {
        Self::with(UpiOptions::default())
    }

    fn with(options: UpiOptions) -> Self {
        Chat {
            session: UpiSession::new(options),
        }
    }

    fn ask(&mut self, line: &str) -> Vec<String> {
        let mut out = Vec::new();
        self.session.execute(line, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        assert_eq!(lines.pop().as_deref(), Some("END"), "missing END on {line}");
        lines
    }

    fn ok(&mut self, line: &str) -> Vec<String> {
        let lines = self.ask(line);
        assert!(
            !lines.first().is_some_and(|l| l.starts_with("ERROR:")),
            "{line} failed: {lines:?}"
        );
        lines
    }

    fn error(&mut self, line: &str) -> String {
        let lines = self.ask(line);
        assert_eq!(
            lines.len(),
            1,
            "expected one error line for {line}: {lines:?}"
        );
        lines[0]
            .strip_prefix("ERROR: ")
            .unwrap_or_else(|| panic!("expected ERROR for {line}, got {:?}", lines[0]))
            .to_string()
    }

    fn kv(&mut self, line: &str, key: &str) -> f64 {
        let prefix = format!("{key}: ");
        let lines = self.ok(line);
        let val = lines
            .iter()
            .find_map(|l| l.strip_prefix(&prefix))
            .unwrap_or_else(|| panic!("missing {key:?} in {lines:?}"));
        val.parse()
            .unwrap_or_else(|e| panic!("bad float for {key:?} ({val:?}): {e}"))
    }
}

fn temp_file(tag: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "gtopen_upi_mw_{tag}_{}_{n}.gtomw",
        std::process::id()
    ))
}

fn hand_index(combo: &str) -> usize {
    (0..NUM_COMBOS)
        .find(|&i| {
            let (c1, c2) = combo_from_index(i);
            combo_to_string(c1, c2) == combo
        })
        .unwrap_or_else(|| panic!("unknown combo {combo}"))
}

fn setup_river_three_way(chat: &mut Chat) {
    chat.ok("set_players 3");
    chat.ok("set_board Ks 9d 4c 2h 8d");
    chat.ok("set_pot 30");
    chat.ok("set_eff_stack 60");
    chat.ok("set_range OOP AA,KK,AQs,JTs");
    chat.ok("set_range MID QQ,JJ,KQs,T9s");
    chat.ok("set_range IP TT,99,AKs,QJs");
    chat.ok("set_bet_sizes OOP river bet 50%");
    chat.ok("set_bet_sizes MID river bet 50%");
    chat.ok("set_bet_sizes IP river bet 50%");
    chat.ok("set_bet_sizes OOP river raise 100%");
    chat.ok("set_bet_sizes MID river raise 100%");
    chat.ok("set_bet_sizes IP river raise 100%");
    chat.ok("set_max_raises 1");
    chat.ok("set_accuracy 0.1%");
    chat.ok("build_tree");
}

#[test]
fn three_way_river_solve_nodes_ranges_evs_and_results() {
    let mut chat = Chat::with(UpiOptions {
        storage: Storage::F32,
        algo: Algorithm::Dcfr,
        use_isomorphism: true,
    });
    setup_river_three_way(&mut chat);

    // Root node describes OOP_DEC with 3 player puts + starting pot.
    let root = chat.ok("show_node r:0");
    assert_eq!(root[0], "r:0");
    assert_eq!(root[1], "OOP_DEC");
    assert_eq!(root[2], "Ks 9d 4c 2h 8d");
    assert_eq!(root[3], "0 0 0 30");
    assert_eq!(root[4], "2 children");
    assert_eq!(root[5], "flags:");

    // show_children lists both children cleanly.
    let kids = chat.ok("show_children r:0");
    assert!(kids.iter().any(|l| l.starts_with("child 0: Check")));
    assert!(kids.iter().any(|l| l.starts_with("child 1: Bet 15")));

    // After OOP checks, MID acts; after OOP and MID check, IP acts.
    assert_eq!(chat.ok("show_node r:0:c")[1], "MID_DEC");
    assert_eq!(chat.ok("show_node r:0:c:c")[1], "IP_DEC");
    assert_eq!(chat.ok("show_node r:0:c:c:c")[1], "END_NODE");

    // Bet step updates OOP's put since root (`b15` for 50% of 30).
    let after_bet = chat.ok("show_node r:0:b15");
    assert_eq!(after_bet[1], "MID_DEC");
    assert_eq!(after_bet[3], "15 0 0 30");

    // Solve synchronously and check accuracy & pot conservation.
    let done = chat.ok("solve_sync 80");
    assert!(done.iter().any(|l| l == "solve_sync ok!"));
    let results = chat.ok("calc_results");
    let get = |k: &str| -> f64 {
        let p = format!("{k}: ");
        results
            .iter()
            .find_map(|l| l.strip_prefix(&p))
            .unwrap_or_else(|| panic!("missing {k} in {results:?}"))
            .parse()
            .unwrap()
    };
    let oop_ev = get("OOP EV");
    let mid_ev = get("MID EV");
    let ip_ev = get("IP EV");
    let exploit_chips = get("exploit_chips");
    let exploit_pct = get("exploit_pct");
    assert!(
        ((oop_ev + mid_ev + ip_ev) - 30.0).abs() < 1e-4,
        "unraked 3-way EVs must sum to pot 30: {oop_ev} + {mid_ev} + {ip_ev}"
    );
    assert!(
        exploit_chips > 0.0 && exploit_pct < 0.5,
        "expected small positive exploitability, got chips={exploit_chips} pct={exploit_pct}"
    );

    // Compare against direct MwSolver reference at the same iteration.
    let iters = get("iteration") as u32;
    let mut cfg = MwSpotConfig {
        board: "Ks9d4c2h8d".into(),
        ranges: [
            "AA,KK,AQs,JTs".into(),
            "QQ,JJ,KQs,T9s".into(),
            "TT,99,AKs,QJs".into(),
        ],
        tree: MwTreeConfig::uniform(
            30.0,
            60.0,
            &parse_sizes("50").unwrap(),
            &parse_sizes("100").unwrap(),
        ),
        seats: None,
    };
    cfg.tree.max_raises = 1;
    let mut ref_solver =
        MwSolver::new(std::sync::Arc::new(MwSpot::new(cfg).unwrap()), Storage::F32);
    for _ in 0..iters {
        ref_solver.iterate();
    }
    let ref_prog = ref_solver.progress(0.0);
    assert!(
        (exploit_chips - ref_prog.exploit_chips).abs() < 1e-9,
        "UPI exploit_chips {} vs MwSolver {}",
        exploit_chips,
        ref_prog.exploit_chips
    );

    // Check show_strategy sums to 1 for live combos and 0 for absent/blocked combos.
    let strat = chat.ok("show_strategy r:0");
    assert_eq!(strat.len(), 2);
    let check_row: Vec<f64> = strat[0]
        .split_whitespace()
        .map(|x| x.parse().unwrap())
        .collect();
    let bet_row: Vec<f64> = strat[1]
        .split_whitespace()
        .map(|x| x.parse().unwrap())
        .collect();
    assert_eq!(check_row.len(), NUM_COMBOS);
    assert_eq!(bet_row.len(), NUM_COMBOS);
    let ah_ac = hand_index("AhAc");
    assert!((check_row[ah_ac] + bet_row[ah_ac] - 1.0).abs() < 1e-6);
    // Ks is on the board, so KsKh must be 0.
    let ks_kh = hand_index("KsKh");
    assert_eq!(check_row[ks_kh], 0.0);
    assert_eq!(bet_row[ks_kh], 0.0);

    // Weighted average of calc_ev over show_range * valid matches calc_results for all 3 seats.
    for (seat, expected_ev) in [("OOP", oop_ev), ("MID", mid_ev), ("IP", ip_ev)] {
        let reach_line = chat.ok(&format!("show_range {seat} r:0"));
        let ev_lines = chat.ok(&format!("calc_ev {seat} r:0"));
        assert_eq!(ev_lines.len(), 3);
        let reach: Vec<f64> = reach_line[0]
            .split_whitespace()
            .map(|x| x.parse().unwrap())
            .collect();
        let evs: Vec<f64> = ev_lines[0]
            .split_whitespace()
            .map(|x| x.parse().unwrap())
            .collect();
        let valids: Vec<f64> = ev_lines[1]
            .split_whitespace()
            .map(|x| x.parse().unwrap())
            .collect();
        let eqs: Vec<f64> = ev_lines[2]
            .split_whitespace()
            .map(|x| x.parse().unwrap())
            .collect();
        assert_eq!(reach.len(), NUM_COMBOS);
        assert_eq!(evs.len(), NUM_COMBOS);
        assert_eq!(valids.len(), NUM_COMBOS);
        assert_eq!(eqs.len(), NUM_COMBOS);
        let (mut sum, mut mass) = (0.0, 0.0);
        for i in 0..NUM_COMBOS {
            if !evs[i].is_nan() {
                let w = reach[i] * valids[i];
                sum += evs[i] * w;
                mass += w;
                assert!(eqs[i].is_finite() && (0.0..=1.0001).contains(&eqs[i]));
            }
        }
        assert!(
            (sum / mass - expected_ev).abs() < 1e-5,
            "{seat} EV mismatch"
        );
    }

    // After MID folds to OOP's bet (`r:0:b15:f`), MID's calc_ev reports `nan` for EV & equity,
    // while live seats (OOP, IP) have finite EVs summing to the current pot (45).
    let mid_folded = chat.ok("calc_ev MID r:0:b15:f");
    assert!(mid_folded[0].split_whitespace().all(|w| w == "nan"));
    assert!(mid_folded[2].split_whitespace().all(|w| w == "nan"));
    let ip_facing = chat.ok("calc_ev IP r:0:b15:f");
    assert!(ip_facing[0].split_whitespace().any(|w| w != "nan"));
}

#[test]
fn three_way_exact_f64_puts_for_non_div3_and_mtt_pots() {
    // Pots not divisible by 3 (100 and MTT 250,000) must have exact 0 puts at root
    // and exact `b<amount>` node IDs without `f32` `MwNode.put` drift.
    for (pot, stack, bet_id, expected_puts) in [
        ("100", "200", "b50", "50 0 0 100"),
        ("250000", "500000", "b125000", "125000 0 0 250000"),
    ] {
        let mut chat = Chat::new();
        chat.ok("set_players 3");
        chat.ok("set_board Ks 9d 4c 2h");
        chat.ok(&format!("set_pot {pot}"));
        chat.ok(&format!("set_eff_stack {stack}"));
        chat.ok("set_range OOP AA,KK");
        chat.ok("set_range MID QQ,JJ");
        chat.ok("set_range IP TT,99");
        for seat in ["OOP", "MID", "IP"] {
            chat.ok(&format!("set_bet_sizes {seat} turn bet 50%"));
            chat.ok(&format!("set_bet_sizes {seat} river bet 50%"));
        }
        chat.ok("set_max_raises 0");
        chat.ok("build_tree");

        assert_eq!(chat.ok("show_node r:0")[3], format!("0 0 0 {pot}"));
        let after_bet = chat.ok(&format!("show_node r:0:{bet_id}"));
        assert_eq!(after_bet[0], format!("r:0:{bet_id}"));
        assert_eq!(after_bet[3], expected_puts);

        // Multi-street cumulative bet on river: turn b50 + call + fold -> 8d -> river bet 50% of 200 (100) => b150.
        if pot == "100" {
            let river_node = chat.ok("show_node r:0:b50:c:f:8d:b150");
            assert_eq!(river_node[0], "r:0:b50:c:f:8d:b150");
            assert_eq!(river_node[3], "150 50 0 100");
        }
    }
}

#[test]
fn three_way_unequal_stacks_side_pots_solve_and_metadata_round_trip() {
    let mut chat = Chat::with(UpiOptions {
        storage: Storage::F32,
        algo: Algorithm::Dcfr,
        use_isomorphism: true,
    });
    chat.ok("set_players 3");
    chat.ok("set_board Ks 7s 2d 9h");
    chat.ok("set_pot 10 10 10 5");
    chat.ok("set_eff_stack 30 60 120");
    chat.ok("set_range OOP AA,KK,QJs");
    chat.ok("set_range MID QQ,JJ,JTs");
    chat.ok("set_range IP TT,99,AKs");
    chat.ok("set_bet_sizes OOP turn bet 50%");
    chat.ok("set_bet_sizes MID turn bet 75%");
    chat.ok("set_bet_sizes IP turn bet 33% 100%");
    chat.ok("set_bet_sizes OOP river bet 50%");
    chat.ok("set_bet_sizes MID river bet 50%");
    chat.ok("set_bet_sizes IP river bet 50%");
    chat.ok("set_max_raises 1");
    let built = chat.ok("build_tree");

    // Check IP has 3 children at r:0:c:c (check, 33%, 100%) while OOP has 2 at r:0.
    assert_eq!(chat.ok("show_node r:0")[4], "2 children");
    assert_eq!(chat.ok("show_node r:0:c:c")[4], "3 children");

    // Solve the unequal-stack side-pot tree and verify exact pot conservation (35 chips).
    chat.ok("set_accuracy 0%");
    chat.ok("solve_sync 30");
    let res = chat.ok("calc_results");
    let get = |k: &str| -> f64 {
        let p = format!("{k}: ");
        res.iter()
            .find_map(|l| l.strip_prefix(&p))
            .unwrap()
            .parse()
            .unwrap()
    };
    assert!(((get("OOP EV") + get("MID EV") + get("IP EV")) - 35.0).abs() < 1e-4);
    assert!(get("exploit_chips") > 0.0);

    // Replay show_metadata into a brand-new session and get the identical tree.
    let meta = chat.ok("show_metadata");
    assert!(meta.contains(&"set_players 3".to_string()));
    assert!(meta.contains(&"set_pot 35".to_string()));
    assert!(meta.contains(&"set_eff_stack 30 60 120".to_string()));

    let mut twin = Chat::new();
    for line in &meta {
        if !line.starts_with('#') {
            twin.ok(line);
        }
    }
    let twin_built = twin.ok("build_tree");
    assert_eq!(twin_built, built);
    // Strip the `# tree: ...` status comment (iteration differs) and compare settings commands.
    let cmds = |m: &[String]| -> Vec<String> {
        m.iter().filter(|l| !l.starts_with('#')).cloned().collect()
    };
    assert_eq!(cmds(&twin.ok("show_metadata")), cmds(&meta));
}

/// The settings of a two-player tree make it again in a session that was on
/// three players, too.
#[test]
fn two_player_settings_replay_after_three_players() {
    let mut two = Chat::new();
    for line in [
        "set_board Ks 9d 4c 2h 8d",
        "set_pot 30",
        "set_eff_stack 60",
        "set_range OOP AA,KK",
        "set_range IP TT,99",
        "set_bet_sizes OOP river bet 50%",
    ] {
        two.ok(line);
    }
    let size = two.ok("build_tree");
    let settings = two.ok("show_metadata");

    let mut chat = Chat::new();
    setup_river_three_way(&mut chat);
    chat.ok("set_bet_sizes OOP river raise none");
    chat.ok("set_bet_sizes IP river bet none");
    chat.ok("set_bet_sizes IP river raise none");
    for line in settings.iter().filter(|line| !line.starts_with('#')) {
        chat.ok(line);
    }
    assert_eq!(chat.ok("build_tree"), size);
    assert_eq!(chat.ok("show_metadata"), settings);
    assert_eq!(chat.ok("show_node r:0")[3], "0 0 30");
}

#[test]
fn three_way_locks_real_suit_symmetry_restart_and_validation() {
    // 2-suit turn `Kh 9h 4c 2c`: spades <-> diamonds is a live suit symmetry (suit_perms.len() == 2).
    let mut chat = Chat::new();
    chat.ok("set_players 3");
    chat.ok("set_board Kh 9h 4c 2c");
    chat.ok("set_pot 20");
    chat.ok("set_eff_stack 40");
    chat.ok("set_range OOP AA,AQs");
    chat.ok("set_range MID QQ,JJ");
    chat.ok("set_range IP TT,AKs");
    for seat in ["OOP", "MID", "IP"] {
        chat.ok(&format!("set_bet_sizes {seat} turn bet 50%"));
        chat.ok(&format!("set_bet_sizes {seat} river bet 50%"));
    }
    chat.ok("set_max_raises 0");
    chat.ok("set_accuracy 0%");
    chat.ok("build_tree");
    // Run > WARM_CLOCK (20) rounds so locking triggers `restart_after_locks`.
    chat.ok("solve_sync 25");
    assert_eq!(chat.kv("calc_results", "iteration"), 25.0);

    // Pre-normalization validation rejects negative / zero frequencies.
    assert!(chat
        .error("set_strategy r:0 -0.5 1.5")
        .contains("invalid or negative"));
    assert!(chat
        .error("set_strategy r:0 0 0")
        .contains("takes no action"));

    // Asymmetric hand lock on suit-mirrored hands (AsQs vs AdQd under s <-> d) must fail.
    assert!(chat
        .error("set_strategy r:0 AsQs 1 0")
        .to_ascii_lowercase()
        .contains("adqd"));

    // Symmetric lock on both twins succeeds and holds after re-solve.
    chat.ok("set_strategy r:0 AsQs 0 1 AdQd 0 1");
    assert_eq!(chat.ok("show_node r:0")[5], "flags: locked");

    // Round-trip 1326-row strategy at r:0 via set_strategy (exercises `even_out_mirrors`).
    let strat = chat.ok("show_strategy r:0");
    chat.ok(&format!("set_strategy r:0 {} {}", strat[0], strat[1]));

    // Lock a river branch `3s` (uniform set_strategy) and verify its suit twin `3d` mirrors it!
    chat.ok("set_strategy r:0:c:c:c:3s 0.25 0.75");
    assert_eq!(chat.ok("show_node r:0:c:c:c:3s")[5], "flags: locked");
    assert_eq!(chat.ok("show_node r:0:c:c:c:3d")[5], "flags: locked");
    let twin_strat = chat.ok("show_strategy r:0:c:c:c:3d");
    let bet_row: Vec<f64> = twin_strat[1]
        .split_whitespace()
        .map(|x| x.parse().unwrap())
        .collect();
    assert!((bet_row[hand_index("AsQs")] - 0.75).abs() < 1e-5);
    assert!((bet_row[hand_index("AdQd")] - 0.75).abs() < 1e-5);

    // Re-solve after locks from iter 25 (> WARM_CLOCK=20): `restart_after_locks` rewinds DCFR clock.
    chat.ok("solve_sync 5");
    let after_iter = chat.kv("calc_results", "iteration");
    assert!(
        after_iter <= 25.0,
        "expected DCFR warm restart to rewind iteration <= 25, got {after_iter}"
    );
    // Lock on AsQs/AdQd at r:0 must still hold.
    let root_after = chat.ok("show_strategy r:0");
    let root_bet: Vec<f64> = root_after[1]
        .split_whitespace()
        .map(|x| x.parse().unwrap())
        .collect();
    assert!((root_bet[hand_index("AsQs")] - 1.0).abs() < 1e-5);
    assert!((root_bet[hand_index("AdQd")] - 1.0).abs() < 1e-5);

    // Unlock and clear.
    assert_eq!(chat.kv("unlock_node r:0", "removed"), 1.0);
    assert_eq!(chat.ok("show_node r:0")[5], "flags:");
    assert_eq!(chat.kv("clear_locks", "removed"), 1.0);
}

#[test]
fn three_way_dump_load_full_small_icm_and_two_way_switching() {
    let mut chat = Chat::new();
    setup_river_three_way(&mut chat);
    chat.ok("set_accuracy 0%");
    chat.ok("solve_sync 25");
    chat.ok("lock_node r:0 1 0");
    let orig_res = chat.ok("calc_results");

    let small_path = temp_file("small");
    let full_path = temp_file("full");
    let icm_path = temp_file("icm");

    chat.ok(&format!("dump_tree \"{}\"", small_path.display()));
    chat.ok(&format!("dump_tree \"{}\" full", full_path.display()));

    // Load full 3-way save into a fresh default (2-player!) session -> auto-detects 3-way.
    let mut loader = Chat::new();
    let loaded_full = loader.ok(&format!("load_tree \"{}\"", full_path.display()));
    assert!(loaded_full.iter().any(|l| l == "iteration: 25"));
    assert_eq!(loader.ok("show_node r:0")[5], "flags: locked");
    let full_res = loader.ok("calc_results");
    assert_eq!(full_res[0], orig_res[0]);
    assert_eq!(full_res[1], orig_res[1]);
    assert_eq!(full_res[2], orig_res[2]);

    // Load small 3-way save and verify metadata and strategy survive.
    let mut loader_small = Chat::new();
    loader_small.ok(&format!("load_tree \"{}\"", small_path.display()));
    assert_eq!(loader_small.ok("show_node r:0")[5], "flags: locked");
    assert!(loader_small
        .ok("show_metadata")
        .contains(&"set_players 3".to_string()));

    // Write a 3-way ICM save directly via multiway::save and load it through UPI.
    let mut icm_cfg = MwSpotConfig {
        board: "Ks9d4c2h8d".into(),
        ranges: ["AA,KK".into(), "QQ,JJ".into(), "TT,99".into()],
        tree: MwTreeConfig::uniform(20.0, 40.0, &parse_sizes("50").unwrap(), &[]),
        seats: None,
    };
    icm_cfg.tree.stacks = [20.0, 40.0, 60.0];
    icm_cfg.tree.icm = Some(PostflopIcm {
        before_hand: None,
        payouts: vec![100.0, 60.0, 40.0],
        others: vec![],
        behind: None,
        field_groups: vec![],
        bounties: None,
    });
    let mut icm_solver = MwSolver::new(
        std::sync::Arc::new(MwSpot::new(icm_cfg).unwrap()),
        Storage::Compressed,
    );
    for _ in 0..10 {
        icm_solver.iterate();
    }
    let f = std::fs::File::create(&icm_path).unwrap();
    multiway::save::save_small(&icm_solver, None, f).unwrap();
    loader_small.ok(&format!("load_tree \"{}\"", icm_path.display()));
    let icm_meta = loader_small.ok("show_metadata");
    assert!(icm_meta.contains(&"# from the loaded save: tournament prizes".to_string()));
    assert!(icm_meta.contains(&"set_eff_stack 20 40 60".to_string()));

    // Corrupt file must leave the live 3-way tree untouched.
    let bad_path = temp_file("bad");
    std::fs::write(&bad_path, b"NOT_A_SAVE\n{}\n").unwrap();
    assert!(loader_small
        .error(&format!("load_tree \"{}\"", bad_path.display()))
        .contains("not a solver save file"));
    assert_eq!(loader_small.ok("show_node r:0")[1], "OOP_DEC");

    // Queuing `set_players 2` while a 3-way tree is active must still let MID queries work.
    loader_small.ok("set_players 2");
    loader_small.ok("show_range MID r:0");
    loader_small.ok("calc_ev MID r:0");

    // Building the 2-way tree keeps OOP and IP ranges intact and drops 3-way ICM.
    loader_small.ok("set_eff_stack 40");
    loader_small.ok("build_tree");
    assert_eq!(loader_small.ok("show_node r:0")[3], "0 0 20");
    assert!(loader_small
        .error("show_range MID r:0")
        .contains("two players"));

    let _ = std::fs::remove_file(small_path);
    let _ = std::fs::remove_file(full_path);
    let _ = std::fs::remove_file(icm_path);
    let _ = std::fs::remove_file(bad_path);
}

#[test]
fn three_way_async_go_stop_algorithms_and_error_paths() {
    let mut chat = Chat::new();
    // Without a tree, `show_range MID` / `calc_ev MID` must report NO_TREE (not "two players").
    assert!(chat.error("show_range MID r:0").contains("no tree"));
    assert!(chat.error("calc_ev MID r:0").contains("no tree"));

    assert!(chat
        .error("set_players 4")
        .starts_with("usage: set_players"));
    assert!(chat
        .error("set_players 1")
        .starts_with("usage: set_players"));
    assert!(chat.error("set_range MID AA").contains("set_players 3"));
    assert!(chat
        .error("set_eff_stack 10 20 30")
        .contains("set_players 3"));

    chat.ok("set_players 3");
    assert!(chat.error("show_range MID r:0").contains("no tree"));
    assert!(chat
        .error("set_bet_sizes OOP turn donk 50%")
        .contains("bet, not donk"));
    assert!(chat.error("set_pot 10 10 10").starts_with("usage: set_pot"));
    assert!(chat
        .error("set_eff_stack 10 20")
        .starts_with("usage: set_eff_stack"));
    assert!(chat.error("build_tree").contains("set_range MID"));

    // Verify `pcfr+` and `cfr+` + async `go` / `wait_for_solver` / `stop` work on 3-way.
    setup_river_three_way(&mut chat);
    for algo in ["pcfr+", "cfr+"] {
        chat.ok(&format!("set_algorithm {algo}"));
        chat.ok("set_accuracy 0%");
        chat.ok("go 10");
        let res = chat.ok("wait_for_solver");
        assert!(res.iter().any(|l| l == "wait_for_solver ok!"));
    }

    // While running an endless 3-way solve, `set_players` is rejected and `stop` halts cleanly.
    chat.ok("set_accuracy 0%");
    chat.ok("go");
    assert!(chat.error("set_players 2").contains("solver is running"));
    let stopped = chat.ok("stop");
    assert!(stopped.iter().any(|l| l == "stop ok!"));

    // Verify 2-way tree queries reject MID even after `set_players 3` is queued for next build.
    let mut mix = Chat::new();
    mix.ok("set_board Ks 9d 4c 2h 8d");
    mix.ok("set_pot 20");
    mix.ok("set_eff_stack 40");
    mix.ok("set_range OOP AA,KK");
    mix.ok("set_range IP QQ,JJ");
    mix.ok("set_bet_sizes OOP river bet 50%");
    mix.ok("build_tree");
    mix.ok("set_players 3");
    assert!(mix.error("show_range MID r:0").contains("two players"));
    assert!(mix.error("calc_ev MID r:0").contains("two players"));
    mix.ok("show_range IP r:0");
}

#[cfg(feature = "card")]
#[test]
#[ignore = "runs three-player UPI solves on the graphics card via solve-cli and compares with CPU"]
fn three_way_upi_gpu_matches_cpu() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    assert!(
        solver::gpu::vram_info_mb().is_some(),
        "no usable GPU detected for three_way_upi_gpu_matches_cpu"
    );
    let bin = env!("CARGO_BIN_EXE_solve-cli");
    // Symmetric 2-suit turn (`Kh 9h 4c 2c`), exercises isomorphism, Compressed & F32, DCFR & PCFR+, and locks.
    let script = |storage: &str, algo: &str, with_lock: bool, dump_path: Option<&str>| -> String {
        let mut s = format!(
            "set_players 3\n\
             set_board Kh 9h 4c 2c\n\
             set_pot 50\n\
             set_eff_stack 100\n\
             set_range OOP AA,KK,AQs,QJs\n\
             set_range MID QQ,JJ,KQs,JTs\n\
             set_range IP TT,99,AKs,T9s\n\
             set_bet_sizes OOP turn bet 50%\n\
             set_bet_sizes MID turn bet 50%\n\
             set_bet_sizes IP turn bet 50%\n\
             set_bet_sizes OOP river bet 50%\n\
             set_bet_sizes MID river bet 50%\n\
             set_bet_sizes IP river bet 50%\n\
             set_max_raises 0\n\
             set_storage {storage}\n\
             set_algorithm {algo}\n\
             set_accuracy 0%\n\
             build_tree\n"
        );
        if with_lock {
            s.push_str("set_strategy r:0 AsQs 0 1 AdQd 0 1\n");
        }
        s.push_str("solve_sync 20\ncalc_results\n");
        if with_lock {
            s.push_str("show_strategy r:0\n");
        }
        if let Some(path) = dump_path {
            s.push_str(&format!("dump_tree \"{path}\" full\n"));
        }
        s.push_str("exit\n");
        s
    };
    let run = |gpu_env: &str, input: &str| -> (String, String) {
        let mut child = Command::new(bin)
            .arg("upi")
            .env("SOLVER_GPU", gpu_env)
            .env("GTOPEN_GPU_TURN", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn solve-cli upi");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "solve-cli failed: {:?}", out.status);
        (
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    };
    let parse = |stdout: &str, key: &str| -> f64 {
        let p = format!("{key}: ");
        stdout
            .lines()
            .rev()
            .find_map(|l| l.strip_prefix(&p))
            .unwrap_or_else(|| panic!("missing {key:?} in stdout:\n{stdout}"))
            .parse()
            .unwrap()
    };

    let pot = 50.0;
    let dir = std::env::temp_dir().join(format!("gtopen_upi_mw_gpu_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    for (idx, (storage, algo, with_lock)) in [
        ("f32", "dcfr", false),
        ("i16", "dcfr", true),
        ("i16", "pcfr+", false),
    ]
    .into_iter()
    .enumerate()
    {
        let dump_file = dir.join(format!("case_{idx}.gtomw"));
        let dump_str = dump_file.to_str().unwrap();
        let cpu_in = script(storage, algo, with_lock, None);
        let gpu_in = script(storage, algo, with_lock, Some(dump_str));
        let (cpu_out, _) = run("0", &cpu_in);
        let (gpu_out, gpu_err) = run("1", &gpu_in);
        assert!(
            !gpu_err.contains("solving on the processor")
                && !gpu_err.contains("the graphics card failed"),
            "GPU solve ({storage}/{algo}/lock={with_lock}) unexpectedly fell back to CPU:\n{gpu_err}"
        );
        // Re-evaluate the GPU's synced & saved arenas on CPU: verifies `sync_to_cpu`,
        // `ensure_symmetric`, and `exploitability` agree tightly with the GPU report.
        let reload_in = format!("load_tree \"{dump_str}\"\ncalc_results\nexit\n");
        let (reload_out, _) = run("0", &reload_in);
        let _ = std::fs::remove_file(&dump_file);

        let cpu_gap = parse(&cpu_out, "exploit_chips");
        let gpu_gap = parse(&gpu_out, "exploit_chips");
        let reload_gap = parse(&reload_out, "exploit_chips");
        assert!(
            cpu_gap > 0.0 && gpu_gap > 0.0,
            "expected positive exploitability"
        );

        // Pot conservation on both CPU and GPU solves.
        let sum_ev = |out: &str| parse(out, "OOP EV") + parse(out, "MID EV") + parse(out, "IP EV");
        assert!((sum_ev(&cpu_out) - pot).abs() < 1e-3);
        assert!((sum_ev(&gpu_out) - pot).abs() < 1e-3);
        assert!((sum_ev(&reload_out) - pot).abs() < 1e-3);

        // GPU reported metrics vs CPU re-evaluation of the GPU's synced arenas (same tolerance
        // as `multiway::gpu::tests::gpu_eval_matches_cpu_random_strategies`: 2e-4 * pot).
        let eval_tol = 2e-4 * pot;
        for key in ["OOP EV", "MID EV", "IP EV", "exploit_chips"] {
            let g = parse(&gpu_out, key);
            let r = parse(&reload_out, key);
            assert!(
                (g - r).abs() < eval_tol,
                "{storage}/{algo}/lock={with_lock} sync/reload {key}: gpu={g} reload_cpu={r}"
            );
        }

        // Independent 20-round CPU vs GPU trajectories: 3-way GPU accumulates terminal sums
        // in f32 (different reduction order than CPU f64), so multi-round DCFR/PCFR+ tracks
        // CPU within `5e-3 * pot` (matching `multiway::gpu::tests` tolerance).
        let traj_tol = 5e-3 * pot;
        let mut max_ev_diff = 0.0f64;
        for key in ["OOP EV", "MID EV", "IP EV", "exploit_chips"] {
            let a = parse(&cpu_out, key);
            let b = parse(&gpu_out, key);
            max_ev_diff = max_ev_diff.max((a - b).abs());
            assert!(
                (a - b).abs() < traj_tol,
                "{storage}/{algo}/lock={with_lock} {key}: cpu={a} gpu={b}"
            );
        }
        eprintln!(
            "upi_mw_gpu {storage}/{algo}/lock={with_lock}: max_cpu_gpu_diff={max_ev_diff:.6} \
             (cpu_gap={cpu_gap:.4}, gpu_gap={gpu_gap:.4}, reload_gap={reload_gap:.4})"
        );

        // Verify locked symmetric hands survived GPU offload and sync_to_cpu intact.
        if with_lock {
            let lines: Vec<&str> = gpu_out.lines().collect();
            let strat_end = lines.iter().rposition(|&l| l == "END").unwrap();
            // `show_strategy r:0` prints two rows of 1326 floats right before its `END`
            // (followed by `dump_tree`'s `dump_tree ok!` + `END`).
            let dump_ok = lines.iter().rposition(|&l| l == "dump_tree ok!").unwrap();
            assert!(dump_ok < strat_end);
            let check_row: Vec<f64> = lines[dump_ok - 3]
                .split_whitespace()
                .map(|x| x.parse().unwrap())
                .collect();
            let bet_row: Vec<f64> = lines[dump_ok - 2]
                .split_whitespace()
                .map(|x| x.parse().unwrap())
                .collect();
            assert_eq!(check_row.len(), NUM_COMBOS);
            assert_eq!(bet_row.len(), NUM_COMBOS);
            for h in ["AsQs", "AdQd"] {
                let hi = hand_index(h);
                assert!(check_row[hi].abs() < 1e-6, "{h} check={}", check_row[hi]);
                assert!((bet_row[hi] - 1.0).abs() < 1e-6, "{h} bet={}", bet_row[hi]);
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
