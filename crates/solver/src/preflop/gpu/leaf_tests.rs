//! The learned flop correction on the GPU must price as leaf_correction()
//! does on the CPU, before and after the host refreshes and re-uploads it,
//! and while an accuracy measurement prices with the net's newest output.
use super::*;
use crate::preflop::{equity::EquityTable, leafnet::constant_net, PreflopConfig};

fn table() -> Arc<EquityTable> {
    static T: std::sync::OnceLock<Arc<EquityTable>> = std::sync::OnceLock::new();
    T.get_or_init(|| Arc::new(EquityTable::build(300))).clone()
}

/// Different per class and per side, so a swapped seat or class shows.
fn pattern(scale: f32, tilt: f32) -> Vec<f32> {
    (0..2 * NUM_CLASSES)
        .map(|k| {
            scale * (((k * 7) % 11) as f32 - 5.0) / 5.0
                + if k < NUM_CLASSES { tilt } else { -2.0 * tilt }
        })
        .collect()
}

fn close(a: &(Vec<f64>, Vec<f64>), b: &(Vec<f64>, Vec<f64>)) -> bool {
    a.0.iter()
        .chain(&a.1)
        .zip(b.0.iter().chain(&b.1))
        .all(|(x, y)| (x - y).abs() < 5e-3)
}

#[test]
fn learned_corrections_match_the_cpu() {
    for n in [2usize, 3] {
        // the plan the server picks (shared evaluation where it fits), then the normal plan
        for fast in [true, false] {
            let mut posts = vec![0.0; n];
            posts[n - 2] = 0.5;
            posts[n - 1] = 1.0;
            let cfg: PreflopConfig = serde_json::from_value(serde_json::json!({
                "positions": (0..n).map(|p| format!("P{p}")).collect::<Vec<_>>(), "stack": 30.0,
                "posts": posts, "limp": true, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3,
                "add_allin": true, "rake_pct": 5.0, "rake_cap": 2.0, "realization": "leafnet",
            })).unwrap();
            let mut s = PreflopSolver::new(cfg, table()).unwrap();
            s.install_leaf_net(Arc::new(constant_net(&pattern(0.04, 0.01))))
                .unwrap();
            s.set_leaf_schedule(u32::MAX, Some(0.3)); // refreshes driven here, each blended in
            for _ in 0..20 {
                s.iterate();
            }
            s.refresh_leaf_values().unwrap();
            let (mut g, name) = if fast {
                let (g, selection) =
                    PreflopGpu::new_throughput(&s, 2000).expect("test requires CUDA");
                (g, selection.mode)
            } else {
                (
                    PreflopGpu::new(&s, 2000).expect("test requires CUDA"),
                    "normal",
                )
            };
            let (cpu, gpu) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
            assert!(
                close(&cpu, &gpu),
                "{n} seats, {name} plan, uploaded at build: cpu {cpu:?} gpu {gpu:?}"
            );
            // the corrections move the values (so the comparison means something)
            let saved = s.leaf.take();
            let plain = s.gaps_and_evs();
            s.leaf = saved;
            assert!(
                !close(&cpu, &plain),
                "{n} seats: the correction changes nothing"
            );

            // learn on the device (captured sweeps), refresh on the host, re-upload
            for _ in 0..10 {
                g.iterate(&mut s).unwrap();
            }
            g.sync_to_cpu(&mut s).unwrap();
            s.leaf.as_mut().unwrap().net = Arc::new(constant_net(&pattern(-0.05, 0.02)));
            s.refresh_leaf_values().unwrap();
            g.upload_leaf_corr(&s).unwrap();
            let (cpu, gpu) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
            assert!(
                close(&cpu, &gpu),
                "{n} seats, {name} plan, re-uploaded: cpu {cpu:?} gpu {gpu:?}"
            );
            // and the device keeps agreeing after learning against the new values
            g.iterate(&mut s).unwrap();
            g.sync_to_cpu(&mut s).unwrap();
            let (cpu, gpu) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
            assert!(
                close(&cpu, &gpu),
                "{n} seats, {name} plan, after learning: cpu {cpu:?} gpu {gpu:?}"
            );

            // a measurement prices with the net's output at the strategies as they
            // are now, not with the blend, and the blend comes back afterwards
            let blend = s.leaf_terminals().unwrap().2.to_vec();
            s.leaf_measure_begin();
            assert_ne!(
                s.leaf_terminals().unwrap().2,
                &blend[..],
                "{n} seats: the blend already is the net's output"
            );
            g.upload_leaf_corr(&s).unwrap();
            let (cpu_now, gpu_now) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
            assert!(
                close(&cpu_now, &gpu_now),
                "{n} seats, {name} plan, measuring: cpu {cpu_now:?} gpu {gpu_now:?}"
            );
            assert!(
                !close(&cpu_now, &cpu),
                "{n} seats: measuring at the current strategies changes nothing"
            );
            s.leaf_measure_end();
            assert_eq!(s.leaf_terminals().unwrap().2, &blend[..]);
            g.upload_leaf_corr(&s).unwrap();
            let gpu_back = g.gaps_and_evs().unwrap();
            assert!(
                close(&cpu, &gpu_back),
                "{n} seats, {name} plan, after measuring: cpu {cpu:?} gpu {gpu_back:?}"
            );
            // a finished solve keeps the measured values
            s.leaf_settle(false);
            g.upload_leaf_corr(&s).unwrap();
            let gpu_end = g.gaps_and_evs().unwrap();
            assert!(
                close(&cpu_now, &gpu_end),
                "{n} seats, {name} plan, settled: cpu {cpu_now:?} gpu {gpu_end:?}"
            );
        }
    }
}

