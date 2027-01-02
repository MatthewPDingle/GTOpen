//! A solve whose locks changed goes on from its last answer, which counts as
//! a few rounds (warm.rs, `restart_after_locks`): it gets to the new answer
//! sooner than by outweighing every round of the old one.

use std::sync::Arc;

use solver::{
    query::{LockMode, PathStep, PostflopStats},
    tree::{parse_sizes, StreetSizing, TreeConfig},
    warm::WARM_CLOCK,
    Algorithm, Solver, Spot, SpotConfig, Storage,
};

const TARGET: f64 = 0.15;

fn turn() -> Solver {
    let sizing = |bet: &str| StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes("60").unwrap(),
        donk: vec![],
    };
    let spot = Spot::new(SpotConfig {
        board: "Kh9d5c2h".to_string(),
        range_oop: "AA,KK,99,55,AK,KQ,KJs,QJs,JTs,T9s,T8s,76s,A5s,A4s,65s".to_string(),
        range_ip: "AK,KQ,KJ,KTs,QQ,JJ,TT,A9s,98s,55,22,QJs,JTs,87s,A5s".to_string(),
        tree: TreeConfig {
            starting_pot: 100.0,
            effective_stack: 600.0,
            oop: [sizing(""), sizing("75"), sizing("75")],
            ip: [sizing(""), sizing("50"), sizing("75")],
            ..Default::default()
        },
    })
    .unwrap();
    Solver::with_storage(Arc::new(spot), Storage::Compressed)
}

/// Rounds to TARGET % pot, measured every 10 (at most 3,000).
fn rounds(s: &mut Solver) -> u32 {
    let mut done = 0;
    loop {
        for _ in 0..10 {
            s.iterate();
        }
        done += 10;
        if s.exploitability() <= TARGET || done >= 3000 {
            return done;
        }
    }
}

fn after_check() -> Vec<PathStep> {
    vec![PathStep::Action { index: 0 }]
}

/// The button never bets the turn.
fn never_bets(s: &mut Solver) {
    let freqs = vec![1.0, 0.0];
    s.lock_node(&after_check(), LockMode::Range { freqs }, "check".into())
        .unwrap();
}

/// The button always bets it.
fn always_bets(s: &mut Solver) {
    let freqs = vec![0.0, 1.0];
    s.lock_node(&after_check(), LockMode::Range { freqs }, "bet".into())
        .unwrap();
}

#[test]
fn a_lock_is_answered_in_fewer_rounds() {
    let mut s = turn();
    rounds(&mut s);
    s.ensure_symmetric();
    assert!(!s.locks_moved());
    always_bets(&mut s);
    assert!(s.locks_moved());

    let mut on = s.fork().unwrap();
    let went_on = rounds(&mut on);

    let before = s.node_view(&[]).unwrap();
    let count = s.iteration;
    s.restart_after_locks(count);
    assert_eq!(s.iteration, WARM_CLOCK);
    assert!(!s.locks_moved());
    // the averages count for less and say the same
    let after = s.node_view(&[]).unwrap();
    for (a, b) in before.players[0].hands.iter().zip(&after.players[0].hands) {
        for (x, y) in a.strategy.iter().flatten().zip(b.strategy.iter().flatten()) {
            assert!((x - y).abs() < 1e-5, "{}: {x} vs {y}", a.combo);
        }
    }
    let restarted = rounds(&mut s);
    println!("went on {went_on}, restarted {restarted}");
    // 120 against 230. A lock that changes less, the button never betting, is
    // answered about as soon by going on.
    assert!(restarted * 3 <= went_on * 2, "{restarted} vs {went_on}");
}

