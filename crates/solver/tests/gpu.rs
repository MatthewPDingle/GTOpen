//! GPU solver correctness tests. Require an NVIDIA GPU, the `gpu` feature,
//! and libnvrtc on LD_LIBRARY_PATH:
//!   cargo test --release --features gpu --test gpu
//! On an AMD card the same with `--features rocm` (docs/amd-cards.md).

#![cfg(feature = "card")]

use std::sync::Arc;

use solver::{
    gpu::GpuSolver,
    tree::{parse_sizes, StreetSizing, TreeConfig},
    LockMode, Solver, Spot, SpotConfig,
};

fn sizing(bet: &str, raise: &str) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    }
}

fn hand_index(spot: &Spot, p: usize, combo: &str) -> usize {
    let cards = solver::cards::parse_cards(combo).unwrap();
    spot.hands[p]
        .iter()
        .position(|h| {
            (h.c1 == cards[0] && h.c2 == cards[1]) || (h.c1 == cards[1] && h.c2 == cards[0])
        })
        .unwrap_or_else(|| panic!("combo {combo} not found for player {p}"))
}

/// Full flop tree: the GPU solve must converge, with exploitability measured
/// by the CPU best-response on the downloaded arenas, and match the CPU
/// solver's convergence quality at the same iteration count.
#[test]
fn gpu_converges_and_matches_cpu() {
    let config = SpotConfig {
        board: "Th9h2c".to_string(),
        range_oop: "QQ,JJ,TT,99,AhKh,AsKs,87s".to_string(),
        range_ip: "AA,KK,AQs,JTs,T9s".to_string(),
        tree: TreeConfig {
            starting_pot: 60.0,
            effective_stack: 200.0,
            oop: [sizing("50", "60"), sizing("50", ""), sizing("50", "")],
            ip: [sizing("50", "60"), sizing("50", ""), sizing("50", "")],
            ..Default::default()
        },
    };

    let mut cpu = Solver::new(Arc::new(Spot::new(config.clone()).unwrap()));
    cpu.use_isomorphism = false;
    for _ in 0..200 {
        cpu.iterate();
    }
    let e_cpu = cpu.exploitability() / 60.0 * 100.0;

    let mut host = Solver::new(Arc::new(Spot::new(config).unwrap()));
    host.use_isomorphism = false;
    let mut gpu = GpuSolver::new(&host).unwrap();
    for _ in 0..200 {
        gpu.iterate().unwrap();
    }
    gpu.sync_to_cpu(&mut host).unwrap();
    assert_eq!(host.iteration, 200);
    let e_gpu = host.exploitability() / 60.0 * 100.0;

    assert!(e_cpu < 0.6, "CPU should converge, got {e_cpu}% pot");
    assert!(e_gpu < 0.6, "GPU should converge, got {e_gpu}% pot");
    // Trajectories legitimately differ (the CPU skips discounting in
    // zero-reach-pruned subtrees; in practice the GPU converges a bit faster
    // per iteration). The GPU must never be meaningfully worse.
    assert!(
        e_gpu < e_cpu + 0.1,
        "GPU exploitability should not lag CPU: {e_gpu}% vs {e_cpu}%"
    );
}

/// Node locking on the GPU: lock the bluff-catcher to always-call, continue
/// solving on the GPU, and the polarized player must stop bluffing.
#[test]
fn gpu_locked_always_call_kills_bluffs() {
    let config = SpotConfig {
        board: "QcJc9c3d2d".to_string(),
        range_oop: "AcKc,8h7h".to_string(),
        range_ip: "QdQh".to_string(),
        tree: TreeConfig {
            starting_pot: 100.0,
            effective_stack: 100.0,
            oop: [sizing("", ""), sizing("", ""), sizing("100", "")],
            ip: [sizing("", ""), sizing("", ""), sizing("", "")],
            ..Default::default()
        },
    };
    let mut host = Solver::new(Arc::new(Spot::new(config).unwrap()));
    host.use_isomorphism = false;
    // pre-solve so the lock has a strategy to scale
    for _ in 0..200 {
        host.iterate();
    }
    let path = vec![solver::PathStep::Action { index: 1 }]; // after OOP bet
    host.lock_node(
        &path,
        LockMode::Range {
            freqs: vec![0.0, 1.0],
        },
        "ip always calls".to_string(),
    )
    .unwrap();

    let mut gpu = GpuSolver::new(&host).unwrap(); // picks up the lock table
    for _ in 0..2000 {
        gpu.iterate().unwrap();
    }
    gpu.sync_to_cpu(&mut host).unwrap();

    let root = &host.spot.tree.nodes[0];
    let sigma = host.average_strategy(0, root);
    let nh = host.spot.hands[0].len();
    let nuts = hand_index(&host.spot, 0, "AcKc");
    let air = hand_index(&host.spot, 0, "8h7h");
    assert!(
        sigma[nh + nuts] > 0.97,
        "nuts should still bet vs station, got {}",
        sigma[nh + nuts]
    );
    assert!(
        sigma[nh + air] < 0.05,
        "air should never bluff vs station, got {}",
        sigma[nh + air]
    );
    // the lock itself holds in queries
    let view = host.node_view(&path).unwrap();
    assert!(view.locked);
    let qq = hand_index(&host.spot, 1, "QdQh");
    let st = view.players[1].hands[qq].strategy.as_ref().unwrap();
    assert!(
        st[1] > 0.999,
        "locked call freq should be 1.0, got {}",
        st[1]
    );
}

/// GPU exploitability (best response in VRAM) must match the CPU's number
/// on identical data — including the rake-adjusted formula.
#[test]
fn gpu_exploitability_matches_cpu() {
    let mut config = SpotConfig {
        board: "Th9h2c".to_string(),
        range_oop: "QQ,JJ,TT,99,AhKh,AsKs,87s".to_string(),
        range_ip: "AA,KK,AQs,JTs,T9s".to_string(),
        tree: TreeConfig {
            starting_pot: 60.0,
            effective_stack: 200.0,
            oop: [sizing("50", "60"), sizing("50", ""), sizing("50", "")],
            ip: [sizing("50", "60"), sizing("50", ""), sizing("50", "")],
            ..Default::default()
        },
    };
    for raked in [false, true] {
        config.tree.rake_pct = if raked { 0.05 } else { 0.0 };
        config.tree.rake_cap = if raked { 3.0 } else { 0.0 };
        let mut host = Solver::new(Arc::new(Spot::new(config.clone()).unwrap()));
        host.use_isomorphism = false;
        let mut gpu = GpuSolver::new(&host).unwrap();
        for _ in 0..100 {
            gpu.iterate().unwrap();
        }
        gpu.sync_to_cpu(&mut host).unwrap();
        let e_cpu = host.exploitability();
        let e_gpu = gpu.exploitability(&host).unwrap();
        let diff_pct = (e_cpu - e_gpu).abs() / 60.0 * 100.0;
        assert!(
            diff_pct < 0.02,
            "GPU exploitability should match CPU (rake={raked}): {e_gpu} vs {e_cpu} ({diff_pct}% pot apart)"
        );
    }
}

