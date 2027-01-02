//! ICM terminals on the GPU must price exactly as icm_terminal_value() on
//! the CPU: fold wins, single pots under each continuation and multiway
//! model, the 3-way table, and side pots; and an ICM game must solve. So
//! must the raked cash games with a side game, which go the same way, and
//! those with a seven-deuce prize, which comes on top of the chips.
use super::*;
use crate::preflop::{
    equity::EquityTable, sample_steps::SampleSteps, three_way::tests::small, IcmConfig,
    PreflopConfig,
};

fn table() -> Arc<EquityTable> {
    static T: std::sync::OnceLock<Arc<EquityTable>> = std::sync::OnceLock::new();
    T.get_or_init(|| Arc::new(EquityTable::build(300))).clone()
}

fn exact_table() -> Arc<EquityTable> {
    Arc::new(EquityTable::load_or_build_exact(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../cache/preflop_eq169_exact.bin"
    )))
}

fn icm(mut c: PreflopConfig, payouts: &[f64], field: &[f64]) -> PreflopConfig {
    c.icm = Some(IcmConfig {
        payouts: payouts.to_vec(),
        field: field.to_vec(),
        field_groups: vec![],
        stack_off: 1.0,
        stack_off_3p: None,
        hands_ahead: 0,
        bounties: None,
    });
    c
}

pub(super) fn configs() -> Vec<PreflopConfig> {
    let short: PreflopConfig = serde_json::from_value(serde_json::json!({
        "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0],
        "stack": 25.0, "stacks": [25.0, 4.0, 18.0], "open_raises": [2.5], "ante": 0.125,
        "raise_mults": [3.0], "max_raises": 3, "add_allin": true, "limp": true, "realization": "raw"
    }))
    .unwrap();
    let four: PreflopConfig = serde_json::from_value(serde_json::json!({
        "positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.5, 1.0],
        "stack": 30.0, "stacks": [30.0, 8.0, 15.0, 22.0], "open_raises": [2.5],
        "raise_mults": [3.0], "max_raises": 1, "add_allin": true, "limp": true, "realization": "raw"
    }))
    .unwrap();
    let equal: PreflopConfig = serde_json::from_value(serde_json::json!({
        "positions": ["HJ", "CO", "BTN", "SB", "BB"], "posts": [0, 0, 0, 0.5, 1],
        "stack": 20.0, "ante": 0.125, "open_raises": [2.0], "raise_mults": [2.5],
        "max_raises": 2, "add_allin": true, "limp": true, "realization": "balanced"
    }))
    .unwrap();
    // Bounties with split pots: side pots, and equal stacks at a full table
    // whose folded seats watch two others all in.
    let bounties = |mut c: PreflopConfig, seats: &[f64], elsewhere: f64| {
        c.icm.as_mut().unwrap().bounties = Some(crate::preflop::Bounties {
            start: 0.0,
            seats: seats.to_vec(),
            elsewhere,
            paid: 0.5,
        });
        c
    };
    let knockouts = [
        bounties(
            icm(four.clone(), &[40.0, 25.0, 15.0, 10.0, 10.0], &[12.0]),
            &[30.0, 12.0, 8.0, 20.0],
            10.0,
        ),
        bounties(
            icm(equal.clone(), &[30.0, 20.0, 14.0, 10.0, 8.0], &[]),
            &[9.0, 7.0, 25.0, 3.0, 16.0],
            0.0,
        ),
    ];
    // Prizes in step with the chips, and still no straight line: the next hands.
    let mut ahead = icm(short.clone(), &[100.0], &[]);
    ahead.icm.as_mut().unwrap().hands_ahead = 2;
    let mut games = vec![
        icm(short, &[50.0, 30.0, 20.0], &[]),
        icm(four, &[40.0, 25.0, 15.0, 10.0, 10.0], &[12.0]),
        icm(
            equal,
            &[30.0, 20.0, 14.0, 10.0, 8.0, 6.0, 6.0, 6.0],
            &[20.0, 20.0, 20.0],
        ),
    ];
    games.extend(knockouts);
    games.push(ahead);
    games
}

