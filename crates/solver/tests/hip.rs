//! Solving on an AMD card, against the CPU. Without a card (docs/amd-cards.md)
//! every test here says so and passes:
//!   cargo test --release --features rocm --test hip -- --test-threads=1 --nocapture
//!
//! The suites written for NVIDIA cards run on an AMD card too, with the same
//! feature: gpu, gpu_fit, gpu_rnr, first_pass, for three players
//! `--lib multiway -- --ignored`, and for the Preflop Lab preflop_gpu,
//! preflop_gpu_rnr and `--lib preflop::gpu`. `solve-cli hip-check` is the first
//! thing to run on a new card.

#![cfg(feature = "rocm")]

use std::sync::Arc;

use solver::{
    first_pass::{FirstPass, Plan},
    gpu::{GpuReady, GpuSolver, HuGpuOptions, Profile},
    icm::postflop::PostflopIcm,
    multiway::{gpu::MwGpuSolver, MwSpot, MwSpotConfig, MwTreeConfig},
    tree::{parse_sizes, StreetSizing, TreeConfig},
    Algorithm, Solver, Spot, SpotConfig, Storage,
};

const POT: f64 = 100.0;

/// Whether there is an AMD card to test on; says so when there is not.
fn card() -> bool {
    match solver::device::amd_card() {
        Some(name) => {
            eprintln!("on {name}");
            true
        }
        None => {
            eprintln!("SKIPPED: no AMD card (or no driver for one) on this computer");
            false
        }
    }
}

fn solver(board: &str, stack: f64, storage: Storage) -> Solver {
    let sizing = |bet: &str, raise: &str| StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    };
    let streets = || [sizing("75", ""), sizing("75", ""), sizing("75", "100")];
    let spot = Spot::new(SpotConfig {
        board: board.into(),
        range_oop: "AA,KK,99,AK,KQ:0.5,QJs,JTs,T8s,76s,A5s".into(),
        range_ip: "AK,KQ,KJ,QQ:0.25,JJ,TT,A9s,98s,55".into(),
        tree: TreeConfig {
            starting_pot: POT,
            effective_stack: stack,
            oop: streets(),
            ip: streets(),
            ..Default::default()
        },
    })
    .unwrap();
    Solver::with_storage(Arc::new(spot), storage)
}

fn pct(chips: f64) -> f64 {
    chips / POT * 100.0
}

/// Everything `solve-cli hip-check` looks at.
#[test]
fn hip_check_passes() {
    if card() {
        assert!(solver::hip::check::report(false, &mut |line| println!(
            "{line}"
        )));
    }
}

/// Not only as close to equilibrium as the CPU: the same strategy at the root.
#[test]
fn the_root_is_played_as_on_the_cpu() {
    if !card() {
        return;
    }
    for (board, rounds, stack) in [("Ks9h5d3c2s", 1000, 200.0), ("Kh9d5c2h", 300, 100.0)] {
        let mut cpu = solver(board, stack, Storage::F32);
        let mut host = solver(board, stack, Storage::F32);
        let mut gpu = GpuSolver::new(&host).unwrap();
        for _ in 0..rounds {
            cpu.iterate();
            gpu.iterate().unwrap();
        }
        gpu.sync_to_cpu(&mut host).unwrap();
        assert_eq!(host.iteration, rounds);
        let bets = |s: &Solver| -> f64 {
            let (nh, w) = (s.spot.hands[0].len(), &s.spot.weights[0]);
            let sigma = s.average_strategy(0, &s.spot.tree.nodes[0]);
            let of = |i: usize| (sigma[nh + i] * w[i]) as f64;
            (0..nh).map(of).sum::<f64>() / w.iter().map(|&x| x as f64).sum::<f64>()
        };
        let (a, b) = (bets(&cpu), bets(&host));
        eprintln!("{board}: bets {a:.4} on the CPU, {b:.4} on the card");
        assert!((a - b).abs() < 0.02, "{board}: {a} against {b}");
    }
}

