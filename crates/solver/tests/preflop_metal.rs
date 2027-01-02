//! The Metal engine of the Preflop Lab against the CPU's, over small games of
//! every kind it takes. Needs a Mac with Apple silicon:
//!
//!     cargo test --release -p solver --features metal --test preflop_metal
#![cfg(all(feature = "metal", target_os = "macos"))]

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
    time::{Duration, Instant},
};

use serde_json::{json, Value};
use solver::{
    metal::preflop::{self, MetalPreflop},
    preflop::{
        equity::{EquityTable, NUM_CLASSES},
        estimate_tree,
        rnr::PfTrustReadout,
        BucketPolicy, PreflopSolver, SeatProfile, BUCKET_VS_RAISE, NUM_BUCKETS,
    },
};

fn table() -> Arc<EquityTable> {
    static TABLE: OnceLock<Arc<EquityTable>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../cache/preflop_eq169.bin");
            let bytes = std::fs::read(path).unwrap();
            let samples = u32::from_le_bytes(bytes[..4].try_into().unwrap());
            Arc::new(EquityTable::load_or_build(path, samples))
        })
        .clone()
}

/// Two seats, 25 bb, with whatever `changes` says.
fn game(changes: Value) -> PreflopSolver {
    let mut config = json!({
        "positions": ["SB", "BB"], "stack": 25.0, "posts": [0.5, 1.0], "limp": true,
        "open_raises": [2.0, 2.5], "raise_mults": [3.0], "max_raises": 3, "add_allin": true,
        "allin_threshold": 0.85, "rake_pct": 5.0, "rake_cap": 1.0, "realization": "raw",
    });
    for (key, value) in changes.as_object().unwrap() {
        config[key] = value.clone();
    }
    PreflopSolver::new(serde_json::from_value(config).unwrap(), table()).unwrap()
}

/// `changes` for `n` seats and a tree of an open and its answers.
fn seats(n: usize, changes: Value) -> Value {
    let mut posts = vec![0.0; n];
    posts[n - 2..].copy_from_slice(&[0.5, 1.0]);
    let mut config = json!({
        "positions": (0..n).map(|i| format!("P{i}")).collect::<Vec<_>>(), "posts": posts,
        "open_raises": [2.5], "max_raises": 2, "add_allin": false,
    });
    for (key, value) in changes.as_object().unwrap() {
        config[key] = value.clone();
    }
    config
}

/// The leaf nets' corrections from the first round on. The heads-up net then
/// runs every three rounds, the three-player net at round 50 as always.
fn with_nets(mut s: PreflopSolver) -> PreflopSolver {
    s.set_leaf_schedule(3, None);
    s.refresh_leaf_values().unwrap();
    if s.leaf3_terminals().is_some_and(|n| n > 0) {
        let read = s.refresh_leaf3_values().unwrap();
        assert!(read.priced > 0 && read.max_abs > 0.01);
    }
    s
}

fn worst(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).fold(0.0, |worst: f32, (x, y)| {
        // (max() would pass over a NaN)
        assert!(x.is_finite() && y.is_finite());
        worst.max((x - y).abs())
    })
}

fn far(a: &[f64], b: &[f64]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).fold(0.0, |worst: f64, (x, y)| {
        assert!(x.is_finite() && y.is_finite());
        worst.max((x - y).abs())
    })
}

/// The same game on both engines, from strategies the CPU has begun. One round
/// must agree to float noise (1.2e-5 at most where this was written). After
/// that hands close to indifferent drift apart, as between any two orders of
/// adding up; what is decided, the gaps and the values must stay.
fn same_solve(build: impl Fn() -> PreflopSolver, rounds: u32) {
    let (mut cpu, mut gs) = (build(), build());
    for _ in 0..6 {
        cpu.iterate();
        gs.iterate();
    }
    assert!(cpu.arena_snapshot() == gs.arena_snapshot());
    let start = cpu.iteration;
    let mut gpu = MetalPreflop::new(&gs).unwrap();
    for round in 1..=rounds {
        cpu.iterate();
        assert!(gpu.iterate(&mut gs, None).unwrap());
        if ![1, 5, 20, rounds].contains(&round) {
            continue;
        }
        gpu.sync_to_cpu(&mut gs).unwrap();
        let at = start + round;
        assert_eq!((cpu.iteration, gs.iteration), (at, at));
        same_check(&mut gpu, &gs);
        let ((r0, s0), (r1, s1)) = (cpu.arena_snapshot(), gs.arena_snapshot());
        let (r, s) = (worst(&r0, &r1), worst(&s0, &s1));
        println!("  round {round}: regrets differ by {r:.1e}, sums by {s:.1e}");
        let l = worst(&learners(&cpu), &learners(&gs));
        match round {
            1 => assert!(r < 5e-5 && s < 1e-6 && l < 1e-4, "learners by {l}"),
            5 => assert!(r < 1e-3 && s < 1e-3 && l < 1e-3, "learners by {l}"),
            20 => same_decisions(&cpu, &gs),
            _ => {}
        }
    }
    let ((g0, e0), (g1, e1)) = (cpu.gaps_and_evs(), gs.gaps_and_evs());
    let (g, e) = (far(&g0, &g1), far(&e0, &e1));
    println!("  gaps differ by {g:.1e} bb, values by {e:.1e}");
    assert!(g < 5e-3, "gaps {g0:?} on the CPU, {g1:?}");
    assert!(e < 5e-3, "values {e0:?} on the CPU, {e1:?}");
    if let (Ok(a), Ok(b)) = (cpu.trust_readout(), gs.trust_readout()) {
        let t = far(&readout(a), &readout(b));
        println!("  HERO's values under the dial by {t:.1e}");
        assert!(t < 5e-3);
    }
}

