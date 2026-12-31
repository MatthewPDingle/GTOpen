//! GPU-vs-CPU equivalence for the preflop engine. These tests need a CUDA
//! machine (RTX 3090 etc.) — run there before trusting GPU output:
//!
//!     cargo test --release --features gpu --test preflop_gpu -- --test-threads=1
//!
//! On an AMD card the same with `--features rocm` (docs/amd-cards.md).
//!
//! The GPU engine was written to mirror the CPU traversal exactly; any
//! disagreement beyond float-order noise is a GPU bug.
#![cfg(feature = "card")]

use std::sync::{Arc, OnceLock};

use solver::preflop::{
    equity::{class_index, EquityTable, NUM_CLASSES},
    gpu::PreflopGpu,
    BucketPolicy, PreflopConfig, PreflopSolver, SeatProfile, BUCKET_VS_RAISE, NUM_BUCKETS,
};

fn table() -> Arc<EquityTable> {
    static T: OnceLock<Arc<EquityTable>> = OnceLock::new();
    T.get_or_init(|| Arc::new(EquityTable::build(4000))).clone()
}

// Historical trajectory/anchor fixtures keep the payoff model they originally
// validated. Dedicated coupled tests below exercise the new default separately.
fn legacy_solver(cfg: PreflopConfig, eq: Arc<EquityTable>) -> Result<PreflopSolver, String> {
    let mut s = PreflopSolver::new(cfg, eq)?;
    s.set_multiway_equity_model("legacy_product")?;
    Ok(s)
}

#[test]
fn gpu_matches_cpu_coupled_three_way() {
    let mut cfg = hu25();
    cfg.positions = vec!["BTN".into(), "SB".into(), "BB".into()];
    cfg.posts = vec![0.0, 0.5, 1.0];
    cfg.stack = 5.0;
    cfg.open_raises = vec![2.0];
    cfg.max_raises = 1;
    cfg.add_allin = false;
    cfg.realization = "raw".into();
    let mut cpu = PreflopSolver::new(cfg.clone(), table()).unwrap();
    let mut gs = PreflopSolver::new(cfg, table()).unwrap();
    cpu.prune = false;
    gs.prune = false;
    assert_eq!(
        cpu.multiway_equity_model(),
        solver::preflop::multiway::MODEL
    );
    run_equivalence(cpu, gs);
}

#[test]
fn gpu_matches_cpu_side_pots() {
    // Short stacks all in for less: main and side pots, dead money above the
    // short stack, under both multiway equity models.
    let mut three = hu25();
    three.positions = vec!["BTN".into(), "SB".into(), "BB".into()];
    three.posts = vec![0.0, 0.5, 1.0];
    three.stack = 40.0;
    three.stacks = Some(vec![40.0, 3.0, 40.0]);
    three.open_raises = vec![2.5];
    three.realization = "raw".into();
    let mut four = three.clone();
    four.positions = vec!["CO".into(), "BTN".into(), "SB".into(), "BB".into()];
    four.posts = vec![0.0, 0.0, 0.5, 1.0];
    four.stacks = Some(vec![40.0, 8.0, 20.0, 40.0]);
    four.max_raises = 1;
    four.limp = false;
    for cfg in [three, four] {
        for model in ["coupled_deck_v1", "legacy_product"] {
            let mut cpu = PreflopSolver::new(cfg.clone(), table()).unwrap();
            let mut gs = PreflopSolver::new(cfg.clone(), table()).unwrap();
            cpu.set_multiway_equity_model(model).unwrap();
            gs.set_multiway_equity_model(model).unwrap();
            assert!(cpu.nodes.iter().any(|n| !n.side_pots.is_empty()));
            cpu.prune = false;
            gs.prune = false;
            let (_, selection) =
                PreflopGpu::new_throughput(&gs, 8_000).expect("side-pot trees run on the GPU");
            assert_eq!(selection.mode, "normal_gpu");
            run_side_pot_equivalence(cpu, gs);
        }
    }
}

#[test]
fn gpu_matches_cpu_three_way_table() {
    // three_way_table_v1: single-pot 3-way terminals, 3-seat side pots, and
    // coupled 4-way pots next to the table.
    static T: OnceLock<Arc<solver::preflop::three_way::ThreeWayTable>> = OnceLock::new();
    let tw = T
        .get_or_init(|| Arc::new(solver::preflop::three_way::ThreeWayTable::build(64)))
        .clone();
    let mut equal = hu25();
    equal.positions = vec!["BTN".into(), "SB".into(), "BB".into()];
    equal.posts = vec![0.0, 0.5, 1.0];
    equal.stack = 20.0;
    equal.open_raises = vec![2.5];
    equal.max_raises = 2;
    equal.realization = "raw".into();
    let mut short = equal.clone();
    short.stack = 40.0;
    short.stacks = Some(vec![40.0, 3.0, 40.0]);
    short.max_raises = 3;
    let mut four = short.clone();
    four.positions = vec!["CO".into(), "BTN".into(), "SB".into(), "BB".into()];
    four.posts = vec![0.0, 0.0, 0.5, 1.0];
    four.stacks = Some(vec![40.0, 8.0, 20.0, 40.0]);
    four.max_raises = 1;
    for cfg in [equal, short, four] {
        let mut cpu = PreflopSolver::new(cfg.clone(), table()).unwrap();
        let mut gs = PreflopSolver::new(cfg, table()).unwrap();
        cpu.set_three_way_table(tw.clone()).unwrap();
        gs.set_three_way_table(tw.clone()).unwrap();
        cpu.prune = false;
        gs.prune = false;
        run_side_pot_equivalence(cpu, gs);
    }
}