/// A tree that does not fit goes on the card in smaller numbers or a part at a
/// time, by itself.
#[test]
fn a_full_card_solves_in_less_memory() {
    if !card() {
        return;
    }
    let mut host = solver("Kh9d5c2h", 200.0, Storage::Compressed);
    let least = solver::gpu::estimate_low_memory_bytes(&host.spot, true, Storage::Compressed);
    let mut gpu = GpuSolver::new_auto(&host, least + 10_000).unwrap();
    eprintln!("{}", gpu.describe());
    assert!(!gpu.groups().is_empty() || gpu.small_numbers().is_some());
    for _ in 0..100 {
        gpu.iterate().unwrap();
    }
    let measured = pct(gpu.exploitability(&host).unwrap());
    gpu.sync_to_cpu(&mut host).unwrap();
    let real = pct(host.exploitability());
    eprintln!("{measured:.4}% on the card, {real:.4}% by the CPU");
    assert!((measured - real).abs() < 0.05 && real < 0.5);
    // and one that cannot fit is refused in words, not tried
    let refused = GpuSolver::new_with_budget(&host, 1_000_000).err().unwrap();
    assert!(refused.contains("VRAM"), "{refused}");
}

/// The quick first pass, a start made ahead, and the timed rounds of
/// SOLVER_GPU_PROFILE.
#[test]
fn a_first_pass_is_a_head_start() {
    if !card() {
        return;
    }
    let mut host = solver("Kh9d5c2h", 100.0, Storage::F32);
    let plan = Plan {
        clusters: solver::clusters::Clusters {
            turns: 20,
            rivers: 16,
        },
        rounds: 60,
    };
    let mut pass = FirstPass::new(&host, plan, u64::MAX).unwrap();
    while pass.round().unwrap() {}
    let ready = pass.hand_over(&mut host).unwrap();
    let mut gpu = GpuSolver::new_auto_from(&host, u64::MAX, Some(ready)).unwrap();
    for _ in 0..20 {
        gpu.iterate().unwrap();
    }
    let warm = pct(gpu.exploitability(&host).unwrap());

    let cold = solver("Kh9d5c2h", 100.0, Storage::F32);
    let ready = GpuReady::of_new(&cold).unwrap();
    let mut gpu = GpuSolver::from_ready(&cold, ready).unwrap();
    for _ in 0..19 {
        gpu.iterate().unwrap();
    }
    let profile: Profile = gpu.iterate_profiled().unwrap();
    assert!(profile.launches.iter().sum::<u32>() > 0);
    let cold = pct(gpu.exploitability(&cold).unwrap());
    eprintln!("after 20 rounds: {warm:.3}% with a first pass, {cold:.3}% without");
    assert!(warm < cold);
}

/// What the card does not run is an error in words, for the CPU to take over.
#[test]
fn what_the_card_cannot_do_is_said() {
    if !card() {
        return;
    }
    let mut host = solver("Ks9h5d3c2s", 100.0, Storage::F32);
    host.algo = Algorithm::PcfrPlus;
    let said = GpuSolver::new(&host).err().unwrap();
    assert!(!said.is_empty(), "{said}");
    host.algo = Algorithm::Dcfr;
    let small = HuGpuOptions {
        small: Some(solver::gpu::RiverMode::Exact16),
        ..Default::default()
    };
    let said = GpuSolver::with_options(&host, &small).err().unwrap();
    assert!(said.contains("compressed"), "{said}");

    // Three players who may hold any two cards, for prizes: the new shared-memory
    // layout stays under 64 KB so an AMD block now fits it without falling back.
    let mut tree = MwTreeConfig::uniform(POT, 100.0, &parse_sizes("75").unwrap(), &[]);
    tree.icm = Some(PostflopIcm {
        before_hand: None,
        payouts: vec![50.0, 30.0, 20.0],
        behind: None,
        others: vec![],
        field_groups: vec![],
        bounties: None,
    });
    let any_two = "22+,A2+,K2+,Q2+,J2+,T2+,92+,82+,72+,62+,52+,42+,32";
    let spot = MwSpot::new(MwSpotConfig {
        board: "Ks9h5d3c2s".into(),
        ranges: [any_two; 3].map(String::from),
        tree,
        seats: None,
    })
    .unwrap();
    MwGpuSolver::new(Arc::new(spot), Algorithm::Dcfr)
        .expect("three-player any-two ICM now fits inside 64 KB of shared memory");
}
