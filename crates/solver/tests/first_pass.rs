//! The quick first pass of a card solve (`first_pass.rs`). Requires an NVIDIA
//! GPU, the `gpu` feature, and libnvrtc on LD_LIBRARY_PATH:
//!   cargo test --release --features gpu -p solver --test first_pass
//! or an AMD card and `--features rocm` (see tests/hip.rs).

#![cfg(feature = "card")]

use std::sync::Arc;

use solver::{
    clusters::Clusters,
    first_pass::{FirstPass, MwFirstPass, Plan},
    gpu::{GpuReady, GpuSolver},
    multiway::{gpu::MwGpuSolver, MwSolver, MwSpot, MwSpotConfig, MwTreeConfig},
    seven_deuce::SevenDeucePrize,
    tree::{parse_sizes, StreetSizing, TreeConfig},
    warm::WARM_CLOCK,
    Solver, Spot, SpotConfig, Storage,
};

const TARGET: f64 = 0.3;

fn sizing(bet: &str, raise: &str) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    }
}

fn plan(turns: usize, rivers: usize) -> Plan {
    Plan {
        clusters: Clusters { turns, rivers },
        rounds: 100,
    }
}

/// Rounds of the real game to the target, measured every 10, and the accuracy
/// reached. The device's measure must be the one the processor takes of the
/// downloaded answer: what is shown belongs to the real game.
fn two_player_rounds(s: &mut Solver, ready: Option<GpuReady>) -> (u32, f64) {
    let pot = s.spot.tree.config.starting_pot;
    let base = s.iteration;
    let mut gpu = GpuSolver::new_auto_from(s, u64::MAX, ready).unwrap();
    let mut x = f64::INFINITY;
    while x > TARGET && gpu.iteration - base < 1000 {
        for _ in 0..10 {
            gpu.iterate().unwrap();
        }
        x = gpu.exploitability(s).unwrap() / pot * 100.0;
    }
    gpu.sync_to_cpu(s).unwrap();
    s.ensure_symmetric();
    let on_host = s.exploitability() / pot * 100.0;
    assert!((x - on_host).abs() < 0.02, "device {x}% vs host {on_host}%");
    (s.iteration - base, x)
}

#[test]
fn a_first_pass_saves_rounds_with_two_players() {
    // a two-tone flop, a rainbow flop on compressed numbers, and a turn
    // (whose rivers alone are grouped); then a flop with the seven-deuce prize
    for (board, storage, turns, seven_deuce) in [
        ("Th9h2c", Storage::F32, 20, None),
        ("Ks8d3c", Storage::Compressed, 20, None),
        ("Ks8h3d2c", Storage::F32, 0, None),
        (
            "Th9h2c",
            Storage::F32,
            20,
            Some(SevenDeucePrize {
                gain: 60.0,
                pay: 60.0,
                suited: true,
            }),
        ),
    ] {
        let prize = seven_deuce.is_some();
        let with_72 = |range: &str| format!("{range}{}", if prize { ",72s,72o" } else { "" });
        let config = SpotConfig {
            board: board.into(),
            range_oop: with_72("QQ-22,AKs-A9s,KQs-KTs,QJs,JTs,T9s,98s,87s,76s,AKo-AJo,KQo"),
            range_ip: with_72("AA-55,AKs-A2s,KQs-K9s,QJs,QTs,JTs,T9s,98s,AKo-ATo,KQo,KJo"),
            tree: TreeConfig {
                starting_pot: 60.0,
                effective_stack: 600.0,
                oop: [sizing("50", "60"), sizing("75", "60"), sizing("75", "60")],
                ip: [sizing("50", "60"), sizing("75", "60"), sizing("75", "60")],
                seven_deuce,
                ..Default::default()
            },
        };
        let spot = Arc::new(Spot::new(config).unwrap());
        let (cold, x_cold) =
            two_player_rounds(&mut Solver::with_storage(spot.clone(), storage), None);

        let mut s = Solver::with_storage(spot, storage);
        let mut first = FirstPass::new(&s, plan(turns, 16), u64::MAX).unwrap();
        while first.round().unwrap() {}
        assert_eq!(s.iteration, 0, "nothing changes before the hand-over");
        let ready = first.hand_over(&mut s).unwrap();
        assert_eq!(s.iteration, WARM_CLOCK);
        let (warm, x_warm) = two_player_rounds(&mut s, Some(ready));
        println!("{board}, prize {prize}: {cold} rounds ({x_cold:.3}%), after a first pass {warm} ({x_warm:.3}%)");
        assert!(x_cold <= TARGET && x_warm <= TARGET);
        assert!(warm < cold, "{board}: {warm} rounds, {cold} without");
    }
}