/// The first games as raked cash games with a squid round under way.
fn side_games() -> Vec<PreflopConfig> {
    let mut games = configs();
    games.truncate(3);
    for c in &mut games {
        c.icm = None;
        (c.rake_pct, c.rake_cap, c.no_flop_no_drop) = (5.0, 1.5, false);
        c.side_game = Some(crate::side_game::SideGame::Squid {
            amount: 2.0,
            held: (0..c.positions.len())
                .map(|p| 2 * (p == 1) as u32)
                .collect(),
            raised_from: 0,
            raised_amount: 0.0,
            pots_left: None,
        });
    }
    games
}

/// The same with a prize for 7-2, under each of its rules.
fn seven_deuces() -> Vec<PreflopConfig> {
    let mut games = side_games();
    for (c, (suited, everyone)) in
        games
            .iter_mut()
            .zip([(true, true), (true, false), (false, true)])
    {
        c.side_game = Some(crate::side_game::SideGame::SevenDeuce {
            amount: 6.0,
            suited,
            everyone,
        });
    }
    games
}

#[test]
fn icm_terminals_match_cpu() {
    let games = || {
        configs()
            .into_iter()
            .chain(side_games())
            .chain(seven_deuces())
    };
    let blockers = games().map(|mut c| {
        (c.card_removal, c.folded_cards) = (true, true);
        c
    });
    for cfg in games().chain(blockers) {
        for model in ["coupled_deck_v1", "legacy_product", "three_way_table_v1"] {
            if cfg.card_removal && model == "legacy_product" {
                continue; // only old saves use it, and it does not know blockers
            }
            let mut s = PreflopSolver::new(cfg.clone(), table()).unwrap();
            if model == "three_way_table_v1" {
                s.set_three_way_table(small()).unwrap();
            } else {
                s.set_multiway_equity_model(model).unwrap();
            }
            let mut gpu = PreflopGpu::new(&s, 4000).unwrap();
            assert!(gpu.icm.is_some() != gpu.seven_deuce.is_some());
            if cfg.icm.is_some() {
                assert!(
                    gpu.icm.as_ref().unwrap().split_count > 0,
                    "expected non-zero GPU split_count on non-linear ICM config"
                );
            }
            let terms: Vec<usize> = (0..s.nodes.len())
                .filter(|&i| s.nodes[i].kind != KIND_ACTION)
                .collect();
            let sources = gpu.stream.clone_dtoh(&gpu.d_reach_src).unwrap();
            let slots = gpu.stream.clone_dtoh(&gpu.d_val_slot).unwrap();
            gpu.down(1, 0).unwrap();
            // Uneven unit-mass ranges, so seats and classes differ.
            let mut reaches = gpu.stream.clone_dtoh(&gpu.d_reach).unwrap();
            for (block, r) in reaches.chunks_exact_mut(NUM_CLASSES).enumerate() {
                for (h, x) in r.iter_mut().enumerate() {
                    *x *= 1.0 + ((h * 7 + block) % 5) as f32;
                }
                let mass: f32 = r.iter().sum();
                if mass > 0.0 {
                    for x in r {
                        *x /= mass;
                    }
                }
            }
            gpu.d_reach = gpu.stream.clone_htod(&reaches).unwrap();
            unsafe {
                gpu.stream
                    .launch_builder(&gpu.f_reach_mass)
                    .arg(&gpu.d_reach)
                    .arg(&mut gpu.d_reach_mass)
                    .launch(LaunchConfig {
                        block_dim: (128, 1, 1),
                        ..PreflopGpu::cfg((reaches.len() / NUM_CLASSES) as u32)
                    })
                    .unwrap();
            }
            gpu.removal_rank_mass().unwrap();
            // Heads-up pots read cached equities of the replaced reach.
            gpu.refresh_eq_cache(s.n).unwrap();
            let mut worst = 0f32;
            // Twice through the seats: each pass must rewrite what the last left.
            for p in (0..s.n).chain(0..s.n) {
                gpu.terminals(p as i32).unwrap();
                let actual = gpu.stream.clone_dtoh(&gpu.d_val).unwrap();
                for &t in &terms {
                    let local: Vec<Vec<f32>> = (0..s.n)
                        .map(|q| {
                            let base = sources[t * s.n + q] as usize * NUM_CLASSES;
                            reaches[base..base + NUM_CLASSES].to_vec()
                        })
                        .collect();
                    let mut expected = vec![0f32; NUM_CLASSES];
                    s.terminal_value(t, p, &local, &mut expected);
                    let base = slots[t] as usize * NUM_CLASSES;
                    let tolerance = 1e-4 * (1.0 + s.nodes[t].pot as f32);
                    for h in 0..NUM_CLASSES {
                        let err = (actual[base + h] - expected[h]).abs();
                        worst = worst.max(err);
                        assert!(err <= tolerance,
                            "{model}, blockers {}, {} seats, terminal {t} (live {:b}, {} pots), p {p}, h {h}: gpu {} vs cpu {}",
                            s.cfg.card_removal, s.n, s.nodes[t].live, s.nodes[t].side_pots.len(), actual[base + h], expected[h]);
                    }
                }
            }
            eprintln!(
                "{model}, blockers {}, {} seats: worst ICM terminal error {worst:e}",
                s.cfg.card_removal, s.n
            );
        }
    }
}