/// Compressed CPU storage works through the GPU path: arenas decode on
/// upload and re-encode on sync.
#[test]
fn gpu_with_compressed_cpu_storage() {
    let config = SpotConfig {
        board: "Th9h2c".to_string(),
        range_oop: "QQ,JJ,TT,99,AhKh,AsKs,87s".to_string(),
        range_ip: "AA,KK,AQs,JTs,T9s".to_string(),
        tree: TreeConfig {
            starting_pot: 60.0,
            effective_stack: 200.0,
            oop: [sizing("50", "60"), sizing("50", ""), sizing("50", "")],
            ip: [sizing("50", "60"), sizing("50", ""), sizing("50", "")],
            ..Default::default()
        },
    };
    let mut host = Solver::with_storage(
        Arc::new(Spot::new(config).unwrap()),
        solver::Storage::Compressed,
    );
    host.use_isomorphism = false;
    let mut gpu = GpuSolver::new(&host).unwrap();
    for _ in 0..200 {
        gpu.iterate().unwrap();
    }
    gpu.sync_to_cpu(&mut host).unwrap();
    let e = host.exploitability() / 60.0 * 100.0;
    assert!(
        e < 0.7,
        "GPU + compressed CPU storage should converge, got {e}% pot"
    );
}

/// A start worked out ahead (`GpuReady`: the card's arenas zeroed there, not
/// sent) and a transfer buffer kept from solve to solve leave every number
/// of the solve as it was, in both stores, with and without folded suits.
#[test]
fn gpu_start_made_ahead_changes_nothing() {
    let bits = |s: &Solver| -> Vec<u64> {
        let mut out = Vec::new();
        for store in s.regrets.iter().chain(&s.strat) {
            match store {
                solver::store::Store::F32(b) => {
                    out.extend(b.as_slice().iter().map(|v| v.to_bits() as u64))
                }
                solver::store::Store::I16 { q, scale } => {
                    out.extend(q.as_slice().iter().map(|v| *v as u16 as u64));
                    out.extend(scale.as_slice().iter().map(|v| v.to_bits() as u64));
                }
                solver::store::Store::U16 { q, scale } => {
                    out.extend(q.as_slice().iter().map(|v| *v as u64));
                    out.extend(scale.as_slice().iter().map(|v| v.to_bits() as u64));
                }
            }
        }
        out
    };
    let config = |board: &str| SpotConfig {
        board: board.to_string(),
        range_oop: "QQ,JJ,TT,99,AKs,87s".to_string(),
        range_ip: "AA,KK,AQs,JTs,T9s".to_string(),
        tree: TreeConfig {
            starting_pot: 60.0,
            effective_stack: 200.0,
            oop: [sizing("50", "60"), sizing("50", ""), sizing("50", "")],
            ip: [sizing("50", "60"), sizing("50", ""), sizing("50", "")],
            ..Default::default()
        },
    };
    let _keep = solver::gpu::KeepStaging::new();
    for storage in [solver::Storage::F32, solver::Storage::Compressed] {
        for board in ["Th9h2c", "Kh8h3h"] {
            let spot = Arc::new(Spot::new(config(board)).unwrap());
            let mut both = Vec::new();
            for ahead in [false, true] {
                let mut host = Solver::with_storage(spot.clone(), storage);
                let mut gpu = if ahead {
                    let ready = solver::gpu::GpuReady::of_new(&host).expect("a new solver");
                    GpuSolver::from_ready(&host, ready).unwrap()
                } else {
                    GpuSolver::new(&host).unwrap()
                };
                for _ in 0..40 {
                    gpu.iterate().unwrap();
                }
                let e = gpu.exploitability(&host).unwrap();
                gpu.sync_to_cpu(&mut host).unwrap();
                both.push((e.to_bits(), bits(&host)));
            }
            assert!(both[0] == both[1], "{board} {storage:?}");
        }
    }
}

/// Only a solver nothing has touched may skip sending its arenas: one that
/// has been iterated, locked, restarted or warm started holds something.
#[test]
fn gpu_start_is_made_ahead_only_for_a_new_solver() {
    let spot = Arc::new(
        Spot::new(SpotConfig {
            board: "Th9h2c5d".to_string(),
            range_oop: "QQ,JJ,TT,99,AKs,87s".to_string(),
            range_ip: "AA,KK,AQs,JTs,T9s".to_string(),
            tree: TreeConfig {
                starting_pot: 60.0,
                effective_stack: 100.0,
                oop: [sizing("50", ""), sizing("50", ""), sizing("50", "")],
                ip: [sizing("50", ""), sizing("50", ""), sizing("50", "")],
                ..Default::default()
            },
        })
        .unwrap(),
    );
    let ready = |s: &Solver| solver::gpu::GpuReady::of_new(s).is_some();
    let mut s = Solver::new(spot.clone());
    assert!(ready(&s));
    for _ in 0..5 {
        s.iterate();
    }
    assert!(!ready(&s));
    let mut warm = Solver::new(spot.clone());
    warm.warm_start(&s.warm_source(), solver::warm::WARM_CLOCK)
        .unwrap();
    assert!(!ready(&warm));
    s.restart_averages();
    assert_eq!(s.iteration, 0);
    assert!(!ready(&s));
}

