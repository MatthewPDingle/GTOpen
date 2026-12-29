//! Manual paired timings of the learned flop values and of whole Preflop Lab
//! solves. Build the same test on both revisions, alternate fresh processes:
//!
//!     cargo test --release -p solver --test preflop_leaf_perf -- --ignored --nocapture nets
//!     PL_CASE=hu25 cargo test ... -- --ignored --nocapture solve_on_the_processor
//!     PL_CASE=six  cargo test ... --features gpu -- --ignored --nocapture solve_on_the_card
//!
//! Every run prints one RESULT line of JSON. PL_DUMP names a new file for all
//! the numbers of a run (little-endian f32), to compare two revisions number
//! by number and not only by their fingerprints.
use std::{env, hint::black_box, sync::Arc, time::Instant};

use serde_json::json;
use solver::preflop::{
    equity::{class_prob, EquityTable, NUM_CLASSES},
    leaf3::LeafNet3,
    leaf_icm::PayoutNet,
    leafnet::{LeafNet, LeafSpot},
    PreflopConfig, PreflopSolver,
};

fn equity() -> Arc<EquityTable> {
    Arc::new(EquityTable::load_or_build_exact(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../cache/preflop_eq169_exact.bin"
    )))
}

fn number(name: &str, default: usize) -> usize {
    env::var(name).map_or(default, |v| v.parse().expect(name))
}

fn fingerprint(values: &[f32]) -> String {
    let hash = values.iter().fold(0xcbf29ce484222325u64, |hash, v| {
        (hash ^ v.to_bits() as u64).wrapping_mul(0x100000001b3)
    });
    format!("{hash:016x}")
}

/// All the numbers of a run, for a comparison with another revision's.
fn dump(name: &str, values: &[f32]) {
    if let Ok(path) = env::var("PL_DUMP") {
        let path = format!("{path}.{name}");
        assert!(!std::path::Path::new(&path).exists(), "{path} exists");
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        std::fs::write(path, bytes).unwrap();
    }
}

/// Ranges as a solve has them: hands left out, hands played a little, the
/// rest anything up to always.
struct Hands(u32);
impl Hands {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }
    fn range(&mut self, hole: f32) -> Vec<f32> {
        (0..NUM_CLASSES)
            .map(|_| match self.next() {
                u if u < hole => 0.0,
                u if u < hole + 0.1 => 0.01 * self.next(),
                _ => self.next(),
            })
            .collect()
    }
}

const LEAVES: usize = 32;

/// `LEAVES` inputs of the two-player net, one after the other.
fn two_player_inputs() -> Vec<f32> {
    let mut hands = Hands(12345);
    (0..LEAVES)
        .flat_map(|n| {
            let hole = 0.2 * (n % 5) as f32;
            let (oop, ip) = (hands.range(hole), hands.range(hole));
            let b0: Vec<f32> = (0..NUM_CLASSES).map(|_| hands.next()).collect();
            let b1: Vec<f32> = b0.iter().map(|v| 0.95 - v).collect();
            LeafNet::features(&LeafSpot {
                range: [&oop, &ip],
                balanced: [&b0, &b1],
                pot_bb: 2.0 + 60.0 * hands.next() as f64,
                stack_bb: 5.0 + 190.0 * hands.next() as f64,
                rake_frac: if n % 3 == 0 { 0.0 } else { 0.05 },
                rake_cap_bb: 3.0,
                pot_type: n % 4,
            })
        })
        .collect()
}

/// Runs `work` for `rounds` rounds after a warm-up; microseconds per leaf.
fn per_leaf(rounds: usize, leaves: usize, mut work: impl FnMut()) -> f64 {
    for _ in 0..rounds.div_ceil(5) {
        work();
    }
    let start = Instant::now();
    for _ in 0..rounds {
        work();
    }
    start.elapsed().as_secs_f64() * 1e6 / (rounds * leaves) as f64
}