#[test]
fn icm_games_take_the_normal_plan_and_solve() {
    let cfg: PreflopConfig = serde_json::from_value(serde_json::json!({
        "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0],
        "stack": 10.0, "stacks": [10.0, 4.0, 7.0], "ante": 0.125, "open_raises": [2.0],
        "raise_mults": [], "max_raises": 2, "add_allin": true, "realization": "raw"
    }))
    .unwrap();
    let mut cfg = icm(cfg, &[50.0, 30.0, 20.0], &[]);
    for (blockers, bounties) in [(false, false), (true, false), (true, true)] {
        cfg.card_removal = blockers;
        if bounties {
            cfg.icm.as_mut().unwrap().bounties = Some(crate::preflop::Bounties {
                start: 0.0,
                seats: vec![20.0, 10.0, 15.0],
                elsewhere: 0.0,
                paid: 0.5,
            });
        }
        let mut on_gpu = PreflopSolver::new(cfg.clone(), table()).unwrap();
        assert!(
            PreflopGpu::new_with_cohort_mode(&on_gpu, 2000, true, false, true, false)
                .err()
                .unwrap()
                .contains("ICM")
        );
        let (mut gpu, selection) = PreflopGpu::new_throughput(&on_gpu, 2000).unwrap();
        assert_eq!(selection.mode, "normal_gpu");
        assert!(selection.static_cdf);
        let mut on_cpu = PreflopSolver::new(cfg.clone(), table()).unwrap();
        for _ in 0..200 {
            gpu.iterate(&mut on_gpu).unwrap();
            on_cpu.iterate();
        }
        gpu.sync_to_cpu(&mut on_gpu).unwrap();
        // The CPU's own ICM best responses grade both strategies.
        let (g, c): (f64, f64) = (on_gpu.br_gaps().iter().sum(), on_cpu.br_gaps().iter().sum());
        eprintln!(
            "blockers {blockers}, bounties {bounties}: ICM gap sums after 200 iterations: gpu {g:.5} bb, cpu {c:.5} bb"
        );
        assert!(g.is_finite() && g <= 1.5 * c + 0.02, "gpu {g} vs cpu {c}");
    }
}