/// Suit isomorphism on the GPU: a two-tone board with symmetric ranges must
/// (a) converge equivalently to the non-isomorphic GPU solver, (b) agree
/// with GPU exploitability, and (c) produce exactly mirrored strategies on
/// isomorphic runouts after sync + symmetrize.
#[test]
fn gpu_suit_isomorphism_equivalence() {
    let config = SpotConfig {
        board: "KsQs2d".to_string(),
        range_oop: "TT,99,88,77,AKs,AQs,AJs,JTs,T9s,87s,AKo,KQo".to_string(),
        range_ip: "QQ,JJ,TT,AKs,KQs,QJs,T9s,98s,AQo".to_string(),
        tree: TreeConfig {
            starting_pot: 60.0,
            effective_stack: 200.0,
            oop: [sizing("50", ""), sizing("50", ""), sizing("50", "")],
            ip: [sizing("50", ""), sizing("50", ""), sizing("50", "")],
            ..Default::default()
        },
    };
    let spot = Spot::new(config.clone()).unwrap();
    assert_eq!(
        spot.suit_perms.len(),
        2,
        "KsQs2d should have the c<->h swap"
    );

    let mut host_iso = Solver::new(Arc::new(spot)); // use_isomorphism = true
    let mut gpu_iso = GpuSolver::new(&host_iso).unwrap();
    let mut host_plain = Solver::new(Arc::new(Spot::new(config).unwrap()));
    host_plain.use_isomorphism = false;
    let mut gpu_plain = GpuSolver::new(&host_plain).unwrap();
    for _ in 0..100 {
        gpu_iso.iterate().unwrap();
        gpu_plain.iterate().unwrap();
    }
    let e_iso = gpu_iso.exploitability(&host_iso).unwrap() / 60.0 * 100.0;
    let e_plain = gpu_plain.exploitability(&host_plain).unwrap() / 60.0 * 100.0;
    assert!(e_iso < 2.0, "iso GPU should converge, got {e_iso}%");
    assert!(e_plain < 2.0, "plain GPU should converge, got {e_plain}%");
    assert!(
        (e_iso - e_plain).abs() < 0.6,
        "iso and plain GPU exploitability should agree: {e_iso}% vs {e_plain}%"
    );

    // CPU-side exploitability on synced data agrees with the GPU's number.
    gpu_iso.sync_to_cpu(&mut host_iso).unwrap();
    let e_cpu = host_iso.exploitability() / 60.0 * 100.0;
    assert!(
        (e_cpu - e_iso).abs() < 0.02,
        "CPU exploitability on synced iso data should match GPU: {e_cpu}% vs {e_iso}%"
    );

    // Isomorphic turn branches (4c vs 4h after check/check) mirror exactly
    // once the CPU materializes the sibling branches.
    host_iso.ensure_symmetric();
    use solver::PathStep;
    let path = |card: &str| {
        vec![
            PathStep::Action { index: 0 },
            PathStep::Action { index: 0 },
            PathStep::Card {
                card: card.to_string(),
            },
        ]
    };
    let vc = host_iso.node_view(&path("4c")).unwrap();
    let vh = host_iso.node_view(&path("4h")).unwrap();
    let agg_freq = |v: &solver::NodeView| {
        let (mut n, mut d) = (0f64, 0f64);
        for h in &v.players[0].hands {
            if let Some(s) = &h.strategy {
                n += s[0] as f64 * h.reach as f64;
                d += h.reach as f64;
            }
        }
        n / d
    };
    let (fc, fh) = (agg_freq(&vc), agg_freq(&vh));
    assert!(
        (fc - fh).abs() < 1e-4,
        "isomorphic turn strategies should mirror: {fc} vs {fh}"
    );
}