/// ICM swaps the money a terminal pays before the correction is added, so the
/// GPU has to scale the correction by the swapped amount, as the CPU does.
#[test]
fn learned_corrections_match_the_cpu_under_icm() {
    for (stacks, stack_off) in [(None, 0.4), (Some([25.0, 12.0, 18.0]), 0.4), (None, 0.0)] {
        let mut v = serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "stack": 25.0, "posts": [0.0, 0.5, 1.0], "bb_ante": 1.0,
            "limp": true, "open_raises": [2.0], "raise_mults": [2.5], "max_raises": 3, "add_allin": true,
            "realization": "leafnet",
            "icm": {"payouts": [40.0, 25.0, 15.0, 10.0], "field": [12.0, 30.0], "stack_off": stack_off},
        });
        if let Some(x) = stacks {
            v["stacks"] = serde_json::json!(x);
        }
        let cfg: PreflopConfig = serde_json::from_value(v).unwrap();
        let mut s = PreflopSolver::new(cfg, table()).unwrap();
        s.install_leaf_net(Arc::new(constant_net(&pattern(0.2, 0.1))))
            .unwrap();
        s.set_leaf_schedule(u32::MAX, Some(1.0));
        for _ in 0..20 {
            s.iterate();
        }
        s.refresh_leaf_values().unwrap();
        let mut g = PreflopGpu::new(&s, 2000).expect("test requires CUDA");
        let (cpu, gpu) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
        assert!(close(&cpu, &gpu), "{stacks:?}: cpu {cpu:?} gpu {gpu:?}");
        let saved = s.leaf.take();
        let plain = s.gaps_and_evs();
        s.leaf = saved;
        assert!(!close(&cpu, &plain), "the correction changes nothing");
        for _ in 0..10 {
            g.iterate(&mut s).unwrap();
        }
        g.sync_to_cpu(&mut s).unwrap();
        s.refresh_leaf_values().unwrap();
        g.upload_leaf_corr(&s).unwrap();
        let (cpu, gpu) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
        assert!(
            close(&cpu, &gpu),
            "{stacks:?}, after learning: cpu {cpu:?} gpu {gpu:?}"
        );
    }
}

