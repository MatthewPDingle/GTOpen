//! Build-time validation: misconfigured sizes, out-of-range rake, impossible
//! range pairs, and over-budget trees must be rejected with clear errors
//! instead of silently solving an unintended tree (or OOMing mid-build) —
//! plus input validation on the node-lock path.

use solver::{
    tree::{parse_sizes, BetSize, Node, StreetSizing, TreeConfig},
    Spot, SpotConfig,
};

fn sizing(bet: &str, raise: &str) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    }
}

fn flop_config() -> SpotConfig {
    SpotConfig {
        board: "Th9h2c".to_string(),
        range_oop: "QQ,JJ,TT,99".to_string(),
        range_ip: "AA,KK".to_string(),
        tree: TreeConfig {
            starting_pot: 60.0,
            effective_stack: 200.0,
            oop: [sizing("50", "60"), sizing("50", ""), sizing("50", "")],
            ip: [sizing("50", "60"), sizing("50", ""), sizing("50", "")],
            ..Default::default()
        },
    }
}

/// A raise-multiple in a bet list used to be silently dropped at tree build
/// (the c-bet the user configured just vanished); it must now be a build
/// error naming the offending field and token.
#[test]
fn raise_multiple_in_bet_list_is_a_build_error() {
    let mut config = flop_config();
    config.tree.oop[0].bet = parse_sizes("2.5x, 50").unwrap();
    let err = Spot::new(config).err().expect("expected a build error");
    assert!(
        err.contains("flop OOP bet") && err.contains("2.5x"),
        "error should name the field and token: {err}"
    );
}

/// Same for donk lists: with add_allin set, a donk list holding only "2.5x"
/// used to silently degrade to all-in-only donks.
#[test]
fn raise_multiple_in_donk_list_is_a_build_error() {
    let mut config = flop_config();
    config.tree.add_allin = true;
    config.tree.oop[1].donk = parse_sizes("3x").unwrap();
    let err = Spot::new(config).err().expect("expected a build error");
    assert!(
        err.contains("turn OOP donk") && err.contains("3x"),
        "error should name the field and token: {err}"
    );
}

/// Positive control: multiples stay valid in raise lists.
#[test]
fn raise_multiples_in_raise_lists_still_build() {
    let mut config = flop_config();
    config.tree.oop[0].raise = parse_sizes("2.5x").unwrap();
    config.tree.ip[0].raise = parse_sizes("3x, a").unwrap();
    Spot::new(config).expect("multiples are valid raise sizes");
}

/// Lists below the root street are never consumed, so junk there must not
/// block a turn/river solve that previously built fine.
#[test]
fn raise_multiple_below_root_street_is_ignored() {
    let mut config = flop_config();
    config.board = "Th9h2c5d".to_string(); // turn root
    config.tree.oop[0].bet = parse_sizes("2.5x").unwrap(); // unused flop list
    Spot::new(config).expect("flop sizing is unused for a turn root");
}

/// IP can never donk (donking is OOP leading into the aggressor), so the IP
/// donk list is never consumed and must not fail the build.
#[test]
fn raise_multiple_in_ip_donk_list_is_ignored() {
    let mut config = flop_config();
    config.tree.ip[1].donk = parse_sizes("2.5x").unwrap();
    Spot::new(config).expect("IP donk list is never consumed");
}

/// Lenient (save-load) builds must reproduce the legacy builder exactly: the
/// raise-only size is dropped silently and the tree layout is byte-identical
/// to a build without it — pre-fix .gto arenas were sized against that tree.
#[test]
fn lenient_build_matches_legacy_dropped_size_layout() {
    let mut with_token = flop_config();
    with_token.tree.oop[0].bet = parse_sizes("2.5x, 50").unwrap();
    let legacy = flop_config(); // same config, minus the dropped "2.5x"

    assert!(
        Spot::new(with_token.clone()).is_err(),
        "strict build must keep rejecting the raise-only bet size"
    );
    let lenient = Spot::new_lenient(with_token).expect("lenient build must succeed");
    let legacy = Spot::new(legacy).unwrap();
    assert_eq!(lenient.tree.data_size, legacy.tree.data_size);
    assert_eq!(lenient.tree.children, legacy.tree.children);
    assert_eq!(lenient.tree.actions, legacy.tree.actions);
    assert_eq!(
        serde_json::to_string(&lenient.tree.nodes).unwrap(),
        serde_json::to_string(&legacy.tree.nodes).unwrap(),
        "lenient rebuild must be byte-identical to the legacy dropped-size tree"
    );
}