/// The accuracy check on the GPU, against the CPU's of the same strategies.
fn same_check(gpu: &mut MetalPreflop, s: &PreflopSolver) {
    let ((g0, e0), (g1, e1)) = (s.gaps_and_evs(), gpu.gaps_and_evs().unwrap());
    assert!(far(&g0, &g1) < 1e-4, "gaps {g0:?} on the CPU, {g1:?}");
    assert!(far(&e0, &e1) < 1e-4, "values {e0:?} on the CPU, {e1:?}");
    let (a, b) = (s.trust_readout().ok(), gpu.trust_readout());
    assert_eq!(a.is_some(), b.is_some());
    if let (Some(a), Some(b)) = (a, b) {
        let (a, b) = (readout(a), readout(b.unwrap()));
        assert!(far(&a, &b) < 1e-4, "HERO makes {a:?} on the CPU, {b:?}");
    }
}

fn readout(r: PfTrustReadout) -> [f64; 3] {
    let others = [r.hero_ev_vs_mixture, r.hero_ev_vs_adapting];
    [r.hero_ev_vs_read, others[0], others[1]]
}

/// What the learners under the trust dial play, if there are any.
fn learners(s: &PreflopSolver) -> Vec<f32> {
    let nodes = (0..s.nodes.len()).filter(|&i| s.nodes[i].kind == 0);
    nodes.flat_map(|i| s.free_strategy(i)).flatten().collect()
}

fn same_decisions(a: &PreflopSolver, b: &PreflopSolver) {
    let (mut decided, mut clash) = (0, 0);
    for node in (0..a.nodes.len()).filter(|&i| a.nodes[i].kind == 0) {
        for (x, y) in a
            .average_strategy(node)
            .iter()
            .zip(b.average_strategy(node))
        {
            if !(0.1..=0.9).contains(x) {
                decided += 1;
                clash += ((x - y).abs() > 0.1) as usize;
            }
        }
    }
    assert!(decided > 500, "only {decided} decided entries");
    assert!(
        clash * 500 <= decided,
        "{clash} of {decided} decisions differ"
    );
}

#[test]
fn two_seats_under_every_realization() {
    for realization in ["raw", "static", "balanced", "calibrated", "leafnet"] {
        for blockers in [false, true] {
            println!("{realization}, blockers {blockers}");
            let build = || {
                let s = game(json!({"realization": realization, "card_removal": blockers}));
                assert!(s.realization_note.is_empty(), "{}", s.realization_note);
                s
            };
            same_solve(build, 200);
        }
    }
}

#[test]
fn dead_money_rake_and_straddles() {
    let kinds = [
        json!({"ante": 0.5, "no_flop_no_drop": false}),
        json!({"bb_ante": 1.0, "no_flop_no_drop": false, "card_removal": true}),
        json!({"splash": 5.0, "no_flop_no_drop": false, "realization": "static"}),
        json!({"rake_threebet": true, "rake_cap": 0.0, "stack": 40.0}),
        json!({"posts": [2.0, 0.5, 1.0], "utg_straddle": true, "open_raises": [4.0]}),
        json!({"positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 2.0, 0.5, 1.0],
            "straddle": {"seats": [1], "utg_first": true}, "open_raises": [4.0], "max_raises": 1}),
    ];
    for kind in kinds {
        println!("{kind}");
        same_solve(|| game(seats(3, kind.clone())), 60);
    }
}

/// Seats that may not limp or cold call have raise-or-fold decisions among ones
/// with a call: only the tree changes, and the GPU must follow it.
#[test]
fn calls_off_by_seat() {
    let kind = json!({"no_limp_seats": [0], "no_cold_call_seats": [1], "add_allin": true});
    let calls = |changes: &Value, line: &[usize]| {
        let s = game(seats(3, changes.clone()));
        let (node, _) = s.walk(line).unwrap();
        s.nodes[node].actions.iter().any(|a| a.kind == "call")
    };
    // the first seat's limp and the second one's call of its raise
    assert!(!calls(&kind, &[]) && !calls(&kind, &[1]));
    assert!(calls(&json!({}), &[]) && calls(&json!({}), &[2]));
    same_solve(|| game(seats(3, kind.clone())), 60);
}

/// Everything the Lab turns on for a new cash game.
#[test]
fn leaf_nets_and_blockers() {
    let build = || {
        let s = game(seats(
            3,
            json!({"stack": 100.0, "realization": "leafnet", "leaf_net": "v4",
                "leaf_net_3p": "v1", "card_removal": true, "folded_cards": true,
                "caller_extra": 1.0, "raise_mults_oop": [4.0], "rake_pct": 4.5, "rake_cap": 8.0}),
        ));
        assert!(s.leaf3_terminals().unwrap() > 0);
        with_nets(s)
    };
    same_solve(build, 60);
    // an accuracy check at the net's output for the strategies as they are
    let mut s = build();
    let mut gpu = MetalPreflop::new(&s).unwrap();
    for _ in 0..10 {
        gpu.iterate(&mut s, None).unwrap();
    }
    gpu.sync_to_cpu(&mut s).unwrap();
    s.leaf_measure_begin();
    gpu.upload_leaf_corr(&s).unwrap();
    same_check(&mut gpu, &s);
    s.leaf_measure_end();
    gpu.upload_leaf_corr(&s).unwrap();
    same_check(&mut gpu, &s);
}

/// Up to nine players in one pot.
#[test]
fn pots_of_many() {
    // six seats that may limp, and nine that jam or fold
    same_solve(
        || game(seats(6, json!({"max_raises": 1, "stack": 12.0}))),
        5,
    );
    let nine = json!({"stack": 6.0, "limp": false, "open_raises": [], "max_raises": 1,
        "add_allin": true, "card_removal": true, "folded_cards": true, "ante": 0.2});
    let s = game(seats(9, nine.clone()));
    assert!(s
        .nodes
        .iter()
        .any(|n| n.kind == 2 && n.live.count_ones() == 9));
    same_solve(|| game(seats(9, nine.clone())), 5);
}

