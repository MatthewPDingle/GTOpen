//! ICM terminals on the GPU must price exactly as icm_terminal_value() on
//! the CPU: fold wins, single pots under each continuation and multiway
//! model, the 3-way table, and side pots; and an ICM game must solve. So
//! must the raked cash games with a side game, which go the same way, and
//! those with a seven-deuce prize, which comes on top of the chips.
use super::*;
use crate::preflop::{equity::EquityTable, three_way::tests::small, IcmConfig, PreflopConfig};

fn table() -> Arc<EquityTable> {
    static T: std::sync::OnceLock<Arc<EquityTable>> = std::sync::OnceLock::new();
    T.get_or_init(|| Arc::new(EquityTable::build(300))).clone()
}

fn icm(mut c: PreflopConfig, payouts: &[f64], field: &[f64]) -> PreflopConfig {
    c.icm = Some(IcmConfig {
        payouts: payouts.to_vec(),
        field: field.to_vec(),
        field_groups: vec![],
        stack_off: 1.0,
        stack_off_3p: None,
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
        c.card_removal = true;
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
        assert!(!selection.static_cdf);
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
/// checks. Side pots have no packed kernel and stay on the plain tables.
#[test]
fn icm_games_without_side_pots_take_the_packed_tables() {
    let mut packed_games = 0;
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
                    assert_eq!(selection.static_cdf, !side_pots);
                    assert!(selection.static_cdf_fallback_reason.is_none());
                    gpu
                } else {
                    PreflopGpu::new(&s, 4000).unwrap()
                };
                assert_eq!(gpu.static_cdf.is_some(), packed && !side_pots);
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
            if !side_pots {
                packed_games += 1;
            }
            assert!(
                solve(true) == solve(false),
                "{} seats, blockers {blockers}",
                cfg.positions.len()
            );
        }
    }
    assert!(packed_games >= 4);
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
    for cfg in [configs().remove(1), equal_freezeout, equal_bounty] {
        let mut s = PreflopSolver::new(cfg, table()).unwrap();
        s.set_three_way_table(small()).unwrap();
        let mut gpu = PreflopGpu::new(&s, 4000).unwrap();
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
