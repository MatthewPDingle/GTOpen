//! The three-player leaf net's correction on the GPU must price as
//! leaf3_correction() does on the CPU: as uploaded when the engine is built,
//! after the host refreshes and re-uploads it, on every plan, with blockers
//! and beside the heads-up net's own correction.
//!
//! These need a CUDA card:
//! `cargo test --release --features gpu -p solver --lib leaf3_tests -- --test-threads=1`.
use super::*;
use crate::preflop::{
    equity::EquityTable,
    leaf3::{constant_net3, OUTPUTS3},
    leafnet::constant_net,
    three_way::tests::small,
    PreflopConfig,
};

fn table() -> Arc<EquityTable> {
    static T: std::sync::OnceLock<Arc<EquityTable>> = std::sync::OnceLock::new();
    T.get_or_init(|| Arc::new(EquityTable::build(300))).clone()
}

/// Different per class and per seat, and not zero over the three seats, so a
/// swapped seat or class or a missing terminal shows.
fn pattern(scale: f32, tilt: f32) -> Vec<f32> {
    (0..OUTPUTS3)
        .map(|k| {
            let side = [1.0, -2.0, 0.5][k / NUM_CLASSES];
            scale * (((k * 7) % 11) as f32 - 5.0) / 5.0 + side * tilt
        })
        .collect()
}

/// Equal stacks (no side pots), limps and an all-in, so three-player flops
/// come up limped, single-raised and re-raised. `exact`: the 3-way table
/// prices the check-down (the normal plans); without it the coupled kernels do
/// (the only way large-game mode prices them).
fn game(n: usize, blockers: bool, exact: bool) -> PreflopSolver {
    let mut posts = vec![0.0; n];
    posts[n - 2] = 0.5;
    posts[n - 1] = 1.0;
    let cfg: PreflopConfig = serde_json::from_value(serde_json::json!({
        "positions": (0..n).map(|p| format!("P{p}")).collect::<Vec<_>>(), "stack": 30.0,
        "posts": posts, "limp": true, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3,
        "add_allin": true, "rake_pct": 5.0, "rake_cap": 2.0, "realization": "leafnet",
        "card_removal": blockers,
    }))
    .unwrap();
    let mut s = PreflopSolver::new(cfg, table()).unwrap();
    if exact {
        s.set_three_way_table(small()).unwrap();
    }
    // the heads-up net too, held still: both corrections are on at once
    let heads_up: Vec<f32> = (0..2 * NUM_CLASSES)
        .map(|k| 0.03 * (((k * 5) % 7) as f32 - 3.0) / 3.0)
        .collect();
    s.install_leaf_net(Arc::new(constant_net(&heads_up)))
        .unwrap();
    s.set_leaf_schedule(u32::MAX, Some(1.0));
    s.install_leaf3_net(Arc::new(constant_net3(&pattern(0.04, 0.01))))
        .unwrap();
    s
}

fn close(a: &(Vec<f64>, Vec<f64>), b: &(Vec<f64>, Vec<f64>)) -> bool {
    a.0.iter()
        .chain(&a.1)
        .zip(b.0.iter().chain(&b.1))
        .all(|(x, y)| (x - y).abs() < 5e-3)
}

fn engine(s: &PreflopSolver, plan: &str) -> PreflopGpu {
    match plan {
        // the plan the server picks (shared evaluation where it fits)
        "server" => {
            PreflopGpu::new_throughput(s, 2000)
                .expect("test requires CUDA")
                .0
        }
        "normal" => PreflopGpu::new(s, 2000).expect("test requires CUDA"),
        _ => PreflopGpu::new_large_pinned(s, 4000, Some(4), None).expect("test requires CUDA"),
    }
}