/// What the first seat's regrets say after round `round` on so many of the sample
/// deals, in a game nobody has played yet.
fn first_lesson(build: &dyn Fn() -> PreflopSolver, samples: u32, round: u32) -> Vec<f32> {
    let mut s = build();
    let mut gpu = MetalPreflop::new(&s).unwrap();
    gpu.learn_on(samples).unwrap();
    let mut at = round;
    assert!(gpu.try_iterate(&mut at, None).unwrap());
    gpu.sync_to_cpu(&mut s).unwrap();
    let regrets = s.arena_snapshot().0;
    // (without what the end of the round took off them)
    let t = (at as f64).powf(1.5);
    let left = [0.5, (t / (t + 1.0)) as f32];
    let own = s.nodes.iter().filter(|n| n.kind == 0 && n.actor == 0);
    own.flat_map(|n| &regrets[n.data_off..][..n.actions.len() * NUM_CLASSES])
        .map(|r| r / left[(*r > 0.0) as usize])
        .collect()
}

/// A round on a share of the sample deals learns from that round's window and
/// from nothing else, in every kind of pot they price: what it teaches the first
/// seat, over all the windows, comes to what a round on every deal does.
#[test]
fn a_share_of_the_samples() {
    let stacks = json!({"stack": 25.0, "stacks": [25.0, 6.0, 14.0], "add_allin": true});
    let mut prizes = stacks.clone();
    prizes["rake_pct"] = json!(0.0);
    prizes["icm"] = json!({"payouts": [50.0, 30.0, 20.0]});
    let six = json!({"max_raises": 1, "stack": 12.0, "card_removal": true});
    type Game<'a> = (&'a str, &'a dyn Fn() -> PreflopSolver, u32);
    let games: [Game; 4] = [
        ("six seats", &|| game(seats(6, six.clone())), 64),
        ("side pots", &|| game(seats(3, stacks.clone())), 32),
        ("payouts", &|| game(seats(3, prizes.clone())), 256),
        ("a dial", &|| dialed(&stacks, 0.4), 128),
    ];
    for (name, build, samples) in games {
        let every = first_lesson(build, 1024, 0);
        let windows = 1024 / samples;
        let (mut mean, mut apart) = (vec![0.0; every.len()], f32::MAX);
        for round in 0..windows {
            let some = first_lesson(build, samples, round);
            apart = apart.min(worst(&some, &every));
            for (mean, x) in mean.iter_mut().zip(some) {
                *mean += x / windows as f32;
            }
        }
        let off = worst(&mean, &every);
        println!("{name}, {samples} samples: a round {apart:.1e} bb off, all of them {off:.1e}");
        assert!(apart > 1e-3 && off < 1e-5);
    }
}

/// An accuracy check reads every deal, whatever the rounds do, and back on all of
/// them a round is what it is without a share.
#[test]
fn a_share_is_taken_and_given_back() {
    let build = || game(seats(4, json!({"stack": 20.0})));
    let (mut cpu, mut gs) = (build(), build());
    let mut gpu = MetalPreflop::new(&gs).unwrap();
    assert_eq!(gpu.learning_samples(), 1024);
    for samples in [64, 256, 32] {
        gpu.learn_on(samples).unwrap();
        for _ in 0..3 {
            gpu.iterate(&mut gs, None).unwrap();
        }
        same_check_of(&mut gpu, &mut gs);
        gpu.sync_to_cpu(&mut cpu).unwrap();
        cpu.iteration = gs.iteration;
        gpu.learn_on(1024).unwrap();
        cpu.iterate();
        gpu.iterate(&mut gs, None).unwrap();
        gpu.sync_to_cpu(&mut gs).unwrap();
        let ((r0, s0), (r1, s1)) = (cpu.arena_snapshot(), gs.arena_snapshot());
        let (r, s) = (worst(&r0, &r1), worst(&s0, &s1));
        println!("after {samples} samples: regrets differ by {r:.1e}, sums by {s:.1e}");
        assert!(r < 5e-5 && s < 1e-5);
    }
    gpu.learn_on(32).unwrap();
    for samples in [0, 48, 1056, 992] {
        gpu.learn_on(samples).unwrap_err();
    }
    assert_eq!(gpu.learning_samples(), 32);
}

fn same_check_of(gpu: &mut MetalPreflop, s: &mut PreflopSolver) {
    gpu.sync_to_cpu(s).unwrap();
    same_check(gpu, s);
}

#[test]
fn side_pots_and_old_saves() {
    let three = json!({"stack": 40.0, "stacks": [40.0, 3.0, 40.0], "max_raises": 3,
        "add_allin": true});
    let four = json!({"stack": 40.0, "stacks": [40.0, 8.0, 20.0, 40.0], "max_raises": 1,
        "add_allin": true, "limp": false, "card_removal": true});
    for (n, kind) in [(3, three), (4, four)] {
        for model in ["coupled_deck_v1", "legacy_product"] {
            println!("{n} seats, {model}");
            let build = || {
                let mut s = game(seats(n, kind.clone()));
                assert!(s.nodes.iter().any(|n| !n.side_pots.is_empty()));
                s.set_multiway_equity_model(model).unwrap();
                s
            };
            same_solve(build, 40);
        }
    }
}