/// Milliseconds from a net's file to its first output: a game pays them once.
fn ready_ms<N>(load: impl Fn() -> N, first: impl Fn(&N) -> Vec<f32>) -> f64 {
    let start = Instant::now();
    for _ in 0..5 {
        black_box(first(&load()));
    }
    start.elapsed().as_secs_f64() * 1e3 / 5.0
}

/// Each net by itself, on one thread.
#[test]
#[ignore = "manual timing"]
fn nets() {
    let rounds = number("PL_ROUNDS", 40);
    let mut result = serde_json::Map::new();
    let mut hashes = serde_json::Map::new();
    let mut ready = serde_json::Map::new();
    let mut keep = |name: &str, us: f64, out: &[f32]| {
        assert!(out.iter().all(|v| v.is_finite()) && out.iter().any(|v| v.abs() > 1e-3));
        result.insert(name.into(), json!(us));
        hashes.insert(name.into(), json!(fingerprint(out)));
        dump(name, out);
    };

    let xs = two_player_inputs();
    let inputs = xs.len() / LEAVES;
    for name in ["v4", "v1"] {
        let load = || LeafNet::load_named(Some(name)).unwrap();
        let ms = ready_ms(load, |net| net.residual(&xs[..inputs]));
        ready.insert(format!("two_{name}"), json!(ms));
        let net = load();
        // as a refresh runs it, 32 leaves at a time
        let us = per_leaf(rounds, LEAVES, || {
            black_box(net.residual_batch(black_box(&xs)));
        });
        keep(&format!("two_{name}_batch"), us, &net.residual_batch(&xs));
        // one leaf at a time
        let us = per_leaf(rounds.div_ceil(4), LEAVES, || {
            for x in xs.chunks(inputs) {
                black_box(net.residual(black_box(x)));
            }
        });
        let out: Vec<f32> = xs.chunks(inputs).flat_map(|x| net.residual(x)).collect();
        keep(&format!("two_{name}_single"), us, &out);
    }

    let load = || LeafNet3::load_shipped("v1").unwrap();
    let three = load();
    let mut hands = Hands(777);
    let xs3: Vec<Vec<f32>> = (0..LEAVES)
        .map(|n| {
            let hole = 0.2 * (n % 5) as f32;
            let r = [hands.range(hole), hands.range(hole), hands.range(hole)];
            let (pot, stack) = (3.0 + 40.0 * hands.next(), 5.0 + 150.0 * hands.next());
            LeafNet3::features(
                [&r[0], &r[1], &r[2]],
                pot as f64,
                stack as f64,
                0.05,
                3.0,
                n % 4,
            )
        })
        .collect();
    let ms = ready_ms(load, |net| net.correction(&xs3[0]));
    ready.insert("three_v1".into(), json!(ms));
    let us = per_leaf(rounds, LEAVES, || {
        for x in &xs3 {
            black_box(three.correction(black_box(x)));
        }
    });
    let out: Vec<f32> = xs3.iter().flat_map(|x| three.correction(x)).collect();
    keep("three_v1", us, &out);

    let load = || PayoutNet::load_shipped("v1").unwrap();
    let payout = load();
    let icm = serde_json::from_value(json!({
        "payouts": [30.0, 20.0, 14.0, 10.5, 8.0, 6.5, 5.5, 5.5],
        "others": [20.0, 12.0, 28.0, 16.0, 24.0, 9.0], "behind": [17.0, 23.0],
        "bounties": {"seats": [5.0, 2.0], "elsewhere": 30.0, "paid": 0.5}
    }))
    .unwrap();
    let spots: Vec<_> = (0..LEAVES / 4)
        .map(|n| {
            let hole = 0.2 * (n % 5) as f32;
            let r = [hands.range(hole), hands.range(hole)];
            let share: Vec<f32> = (0..2 * NUM_CLASSES)
                .map(|_| 0.1 + 0.8 * hands.next())
                .collect();
            let flop = payout.flop(&icm, 4.5 + n as f64, 17.0, n % 4, 0.4);
            (flop, r, share)
        })
        .collect();
    let ms = ready_ms(load, |net| {
        let (flop, r, share) = &spots[0];
        net.correction(flop, [&r[0], &r[1]], share)
    });
    ready.insert("payout_v1".into(), json!(ms));
    let us = per_leaf(rounds.div_ceil(2), spots.len(), || {
        for (flop, r, share) in &spots {
            black_box(payout.correction(black_box(flop), [&r[0], &r[1]], share));
        }
    });
    let out: Vec<f32> = spots
        .iter()
        .flat_map(|(flop, r, share)| payout.correction(flop, [&r[0], &r[1]], share))
        .collect();
    keep("payout_v1", us, &out);

    println!(
        "RESULT {}",
        json!({"case": "nets", "us_per_leaf": result, "ready_ms": ready, "hash": hashes})
    );
}