/// Suit swaps that move board cards (the two suits of a pair, the three of
/// trips, both pairs of a two-pair turn) on the GPU. With the swaps the
/// solve must (a) converge like the GPU solve without them, (b) report the
/// gap the CPU finds on the downloaded data, with the shared branches and
/// with every branch walked on its own, (c) give mirrored strategies on
/// mirror cards, and (d) do the same arithmetic in turn groups, the layout
/// used when the card is short of memory.
#[test]
fn gpu_pair_and_trips_swaps_equivalence() {
    use solver::{gpu::HuGpuOptions, PathStep};
    let cases: [(&str, usize, &[&str]); 3] = [
        ("7c7dAh", 2, &["4c", "4d"]),
        ("7c7d7h", 6, &["4c", "4d", "4h"]),
        ("7c7dAhAs", 4, &["4c", "4d"]),
    ];
    for (board, want_perms, mirror_cards) in cases {
        let config = SpotConfig {
            board: board.to_string(),
            range_oop: "TT,99,88,AKs,AQs,KQs,JTs,T9s,AKo".to_string(),
            range_ip: "QQ,JJ,TT,AKs,AQs,QJs,T9s,AQo".to_string(),
            tree: TreeConfig {
                starting_pot: 60.0,
                effective_stack: 90.0,
                max_raises: 1,
                oop: [sizing("50", ""), sizing("50", ""), sizing("50", "")],
                ip: [sizing("50", ""), sizing("50", ""), sizing("50", "")],
                ..Default::default()
            },
        };
        let spot = Arc::new(Spot::new(config).unwrap());
        assert_eq!(spot.suit_perms.len(), want_perms, "{board}");
        assert!(spot.symmetry_moves_board(), "{board}");

        let mut host_iso = Solver::new(spot.clone()); // use_isomorphism = true
        let mut gpu_iso = GpuSolver::new(&host_iso).unwrap();
        let mut host_plain = Solver::new(spot.clone());
        host_plain.use_isomorphism = false;
        let mut gpu_plain = GpuSolver::new(&host_plain).unwrap();
        // resident and turn-grouped in the same layout (compact arenas,
        // terminal cfvs in the scratch), so they can be compared bit for bit
        let layout = |k: usize| HuGpuOptions {
            budget_bytes: None,
            terminal_scratch: Some(true),
            full_arenas: Some(false),
            max_cards_per_group: Some(k),
            ..Default::default()
        };
        let mut gpu_resident = GpuSolver::with_options(&host_iso, &layout(0)).unwrap();
        let mut gpu_groups = GpuSolver::with_options(&host_iso, &layout(5)).unwrap();
        assert!(gpu_groups.groups().len() > 1, "{board}");

        // packed arenas hold only the branches the solve visits
        let packed = gpu_resident.device_bytes().arenas;
        let packed_plain = GpuSolver::with_options(&host_plain, &layout(0))
            .unwrap()
            .device_bytes()
            .arenas;
        assert!(
            packed < packed_plain,
            "{board}: the swaps should shrink the arenas ({packed} vs {packed_plain})"
        );
        for _ in 0..150 {
            gpu_iso.iterate().unwrap();
            gpu_plain.iterate().unwrap();
            gpu_resident.iterate().unwrap();
            gpu_groups.iterate().unwrap();
        }
        let e_iso = gpu_iso.exploitability(&host_iso).unwrap() / 60.0 * 100.0;
        let e_plain = gpu_plain.exploitability(&host_plain).unwrap() / 60.0 * 100.0;
        assert!(
            e_iso < 1.0,
            "{board}: GPU with swaps should converge, got {e_iso}%"
        );
        assert!(
            e_plain < 1.0,
            "{board}: plain GPU should converge, got {e_plain}%"
        );
        assert!(
            (e_iso - e_plain).abs() < 0.3,
            "{board}: with swaps {e_iso}% vs plain {e_plain}%"
        );
        assert_eq!(
            gpu_groups.exploitability(&host_iso).unwrap().to_bits(),
            gpu_resident.exploitability(&host_iso).unwrap().to_bits(),
            "{board}: turn groups vs resident"
        );

        // The CPU's own number on the downloaded data, with the shared
        // branches and then with every branch walked on its own.
        gpu_iso.sync_to_cpu(&mut host_iso).unwrap();
        let e_cpu = host_iso.exploitability() / 60.0 * 100.0;
        assert!(
            (e_cpu - e_iso).abs() < 0.02,
            "{board}: CPU on synced data {e_cpu}% vs GPU {e_iso}%"
        );
        host_iso.ensure_symmetric();
        host_iso.use_isomorphism = false;
        let e_alone = host_iso.exploitability() / 60.0 * 100.0;
        host_iso.use_isomorphism = true;
        assert!(
            (e_alone - e_iso).abs() < 0.02,
            "{board}: every branch on its own {e_alone}% vs GPU {e_iso}%"
        );

        // Root EVs agree with the plain GPU solve.
        gpu_plain.sync_to_cpu(&mut host_plain).unwrap();
        let (va, vb) = (
            host_iso.node_view(&[]).unwrap(),
            host_plain.node_view(&[]).unwrap(),
        );
        for p in 0..2 {
            let avg = |v: &solver::NodeView| {
                let (mut n, mut d) = (0f64, 0f64);
                for h in &v.players[p].hands {
                    if let Some(ev) = h.ev {
                        n += ev as f64 * h.reach as f64;
                        d += h.reach as f64;
                    }
                }
                n / d
            };
            let (a, b) = (avg(&va), avg(&vb));
            assert!(
                (a - b).abs() < 0.5,
                "{board} player {p} root EV: with swaps {a} vs plain {b}"
            );
        }

        // Mirror cards after check/check carry mirrored strategies.
        let agg_freq = |card: &str| {
            let v = host_iso
                .node_view(&[
                    PathStep::Action { index: 0 },
                    PathStep::Action { index: 0 },
                    PathStep::Card {
                        card: card.to_string(),
                    },
                ])
                .unwrap();
            let (mut n, mut d) = (0f64, 0f64);
            for h in &v.players[0].hands {
                if let Some(s) = &h.strategy {
                    n += s[0] as f64 * h.reach as f64;
                    d += h.reach as f64;
                }
            }
            n / d
        };
        let f0 = agg_freq(mirror_cards[0]);
        for &c in &mirror_cards[1..] {
            let fc = agg_freq(c);
            assert!(
                (f0 - fc).abs() < 1e-4,
                "{board}: card {c} {fc} vs {} {f0}",
                mirror_cards[0]
            );
        }
        eprintln!(
            "{board} ({want_perms} swaps): arenas {} vs {} bytes, gap with swaps {e_iso:.4}%, \
             plain {e_plain:.4}%, CPU {e_cpu:.4}%, every branch {e_alone:.4}%",
            packed, packed_plain
        );
    }
}

/// The clairvoyance game has a closed-form solution; the GPU must find it
/// (exercises fold + showdown kernels and the update path end to end).
#[test]
fn gpu_clairvoyance_closed_form() {
    let config = SpotConfig {
        board: "QcJc9c3d2d".to_string(),
        range_oop: "AcKc,8h7h".to_string(),
        range_ip: "QdQh".to_string(),
        tree: TreeConfig {
            starting_pot: 100.0,
            effective_stack: 100.0,
            oop: [sizing("", ""), sizing("", ""), sizing("100", "")],
            ip: [sizing("", ""), sizing("", ""), sizing("", "")],
            ..Default::default()
        },
    };
    let mut host = Solver::new(Arc::new(Spot::new(config).unwrap()));
    host.use_isomorphism = false;
    let mut gpu = GpuSolver::new(&host).unwrap();
    for _ in 0..3000 {
        gpu.iterate().unwrap();
    }
    gpu.sync_to_cpu(&mut host).unwrap();

    let exploit_pct = host.exploitability() / 100.0 * 100.0;
    assert!(
        exploit_pct < 0.10,
        "exploitability too high: {exploit_pct}% pot"
    );

    let root = &host.spot.tree.nodes[0];
    let sigma = host.average_strategy(0, root);
    let nh = host.spot.hands[0].len();
    let nuts = hand_index(&host.spot, 0, "AcKc");
    let air = hand_index(&host.spot, 0, "8h7h");
    assert!(
        sigma[nh + nuts] > 0.97,
        "nuts should always bet, got {}",
        sigma[nh + nuts]
    );
    assert!(
        (sigma[nh + air] - 0.5).abs() < 0.05,
        "air should bluff ~50%, got {}",
        sigma[nh + air]
    );

    let bet_child = host.spot.tree.children[root.children_start as usize + 1];
    let ip_node = &host.spot.tree.nodes[bet_child as usize];
    let sigma_ip = host.average_strategy(bet_child, ip_node);
    let nh_ip = host.spot.hands[1].len();
    let qq = hand_index(&host.spot, 1, "QdQh");
    assert!(
        (sigma_ip[nh_ip + qq] - 0.5).abs() < 0.07,
        "bluff-catcher should call ~50%, got {}",
        sigma_ip[nh_ip + qq]
    );
}

/// ICM payoffs on the GPU: each player reads its own terminal values. A
/// bubble flop solve must converge like the CPU's, and the GPU best response
/// must agree with the CPU's on the same arenas. The same with bounties.
#[test]
fn gpu_icm_matches_cpu() {
    let prizes = |bounties| {
        move |tree: &mut TreeConfig| {
            tree.icm = Some(solver::icm::postflop::PostflopIcm {
                before_hand: None,
                payouts: vec![50.0, 30.0, 20.0],
                behind: Some(vec![20.0, 31.0]),
                others: vec![12.0, 25.0],
                field_groups: vec![],
                bounties,
            })
        }
    };
    general_sum_flop_matches_cpu("ICM", prizes(None));
    general_sum_flop_matches_cpu(
        "bounties",
        prizes(Some(solver::icm::bounty::Bounties {
            start: 0.0,
            seats: vec![15.0, 6.0],
            elsewhere: 12.0,
            paid: 0.5,
        })),
    );
}