/// Like run_equivalence, with pure decisions compared at 20 iterations. In
/// 3-way limp trees, CPU and GPU regrets split apart after 20 to 50
/// iterations and the averages fork later (float noise amplified by
/// near-indifferent spots; the 3-way table forks between 20 and 30). The same
/// trees with equal stacks do this on master too, so regrets are compared at
/// 5 iterations and the long horizon checks only that both reach the same
/// exploitability.
fn run_side_pot_equivalence(mut cpu: PreflopSolver, mut gs: PreflopSolver) {
    let mut g = PreflopGpu::new(&gs, 8_000).expect("gpu init");
    for _ in 0..5 {
        cpu.iterate();
        g.iterate(&mut gs).unwrap();
    }
    g.sync_to_cpu(&mut gs).unwrap();
    let (cr, _) = cpu.arena_snapshot();
    let (gr, _) = gs.arena_snapshot();
    let worst = cr
        .iter()
        .zip(gr.iter())
        .fold(0f32, |w, (x, y)| w.max((x - y).abs()));
    assert!(
        worst < 1e-3,
        "side-pot regret math diverges beyond float noise: {worst}"
    );
    for _ in 5..20 {
        cpu.iterate();
        g.iterate(&mut gs).unwrap();
    }
    g.sync_to_cpu(&mut gs).unwrap();
    let (mut decisive, mut clash) = (0u32, 0u32);
    for i in 0..cpu.nodes.len() {
        if cpu.nodes[i].kind != 0 {
            continue;
        }
        for (x, y) in cpu
            .average_strategy(i)
            .iter()
            .zip(gs.average_strategy(i).iter())
        {
            if *x > 0.9 || *x < 0.1 {
                decisive += 1;
                if (x - y).abs() > 0.1 {
                    clash += 1;
                }
            }
        }
    }
    assert!(
        decisive > 1000,
        "sanity: expected many decisive entries, got {decisive}"
    );
    assert!(
        (clash as f64) < decisive as f64 * 0.002,
        "pure decisions disagree at 20 iterations: {clash} of {decisive}"
    );
    for _ in 0..280 {
        cpu.iterate();
        g.iterate(&mut gs).unwrap();
    }
    g.sync_to_cpu(&mut gs).unwrap();
    let gc: f64 = cpu.br_gaps().iter().sum();
    let gg: f64 = gs.br_gaps().iter().sum();
    assert!(
        (gc - gg).abs() < 0.02,
        "BR gap mismatch: cpu {gc} vs gpu-synced {gg}"
    );
    let (gaps_dev, _) = g.gaps_and_evs().unwrap();
    let gd: f64 = gaps_dev.iter().sum();
    assert!(
        (gd - gg).abs() < 0.02,
        "device gap computation disagrees: {gd} vs {gg}"
    );
}

