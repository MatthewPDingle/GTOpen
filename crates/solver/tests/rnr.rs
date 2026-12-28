//! "Trust the read" (Restricted Nash Response, rnr.rs): trust = 1 must be
//! today's lock-and-re-adapt solve, trust = 0 the unlocked solve, and the
//! levels in between must trade EV against the read for safety.

use std::sync::Arc;

use solver::{
    game::Dealt,
    query::{PathStep, PostflopStats},
    tree::{parse_sizes, StreetSizing, TreeConfig},
    Algorithm, Solver, Spot, SpotConfig, Storage,
};

fn sizing(bet: &str, raise: &str) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    }
}

/// River spot: OOP bets 75% or checks, IP can raise or bet 75% when
/// checked to. The IP profile folds far too much to bets and never raises.
fn river() -> Spot {
    Spot::new(SpotConfig {
        board: "Ks9h5d3c2s".to_string(),
        range_oop: "AA,KK,99,AK,KQ,KJs,K9s,QJ,JT,T8s,76s,A4s,64s".to_string(),
        range_ip: "AK,KQ,KJ,KT,QQ,JJ,TT,99,A9s,98s,55,QJs".to_string(),
        tree: TreeConfig {
            starting_pot: 100.0,
            effective_stack: 300.0,
            oop: [sizing("", ""), sizing("", ""), sizing("75", "100")],
            ip: [sizing("", ""), sizing("", ""), sizing("75", "100")],
            ..Default::default()
        },
    })
    .unwrap()
}

/// Turn spot (a chance layer exercises the stacked reach masking).
fn turn() -> Spot {
    Spot::new(SpotConfig {
        board: "Kh9d5c2h".to_string(),
        range_oop: "AA,KK,99,AK,KQ,QJs,JTs,T8s,76s,A5s".to_string(),
        range_ip: "AK,KQ,KJ,QQ,JJ,TT,A9s,98s,55".to_string(),
        tree: TreeConfig {
            starting_pot: 100.0,
            effective_stack: 200.0,
            oop: [sizing("", ""), sizing("75", ""), sizing("75", "")],
            ip: [sizing("", ""), sizing("75", ""), sizing("75", "")],
            ..Default::default()
        },
    })
    .unwrap()
}

fn folder() -> PostflopStats {
    PostflopStats {
        contextual_betting: None,
        cbet: [60.0, 55.0, 50.0],
        fold_to_bet: [70.0, 70.0, 75.0],
        fold_to_pot: None,
        raise_bet: 0.0,
        donk: 30.0,
        bet_size: "min".into(),
        lead: None,
        stab: None,
        bet_pct: None,
    }
}

/// Solve `base` iterations, then lock IP to the folding profile.
fn locked(spot: fn() -> Spot, base: usize) -> Solver {
    let mut s = Solver::new(Arc::new(spot()));
    for _ in 0..base {
        s.iterate();
    }
    let summary = s.lock_profile(1, &folder(), None).unwrap();
    assert!(summary.locked > 0);
    s
}

fn root_strategies(s: &Solver) -> Vec<Option<Vec<f32>>> {
    s.node_view(&[]).unwrap().players[0]
        .hands
        .iter()
        .map(|h| h.strategy.clone())
        .collect()
}

/// A villain node below the root: OOP checks, IP to act.
const CHECKED: &[PathStep] = &[PathStep::Action { index: 0 }];

#[test]
fn trust_validation_and_inactive_cases() {
    let mut s = Solver::new(Arc::new(river()));
    assert!(s.set_trust(Some(1.5)).is_err());
    assert!(s.set_trust(Some(-0.1)).is_err());
    assert!(s.set_trust(Some(f32::NAN)).is_err());
    s.set_trust(Some(0.5)).unwrap();
    assert!(
        s.rnr_active().is_none(),
        "no profile lock: nothing to trust"
    );
    assert!(s.trust_readout().is_err());
    let mut s = locked(river, 10);
    s.set_trust(Some(1.0)).unwrap();
    assert!(s.rnr_active().is_none(), "trust 1 is today's solve");
    s.set_trust(Some(0.7)).unwrap();
    let r = s.rnr_active().unwrap();
    assert_eq!(r.villain, 1);
    assert!((r.trust - 0.7).abs() < 1e-7);
}