/// The same with a side game that is worth more to one player than to the
/// other, on top of raked chips.
#[test]
fn gpu_side_game_matches_cpu() {
    general_sum_flop_matches_cpu("side game", |tree| {
        (tree.rake_pct, tree.rake_cap) = (0.05, 1.0);
        tree.side_gains = Some(vec![vec![4.0, -1.0], vec![-2.0, 0.5]]);
    });
}

/// The seven-deuce prize, which goes with the winner's cards: everybody dealt
/// in pays, or only the two on the flop, suited 7-2 or not.
#[test]
fn gpu_seven_deuce_matches_cpu() {
    for (gain, pay, suited) in [(25.0, 5.0, true), (5.0, 5.0, false)] {
        general_sum_flop_matches_cpu("seven-deuce", |tree| {
            (tree.rake_pct, tree.rake_cap) = (0.05, 1.0);
            tree.seven_deuce = Some(solver::seven_deuce::SevenDeucePrize { gain, pay, suited });
        });
    }
}

fn general_sum_flop_matches_cpu(name: &str, change: impl FnOnce(&mut TreeConfig)) {
    let mut config = SpotConfig {
        board: "Th9h2c".to_string(),
        range_oop: "QQ,JJ,TT,99,AhKh,AsKs,87s".to_string(),
        range_ip: "AA,KK,AQs,JTs,T9s".to_string(),
        tree: TreeConfig {
            starting_pot: 6.0,
            effective_stack: 20.0,
            oop: [sizing("50", ""), sizing("50", ""), sizing("50", "")],
            ip: [sizing("50", ""), sizing("50", ""), sizing("50", "")],
            add_allin: true,
            ..Default::default()
        },
    };
    change(&mut config.tree);
    if config.tree.seven_deuce.is_some() {
        config.range_oop += ",72o:0.5,72s,77";
        config.range_ip += ",72o:0.4,72s:0.4,A2s";
    }
    let mut cpu = Solver::new(Arc::new(Spot::new(config.clone()).unwrap()));
    cpu.use_isomorphism = false;
    for _ in 0..300 {
        cpu.iterate();
    }
    let e_cpu = cpu.exploitability() / 6.0 * 100.0;

    let mut host = Solver::new(Arc::new(Spot::new(config).unwrap()));
    host.use_isomorphism = false;
    let mut gpu = GpuSolver::new(&host).unwrap();
    for _ in 0..300 {
        gpu.iterate().unwrap();
    }
    gpu.sync_to_cpu(&mut host).unwrap();
    let e_gpu = host.exploitability() / 6.0 * 100.0;
    let e_gpu_own = gpu.exploitability(&host).unwrap() / 6.0 * 100.0;
    eprintln!(
        "{name} flop: cpu {e_cpu:.4}% pot, gpu {e_gpu:.4}% (gpu best response {e_gpu_own:.4}%)"
    );
    assert!(
        e_cpu < 1.0 && e_gpu < 1.0,
        "both should converge: cpu {e_cpu}, gpu {e_gpu}"
    );
    assert!(
        e_gpu < e_cpu + 0.15,
        "GPU should not lag CPU: {e_gpu}% vs {e_cpu}%"
    );
    assert!(
        (e_gpu - e_gpu_own).abs() < 0.02,
        "GPU best response {e_gpu_own}% vs CPU {e_gpu}%"
    );
}

/// A warm start (warm.rs) on the card: the device takes the carried regrets
/// and the warm clock from the host solver, the solve reaches its target in
/// fewer rounds than one from nothing, and a neighbour of another shape
/// (compressed host arenas, suit symmetry on) works the same.
#[test]
fn gpu_warm_start_is_a_head_start() {
    use solver::{warm::WARM_CLOCK, Storage};
    let spot = |bet: &str, stack: f64| {
        Arc::new(
            Spot::new(SpotConfig {
                board: "Th9h2c".to_string(),
                range_oop: "QQ-22,AKs-A9s,KQs-KTs,QJs,JTs,T9s,98s,87s,76s,AKo-AJo,KQo".to_string(),
                range_ip: "AA-55,AKs-A2s,KQs-K9s,QJs,QTs,JTs,T9s,98s,AKo-ATo,KQo,KJo".to_string(),
                tree: TreeConfig {
                    starting_pot: 60.0,
                    effective_stack: stack,
                    oop: [sizing("50", "60"), sizing("75", ""), sizing("75", "")],
                    ip: [sizing(bet, "60"), sizing("75", ""), sizing("75", "")],
                    ..Default::default()
                },
            })
            .unwrap(),
        )
    };
    // rounds on the device to 0.3% of the pot, measured every 10
    let rounds_to = |host: &mut Solver| {
        let base = host.iteration;
        let mut gpu = GpuSolver::new(host).unwrap();
        assert_eq!(gpu.iteration, base, "the device starts on the host's clock");
        let mut x = f64::INFINITY;
        while x > 0.3 && gpu.iteration - base < 1000 {
            for _ in 0..10 {
                gpu.iterate().unwrap();
            }
            x = gpu.exploitability(host).unwrap() / 60.0 * 100.0;
        }
        gpu.sync_to_cpu(host).unwrap();
        host.ensure_symmetric();
        // the device's own measure and the host's best response agree
        let on_host = host.exploitability() / 60.0 * 100.0;
        assert!((x - on_host).abs() < 0.02, "device {x}% vs host {on_host}%");
        (host.iteration - base, x)
    };
    for (stack, storage) in [(600.0, Storage::F32), (150.0, Storage::Compressed)] {
        let mut first = Solver::with_storage(spot("33", stack), storage);
        rounds_to(&mut first);
        let from = first.into_warm_source();
        let mut cold = Solver::with_storage(spot("75", stack), storage);
        let (n_cold, x_cold) = rounds_to(&mut cold);
        let mut warm = Solver::with_storage(spot("75", stack), storage);
        let st = warm.warm_start(&from, WARM_CLOCK).unwrap();
        let (n_warm, x_warm) = rounds_to(&mut warm);
        println!(
            "stack {stack} {storage:?}: cold {n_cold} rounds ({x_cold:.3}%), warm {n_warm} ({x_warm:.3}%), carried {:.0}%",
            st.share * 100.0
        );
        assert!(x_cold <= 0.3 && x_warm <= 0.3);
        assert!(n_warm < n_cold, "warm {n_warm} rounds, cold {n_cold}");
    }
}