/// Tournaments: side pots, players at other tables, seats that watch two others
/// all in, split pots, which send nobody out and pay no bounty (one prize for
/// the winner has nothing to count there), and the payout net.
#[test]
fn payouts_and_bounties() {
    let money = |mut game: Value, icm: Value| {
        game["icm"] = icm;
        game["rake_pct"] = json!(0.0);
        game["add_allin"] = json!(true);
        game
    };
    let three = json!({"stack": 25.0, "stacks": [25.0, 4.0, 18.0], "ante": 0.125,
        "max_raises": 3});
    let four = json!({"stack": 30.0, "stacks": [30.0, 8.0, 15.0, 22.0], "max_raises": 1});
    let five = json!({"stack": 20.0, "ante": 0.125, "open_raises": [2.0], "raise_mults": [2.5],
        "max_raises": 1, "realization": "balanced"});
    let prizes = [40.0, 25.0, 15.0, 10.0, 10.0];
    let games = [
        (
            3,
            money(three.clone(), json!({"payouts": [50.0, 30.0, 20.0]})),
        ),
        (3, money(three, json!({"payouts": [100.0]}))),
        (
            4,
            money(four.clone(), json!({"payouts": prizes, "field": [12.0]})),
        ),
        (
            4,
            money(
                four,
                json!({"payouts": prizes, "field": [12.0], "bounties":
                    {"seats": [30.0, 12.0, 8.0, 20.0], "elsewhere": 10.0, "paid": 0.5}}),
            ),
        ),
        (
            5,
            money(
                five,
                json!({"payouts": prizes, "stack_off": 1.0, "bounties":
                    {"seats": [9.0, 7.0, 25.0, 3.0, 16.0], "elsewhere": 0.0, "paid": 0.5}}),
            ),
        ),
    ];
    for (n, kind) in games {
        for (blockers, folded_cards, model) in [
            (true, true, "coupled_deck_v1"),
            (true, false, "coupled_deck_v1"),
            (false, false, "coupled_deck_v1"),
            (false, false, "legacy_product"),
        ] {
            println!("{n} seats, blockers {blockers}, folded cards {folded_cards}, {model}");
            let mut kind = kind.clone();
            kind["card_removal"] = json!(blockers);
            kind["folded_cards"] = json!(folded_cards);
            let build = || {
                let mut s = game(seats(n, kind.clone()));
                s.set_multiway_equity_model(model).unwrap();
                s
            };
            same_solve(build, 25);
        }
    }
}

/// Cash games with a side game on top, with rake: what winning a pot is worth
/// depends on who wins it, for a seat that folded too, and a split pays nobody.
/// The nets' corrections and the calibrated shares are of the pot before rake.
#[test]
fn side_games() {
    let stand_up = json!({"kind": "stand_up", "amount": 3.0, "standing": [true, false, true]});
    let squid = json!({"kind": "squid", "amount": 1.5, "held": [0, 2, 0, 1],
        "raised_from": 3, "raised_amount": 2.5, "pots_left": 5});
    let last_two = json!({"kind": "squid", "amount": 6.0, "held": [0, 0]});
    let prize = json!({"kind": "seat_prize", "amount": 8.0, "seat": 3});
    let raked = json!({"stack": 25.0, "rake_pct": 5.0, "rake_cap": 2.0, "no_flop_no_drop": false,
        "add_allin": true});
    let with = |changes: Value, side_game: &Value| {
        let mut game = raked.clone();
        for (key, value) in changes.as_object().unwrap() {
            game[key] = value.clone();
        }
        game["side_game"] = side_game.clone();
        game
    };
    let nets = json!({"stack": 40.0, "realization": "leafnet", "leaf_net": "v4",
        "leaf_net_3p": "v1"});
    let games = [
        with(json!({}), &last_two),
        with(json!({"realization": "calibrated"}), &last_two),
        with(
            json!({"realization": "leafnet", "leaf_net": "v4"}),
            &last_two,
        ),
        seats(3, with(json!({"max_raises": 3}), &stand_up)),
        seats(3, with(json!({"realization": "calibrated"}), &stand_up)),
        seats(
            3,
            with(
                json!({"stacks": [25.0, 4.0, 18.0], "ante": 0.125}),
                &stand_up,
            ),
        ),
        seats(3, with(nets.clone(), &stand_up)),
        seats(
            4,
            with(
                json!({"stack": 30.0, "stacks": [30.0, 8.0, 15.0, 22.0], "max_raises": 1}),
                &squid,
            ),
        ),
        seats(4, with(nets, &squid)),
        seats(
            5,
            with(
                json!({"realization": "balanced", "bb_ante": 1.0, "max_raises": 1}),
                &prize,
            ),
        ),
    ];
    for kind in games {
        same_with_a_side_game(kind, 0.01);
    }
}

/// The same solve with blockers, folded cards too or not, and without, and by the
/// older way to price a pot of three, of a side game that makes a difference of
/// `least` bb to somebody.
fn same_with_a_side_game(kind: Value, least: f64) {
    for (blockers, folded_cards, model) in [
        (true, true, "coupled_deck_v1"),
        (true, false, "coupled_deck_v1"),
        (false, false, "coupled_deck_v1"),
        (false, false, "legacy_product"),
    ] {
        let mut kind = kind.clone();
        kind["card_removal"] = json!(blockers);
        kind["folded_cards"] = json!(folded_cards);
        if kind.get("leaf_net_3p").is_some() && model == "legacy_product" {
            continue; // (the three-player net has no such games)
        }
        println!("{kind}, {model}");
        let build = || {
            let mut s = game(kind.clone());
            assert!(s.realization_note.is_empty(), "{}", s.realization_note);
            s.set_multiway_equity_model(model).unwrap();
            match kind["realization"] == "leafnet" {
                true => with_nets(s),
                false => s,
            }
        };
        same_solve(build, 25);
        let mut without = kind.clone();
        without.as_object_mut().unwrap().remove("side_game");
        let evs = |kind: &Value| {
            let mut s = game(kind.clone());
            (0..6).for_each(|_| s.iterate());
            MetalPreflop::new(&s).unwrap().gaps_and_evs().unwrap().1
        };
        let counts = far(&evs(&kind), &evs(&without));
        println!("  the side game counts for {counts:.1e} bb");
        assert!(counts > least);
    }
}

fn prize_for_seven_deuce(amount: f64, suited: bool, everyone: bool) -> Value {
    json!({"kind": "seven_deuce", "amount": amount, "suited": suited, "everyone": everyone})
}