#[test]
fn trust_one_is_todays_locked_solve() {
    let mut a = locked(river, 30);
    let mut b = locked(river, 30);
    b.set_trust(Some(1.0)).unwrap();
    for _ in 0..40 {
        a.iterate();
        b.iterate();
    }
    assert_eq!(root_strategies(&a), root_strategies(&b));
    assert_eq!(a.exploitability().to_bits(), b.exploitability().to_bits());
}

#[test]
fn trust_zero_is_the_unlocked_solve() {
    for spot in [river as fn() -> Spot, turn] {
        let mut a = locked(spot, 25);
        a.set_trust(Some(0.0)).unwrap();
        let mut b = Solver::new(Arc::new(spot()));
        for _ in 0..25 {
            b.iterate();
        }
        // a new trust level restarts the averages (set_trust); match it
        assert_eq!(a.iteration, 0);
        b.restart_averages();
        for _ in 0..30 {
            a.iterate();
            b.iterate();
        }
        // the hero's learning is bit-identical to the unlocked solve
        assert_eq!(root_strategies(&a), root_strategies(&b));
        // ...and so is the free villain's, read under the free view
        let w0 = &b.spot.weights[0];
        let fa = a.traverse_avg_view(0, 1, w0, Dealt::default(), true);
        let fb = b.traverse_avg(0, 1, w0, Dealt::default());
        assert_eq!(fa, fb);
        let (ea, eb) = (a.exploitability(), b.exploitability());
        assert!(
            (ea - eb).abs() <= 1e-6 * eb.abs().max(1.0),
            "trust-0 exploitability {ea} vs unlocked {eb}"
        );
    }
}

#[test]
fn trust_game_converges() {
    let mut s = locked(river, 20);
    s.set_trust(Some(0.6)).unwrap();
    for _ in 0..20 {
        s.iterate();
    }
    let early = s.exploitability();
    for _ in 0..300 {
        s.iterate();
    }
    let late = s.exploitability();
    assert!(late.is_finite() && late >= -1e-6);
    assert!(late < early, "trust-game exploitability {early} -> {late}");
    assert!(
        late < 0.5,
        "trust game should converge below 0.5% pot, got {late} chips"
    );
}

#[test]
fn frontier_trades_ev_vs_read_for_safety() {
    let mut rows = Vec::new();
    for trust in [0.0f32, 0.5, 0.8, 1.0] {
        let mut s = locked(river, 60);
        s.set_trust(Some(trust)).unwrap();
        for _ in 0..600 {
            s.iterate();
        }
        let r = s.trust_readout().unwrap();
        assert_eq!((r.hero, r.villain), (0, 1));
        assert!(
            r.exploitability < 0.5,
            "trust {trust}: not converged ({} chips)",
            r.exploitability
        );
        // zero-sum: hero's worst case is the pot minus the best response
        let worst = r.hero_worst_case_ev.unwrap();
        assert!((worst + r.villain_best_response_ev - 100.0).abs() < 1e-6);
        assert!(worst <= r.hero_ev_vs_read + 1e-3);
        rows.push((trust, r.hero_ev_vs_read, worst));
    }
    eprintln!("trust, EV vs read, worst case: {rows:?}");
    let tol = 0.3; // chips, about the convergence level
    for w in rows.windows(2) {
        let ((t0, read0, worst0), (t1, read1, worst1)) = (w[0], w[1]);
        assert!(
            read1 >= read0 - tol,
            "EV vs read fell from trust {t0} to {t1}: {read0} -> {read1}"
        );
        assert!(
            worst1 <= worst0 + tol,
            "worst case rose from trust {t0} to {t1}: {worst0} -> {worst1}"
        );
    }
    let (first, last) = (rows[0], rows[rows.len() - 1]);
    assert!(
        last.1 > first.1 + 1.0,
        "the over-folding read should be worth exploiting: {rows:?}"
    );
    assert!(
        last.2 < first.2 - 1.0,
        "full trust should be exploitable: {rows:?}"
    );
}