/// Locks that change under a running device solve (warm.rs,
/// `restart_after_locks`): the device's averages keep saying what they said,
/// count as `WARM_CLOCK` rounds from there on, and the new answer comes in
/// fewer rounds than by outweighing the old one. (340 and 120 on the CPU, with
/// the button always betting. Never betting changes less: 120 and 60 to 80.)
#[test]
fn gpu_lock_change_restarts_the_averages_in_place() {
    use solver::{warm::WARM_CLOCK, LockMode, PathStep, Storage};
    let spot = Arc::new(
        Spot::new(SpotConfig {
            board: "Kh9d5c2h".to_string(),
            range_oop: "AA,KK,99,55,AK,KQ,KJs,QJs,JTs,T9s,T8s,76s,A5s,A4s,65s".to_string(),
            range_ip: "AK,KQ,KJ,KTs,QQ,JJ,TT,A9s,98s,55,22,QJs,JTs,87s,A5s".to_string(),
            tree: TreeConfig {
                starting_pot: 100.0,
                effective_stack: 600.0,
                oop: [sizing("", ""), sizing("75", "60"), sizing("75", "60")],
                ip: [sizing("", ""), sizing("50", "60"), sizing("75", "60")],
                ..Default::default()
            },
        })
        .unwrap(),
    );
    let target = 0.15;
    let rounds_to = |gpu: &mut GpuSolver, host: &Solver| {
        let base = gpu.iteration;
        while gpu.exploitability(host).unwrap() > target && gpu.iteration - base < 3000 {
            for _ in 0..10 {
                gpu.iterate().unwrap();
            }
        }
        gpu.iteration - base
    };
    let play = |s: &mut Solver| {
        s.ensure_symmetric();
        s.node_view(&[]).unwrap().players[0]
            .hands
            .iter()
            .flat_map(|h| h.strategy.clone().unwrap())
            .collect::<Vec<f32>>()
    };
    let path = [PathStep::Action { index: 0 }];
    let always_bets = LockMode::Range {
        freqs: vec![0.0, 1.0],
    };
    let mut rounds = vec![];
    for restart in [false, true] {
        let mut host = Solver::with_storage(spot.clone(), Storage::Compressed);
        let mut gpu = GpuSolver::new(&host).unwrap();
        for _ in 0..200 {
            gpu.iterate().unwrap();
        }
        gpu.sync_to_cpu(&mut host).unwrap();
        let before = play(&mut host);
        host.lock_node(&path, always_bets.clone(), "x".into())
            .unwrap();
        assert!(host.locks_moved());
        if restart {
            host.restart_after_locks(gpu.iteration);
        }
        gpu.update_locks(&host).unwrap();
        assert_eq!(gpu.iteration, if restart { WARM_CLOCK } else { 200 });
        gpu.sync_to_cpu(&mut host).unwrap();
        for (a, b) in before.iter().zip(&play(&mut host)) {
            assert!((a - b).abs() < 1e-4, "{a} vs {b}");
        }
        rounds.push(rounds_to(&mut gpu, &host));
        // the device and the host measure the same game
        gpu.sync_to_cpu(&mut host).unwrap();
        host.ensure_symmetric();
        let (x, y) = (gpu.exploitability(&host).unwrap(), host.exploitability());
        assert!((x - y).abs() < 0.02, "device {x}, host {y}");
    }
    println!("went on {} rounds, restarted {}", rounds[0], rounds[1]);
    assert!(rounds[1] * 2 <= rounds[0], "{rounds:?}");
}

/// `GpuSolver::new_auto_from` accepts a prebuilt `GpuReady::of_new` (while
/// still rejecting it if the solver mutated since) and respects `budget_bytes`
/// by stepping down to low-memory layouts or refusing below the floor.
#[test]
fn gpu_new_auto_from_reuses_ready_and_respects_budget() {
    use solver::{
        gpu::{estimate_low_memory_bytes, estimate_resident_bytes, GpuReady},
        Storage,
    };

    let spot = Arc::new(
        Spot::new(SpotConfig {
            board: "KsQs2d".to_string(),
            range_oop: "AA,KK,QQ,JJ,TT,99,AKs,AQs,JTs,87s,AKo".to_string(),
            range_ip: "AA,QQ,TT,77,55,AQs,KQs,QJs,98s,AQo".to_string(),
            tree: TreeConfig {
                starting_pot: 10.0,
                effective_stack: 40.0,
                oop: [
                    sizing("50", "2.5x"),
                    sizing("50", "2.5x"),
                    sizing("50", "2.5x"),
                ],
                ip: [
                    sizing("50", "2.5x"),
                    sizing("50", "2.5x"),
                    sizing("50", "2.5x"),
                ],
                ..Default::default()
            },
        })
        .unwrap(),
    );

    let fresh = Solver::with_storage(spot.clone(), Storage::Compressed);
    let normal_need = estimate_resident_bytes(&spot, fresh.use_isomorphism);
    let floor = estimate_low_memory_bytes(&spot, fresh.use_isomorphism, Storage::Compressed);
    assert!(
        floor < normal_need,
        "expected low-memory floor {floor} < resident {normal_need}"
    );

    let ready = GpuReady::of_new(&fresh).expect("fresh solver yields GpuReady");
    let mut with_ready = GpuSolver::new_auto_from(&fresh, normal_need, Some(ready)).unwrap();
    let mut plain = GpuSolver::new_auto(&fresh, normal_need).unwrap();
    assert!(with_ready.groups().is_empty() && !with_ready.terminal_scratch());
    assert!(with_ready.small_numbers().is_none());
    assert_eq!(with_ready.device_bytes(), plain.device_bytes());
    for _ in 0..20 {
        with_ready.iterate().unwrap();
        plain.iterate().unwrap();
    }
    let e_ready = with_ready.exploitability(&fresh).unwrap();
    let e_plain = plain.exploitability(&fresh).unwrap();
    assert!(
        (e_ready - e_plain).abs() < 1e-6,
        "with_ready {e_ready} vs plain {e_plain}"
    );
    drop((with_ready, plain));

    let mut iterated = Solver::with_storage(spot.clone(), Storage::Compressed);
    let stale = GpuReady::of_new(&iterated).expect("fresh solver yields GpuReady");
    for _ in 0..5 {
        iterated.iterate();
    }
    let mut from_stale = GpuSolver::new_auto_from(&iterated, normal_need, Some(stale)).unwrap();
    let mut from_plain = GpuSolver::new_auto(&iterated, normal_need).unwrap();
    assert_eq!(from_stale.iteration, 5);
    let e_stale = from_stale.exploitability(&iterated).unwrap();
    let e_ref = from_plain.exploitability(&iterated).unwrap();
    assert!(
        (e_stale - e_ref).abs() < 1e-6,
        "stale ready must upload non-blank arenas: {e_stale} vs {e_ref}"
    );
    drop((from_stale, from_plain));

    let mut tight =
        GpuSolver::new_auto_from(&fresh, normal_need - 1, GpuReady::of_new(&fresh)).unwrap();
    assert!(
        tight.small_numbers().is_some() || tight.terminal_scratch() || !tight.groups().is_empty(),
        "tight budget must step down from normal resident layout"
    );
    assert!(tight.device_bytes().total() <= normal_need - 1);
    for _ in 0..5 {
        tight.iterate().unwrap();
    }
    assert!(tight.exploitability(&fresh).unwrap().is_finite());
    drop(tight);

    assert!(
        GpuSolver::new_auto_from(&fresh, floor - 1, GpuReady::of_new(&fresh)).is_err(),
        "budget below low-memory floor must be rejected"
    );
}