/// Games as the Preflop Lab builds them (its built-in scenarios, with the
/// jam rule, the sizes, blockers and the nets a new game gets).
fn game(case: &str) -> PreflopConfig {
    let mut cfg = match case {
        // "HU 25bb: limp, raise, jam"
        "hu25" => json!({
            "positions": ["SB", "BB"], "stack": 25.0, "posts": [0.5, 1.0], "limp": true,
            "open_raises": [2.0, 2.5], "raise_mults": [3.0], "max_raises": 3, "add_allin": true,
            "limper_extra": 1.0,
        }),
        // a deep heads-up cash game: many flops with chips behind
        "hu100" => json!({
            "positions": ["SB", "BB"], "stack": 100.0, "posts": [0.5, 1.0], "limp": true,
            "open_raises": [2.0, 2.5, 3.0], "raise_mults": [3.0, 4.0], "max_raises": 4,
            "add_allin": true, "rake_pct": 5.0, "rake_cap": 3.0,
        }),
        // three seats
        "three" => json!({
            "positions": ["BTN", "SB", "BB"], "stack": 40.0, "posts": [0.0, 0.5, 1.0],
            "limp": true, "open_raises": [2.0, 2.5], "raise_mults": [3.0], "max_raises": 3,
            "add_allin": true, "rake_pct": 5.0, "rake_cap": 3.0, "leaf_net_3p": "v1",
        }),
        // three left in a bounty tournament: the payout net runs too
        "three_icm" => json!({
            "positions": ["BTN", "SB", "BB"], "stack": 30.0, "posts": [0.0, 0.5, 1.0],
            "limp": true, "open_raises": [2.0, 2.5], "raise_mults": [3.0], "max_raises": 3,
            "add_allin": true, "leaf_net_3p": "v1", "leaf_net_icm": "v1", "bb_ante": 1.0,
            "icm": {"payouts": [50.0, 30.0, 20.0], "stack_off_3p": 0.2,
                    "bounties": {"seats": [5.0, 2.0, 6.0], "elsewhere": 0.0, "paid": 0.5}},
        }),
        // heads-up for a tournament's prizes
        "hu_icm" => json!({
            "positions": ["SB", "BB"], "stack": 30.0, "posts": [0.5, 1.0], "limp": true,
            "open_raises": [2.0, 2.5], "raise_mults": [3.0], "max_raises": 4, "add_allin": true,
            "leaf_net_icm": "v1", "bb_ante": 1.0,
            "icm": {"payouts": [50.0, 30.0, 20.0], "field": [25.0],
                    "bounties": {"seats": [5.0, 2.0], "elsewhere": 4.0, "paid": 0.5}},
        }),
        // "6-max 100bb low-stakes: limps + 5% rake"
        "six" => json!({
            "positions": ["UTG", "HJ", "CO", "BTN", "SB", "BB"], "stack": 100.0,
            "posts": [0.0, 0.0, 0.0, 0.0, 0.5, 1.0], "limp": true, "open_raises": [2.5, 4.0],
            "raise_mults": [3.0], "raise_mults_oop": [4.0], "fourbet_mults": [2.3],
            "fourbet_mults_oop": [2.7], "max_raises": 3, "limper_extra": 1.0, "caller_extra": 1.0,
            "rake_pct": 5.0, "rake_cap": 3.0, "leaf_net_3p": "v1",
        }),
        // an online table: one open size, no limps
        "site" => json!({
            "positions": ["UTG", "HJ", "CO", "BTN", "SB", "BB"], "stack": 100.0,
            "posts": [0.0, 0.0, 0.0, 0.0, 0.5, 1.0], "limp": false, "open_raises": [2.0],
            "raise_mults": [3.0], "raise_mults_oop": [4.0], "fourbet_mults": [2.3],
            "fourbet_mults_oop": [2.7], "max_raises": 4, "add_allin": true, "caller_extra": 1.0,
            "rake_pct": 5.0, "rake_cap": 3.0, "leaf_net_3p": "v1",
        }),
        // a final table of eight with bounties
        "final8" => json!({
            "positions": ["UTG", "UTG1", "LJ", "HJ", "CO", "BTN", "SB", "BB"], "stack": 20.0,
            "posts": [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 1.0], "ante": 0.125, "limp": false,
            "open_raises": [2.0], "raise_mults": [3.0], "max_raises": 2, "add_allin": true,
            "leaf_net_icm": "v1",
            "icm": {"payouts": [30.0, 20.0, 14.0, 10.5, 8.0, 6.5, 5.5, 5.5],
                    "bounties": {"seats": [5.0, 2.0, 6.0, 8.0, 2.0, 4.0, 7.0, 3.0],
                                 "elsewhere": 0.0, "paid": 0.5}},
        }),
        _ => panic!("unknown PL_CASE {case}"),
    };
    cfg["allin_threshold"] = json!(0.300000001);
    cfg["card_removal"] = json!(true);
    cfg["realization"] = json!("leafnet");
    cfg["leaf_net"] = json!("v4");
    serde_json::from_value(cfg).unwrap()
}