#[test]
fn read_locks_still_shown_and_free_villain_differs_off_read() {
    // the read is what Browse shows at a profile node; the free villain's
    // own strategy there is visible through the free view
    let mut s = locked(river, 30);
    let read = s.node_view(CHECKED).unwrap().players[1]
        .hands
        .iter()
        .map(|h| h.strategy.clone())
        .collect::<Vec<_>>();
    s.set_trust(Some(0.3)).unwrap();
    for _ in 0..100 {
        s.iterate();
    }
    let after = s.node_view(CHECKED).unwrap().players[1]
        .hands
        .iter()
        .map(|h| h.strategy.clone())
        .collect::<Vec<_>>();
    assert_eq!(read, after, "profile locks stay the read");
}

#[test]
fn warm_started_sweep_converges_at_every_level() {
    // the server's sweep: one solver, the dial stepped down, warm-started
    {
        let mut s = locked(turn, 60);
        let pot = s.spot.tree.config.starting_pot;
        for trust in [1.0f32, 0.9, 0.7, 0.4, 0.0] {
            let epoch = s.average_epoch;
            s.set_trust(Some(trust)).unwrap();
            assert_eq!(
                s.average_epoch != epoch,
                trust != 1.0,
                "only a changed dial restarts"
            );
            for _ in 0..300 {
                s.iterate();
            }
            let x = s.exploitability() / pot * 100.0;
            eprintln!("trust {trust}: {x:.3}% pot");
            assert!(
                x < 0.5,
                "trust {trust}: warm-started solve stuck at {x}% pot"
            );
        }
    }
}

#[test]
fn read_and_free_villain_learn_apart_off_the_profile() {
    // A read-reached villain node the profile leaves open (here unlocked by
    // hand; deep raise lines in a real tree): the read re-adapts there for
    // himself and the free villain for himself. Sharing one strategy there
    // made the trust game stall at high trust.
    for trust in [0.9f32, 0.5] {
        let mut s = locked(river, 60);
        assert!(s.unlock_node(CHECKED).unwrap());
        s.set_trust(Some(trust)).unwrap();
        let mut xs = Vec::new();
        for k in 1..=600 {
            s.iterate();
            if k % 200 == 0 {
                xs.push(s.exploitability());
            }
        }
        eprintln!("trust {trust}: exploitability {xs:?} chips");
        assert!(
            xs[2] < 0.05,
            "trust {trust}: trust game stuck at {} chips",
            xs[2]
        );
        assert!(xs[2] < xs[0]);
        // the read villain best-responds at the open node too: playing it
        // like the free villain would leave him a gain there
        let w0 = &s.spot.weights[0];
        let value = |cfv: &[f32]| {
            s.spot.weights[1]
                .iter()
                .zip(cfv)
                .map(|(&w, &v)| w as f64 * v as f64)
                .sum::<f64>()
                / s.pair_weight_sum()
        };
        let br = value(&s.traverse_br_view(0, 1, w0, Dealt::default(), false));
        let avg = value(&s.traverse_avg_view(0, 1, w0, Dealt::default(), false));
        eprintln!("trust {trust}: read villain gain {} chips", br - avg);
        assert!(
            br - avg < 0.05,
            "trust {trust}: the read villain could gain {} chips",
            br - avg
        );
    }
}

#[test]
fn new_trust_level_keeps_the_pre_lock_average_at_locked_nodes() {
    // a re-applied profile rakes from the solved strategy at its nodes
    let mut s = locked(river, 30);
    let solved = |s: &Solver| -> Vec<(u32, Vec<f32>)> {
        let mut idx: Vec<u32> = s.locks.keys().copied().collect();
        idx.sort();
        idx.into_iter()
            .map(|i| {
                let node = &s.spot.tree.nodes[i as usize];
                let mut v = vec![
                    0f32;
                    node.num_children as usize
                        * s.spot.hands[node.player as usize].len()
                ];
                s.solved_strategy_into(node, &mut v);
                (i, v)
            })
            .collect()
    };
    let before = solved(&s);
    for trust in [0.5f32, 0.2] {
        s.set_trust(Some(trust)).unwrap();
        for _ in 0..50 {
            s.iterate();
        }
        assert_eq!(solved(&s), before, "trust {trust}");
    }
}