/// When the host restarted for a profile lock (clearing the hero's regrets and
/// bumping `average_epoch`) before an in-place GPU lock update failed,
/// `sync_regrets` must restore the villain's baseline regrets without
/// clobbering the hero's cleared regrets.
#[test]
fn gpu_sync_regrets_preserves_forgotten_hero_after_restart() {
    use solver::{query::PostflopStats, Storage};

    let spot = Arc::new(
        Spot::new(SpotConfig {
            board: "Kh9d5c2h".to_string(),
            range_oop: "AA,KK,99,AK,KQ,QJs,JTs,T8s,76s,A5s".to_string(),
            range_ip: "AK,KQ,KJ,QQ,JJ,TT,A9s,98s,55".to_string(),
            tree: TreeConfig {
                starting_pot: 100.0,
                effective_stack: 200.0,
                oop: [sizing("", ""), sizing("75", ""), sizing("75", "")],
                ip: [sizing("", ""), sizing("75", ""), sizing("75", "")],
                ..Default::default()
            },
        })
        .unwrap(),
    );

    let mut host = Solver::with_storage(spot.clone(), Storage::Compressed);
    let mut gpu = GpuSolver::new(&host).unwrap();
    for _ in 0..30 {
        gpu.iterate().unwrap();
    }
    gpu.sync_strategy(&mut host).unwrap();

    let villain = 1;
    let hero = 1 - villain;
    let stats = PostflopStats {
        contextual_betting: None,
        cbet: [60.0, 55.0, 50.0],
        fold_to_bet: [70.0, 70.0, 75.0],
        fold_to_pot: None,
        raise_bet: 0.0,
        donk: 30.0,
        bet_size: "min".into(),
        lead: None,
        stab: None,
        bet_pct: None,
    };
    host.lock_profile(villain, &stats, None).unwrap();
    host.restart_after_locks(gpu.iteration);
    assert_ne!(gpu.average_epoch(), host.average_epoch);
    assert!(
        host.regrets[hero].is_blank(),
        "restart_after_locks should clear hero regrets"
    );

    gpu.sync_regrets(&mut host).unwrap();
    assert!(
        host.regrets[hero].is_blank(),
        "sync_regrets must preserve hero's cleared regrets across epoch mismatch"
    );
    assert!(
        !host.regrets[villain].is_blank(),
        "sync_regrets must still restore villain's baseline regrets"
    );

    // A trust level set after the lock restarts once more.
    host.set_trust(Some(0.5)).unwrap();
    gpu.sync_regrets(&mut host).unwrap();
    assert!(
        host.regrets[hero].is_blank(),
        "a second restart must not bring the hero's old regrets back"
    );

    let mut same_epoch = Solver::with_storage(spot, Storage::Compressed);
    gpu.sync_regrets(&mut same_epoch).unwrap();
    assert!(
        !same_epoch.regrets[0].is_blank() && !same_epoch.regrets[1].is_blank(),
        "same-epoch sync_regrets must copy both players' regrets"
    );
}

/// Two restarts on the host before `GpuSolver::update_locks` (a profile lock's
/// `restart_after_locks`, which forgets hero regrets, followed by `set_trust`,
/// which overwrites `kept.forgot` with `None`) must still zero hero device
/// regrets via `regret_epoch`.
#[test]
fn gpu_double_restart_still_zeroes_hero_regrets() {
    use solver::query::PostflopStats;
    let spot = Arc::new(
        Spot::new(SpotConfig {
            board: "Ks9h5d3c2s".to_string(),
            range_oop: "AA,KK,99,AK,KQ,KJs,K9s,QJ,JT,T8s,76s,A4s,64s".to_string(),
            range_ip: "AK,KQ,KJ,KT,QQ,JJ,TT,99,A9s,98s,55,QJs".to_string(),
            tree: TreeConfig {
                starting_pot: 100.0,
                effective_stack: 300.0,
                oop: [sizing("", ""), sizing("", ""), sizing("75", "100")],
                ip: [sizing("", ""), sizing("", ""), sizing("75", "100")],
                ..Default::default()
            },
        })
        .unwrap(),
    );
    let mut host = Solver::new(spot);
    let mut gpu = GpuSolver::new(&host).unwrap();
    for _ in 0..40 {
        gpu.iterate().unwrap();
    }
    gpu.sync_to_cpu(&mut host).unwrap();
    assert!(
        !host.regrets[0].is_blank(),
        "hero regrets should be populated before restart"
    );

    let profile = PostflopStats {
        contextual_betting: None,
        cbet: [60.0, 55.0, 50.0],
        fold_to_bet: [70.0, 70.0, 75.0],
        fold_to_pot: None,
        raise_bet: 0.0,
        donk: 30.0,
        bet_size: "min".into(),
        lead: None,
        stab: None,
        bet_pct: None,
    };
    host.lock_profile(1, &profile, None).unwrap();
    host.restart_after_locks(gpu.iteration);
    assert!(host.regrets[0].is_blank(), "host cleared hero regrets");
    // Second restart before GPU sees the first overwrites `kept.forgot`.
    host.set_trust(Some(0.5)).unwrap();

    gpu.update_locks(&host).unwrap();
    gpu.sync_to_cpu(&mut host).unwrap();
    assert!(
        host.regrets[0].is_blank(),
        "double restart before update_locks must still zero hero device regrets"
    );
    assert!(
        !host.regrets[1].is_blank(),
        "villain device regrets should be preserved"
    );

    // Once `regret_epoch` is synced, another `update_locks` must not re-zero.
    gpu.iterate().unwrap();
    gpu.update_locks(&host).unwrap();
    gpu.sync_to_cpu(&mut host).unwrap();
    assert!(
        !host.regrets[0].is_blank(),
        "in-sync regret_epoch must not re-zero hero regrets"
    );
}

