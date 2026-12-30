#![cfg(feature = "card")]
//! What suit isomorphism saves on three-player flops: every spot is solved
//! with every branch swept, then with one of each group of equivalent turn
//! and river cards. Manual benchmark, on a card nobody else is using:
//!
//! cargo test --release --features gpu -p solver --test multiway_gpu_bench -- --ignored --nocapture
//!
//! MW_BENCH_POOL=N takes the first N examples the pool generator would draw
//! (mix 4) for a card cap of MW_BENCH_CAP_GB (default 8) instead of the named
//! boards. MW_BENCH_ROUNDS (default 60) rounds are run each way.

use std::{sync::Arc, time::Instant};

use solver::{
    datagen, datagen3,
    datagen_mix::Book,
    multiway::{
        gpu::{MwGpuOptions, MwGpuSolver},
        MwSpot, MwSpotConfig, NP,
    },
    Algorithm,
};

const R0: &str = "22+,A2s+,K9s+,Q9s+,J9s+,T8s+,97s+,87s,76s,65s,ATo+,KTo+,QJo";
const R1: &str = "22-JJ,A2s-AJs,KTs+,QTs+,JTs,T9s,98s,87s,76s,ATo-AQo,KJo+";
const R2: &str = "22-TT,A2s-ATs,K8s+,Q8s+,J8s+,T8s+,97s+,86s+,75s+,64s+,54s,A8o-AJo,KTo+,QTo+,JTo";

fn setting(name: &str, default: f64) -> f64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

struct Measured {
    ms: f64,
    pct: f64,
    evs: [Vec<f32>; NP],
    what: String,
}

fn measure(spot: &Arc<MwSpot>, no_isomorphism: bool, rounds: u32) -> Result<Measured, String> {
    // The generator's share of the card: a plan that fills it further may
    // spill into system memory, and the larger tree would look slower still.
    let budget_bytes = if std::env::var_os("SOLVER_GPU_MEM_GB").is_some() {
        None
    } else {
        let (free, total) = solver::gpu::vram_info_mb().ok_or("no graphics card answers")?;
        Some(datagen3::plan_budget(free, total, 0.0))
    };
    let opts = MwGpuOptions {
        no_isomorphism,
        budget_bytes,
        ..Default::default()
    };
    let mut g = MwGpuSolver::with_options(spot.clone(), Algorithm::Dcfr, &opts)?;
    // The first round compiles, the second captures the graphs.
    for _ in 0..2 {
        g.iterate()?;
        g.synchronize()?;
    }
    let t = Instant::now();
    while g.iteration < rounds {
        g.iterate()?;
        g.synchronize()?;
    }
    let ms = t.elapsed().as_secs_f64() * 1e3 / (rounds - 2) as f64;
    let pct = g.progress(0.0)?.exploit_pct_pot;
    let (_, evs) = g.root_values_all()?;
    let what = g.describe();
    Ok(Measured { ms, pct, evs, what })
}

fn spots() -> Vec<(String, MwSpotConfig)> {
    let pool = setting("MW_BENCH_POOL", 0.0) as u32;
    if pool == 0 {
        return ["Ks9d4c", "Ks9s4c", "Ks9s4s", "7c7dAh", "7c7dAc", "7c7d7h"]
            .into_iter()
            .map(|board| {
                let config = MwSpotConfig {
                    board: board.into(),
                    ranges: [R0, R1, R2].map(String::from),
                    tree: datagen3::menu_tree3(9.0, 97.0, 0.05, 3.0),
                    seats: None,
                };
                (board.into(), config)
            })
            .collect();
    }
    let book = Book::built_in();
    let mix = (book.mixes.iter())
        .find(|(_, m)| m.players == 3)
        .map(|(&id, _)| id)
        .expect("a three-player mix");
    let cap = setting("MW_BENCH_CAP_GB", 8.0);
    let job = datagen::mix_job("multiway-gpu-bench", mix, 0);
    (0..pool)
        .map(|index| {
            let (ex, _) = book.sized_inputs3(mix, job, index, Some(cap)).unwrap();
            (format!("{} {}", ex.board, ex.pot_type), ex.spot_config())
        })
        .collect()
}