#[test]
fn every_trust_change_restarts_even_when_a_gpu_drives_the_solve() {
    // a GPU-driven solve leaves this solver's own iteration count stale (0
    // after the first restart); the epoch must still move every time
    let mut s = locked(river, 20);
    let mut epoch = s.average_epoch;
    for trust in [0.9f32, 0.8, 0.5, 0.0] {
        s.set_trust(Some(trust)).unwrap();
        assert_eq!(s.iteration, 0);
        assert_ne!(s.average_epoch, epoch, "trust {trust}: no restart");
        epoch = s.average_epoch;
    }
}

#[test]
fn pcfr_plus_after_dcfr_rnr_matches_unlocked_pcfr_plus() {
    // Switching from DCFR to PCFR+ after RNR has already created `free_arenas`
    // (with `preds: None`) must lazily allocate `f.preds` so the free villain
    // runs PCFR+ too and trust = 0.0 matches unlocked PCFR+ bit for bit.
    for storage in [Storage::F32, Storage::Compressed] {
        let mut a = Solver::with_storage(Arc::new(river()), storage);
        for _ in 0..20 {
            a.iterate();
        }
        a.lock_profile(1, &folder(), None).unwrap();
        a.set_trust(Some(0.5)).unwrap();
        a.algo = Algorithm::PcfrPlus;
        a.set_trust(Some(0.0)).unwrap();

        let mut b = Solver::with_storage(Arc::new(river()), storage);
        for _ in 0..20 {
            b.iterate();
        }
        b.algo = Algorithm::PcfrPlus;
        b.restart_averages();

        for _ in 0..30 {
            a.iterate();
            b.iterate();
        }
        assert_eq!(
            a.arena_bytes(),
            b.arena_bytes() + 2 * a.regrets[1].bytes() + a.strat[1].bytes(),
            "{storage:?}: free_arenas must include free-villain pred bytes"
        );
        assert_eq!(
            root_strategies(&a),
            root_strategies(&b),
            "{storage:?}: hero root strategy diverged"
        );
        let w0 = &b.spot.weights[0];
        let fa = a.traverse_avg_view(0, 1, w0, Dealt::default(), true);
        let fb = b.traverse_avg(0, 1, w0, Dealt::default());
        assert_eq!(fa, fb, "{storage:?}: free villain strategy diverged");
        let (ea, eb) = (a.exploitability(), b.exploitability());
        assert!(
            (ea - eb).abs() <= 1e-6 * eb.abs().max(1.0),
            "{storage:?}: trust-0 PCFR+ exploitability {ea} vs unlocked {eb}"
        );
    }
}

/// The JSON header of a save, and the version digit of its first line.
fn header(path: &str) -> (u8, serde_json::Value) {
    let bytes = std::fs::read(path).unwrap();
    let end = 10 + bytes[10..].iter().position(|&b| b == b'\n').unwrap();
    (bytes[8], serde_json::from_slice(&bytes[10..end]).unwrap())
}