/// The donk-list variant of the same invariant. Legacy subtlety: with
/// add_allin set, a donk list holding only "3x" degraded to all-in-only
/// donks (the list counted as non-empty, so the all-in was still offered) —
/// NOT to no donks at all. The lenient build must match that, i.e. equal a
/// donk list of just "a".
#[test]
fn lenient_build_matches_legacy_allin_only_donks() {
    let mut with_token = flop_config();
    with_token.tree.add_allin = true;
    with_token.tree.oop[1].donk = parse_sizes("3x").unwrap();
    let mut legacy = flop_config();
    legacy.tree.add_allin = true;
    legacy.tree.oop[1].donk = parse_sizes("a").unwrap();

    assert!(Spot::new(with_token.clone()).is_err());
    let lenient = Spot::new_lenient(with_token).expect("lenient build must succeed");
    let legacy = Spot::new(legacy).unwrap();
    assert_eq!(lenient.tree.data_size, legacy.tree.data_size);
    assert_eq!(lenient.tree.children, legacy.tree.children);
    assert_eq!(lenient.tree.actions, legacy.tree.actions);
}

/// Lenient mode relaxes only the sizing check — the node budget must still
/// abort an oversized lenient rebuild (peek_save vets under a memory cap).
#[test]
fn lenient_build_still_enforces_node_budget() {
    let mut config = flop_config();
    config.tree.oop[0].bet = parse_sizes("2.5x, 50").unwrap();
    let err = Spot::new_lenient_with_limit(config, Some(10))
        .err()
        .expect("expected a budget error");
    assert!(
        err.contains("max_nodes"),
        "error should name the budget: {err}"
    );
}

/// Negative rake used to pass validation and pay the winner more than the
/// pot at every terminal.
#[test]
fn negative_rake_pct_is_rejected() {
    let mut config = flop_config();
    config.tree.rake_pct = -0.05;
    let err = Spot::new(config).err().expect("expected a build error");
    assert!(
        err.contains("rake_pct"),
        "error should name rake_pct: {err}"
    );
}

#[test]
fn negative_rake_cap_is_rejected() {
    let mut config = flop_config();
    config.tree.rake_pct = 0.05;
    config.tree.rake_cap = -1.0;
    let err = Spot::new(config).err().expect("expected a build error");
    assert!(
        err.contains("rake_cap"),
        "error should name rake_cap: {err}"
    );
}

/// Positive control: an ordinary rake config still builds.
#[test]
fn valid_rake_still_builds() {
    let mut config = flop_config();
    config.tree.rake_pct = 0.05;
    config.tree.rake_cap = 3.0;
    Spot::new(config).expect("normal rake config must build");
}

/// The node budget must abort the build with a clear error instead of
/// allocating the whole oversized tree first.
#[test]
fn max_nodes_budget_aborts_oversized_build() {
    let config = flop_config();
    // sanity: unlimited build succeeds and is comfortably over the budget
    let full = Spot::new(config.clone()).unwrap();
    assert!(full.tree.nodes.len() > 10);
    let err = Spot::new_with_limit(config, Some(10))
        .err()
        .expect("expected a build error");
    assert!(
        err.contains("max_nodes") && err.contains("10"),
        "error should name the budget: {err}"
    );
}

/// A budget the tree fits under must not change the build at all.
#[test]
fn max_nodes_budget_admits_trees_within_it() {
    let config = flop_config();
    let n = Spot::new(config.clone()).unwrap().tree.nodes.len();
    let spot = Spot::new_with_limit(config, Some(n + 1000)).expect("within budget");
    assert_eq!(spot.tree.nodes.len(), n, "budget must not change the tree");
}