fn exploit_pct(s: &PreflopSolver, gaps: &[f64]) -> f64 {
    // what the seats could gain between them, as a share of the money posted
    100.0 * gaps.iter().sum::<f64>() / (s.cfg.posts.iter().sum::<f64>() + s.cfg.ante_total())
}

/// The learned corrections, both nets' where the game has both.
fn corrections(s: &PreflopSolver) -> Vec<f32> {
    s.leaf_terminals().map_or(Vec::new(), |t| t.2.to_vec())
}

/// The numbers a run ends with, printed and dumped.
fn report(s: &PreflopSolver, mut line: serde_json::Value, gaps: Vec<f64>, evs: Vec<f64>) {
    let (regrets, sums) = s.arena_snapshot();
    let corr = corrections(s);
    let mass: f32 = (0..NUM_CLASSES).map(class_prob).sum();
    assert!((mass - 1.0).abs() < 1e-4 && gaps.iter().chain(&evs).all(|v| v.is_finite()));
    line["nodes"] = json!(s.nodes.len());
    line["iteration"] = json!(s.iteration);
    line["leaves"] = json!(corr.len() / (2 * NUM_CLASSES));
    line["leaves3"] = json!(s.leaf3_terminals());
    line["exploit_pct"] = json!(exploit_pct(s, &gaps));
    line["gaps"] = json!(gaps);
    line["evs"] = json!(evs);
    line["hash"] = json!({"regrets": fingerprint(&regrets), "sums": fingerprint(&sums),
                          "corrections": fingerprint(&corr)});
    dump("regrets", &regrets);
    dump("sums", &sums);
    dump("corrections", &corr);
    println!("RESULT {line}");
}

