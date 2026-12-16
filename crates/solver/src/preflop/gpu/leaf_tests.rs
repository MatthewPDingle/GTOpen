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