/// On-device Leafnet refresh, measurement, and settle must agree with the CPU
/// path across both v1 (686-input) and v4 (3-member 1,024-input near-zero)
/// nets, with and without card removal, with tournament payouts, with a side
/// game, and with both replace and blended refresh weights.
#[test]
fn gpu_leaf_refresh_matches_cpu() {
    use crate::preflop::leafnet::LeafNet;

    for (net_name, card_removal, weight, payouts) in [
        ("v1", false, 1.0f32, "none"),
        ("v4", false, 1.0f32, "none"),
        ("v4", true, 1.0f32, "none"),
        ("v1", false, 0.3f32, "none"),
        ("v4", true, 1.0f32, "prizes"),
        ("v4", true, 1.0f32, "bounties and the payout net"),
        ("v1", false, 0.3f32, "bounties and the payout net"),
        ("v4", true, 1.0f32, "side game"),
        ("v4", true, 1.0f32, "seven-deuce"),
    ] {
        let net = Arc::new(LeafNet::load_named(Some(net_name)).expect("shipped net"));
        let mut cfg: PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "stack": 30.0, "posts": [0.0, 0.5, 1.0],
            "limp": true, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3,
            "add_allin": true, "rake_pct": 5.0, "rake_cap": 2.0, "realization": "leafnet",
            "card_removal": card_removal,
        }))
        .unwrap();
        let mut icm = serde_json::json!({"payouts": [50.0, 30.0, 20.0]});
        let payout_net = (payouts == "bounties and the payout net").then(|| {
            icm["field_groups"] = serde_json::json!([{"stack": 25.0, "count": 6}]);
            icm["bounties"] = serde_json::json!(
                {"start": 1.0, "seats": [4.0, 1.0, 2.0], "elsewhere": 9.0, "paid": 0.5}
            );
            Arc::new(crate::preflop::leaf_icm::random_net(3, 11))
        });
        if payouts == "side game" {
            cfg.side_game = Some(crate::side_game::SideGame::StandUp {
                amount: 4.0,
                standing: vec![true, false, true],
            });
        } else if payouts == "seven-deuce" {
            cfg.side_game = Some(crate::side_game::SideGame::SevenDeuce {
                amount: 5.0,
                suited: true,
                everyone: true,
            });
        } else if payouts != "none" {
            (cfg.rake_pct, cfg.rake_cap) = (0.0, 0.0);
            cfg.icm = serde_json::from_value(icm).unwrap();
        }
        let mut s_gpu = PreflopSolver::new(cfg.clone(), table()).unwrap();
        s_gpu.install_leaf_net(net.clone()).unwrap();
        if let Some(p) = &payout_net {
            s_gpu.install_payout_net(p.clone()).unwrap();
        }
        s_gpu.set_leaf_schedule(u32::MAX, Some(weight));
        let mut s_cpu = PreflopSolver::new(cfg, table()).unwrap();
        s_cpu.install_leaf_net(net).unwrap();
        if let Some(p) = &payout_net {
            s_cpu.install_payout_net(p.clone()).unwrap();
        }
        s_cpu.set_leaf_schedule(u32::MAX, Some(weight));

        let mut g = PreflopGpu::new(&s_gpu, 4000).expect("test requires CUDA");
        assert!(g.can_refresh_leaf_gpu(&s_gpu));

        // First refresh (always replaces) after 15 rounds.
        let mut it = 0u32;
        for _ in 0..15 {
            g.try_iterate_counter(&mut it, None).unwrap();
        }
        assert!(g.refresh_leaf_on_gpu(&mut s_gpu, it).unwrap());
        g.sync_to_cpu(&mut s_cpu).unwrap();
        s_cpu.iteration = it;
        s_cpu.refresh_leaf_values().unwrap();
        g.sync_to_cpu(&mut s_gpu).unwrap();
        s_gpu.iteration = it;
        g.sync_leaf_corr_to_cpu(&mut s_gpu).unwrap();

        let gpu_corr = s_gpu.leaf_terminals().unwrap().2;
        let cpu_corr = s_cpu.leaf_terminals().unwrap().2;
        assert_eq!(gpu_corr.len(), cpu_corr.len());
        let max_diff = gpu_corr
            .iter()
            .zip(cpu_corr)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_diff < 2e-4,
            "net={net_name} removal={card_removal} payouts={payouts} w={weight} refresh 1: max_diff={max_diff}"
        );

        // Second refresh (exercises blending when weight < 1.0) after 10 more rounds.
        for _ in 0..10 {
            g.try_iterate_counter(&mut it, None).unwrap();
        }
        assert!(g.refresh_leaf_on_gpu(&mut s_gpu, it).unwrap());
        g.sync_to_cpu(&mut s_cpu).unwrap();
        s_cpu.iteration = it;
        s_cpu.refresh_leaf_values().unwrap();
        g.sync_to_cpu(&mut s_gpu).unwrap();
        s_gpu.iteration = it;
        g.sync_leaf_corr_to_cpu(&mut s_gpu).unwrap();

        let gpu_corr2 = s_gpu.leaf_terminals().unwrap().2;
        let cpu_corr2 = s_cpu.leaf_terminals().unwrap().2;
        let max_diff2 = gpu_corr2
            .iter()
            .zip(cpu_corr2)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_diff2 < 2e-4,
            "net={net_name} removal={card_removal} payouts={payouts} w={weight} refresh 2: max_diff={max_diff2}"
        );

        // Measurement begin/end + settle on GPU vs CPU.
        for _ in 0..5 {
            g.try_iterate_counter(&mut it, None).unwrap();
        }
        assert!(g.leaf_measure_begin_on_gpu(&mut s_gpu, it).unwrap());
        let ge_gpu = g.gaps_and_evs().unwrap();
        g.leaf_measure_end_on_gpu(&mut s_gpu).unwrap();
        g.sync_to_cpu(&mut s_cpu).unwrap();
        s_cpu.iteration = it;
        s_cpu.leaf_measure_begin();
        let ge_cpu = s_cpu.gaps_and_evs();
        s_cpu.leaf_measure_end();
        assert!(
            close(&ge_cpu, &ge_gpu),
            "net={net_name} removal={card_removal} payouts={payouts} w={weight} measure: cpu {ge_cpu:?} gpu {ge_gpu:?}"
        );

        assert!(g.leaf_settle_on_gpu(&mut s_gpu, it).unwrap());
        s_cpu.leaf_settle(false);
        let settled_diff = s_gpu
            .leaf_terminals()
            .unwrap()
            .2
            .iter()
            .zip(s_cpu.leaf_terminals().unwrap().2)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            settled_diff < 2e-4,
            "net={net_name} removal={card_removal} payouts={payouts} w={weight} settle: max_diff={settled_diff}"
        );
    }
}