/// f64::from_str happily parses "nan"/"inf", and NaN is false under every
/// `<=` comparison, so these tokens used to slip through parse_sizes and
/// panic dedupe_amounts' partial_cmp sort mid-build (finding #8). The
/// pot-percent syntax must reject every non-finite token by name.
#[test]
fn parse_sizes_rejects_non_finite_percents() {
    for tok in ["NaN", "nan", "-nan", "inf", "-inf", "infinity", "-infinity"] {
        let err = parse_sizes(tok)
            .err()
            .unwrap_or_else(|| panic!("token {tok:?} must be rejected"));
        assert!(
            err.to_ascii_lowercase().contains(&tok.to_ascii_lowercase()),
            "error should name the token {tok:?}: {err}"
        );
    }
    // sanity: mixed lists containing one still fail as a whole
    assert!(parse_sizes("33, nan, 75").is_err());
}

/// Same for the raise-multiple syntax ("NaNx"): NaN is false under `<= 1.0`
/// too, so "nanx"/"infx" used to come back as PrevMult(NaN)/PrevMult(inf).
#[test]
fn parse_sizes_rejects_non_finite_multiples() {
    for tok in ["NaNx", "nanx", "-nanx", "infx", "-infx", "infinityx"] {
        assert!(
            parse_sizes(tok).is_err(),
            "raise-multiple token {tok:?} must be rejected"
        );
    }
}

/// Positive control: ordinary size lists still parse after the finiteness
/// checks.
#[test]
fn parse_sizes_still_accepts_ordinary_lists() {
    let sizes = parse_sizes("33 75, 2.5x, a").expect("normal list must parse");
    assert_eq!(
        sizes,
        vec![
            BetSize::PotPct(33.0),
            BetSize::PotPct(75.0),
            BetSize::PrevMult(2.5),
            BetSize::AllIn
        ]
    );
}

/// A non-finite size that bypasses parse_sizes (programmatic construction,
/// a hand-crafted config) must be a clean build error naming the field —
/// not a panic in dedupe_amounts' sort.
#[test]
fn nan_bet_size_is_a_build_error_not_a_panic() {
    let mut config = flop_config();
    config.tree.oop[0].bet = vec![BetSize::PotPct(f64::NAN)];
    let err = Spot::new(config).err().expect("expected a build error");
    assert!(
        err.contains("flop OOP bet") && err.contains("finite"),
        "error should name the field and the problem: {err}"
    );
}

/// Same for an infinite raise multiple in a raise list (a list the strict
/// raise-only check does not cover).
#[test]
fn infinite_raise_size_is_a_build_error_not_a_panic() {
    let mut config = flop_config();
    config.tree.ip[0].raise = vec![BetSize::PrevMult(f64::INFINITY)];
    let err = Spot::new(config).err().expect("expected a build error");
    assert!(
        err.contains("flop IP raise") && err.contains("finite"),
        "error should name the field and the problem: {err}"
    );
}

/// NaN pot/stack pass a plain `<= 0.0` check for the same reason; they must
/// be rejected up front too.
#[test]
fn non_finite_pot_and_stack_are_rejected() {
    let mut config = flop_config();
    config.tree.starting_pot = f64::NAN;
    assert!(Spot::new(config).is_err(), "NaN pot must be rejected");

    let mut config = flop_config();
    config.tree.effective_stack = f64::INFINITY;
    assert!(
        Spot::new(config).is_err(),
        "infinite stack must be rejected"
    );
}

/// Ranges that pass the per-player checks but are MUTUALLY impossible —
/// every OOP combo shares a card with every IP combo, so no deal exists —
/// used to build fine and then produce null equities/exploitability
/// (every aggregate is 0/0). They must be a build error.
#[test]
fn mutually_impossible_ranges_are_rejected() {
    let mut config = flop_config();
    config.range_oop = "AsKs".to_string();
    config.range_ip = "AsQs".to_string(); // the As blocks the only OOP combo
    let err = Spot::new(config).err().expect("expected a build error");
    assert!(
        err.contains("mutually impossible"),
        "error should explain the blocker conflict: {err}"
    );
}

/// Positive control: sharing cards is fine as long as ONE compatible pair
/// remains.
#[test]
fn overlapping_but_compatible_ranges_still_build() {
    let mut config = flop_config();
    config.range_oop = "AsKs".to_string();
    config.range_ip = "AsQs,AhQh".to_string(); // AhQh doesn't block AsKs
    Spot::new(config).expect("a compatible pair exists");
}