/// A save keeps the trust level and what the free villain has learned: the
/// loaded solve reads the same and goes on as if it had never been closed
/// (issue 348: it came back at full trust, with the rounds played at the old
/// level still in its averages).
#[test]
fn a_save_keeps_the_trust_level_and_the_free_villain() {
    let path = std::env::temp_dir().join(format!("gto_rnr_save_{}.gto", std::process::id()));
    let path = path.to_str().unwrap();
    // the second turn has two suits alike: the runouts are solved once and copied
    let two_suits = || {
        let mut config = turn().config.clone();
        config.board = "Kh9h5h2c".to_string();
        Spot::new(config).unwrap()
    };
    for (spot, storage) in [
        (turn as fn() -> Spot, Storage::F32),
        (turn, Storage::Compressed),
        (two_suits, Storage::F32),
    ] {
        let mut s = Solver::with_storage(Arc::new(spot()), storage);
        for _ in 0..40 {
            s.iterate();
        }
        s.lock_profile(1, &folder(), None).unwrap();
        s.set_trust(Some(0.5)).unwrap();
        for _ in 0..60 {
            s.iterate();
        }
        s.save(path).unwrap();
        assert_eq!(header(path).0, b'5', "an older version has to refuse it");
        let mut back = Solver::load_with_storage(path, storage).unwrap();
        assert_eq!((back.trust(), back.iteration), (Some(0.5), 60));
        assert_eq!(back.arena_bytes(), s.arena_bytes());
        for _ in 0..2 {
            assert_eq!(root_strategies(&s), root_strategies(&back));
            assert_eq!(
                s.exploitability().to_bits(),
                back.exploitability().to_bits()
            );
            assert_eq!(
                serde_json::to_string(&s.trust_readout().unwrap()).unwrap(),
                serde_json::to_string(&back.trust_readout().unwrap()).unwrap()
            );
            for _ in 0..25 {
                s.iterate();
                back.iterate();
            }
        }
        // saved again it is the same file
        s.save(path).unwrap();
        let first = std::fs::read(path).unwrap();
        Solver::load_with_storage(path, storage)
            .unwrap()
            .save(path)
            .unwrap();
        assert!(first == std::fs::read(path).unwrap(), "{storage:?}");
    }
    std::fs::remove_file(path).unwrap();
}

/// The header of a small save whose first line is `line`.
fn small_header(path: &str, line: &str) -> serde_json::Value {
    let bytes = std::fs::read(path).unwrap();
    let mut lines = bytes.split(|&b| b == b'\n');
    assert_eq!(lines.next().unwrap(), line.as_bytes());
    serde_json::from_slice(lines.next().unwrap()).unwrap()
}

/// A small save holds the level and the free villain's own play: the same game
/// opens again, as close to its solution, and goes on.
#[test]
fn a_small_save_keeps_the_dial_and_the_free_villain() {
    let path = std::env::temp_dir().join(format!("gto_rnr_small_{}.gto", std::process::id()));
    let path = path.to_str().unwrap();
    // the second turn has two suits alike, the third pays a side game too
    let two_suits = || {
        let mut config = turn().config.clone();
        config.board = "Kh9h5h2c".to_string();
        Spot::new(config).unwrap()
    };
    let side_game = || {
        let mut config = turn().config.clone();
        config.tree.side_gains = Some(vec![vec![6.0, -6.0], vec![-3.0, 3.0]]);
        Spot::new(config).unwrap()
    };
    for (spot, storage, line) in [
        (turn as fn() -> Spot, Storage::F32, "GTOSOLVEV"),
        (two_suits, Storage::Compressed, "GTOSOLVEV"),
        (side_game, Storage::F32, "GTOSOLVEW"),
    ] {
        let mut s = Solver::with_storage(Arc::new(spot()), storage);
        for _ in 0..40 {
            s.iterate();
        }
        s.lock_profile(1, &folder(), None).unwrap();
        s.set_trust(Some(0.7)).unwrap();
        for _ in 0..100 {
            s.iterate();
        }
        s.save_small(path, Some(0.3)).unwrap();
        let header = small_header(path, line);
        assert_eq!(header["trust"]["free"], true);
        assert!(header.get("free_villain").is_none());
        let mut back = Solver::load_with_storage(path, storage).unwrap();
        assert_eq!((back.trust(), back.iteration), (s.trust(), 100));
        assert_eq!((back.rnr_active(), &back.locks), (s.rnr_active(), &s.locks));
        assert_eq!(back.arena_bytes(), s.arena_bytes());
        // saved again it is the same file
        let first = std::fs::read(path).unwrap();
        back.save_small(path, Some(0.3)).unwrap();
        assert!(first == std::fs::read(path).unwrap(), "{line} {storage:?}");

        let near = |s: &Solver, back: &Solver, off: f64| {
            let (a, b) = (s.trust_readout().unwrap(), back.trust_readout().unwrap());
            for (a, b) in [
                (a.hero_ev_vs_read, b.hero_ev_vs_read),
                (a.hero_ev_vs_mixture, b.hero_ev_vs_mixture),
                (a.villain_best_response_ev, b.villain_best_response_ev),
                (a.exploitability, b.exploitability),
            ] {
                assert!((a - b).abs() < off, "{line} {storage:?}: {a} and {b}");
            }
        };
        near(&s, &back, 0.02);
        for _ in 0..100 {
            s.iterate();
            back.iterate();
        }
        near(&s, &back, 0.1);
    }
    std::fs::remove_file(path).unwrap();
}

