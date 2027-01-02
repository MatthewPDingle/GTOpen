//! CPU benchmark. Run with cargo run --release --locked -p solver
//! --example multiway4_bench -- [all|eval|pko|river|turn|flop|mtt] [samples].
//! At least three samples. Each solve also reports the untimed next 20 rounds.

use solver::{
    cards::*,
    evaluator::evaluate7,
    icm::{
        bounty::Bounties,
        postflop::{IcmPricer, PostflopIcm},
    },
    multiway4::{
        eval::terminal_cfv, tree::Kind, Mw4Solver, Mw4Spot, Mw4SpotConfig, Mw4TreeConfig, NP,
    },
    parse_sizes, Algorithm, Range, RunOptions, Storage,
};
use std::{
    hint::black_box,
    sync::{atomic::AtomicBool, Arc},
    time::Instant,
};

const RIVER: &str = "Ks9d4c2h8d";
const TURN: &str = "Ks9d4c2h";

/// Deterministic subsets of a broad preflop range. Different weights and
/// membership by seat, overlaps and blockers retained, exactly n each.
fn config(board: &str, n: usize, raise: &str) -> Mw4SpotConfig {
    let source =
        Range::parse("22+,AT+,A9s-A2s,KQ,KJ,KT,K9s-K5s,QJ,QT,Q9s-Q7s,JT,J9s,J8s,T9s-54s").unwrap();
    let dead = parse_cards(board).unwrap();
    let ranges: [String; NP] = std::array::from_fn(|p| {
        let mut seed = 41 + p as u32;
        let mut pool = Vec::new();
        for (i, &w) in source.weights.iter().enumerate() {
            if w == 0.0 {
                continue;
            }
            let (a, b) = combo_from_index(i);
            if dead.contains(&a) || dead.contains(&b) {
                continue;
            }
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            pool.push((
                seed,
                format!("{}:{}", combo_to_string(a, b), 20 + (seed >> 10) % 81),
            ));
        }
        pool.sort_unstable();
        assert!(pool.len() >= n);
        pool.into_iter()
            .take(n)
            .map(|(_, x)| x)
            .collect::<Vec<_>>()
            .join(",")
    });
    let mut tree = Mw4TreeConfig::uniform(
        20.0,
        32.0,
        &parse_sizes("50").unwrap(),
        &parse_sizes(raise).unwrap(),
    );
    tree.max_raises = 1;
    Mw4SpotConfig::new(board, ranges.each_ref().map(String::as_str), tree)
}

struct Hand {
    mask: u64,
    rank: u32,
    w: f64,
}

// Canonical rank key for a prepriced tournament payoff, independent of
// the solver's pair partition. Count how many seats are strictly weaker.
fn rank_key(ranks: [u32; NP]) -> usize {
    ranks.into_iter().fold(0, |key, x| {
        4 * key + ranks.iter().filter(|&&other| other < x).count()
    })
}

fn tournament(cfg: &mut Mw4TreeConfig) {
    cfg.stacks = [3., 6., 9., 9.];
    cfg.icm = Some(PostflopIcm {
        before_hand: None,
        payouts: vec![100., 50., 25., 10.],
        others: vec![20.],
        behind: None,
        field_groups: vec![],
        bounties: Some(Bounties {
            start: 10.,
            seats: vec![10., 20., 8., 15.],
            paid: 0.5,
            elsewhere: 12.,
        }),
    });
}

fn pko_prices(cfg: &mut Mw4TreeConfig) -> [f64; 256] {
    tournament(cfg);
    let pricer = IcmPricer::new(cfg.icm.as_ref().unwrap(), vec![8., 11., 14., 14.]);
    let mut prices = [f64::NAN; 256];
    for code in 0..=u8::MAX {
        let rank: [u32; NP] = std::array::from_fn(|i| ((code >> (2 * i)) & 3) as u32);
        let mut after = [0.; NP];
        let mut takers = [0u32; NP];
        // All four are all in. Pots 32, 9 and 6 have nested eligibility.
        for (start, pot) in [(0, 32.), (1, 9.), (2, 6.)] {
            let best = *rank[start..].iter().max().unwrap();
            let winners = (start..NP)
                .filter(|&i| rank[i] == best)
                .fold(0u32, |w, i| w | (1 << i));
            for i in start..NP {
                takers[i] = winners;
                if rank[i] == best {
                    after[i] += pot / winners.count_ones() as f64;
                }
            }
        }
        prices[rank_key(rank)] = pricer.value(&after, |i| takers[i])[0];
    }
    prices
}

