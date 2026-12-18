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
    // other ranges
    let mut cfg = turn("Kh9d5c2h", "75", 600.0).config.clone();
    cfg.range_ip = "AK,KQ,QQ".to_string();
    let mut ranges = Solver::new(Arc::new(Spot::new(cfg).unwrap()));
    assert!(ranges.warm_start(&from, WARM_CLOCK).is_err());
    assert_eq!(ranges.iteration, 0, "a refused start leaves the solver new");
}
