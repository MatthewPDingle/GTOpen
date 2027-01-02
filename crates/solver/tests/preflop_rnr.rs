//! "Trust the read" in Preflop Lab hero mode (preflop/rnr.rs): anchors,
//! convergence and the readout.

use std::sync::{Arc, OnceLock};

use solver::{
    preflop::{archetypes, equity::EquityTable, PreflopConfig, PreflopSolver},
    side_game::SideGame,
};

fn table() -> Arc<EquityTable> {
    static T: OnceLock<Arc<EquityTable>> = OnceLock::new();
    T.get_or_init(|| Arc::new(EquityTable::build(4000))).clone()
}

/// 3-handed 20bb: BTN opens 2.5 or jams, one re-raise level.
fn config() -> PreflopConfig {
    PreflopConfig {
        bb_ante: 0.0,
        splash: 0.0,
        side_game: None,
        leaf_net: None,
        leaf_net_3p: None,
        leaf_net_icm: None,
        card_removal: false,
        folded_cards: false,
        limper_extra: 0.0,
        caller_extra: 0.0,
        raise_mults_oop: None,
        fourbet_mults_oop: None,
        utg_straddle: false,
        straddle: None,
        positions: vec!["BTN".into(), "SB".into(), "BB".into()],
        stack: 20.0,
        stacks: None,
        posts: vec![0.0, 0.5, 1.0],
        ante: 0.0,
        limp: false,
        open_raises: vec![2.5],
        raise_mults: vec![3.0],
        max_raises: 2,
        add_allin: true,
        allin_threshold: 0.85,
        rake_pct: 0.0,
        rake_cap: 0.0,
        no_flop_no_drop: true,
        rake_threebet: false,
        realization: "raw".into(),
        call_only_seats: vec![],
        no_cold_call_seats: vec![],
        no_limp_seats: vec![],
        open_raises_by_seat: None,
        fourbet_mults: None,
        fourbet_mults_by_seat: None,
        raise_mults_by_seat: None,
        icm: None,
    }
}

/// Solved table, then BTN hero against the given seats playing archetype
/// profiles (the rest frozen at their solved play).
fn hero_vs(ruled: &[(usize, &str)]) -> PreflopSolver {
    let mut s = PreflopSolver::new(config(), table()).unwrap();
    s.prune = false;
    solve(&mut s, 300);
    let mut profiles = vec![None; 3];
    for &(seat, name) in ruled {
        let stats = archetypes()
            .into_iter()
            .find(|(n, _)| *n == name)
            .unwrap()
            .1;
        profiles[seat] = Some(s.generate_profile(seat, &stats, name).unwrap().0);
    }
    s.set_table(vec![false; 3], profiles).unwrap();
    // the table adapts to the profiles before the hero is picked
    solve(&mut s, 300);
    s.set_hero(Some(0)).unwrap();
    s
}

fn solve(s: &mut PreflopSolver, iterations: u32) {
    for _ in 0..iterations {
        s.iterate();
    }
}

fn hero_nodes(s: &PreflopSolver) -> Vec<usize> {
    (0..s.nodes.len())
        .filter(|&i| s.nodes[i].kind == 0 && s.nodes[i].actor == 0)
        .collect()
}

#[test]
fn full_trust_is_the_max_exploit_hero_mode_solves() {
    let mut plain = hero_vs(&[(2, "Calling station")]);
    let mut dial = hero_vs(&[(2, "Calling station")]);
    dial.set_trust(Some(1.0)).unwrap();
    solve(&mut plain, 400);
    solve(&mut dial, 400);
    for node in hero_nodes(&plain) {
        let (a, b) = (plain.average_strategy(node), dial.average_strategy(node));
        let d = a
            .iter()
            .zip(&b)
            .map(|(x, y)| (x - y).abs())
            .fold(0f32, f32::max);
        assert!(d < 1e-5, "node {node}: hero strategies differ by {d}");
    }
    let (ga, ea) = plain.gaps_and_evs();
    let (gb, eb) = dial.gaps_and_evs();
    assert!(
        (ea[0] - eb[0]).abs() < 1e-5,
        "hero EV {} vs {}",
        ea[0],
        eb[0]
    );
    assert!((ga[0] - gb[0]).abs() < 1e-5);
    // the free type learned a response of its own meanwhile
    let r = dial.trust_readout().unwrap();
    assert!((r.hero_ev_vs_read - r.hero_ev_vs_mixture).abs() < 1e-6);
    assert!(r.hero_ev_vs_adapting < r.hero_ev_vs_read - 0.01, "{r:?}");
    assert_eq!(r.seats, vec![2]);
    assert!(
        dial.free_strategy(hero_nodes(&dial)[0]).is_none(),
        "the hero has no free type"
    );
}