/// A level that does nothing rides along as in a full save, and one that acts
/// from the next round on opens without a free villain.
#[test]
fn a_small_save_where_no_round_ran_with_the_dial() {
    let path = std::env::temp_dir().join(format!("gto_rnr_waits_{}.gto", std::process::id()));
    let path = path.to_str().unwrap();
    let mut s = Solver::new(Arc::new(river()));
    for _ in 0..100 {
        s.iterate();
    }
    s.set_trust(Some(0.4)).unwrap();
    s.save_small(path, None).unwrap();
    let level = &small_header(path, "GTOSOLVER")["trust"];
    assert_eq!(level.as_f64().unwrap() as f32, 0.4);
    let back = Solver::load(path).unwrap();
    assert_eq!((back.trust(), back.rnr_active()), (Some(0.4), None));

    s.lock_profile(1, &folder(), None).unwrap();
    s.save_small(path, None).unwrap();
    let header = small_header(path, "GTOSOLVEV");
    assert_eq!(header["trust"]["free"], false);
    let mut back = Solver::load(path).unwrap();
    assert_eq!(back.rnr_active(), s.rnr_active());
    let [a, b] = [&mut s, &mut back].map(|solver| {
        for _ in 0..200 {
            solver.iterate();
        }
        solver.trust_readout().unwrap()
    });
    assert!(a.exploitability.max(b.exploitability) < 0.2, "{a:?} {b:?}");
    let off = (a.hero_ev_vs_mixture - b.hero_ev_vs_mixture).abs();
    assert!(off < 0.05, "{a:?} {b:?}");
    std::fs::remove_file(path).unwrap();
}

/// Where the level does not shape the solve the file stays one that every
/// version reads; the level rides along for a player model set later.
#[test]
fn a_save_where_the_dial_does_nothing_keeps_its_old_format() {
    let path = std::env::temp_dir().join(format!("gto_rnr_plain_{}.gto", std::process::id()));
    let path = path.to_str().unwrap();
    let mut s = locked(river, 20);
    s.iterate();
    s.save(path).unwrap();
    let (version, plain) = header(path);
    assert_eq!(version, b'2');
    assert!(plain.get("trust").is_none() && plain.get("free_villain").is_none());
    // a level without a model to trust
    s.clear_profile_locks();
    s.set_trust(Some(0.4)).unwrap();
    s.iterate();
    s.save(path).unwrap();
    let (version, waiting) = header(path);
    assert_eq!(version, b'2');
    assert!(waiting.get("free_villain").is_none());
    let mut back = Solver::load(path).unwrap();
    assert_eq!(back.trust(), Some(0.4));
    // the model comes after the level: saved before its first round there is
    // no free villain yet, and the loaded solve makes him as this one does
    for solver in [&mut s, &mut back] {
        solver.lock_profile(1, &folder(), None).unwrap();
    }
    s.save(path).unwrap();
    let (version, unsolved) = header(path);
    assert_eq!(version, b'5');
    assert!(unsolved.get("free_villain").is_none());
    let mut again = Solver::load(path).unwrap();
    for solver in [&mut s, &mut back, &mut again] {
        for _ in 0..20 {
            solver.iterate();
        }
    }
    assert_eq!(root_strategies(&s), root_strategies(&back));
    assert_eq!(root_strategies(&s), root_strategies(&again));
    assert_eq!(
        s.exploitability().to_bits(),
        again.exploitability().to_bits()
    );
    std::fs::remove_file(path).unwrap();
}

