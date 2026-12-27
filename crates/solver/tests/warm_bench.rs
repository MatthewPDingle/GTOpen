//! Manual benchmark of warm starts (`warm.rs`) on the processor: one bet
//! size after another on the same board, each solved from nothing and from
//! the solve of a neighbouring size, to the same measured accuracy.
//!   cargo test --release -p solver --test warm_bench -- --ignored --nocapture
//! Env: WARM_BENCH_BOARDS (comma separated, default a few turns),
//! WARM_BENCH_SIZES (default 25,33,50,75,125), WARM_BENCH_TARGET (% pot,
//! default 0.15), WARM_BENCH_CLOCKS (default 20), WARM_BENCH_PLAYER (0|1,
//! default 1), WARM_BENCH_FAR=1 adds a start from the farthest size.

use std::{sync::Arc, time::Instant};

use solver::{BetSize, Solver, Spot, SpotConfig, Storage, warm::WarmSource};

fn env(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

fn spot(board: &str, player: usize, size: f64) -> Arc<Spot> {
    let path = env(
        "WARM_BENCH_SPOT",
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../bench_spot.json"),
    );
    let text = std::fs::read_to_string(path).unwrap();
    let mut cfg: SpotConfig = serde_json::from_str(&text).unwrap();
    cfg.board = board.to_string();
    if let Ok(stack) = std::env::var("WARM_BENCH_STACK") {
        cfg.tree.effective_stack = stack.parse().unwrap();
    }
    let street = board.len() / 2 - 3;
    let side = if player == 0 {
        &mut cfg.tree.oop
    } else {
        &mut cfg.tree.ip
    };
    side[street].bet = vec![BetSize::PotPct(size)];
    Arc::new(Spot::new(cfg).unwrap())
}

/// Solve to `target` % pot, measuring every 10 rounds: (rounds, seconds, % pot).
fn run(s: &mut Solver, target: f64, max: u32) -> (u32, f64, f64) {
    let pot = s.spot.tree.config.starting_pot;
    let t = Instant::now();
    let mut done = 0;
    loop {
        for _ in 0..10 {
            s.iterate();
        }
        done += 10;
        let x = s.exploitability() / pot * 100.0;
        if x <= target || done >= max {
            return (done, t.elapsed().as_secs_f64(), x);
        }
    }
}

#[test]
#[ignore]
fn warm_bench() {
    let boards = env("WARM_BENCH_BOARDS", "Ks7h2d5c,Ks7h2dQh,Ks7h2d7d");
    let sizes: Vec<f64> = env("WARM_BENCH_SIZES", "25,33,50,75,125")
        .split(',')
        .map(|s| s.trim().parse().unwrap())
        .collect();
    let target: f64 = env("WARM_BENCH_TARGET", "0.15").parse().unwrap();
    // each variant: clock, then the factor on the carried regrets ("n":
    // clock / the source's clock), as "20:1" or "20:n"
    let clocks: Vec<(u32, Option<f32>)> = env("WARM_BENCH_CLOCKS", "20:1")
        .split(',')
        .map(|s| {
            let (c, k) = s.trim().split_once(':').unwrap_or((s.trim(), "1"));
            (c.parse().unwrap(), k.parse().ok())
        })
        .collect();
    let start = |s: &mut Solver, from: &WarmSource, v: (u32, Option<f32>)| {
        // clock 9999: go on from the source's own clock
        let clock = if v.0 == 9999 { from.clock() } else { v.0 };
        let st = s.warm_start(from, clock).unwrap();
        s.scale_regrets(v.1.unwrap_or(v.0 as f32 / from.clock().max(1) as f32));
        st
    };
    let player: usize = env("WARM_BENCH_PLAYER", "1").parse().unwrap();
    let far = env("WARM_BENCH_FAR", "0") == "1";
    let storage = Storage::Compressed;
    let mut totals = vec![(0u32, 0f64); clocks.len() + 1];
    for board in boards.split(',') {
        let mut cold: Vec<(u32, f64)> = Vec::new();
        let mut sources: Vec<WarmSource> = Vec::new();
        for &size in &sizes {
            let sp = spot(board, player, size);
            let mut s = Solver::with_storage(sp.clone(), storage);
            let (n, secs, x) = run(&mut s, target, 3000);
            println!(
                "{board} {size}%: {} nodes, cold {n} rounds {secs:.1} s ({x:.3}%)",
                sp.tree.nodes.len()
            );
            cold.push((n, secs));
            sources.push(s.into_warm_source());
        }
        for (ci, &clock) in clocks.iter().enumerate() {
            for k in 1..sizes.len() {
                let mut s = Solver::with_storage(spot(board, player, sizes[k]), storage);
                let t = Instant::now();
                let st = start(&mut s, &sources[k - 1], clock);
                let copy = t.elapsed().as_secs_f64();
                let (n, secs, x) = run(&mut s, target, 3000);
                println!(
                    "{board} {}% from {}%, clock {clock:?}: {n} rounds {:.1} s ({x:.3}%), carried {:.0}% in {copy:.2} s | cold {} rounds {:.1} s",
                    sizes[k],
                    sizes[k - 1],
                    secs + copy,
                    st.share * 100.0,
                    cold[k].0,
                    cold[k].1
                );
                totals[ci + 1].0 += n;
                totals[ci + 1].1 += secs + copy;
                if ci == 0 {
                    totals[0].0 += cold[k].0;
                    totals[0].1 += cold[k].1;
                }
            }
        }
        if far {
            for (k, j) in [(sizes.len() - 1, 0), (0, sizes.len() - 1)] {
                let mut s = Solver::with_storage(spot(board, player, sizes[k]), storage);
                let st = start(&mut s, &sources[j], *clocks.last().unwrap());
                let (n, secs, x) = run(&mut s, target, 3000);
                println!(
                    "{board} {}% from FAR {}%, clock {:?}: {n} rounds {secs:.1} s ({x:.3}%), carried {:.0}% | cold {} rounds {:.1} s",
                    sizes[k],
                    sizes[j],
                    clocks.last().unwrap(),
                    st.share * 100.0,
                    cold[k].0,
                    cold[k].1
                );
            }
        }
    }
    println!("TOTAL cold: {} rounds {:.1} s", totals[0].0, totals[0].1);
    for (ci, &clock) in clocks.iter().enumerate() {
        println!(
            "TOTAL warm, clock {clock:?}: {} rounds {:.1} s",
            totals[ci + 1].0,
            totals[ci + 1].1
        );
    }
}