#[test]
fn less_trust_trades_exploit_ev_for_safety_and_converges() {
    let mut s = hero_vs(&[(1, "Maniac"), (2, "Calling station")]);
    let mut readouts = Vec::new();
    for t in [1.0f32, 0.6, 0.0] {
        s.set_trust(Some(t)).unwrap();
        assert_eq!(s.iteration, 0, "a new level restarts the schedule");
        solve(&mut s, 600);
        let (gaps, _) = s.gaps_and_evs();
        let live = s.live_seats();
        assert_eq!(
            live,
            vec![true, true, true],
            "the hero and both free types learn"
        );
        let total: f64 = gaps
            .iter()
            .zip(&live)
            .filter(|(_, l)| **l)
            .map(|(g, _)| g)
            .sum();
        assert!(total < 0.05, "trust {t}: summed gap {total} bb ({gaps:?})");
        readouts.push(s.trust_readout().unwrap());
    }
    let (full, mid, none) = (&readouts[0], &readouts[1], &readouts[2]);
    assert!(
        full.hero_ev_vs_read > mid.hero_ev_vs_read
            && mid.hero_ev_vs_read > none.hero_ev_vs_read - 1e-3,
        "EV vs the read should fall with trust: {readouts:?}"
    );
    assert!(
        none.hero_ev_vs_adapting > full.hero_ev_vs_adapting + 0.01,
        "less trust should cost less against adapting seats: {readouts:?}"
    );
    // at trust 0 the hero faces only the free types
    assert!((none.hero_ev_vs_mixture - none.hero_ev_vs_adapting).abs() < 1e-6);
    println!("readouts: {readouts:?}");
}

/// Mixing the reach is exact: the hero's EV against the mixture equals the
/// trust-weighted EV over the four type pairs of two independent ruled
/// seats (coupled-deck 3-way pots and side pots included).
#[test]
fn mixed_reach_is_the_expectation_over_independent_types() {
    let mut s = hero_vs(&[(1, "Maniac"), (2, "Calling station")]);
    s.set_trust(Some(0.7)).unwrap();
    solve(&mut s, 200);
    let ev = |a: f32, b: f32| s.hero_ev_with_types(&[a, b]).unwrap();
    for t in [0.7f32, 0.3] {
        let u = 1.0 - t;
        let expected = (t * t) as f64 * ev(1.0, 1.0)
            + (t * u) as f64 * (ev(1.0, 0.0) + ev(0.0, 1.0))
            + (u * u) as f64 * ev(0.0, 0.0);
        let got = ev(t, t);
        assert!(
            (got - expected).abs() < 1e-4,
            "trust {t}: mixture {got} vs expectation {expected}"
        );
    }
}

#[test]
fn trust_needs_hero_mode_and_a_profile_and_leaves_plain_play_alone() {
    let mut s = PreflopSolver::new(config(), table()).unwrap();
    assert!(s.set_trust(Some(1.5)).is_err());
    s.set_trust(Some(0.5)).unwrap();
    // no hero: the dial is stored but inert, plain CFR runs
    solve(&mut s, 50);
    assert!(s.trust_readout().is_err());
    assert_eq!(s.live_seats(), vec![true, true, true]);
    // hero mode without profiles: still inert
    s.set_hero(Some(0)).unwrap();
    solve(&mut s, 20);
    assert!(s.trust_readout().is_err());
    assert!(s.trust_seats().is_empty());
}