/// f32 lock frequencies that pass the per-element finiteness check can still
/// sum past f32::MAX; normalizing by that infinite sum used to zero the
/// locked strategy silently. The sum is now accumulated in f64 and absurd
/// magnitudes are rejected with a clear error.
#[test]
fn overflowing_lock_frequencies_are_rejected() {
    use std::sync::Arc;

    use solver::{LockMode, Solver};
    let spot = Spot::new(flop_config()).unwrap();
    let mut solver = Solver::new(Arc::new(spot));
    for _ in 0..10 {
        solver.iterate();
    }
    let na = solver.node_view(&[]).unwrap().actions.len();
    let err = solver
        .lock_node(
            &[],
            LockMode::Range {
                freqs: vec![3.0e38; na],
            },
            "overflow".into(),
        )
        .expect_err("absurd frequency magnitudes must be rejected");
    assert!(err.contains("sum"), "error should name the sum: {err}");
    // sane frequencies still lock
    let mut freqs = vec![0f32; na];
    freqs[0] = 1.0;
    solver
        .lock_node(&[], LockMode::Range { freqs }, "all first".into())
        .expect("valid frequencies must still lock");
}

#[test]
fn non_finite_rake_is_rejected() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut config = flop_config();
        config.tree.rake_pct = bad;
        let err = Spot::new(config).err().expect("non-finite rake_pct");
        assert!(err.contains("rake_pct"), "got: {err}");

        let mut config = flop_config();
        config.tree.rake_cap = bad;
        let err = Spot::new(config).err().expect("non-finite rake_cap");
        assert!(err.contains("rake_cap"), "got: {err}");
    }
}

#[test]
fn invalid_allin_threshold_is_rejected_in_strict_mode() {
    for bad in [0.0, -0.5, 67.0, f64::NAN, f64::INFINITY] {
        let mut config = flop_config();
        config.tree.allin_threshold = bad;
        let err = Spot::new(config)
            .err()
            .unwrap_or_else(|| panic!("allin_threshold={bad} unexpectedly accepted"));
        assert!(err.contains("allin_threshold"), "got: {err}");
    }
    for ok in [0.01, 0.67, 1.0] {
        let mut config = flop_config();
        config.tree.allin_threshold = ok;
        Spot::new(config).unwrap_or_else(|e| panic!("allin_threshold={ok} failed: {e}"));
    }
    // Lenient load stays permissive for legacy saves.
    let mut legacy = flop_config();
    legacy.tree.allin_threshold = 0.0;
    Spot::new_lenient(legacy).expect("lenient load must accept legacy allin_threshold");
}

#[test]
fn non_positive_bet_and_sub_one_raise_sizes_are_rejected_in_strict_mode() {
    for bad in [BetSize::PotPct(0.0), BetSize::PotPct(-10.0)] {
        let mut config = flop_config();
        config.tree.oop[0].bet = vec![bad];
        assert!(
            Spot::new(config).is_err(),
            "bet {bad:?} must be rejected in strict mode"
        );
    }
    for bad in [
        BetSize::PrevMult(1.0),
        BetSize::PrevMult(0.5),
        BetSize::PrevMult(-2.0),
    ] {
        let mut config = flop_config();
        config.tree.ip[0].raise = vec![bad];
        assert!(
            Spot::new(config).is_err(),
            "raise {bad:?} must be rejected in strict mode"
        );
    }
    let mut ok = flop_config();
    ok.tree.ip[0].raise = vec![BetSize::PrevMult(1.5)];
    Spot::new(ok).expect("PrevMult > 1 must build");

    // Lenient load stays permissive for legacy saves.
    let mut legacy = flop_config();
    legacy.tree.oop[0].bet = vec![BetSize::PotPct(0.0), BetSize::PotPct(50.0)];
    Spot::new_lenient(legacy).expect("lenient load must accept legacy sizes");
}