/// Who wins with 7-2 is paid by everyone dealt in, or only by those who did not
/// fold: at flops with chips behind, by the nets' answers and without, all in,
/// with side pots and in pots of many.
#[test]
fn seven_deuce() {
    let with = |n: usize, changes: Value, prize: (f64, bool, bool)| {
        let mut kind = seats(n, changes);
        kind["side_game"] = prize_for_seven_deuce(prize.0, prize.1, prize.2);
        kind
    };
    let nets = json!({"stack": 40.0, "realization": "leafnet", "leaf_net": "v4",
        "leaf_net_3p": "v1"});
    let two_nets = json!({"stack": 40.0, "realization": "leafnet", "leaf_net": "v4",
        "max_raises": 3, "no_flop_no_drop": false});
    let games = [
        with(
            2,
            json!({"max_raises": 3, "add_allin": true}),
            (5.0, true, true),
        ),
        with(2, json!({"realization": "calibrated"}), (20.0, false, true)),
        with(2, two_nets, (5.0, true, false)),
        with(
            3,
            json!({"stacks": [25.0, 4.0, 18.0], "ante": 0.125, "add_allin": true}),
            (5.0, false, true),
        ),
        with(3, nets.clone(), (3.0, true, true)),
        with(
            4,
            json!({"stack": 30.0, "stacks": [30.0, 8.0, 15.0, 22.0], "max_raises": 1,
                "add_allin": true}),
            (8.0, true, false),
        ),
        with(4, nets, (5.0, true, true)),
        with(
            5,
            json!({"realization": "balanced", "bb_ante": 1.0, "max_raises": 1}),
            (20.0, false, false),
        ),
    ];
    for kind in games {
        // (7-2 is rare, and who pays for it today wins with it tomorrow)
        same_with_a_side_game(kind, 5e-3);
    }
    // nine who jam or fold
    let nine = json!({"stack": 6.0, "limp": false, "open_raises": [], "max_raises": 1,
        "add_allin": true, "card_removal": true, "folded_cards": true, "ante": 0.2});
    same_solve(|| game(with(9, nine.clone(), (2.0, true, true))), 5);
}

/// What the Lab turns on for a new tournament, and what it had before 1.106.0,
/// which a saved game keeps.
#[test]
fn a_tournament_with_its_nets() {
    let old = json!({"stack": 30.0, "stacks": [30.0, 12.0, 30.0], "bb_ante": 1.0, "rake_pct": 0.0,
        "add_allin": true, "max_raises": 3, "card_removal": true, "realization": "leafnet",
        "leaf_net": "v4", "leaf_net_icm": "v1",
        "icm": {"payouts": [50.0, 30.0, 20.0], "field": [25.0, 25.0],
            "bounties": {"seats": [10.0, 5.0, 20.0], "elsewhere": 5.0, "paid": 0.5}}});
    let mut new = old.clone();
    new["folded_cards"] = json!(true);
    new["leaf_net_3p"] = json!("v1");
    new["icm"]["stack_off_3p"] = json!(0.2);
    for kind in [new, old] {
        println!("{kind}");
        let build = || {
            let s = game(seats(3, kind.clone()));
            assert!(s.realization_note.is_empty(), "{}", s.realization_note);
            with_nets(s)
        };
        same_solve(build, 60);
    }
}

/// What the three-player net adds is a share of the pot. With payouts that is
/// worth its part of the prizes, not its chips.
#[test]
fn the_three_player_net_with_payouts() {
    for (n, blockers, rate) in [
        (3, false, None),
        (3, false, Some(0.2)),
        (3, true, None),
        (3, true, Some(0.2)),
        (4, false, None),
        (4, false, Some(0.2)),
        (4, true, None),
        (4, true, Some(0.2)),
    ] {
        println!("{n} seats, blockers {blockers}, stack-off rate {rate:?}");
        let build = |net: Option<&str>| {
            let mut icm = json!({"payouts": [70.0, 20.0, 10.0], "field": [40.0]});
            if let Some(rate) = rate {
                icm["stack_off_3p"] = json!(rate);
            }
            with_nets(game(seats(
                n,
                json!({"stack": 30.0, "rake_pct": 0.0, "realization": "leafnet",
                    "leaf_net": "v4", "leaf_net_3p": net, "card_removal": blockers, "icm": icm}),
            )))
        };
        assert!(build(Some("v1")).leaf3_terminals().unwrap() > 0);
        same_solve(|| build(Some("v1")), 50);
        // it moves the values by many times what the engines may differ by
        let values = |net| {
            let mut s = build(net);
            (0..6).for_each(|_| s.iterate());
            s.gaps_and_evs().1
        };
        let moved = far(&values(Some("v1")), &values(None));
        println!("  the net moves the values by {moved:.1e} bb");
        assert!(moved > 5e-3, "{moved}");
    }
}

/// Three players by the table that deals all their hands from one deck.
#[test]
fn three_players_exactly() {
    let all_in = json!({"stack": 40.0, "stacks": [40.0, 8.0, 20.0, 40.0], "add_allin": true});
    let mut nets = all_in.clone();
    for (key, value) in [
        ("realization", "leafnet"),
        ("leaf_net", "v4"),
        ("leaf_net_3p", "v1"),
    ] {
        nets[key] = json!(value);
    }
    nets["card_removal"] = json!(true);
    nets["folded_cards"] = json!(true);
    let mut payouts = all_in.clone();
    payouts["rake_pct"] = json!(0.0);
    payouts["icm"] = json!({"payouts": [50.0, 30.0, 20.0]});
    let mut side_game = all_in.clone();
    side_game["no_flop_no_drop"] = json!(false);
    side_game["side_game"] = json!({"kind": "squid", "amount": 2.0, "held": [0, 1, 0, 0]});
    let mut sevens = nets.clone();
    sevens["side_game"] = prize_for_seven_deuce(5.0, true, true);
    let games = [
        seats(3, json!({"stack": 20.0})),
        seats(
            3,
            json!({"stack": 40.0, "stacks": [40.0, 3.0, 40.0], "add_allin": true, "max_raises": 3}),
        ),
        seats(4, all_in),
        seats(4, nets),
        seats(4, payouts),
        seats(4, side_game),
        seats(4, sevens),
    ];
    for kind in games {
        println!("{kind}");
        let build = || {
            let mut s = game(kind.clone());
            s.set_multiway_equity_model("three_way_table_v1").unwrap();
            s
        };
        same_solve(build, 60);
        // (the size said has the table in it)
        let s = build();
        let said = preflop::need_of(&s.cfg, &estimate_tree(&s.cfg).unwrap());
        let taken = MetalPreflop::new(&s).unwrap().bytes();
        close(said + preflop::policy_bytes(&s), taken);
    }
}