#[test]
fn locked_resident_terminals_match_level_by_level() {
    use solver::{
        gpu::{HuGpuOptions, RiverMode},
        Storage,
    };

    for board in ["Th9h2c7s", "Th9h2c7s8h"] {
        let spot = Arc::new(
            Spot::new(SpotConfig {
                board: board.into(),
                range_oop: "QQ,JJ,TT,99,AhKh,AsKs,87s".into(),
                range_ip: "AA,KK,AQs,JTs,T9s".into(),
                tree: TreeConfig {
                    starting_pot: 60.,
                    effective_stack: 200.,
                    rake_pct: 0.05,
                    rake_cap: 3.,
                    oop: std::array::from_fn(|_| sizing("50", "60")),
                    ip: std::array::from_fn(|_| sizing("50", "60")),
                    ..Default::default()
                },
            })
            .unwrap(),
        );
        for small in [
            None,
            Some(RiverMode::Exact16),
            Some(RiverMode::CompactU8Sqrt),
            Some(RiverMode::I8RegretU16Strat),
        ] {
            if spot.tree.root_street == 2 && small.is_some_and(|s| s != RiverMode::Exact16) {
                continue; // A river root always uses 16-bit numbers when compressed.
            }
            let storage = if small.is_some() {
                Storage::Compressed
            } else {
                Storage::F32
            };
            let mut s = Solver::with_storage(spot.clone(), storage);
            s.lock_node(
                &[],
                LockMode::Range {
                    freqs: vec![0.7, 0.3],
                },
                "root".into(),
            )
            .unwrap();
            let make = |scratch| {
                GpuSolver::with_options(
                    &s,
                    &HuGpuOptions {
                        terminal_scratch: Some(scratch),
                        small,
                        ..Default::default()
                    },
                )
                .unwrap()
            };
            let (mut resident, mut scratch) = (make(false), make(true));
            let batched = resident.iterate_profiled().unwrap();
            let levels = scratch.iterate_profiled().unwrap();
            // One fold and one showdown launch per traverser when resident in f32.
            let launches = &batched.launches[3..5];
            let control = &levels.launches[3..5];
            // The control really needs more than one launch per traverser.
            assert!(control.iter().all(|&n| n > 2));
            if small.is_none() {
                assert_eq!(launches, [2, 2]);
            } else {
                assert_eq!(launches, control);
            }
            for _ in 1..100 {
                resident.iterate().unwrap();
                scratch.iterate().unwrap();
            }
            let gpu = resident.exploitability(&s).unwrap();
            assert_eq!(
                gpu.to_bits(),
                scratch.exploitability(&s).unwrap().to_bits(),
                "{board} {small:?}"
            );
            resident.sync_to_cpu(&mut s).unwrap();
            let err = (gpu - s.exploitability()).abs() / spot.tree.config.starting_pot;
            assert!(err <= 1e-5, "{board} {small:?} {err}");
        }
    }
}

#[test]
fn three_way_showdown_matches_enumeration_across_both_card_masks() {
    use solver::{
        gpu::RiverMode,
        multiway::{
            eval::{compatible_mass, terminal_cfv_brute},
            gpu::{MwGpuOptions, MwGpuSolver, SmallNumbers},
            tree::KIND_TERM_SHOWDOWN,
            MwSpot, MwSpotConfig, MwTreeConfig, NP,
        },
        Algorithm, Storage,
    };

    // Exercise cards 0, 31, 32 and 51, sparse lists and a tie spanning
    // the whole sorted range. With no bets each hand reaches showdown.
    for (board, ranges) in [
        ("Kc7h3d4c6h", ["22+,T9s,AKs"; NP]),
        ("Kc7h3d4c6h", ["22,44,AA,T9s", "99+,A2s", "22,99,TT,AA,AKo"]),
        ("TsJsQsKsAs", ["22+,AKo"; NP]),
    ] {
        let spot = Arc::new(
            MwSpot::new(MwSpotConfig {
                board: board.into(),
                ranges: ranges.map(String::from),
                tree: MwTreeConfig::uniform(30., 60., &[], &[]),
                seats: None,
            })
            .unwrap(),
        );
        let show = spot
            .tree
            .nodes
            .iter()
            .find(|n| n.kind == KIND_TERM_SHOWDOWN)
            .unwrap();
        let reach = spot.weights.each_ref().map(Vec::as_slice);
        for (storage, small) in [
            (Storage::F32, SmallNumbers::Never),
            (Storage::Compressed, SmallNumbers::Never),
            (
                Storage::Compressed,
                SmallNumbers::Always(RiverMode::CompactU8Sqrt),
            ),
        ] {
            let opts = MwGpuOptions {
                storage: Some(storage),
                small,
                ..Default::default()
            };
            let mut gpu = MwGpuSolver::with_options(spot.clone(), Algorithm::Dcfr, &opts).unwrap();
            let (best, avg) = gpu.root_values_all().unwrap();
            for p in 0..NP {
                let expected = terminal_cfv_brute(&spot, show, &[], p, reach);
                let mut mass = vec![0.; expected.len()];
                compatible_mass(&spot, p, reach, &mut mass);
                assert_eq!(best[p], avg[p]);
                assert_eq!(avg[p].len(), expected.len());
                for (i, &ev) in expected.iter().enumerate() {
                    let err = (avg[p][i] as f64 - ev).abs();
                    assert!(
                        err <= 1e-5 * 30. * mass[i] as f64,
                        "{board} {ranges:?}, player {p}, hand {i}, {storage:?} {small:?}: {err}"
                    );
                }
            }
        }
    }
}