/// The packed sample tables (static_cdf/ordinary.rs) read the same money as
/// the plain ones: a game with payouts, bounties or a side game takes them
/// and keeps every digit, on a share of the samples, on all of them and in
/// checks. This also compares projected range products to the direct kernel.
#[test]
fn icm_games_with_and_without_side_pots_take_the_packed_tables() {
    let mut covered = [false; 2];
    let games = configs().into_iter().chain(side_games());
    for cfg in games.chain(seven_deuces()) {
        for blockers in [false, true] {
            let mut cfg = cfg.clone();
            cfg.card_removal = blockers;
            let side_pots = PreflopSolver::new(cfg.clone(), table())
                .unwrap()
                .nodes
                .iter()
                .any(|nd| !nd.side_pots.is_empty());
            let solve = |packed: bool| {
                let mut s = PreflopSolver::new(cfg.clone(), table()).unwrap();
                let mut gpu = if packed {
                    let (gpu, selection) = PreflopGpu::new_throughput(&s, 4000).unwrap();
                    assert_eq!(selection.mode, "normal_gpu");
                    assert!(selection.static_cdf, "{selection:?}");
                    assert!(selection.static_cdf_fallback_reason.is_none());
                    assert_eq!(
                        gpu.static_cdf.as_ref().unwrap().side_pots.is_some(),
                        side_pots
                    );
                    gpu
                } else {
                    PreflopGpu::new(&s, 4000).unwrap()
                };
                assert_eq!(gpu.static_cdf.is_some(), packed);
                gpu.learn_on_samples(&s, LEARN_SAMPLES, LEARN_SEED).unwrap();
                let mut checks = Vec::new();
                for share in [true, false, true] {
                    gpu.set_rotating(share).unwrap();
                    for _ in 0..5 {
                        gpu.iterate(&mut s).unwrap();
                    }
                    let (gaps, evs) = gpu.gaps_and_evs().unwrap();
                    checks.extend(gaps.iter().chain(&evs).map(|x| x.to_bits()));
                }
                gpu.sync_to_cpu(&mut s).unwrap();
                let (regrets, strategy) = s.arena_snapshot();
                let arenas: Vec<u32> = regrets
                    .iter()
                    .chain(&strategy)
                    .map(|x| x.to_bits())
                    .collect();
                (checks, arenas)
            };
            covered[side_pots as usize] = true;
            assert!(
                solve(true) == solve(false),
                "{} seats, blockers {blockers}",
                cfg.positions.len()
            );
        }
    }
    assert_eq!(covered, [true, true]);
}

/// On short push/fold trees, check every hand's two roots from a fresh
/// upload, including folded seats. Both GPU layouts must match bit for bit.
#[test]
fn packed_icm_six_eight_and_nine_seats_match_plain_gpu() {
    check_packed_games(false);
}

#[test]
#[ignore = "manual push/fold stress to 0.005 bb/hand, including double-price squid"]
fn packed_icm_convergence_matrix() {
    check_packed_games(true);
}

