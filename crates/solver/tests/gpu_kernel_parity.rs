//! The kernels of gpu/kernels.cu against the processor: one round from the
//! same half-solved numbers, over every path through them that the spot
//! decides. That is the width of the ranges (narrow ranges with idle threads,
//! a thread taking its hands four at a time), the number of actions, rake and
//! prizes (ties pay), locks, and runouts folded together by suit.
//!
//! Needs a card, like tests/gpu.rs:
//!   cargo test --release --features gpu --test gpu_kernel_parity -- --test-threads=1

#![cfg(feature = "card")]

use std::sync::Arc;

use solver::{
    gpu::GpuSolver, icm::postflop::PostflopIcm, store::Store, tree::parse_sizes, LockMode,
    PathStep, Solver, Spot, SpotConfig, StreetSizing, TreeConfig,
};

// Ranges by how many of their hands are left on Ks7h2dQh (checked below).
const TO_52: &str = "JJ,TT,99,88,AJs,JTs,T9s,98s,87s";
const TO_64: &str = "JJ,TT,99,88,66,AJs,ATs,JTs,T9s,98s,87s,76s,65s";
const TO_96: &str = "JJ,TT,99,88,66,55,AJs,ATs,JTs,T9s,98s,87s,76s,65s,54s,AJo,ATo";
const TO_128: &str =
    "JJ,TT,99,88,66,55,44,33,AJs,ATs,A9s,A8s,JTs,T9s,98s,87s,76s,65s,54s,AJo,ATo,JTo";
const TO_384: &str = "22+,A2s+,K8s+,Q9s+,J9s+,T8s+,97s+,87s,76s,65s,54s,A9o+,KTo+,QTo+,JTo";
const TO_512: &str = "22+,A2s+,K2s+,Q5s+,J7s+,T7s+,97s+,86s+,75s+,65s,54s,A2o+,K8o+,Q9o+,J9o+,T9o";
const ALL: &str = "22+,A2s+,K2s+,Q2s+,J2s+,T2s+,92s+,82s+,72s+,62s+,52s+,42s+,32s,\
                   A2o+,K2o+,Q2o+,J2o+,T2o+,92o+,82o+,72o+,62o+,52o+,42o+,32o";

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

fn numbers(s: &Store) -> &[f32] {
    match s {
        Store::F32(b) => b.as_slice(),
        _ => panic!("these solves keep f32 numbers"),
    }
}

/// `rounds` rounds on the processor and one more on both sides. The new
/// regrets and strategy sums have to agree wherever the processor wrote any:
/// it skips what a reach of 0 cuts off, where the card only lets the old
/// numbers fade. A locked decision keeps its numbers. Then both measure the
/// accuracy of the same strategies.
fn agrees(name: &str, config: SpotConfig, rounds: u32, prepare: impl Fn(&mut Solver)) {
    let mut cpu = Solver::new(Arc::new(Spot::new(config).unwrap()));
    for _ in 0..rounds {
        cpu.iterate();
    }
    prepare(&mut cpu);
    let before = cpu.fork().unwrap();
    let mut host = cpu.fork().unwrap();
    let mut gpu = GpuSolver::new(&host).unwrap();
    cpu.iterate();
    gpu.iterate().unwrap();
    gpu.sync_to_cpu(&mut host).unwrap();

    let spot = cpu.spot.clone();
    let hands = [spot.hands[0].len(), spot.hands[1].len()];
    let chips = spot.tree.config.starting_pot + 2.0 * spot.tree.config.effective_stack;
    let mut worst = [0f64; 2]; // regrets, sums: the largest difference, as a share
    let mut compared = 0u64;
    for (i, node) in spot.tree.nodes.iter().enumerate() {
        if !node.has_data() {
            continue;
        }
        let locked = cpu.locks.contains_key(&(i as u32));
        let p = node.player as usize;
        let from = node.data_offset as usize;
        let rows = from..from + node.num_children as usize * hands[p];
        let range = |q: usize| spot.weights[q].iter().map(|&w| w as f64).sum::<f64>();
        // what one round can add at most: every chip against the whole range,
        // and the hand's own weight
        let whole = [chips * range(1 - p), 1.0];
        for (kind, arenas) in [
            [&before.regrets[p], &cpu.regrets[p], &host.regrets[p]],
            [&before.strat[p], &cpu.strat[p], &host.strat[p]],
        ]
        .into_iter()
        .enumerate()
        {
            let [old, new, card] = arenas.map(|a| &numbers(a)[rows.clone()]);
            assert!(!locked || old == card, "{name}: a locked decision learned");
            for i in 0..old.len() {
                assert!(
                    card[i].is_finite(),
                    "{name}: non-finite card value at {i}: {}",
                    card[i]
                );
                assert!(
                    new[i].is_finite(),
                    "{name}: non-finite processor value at {i}: {}",
                    new[i]
                );
                if new[i].to_bits() != old[i].to_bits() {
                    let off = (new[i] as f64 - card[i] as f64).abs() / whole[kind];
                    assert!(off.is_finite(), "{name}: non-finite diff at {i}");
                    worst[kind] = worst[kind].max(off);
                    compared += 1;
                }
            }
        }
    }
    let pot = spot.tree.config.starting_pot;
    let on_cpu = host.exploitability() / pot * 100.0;
    let on_card = gpu.exploitability(&host).unwrap() / pot * 100.0;
    assert!(
        on_cpu.is_finite() && on_card.is_finite(),
        "{name}: non-finite exploitability cpu={on_cpu} card={on_card}"
    );
    eprintln!(
        "{name}: {hands:?} hands, {} nodes, {compared} numbers, regrets {:.1e}, sums {:.1e} apart, accuracy {on_cpu:.5}% and {on_card:.5}% of the pot",
        spot.tree.nodes.len(), worst[0], worst[1]
    );
    assert!(compared > 0, "{name}: nothing was compared");
    assert!(worst[0] < 3e-6, "{name}: regrets are {:e} apart", worst[0]);
    assert!(
        worst[1] < 3e-6,
        "{name}: strategy sums are {:e} apart",
        worst[1]
    );
    assert!(
        (on_cpu - on_card).abs() < 1e-3,
        "{name}: the processor measures {on_cpu}% of the pot, the card {on_card}%"
    );
}