/// A solve as the app runs it without a card: rounds, a refresh of the
/// learned values every 50, a check every PL_CHECK rounds, and the last
/// refresh that leaves the game as it is shown.
#[test]
#[ignore = "manual timing"]
fn solve_on_the_processor() {
    let case = env::var("PL_CASE").unwrap_or_else(|_| "hu25".into());
    let (rounds, every) = (number("PL_ROUNDS", 200), number("PL_CHECK", 100));
    let mut s = PreflopSolver::new(game(&case), equity()).unwrap();
    let start = Instant::now();
    let (mut refresh, mut refresh3, mut checks) = (0.0, 0.0, 0.0);
    // `iterate` with its refreshes taken apart, to time them
    s.set_leaf_schedule(u32::MAX, Some(1.0));
    let mut last = (Vec::new(), Vec::new());
    for i in 1..=rounds {
        s.iterate();
        if i % 50 == 0 {
            let t = Instant::now();
            s.refresh_leaf_values();
            refresh += t.elapsed().as_secs_f64();
        }
        if s.leaf3_refresh_due(s.iteration) {
            // (iterate has run it: once more, for its time alone)
            let t = Instant::now();
            s.refresh_leaf3_values();
            refresh3 += t.elapsed().as_secs_f64();
        }
        if i % every == 0 || i == rounds {
            let t = Instant::now();
            s.leaf_measure_begin();
            last = s.gaps_and_evs();
            s.leaf_measure_end();
            checks += t.elapsed().as_secs_f64();
        }
    }
    s.leaf_settle(false);
    let seconds = start.elapsed().as_secs_f64() - refresh3;
    let steps = s.leaf_seconds().map(|x| json!(x));
    report(
        &s,
        json!({"case": case, "threads": env::var("RAYON_NUM_THREADS").ok(), "rounds": rounds,
               "solve_s": seconds, "refresh_s": refresh, "refresh3_s": refresh3,
               "checks_s": checks, "last_refresh": steps}),
        last.0,
        last.1,
    );
}

/// A solve as the app runs it on the card, for a fixed number of rounds.
#[cfg(feature = "gpu")]
#[test]
#[ignore = "manual timing"]
fn solve_on_the_card() {
    use solver::preflop::gpu::{PreflopGpu, LEARN_SAMPLES, LEARN_SEED};
    let case = env::var("PL_CASE").unwrap_or_else(|_| "six".into());
    let (rounds, every) = (number("PL_ROUNDS", 300), number("PL_CHECK", 100));
    let budget = number("PL_BUDGET_MB", 3500) as u64;
    let mut s = PreflopSolver::new(game(&case), equity()).unwrap();
    let (mut g, plan) = PreflopGpu::new_throughput(&s, budget).unwrap();
    if s.multiway_equity_model() == "coupled_deck_v1" && s.n > 2 {
        g.learn_on_samples(&s, LEARN_SAMPLES, LEARN_SEED).unwrap();
    }
    // the first rounds record the launches: outside the clock
    for _ in 0..3 {
        g.iterate(&mut s).unwrap();
    }
    g.gaps_and_evs().unwrap();
    g.gaps_and_evs().unwrap();
    let start = Instant::now();
    let (mut learning, mut refresh, mut checks) = (0.0, 0.0, 0.0);
    let mut last = (Vec::new(), Vec::new());
    for i in 1..=rounds {
        let t = Instant::now();
        g.iterate(&mut s).unwrap();
        learning += t.elapsed().as_secs_f64();
        let at = s.iteration;
        if i % 50 == 0 {
            let t = Instant::now();
            assert!(g.refresh_leaf_on_gpu(&mut s, at).unwrap());
            if g.has_leaf3() {
                assert!(g.refresh_leaf3_on_gpu(&mut s, at).unwrap());
            }
            refresh += t.elapsed().as_secs_f64();
        }
        if i % every == 0 || i == rounds {
            let t = Instant::now();
            assert!(g.leaf_measure_begin_on_gpu(&mut s, at).unwrap());
            last = g.gaps_and_evs().unwrap();
            g.leaf_measure_end_on_gpu(&mut s).unwrap();
            checks += t.elapsed().as_secs_f64();
        }
    }
    let seconds = start.elapsed().as_secs_f64();
    g.sync_to_cpu(&mut s).unwrap();
    g.sync_leaf_corr_to_cpu(&mut s).unwrap();
    report(
        &s,
        json!({"case": case, "plan": plan.mode, "static_cdf": plan.static_cdf, "rounds": rounds,
               "solve_s": seconds, "learning_s": learning, "refresh_s": refresh,
               "checks_s": checks}),
        last.0,
        last.1,
    );
}