/// With allin_threshold = 1.0, a bet within dedupe tolerance (< 1e-6) of the
/// stack used to win dedupe over the real all-in and create phantom next-street
/// action nodes with < 1e-6 chips behind.
#[test]
fn near_allin_bet_snaps_instead_of_building_phantom_streets() {
    use solver::tree::{Action, KIND_ACTION, KIND_CHANCE, SENTINEL};

    let mut config = flop_config();
    config.tree.starting_pot = 100.0;
    config.tree.effective_stack = 100.0;
    config.tree.allin_threshold = 1.0;
    config.tree.add_allin = true;
    config.tree.oop = [
        StreetSizing {
            bet: vec![BetSize::PotPct(99.9999995)],
            raise: vec![],
            donk: vec![],
        },
        sizing("50", ""),
        sizing("50", ""),
    ];
    config.tree.ip = [sizing("50", ""), sizing("50", ""), sizing("50", "")];

    let spot = Spot::new(config).unwrap();
    let root = &spot.tree.nodes[0];
    let acts = &spot.tree.actions
        [root.actions_start as usize..root.actions_start as usize + root.num_children as usize];
    let bets: Vec<(usize, f64)> = acts
        .iter()
        .enumerate()
        .filter_map(|(i, a)| match *a {
            Action::Bet(x) => Some((i, x)),
            _ => None,
        })
        .collect();
    assert_eq!(
        bets.len(),
        1,
        "near-all-in and add_allin must dedupe: {bets:?}"
    );
    assert!(
        (bets[0].1 - 100.0).abs() < 1e-9,
        "bet should snap to exact all-in 100.0, got {}",
        bets[0].1
    );

    // Calling the snapped bet must lead to a pure runout with no later action nodes.
    let after_bet = spot.tree.children[root.children_start as usize + bets[0].0];
    let ip_node = &spot.tree.nodes[after_bet as usize];
    let call_idx = (0..ip_node.num_children as usize)
        .find(|&i| {
            matches!(
                spot.tree.actions[ip_node.actions_start as usize + i],
                Action::Call(_)
            )
        })
        .expect("IP must have Call");
    let after_call = spot.tree.children[ip_node.children_start as usize + call_idx];
    let mut stack = vec![after_call];
    while let Some(idx) = stack.pop() {
        let node = &spot.tree.nodes[idx as usize];
        assert_ne!(
            node.kind, KIND_ACTION,
            "found phantom post-all-in action node {idx} on street {}",
            node.street
        );
        if node.kind == KIND_CHANCE {
            for c in 0..node.num_children as usize {
                let ch = spot.tree.children[node.children_start as usize + c];
                if ch != SENTINEL {
                    stack.push(ch);
                }
            }
        }
    }
}

#[test]
fn multiway_validation_rejects_bad_rake_cap_and_allin_threshold() {
    use solver::multiway::{MwSpot, MwSpotConfig, MwTreeConfig};

    let base = || MwSpotConfig {
        board: "Ks9d4c7h2s".into(),
        ranges: ["AA,KK".into(), "QQ,JJ".into(), "TT,99".into()],
        tree: MwTreeConfig::uniform(
            30.0,
            100.0,
            &parse_sizes("50").unwrap(),
            &parse_sizes("100").unwrap(),
        ),
        seats: None,
    };
    MwSpot::new(base()).expect("valid 3-way spot must build");

    for bad in [f64::NAN, f64::INFINITY, -1.0] {
        let mut c = base();
        c.tree.rake_cap = bad;
        let err = MwSpot::new(c)
            .err()
            .unwrap_or_else(|| panic!("mw rake_cap={bad} unexpectedly accepted"));
        assert!(err.contains("rake_cap"), "got: {err}");
    }
    for bad in [0.0, -0.5, 67.0, f64::NAN, f64::INFINITY] {
        let mut c = base();
        c.tree.allin_threshold = bad;
        let err = MwSpot::new(c)
            .err()
            .unwrap_or_else(|| panic!("mw allin_threshold={bad} unexpectedly accepted"));
        assert!(err.contains("allin_threshold"), "got: {err}");
    }
    for bad in [
        BetSize::PrevMult(1.0),
        BetSize::PrevMult(0.5),
        BetSize::PrevMult(f64::NAN),
    ] {
        let mut c = base();
        c.tree.sizing[0][2].raise = vec![bad];
        assert!(MwSpot::new(c).is_err(), "mw raise {bad:?} must be rejected");
    }
}