/// Few hands to every hand: 1 to 9 a thread, or whole warps with none.
#[test]
fn ranges_of_any_width() {
    let width = |range: &str| {
        let c = config("Ks7h2dQh", range, range, "60", "");
        Spot::new(c).unwrap().hands[0].len()
    };
    let widths = [TO_52, TO_64, TO_96, TO_128, TO_384, TO_512, ALL].map(width);
    assert!(
        widths[0] <= 52
            && (53..=64).contains(&widths[1])
            && (65..=96).contains(&widths[2])
            && (97..=128).contains(&widths[3])
            && (257..=384).contains(&widths[4])
            && (385..=512).contains(&widths[5])
            && widths[6] == 1128,
        "every case is there for its width, got {widths:?}"
    );
    for (oop, ip) in [
        (TO_52, TO_52),
        (TO_64, TO_52),
        (TO_52, TO_64),
        (TO_96, TO_64),
        (TO_64, TO_96),
        (TO_128, TO_96),
        (TO_384, TO_128),
        (TO_384, TO_384),
        (TO_512, TO_384),
        (TO_52, ALL),
        (ALL, TO_96),
        (ALL, ALL),
    ] {
        let c = config("Ks7h2dQh", oop, ip, "60", "100");
        agrees("width", c, 20, |_| {});
    }
}

/// Decisions with 2 to 4 actions, 5 to 8, and more than 8 have code of their
/// own; a decision with one action has none of the solver's numbers.
#[test]
fn menus_of_any_length() {
    for (bet, raise) in [
        ("50", ""),
        ("33,75", "60"),
        ("25,50,100", "50,100"),
        ("20,40,60,90,130", "50,80,120,200"),
        (
            "10,20,30,45,60,80,110,150,220",
            "40,60,80,100,130,160,200,300",
        ),
    ] {
        for (oop, ip) in [(TO_64, TO_96), (TO_384, TO_128)] {
            agrees(
                &format!("river, bets {bet}"),
                config("Ks7h2dQhTc", oop, ip, bet, raise),
                20,
                |_| {},
            );
        }
    }
    let mut forced = config("Ks7h2dQh", TO_96, TO_384, "50", "");
    forced.tree.oop = [street("", ""), street("", ""), street("", "")];
    agrees("the first player only checks", forced, 20, |_| {});
}

/// Ties pay something of their own with rake and with prizes.
#[test]
fn raked_pots_and_prizes() {
    for (oop, ip) in [(TO_52, TO_64), (TO_384, TO_128)] {
        let mut c = config("Ks7h2dQh", oop, ip, "60", "100");
        (c.tree.rake_pct, c.tree.rake_cap) = (0.05, 3.0);
        agrees("rake", c, 20, |_| {});
        let mut c = config("Ks7h2dQh", oop, ip, "60", "100");
        c.tree.icm = Some(PostflopIcm {
            before_hand: None,
            payouts: vec![50.0, 30.0, 20.0],
            behind: None,
            others: vec![600.0, 900.0],
            field_groups: vec![],
            bounties: None,
        });
        agrees("prizes", c, 20, |_| {});
    }
}