#[test]
fn gpu_matches_cpu_live_utg_straddle() {
    for n in [3, 4] {
        let mut cfg = hu25();
        cfg.positions = (0..n).map(|i| format!("P{i}")).collect();
        cfg.posts = vec![0.; n];
        cfg.posts[0] = 2.;
        cfg.posts[n - 2] = 0.5;
        cfg.posts[n - 1] = 1.;
        cfg.utg_straddle = true;
        cfg.stack = 12.;
        cfg.open_raises = vec![4.];
        cfg.max_raises = 1;
        cfg.add_allin = false;
        cfg.realization = "raw".into();
        let mut cpu = PreflopSolver::new(cfg.clone(), table()).unwrap();
        let mut gs = PreflopSolver::new(cfg, table()).unwrap();
        cpu.prune = false;
        gs.prune = false;
        run_equivalence(cpu, gs);
    }
}
/// The straddle set-ups beyond one UTG straddle change who acts when, and
/// nothing else: the GPU walks the tree the host built, so it must agree
/// with the CPU on a double straddle and on a button straddle with either
/// order of action (four players: seat 1 is the button).
#[test]
fn gpu_matches_cpu_straddle_types() {
    use solver::preflop::StraddleSetup;
    let setups = [
        (vec![0, 1], false, vec![2., 4., 0.5, 1.], 8.),
        (vec![1], false, vec![0., 2., 0.5, 1.], 4.),
        (vec![1], true, vec![0., 2., 0.5, 1.], 4.),
    ];
    for (seats, utg_first, posts, open) in setups {
        let mut cfg = hu25();
        cfg.positions = (0..4).map(|i| format!("P{i}")).collect();
        cfg.posts = posts;
        cfg.straddle = Some(StraddleSetup { seats, utg_first });
        cfg.stack = 24.;
        cfg.open_raises = vec![open];
        cfg.max_raises = 1;
        cfg.add_allin = false;
        cfg.realization = "raw".into();
        let mut cpu = PreflopSolver::new(cfg.clone(), table()).unwrap();
        let mut gs = PreflopSolver::new(cfg, table()).unwrap();
        cpu.prune = false;
        gs.prune = false;
        run_equivalence(cpu, gs);
    }
}
/// A big blind ante is dead money from one seat. The pots, the rake on a
/// fold-win (which must not treat the ante as an uncalled bet) and each
/// seat's own stake reach the kernels from the host, so the GPU must price
/// them as the CPU does, heads-up and with a third seat.
#[test]
fn gpu_matches_cpu_big_blind_ante() {
    let mut cfg = hu25();
    cfg.bb_ante = 1.0;
    cfg.no_flop_no_drop = false;
    assert_gpu_matches_cpu(cfg.clone());
    cfg.positions = (0..3).map(|i| format!("P{i}")).collect();
    cfg.posts = vec![0., 0.5, 1.];
    cfg.stack = 12.;
    cfg.open_raises = vec![2.5];
    cfg.max_raises = 1;
    cfg.add_allin = false;
    cfg.realization = "raw".into();
    let mut cpu = PreflopSolver::new(cfg.clone(), table()).unwrap();
    let mut gs = PreflopSolver::new(cfg, table()).unwrap();
    cpu.prune = false;
    gs.prune = false;
    run_equivalence(cpu, gs);
}
/// The 3-bet rake rule is a host-side choice per fold-win terminal, like the
/// big blind ante: the GPU must price those terminals as the CPU does.
#[test]
fn gpu_matches_cpu_three_bet_rake() {
    let mut cfg = hu25();
    cfg.rake_threebet = true;
    cfg.open_raises = vec![2.0];
    cfg.add_allin = false;
    assert_gpu_matches_cpu(cfg.clone());
    cfg.positions = (0..3).map(|i| format!("P{i}")).collect();
    cfg.posts = vec![0., 0.5, 1.];
    cfg.stack = 12.;
    let mut cpu = PreflopSolver::new(cfg.clone(), table()).unwrap();
    // The tree must actually reach a fold-win after a 3-bet, or this compares
    // two games that never exercise the rule.
    const FOLD_WIN: u8 = 1; // PNode.kind for a fold-win terminal
    assert!(cpu
        .nodes
        .iter()
        .any(|nd| nd.kind == FOLD_WIN && cpu.fold_win_rake(nd) > 0.0));
    let mut gs = PreflopSolver::new(cfg, table()).unwrap();
    cpu.prune = false;
    gs.prune = false;
    run_equivalence(cpu, gs);
}
/// A splash pot: money in the pot that no seat put in. The pot reaches the
/// kernels from the host with the splash in it and the stakes without, so
/// the GPU must price it as the CPU does, heads-up and with a third seat.
#[test]
fn gpu_matches_cpu_splash_pot() {
    let mut cfg = hu25();
    cfg.splash = 5.0;
    cfg.no_flop_no_drop = false;
    assert_gpu_matches_cpu(cfg.clone());
    cfg.positions = (0..3).map(|i| format!("P{i}")).collect();
    cfg.posts = vec![0., 0.5, 1.];
    cfg.stack = 12.;
    cfg.open_raises = vec![2.5];
    cfg.max_raises = 1;
    cfg.add_allin = false;
    cfg.realization = "raw".into();
    let mut cpu = PreflopSolver::new(cfg.clone(), table()).unwrap();
    let mut gs = PreflopSolver::new(cfg, table()).unwrap();
    cpu.prune = false;
    gs.prune = false;
    run_equivalence(cpu, gs);
}
/// Seats that may not limp or cold call have raise-or-fold decisions among
/// ones with a call: only the tree changes, so the kernels must follow it.
#[test]
fn gpu_matches_cpu_with_calls_off_by_seat() {
    let mut cfg = hu25();
    cfg.positions = vec!["BTN".into(), "SB".into(), "BB".into()];
    cfg.posts = vec![0.0, 0.5, 1.0];
    cfg.open_raises = vec![2.5];
    cfg.no_limp_seats = vec![0];
    cfg.no_cold_call_seats = vec![1];
    let mut cpu = PreflopSolver::new(cfg.clone(), table()).unwrap();
    let mut gs = PreflopSolver::new(cfg, table()).unwrap();
    cpu.prune = false;
    gs.prune = false;
    run_equivalence(cpu, gs);
}

