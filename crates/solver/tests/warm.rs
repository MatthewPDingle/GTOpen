//! Warm starts (warm.rs): a solve started from a neighbouring size's solve
//! reaches the same measured accuracy in fewer rounds, on trees of the same
//! and of different shape, in both storage modes.

use std::sync::Arc;

use solver::{
    tree::{parse_sizes, StreetSizing, TreeConfig},
    warm::WARM_CLOCK,
    Solver, Spot, SpotConfig, Storage,
};

fn sizing(bet: &str, raise: &str) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    }
}

/// Turn spot, IP's turn bet set to `bet` % pot, `stack` behind a pot of 100.
fn turn(board: &str, bet: &str, stack: f64) -> Arc<Spot> {
    Arc::new(
        Spot::new(SpotConfig {
            board: board.to_string(),
            range_oop: "AA,KK,99,55,AK,KQ,KJs,QJs,JTs,T9s,T8s,76s,A5s,A4s,65s".to_string(),
            range_ip: "AK,KQ,KJ,KTs,QQ,JJ,TT,A9s,98s,55,22,QJs,JTs,87s,A5s".to_string(),
            tree: TreeConfig {
                starting_pot: 100.0,
                effective_stack: stack,
                oop: [sizing("", ""), sizing("75", "60"), sizing("75", "60")],
                ip: [sizing("", ""), sizing(bet, "60"), sizing("75", "60")],
                ..Default::default()
            },
        })
        .unwrap(),
    )
}

/// Rounds to `target` % pot, measured every 10 (at most 2,000).
fn rounds_to(s: &mut Solver, target: f64) -> (u32, f64) {
    let pot = s.spot.tree.config.starting_pot;
    let mut done = 0;
    loop {
        for _ in 0..10 {
            s.iterate();
        }
        done += 10;
        let x = s.exploitability() / pot * 100.0;
        if x <= target || done >= 2000 {
            return (done, x);
        }
    }
}

#[test]
fn a_neighbouring_size_is_a_head_start() {
    let target = 0.15;
    for storage in [Storage::F32, Storage::Compressed] {
        for board in ["Kh9d5c2h", "Td9d4s2c"] {
            let mut first = Solver::with_storage(turn(board, "50", 600.0), storage);
            rounds_to(&mut first, target);
            let from = first.into_warm_source();

            let mut cold = Solver::with_storage(turn(board, "75", 600.0), storage);
            let (n_cold, x_cold) = rounds_to(&mut cold, target);
            let mut warm = Solver::with_storage(turn(board, "75", 600.0), storage);
            let st = warm.warm_start(&from, WARM_CLOCK).unwrap();
            assert!(st.share > 0.99, "same shape: all carried, got {}", st.share);
            assert_eq!(warm.iteration, WARM_CLOCK);
            let (n_warm, x_warm) = rounds_to(&mut warm, target);
            println!(
                "{board} {storage:?}: cold {n_cold} ({x_cold:.3}%), warm {n_warm} ({x_warm:.3}%)"
            );
            assert!(x_cold <= target && x_warm <= target);
            assert!(
                n_warm < n_cold,
                "{board} {storage:?}: warm {n_warm} rounds, cold {n_cold}"
            );
        }
    }
}

#[test]
fn branches_alike_by_suit_are_filled_once() {
    // Kh9h5d2d: clubs and spades are alike, so a solve walks one river card
    // of each such pair and fills the twin at the end. A warm start fills
    // the walked branches only, and counts its share against those.
    let (board, target) = ("Kh9h5d2d", 0.15);
    assert!(turn(board, "50", 600.0).suit_perms.len() > 1);
    for storage in [Storage::F32, Storage::Compressed] {
        let mut first = Solver::with_storage(turn(board, "50", 600.0), storage);
        rounds_to(&mut first, target);
        // one source as the solve left it, one made whole first
        let as_left = first.warm_source();
        first.ensure_symmetric();
        let whole = first.into_warm_source();

        let mut cold = Solver::with_storage(turn(board, "75", 600.0), storage);
        let (n_cold, _) = rounds_to(&mut cold, target);
        let mut rounds = Vec::new();
        for from in [&as_left, &whole] {
            let mut warm = Solver::with_storage(turn(board, "75", 600.0), storage);
            let st = warm.warm_start(from, WARM_CLOCK).unwrap();
            assert!(st.share > 0.99, "all walked branches carried: {st:?}");
            let (n, x) = rounds_to(&mut warm, target);
            warm.ensure_symmetric();
            let pot = warm.spot.tree.config.starting_pot;
            assert!(x <= target && warm.exploitability() / pot * 100.0 <= target);
            assert!(n < n_cold, "{storage:?}: warm {n} rounds, cold {n_cold}");
            rounds.push(n);
        }
        // the twin branches are not read, so both sources start the same solve
        assert_eq!(rounds[0], rounds[1], "{storage:?}");

        // a solve that walks every branch takes them all from the whole source
        let mut every = Solver::with_storage(turn(board, "75", 600.0), storage);
        every.use_isomorphism = false;
        let st = every.warm_start(&whole, WARM_CLOCK).unwrap();
        assert!(st.share > 0.99, "{st:?}");
        let (n, x) = rounds_to(&mut every, target);
        assert!(
            x <= target && n < n_cold,
            "{storage:?}: {n} rounds, cold {n_cold}"
        );
    }
}