#[test]
fn an_all_in_limit_is_a_size_of_its_own() {
    assert_eq!(
        parse_sizes("33, a300 A250.5").unwrap(),
        [
            BetSize::PotPct(33.0),
            BetSize::AllInUpTo(300.0),
            BetSize::AllInUpTo(250.5)
        ]
    );
    for bad in ["a0", "a-5", "ax", "anan", "ainf", "a 3x3"] {
        assert!(parse_sizes(bad).is_err(), "{bad}");
    }
    // the words for a plain all-in stay what they were
    assert_eq!(parse_sizes("a allin all-in").unwrap(), [BetSize::AllIn; 3]);
}

type Offered = Box<dyn Fn(&[usize]) -> Vec<String>>;

/// A river for two, three or four players: gives what is on offer after a
/// line of action numbers. Two players both have the first stack.
fn river(
    players: usize,
    pot: f64,
    stacks: [f64; 4],
    bets: Vec<BetSize>,
    raises: Vec<BetSize>,
) -> Result<Offered, String> {
    use solver::multiway::{MwSpot, MwSpotConfig, MwTreeConfig};
    use solver::multiway4::{Mw4Spot, Mw4SpotConfig, Mw4TreeConfig};

    let board = "Ks7h2d5c9s";
    let ranges = ["AA", "QQ", "JJ", "TT"];
    let text = |acts: &[solver::tree::Action]| acts.iter().map(|a| format!("{a:?}")).collect();
    Ok(match players {
        2 => {
            let sizes = StreetSizing {
                bet: bets,
                raise: raises,
                donk: vec![],
            };
            let tree = Spot::new(SpotConfig {
                board: board.into(),
                range_oop: ranges[0].into(),
                range_ip: ranges[1].into(),
                tree: TreeConfig {
                    starting_pot: pot,
                    effective_stack: stacks[0],
                    allin_threshold: 1.0,
                    oop: std::array::from_fn(|_| sizes.clone()),
                    ip: std::array::from_fn(|_| sizes.clone()),
                    ..Default::default()
                },
            })?
            .tree;
            Box::new(move |line| {
                let n = line.iter().fold(&tree.nodes[0], |n, a| {
                    &tree.nodes[tree.children[n.children_start as usize + a] as usize]
                });
                text(&tree.actions[n.actions_start as usize..][..n.num_children as usize])
            })
        }
        3 => {
            let mut t = MwTreeConfig::uniform(pot, 1.0, &bets, &raises);
            t.stacks = [stacks[0], stacks[1], stacks[2]];
            t.allin_threshold = 1.0;
            let tree = MwSpot::new(MwSpotConfig {
                board: board.into(),
                ranges: [ranges[0], ranges[1], ranges[2]].map(String::from),
                tree: t,
                seats: None,
            })?
            .tree;
            Box::new(move |line| {
                let n = line.iter().fold(&tree.nodes[0], |n, &a| {
                    &tree.nodes[tree.child(n, a) as usize]
                });
                text(&tree.actions[n.actions_start as usize..][..n.num_children as usize])
            })
        }
        _ => {
            let mut t = Mw4TreeConfig::uniform(pot, 1.0, &bets, &raises);
            t.stacks = stacks;
            t.allin_threshold = 1.0;
            let spot = Mw4Spot::new(Mw4SpotConfig::new(board, ranges, t))?;
            Box::new(move |line| {
                let nodes = &spot.tree().nodes;
                let n = line.iter().fold(&nodes[0], |n, &a| &nodes[n.actions[a].1]);
                text(&n.actions.iter().map(|a| a.0).collect::<Vec<_>>())
            })
        }
    })
}