fn check_packed_games(to_gap: bool) {
    let eq = exact_table();
    let _context = CudaContext::new(0).unwrap();
    for n in [6, 8, 9] {
        let mut posts = vec![0.; n];
        posts[n - 2..].copy_from_slice(&[0.5, 1.]);
        let base: PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions":(0..n).map(|p|format!("S{p}")).collect::<Vec<_>>(),
            "posts":posts,"stack":20,"ante":0.125,"open_raises":[],"raise_mults":[],
            "max_raises":1,"add_allin":true,"limp":false,"card_removal":true,"realization":"raw"
        }))
        .unwrap();
        for mixed in [false, true] {
            for game in ["icm", "pko", "squid"] {
                let mut cfg = base.clone();
                if mixed {
                    cfg.stacks = Some([20., 12., 20., 16., 8., 20., 12., 20., 10.][..n].to_vec());
                }
                if game == "squid" {
                    (cfg.rake_pct, cfg.rake_cap) = (5., 1.5);
                    cfg.side_game = Some(crate::side_game::SideGame::Squid {
                        amount: 2.,
                        held: (0..n).map(|p| (p % 3) as u32).collect(),
                        raised_from: 0,
                        raised_amount: 0.,
                        pots_left: None,
                    });
                } else {
                    cfg = icm(cfg, &[40., 25., 18., 11., 6.], &[]);
                    if game == "pko" {
                        cfg.icm.as_mut().unwrap().bounties = Some(crate::preflop::Bounties {
                            start: 0.,
                            seats: (0..n).map(|p| 2. + p as f64).collect(),
                            elsewhere: 0.,
                            paid: 0.5,
                        });
                    }
                }
                let mut s = PreflopSolver::new(cfg, eq.clone()).unwrap();
                let (mut g, report) = PreflopGpu::new_throughput(&s, 4000).unwrap();
                assert!(report.static_cdf, "{report:?}");
                assert_eq!(g.sp_ncoupled > 0, mixed);
                assert_eq!(g.icm_rows() > 0, mixed, "{game} {n}");
                if mixed {
                    g.check_icm_lookups(&s);
                }
                g.learn_on_samples(&s, LEARN_SAMPLES, LEARN_SEED).unwrap();
                let mut plan = crate::check_plan::CheckPlan::preflop(0, 0.005, true);
                let mut steps = SampleSteps::new(true);
                let (gaps, evs) = loop {
                    if !to_gap && s.iteration == 20 {
                        g.set_rotating(false).unwrap();
                    }
                    g.iterate(&mut s).unwrap();
                    if !to_gap && s.iteration == 24 {
                        break g.gaps_and_evs().unwrap();
                    }
                    if to_gap && plan.due(s.iteration) {
                        let check = g.gaps_and_evs().unwrap();
                        let gap = check.0.iter().sum::<f64>();
                        if s.iteration.is_multiple_of(2000) {
                            eprintln!("{game} {n} mixed={mixed} i={} gap={gap}", s.iteration);
                        }
                        if gap <= 0.005 {
                            break check;
                        }
                        plan.measured(s.iteration, gap);
                        g.set_learning_samples(steps.measured(s.iteration, gap))
                            .unwrap();
                    }
                    assert!(s.iteration < 30000, "{game} {n} mixed={mixed}");
                };
                g.sync_to_cpu(&mut s).unwrap();
                let mut plain = PreflopGpu::new(&s, 4000).unwrap();
                assert_eq!(plain.gaps_and_evs().unwrap(), (gaps.clone(), evs.clone()));
                let roots = |gpu: &PreflopGpu| {
                    gpu.stream
                        .clone_dtoh(&gpu.d_eval_roots)
                        .unwrap()
                        .into_iter()
                        .map(f32::to_bits)
                        .collect::<Vec<_>>()
                };
                assert_eq!(roots(&g), roots(&plain), "{game} {n} mixed={mixed}");
                // Record the CPU difference too. In high-payout push/fold
                // Squid even the plain GPU can differ by several micro-bb
                // in the EV level. The calibrated save test checks all three
                // CPU tolerances on the actual solve to target.
                let (ref_gaps, ref_evs) = s.gaps_and_evs();
                let worst = |a: &[f64], b: &[f64]| {
                    assert_eq!((a.len(), b.len()), (n, n));
                    a.iter()
                        .zip(b)
                        .map(|(x, y)| {
                            let error = (x - y).abs();
                            assert!(error.is_finite(), "{game} {n} mixed={mixed}: {x} vs {y}");
                            error
                        })
                        .fold(0., f64::max)
                };
                let total = (gaps.iter().sum::<f64>() - ref_gaps.iter().sum::<f64>()).abs();
                let dg = worst(&gaps, &ref_gaps);
                let de = worst(&evs, &ref_evs);
                let gap = gaps.iter().sum::<f64>();
                eprintln!("MATRIX {game} {n} mixed={mixed} i={} gap={gap} gaps={dg:e} EVs={de:e} total={total:e}", s.iteration);
                if to_gap {
                    assert!(ref_gaps.iter().sum::<f64>() <= 0.005);
                }
                assert!(dg <= 1e-6 && total <= 1e-6);
                if de > 1e-6 {
                    // The same raw fixtures on 939b0a6d0 exceeded the CPU
                    // tolerance at 24 rounds in Squid and at convergence
                    // only for equal six-max Squid. Flag any new case.
                    assert!(
                        game == "squid" && (!to_gap || (n == 6 && !mixed)),
                        "unexpected CPU EV difference {de:e} in {game} {n} mixed={mixed}"
                    );
                    eprintln!("Raw Squid EV outside 1e-6 bb on both GPU layouts: {de:e}");
                }
            }
        }
    }
}