fn hu25() -> PreflopConfig {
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
        positions: vec!["SB".into(), "BB".into()],
        stack: 25.0,
        stacks: None,
        posts: vec![0.5, 1.0],
        ante: 0.0,
        limp: true,
        open_raises: vec![2.0, 2.5],
        raise_mults: vec![3.0],
        max_raises: 3,
        add_allin: true,
        allin_threshold: 0.85,
        rake_pct: 5.0,
        rake_cap: 1.0,
        no_flop_no_drop: true,
        rake_threebet: false,
        realization: "static".into(),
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

/// Same game, same iteration count, CPU vs GPU: every action node's average
/// strategy must agree wherever the answer is DECISIVE, and the BR gaps
/// must match. (Trajectory-exact equality is impossible between two f32
/// implementations with different summation orders: near-zero regret
/// crossings flip differently and mixing-region frequencies fork while
/// both remain equally converged — verified 2026-07-07 on an RTX 4090:
/// per-iteration arena diffs stay at float noise (<1e-4) for the first
/// iterations, then knife-edge classes drift apart.)
#[test]
fn gpu_matches_cpu() {
    assert_gpu_matches_cpu(hu25());
}

/// Same equivalence under the CALIBRATED realization model: the kernel's
/// per-class R (gross pot, measured class base x positional weight, clipped)
/// must reproduce terminal_value()'s calibrated branch.
#[test]
fn gpu_matches_cpu_calibrated() {
    let mut cfg = hu25();
    cfg.realization = "calibrated".into();
    let probe = legacy_solver(cfg.clone(), table()).unwrap();
    assert!(
        probe.fit.is_some(),
        "calibrated fit must load for this test to mean anything: {}",
        probe.realization_note
    );
    assert_gpu_matches_cpu(cfg);
}

fn assert_gpu_matches_cpu(cfg: PreflopConfig) {
    let eq = table();
    let mut cpu = legacy_solver(cfg.clone(), eq.clone()).unwrap();
    let mut gs = legacy_solver(cfg, eq).unwrap();
    cpu.prune = false;
    gs.prune = false;
    run_equivalence(cpu, gs);
}

fn flat_policy(call: f32, raise: f32) -> BucketPolicy {
    BucketPolicy {
        raise_multiples: Vec::new(),
        raise_sizes: Vec::new(),
        call: vec![call; NUM_CLASSES],
        raise: vec![raise; NUM_CLASSES],
        jam: vec![0.0; NUM_CLASSES],
        raise_size: "max".into(),
    }
}

#[test]
fn gpu_matches_cpu_with_limper_count_policies() {
    use solver::preflop::{archetypes, LimpContextPolicy, ProfileResponse};
    let mut cfg = hu25();
    cfg.positions = vec!["BTN".into(), "SB".into(), "BB".into()];
    cfg.posts = vec![0.0, 0.5, 1.0];
    cfg.open_raises = vec![2.5];
    cfg.max_raises = 2;
    let mut cpu = PreflopSolver::new(cfg.clone(), table()).unwrap();
    let mut gs = PreflopSolver::new(cfg, table()).unwrap();
    for s in [&mut cpu, &mut gs] {
        assert_eq!(s.multiway_equity_model(), "coupled_deck_v1");
        s.prune = false;
        s.iterate();
        let mut p = s
            .generate_profile(2, &archetypes()[3].1, "limp responses")
            .unwrap()
            .0;
        p.response = Some(ProfileResponse {
            limp_contexts: (1..=3)
                .map(|limpers| LimpContextPolicy {
                    limpers,
                    free_check: true,
                    policy: flat_policy(1.0 - limpers as f32 * 0.2, limpers as f32 * 0.2),
                })
                .collect(),
            ..Default::default()
        });
        s.set_table(vec![false; 3], vec![None, None, Some(p)])
            .unwrap();
    }
    run_equivalence(cpu, gs);
}

#[test]
fn gpu_matches_cpu_with_contextual_reraise_profiles() {
    use solver::preflop::{archetypes, contextual, ProfileResponse};
    let mut cfg = hu25();
    cfg.positions = vec!["BTN".into(), "SB".into(), "BB".into()];
    cfg.posts = vec![0.0, 0.5, 1.0];
    cfg.stack = 100.0;
    cfg.open_raises = vec![2.5];
    cfg.max_raises = 3;
    let mut cpu = legacy_solver(cfg.clone(), table()).unwrap();
    let mut gs = legacy_solver(cfg, table()).unwrap();
    for s in [&mut cpu, &mut gs] {
        s.prune = false;
        s.iterate();
        let mut p = s
            .generate_profile(1, &archetypes()[3].1, "contextual responses")
            .unwrap()
            .0;
        p.response = Some(ProfileResponse {
            contextual_reraise: Some(contextual::MODEL_ID.into()),
            adaptive_from: Some(0.25),
            ..Default::default()
        });
        s.set_table(vec![false; 3], vec![None, Some(p.clone()), Some(p)])
            .unwrap();
        assert!(s
            .nodes
            .iter()
            .enumerate()
            .any(|(i, _)| s.contextual_status(i).is_some_and(|v| v.active)));
    }
    run_equivalence(cpu, gs);
}

/// Seat modes and locks (item P5): a profile-ruled bucket plus a point lock
/// at the root. Both solvers get the same 40 CPU iterations first (the lock
/// pins the root to its current average), then the overrides, then the
/// equivalence run.
#[test]
fn gpu_matches_cpu_with_profile_and_lock() {
    let eq = table();
    let mut cpu = legacy_solver(hu25(), eq.clone()).unwrap();
    let mut gs = legacy_solver(hu25(), eq).unwrap();
    for s in [&mut cpu, &mut gs] {
        s.prune = false;
        for _ in 0..40 {
            s.iterate();
        }
        s.lock_point(&[], None).unwrap();
        let mut buckets: Vec<Option<BucketPolicy>> = vec![None; NUM_BUCKETS];
        buckets[BUCKET_VS_RAISE as usize] = Some(flat_policy(0.5, 0.1));
        let station = SeatProfile {
            name: "station".into(),
            buckets,
            vs_raise_bands: None,
            postflop: None,
            limp_defense: None,
            response: None,
        };
        s.set_table(vec![false, false], vec![None, Some(station)])
            .unwrap();
    }
    assert!(cpu.has_overrides());
    run_equivalence(cpu, gs);
}

/// Frozen seat + hero mode: BB pinned to its solved average, SB re-solving
/// as the hero (max-exploit). The frozen seat's strategy sums must not
/// decay on the device either.
#[test]
fn gpu_matches_cpu_frozen_hero() {
    let eq = table();
    let mut cpu = legacy_solver(hu25(), eq.clone()).unwrap();
    let mut gs = legacy_solver(hu25(), eq).unwrap();
    for s in [&mut cpu, &mut gs] {
        s.prune = false;
        for _ in 0..40 {
            s.iterate();
        }
        s.set_table(vec![false, true], vec![None, None]).unwrap();
        s.set_hero(Some(0)).unwrap();
    }
    assert!(cpu.seat_frozen[1] && cpu.has_overrides());
    run_equivalence(cpu, gs);
}

/// After a point lock the card scales the averages it holds exactly as the
/// host does, goes on from there as an engine built from the host's would, and
/// measures the locked seat as the host does.
#[test]
fn gpu_lock_change_restarts_the_averages_in_place() {
    let game = || {
        let mut s = legacy_solver(hu25(), table()).unwrap();
        s.prune = false;
        for _ in 0..200 {
            s.iterate();
        }
        let raise = s.nodes[0].actions.iter().position(|a| a.kind == "raise");
        s.lock_point(&[raise.unwrap()], Some(flat_policy(0.12, 0.03)))
            .unwrap();
        s
    };
    // in place: the card has the averages before the host restarts
    let mut a = game();
    let mut ga = PreflopGpu::new(&a, 8_000).expect("gpu init");
    let keep = a.restart_after_locks().expect("the lock changed");
    ga.scale_averages(keep).unwrap();
    let host = a.arena_snapshot();
    ga.sync_to_cpu(&mut a).unwrap();
    assert!(host == a.arena_snapshot(), "host and card scale alike");
    // built from the restarted host
    let mut b = game();
    b.restart_after_locks().expect("the lock changed");
    let mut gb = PreflopGpu::new(&b, 8_000).expect("gpu init");
    for _ in 0..300 {
        ga.iterate(&mut a).unwrap();
        gb.iterate(&mut b).unwrap();
    }
    ga.sync_to_cpu(&mut a).unwrap();
    gb.sync_to_cpu(&mut b).unwrap();
    assert_eq!((a.iteration, b.iteration), (320, 320));
    assert!(a.arena_snapshot() == b.arena_snapshot());
    let (on_card, on_host) = (ga.gaps_and_evs().unwrap().0, a.br_gaps());
    for (x, y) in on_card.iter().zip(&on_host) {
        assert!((x - y).abs() < 1e-3, "{on_card:?} vs {on_host:?}");
    }
    assert!(on_card.iter().sum::<f64>() < 0.02, "{on_card:?}");
}

fn run_equivalence(mut cpu: PreflopSolver, mut gs: PreflopSolver) {
    let mut g = PreflopGpu::new(&gs, 8_000).expect("gpu init");

    // Short horizon: per-iteration math must mirror to float noise before
    // chaos has room to amplify.
    for _ in 0..5 {
        cpu.iterate();
        g.iterate(&mut gs).unwrap();
    }
    g.sync_to_cpu(&mut gs).unwrap();
    let (cr, _) = cpu.arena_snapshot();
    let (gr, _) = gs.arena_snapshot();
    let mut worst_r = 0f32;
    for (x, y) in cr.iter().zip(gr.iter()) {
        worst_r = worst_r.max((x - y).abs());
    }
    assert!(
        worst_r < 1e-3,
        "per-iteration regret math diverges beyond float noise: {worst_r}"
    );

    // Long horizon: both must CONVERGE to the same answer — identical pure
    // decisions, matching gaps — even though mixing frequencies may fork.
    for _ in 0..295 {
        cpu.iterate();
    }
    for _ in 0..295 {
        g.iterate(&mut gs).unwrap();
    }
    g.sync_to_cpu(&mut gs).unwrap();
    assert_eq!(cpu.iteration, gs.iteration);

    // A hand that all but never gets to a decision has next to nothing at
    // stake there, and float noise alone can turn its play around: only hands
    // that arrive at least a thousandth as often as the most played one count.
    let (_, sums) = cpu.arena_snapshot();
    let arrivals = |i: usize| -> Vec<f32> {
        let nd = &cpu.nodes[i];
        (0..NUM_CLASSES)
            .map(|h| {
                (0..nd.actions.len())
                    .map(|a| sums[nd.data_off + a * NUM_CLASSES + h])
                    .sum()
            })
            .collect()
    };
    let actions = (0..cpu.nodes.len()).filter(|&i| cpu.nodes[i].kind == 0);
    let most = actions.clone().flat_map(arrivals).fold(0f32, f32::max);
    let (mut decisive, mut clash) = (0u32, 0u32);
    for i in actions {
        let arrive = arrivals(i);
        // (a ruled or locked seat adds up nothing: there every hand counts)
        let ruled = arrive.iter().all(|&x| x == 0.0);
        let a = cpu.average_strategy(i);
        let b = gs.average_strategy(i);
        for (k, (x, y)) in a.iter().zip(b.iter()).enumerate() {
            if !ruled && arrive[k % NUM_CLASSES] < 1e-3 * most {
                continue;
            }
            if *x > 0.9 || *x < 0.1 {
                decisive += 1;
                if (x - y).abs() > 0.1 {
                    clash += 1;
                }
            }
        }
    }
    assert!(
        decisive > 1000,
        "sanity: expected many decisive entries, got {decisive}"
    );
    assert!(
        (clash as f64) < decisive as f64 * 0.002,
        "pure decisions disagree: {clash} of {decisive} decisive entries"
    );

    let gc: f64 = cpu.br_gaps().iter().sum();
    let gg: f64 = gs.br_gaps().iter().sum();
    assert!(
        (gc - gg).abs() < 0.02,
        "BR gap mismatch: cpu {gc} vs gpu-synced {gg}"
    );

    // the device's own gap computation must agree with the CPU's on the
    // synced arenas
    let (gaps_dev, _evs) = g.gaps_and_evs().unwrap();
    let gd: f64 = gaps_dev.iter().sum();
    assert!(
        (gd - gg).abs() < 0.02,
        "device gap computation disagrees: {gd} vs {gg}"
    );
}

/// The 10bb push/fold anchors must hold when solved entirely on the GPU.
#[test]
fn gpu_push_fold_anchors() {
    let eq = table();
    let cfg = PreflopConfig {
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
        positions: vec!["SB".into(), "BB".into()],
        stack: 10.0,
        stacks: None,
        posts: vec![0.5, 1.0],
        ante: 0.0,
        limp: false,
        open_raises: vec![],
        raise_mults: vec![],
        max_raises: 1,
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
    };
    let mut s = legacy_solver(cfg, eq).unwrap();
    let mut g = PreflopGpu::new(&s, 8_000).expect("gpu init");
    for _ in 0..800 {
        g.iterate(&mut s).unwrap();
    }
    g.sync_to_cpu(&mut s).unwrap();

    let sb = s.average_strategy(0);
    let jam = s.nodes[0]
        .actions
        .iter()
        .position(|a| a.kind == "jam")
        .unwrap();
    let bb_idx = s.child(0, jam);
    let bb = s.average_strategy(bb_idx);
    let call = s.nodes[bb_idx]
        .actions
        .iter()
        .position(|a| a.kind == "call")
        .unwrap();
    let aa = class_index(12, 12, false);
    let seven_deuce = class_index(5, 0, false);
    assert!(sb[jam * NUM_CLASSES + aa] > 0.99, "AA must jam");
    assert!(bb[call * NUM_CLASSES + aa] > 0.99, "AA must call");
    assert!(bb[call * NUM_CLASSES + seven_deuce] < 0.05, "72o must fold");
    let gap: f64 = s.br_gaps().iter().sum();
    assert!(gap < 0.02, "GPU solve should converge: gap {gap} bb");
}

#[test]
fn gpu_matches_cpu_with_adaptive_large_bet_responses() {
    use solver::preflop::ProfileResponse;
    let mut cpu = legacy_solver(hu25(), table()).unwrap();
    let mut gs = legacy_solver(hu25(), table()).unwrap();
    for s in [&mut cpu, &mut gs] {
        s.prune = false;
        let p = SeatProfile {
            name: "adaptive station".into(),
            buckets: vec![Some(flat_policy(0.65, 0.1)); NUM_BUCKETS],
            vs_raise_bands: None,
            postflop: None,
            limp_defense: Some(flat_policy(0.7, 0.0)),
            response: Some(ProfileResponse {
                raise_tilts: Default::default(),
                usual_prices: Default::default(),
                painted_hands: Default::default(),
                contextual_reraise: None,
                limp_unopened: Some(flat_policy(0.6, 0.0)),
                adaptive_from: Some(0.25),
                source_stats: None,
                cold_reraise: None,
                vs_4bet: None,
                limp_contexts: vec![],
            }),
        };
        s.set_table(vec![false; 2], vec![None, Some(p)]).unwrap();
    }
    run_equivalence(cpu, gs);
}

#[test]
fn gpu_matches_cpu_equal_blinds() {
    let mut cfg = hu25();
    cfg.posts = vec![1.0, 1.0];
    cfg.realization = "calibrated".into();
    assert_gpu_matches_cpu(cfg);
}

#[test]
fn gpu_matches_cpu_with_distinct_cold_reraise_policy() {
    use solver::preflop::ProfileResponse;
    let mut cfg = hu25();
    cfg.positions = vec!["BTN".into(), "SB".into(), "BB".into()];
    cfg.posts = vec![0.0, 0.5, 1.0];
    cfg.open_raises = vec![2.0];
    cfg.max_raises = 2;
    let mut cpu = legacy_solver(cfg.clone(), table()).unwrap();
    let mut gs = legacy_solver(cfg, table()).unwrap();
    for s in [&mut cpu, &mut gs] {
        s.prune = false;
        let p = SeatProfile {
            name: "measured responses".into(),
            buckets: vec![Some(flat_policy(0.3, 0.2)); NUM_BUCKETS],
            vs_raise_bands: Some(vec![
                (2.5, flat_policy(0.6, 0.1)),
                (999.0, flat_policy(0.2, 0.05)),
            ]),
            postflop: None,
            limp_defense: None,
            response: Some(ProfileResponse {
                cold_reraise: Some(flat_policy(0.07, 0.11)),
                ..Default::default()
            }),
        };
        s.set_table(vec![false; 3], vec![None, None, Some(p)])
            .unwrap();
    }
    run_equivalence(cpu, gs);
}

#[test]
fn gpu_matches_cpu_with_observed_open_size_distribution() {
    let mut cpu = legacy_solver(hu25(), table()).unwrap();
    let mut gs = legacy_solver(hu25(), table()).unwrap();
    for s in [&mut cpu, &mut gs] {
        s.prune = false;
        s.iterate();
        let mut pol = flat_policy(0.2, 0.5);
        pol.raise_sizes = vec![(2.0, 0.4), (2.5, 0.6)];
        let mut buckets = vec![None; NUM_BUCKETS];
        buckets[0] = Some(pol);
        let profile = SeatProfile {
            name: "opening size mixture".into(),
            buckets,
            vs_raise_bands: None,
            postflop: None,
            limp_defense: None,
            response: None,
        };
        s.set_table(vec![false; 2], vec![Some(profile), None])
            .unwrap();
    }
    run_equivalence(cpu, gs);
}

#[test]
fn gpu_matches_cpu_with_observed_iso_3bet_and_squeeze_sizes() {
    use solver::preflop::{LimpContextPolicy, ProfileResponse, BUCKET_SQUEEZE, BUCKET_VS_LIMPS};
    for (bucket, seat, path, sb) in [
        (BUCKET_VS_LIMPS, 1, vec!["call"], 0.5),
        (BUCKET_VS_RAISE, 1, vec!["raise"], 1.0),
        (BUCKET_SQUEEZE, 2, vec!["raise", "call"], 0.5),
    ] {
        let mut cfg = hu25();
        cfg.positions = vec!["BTN".into(), "SB".into(), "BB".into()];
        cfg.posts = vec![0.0, sb, 1.0];
        cfg.stack = 30.0;
        cfg.ante = 0.1;
        cfg.open_raises = vec![2.0, 4.0, 6.0];
        cfg.raise_mults = vec![3.0, 4.0];
        cfg.max_raises = 2;
        let mut cpu = legacy_solver(cfg.clone(), table()).unwrap();
        let mut gs = legacy_solver(cfg, table()).unwrap();
        for s in [&mut cpu, &mut gs] {
            s.prune = false;
            let mut pol = flat_policy(0.2, 0.6);
            if bucket == BUCKET_VS_LIMPS {
                pol.raise_sizes = vec![(4.0, 0.4), (6.0, 0.6)];
            } else {
                pol.raise_multiples = vec![(3.0, 0.4), (4.0, 0.6)];
            }
            let mut buckets = vec![None; NUM_BUCKETS];
            buckets[bucket as usize] = Some(pol.clone());
            let profile = SeatProfile {
                name: "ordinary raise mixture".into(),
                buckets,
                vs_raise_bands: if bucket == BUCKET_VS_RAISE {
                    Some(vec![(999.0, pol.clone())])
                } else {
                    None
                },
                postflop: None,
                limp_defense: None,
                response: if bucket == BUCKET_VS_LIMPS {
                    Some(ProfileResponse {
                        limp_contexts: vec![LimpContextPolicy {
                            limpers: 1,
                            free_check: sb == 1.0,
                            policy: pol,
                        }],
                        ..Default::default()
                    })
                } else {
                    None
                },
            };
            let mut profiles = vec![None; 3];
            profiles[seat] = Some(profile);
            s.set_table(vec![false; 3], profiles).unwrap();
            let mut n = 0;
            for kind in &path {
                let a = s.nodes[n]
                    .actions
                    .iter()
                    .position(|a| a.kind == *kind)
                    .unwrap();
                n = s.child(n, a);
            }
            assert_eq!(s.nodes[n].bucket, bucket);
            let sigma = s.average_strategy(n);
            for (size, expected) in if bucket == BUCKET_VS_LIMPS {
                [(4.0, 0.24), (6.0, 0.36)]
            } else {
                [(6.0, 0.24), (8.0, 0.36)]
            } {
                let a = s.nodes[n]
                    .actions
                    .iter()
                    .position(|a| a.kind == "raise" && a.to == size)
                    .unwrap();
                for h in 0..169 {
                    assert!((sigma[a * 169 + h] - expected).abs() < 1e-6);
                }
            }
        }
        // This fixture tests the uploaded size mixtures. Check each early
        // iteration's full arenas before floating regret crossings can fork
        // this multi-player game's long-horizon mixed strategy. Existing
        // long-horizon convergence/equivalence fixtures remain unchanged.
        let mut g = PreflopGpu::new(&gs, 8_000).unwrap();
        for _ in 0..5 {
            cpu.iterate();
            g.iterate(&mut gs).unwrap();
            g.sync_to_cpu(&mut gs).unwrap();
            let (cr, cs) = cpu.arena_snapshot();
            let (gr, gsums) = gs.arena_snapshot();
            for (name, a, b) in [("regret", &cr, &gr), ("strategy sum", &cs, &gsums)] {
                let worst = a
                    .iter()
                    .zip(b)
                    .map(|(x, y)| (x - y).abs())
                    .fold(0.0f32, f32::max);
                assert!(worst < 1e-3, "size-mixture {name} mismatch: {worst}");
            }
            for (n, nd) in cpu.nodes.iter().enumerate() {
                if nd.kind == 0 && nd.actor as usize == seat && nd.bucket == bucket {
                    assert_eq!(cpu.average_strategy(n), gs.average_strategy(n));
                }
            }
        }
        for _ in 0..295 {
            cpu.iterate();
            g.iterate(&mut gs).unwrap();
        }
        g.sync_to_cpu(&mut gs).unwrap();
        let (cpu_gaps, cpu_evs) = cpu.gaps_and_evs();
        let (synced_gaps, synced_evs) = gs.gaps_and_evs();
        let (device_gaps, device_evs) = g.gaps_and_evs().unwrap();
        let delta = |a: &[f64], b: &[f64]| {
            a.iter()
                .zip(b)
                .map(|(x, y)| (x - y).abs())
                .fold(0.0f64, f64::max)
        };
        eprintln!("sizing bucket {bucket}: 300-iteration max CPU/GPU gap delta {:.8}, EV delta {:.8}; device gap {:.8}, EV {:.8} bb",delta(&cpu_gaps,&synced_gaps),delta(&cpu_evs,&synced_evs),delta(&device_gaps,&synced_gaps),delta(&device_evs,&synced_evs));
        assert!((cpu_gaps.iter().sum::<f64>() - synced_gaps.iter().sum::<f64>()).abs() < 0.02);
        assert!((device_gaps.iter().sum::<f64>() - synced_gaps.iter().sum::<f64>()).abs() < 0.02);
        for seat in 0..cpu_gaps.len() {
            assert!((cpu_gaps[seat] - synced_gaps[seat]).abs() < 0.02);
            assert!((device_gaps[seat] - synced_gaps[seat]).abs() < 0.02);
            assert!((cpu_evs[seat] - synced_evs[seat]).abs() < 0.02);
            assert!((device_evs[seat] - synced_evs[seat]).abs() < 0.02);
        }
    }
}

#[test]
fn gpu_matches_cpu_balanced_rake_and_sizing() {
    for (pct, cap) in [(0.0, 0.0), (5.0, 0.25)] {
        let mut cfg = hu25();
        cfg.realization = "balanced".into();
        cfg.rake_pct = pct;
        cfg.rake_cap = cap;
        cfg.fourbet_mults = Some(vec![2.0]);
        cfg.raise_mults_by_seat = Some(vec![vec![3.0], vec![4.0]]);
        assert_gpu_matches_cpu(cfg);
    }
    let mut cfg = hu25();
    cfg.realization = "balanced".into();
    cfg.positions = vec!["BTN".into(), "SB".into(), "BB".into()];
    cfg.posts = vec![0.0, 0.5, 1.0];
    cfg.stack = 8.0;
    cfg.max_raises = 1;
    let mut a = PreflopSolver::new(cfg.clone(), table()).unwrap();
    a.prune = false;
    let mut b = PreflopSolver::new(cfg, table()).unwrap();
    b.prune = false;
    run_equivalence(a, b);
}

/// Per-hand raise-size point lock (`lock_point_strategy`) matches CPU on the GPU.
#[test]
fn gpu_matches_cpu_per_hand_raise_size_lock() {
    let mut cpu = legacy_solver(hu25(), table()).unwrap();
    let mut gs = legacy_solver(hu25(), table()).unwrap();
    let nd = &cpu.nodes[0];
    let na = nd.actions.len();
    let fold = nd.actions.iter().position(|a| a.kind == "fold").unwrap();
    let limp = nd.actions.iter().position(|a| a.kind == "call").unwrap();
    let mut raises: Vec<(f64, usize)> = nd
        .actions
        .iter()
        .enumerate()
        .filter(|(_, a)| a.kind == "raise")
        .map(|(i, a)| (a.to, i))
        .collect();
    raises.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(raises.len(), 2, "hu25 has 2.0 and 2.5 open sizes");
    let (small, big) = (raises[0].1, raises[1].1);

    let aa = class_index(12, 12, false);
    let kk = class_index(11, 11, false);
    let qq = class_index(10, 10, false);
    let mut strat = vec![0f32; na * NUM_CLASSES];
    for h in 0..NUM_CLASSES {
        strat[fold * NUM_CLASSES + h] = 0.5;
        strat[limp * NUM_CLASSES + h] = 0.5;
    }
    for h in [aa, kk, qq] {
        strat[fold * NUM_CLASSES + h] = 0.0;
        strat[limp * NUM_CLASSES + h] = 0.0;
    }
    strat[big * NUM_CLASSES + aa] = 1.0;
    strat[small * NUM_CLASSES + kk] = 1.0;
    strat[small * NUM_CLASSES + qq] = 0.5;
    strat[big * NUM_CLASSES + qq] = 0.5;

    for s in [&mut cpu, &mut gs] {
        s.prune = false;
        s.lock_point_strategy(&[], strat.clone()).unwrap();
    }
    run_equivalence(cpu, gs);
}

/// A frozen seat with a point-locked node has `src == 2` (forced) rather than
/// `src == 1` (frozen). Both `iterate` and `scale_averages` must preserve its
/// strategy sums on the GPU exactly as the CPU does, never decaying them.
#[test]
fn gpu_frozen_seat_with_point_lock_preserves_strat_sum() {
    let setup = || {
        let mut s = legacy_solver(hu25(), table()).unwrap();
        s.prune = false;
        for _ in 0..40 {
            s.iterate();
        }
        let raise = s.nodes[0]
            .actions
            .iter()
            .position(|a| a.kind == "raise")
            .unwrap();
        let limp = s.nodes[0]
            .actions
            .iter()
            .position(|a| a.kind == "call")
            .unwrap();
        s.set_table_keep(vec![false, true], vec![None, None])
            .unwrap();
        s.lock_point(&[raise], Some(flat_policy(0.3, 0.2))).unwrap();
        (s, raise, limp)
    };
    let (mut cpu, raise, limp) = setup();
    let (mut gs, _, _) = setup();
    let bb_locked = cpu.child(0, raise);
    let bb_plain = cpu.child(0, limp);
    assert_eq!(cpu.nodes[bb_locked].actor, 1);
    assert_eq!(cpu.nodes[bb_plain].actor, 1);
    let block = |s: &PreflopSolver, node: usize| {
        let nd = &s.nodes[node];
        let (_, sums) = s.arena_snapshot();
        sums[nd.data_off..nd.data_off + nd.actions.len() * NUM_CLASSES].to_vec()
    };
    let orig_locked = block(&cpu, bb_locked);
    let orig_plain = block(&cpu, bb_plain);
    assert!(
        orig_locked.iter().any(|&v| v > 0.0),
        "frozen seat's locked node should have non-zero pre-lock strategy sums"
    );

    // 1. Regular DCFR iterations: frozen seat's locked and unlocked nodes keep
    //    their exact strategy sums on both CPU and GPU.
    let mut g = PreflopGpu::new(&gs, 8_000).expect("gpu init");
    for _ in 0..10 {
        cpu.iterate();
        g.iterate(&mut gs).unwrap();
    }
    assert!(!gs.locks_moved(), "gpu iterate clears locks_moved");
    g.sync_to_cpu(&mut gs).unwrap();
    assert_eq!(block(&cpu, bb_locked), orig_locked);
    assert_eq!(
        block(&gs, bb_locked),
        orig_locked,
        "GPU iterate must not decay frozen seat's point-locked strat_sum"
    );
    assert_eq!(block(&gs, bb_plain), orig_plain);

    // 2. Restarting averages via `scale_averages`: host and card scale
    //    bit-identically and leave the frozen locked node's sums untouched.
    let mut a = gs;
    a.lock_point(&[], Some(flat_policy(0.2, 0.4))).unwrap();
    let mut ga = PreflopGpu::new(&a, 8_000).expect("gpu init");
    let keep = a.restart_after_locks().expect("lock changed");
    ga.scale_averages(keep).unwrap();
    let host = a.arena_snapshot();
    ga.sync_to_cpu(&mut a).unwrap();
    assert_eq!(
        host,
        a.arena_snapshot(),
        "scale_averages must match CPU bit-for-bit"
    );
    assert_eq!(
        block(&a, bb_locked),
        orig_locked,
        "GPU scale_averages must not scale frozen seat's point-locked strat_sum"
    );
    assert_eq!(block(&a, bb_plain), orig_plain);
}