#[test]
fn the_same_tree_starts_nearly_solved() {
    let board = "Kh9d5c2h";
    let mut first = Solver::new(turn(board, "50", 600.0));
    rounds_to(&mut first, 0.15);
    let from = first.warm_source();
    let pot = 100.0;
    let after = |s: &mut Solver, n: u32| {
        for _ in 0..n {
            s.iterate();
        }
        s.exploitability() / pot * 100.0
    };
    let mut cold = Solver::new(turn(board, "50", 600.0));
    let mut warm = Solver::new(turn(board, "50", 600.0));
    warm.warm_start(&from, WARM_CLOCK).unwrap();
    let (x_cold, x_warm) = (after(&mut cold, 20), after(&mut warm, 20));
    assert!(
        x_warm < x_cold / 4.0,
        "20 rounds: warm {x_warm:.3}%, cold {x_cold:.3}%"
    );
}

#[test]
fn trees_of_different_shape_share_what_they_have() {
    // 140 behind a pot of 100: a 125% bet is all-in, a 50% bet is not, so
    // the lines behind the bet differ
    let target = 0.15;
    let board = "Kh9d5c2h";
    let (small, big) = (turn(board, "50", 140.0), turn(board, "125", 140.0));
    assert_ne!(small.tree.nodes.len(), big.tree.nodes.len());
    for (a, b) in [(&small, &big), (&big, &small)] {
        let mut first = Solver::new(a.clone());
        rounds_to(&mut first, target);
        let from = first.into_warm_source();
        let mut warm = Solver::new(b.clone());
        let st = warm.warm_start(&from, WARM_CLOCK).unwrap();
        assert!(st.share > 0.3 && st.decisions > 10, "{st:?}");
        let (n, x) = rounds_to(&mut warm, target);
        assert!(x <= target, "stuck at {x:.3}% after {n} rounds");
    }
    // the smaller tree is covered whole by the bigger, not the other way
    let mut first = Solver::new(small.clone());
    first.iterate();
    let mut warm = Solver::new(big.clone());
    let to_big = warm.warm_start(&first.warm_source(), WARM_CLOCK).unwrap();
    let mut first = Solver::new(big);
    first.iterate();
    let mut warm = Solver::new(small);
    let to_small = warm.warm_start(&first.warm_source(), WARM_CLOCK).unwrap();
    assert!(
        to_big.share > 0.99 || to_small.share > 0.99,
        "{to_big:?} {to_small:?}"
    );
    assert!(
        to_big.share < 0.99 || to_small.share < 0.99,
        "{to_big:?} {to_small:?}"
    );
}

#[test]
fn both_storage_modes_carry_the_same_regrets() {
    let board = "Kh9d5c2h";
    let mut first = Solver::with_storage(turn(board, "50", 140.0), Storage::Compressed);
    for _ in 0..30 {
        first.iterate();
    }
    let from = first.warm_source();
    let spot = turn(board, "125", 140.0);
    let mut a = Solver::with_storage(spot.clone(), Storage::Compressed);
    let mut b = Solver::with_storage(spot.clone(), Storage::F32);
    assert_eq!(
        a.warm_start(&from, WARM_CLOCK).unwrap(),
        b.warm_start(&from, WARM_CLOCK).unwrap()
    );
    let mut carried = 0;
    for (idx, node) in spot.tree.nodes.iter().enumerate() {
        if node.kind != solver::tree::KIND_ACTION {
            continue;
        }
        let p = node.player as usize;
        let n = node.num_children as usize * spot.hands[p].len();
        let (mut x, mut y) = (vec![0f32; n], vec![0f32; n]);
        unsafe {
            a.regrets[p].read_f32(idx as u32, node.data_offset, n, &mut x);
            b.regrets[p].read_f32(idx as u32, node.data_offset, n, &mut y);
        }
        let scale = y.iter().fold(0f32, |m, v| m.max(v.abs()));
        for (u, v) in x.iter().zip(&y) {
            // 16-bit steps of the node's largest regret
            assert!(
                (u - v).abs() <= scale / 16000.0 + 1e-6,
                "node {idx}: {u} vs {v}"
            );
        }
        carried += (scale > 0.0) as usize;
    }
    assert!(carried > 10);
}