/// Against two players who call with one kind of hand each: many of the seat's
/// cannot be dealt beside theirs (none with an ace beside aces twice), or
/// hardly, where they have a few of all others too.
#[test]
fn three_players_of_whom_two_have_one_hand() {
    const ACES: usize = NUM_CLASSES - 1;
    const KINGS: usize = ACES - 14;
    const ACE_KING: [usize; 2] = [12 * 13 + 11, 11 * 13 + 12]; // suited, offsuit
    let kind = json!({"stack": 20.0, "add_allin": true});
    let hands = [
        [ACES, ACES],
        [KINGS, ACES],
        [ACE_KING[0], ACES],
        [ACE_KING[1], ACE_KING[0]],
        [0, KINGS],
    ];
    for (hands, others) in hands.iter().flat_map(|h| [(h, 0.0), (h, 1e-3)]) {
        println!("{hands:?}, and {others} of the others");
        let only = |hand: usize| {
            let mut calls = policy(others, 0.0);
            calls.call[hand] = 1.0;
            Some(model(vec![Some(calls); NUM_BUCKETS]))
        };
        let build = || {
            let mut s = game(seats(3, kind.clone()));
            s.set_multiway_equity_model("three_way_table_v1").unwrap();
            s.set_table(vec![false; 3], vec![None, only(hands[0]), only(hands[1])])
                .unwrap();
            s
        };
        same_solve(build, 20);
    }
}

fn policy(call: f32, raise: f32) -> BucketPolicy {
    BucketPolicy {
        raise_multiples: Vec::new(),
        raise_sizes: Vec::new(),
        call: vec![call; NUM_CLASSES],
        raise: vec![raise; NUM_CLASSES],
        jam: vec![0.0; NUM_CLASSES],
        raise_size: "max".into(),
    }
}

fn model(buckets: Vec<Option<BucketPolicy>>) -> SeatProfile {
    SeatProfile {
        name: "a model".into(),
        buckets,
        vs_raise_bands: None,
        postflop: None,
        limp_defense: None,
        response: None,
    }
}

#[test]
fn frozen_seats_models_locks_and_hero() {
    let solved = || {
        let mut s = game(seats(3, json!({"card_removal": true, "stack": 20.0})));
        for _ in 0..12 {
            s.iterate();
        }
        s
    };
    // a seat that plays its averages: its sums stay as they are
    let frozen = || {
        let mut s = solved();
        s.set_table(vec![false, true, false], vec![None; 3])
            .unwrap();
        s
    };
    same_solve(frozen, 60);
    // a model for some spots of a seat, and a locked spot of another
    let ruled = || {
        let mut s = solved();
        s.lock_point(&[], None).unwrap();
        let mut buckets = vec![None; NUM_BUCKETS];
        buckets[BUCKET_VS_RAISE as usize] = Some(policy(0.5, 0.1));
        s.set_table(vec![false; 3], vec![None, None, Some(model(buckets))])
            .unwrap();
        assert!(s.has_overrides());
        s
    };
    same_solve(ruled, 60);
    // HERO against two players who do not learn
    let hero = || {
        let mut s = solved();
        let everywhere = model(vec![Some(policy(0.3, 0.2)); NUM_BUCKETS]);
        s.set_table(vec![false, true, false], vec![None, None, Some(everywhere)])
            .unwrap();
        s.set_hero(Some(0)).unwrap();
        s
    };
    same_solve(hero, 60);
}

/// Three seats after some rounds: HERO against two players who are what their
/// models say only so often, and a locked spot.
fn dialed(kind: &Value, trust: f32) -> PreflopSolver {
    let mut s = game(seats(3, kind.clone()));
    s.set_leaf_schedule(3, None);
    for _ in 0..12 {
        s.iterate();
    }
    let everywhere = |call, raise| Some(model(vec![Some(policy(call, raise)); NUM_BUCKETS]));
    let models = vec![None, everywhere(0.3, 0.2), everywhere(0.6, 0.0)];
    s.set_table(vec![false; 3], models).unwrap();
    s.lock_point(&[0], None).unwrap();
    s.set_hero(Some(0)).unwrap();
    s.set_trust(Some(trust)).unwrap();
    s
}