#[test]
fn three_player_corrections_match_the_cpu() {
    for (n, blockers, exact) in [
        (3usize, false, false),
        (3, true, true),
        (4, false, true),
        (4, true, false),
    ] {
        for plan in ["server", "normal", "large"] {
            if plan == "large" && exact {
                continue; // large-game mode does not take the 3-way table
            }
            let at = format!("{n} seats, blockers {blockers}, 3-way table {exact}, {plan} plan");
            let mut s = game(n, blockers, exact);
            for _ in 0..20 {
                s.iterate();
            }
            s.refresh_leaf_values().unwrap();
            let stats = s.refresh_leaf3_values().unwrap();
            assert!(stats.priced > 0, "{at}: no three-player flop is reached");
            let mut g = engine(&s, plan);
            assert!(g.has_leaf3(), "{at}");
            assert_eq!(g.large_game().is_some(), plan == "large", "{at}");
            let (cpu, gpu) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
            assert!(
                close(&cpu, &gpu),
                "{at}, uploaded at build: cpu {cpu:?} gpu {gpu:?}"
            );
            // the corrections move the values (so the comparison means something)
            let saved = s.leaf3.take();
            let plain = s.gaps_and_evs();
            s.leaf3 = saved;
            assert!(!close(&cpu, &plain), "{at}: the correction changes nothing");

            // learn on the device (captured sweeps), refresh on the host, re-upload
            for _ in 0..10 {
                g.iterate(&mut s).unwrap();
            }
            g.sync_to_cpu(&mut s).unwrap();
            s.leaf3.as_mut().unwrap().net = Arc::new(constant_net3(&pattern(-0.05, 0.02)));
            s.refresh_leaf3_values().unwrap();
            g.upload_leaf3_corr(&s).unwrap();
            let (cpu2, gpu2) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
            assert!(
                close(&cpu2, &gpu2),
                "{at}, re-uploaded: cpu {cpu2:?} gpu {gpu2:?}"
            );
            assert!(
                !close(&cpu2, &cpu),
                "{at}: the new corrections change nothing"
            );
            // and the device keeps agreeing after learning against the new values
            for _ in 0..3 {
                g.iterate(&mut s).unwrap();
            }
            g.sync_to_cpu(&mut s).unwrap();
            let (cpu3, gpu3) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
            assert!(
                close(&cpu3, &gpu3),
                "{at}, after learning: cpu {cpu3:?} gpu {gpu3:?}"
            );
        }
    }
}

/// Learning uses the corrections too (the first test only compares
/// evaluations of one state): five rounds on the CPU and on the device from
/// the same start leave the same regrets, to float noise, on every plan; and
/// regrets learned without the net are far from both.
#[test]
fn learning_with_the_three_player_net_mirrors_the_cpu() {
    let worst = |a: &PreflopSolver, b: &PreflopSolver| -> f32 {
        let (x, y) = (a.arena_snapshot().0, b.arena_snapshot().0);
        x.iter()
            .zip(y.iter())
            .map(|(x, y)| (x - y).abs())
            .fold(0f32, f32::max)
    };
    for (exact, plan) in [
        (false, "normal"),
        (true, "normal"),
        (true, "server"),
        (false, "large"),
    ] {
        // corrections from the first round on: the net read at the starting strategies
        let start = || {
            let mut s = game(3, false, exact);
            s.refresh_leaf_values().unwrap();
            s.refresh_leaf3_values().unwrap();
            s
        };
        let (mut cpu, mut host, mut plain) = (start(), start(), start());
        plain.leaf3 = None;
        let mut g = engine(&host, plan);
        for _ in 0..5 {
            cpu.iterate();
            plain.iterate();
            g.iterate(&mut host).unwrap();
        }
        g.sync_to_cpu(&mut host).unwrap();
        let (noise, effect) = (worst(&cpu, &host), worst(&cpu, &plain));
        assert!(
            noise < 1e-3,
            "3-way table {exact}, {plan} plan: regrets differ by {noise}"
        );
        assert!(
            effect > 50.0 * noise.max(1e-4),
            "3-way table {exact}, {plan} plan: the net moves regrets by only {effect}"
        );
    }
}

/// Without the switch the engine holds nothing of this and prices as before.
#[test]
fn a_game_without_the_net_has_no_three_player_tables() {
    let mut s = game(3, false, false);
    s.leaf3 = None;
    for _ in 0..10 {
        s.iterate();
    }
    let mut g = engine(&s, "normal");
    assert!(!g.has_leaf3());
    g.upload_leaf3_corr(&s).unwrap();
    let (cpu, gpu) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
    assert!(close(&cpu, &gpu), "cpu {cpu:?} gpu {gpu:?}");
}