#[test]
fn refuses_what_is_not_a_neighbour() {
    let mut first = Solver::new(turn("Kh9d5c2h", "50", 600.0));
    first.iterate();
    let from = first.warm_source();
    // another board
    let mut other = Solver::new(turn("Td9d4s2c", "75", 600.0));
    assert!(other.warm_start(&from, WARM_CLOCK).is_err());
    // a solve that has started
    let mut started = Solver::new(turn("Kh9d5c2h", "75", 600.0));
    started.iterate();
    assert!(started.warm_start(&from, WARM_CLOCK).is_err());
    assert_eq!(other.iteration, 0, "a refused start leaves the solver new");
    // one card of each group alike by suit is not enough for ranges that are
    // not alike by suit
    let mut half = Solver::new(turn("Kh9d5h2h", "50", 600.0));
    half.iterate();
    let half_from = half.warm_source();
    let mut cfg = turn("Kh9d5h2h", "75", 600.0).config.clone();
    cfg.range_ip = "AK,KQ,QsJs".to_string();
    let mut ranges = Solver::new(Arc::new(Spot::new(cfg).unwrap()));
    assert!(ranges.warm_start(&half_from, WARM_CLOCK).is_err());
    half.ensure_symmetric();
    assert!(ranges.warm_start(&half.warm_source(), WARM_CLOCK).is_ok());
}

/// The turn spot of `turn` with other ranges, pot, stack or IP turn bets.
fn edited(change: impl FnOnce(&mut SpotConfig)) -> Arc<Spot> {
    let mut cfg = turn("Kh9d5c2h", "50", 600.0).config.clone();
    change(&mut cfg);
    Arc::new(Spot::new(cfg).unwrap())
}

/// Regrets of player `p` at node `idx`, one row per action.
fn regrets(s: &Solver, idx: usize) -> Vec<Vec<f32>> {
    let node = &s.spot.tree.nodes[idx];
    let p = node.player as usize;
    let nh = s.spot.hands[p].len();
    let mut all = vec![0f32; node.num_children as usize * nh];
    unsafe { s.regrets[p].read_f32(idx as u32, node.data_offset, all.len(), &mut all) };
    all.chunks(nh).map(<[f32]>::to_vec).collect()
}

#[test]
fn an_edited_spot_is_a_head_start() {
    let target = 0.15;
    let mut old = Solver::with_storage(edited(|_| {}), Storage::Compressed);
    rounds_to(&mut old, target);
    let edits: [(&str, Arc<Spot>); 5] = [
        (
            "one more size",
            edited(|c| c.tree.ip[1] = sizing("50,125", "60")),
        ),
        (
            "a smaller range",
            edited(|c| c.range_oop = c.range_oop.replace(",A4s,65s", "")),
        ),
        ("a wider range", edited(|c| c.range_ip.push_str(",JTo,A8s"))),
        ("less behind", edited(|c| c.tree.effective_stack = 450.0)),
        (
            "the same spot in big blinds",
            edited(|c| (c.tree.starting_pot, c.tree.effective_stack) = (10.0, 60.0)),
        ),
    ];
    old.ensure_symmetric();
    let near: Vec<bool> = edits.iter().map(|(_, spot)| old.is_near(spot)).collect();
    assert_eq!(near, [true; 5]);
    let from = old.into_warm_source();
    let (mut cold_all, mut warm_all) = (0, 0);
    for (name, spot) in edits {
        let mut cold = Solver::with_storage(spot.clone(), Storage::Compressed);
        let (cold_rounds, _) = rounds_to(&mut cold, target);
        let mut warm = Solver::with_storage(spot, Storage::Compressed);
        warm.carry_regrets(&from).unwrap();
        assert_eq!(warm.iteration, 0, "unsolved until its first round");
        warm.begin_carried();
        assert_eq!(warm.iteration, WARM_CLOCK);
        let (warm_rounds, x) = rounds_to(&mut warm, target);
        println!("{name}: cold {cold_rounds}, warm {warm_rounds}");
        assert!(x <= target);
        assert!(warm_rounds <= cold_rounds, "{name}");
        cold_all += cold_rounds;
        warm_all += warm_rounds;
    }
    assert!(warm_all * 3 <= cold_all * 2, "{warm_all} vs {cold_all}");
}