#[test]
fn a_dial_for_trust_in_the_models() {
    let games = [
        json!({"card_removal": true, "folded_cards": true, "stack": 20.0}),
        json!({"stack": 25.0, "stacks": [25.0, 6.0, 14.0], "add_allin": true}),
        json!({"stack": 40.0, "realization": "leafnet", "leaf_net": "v4", "leaf_net_3p": "v1"}),
        json!({"stack": 25.0, "stacks": [25.0, 6.0, 14.0], "add_allin": true, "rake_pct": 0.0,
            "icm": {"payouts": [50.0, 30.0, 20.0]}}),
        json!({"stack": 25.0, "stacks": [25.0, 6.0, 14.0], "add_allin": true,
            "no_flop_no_drop": false,
            "side_game": {"kind": "stand_up", "amount": 4.0, "standing": [true, true, false]}}),
        // (a prize for 7-2 goes by the seat's own range too, the learner's or its model's)
        json!({"stack": 40.0, "realization": "leafnet", "leaf_net": "v4", "leaf_net_3p": "v1",
            "card_removal": true, "folded_cards": true,
            "side_game": prize_for_seven_deuce(10.0, true, true)}),
        json!({"stack": 25.0, "stacks": [25.0, 6.0, 25.0], "add_allin": true,
            "side_game": prize_for_seven_deuce(10.0, true, false)}),
    ];
    for (kind, trust) in games.into_iter().zip([0.6, 0.3, 0.8, 0.5, 0.5, 0.4, 0.0]) {
        println!("{kind}, {trust}");
        let build = || dialed(&kind, trust);
        assert!(learners(&build()).is_empty());
        same_solve(build, 60);
        // from the start: the learners begin with the table's regrets
        let (mut cpu, mut gs) = (build(), build());
        let mut gpu = MetalPreflop::new(&gs).unwrap();
        // (the CPU asks the leaf nets then, where a game has some)
        assert!(!gpu.runs_the_nets(&gs));
        cpu.iterate();
        gpu.iterate(&mut gs, None).unwrap();
        gpu.sync_to_cpu(&mut gs).unwrap();
        same_check(&mut gpu, &gs);
        assert!(worst(&learners(&cpu), &learners(&gs)) < 1e-4);
    }
}

/// A game with the dial on that was solved here is saved with what the
/// learners know, and goes on here from the file as from the game itself.
#[test]
fn a_dialed_game_goes_on_from_its_save() {
    let kind = json!({"stack": 25.0, "stacks": [25.0, 6.0, 14.0], "add_allin": true});
    let mut s = dialed(&kind, 0.5);
    let on = |s: &mut PreflopSolver, rounds: u32| {
        let mut gpu = MetalPreflop::new(s).unwrap();
        for _ in 0..rounds {
            assert!(gpu.iterate(s, None).unwrap());
        }
        gpu.sync_to_cpu(s).unwrap();
        readout(gpu.trust_readout().unwrap().unwrap())
    };
    let shown = on(&mut s, 40);
    let file = std::env::temp_dir().join(format!("gtopen-metal-{}.gtop", std::process::id()));
    let path = file.to_str().unwrap();
    s.save_game(path).unwrap();
    let mut t = PreflopSolver::load_game(path, table()).unwrap();
    std::fs::remove_file(&file).unwrap();
    assert_eq!((t.trust(), t.iteration), (Some(0.5), 40));
    assert!(s.arena_snapshot() == t.arena_snapshot());
    assert!(!learners(&s).is_empty() && learners(&s) == learners(&t));
    assert!(far(&shown, &readout(t.trust_readout().unwrap())) < 1e-4);
    assert!(far(&on(&mut s, 20), &on(&mut t, 20)) < 1e-6);
    assert!(worst(&learners(&s), &learners(&t)) < 1e-6);
}

/// From a solve that is under way on the CPU to the GPU and back.
#[test]
fn a_solve_moves_between_the_engines() {
    let build = || {
        let mut s = game(seats(
            3,
            json!({"realization": "leafnet", "leaf_net": "v4"}),
        ));
        s.set_leaf_schedule(4, None);
        for _ in 0..30 {
            s.iterate();
        }
        s
    };
    let (mut cpu, mut gs) = (build(), build());
    let mut gpu = MetalPreflop::new(&gs).unwrap();
    same_check(&mut gpu, &gs);
    for _ in 0..3 {
        cpu.iterate();
        gpu.iterate(&mut gs, None).unwrap();
    }
    gpu.sync_to_cpu(&mut gs).unwrap();
    drop(gpu);
    assert_eq!(gs.iteration, 33);
    for _ in 0..3 {
        cpu.iterate();
        gs.iterate();
    }
    let ((r0, s0), (r1, s1)) = (cpu.arena_snapshot(), gs.arena_snapshot());
    assert!(worst(&r0, &r1) < 1e-3, "regrets {}", worst(&r0, &r1));
    assert!(worst(&s0, &s1) < 1e-3, "sums {}", worst(&s0, &s1));
}

#[test]
fn stop_ends_a_round_where_it_is() {
    let build = || {
        game(seats(
            6,
            json!({"max_raises": 3, "stack": 60.0, "limp": false}),
        ))
    };
    let mut s = build();
    let mut gpu = MetalPreflop::new(&s).unwrap();
    for _ in 0..3 {
        assert!(gpu.iterate(&mut s, None).unwrap());
    }
    gpu.sync_to_cpu(&mut s).unwrap();
    let before = s.arena_snapshot();
    // raised before the round: nothing moves
    let stop = AtomicBool::new(true);
    assert!(!gpu.iterate(&mut s, Some(&stop)).unwrap());
    gpu.sync_to_cpu(&mut s).unwrap();
    assert_eq!(s.iteration, 3);
    assert!(before == s.arena_snapshot());
    // raised on the way
    stop.store(false, Ordering::Relaxed);
    let raised = std::thread::scope(|scope| {
        let raised = scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            stop.store(true, Ordering::Relaxed);
            Instant::now()
        });
        while gpu.iterate(&mut s, Some(&stop)).unwrap() {}
        gpu.sync_to_cpu(&mut s).unwrap();
        raised.join().unwrap()
    });
    assert!(
        raised.elapsed() < Duration::from_secs(1),
        "{:?}",
        raised.elapsed()
    );
    // a check that is called off says nothing
    assert!(gpu.check(Some(&stop)).unwrap().is_none());
    // and the solve goes on from there
    let (gaps, _) = gpu.gaps_and_evs().unwrap();
    for _ in 0..30 {
        assert!(gpu.iterate(&mut s, None).unwrap());
    }
    let (after, _) = gpu.gaps_and_evs().unwrap();
    assert!(after.iter().sum::<f64>() < gaps.iter().sum::<f64>());
}