#[test]
fn side_pot_packing_fallback_preserves_frozen_seats_and_skips_stale_rows() {
    let cfg = configs().remove(3); // unequal stacks and bounties
    let mut expected = None;
    for (stage, budget) in [
        (0, 4000),
        (4, 4000),
        (1, 4000),
        (2, 4000),
        (3, 4000),
        (0, 160),
    ] {
        let mut s = PreflopSolver::new(cfg.clone(), table()).unwrap();
        s.seat_frozen[0] = true;
        s.seat_frozen[2] = true;
        static_cdf::ordinary::set_failure_stage(stage);
        let (mut g, report) = PreflopGpu::new_throughput(&s, budget).unwrap();
        let packed = stage == 0 && budget == 4000;
        assert_eq!(report.static_cdf, packed);
        assert_eq!(g.icm_rows() > 0, packed);
        assert_eq!(g.d_mw_order.is_empty(), packed);
        assert_eq!(g.d_mw_lower.is_empty(), packed);
        assert_eq!(g.d_mw_upper.is_empty(), packed);
        if stage != 0 {
            assert!(report
                .static_cdf_fallback_reason
                .unwrap()
                .contains(&format!("stage {stage}")));
        } else if !packed {
            assert!(report
                .static_cdf_fallback_reason
                .unwrap()
                .contains("budget"));
        }
        assert!(!g.d_mw_cdf.is_empty());
        g.learn_on_samples(&s, LEARN_SAMPLES, LEARN_SEED).unwrap();
        let mut trace = Vec::new();
        for _ in 0..5 {
            g.iterate(&mut s).unwrap();
            trace.push(g.gaps_and_evs().unwrap());
        }
        g.sync_to_cpu(&mut s).unwrap();
        let snapshot = (trace, s.arena_snapshot());
        if let Some(ref earlier) = expected {
            assert!(earlier == &snapshot, "stage {stage}");
        } else {
            expected = Some(snapshot);
        }
    }
}

