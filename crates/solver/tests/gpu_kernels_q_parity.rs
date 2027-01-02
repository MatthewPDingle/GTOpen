//! Small-number card kernels (`gpu/kernels_q.cu`) against the processor:
//! checks every storage mode (`Exact16`, `CompactU8Sqrt`, `I8RegretU16Strat`),
//! range width (sub-warp, warp boundaries, multi-hand loops, blocked rivers),
//! action menu size (1, 2..=4, 5..=8, >8), rake, ICM prizes, suit isomorphism,
//! locked nodes, and zero-reach showdowns (`tests/gpu_rnr.rs` covers `rnr_mix`).
//!
//! Needs a card, like tests/gpu.rs:
//!   cargo test --release --features gpu --test gpu_kernels_q_parity -- --test-threads=1

#![cfg(feature = "card")]

use std::sync::Arc;

use solver::{
    gpu::{GpuSolver, HuGpuOptions, RiverMode},
    icm::postflop::PostflopIcm,
    store::Store,
    tree::parse_sizes,
    LockMode, PathStep, Solver, Spot, SpotConfig, Storage, StreetSizing, TreeConfig,
};

// Ranges by how many hands survive on Ks7h2dQh (checked in ranges_of_any_width).
const TO_52: &str = "JJ,TT,99,88,AJs,JTs,T9s,98s,87s";
const TO_64: &str = "JJ,TT,99,88,66,AJs,ATs,JTs,T9s,98s,87s,76s,65s";
const TO_96: &str = "JJ,TT,99,88,66,55,AJs,ATs,JTs,T9s,98s,87s,76s,65s,54s,AJo,ATo";
const TO_128: &str =
    "JJ,TT,99,88,66,55,44,33,AJs,ATs,A9s,A8s,JTs,T9s,98s,87s,76s,65s,54s,AJo,ATo,JTo";
const TO_384: &str = "22+,A2s+,K8s+,Q9s+,J9s+,T8s+,97s+,87s,76s,65s,54s,A9o+,KTo+,QTo+,JTo";
const TO_512: &str = "22+,A2s+,K2s+,Q5s+,J7s+,T7s+,97s+,86s+,75s+,65s,54s,A2o+,K8o+,Q9o+,J9o+,T9o";

const ALL_MODES: [RiverMode; 3] = [
    RiverMode::Exact16,
    RiverMode::CompactU8Sqrt,
    RiverMode::I8RegretU16Strat,
];

fn street(bet: &str, raise: &str) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    }
}

fn config(board: &str, oop: &str, ip: &str, bet: &str, raise: &str) -> SpotConfig {
    SpotConfig {
        board: board.to_string(),
        range_oop: oop.to_string(),
        range_ip: ip.to_string(),
        tree: TreeConfig {
            starting_pot: 60.0,
            effective_stack: 300.0,
            oop: [street(bet, raise), street(bet, raise), street(bet, raise)],
            ip: [street(bet, raise), street(bet, raise), street(bet, raise)],
            ..Default::default()
        },
    }
}

fn check_compressed_finite_and_locks(name: &str, before: &Solver, host: &Solver) {
    let spot = &host.spot;
    let hands = [spot.hands[0].len(), spot.hands[1].len()];
    for (ni, node) in spot.tree.nodes.iter().enumerate() {
        if !node.has_data() {
            continue;
        }
        let locked = host.locks.contains_key(&(ni as u32));
        let p = node.player as usize;
        let from = node.data_offset as usize;
        let rows = from..from + node.num_children as usize * hands[p];

        match (&before.regrets[p], &host.regrets[p]) {
            (Store::I16 { q: bq, scale: bs }, Store::I16 { q: hq, scale: hs }) => {
                let s = hs.as_slice()[ni];
                assert!(
                    s.is_finite() && s >= 0.0,
                    "{name}: bad regret scale {s} at node {ni}"
                );
                if locked {
                    assert_eq!(
                        bs.as_slice()[ni].to_bits(),
                        s.to_bits(),
                        "{name}: locked regret scale changed at node {ni}"
                    );
                    assert_eq!(
                        &bq.as_slice()[rows.clone()],
                        &hq.as_slice()[rows.clone()],
                        "{name}: locked regrets changed at node {ni}"
                    );
                }
            }
            _ => panic!("{name}: expected compressed I16 regrets"),
        }

        match (&before.strat[p], &host.strat[p]) {
            (Store::U16 { q: bq, scale: bs }, Store::U16 { q: hq, scale: hs }) => {
                let s = hs.as_slice()[ni];
                assert!(
                    s.is_finite() && s >= 0.0,
                    "{name}: bad strat scale {s} at node {ni}"
                );
                if locked {
                    assert_eq!(
                        bs.as_slice()[ni].to_bits(),
                        s.to_bits(),
                        "{name}: locked strat scale changed at node {ni}"
                    );
                    assert_eq!(
                        &bq.as_slice()[rows.clone()],
                        &hq.as_slice()[rows.clone()],
                        "{name}: locked strat changed at node {ni}"
                    );
                }
            }
            _ => panic!("{name}: expected compressed U16 strategy sums"),
        }
    }
}