/// Flops whose runouts are solved once per suit pattern: the chance kernel
/// reads the others through its table of swapped hands.
#[test]
fn runouts_folded_by_suit() {
    for (board, oop, ip) in [
        ("Ks7s2s", TO_52, TO_64),
        ("KsKd2d", TO_96, TO_52),
        ("7h7d7s", TO_64, TO_128),
        ("Ks7s2d", TO_384, TO_128),
    ] {
        let mut c = config(board, oop, ip, "60", "");
        c.tree.effective_stack = 60.0;
        agrees(board, c, 8, |s| assert!(s.use_isomorphism));
    }
}

/// Locked decisions play their mix and learn nothing, whatever their menu, and
/// the decisions before them learn from what the mix is worth.
#[test]
fn locked_decisions() {
    let line = |steps: &[usize]| -> Vec<PathStep> {
        let step = |&index: &usize| PathStep::Action { index };
        steps.iter().map(step).collect()
    };
    for (raise, actions) in [
        ("100", 3),
        ("30,50,80,120", 6),
        ("20,30,40,50,60,70,80,90", 10),
    ] {
        let mut c = config("Ks7h2dQhTc", TO_96, TO_384, "20", raise);
        c.tree.effective_stack = 3000.0;
        c.tree.max_raises = 2; // (the longest menu would make millions of nodes)
        agrees(&format!("locked, {actions} actions"), c, 20, |s| {
            // after a check, and after a check, a bet and a raise
            for path in [line(&[0]), line(&[0, 1, 2])] {
                let n = s.node_view(&path).unwrap().actions.len();
                let freqs = vec![1.0 / n as f32; n];
                s.lock_node(&path, LockMode::Range { freqs }, "even".into())
                    .unwrap();
                assert!(path.len() == 1 || n == actions, "{n} actions");
            }
        });
    }
    let mut forced = config("Ks7h2dQh", TO_96, TO_384, "50", "");
    forced.tree.oop = [street("", ""), street("", ""), street("", "")];
    agrees("a locked check without a choice", forced, 20, |s| {
        s.lock_node(&[], LockMode::Range { freqs: vec![1.0] }, "check".into())
            .unwrap()
    });
}

/// Narrow and edge-case boundaries: 1..=8 combos (sub-warp, including
/// `m_o == 0` / `m_p == 0` rivers where a dealt card blocks a whole range),
/// 31/32/33-combo warp boundaries with 5..=8 action menus, and guaranteed
/// zero-reach showdowns (`sums.seen == 0`).
#[test]
fn narrow_and_edge_boundaries() {
    let width = |range: &str| {
        let c = config("Ks7h2dQh", range, "22+", "60", "");
        Spot::new(c).unwrap().hands[0].len()
    };
    let r1 = "AhAd";
    let r6 = "88";
    let r31 = "AA,KK,QQ,JJ,TT,AJs,AhTh,AdTd,AcTc";
    let r32 = "AA,KK,QQ,JJ,TT,AJs,ATs";
    let r33 = "AA,KK,QQ,JJ,TT,AJs,ATs,Ah9h";
    assert_eq!(width(r1), 1);
    assert_eq!(width(r6), 6);
    assert_eq!(width(r31), 31);
    assert_eq!(width(r32), 32);
    assert_eq!(width(r33), 33);

    // 1-combo vs 6-combo on a turn: Ah and Ad rivers leave m_o == 0 or m_p == 0.
    // Also exercises nh <= 8 across 2..=4 and 5..=8 action menus (sh_cslot barrier).
    agrees(
        "single combo river block (m_o=0 / m_p=0)",
        config("Ks7h2dQh", r1, r6, "25,50,75,100,150", "50,100"),
        10,
        |_| {},
    );
    agrees(
        "single combo opponent",
        config("Ks7h2dQh", r6, r1, "25,50,75,100,150", "50,100"),
        10,
        |_| {},
    );
    for (label, oop, ip) in [
        ("nh=31 vs 32", r31, r32),
        ("nh=32 vs 33", r32, r33),
        ("nh=33 vs 6", r33, r6),
    ] {
        agrees(
            label,
            config("Ks7h2dQh", oop, ip, "20,40,60,90,130", "50,100"),
            12,
            |_| {},
        );
    }

    // Guaranteed zero-reach branch into showdown (sums.seen == 0 in up_show):
    // lock root OOP to 100% bet so the check branch reaches showdown with 0 reach.
    let c = config("Ks7h2dQhTc", TO_64, TO_96, "60", "100");
    agrees("zero-reach showdown branch", c, 10, |s| {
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