/// Break down a full check of the same saved strategy. The projected path
/// pays for building its shared rows here as well as reading them.
#[cfg(not(feature = "rocm"))]
#[test]
#[ignore = "manual CUDA event timing on a mixed-stack PF_SAVE"]
fn side_pot_check_phases() {
    let s = PreflopSolver::load_game(&std::env::var("PF_SAVE").unwrap(), exact_table()).unwrap();
    let mut plain = PreflopGpu::new(&s, 4000).unwrap();
    let mut packed = PreflopGpu::new_throughput(&s, 4000).unwrap().0;
    assert!(packed.icm_rows() > 0 && plain.icm_rows() == 0);
    packed.check_icm_lookups(&s);
    let expected = plain.gaps_and_evs().unwrap();
    assert_eq!(packed.gaps_and_evs().unwrap(), expected);
    for pair in 1..=5 {
        for g in [&mut plain, &mut packed] {
            g.phase_profile_begin().unwrap();
            assert_eq!(g.gaps_and_evs().unwrap(), expected);
            let profile = g.phase_profile_end().unwrap();
            let ms = |phase: &str| {
                profile["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|r| r["phase"] == phase)
                    .map(|r| r["ms"].as_f64().unwrap())
                    .sum::<f64>()
            };
            assert!(ms("icm_prepare") > 0.);
            assert_eq!(ms("icm_project") > 0., g.icm_rows() > 0);
            println!(
                "PHASE {}",
                serde_json::json!({"pair":pair,"rows":g.icm_rows(),
                "check":profile["gpu_ms"],"prepare":ms("icm_prepare"),"project":ms("icm_project"),
                "cdf":ms("cdf"),"read":ms("coupled_terminals")})
            );
        }
    }
}

/// Zero-reach blocks (`prob == 0` for some traversers and `> 0` for others)
/// must leave downstream terminal values identical to the CPU across passes,
/// exercising both the `prob <= 0` early-out and `needs_odds == 0` fast path
/// (including equal-stack bounty splits).
#[test]
fn icm_zero_reach_blocks_match_cpu() {
    let equal_freezeout = icm(
        serde_json::from_value(serde_json::json!({
            "positions": ["HJ", "CO", "BTN", "SB", "BB"], "posts": [0, 0, 0, 0.5, 1],
            "stack": 20.0, "ante": 0.125, "open_raises": [2.0], "raise_mults": [2.5],
            "max_raises": 2, "add_allin": true, "limp": true, "realization": "balanced",
            "card_removal": true
        }))
        .unwrap(),
        &[30.0, 20.0, 14.0, 10.0, 8.0],
        &[],
    );
    let mut equal_bounty = equal_freezeout.clone();
    equal_bounty.icm.as_mut().unwrap().bounties = Some(crate::preflop::Bounties {
        start: 0.0,
        seats: vec![10.0; 5],
        elsewhere: 0.0,
        paid: 0.5,
    });
    for (cfg, packed) in [
        (configs().remove(1), false),
        (equal_freezeout, false),
        (equal_bounty, false),
        (configs().remove(3), true),
    ] {
        let mut s = PreflopSolver::new(cfg, table()).unwrap();
        let mut gpu = if packed {
            let (g, selection) = PreflopGpu::new_throughput(&s, 4000).unwrap();
            assert!(selection.static_cdf && g.icm_rows() > 0);
            g
        } else {
            s.set_three_way_table(small()).unwrap();
            PreflopGpu::new(&s, 4000).unwrap()
        };
        let terms: Vec<usize> = (0..s.nodes.len())
            .filter(|&i| s.nodes[i].kind != KIND_ACTION)
            .collect();
        let sources = gpu.stream.clone_dtoh(&gpu.d_reach_src).unwrap();
        let slots = gpu.stream.clone_dtoh(&gpu.d_val_slot).unwrap();
        gpu.down(1, 0).unwrap();
        let mut reaches = gpu.stream.clone_dtoh(&gpu.d_reach).unwrap();
        for (block, r) in reaches.chunks_exact_mut(NUM_CLASSES).enumerate() {
            if block % 3 == 1 {
                r.fill(0.0);
                continue;
            }
            for (h, x) in r.iter_mut().enumerate() {
                *x *= if (h + block) % 4 == 0 {
                    0.0
                } else {
                    1.0 + ((h * 7 + block) % 5) as f32
                };
            }
            let mass: f32 = r.iter().sum();
            if mass > 0.0 {
                for x in r {
                    *x /= mass;
                }
            }
        }
        gpu.d_reach = gpu.stream.clone_htod(&reaches).unwrap();
        unsafe {
            gpu.stream
                .launch_builder(&gpu.f_reach_mass)
                .arg(&gpu.d_reach)
                .arg(&mut gpu.d_reach_mass)
                .launch(LaunchConfig {
                    block_dim: (128, 1, 1),
                    ..PreflopGpu::cfg((reaches.len() / NUM_CLASSES) as u32)
                })
                .unwrap();
        }
        gpu.removal_rank_mass().unwrap();
        gpu.refresh_eq_cache(s.n).unwrap();
        for p in (0..s.n).chain(0..s.n) {
            gpu.terminals(p as i32).unwrap();
            let actual = gpu.stream.clone_dtoh(&gpu.d_val).unwrap();
            for &t in &terms {
                let local: Vec<Vec<f32>> = (0..s.n)
                    .map(|q| {
                        let base = sources[t * s.n + q] as usize * NUM_CLASSES;
                        reaches[base..base + NUM_CLASSES].to_vec()
                    })
                    .collect();
                let mut expected = vec![0f32; NUM_CLASSES];
                s.terminal_value(t, p, &local, &mut expected);
                let base = slots[t] as usize * NUM_CLASSES;
                let tolerance = 1e-4 * (1.0 + s.nodes[t].pot as f32);
                for h in 0..NUM_CLASSES {
                    let err = (actual[base + h] - expected[h]).abs();
                    assert!(
                        err <= tolerance,
                        "zero-reach {} seats, terminal {t} (live {:b}, {} pots), p {p}, h {h}: gpu {} vs cpu {}",
                        s.n,
                        s.nodes[t].live,
                        s.nodes[t].side_pots.len(),
                        actual[base + h],
                        expected[h]
                    );
                }
            }
        }
    }
}