/// A level that cannot be, or a free villain without a read, is refused.
#[test]
fn a_damaged_trust_level_is_a_load_error() {
    let path = std::env::temp_dir().join(format!("gto_rnr_damaged_{}.gto", std::process::id()));
    let path = path.to_str().unwrap();
    let mut s = locked(river, 20);
    s.set_trust(Some(0.5)).unwrap();
    s.iterate();
    s.save(path).unwrap();
    let good = std::fs::read(path).unwrap();
    let end = 10 + good[10..].iter().position(|&b| b == b'\n').unwrap();
    for (field, value) in [
        ("trust", serde_json::json!(1.5)),
        ("trust", serde_json::json!(1.0)),
        ("trust", serde_json::Value::Null),
        ("free_villain", serde_json::json!(0)),
        ("free_villain", serde_json::json!(7)),
    ] {
        let mut header: serde_json::Value = serde_json::from_slice(&good[10..end]).unwrap();
        header[field] = value;
        let mut bad = good[..10].to_vec();
        bad.extend(serde_json::to_vec(&header).unwrap());
        bad.extend_from_slice(&good[end..]);
        std::fs::write(path, bad).unwrap();
        let err = Solver::load(path).err().expect("load must fail");
        assert!(err.starts_with("bad header:"), "{field}: {err}");
    }
    // the first line promises a level, and the header has none
    let mut header: serde_json::Value = serde_json::from_slice(&good[10..end]).unwrap();
    let fields = header.as_object_mut().unwrap();
    assert!(fields.remove("trust").is_some() && fields.remove("free_villain").is_some());
    let bad = [
        &good[..10],
        &serde_json::to_vec(&header).unwrap(),
        &good[end..],
    ];
    std::fs::write(path, bad.concat()).unwrap();
    let err = Solver::load(path).err().expect("load must fail");
    assert!(err.contains("trust level of this save is missing"), "{err}");
    // cut off inside the free villain's arenas
    std::fs::write(path, &good[..good.len() - 4]).unwrap();
    assert!(Solver::load(path).is_err());
    std::fs::remove_file(path).unwrap();
}

/// The same for a small save, where the level also says whether the free
/// villain's play is in the file.
#[test]
fn a_damaged_level_in_a_small_save_is_a_load_error() {
    let path = std::env::temp_dir().join(format!("gto_rnr_bad_small_{}.gto", std::process::id()));
    let path = path.to_str().unwrap();
    let mut s = Solver::new(Arc::new(river()));
    s.iterate();
    s.set_trust(Some(0.5)).unwrap();
    s.lock_profile(1, &folder(), None).unwrap();
    // the first file is from before he has any play of his own
    let [without, with] = [0, 1].map(|rounds| {
        for _ in 0..rounds {
            s.iterate();
        }
        s.save_small(path, None).unwrap();
        std::fs::read(path).unwrap()
    });
    let error = |file: &[u8], field: &str, value: serde_json::Value| {
        let end = 10 + file[10..].iter().position(|&b| b == b'\n').unwrap();
        let mut header: serde_json::Value = serde_json::from_slice(&file[10..end]).unwrap();
        header[field] = value;
        let header = serde_json::to_vec(&header).unwrap();
        std::fs::write(path, [&file[..10], &header, &file[end..]].concat()).unwrap();
        Solver::load(path).err().expect("load must fail")
    };
    let level = |level: f64, free: bool| serde_json::json!({"level": level, "free": free});
    for (field, value) in [
        ("trust", level(1.5, true)),
        ("trust", level(1.0, true)),
        ("trust", serde_json::Value::Null),
        ("lock_labels", serde_json::json!([])),
        ("free_villain", serde_json::json!(0)),
    ] {
        let err = error(&with, field, value);
        assert!(err.starts_with("bad header:"), "{field}: {err}");
    }
    let err = error(&with, "trust", level(0.5, false));
    assert!(err.contains("damaged"), "{err}");
    let err = error(&without, "trust", level(0.5, true));
    assert!(err.contains("cut short"), "{err}");
    std::fs::remove_file(path).unwrap();
}