#[test]
fn other_games_are_not_near() {
    let mut old = Solver::new(edited(|_| {}));
    assert!(!old.is_near(&edited(|_| {})), "nothing learned yet");
    for _ in 0..WARM_CLOCK {
        old.iterate();
    }
    assert!(old.is_near(&edited(|_| {})));
    assert!(old.is_near(&edited(|c| c.tree.ip[1] = sizing("33,75,150", "100"))));
    // another board, other ranges, a stack four times as deep
    assert!(!old.is_near(&turn("Td9d4s2c", "50", 600.0)));
    assert!(!old.is_near(&edited(|c| c.range_ip = "QQ,JJ,TT,55,22".into())));
    assert!(!old.is_near(&edited(|c| c.tree.effective_stack = 2400.0)));
    assert!(old.is_near(&edited(|c| c.tree.effective_stack = 1200.0)));
    assert!(!old.is_near(&edited(|c| c.tree.effective_stack = 300.0)));
    // a lock is not part of the new spot
    let path = [solver::PathStep::Action { index: 0 }];
    let freqs = vec![1.0, 0.0];
    old.lock_node(&path, solver::LockMode::Range { freqs }, "x".into())
        .unwrap();
    assert!(!old.is_near(&edited(|_| {})));
}

#[test]
fn hands_are_matched_by_their_cards_and_regrets_by_the_pot() {
    let mut old = Solver::new(edited(|_| {}));
    for _ in 0..30 {
        old.iterate();
    }
    // twice the chips, two classes of hands less and one more
    let spot = edited(|c| {
        c.range_oop = c.range_oop.replace("AA,KK", "QQ");
        (c.tree.starting_pot, c.tree.effective_stack) = (200.0, 1200.0);
    });
    let mut new = Solver::new(spot.clone());
    old.ensure_symmetric();
    new.warm_start(&old.warm_source(), WARM_CLOCK).unwrap();
    let (a, b) = (regrets(&old, 0), regrets(&new, 0));
    let (mut same, mut fresh) = (0, 0);
    for (j, h) in spot.hands[0].iter().enumerate() {
        let i = old.spot.hands[0]
            .iter()
            .position(|g| (g.c1, g.c2) == (h.c1, h.c2));
        for action in 0..a.len() {
            match i {
                Some(i) => assert_eq!(b[action][j], 2.0 * a[action][i]),
                None => assert_eq!(b[action][j], 0.0),
            }
        }
        same += i.is_some() as usize;
        fresh += i.is_none() as usize;
    }
    assert!(same > 50 && fresh == 6, "{same} {fresh}");
}

#[test]
fn new_sizes_share_what_spoke_for_the_old_one() {
    let mut old = Solver::new(edited(|_| {}));
    for _ in 0..30 {
        old.iterate();
    }
    let mut new = Solver::new(edited(|c| c.tree.ip[1] = sizing("33,50,75", "60")));
    new.warm_start(&old.warm_source(), WARM_CLOCK).unwrap();
    // IP after a check
    let at =
        |s: &Solver| s.spot.tree.children[s.spot.tree.nodes[0].children_start as usize] as usize;
    let (a, b) = (regrets(&old, at(&old)), regrets(&new, at(&new)));
    assert_eq!((a.len(), b.len()), (2, 4));
    assert_eq!(a[0], b[0], "the check");
    let mut bets = 0;
    for (h, &r) in a[1].iter().enumerate() {
        for row in &b[1..] {
            let want = if r > 0.0 { r / 3.0 } else { r };
            assert!((row[h] - want).abs() <= want.abs() * 1e-6);
        }
        bets += (r > 0.0) as usize;
    }
    assert!(bets > 10);
}

#[test]
fn another_algorithm_starts_from_nothing() {
    let mut old = Solver::new(edited(|_| {}));
    for _ in 0..30 {
        old.iterate();
    }
    let from = old.into_warm_source();
    let mut new = Solver::new(edited(|c| c.tree.effective_stack = 500.0));
    new.carry_regrets(&from).unwrap();
    new.algo = solver::Algorithm::CfrPlus;
    new.begin_carried();
    assert_eq!(new.iteration, 0);
    assert!(regrets(&new, 0).iter().flatten().all(|&r| r == 0.0));
    // and plays as if it had never held any (16-bit arenas hold them in two parts)
    let play = |carry: bool| {
        let mut s = Solver::with_storage(new.spot.clone(), Storage::Compressed);
        if carry {
            s.carry_regrets(&from).unwrap();
        }
        s.algo = solver::Algorithm::CfrPlus;
        s.begin_carried();
        s.iterate();
        regrets(&s, 0)
    };
    assert_eq!(play(true), play(false));
}