/// Side pots (a short SB) and ICM payouts: the trust game still converges.
#[test]
fn side_pot_and_icm_games_still_solve_with_the_dial() {
    let mut short = config();
    short.stacks = Some(vec![20.0, 6.0, 14.0]);
    let mut icm = short.clone();
    icm.icm = Some(solver::preflop::IcmConfig {
        payouts: vec![50.0, 30.0, 20.0],
        field: vec![],
        field_groups: vec![],
        stack_off: 1.0,
        stack_off_3p: None,
        hands_ahead: 0,
        bounties: None,
    });
    for (label, cfg) in [("side pots", short), ("ICM", icm)] {
        let mut s = PreflopSolver::new(cfg, table()).unwrap();
        s.prune = false;
        assert!(s.nodes.iter().any(|n| !n.side_pots.is_empty()));
        solve(&mut s, 200);
        let mut profiles = vec![None; 3];
        for (seat, name) in [(1, "Maniac"), (2, "Calling station")] {
            let stats = archetypes()
                .into_iter()
                .find(|(n, _)| *n == name)
                .unwrap()
                .1;
            profiles[seat] = Some(s.generate_profile(seat, &stats, name).unwrap().0);
        }
        s.set_table(vec![false; 3], profiles).unwrap();
        solve(&mut s, 200);
        s.set_hero(Some(0)).unwrap();
        s.set_trust(Some(0.5)).unwrap();
        solve(&mut s, 600);
        let (gaps, _) = s.gaps_and_evs();
        let total: f64 = gaps.iter().sum();
        assert!(total < 0.05, "{label}: summed gap {total} ({gaps:?})");
        let r = s.trust_readout().unwrap();
        // the mixture sits between its pure cases (under ICM free seats that
        // adapt can help the hero: prize equity is shared three ways)
        let (lo, hi) = (
            r.hero_ev_vs_read.min(r.hero_ev_vs_adapting),
            r.hero_ev_vs_read.max(r.hero_ev_vs_adapting),
        );
        assert!(
            r.hero_ev_vs_mixture > lo - 1e-3 && r.hero_ev_vs_mixture < hi + 1e-3,
            "{label}: {r:?}"
        );
        println!("{label}: {r:?}");
    }
}

/// What the prize for 7-2 costs a hand at a flop depends on the seat's own
/// range: that of the one who plays, the learner's and not its model's. Between
/// two players of whom one is always the learner (trust 0) the money then adds
/// up to nothing.
#[test]
fn seven_deuce_goes_by_the_range_of_the_one_who_plays() {
    let cfg = PreflopConfig {
        positions: vec!["SB".into(), "BB".into()],
        posts: vec![0.5, 1.0],
        stack: 40.0,
        limp: true,
        add_allin: false,
        side_game: Some(SideGame::SevenDeuce {
            amount: 20.0,
            suited: true,
            everyone: true,
        }),
        ..config()
    };
    let mut s = PreflopSolver::new(cfg, table()).unwrap();
    solve(&mut s, 50);
    let (name, stats) = archetypes().remove(1);
    assert_eq!(name, "Nit / OMC");
    let nit = s.generate_profile(1, &stats, name).unwrap().0;
    s.set_table(vec![false; 2], vec![None, Some(nit)]).unwrap();
    s.set_hero(Some(0)).unwrap();
    s.set_trust(Some(0.0)).unwrap();
    solve(&mut s, 50);
    let (_, evs) = s.gaps_and_evs();
    println!("{evs:?}");
    assert!((evs[0] + evs[1]).abs() < 1e-4, "{evs:?}");
}

/// A save keeps the trust level and the players that adapt: the loaded game
/// reads the same and goes on as if it had never been closed (issue 348: it
/// came back as plain hero mode, with the rounds played at the old level still
/// in the hero's averages).
#[test]
fn a_save_keeps_the_trust_level_and_the_adapting_players() {
    let path = std::env::temp_dir().join(format!("gtopen-rnr-{}.gtop", std::process::id()));
    let name = path.to_str().unwrap();
    // a saved game prunes when it is loaded, as a new one does
    let play = |s: &mut PreflopSolver, iterations| {
        s.prune = false;
        solve(s, iterations);
    };
    let view = |s: &PreflopSolver| {
        let play: Vec<_> = hero_nodes(s)
            .iter()
            .map(|&node| s.average_strategy(node))
            .collect();
        let readout = s.trust_readout().ok();
        (
            play,
            s.gaps_and_evs(),
            serde_json::to_string(&readout).unwrap(),
        )
    };
    for level in [0.5, 1.0] {
        let mut s = hero_vs(&[(1, "Maniac"), (2, "Calling station")]);
        s.set_trust(Some(level)).unwrap();
        play(&mut s, 100);
        s.save_game(name).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            bytes.starts_with(b"GTOPREFLOPG\n"),
            "an older version has to refuse it"
        );
        let mut back = PreflopSolver::load_game(name, table()).unwrap();
        assert_eq!((back.trust(), back.iteration), (Some(level), 100));
        assert_eq!(back.trust_seats(), vec![1, 2]);
        for _ in 0..2 {
            assert_eq!(view(&s), view(&back));
            play(&mut s, 60);
            play(&mut back, 60);
        }
        // saved again it is the same file
        s.save_game(name).unwrap();
        let first = std::fs::read(&path).unwrap();
        let again = PreflopSolver::load_game(name, table()).unwrap();
        again.save_game(name).unwrap();
        assert!(first == std::fs::read(&path).unwrap());
        // hero off: both are back at the same table
        s.set_hero(None).unwrap();
        back.set_hero(None).unwrap();
        assert_eq!(view(&s), view(&back));
        // cut off inside the adapting players' arenas
        std::fs::write(&path, &bytes[..bytes.len() - 4]).unwrap();
        assert!(PreflopSolver::load_game(name, table()).is_err());
    }
    std::fs::remove_file(path).unwrap();
}