/// Stopped early, the pass hands over what it has.
#[test]
fn a_first_pass_can_be_cut_short() {
    let config = SpotConfig {
        board: "Th9h2c".into(),
        range_oop: "QQ,JJ,TT,99,AhKh,AsKs,87s".into(),
        range_ip: "AA,KK,AQs,JTs,T9s".into(),
        tree: TreeConfig {
            starting_pot: 60.0,
            effective_stack: 200.0,
            oop: [sizing("50", ""), sizing("50", ""), sizing("50", "")],
            ip: [sizing("50", ""), sizing("50", ""), sizing("50", "")],
            ..Default::default()
        },
    };
    let mut s = Solver::new(Arc::new(Spot::new(config).unwrap()));
    let mut first = FirstPass::new(&s, plan(20, 16), u64::MAX).unwrap();
    for _ in 0..3 {
        assert!(first.round().unwrap());
    }
    let ready = first.hand_over(&mut s).unwrap();
    let (_, x) = two_player_rounds(&mut s, Some(ready));
    assert!(x <= TARGET);
}

#[test]
fn a_first_pass_saves_rounds_with_three_players() {
    for (board, stack, turns) in [("Ks9d4c", 45.0, 16), ("Ks9d4c7h", 90.0, 0)] {
        let spot = Arc::new(
            MwSpot::new(MwSpotConfig {
                board: board.into(),
                ranges: [
                    "AA,KQs,QJs,T9s,87s,99,44,AQo",
                    "KK-JJ,AKs-ATs,KQs,JTs,98s,77",
                    "QQ-88,AKs-A9s,KJs,QJs,T9s,76s,KQo",
                ]
                .map(String::from),
                tree: MwTreeConfig::uniform(30.0, stack, &parse_sizes("66").unwrap(), &[]),
                seats: None,
            })
            .unwrap(),
        );
        let rounds = |s: &MwSolver, ready| {
            let base = s.iteration;
            let mut g = MwGpuSolver::from_solver_ready(s, &Default::default(), ready).unwrap();
            let mut x = f64::INFINITY;
            while x > TARGET && g.iteration - base < 1000 {
                for _ in 0..10 {
                    g.iterate().unwrap();
                }
                x = g.progress(0.0).unwrap().exploit_pct_pot;
            }
            let on_host = g.to_cpu().unwrap().progress(0.0).exploit_pct_pot;
            assert!((x - on_host).abs() < 0.02, "device {x}% vs host {on_host}%");
            (g.iteration - base, x)
        };
        let s = MwSolver::new(spot, Storage::Compressed);
        let (cold, x_cold) = rounds(&s, None);
        let mut first = MwFirstPass::new(&s, plan(turns, 16), None).unwrap();
        while first.round().unwrap() {}
        let (s, ready) = first.hand_over().unwrap();
        assert_eq!((s.iteration, s.storage), (WARM_CLOCK, Storage::Compressed));
        let (warm, x_warm) = rounds(&s, Some(ready));
        println!("{board}: {cold} rounds ({x_cold:.3}%), after a first pass {warm} ({x_warm:.3}%)");
        assert!(x_cold <= TARGET && x_warm <= TARGET);
        assert!(warm < cold, "{board}: {warm} rounds, {cold} without");
    }
}