/// After one round from the same start in 16 bits: every regret and strategy
/// sum of the card next to the processor's. They round alike; a few steps
/// remain where a node's numbers are small next to what they are made of.
fn check_every_number(name: &str, cpu: &Solver, card: &Solver) {
    const OFF: f64 = 0.03; // of the node's largest number (a wrong hand is off by about all of it)
    let numbers = |store: &Store, node: usize, at: usize| match store {
        Store::I16 { q, scale } => {
            f64::from(q.as_slice()[at]) / 32767.0 * f64::from(scale.as_slice()[node])
        }
        Store::U16 { q, scale } => {
            f64::from(q.as_slice()[at]) / 65535.0 * f64::from(scale.as_slice()[node])
        }
        Store::F32(_) => panic!("{name}: expected compressed numbers"),
    };
    let spot = &card.spot;
    for (ni, node) in spot.tree.nodes.iter().enumerate() {
        if !node.has_data() {
            continue;
        }
        let p = node.player as usize;
        let hands = spot.hands[p].len();
        let from = node.data_offset as usize;
        let rows = from..from + node.num_children as usize * hands;
        for (what, a, b) in [
            ("regret", &cpu.regrets[p], &card.regrets[p]),
            ("sum", &cpu.strat[p], &card.strat[p]),
        ] {
            let largest = rows
                .clone()
                .fold(0.0, |m: f64, at| m.max(numbers(a, ni, at).abs()));
            for at in rows.clone() {
                let (x, y) = (numbers(a, ni, at), numbers(b, ni, at));
                assert!(
                    (x - y).abs() <= OFF * largest,
                    "{name}: {what} of action {} hand {} at node {ni}: {x} on the processor, {y} on the card",
                    (at - from) / hands,
                    (at - from) % hands,
                );
            }
        }
    }
}