/// After an error nothing of the GPU reaches the CPU's solver.
#[test]
fn a_gpu_that_fails_leaves_the_solver_alone() {
    let mut s = game(seats(3, json!({})));
    let mut gpu = MetalPreflop::new(&s).unwrap();
    for _ in 0..4 {
        gpu.iterate(&mut s, None).unwrap();
    }
    gpu.sync_to_cpu(&mut s).unwrap();
    let before = s.arena_snapshot();
    gpu.iterate(&mut s, None).unwrap();
    gpu.fail("a test");
    assert_eq!(gpu.sync_to_cpu(&mut s).unwrap_err(), "a test");
    assert!(gpu.iterate(&mut s, None).is_err() && gpu.gaps_and_evs().is_err());
    assert!(before == s.arena_snapshot());
}

#[test]
fn a_game_that_does_not_fit_is_refused() {
    let s = game(seats(3, json!({})));
    let need = MetalPreflop::new(&s).unwrap().bytes();
    assert!(MetalPreflop::with_budget(&s, need).is_ok());
    let why = MetalPreflop::with_budget(&s, need - 1).err().unwrap();
    assert!(why.contains("GPU memory"), "{why}");
}

/// A list of 32 choices is the longest the kernels have room for.
#[test]
fn a_list_of_choices_can_be_too_long() {
    // fold, limp and the opens
    let choices = |n: usize| {
        let opens: Vec<f64> = (2..n).map(|i| 2.0 + 0.25 * i as f64).collect();
        let s = game(
            json!({"stack": 100.0, "open_raises": opens, "max_raises": 1,
            "add_allin": false, "realization": "balanced", "card_removal": true}),
        );
        assert_eq!(s.nodes.iter().map(|n| n.actions.len()).max(), Some(n));
        s
    };
    same_solve(|| choices(32), 60);
    // (the page can say it before a game is built)
    let said = |s: &PreflopSolver| preflop::refused(&estimate_tree(&s.cfg).unwrap());
    let (longest, long) = (choices(32), choices(33));
    let why = Some("a decision has more than 32 choices");
    assert_eq!((said(&longest), said(&long)), (None, why));
    assert_eq!(MetalPreflop::new(&long).err().as_deref(), why);
}

fn close(said: u64, taken: u64) {
    let part = said as f64 / taken as f64;
    assert!((0.98..1.05).contains(&part), "{said} said, {taken} taken");
}

/// What the page says before a game is built, against what it takes then.
#[test]
fn the_memory_is_known_before_the_game_is_built() {
    let icm = json!({"payouts": [50.0, 30.0, 20.0], "field": [12.0]});
    let winner = json!({"payouts": [50.0], "field": [12.0]});
    let bounties = json!({"payouts": [50.0, 30.0, 20.0],
        "bounties": {"seats": [9.0, 7.0, 25.0, 3.0], "elsewhere": 0.0, "paid": 0.5}});
    let stand_up = json!({"kind": "stand_up", "amount": 3.0, "standing": [true, true, true, true]});
    let games = [
        json!({}),
        seats(3, json!({"max_raises": 3, "card_removal": true})),
        seats(
            4,
            json!({"max_raises": 3, "card_removal": true, "folded_cards": true}),
        ),
        seats(
            5,
            json!({"realization": "leafnet", "leaf_net_3p": "v1", "card_removal": true}),
        ),
        seats(7, json!({"limp": false})),
        seats(
            4,
            json!({"stacks": [40.0, 8.0, 20.0, 40.0], "stack": 40.0, "add_allin": true}),
        ),
        seats(
            5,
            json!({"icm": icm, "rake_pct": 0.0, "add_allin": true, "max_raises": 3,
                "realization": "leafnet", "leaf_net_3p": "v1"}),
        ),
        // (no split pots to count: a table less)
        seats(
            4,
            json!({"icm": winner, "rake_pct": 0.0, "add_allin": true, "max_raises": 3}),
        ),
        seats(
            4,
            json!({"icm": bounties, "rake_pct": 0.0, "stacks": [30.0, 8.0, 15.0, 22.0],
            "stack": 30.0, "add_allin": true, "card_removal": true}),
        ),
        seats(
            4,
            json!({"side_game": stand_up, "stacks": [30.0, 8.0, 15.0, 22.0], "stack": 30.0,
                "add_allin": true, "max_raises": 3}),
        ),
        json!({"side_game": {"kind": "seat_prize", "amount": 5.0, "seat": 0}}),
        // (a prize for 7-2 is no payout; where everyone pays it a seat that folds goes on)
        json!({"side_game": prize_for_seven_deuce(5.0, true, true)}),
        seats(
            4,
            json!({"side_game": prize_for_seven_deuce(5.0, true, true), "max_raises": 3,
                "stacks": [30.0, 8.0, 15.0, 22.0], "stack": 30.0, "add_allin": true}),
        ),
        seats(
            5,
            json!({"side_game": prize_for_seven_deuce(5.0, false, false), "card_removal": true,
                "realization": "leafnet", "leaf_net_3p": "v1"}),
        ),
        seats(
            6,
            json!({"side_game": prize_for_seven_deuce(5.0, true, true), "card_removal": true,
                "folded_cards": true, "limp": false}),
        ),
    ];
    let taken = |s: &PreflopSolver| MetalPreflop::new(s).unwrap().bytes();
    let said = |s: &PreflopSolver| preflop::need_of(&s.cfg, &estimate_tree(&s.cfg).unwrap());
    for kind in games {
        let s = game(kind);
        close(said(&s), taken(&s));
    }
    // models, a lock and a trust dial come on top
    let mut kind = json!({"stack": 60.0, "max_raises": 3, "open_raises": [2.0, 2.5, 3.0]});
    for side_game in [Value::Null, prize_for_seven_deuce(5.0, true, true)] {
        kind["side_game"] = side_game;
        let plain = taken(&game(seats(3, kind.clone())));
        let s = dialed(&kind, 0.5);
        close(preflop::policy_bytes(&s), taken(&s) - plain);
        close(said(&s) + preflop::policy_bytes(&s), taken(&s));
    }
}