/// Where the level does not shape the solve the file stays one that every
/// version reads. A game's own format still counts below the level's.
#[test]
fn a_save_where_the_dial_does_nothing_keeps_its_old_format() {
    let path = std::env::temp_dir().join(format!("gtopen-rnr-plain-{}.gtop", std::process::id()));
    let name = path.to_str().unwrap();
    let saved = |s: &PreflopSolver| {
        s.save_game(name).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let end = 12 + bytes[12..].iter().position(|&b| b == b'\n').unwrap();
        let header: serde_json::Value = serde_json::from_slice(&bytes[12..end]).unwrap();
        (bytes[10], header, bytes[end..].to_vec())
    };
    let write = |version: u8, header: &serde_json::Value, rest: &[u8]| {
        let mut bytes = b"GTOPREFLOP".to_vec();
        bytes.extend([version, b'\n']);
        bytes.extend(serde_json::to_vec(header).unwrap());
        bytes.extend_from_slice(rest);
        std::fs::write(&path, bytes).unwrap();
        PreflopSolver::load_game(name, table()).err()
    };
    let mut s = hero_vs(&[(2, "Calling station")]);
    let (version, header, _) = saved(&s);
    assert_eq!(version, b'2');
    assert!(header.get("trust").is_none() && header.get("free_seats").is_none());
    // a level without a hero waits for one
    s.set_hero(None).unwrap();
    s.set_trust(Some(0.4)).unwrap();
    let (version, header, _) = saved(&s);
    assert_eq!(version, b'2');
    assert!(header.get("free_seats").is_none());
    let back = PreflopSolver::load_game(name, table()).unwrap();
    assert_eq!(back.trust(), Some(0.4));
    // with one, saved before its first round, nobody has adapted yet
    s.set_hero(Some(0)).unwrap();
    let (version, header, _) = saved(&s);
    assert_eq!(version, b'G');
    assert!(header.get("free_seats").is_none());
    let mut back = PreflopSolver::load_game(name, table()).unwrap();
    back.prune = false;
    solve(&mut s, 30);
    solve(&mut back, 30);
    assert_eq!(s.average_strategy(0), back.average_strategy(0));
    // a damaged level or list of players is refused
    let (_, good, rest) = saved(&s);
    assert_eq!(good["free_seats"], serde_json::json!([2]));
    assert_eq!(write(b'G', &good, &rest), None);
    for (field, value) in [
        ("trust", serde_json::json!(1.5)),
        ("trust", serde_json::Value::Null),
        ("free_seats", serde_json::json!([1])),
        ("free_seats", serde_json::json!([])),
        ("hero", serde_json::Value::Null),
    ] {
        let mut bad = good.clone();
        bad[field] = value;
        assert!(write(b'G', &bad, &rest).is_some(), "{field}");
    }
    // a side game and a straddle ride along under the level's format
    let mut cfg = config();
    cfg.side_game = serde_json::from_value(
        serde_json::json!({"kind": "stand_up", "amount": 1.0, "standing": [true, true, false]}),
    )
    .unwrap();
    let mut s = PreflopSolver::new(cfg.clone(), table()).unwrap();
    solve(&mut s, 20);
    let stats = archetypes().into_iter().find(|(n, _)| *n == "Maniac");
    let profile = s.generate_profile(2, &stats.unwrap().1, "Maniac").unwrap();
    s.set_table(vec![false; 3], vec![None, None, Some(profile.0)])
        .unwrap();
    solve(&mut s, 20);
    s.set_hero(Some(0)).unwrap();
    s.set_trust(Some(0.6)).unwrap();
    solve(&mut s, 20);
    assert_eq!(saved(&s).0, b'G');
    let mut back = PreflopSolver::load_game(name, table()).unwrap();
    assert_eq!(back.cfg.side_game, cfg.side_game);
    solve(&mut s, 20);
    solve(&mut back, 20);
    assert_eq!(s.average_strategy(0), back.average_strategy(0));
    std::fs::remove_file(path).unwrap();
}