#[test]
fn a_player_model_is_answered_in_fewer_rounds() {
    let mut s = turn();
    rounds(&mut s);
    s.ensure_symmetric();
    let stats = PostflopStats {
        contextual_betting: None,
        cbet: [75.0, 60.0, 50.0],
        fold_to_bet: [60.0, 60.0, 65.0],
        fold_to_pot: None,
        raise_bet: 3.0,
        donk: 10.0,
        bet_size: "min".into(),
        lead: None,
        stab: None,
        bet_pct: None,
    };
    s.lock_profile(1, &stats, Some(1)).unwrap();
    let mut on = s.fork().unwrap();
    let went_on = rounds(&mut on);
    let count = s.iteration;
    s.restart_after_locks(count);
    // only one player learns, and he starts from nothing
    assert_eq!(s.iteration, 0);
    let regrets = |s: &Solver, p: usize| match &s.regrets[p] {
        solver::store::Store::I16 { q, .. } => q.as_slice().iter().any(|&x| x != 0),
        _ => unreachable!("the arenas are compressed"),
    };
    assert!(!regrets(&s, 0) && regrets(&s, 1));
    let restarted = rounds(&mut s);
    println!("went on {went_on}, restarted {restarted}");
    assert!(restarted * 5 <= went_on, "{restarted} vs {went_on}");
}

#[test]
fn restarts_only_what_has_something_to_outweigh() {
    let mut s = turn();
    for _ in 0..WARM_CLOCK {
        s.iterate();
    }
    never_bets(&mut s);
    let epoch = s.average_epoch;
    s.restart_after_locks(s.iteration);
    assert_eq!(s.average_epoch, epoch, "too young to restart");
    assert!(!s.locks_moved());

    let mut plus = turn();
    plus.algo = Algorithm::CfrPlus;
    for _ in 0..40 {
        plus.iterate();
    }
    never_bets(&mut plus);
    plus.restart_after_locks(plus.iteration);
    assert_eq!(plus.iteration, 40, "the clock is DCFR's");
}

/// Stopped soon after a lock, saved and opened, a solve goes on as if it had
/// kept running.
#[test]
fn a_save_goes_on_after_a_lock_as_the_solve_does() {
    let mut s = Solver::with_storage(turn().spot, Storage::F32);
    for _ in 0..40 {
        s.iterate();
    }
    always_bets(&mut s);
    s.restart_after_locks(s.iteration);
    s.iterate();

    let dir = std::env::temp_dir().join(format!("gtopen-goes-on-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (full, small) = (dir.join("full.gto"), dir.join("small.gto"));
    let (full, small) = (full.to_str().unwrap(), small.to_str().unwrap());
    s.save(full).unwrap();
    s.save_small(small, None).unwrap();
    let mut opened = Solver::load_with_storage(full, Storage::F32).unwrap();
    // (a small save works its regrets out from the play, so only the full one
    // goes on digit by digit)
    for file in [full, small] {
        let bytes = std::fs::read(file).unwrap();
        let said = bytes.windows(15).any(|w| w == b"\"regrets_ahead\"");
        assert!(said, "{file} does not say how old the regrets are");
    }
    std::fs::remove_dir_all(&dir).unwrap();

    for _ in 0..10 {
        s.iterate();
        opened.iterate();
    }
    assert_eq!(opened.exploitability(), s.exploitability());
}

#[test]
fn every_change_of_the_locks_is_noticed_and_kept_in_a_save() {
    let mut s = turn();
    for _ in 0..30 {
        s.iterate();
    }
    never_bets(&mut s);
    assert!(s.locks_moved());
    s.iterate();
    assert!(!s.locks_moved(), "a round played it");
    s.record_lock_edit(|s| Ok((s.unlock_node(&after_check())?, "unlock".into())))
        .unwrap();
    assert!(s.locks_moved(), "an unlock is a change too");
    s.accept_locks();
    assert!(!s.locks_moved());
    s.undo_lock_edit().unwrap();
    assert!(s.locks_moved(), "and so is an undo");

    let dir = std::env::temp_dir().join(format!("gtopen-restart-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("locked.gto");
    let file = file.to_str().unwrap();
    s.save(file).unwrap();
    assert!(Solver::load(file).unwrap().locks_moved());
    s.iterate();
    s.save(file).unwrap();
    assert!(!Solver::load(file).unwrap().locks_moved());
    std::fs::remove_dir_all(&dir).unwrap();
}