#[test]
#[ignore = "benchmark: needs a CUDA device to itself"]
fn bench_suit_isomorphism() {
    let rounds = setting("MW_BENCH_ROUNDS", 60.0).max(3.0) as u32;
    let (mut before, mut after) = (0.0, 0.0);
    for (name, config) in spots() {
        let spot = Arc::new(MwSpot::new(config).unwrap());
        // One GPU job at a time on this machine (generators, other tests).
        let _turn = solver::gpu_turn::take();
        println!("{name}: {} suit swaps", spot.suit_perms.len() - 1);
        let run = |no_iso: bool| match measure(&spot, no_iso, rounds) {
            Ok(m) => {
                println!(
                    "  {:8.1} ms a round, {:.3}% of pot, {}",
                    m.ms, m.pct, m.what
                );
                Some(m)
            }
            Err(e) => {
                println!("  {e}");
                None
            }
        };
        let (Some(full), Some(iso)) = (run(true), run(false)) else {
            continue;
        };
        // Root values are per unit of the opponents' hands: compare them as
        // class values, in pots, the way the pool's checker does.
        let [a, b] = [&full, &iso].map(|m| datagen3::class_values(&spot, &m.evs));
        let (mean, most) = datagen3::compare_values3(&a, &b);
        println!(
            "  {:.2} times faster; values differ by {mean:.5} of the pot on average, {most:.5} at most",
            full.ms / iso.ms
        );
        before += full.ms;
        after += iso.ms;
    }
    println!("all spots: {:.2} times faster", before / after);
}

#[test]
#[ignore = "profile: needs a CUDA device to itself"]
fn bench_mw_profile() {
    let board = std::env::var("MW_BENCH_BOARD").unwrap_or_else(|_| "7c7d7h".into());
    let config = MwSpotConfig {
        board: board.clone(),
        ranges: [R0, R1, R2].map(String::from),
        tree: datagen3::menu_tree3(9.0, 97.0, 0.05, 3.0),
        seats: None,
    };
    let spot = Arc::new(MwSpot::new(config).unwrap());
    let _turn = solver::gpu_turn::take();
    let mut g = MwGpuSolver::with_options(spot, Algorithm::Dcfr, &MwGpuOptions::default())
        .expect("build multiway GPU solver");
    println!("{board}: {}", g.describe());

    // 2 warm/capture rounds + 5 async CUDA-graph rounds for true ms/round.
    for _ in 0..2 {
        g.iterate().unwrap();
        g.synchronize().unwrap();
    }
    let t = Instant::now();
    for _ in 0..5 {
        g.iterate().unwrap();
    }
    g.synchronize().unwrap();
    println!(
        "async CUDA-graph: {:.1} ms/round",
        t.elapsed().as_secs_f64() * 1e3 / 5.0
    );

    // 1 warm + 1 capture + 3 graphed exploitability checks.
    let _ = g.exploitability().unwrap();
    let _ = g.exploitability().unwrap();
    let t = Instant::now();
    for _ in 0..3 {
        let _ = g.exploitability().unwrap();
    }
    println!(
        "exploitability ({}, graphed): {:.1} ms/check",
        g.eval_mode_label(),
        t.elapsed().as_secs_f64() * 1e3 / 3.0
    );

    // 1 sync-per-launch profiled exploitability check.
    g.set_profiling(true);
    let _ = g.exploitability().unwrap();
    g.synchronize().unwrap();
    let eprof = g.profile();
    let etotal: f64 = eprof.iter().map(|x| x.1).sum();
    println!("--- exploitability kernel profile (1 check, sync-per-launch) ---");
    for (name, secs, launches) in eprof {
        println!(
            "{name:>14}: {:7.1} ms ({:4.1}%)  {:5} launches",
            secs * 1e3,
            secs / etotal * 100.0,
            launches
        );
    }

    // 3 sync-per-launch profiled rounds for kernel proportions.
    g.set_profiling(true);
    for _ in 0..3 {
        g.iterate().unwrap();
    }
    g.synchronize().unwrap();
    let prof = g.profile();
    let total: f64 = prof.iter().map(|x| x.1).sum();
    println!("--- kernel profile (3 rounds, sync-per-launch) ---");
    for (name, secs, launches) in prof {
        println!(
            "{name:>14}: {:7.1} ms ({:4.1}%)  {:5} launches",
            secs * 1e3,
            secs / total * 100.0,
            launches
        );
    }
}