/// Enumerate legal deals directly. Both algorithms get precomputed
/// ranks and, for the two-side-pot all-in, precomputed ICM prices.
fn brute<const PKO: bool>(hands: &[Vec<Hand>; NP], prices: &[f64; 256], out: &mut [f64]) {
    let pot = 20.0;
    for (h, v) in hands[0].iter().zip(out) {
        let mut sum = 0.0;
        for q in &hands[1] {
            if q.mask & h.mask != 0 {
                continue;
            }
            let used = h.mask | q.mask;
            let mut subtotal = 0.0;
            for r in &hands[2] {
                if r.mask & used != 0 {
                    continue;
                }
                let mask = used | r.mask;
                let best = q.rank.max(r.rank);
                let tied = 1 + usize::from(h.rank == q.rank) + usize::from(h.rank == r.rank);
                let mut last = 0.0;
                for s in &hands[3] {
                    if s.mask & mask != 0 {
                        continue;
                    }
                    let net = if PKO {
                        prices[rank_key([h.rank, q.rank, r.rank, s.rank])]
                    } else if best.max(s.rank) > h.rank {
                        -pot / 4.0
                    } else {
                        pot / (tied + usize::from(h.rank == s.rank)) as f64 - pot / 4.0
                    };
                    last += s.w * net;
                }
                subtotal += r.w * last;
            }
            sum += q.w * subtotal;
        }
        *v = sum;
    }
}

fn time(reps: usize, mut f: impl FnMut()) -> f64 {
    let start = Instant::now();
    for _ in 0..reps {
        f();
    }
    start.elapsed().as_secs_f64() * 1000.0 / reps as f64
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len() as f64
}
fn stats(v: &[f64]) -> String {
    let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let avg = mean(v);
    let sigma = (v.iter().map(|x| (x - avg).powi(2)).sum::<f64>() / v.len() as f64).sqrt();
    format!(
        "{avg:.8} [{lo:.8}..{hi:.8}] sigma={sigma:.8} sum={:.8}",
        v.iter().sum::<f64>()
    )
}

fn evaluator<const PKO: bool>(n: usize, samples: usize) {
    let mut cfg = config(RIVER, n, "");
    let (label, put, prices) = if PKO {
        ("pko", [8., 11., 14., 14.], pko_prices(&mut cfg.tree))
    } else {
        ("cash", [5.; NP], [0.; 256])
    };
    let spot = Mw4Spot::new(cfg).unwrap();
    let node = spot
        .tree()
        .nodes
        .iter()
        .position(|x| x.kind == Kind::Showdown && x.live == 15 && x.put == put)
        .unwrap();
    let board = parse_cards(RIVER).unwrap();
    let hands = spot.hands().each_ref().map(|hs| {
        hs.iter()
            .map(|h| Hand {
                mask: h.mask,
                w: h.weight as f64,
                rank: evaluate7(&[board.as_slice(), &[h.c1, h.c2]].concat()),
            })
            .collect::<Vec<_>>()
    });
    assert!(hands.iter().all(|hs| hs.len() == n));
    let (mut fast, mut slow) = (vec![0.0; n], vec![0.0; n]);
    let (mut f, mut b) = (vec![], vec![]);
    let rf = ((if PKO { 250_000 } else { 6_000_000 }) / n.pow(2)).max(1);
    let rb = (36_000_000 / n.pow(4)).max(1);
    let mut error = 0.0f64;
    terminal_cfv(&spot, node, 0, 0, spot.reach(), &mut fast).unwrap();
    for run in 0..samples {
        let mut quick = || {
            time(rf, || {
                terminal_cfv(
                    black_box(&spot),
                    node,
                    0,
                    0,
                    spot.reach(),
                    black_box(&mut fast),
                )
                .unwrap();
            })
        };
        let mut full = || {
            time(rb, || {
                brute::<PKO>(black_box(&hands), black_box(&prices), black_box(&mut slow))
            })
        };
        if run % 2 == 0 {
            f.push(quick());
            b.push(full());
        } else {
            b.push(full());
            f.push(quick());
        }
        for (&x, &y) in fast.iter().zip(&slow) {
            assert!((x - y).abs() < 1e-5 * 20.0, "CFV {x} != {y}");
            error = error.max((x - y).abs());
        }
    }
    println!("{label} H={n} reps={rf}/{rb} fast_ms={f:?} brute_ms={b:?}");
    println!(
        "{label} H={n} n={samples} fast_ms={} brute_ms={} speedup={:.3}x max_abs_error={error:.6e}",
        stats(&f),
        stats(&b),
        mean(&b) / mean(&f)
    );
}