/// Warm-start on CPU in `Storage::Compressed`, then run `gpu_rounds` on the card
/// in `mode`. Checks:
///  1. Every synced scale is finite and non-negative, locked nodes are untouched.
///  2. GPU exploitability matches CPU exploitability on the synced arenas.
///  3. In `Exact16` (on one step), every regret and sum is the CPU's, and so is
///     the exploitability.
fn check_small(
    name: &str,
    cfg: SpotConfig,
    mode: RiverMode,
    warm_rounds: u32,
    gpu_rounds: u32,
    prepare: impl Fn(&mut Solver),
) {
    let spot = Arc::new(Spot::new(cfg).unwrap());
    if spot.tree.root_street == 2 && mode != RiverMode::Exact16 {
        return; // River roots only support Exact16 in small-number mode.
    }
    let mut cpu = Solver::with_storage(spot.clone(), Storage::Compressed);
    for _ in 0..warm_rounds {
        cpu.iterate();
    }
    prepare(&mut cpu);
    let before = cpu.fork().unwrap();
    let mut host = cpu.fork().unwrap();
    let mut gpu = GpuSolver::with_options(
        &host,
        &HuGpuOptions {
            small: Some(mode),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(gpu.small_numbers(), Some(mode));

    for _ in 0..gpu_rounds {
        gpu.iterate().unwrap();
    }
    let on_card = gpu.exploitability(&host).unwrap();
    gpu.sync_to_cpu(&mut host).unwrap();
    check_compressed_finite_and_locks(name, &before, &host);

    let on_cpu = host.exploitability();
    let pot = spot.tree.config.starting_pot;
    assert!(
        on_cpu.is_finite() && on_card.is_finite(),
        "{name} ({mode:?}): non-finite exploitability cpu={on_cpu} card={on_card}"
    );
    let eval_diff = (on_cpu - on_card).abs() / pot * 100.0;
    assert!(
        eval_diff < 5e-3,
        "{name} ({mode:?}): GPU vs CPU eval differ by {eval_diff:.6}% of pot (cpu={on_cpu}, card={on_card})"
    );

    if mode == RiverMode::Exact16 && gpu_rounds == 1 {
        cpu.iterate();
        check_every_number(name, &cpu, &host);
        let cpu_expl = cpu.exploitability() / pot * 100.0;
        let gpu_expl = on_cpu / pot * 100.0;
        let step_diff = (cpu_expl - gpu_expl).abs();
        assert!(
            step_diff < 0.05,
            "{name} (Exact16 1-step): exploitability drifted {step_diff:.5}% of pot (cpu={cpu_expl:.5}%, gpu={gpu_expl:.5}%)"
        );
    }
}

#[test]
fn ranges_of_any_width() {
    let width = |range: &str| {
        let c = config("Ks7h2dQh", range, range, "60", "");
        Spot::new(c).unwrap().hands[0].len()
    };
    let widths = [TO_52, TO_64, TO_96, TO_128, TO_384, TO_512].map(width);
    assert!(
        widths[0] <= 52
            && (53..=64).contains(&widths[1])
            && (65..=96).contains(&widths[2])
            && (97..=128).contains(&widths[3])
            && (257..=384).contains(&widths[4])
            && (385..=512).contains(&widths[5]),
        "unexpected range widths: {widths:?}"
    );
    for (oop, ip) in [
        (TO_52, TO_52),
        (TO_64, TO_52),
        (TO_96, TO_64),
        (TO_128, TO_96),
        (TO_384, TO_128),
        (TO_512, TO_384),
    ] {
        for mode in ALL_MODES {
            check_small(
                "width",
                config("Ks7h2dQh", oop, ip, "60", "100"),
                mode,
                10,
                if mode == RiverMode::Exact16 { 1 } else { 8 },
                |_| {},
            );
        }
    }
}

#[test]
fn menus_of_any_length() {
    for (bet, raise, max_raises) in [
        ("50", "", 2),
        ("33,75", "60", 2),
        ("25,50,100", "50,100", 1),
        ("20,40,60,90,130", "50,80", 1),
        ("10,20,30,45,60,80,110,150,220", "100", 1),
    ] {
        // Keep the turn tree compact while exercising 2..=4, 5..=8, and >8 action
        // menus across every river storage mode (`Exact16`, `CompactU8Sqrt`, `I8RegretU16Strat`).
        let mut turn = config("Ks7h2dQh", TO_64, TO_96, bet, raise);
        turn.tree.effective_stack = 120.0;
        turn.tree.max_raises = max_raises;
        turn.tree.oop[2] = street("50", "");
        turn.tree.ip[2] = street("50", "");
        for mode in ALL_MODES {
            check_small(
                &format!("turn bets {bet}"),
                turn.clone(),
                mode,
                6,
                if mode == RiverMode::Exact16 { 1 } else { 6 },
                |_| {},
            );
        }
        // Also exercise 5..=8 and >8 action menus directly on the river street.
        let mut river = config("Ks7h2dQhTc", TO_384, TO_128, bet, raise);
        river.tree.max_raises = max_raises;
        check_small(
            &format!("river bets {bet}"),
            river,
            RiverMode::Exact16,
            8,
            1,
            |_| {},
        );
    }
    // Exercise 5..=8 and >8 action menus on river nodes inside a turn tree (for river_mode 1 & 2).
    for (river_bet, label) in [
        ("20,40,60,90,130", "turn with 6-action river"),
        ("10,20,30,45,60,80,110,150,220", "turn with 10-action river"),
    ] {
        let mut c = config("Ks7h2dQh", TO_64, TO_96, "50", "");
        c.tree.effective_stack = 120.0;
        c.tree.max_raises = 1;
        c.tree.oop[2] = street(river_bet, "");
        c.tree.ip[2] = street("50", "");
        for mode in ALL_MODES {
            check_small(label, c.clone(), mode, 6, 4, |_| {});
        }
    }
    let mut forced = config("Ks7h2dQh", TO_96, TO_384, "50", "");
    forced.tree.oop = [street("", ""), street("", ""), street("", "")];
    for mode in ALL_MODES {
        check_small("forced check", forced.clone(), mode, 8, 4, |_| {});
    }
}

#[test]
fn raked_pots_prizes_and_iso() {
    for mode in ALL_MODES {
        let mut raked = config("Ks7h2dQh", TO_64, TO_128, "60", "100");
        (raked.tree.rake_pct, raked.tree.rake_cap) = (0.05, 3.0);
        check_small("rake", raked, mode, 10, 6, |_| {});

        let mut icm = config("Ks7h2dQh", TO_64, TO_128, "60", "100");
        icm.tree.icm = Some(PostflopIcm {
            before_hand: None,
            payouts: vec![50.0, 30.0, 20.0],
            behind: None,
            others: vec![600.0, 900.0],
            field_groups: vec![],
            bounties: None,
        });
        check_small("prizes", icm, mode, 10, 6, |_| {});
    }

    for (board, oop, ip) in [
        ("Ks7s2s", TO_52, TO_64),
        ("KsKd2d", TO_96, TO_52),
        ("7h7d7s", TO_64, TO_128),
    ] {
        for mode in ALL_MODES {
            let mut c = config(board, oop, ip, "60", "");
            c.tree.effective_stack = 60.0;
            check_small(board, c, mode, 4, 4, |s| assert!(s.use_isomorphism));
        }
    }
}

#[test]
fn locks_boundaries_and_zero_reach() {
    let line = |steps: &[usize]| -> Vec<PathStep> {
        steps
            .iter()
            .map(|&index| PathStep::Action { index })
            .collect()
    };
    for (raise, actions) in [("100", 3), ("30,50,80,120", 6)] {
        let mut c = config("Ks7h2dQh", TO_96, TO_128, "20", raise);
        c.tree.effective_stack = 600.0;
        c.tree.max_raises = 2;
        for mode in ALL_MODES {
            check_small(&format!("locked {actions}"), c.clone(), mode, 8, 6, |s| {
                for path in [line(&[0]), line(&[0, 1, 2])] {
                    let n = s.node_view(&path).unwrap().actions.len();
                    let freqs = vec![1.0 / n as f32; n];
                    s.lock_node(&path, LockMode::Range { freqs }, "even".into())
                        .unwrap();
                }
            });
        }
    }

    // Sub-warp (1 & 6 combos -> m_o == 0 / m_p == 0 on blocked rivers) and 31/32/33 boundaries.
    let r1 = "AhAd";
    let r6 = "88";
    let r31 = "AA,KK,QQ,JJ,TT,AJs,AhTh,AdTd,AcTc";
    let r32 = "AA,KK,QQ,JJ,TT,AJs,ATs";
    let r33 = "AA,KK,QQ,JJ,TT,AJs,ATs,Ah9h";
    for (label, oop, ip) in [
        ("m_o/m_p=0 blocked", r1, r6),
        ("single combo ip", r6, r1),
        ("nh=31 vs 32", r31, r32),
        ("nh=32 vs 33", r32, r33),
        ("nh=33 vs 6", r33, r6),
    ] {
        for mode in ALL_MODES {
            check_small(
                label,
                config("Ks7h2dQh", oop, ip, "25,50,75,100,150", "50,100"),
                mode,
                6,
                4,
                |_| {},
            );
        }
    }

    // Guaranteed zero-reach showdown branch (sums.seen == 0 in up_show).
    for mode in ALL_MODES {
        let c = config("Ks7h2dQh", TO_64, TO_96, "60", "100");
        check_small("zero-reach showdown", c, mode, 6, 4, |s| {
            s.lock_node(
                &[],
                LockMode::Range {
                    freqs: vec![0.0, 1.0],
                },
                "always bet".into(),
            )
            .unwrap();
        });
    }
}