/// "a300" is counted the way a percentage is: a bet against the pot, a raise
/// against the pot after the call. The same with two, three and four players.
#[test]
fn an_all_in_limit_leaves_out_shoves_over_it() {
    for players in 2..=4 {
        let at = |pot: f64, stack: f64, bet: &str, raise: &str, line: &[usize]| {
            let sizes = |text| parse_sizes(text).unwrap();
            river(players, pot, [stack; 4], sizes(bet), sizes(raise)).unwrap()(line)
        };
        let [bet, call] = ["Bet(20.0)", "Call(20.0)"];
        // 230 into 40 is 575%: no shove. A raise over a bet of 20 puts 210 on
        // top, into a pot of 80 after the call.
        assert_eq!(
            at(40.0, 230.0, "50 a300", "a300", &[]),
            ["Check", bet],
            "{players} players"
        );
        assert_eq!(
            at(40.0, 230.0, "50 a300", "a300", &[1]),
            ["Fold", call, "Raise(230.0)"]
        );
        assert_eq!(at(40.0, 230.0, "50 a300", "a250", &[1]), ["Fold", call]);
        // exactly the limit is within it, in tournament chips too: 201% of 12
        // million comes out a hair below the 24,120,000 it is
        assert_eq!(
            at(40.0, 120.0, "50 a300", "", &[]),
            ["Check", bet, "Bet(120.0)"]
        );
        assert_eq!(
            at(12e6, 24.12e6, "a201", "", &[]),
            ["Check", "Bet(24120000.0)"]
        );
        assert_eq!(at(12e6, 24.12e6, "a200.99", "", &[]), ["Check"]);
        // a plain "a" is offered whatever it is of the pot
        assert_eq!(
            at(40.0, 230.0, "50 a", "", &[]),
            ["Check", bet, "Bet(230.0)"]
        );
    }
}

/// With different stacks an all-in is what another player can still match,
/// and that is what the limit counts.
#[test]
fn an_all_in_limit_counts_what_the_others_can_match() {
    for players in 3..=4 {
        let limit = || vec![BetSize::AllInUpTo(300.0)];
        let at = |stacks| river(players, 40.0, stacks, limit(), vec![]).unwrap();
        // the first player has 230 and the others 100 at most: 250%
        assert_eq!(
            at([230.0, 100.0, 60.0, 60.0])(&[]),
            ["Check", "Bet(100.0)"],
            "{players} players"
        );
        // a short stack may shove its 60, and with two big ones left it is 575%
        let short = at([60.0, 230.0, 230.0, 230.0]);
        assert_eq!(short(&[]), ["Check", "Bet(60.0)"]);
        assert_eq!(short(&[0]), ["Check"]);
    }
}

#[test]
fn an_all_in_limit_must_be_a_positive_number() {
    for players in 2..=4 {
        for bad in [0.0, -300.0, f64::NAN, f64::INFINITY] {
            for raise in [false, true] {
                let mut menus = [vec![BetSize::PotPct(50.0)], vec![]];
                menus[raise as usize] = vec![BetSize::AllInUpTo(bad)];
                let [bets, raises] = menus;
                let built = river(players, 40.0, [100.0; 4], bets, raises);
                assert!(built.is_err(), "{players} players, a{bad}");
            }
        }
    }
}

/// Tournament chips: in a spot in millions rounding leaves more than a fixed
/// limit of a stack that is all in, and that was offered as one more raise
/// over the all-in. Such a spot is the same tree as in units of a million.
#[test]
fn a_spot_in_chips_is_the_same_tree() {
    for (pot, stack, oop, ip) in [
        (7.230547, 23.253439, ("a", "a"), ("33", "2.5x")),
        (8.836498, 40.188393, ("33 75", "e"), ("33", "2.5x")),
        (6.105367, 59.197638, ("33 75", "2.5x"), ("33 75", "60")),
        (55.09963, 1675.028752, ("50", "60"), ("75", "a")),
    ] {
        for board in ["KsQs2d7h7c", "KsQs2d7h"] {
            let shape = |unit: f64| {
                let mut c = flop_config();
                c.board = board.to_string();
                c.tree.starting_pot = pot * unit;
                c.tree.effective_stack = stack * unit;
                c.tree.oop = [(); 3].map(|()| sizing(oop.0, oop.1));
                c.tree.ip = [(); 3].map(|()| sizing(ip.0, ip.1));
                let tree = Spot::new(c).unwrap().tree;
                let node = |n: &Node| (n.kind, n.player, n.street, n.num_children);
                tree.nodes.iter().map(node).collect::<Vec<_>>()
            };
            let millions = shape(1.0);
            for unit in [1e3, 1e6, 1e9] {
                assert!(shape(unit) == millions, "pot {pot} million, unit {unit}");
            }
        }
    }
}