fn solve(game: &str, board: &str, n: usize, samples: usize) {
    let (mut times, mut gaps, mut iters) = (vec![], vec![], vec![]);
    let mut reference = None;
    for run in 0..samples {
        let mut trace = Vec::with_capacity(30);
        let start = Instant::now();
        let mut cfg = config(board, n, if game == "river" { "2.5x" } else { "" });
        let mut storage = Storage::F32;
        if game == "mtt" {
            tournament(&mut cfg.tree);
            storage = Storage::Compressed;
        } else if game == "flop" {
            cfg.tree.stacks = [10.; NP]; // check or jam on every street
        }
        let spot = Arc::new(Mw4Spot::new(cfg).unwrap());
        assert!(spot.hands().iter().all(|hs| hs.len() == n));
        let mut s = Mw4Solver::new(spot.clone(), storage);
        if game == "mtt" {
            s.algo = Algorithm::PcfrPlus;
        }
        let pr = s.run(
            &RunOptions {
                max_iterations: 300,
                check_every: 10,
                target_exploit_pct: 0.49999,
            },
            &AtomicBool::new(false),
            |p| trace.push((p.iteration, p.exploit_pct_pot)),
        );
        let seconds = start.elapsed().as_secs_f64();
        println!("{game} {board} H={n} entries={} rounds={} seconds={seconds:.6} gap_pct={:.8} evs={:?} gaps={:?}",
            spot.tree().entries,pr.iteration,pr.exploit_pct_pot,pr.evs,pr.gaps);
        assert!(pr.exploit_pct_pot <= 0.49999 && pr.evs.iter().all(|e| e.is_finite()));
        let result = (pr.iteration, pr.evs, pr.gaps);
        assert_eq!(*reference.get_or_insert(result), result);
        if game != "mtt" {
            assert!(pr.evs.iter().sum::<f64>().abs() < 1e-4);
        }
        times.push(seconds);
        gaps.push(pr.exploit_pct_pot);
        iters.push(pr.iteration as f64);
        if run + 1 == samples {
            // Read the untrained profile outside the timer. Continue the
            // actual last sample, including its averages and predictions.
            let mut initial = Mw4Solver::new(spot, storage);
            initial.algo = s.algo;
            println!(
                "{game} round=0 gap_pct={:.10}",
                initial.progress().exploit_pct_pot
            );
            for _ in 0..2 {
                for _ in 0..10 {
                    assert!(s.iterate());
                }
                let p = s.progress();
                trace.push((p.iteration, p.exploit_pct_pot));
            }
            for (round, gap) in trace {
                assert!(gap.is_finite());
                println!("{game} round={round} gap_pct={gap:.10}");
            }
        }
    }
    println!(
        "{game} {board} H={n} n={samples} seconds={} iterations={} gap_pct={}",
        stats(&times),
        stats(&iters),
        stats(&gaps)
    );
}

fn main() {
    let mut args = std::env::args().skip(1);
    let part = args.next().unwrap_or_else(|| "all".into());
    let samples = args.next().map_or(5, |x| x.parse::<usize>().unwrap_or(0));
    if samples < 3
        || args.next().is_some()
        || !matches!(
            part.as_str(),
            "eval" | "pko" | "river" | "turn" | "flop" | "mtt" | "all"
        )
    {
        eprintln!("usage: multiway4_bench [all|eval|pko|river|turn|flop|mtt] [samples >= 3]");
        std::process::exit(2);
    }
    if part == "eval" || part == "all" {
        for n in [20, 50, 100, 200] {
            evaluator::<false>(n, samples);
        }
    }
    if part == "pko" || part == "all" {
        for n in [20, 50, 100, 200] {
            evaluator::<true>(n, samples);
        }
    }
    for (game, board, n) in [
        ("river", RIVER, 100),
        ("turn", TURN, 50),
        ("flop", "Ks9d4c", 20),
        ("mtt", RIVER, 50),
    ] {
        if part == game || part == "all" {
            solve(game, board, n, samples);
        }
    }
}
