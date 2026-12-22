//! Three-player postflop benchmark: solve a spot from a JSON
//! `MwSpotConfig` and report tree size, memory and per-iteration speed.
//!
//! Usage: multiway_bench <config.json> [iterations] [check_every]
//! Env: SOLVER_STORAGE=f32|i16 (default i16), SOLVER_ALGO=dcfr|cfr+|pcfr+,
//!      SOLVER_ISO=0, SOLVER_GPU=1 (with --features gpu), SOLVER_VERIFY=1
//!      (re-check the GPU result's exploitability on the CPU),
//!      SOLVER_GPU_STORAGE=f32|i16 and SOLVER_GPU_GROUP=<cards per group>
//!      (override the GPU memory plan), SOLVER_GPU_MEM_GB (device budget),
//!      SOLVER_TURN_CLUSTERS=N, SOLVER_RIVER_CLUSTERS=N, SOLVER_TWO_STAGE=1,
//!      SOLVER_COARSE_ITERS=N, SOLVER_PROFILE=1 (per-kernel times, without CUDA graphs).

use std::{sync::Arc, time::Instant};

use solver::{
    multiway::{MwSolver, MwSpot, MwSpotConfig},
    Algorithm, Storage,
};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cfg: MwSpotConfig =
        serde_json::from_str(&std::fs::read_to_string(&args[1]).expect("read config"))
            .expect("parse config");
    let iters: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(100);
    let check: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(25);
    let storage = match std::env::var("SOLVER_STORAGE").as_deref() {
        Ok("f32") => Storage::F32,
        _ => Storage::Compressed,
    };
    let algo = std::env::var("SOLVER_ALGO")
        .map(|s| Algorithm::parse(&s).unwrap())
        .unwrap_or(Algorithm::Dcfr);
    let t0 = Instant::now();
    let spot = Arc::new(MwSpot::new(cfg).expect("build spot"));
    let e: u64 = spot.tree.data_size.iter().sum();
    println!(
        "built in {:.2}s: {} nodes, {} action nodes, {} arena entries, hands {:?}, suit perms {}",
        t0.elapsed().as_secs_f64(),
        spot.tree.nodes.len(),
        spot.num_action_nodes(),
        e,
        spot.hands.iter().map(|h| h.len()).collect::<Vec<_>>(),
        spot.suit_perms.len()
    );
    println!(
        "arenas: f32 {:.2} GB, compressed {:.2} GB",
        spot.arena_bytes(Storage::F32) as f64 / 1e9,
        spot.arena_bytes(Storage::Compressed) as f64 / 1e9
    );
    #[cfg(feature = "gpu")]
    if std::env::var("SOLVER_GPU").as_deref() == Ok("1") {
        let (full, min) = solver::multiway::gpu::estimate_device_bytes(&spot, algo);
        println!(
            "gpu estimate: {:.2} GB resident f32, {:.2} GB minimum",
            full as f64 / 1e9,
            min as f64 / 1e9
        );
        let parse_opt_usize = |k: &str| {
            std::env::var(k)
                .ok()
                .and_then(|s| s.trim().parse::<usize>().ok())
                .filter(|&v| v > 0)
        };
        let two_stage = matches!(
            std::env::var("SOLVER_TWO_STAGE").as_deref(),
            Ok("1") | Ok("true")
        ) && spot.tree.root_street < 2
            && iters > 1;
        let opts = solver::multiway::gpu::MwGpuOptions {
            storage: match std::env::var("SOLVER_GPU_STORAGE").as_deref() {
                Ok("f32") => Some(Storage::F32),
                Ok("i16") => Some(Storage::Compressed),
                _ => None,
            },
            budget_bytes: None,
            max_cards_per_group: std::env::var("SOLVER_GPU_GROUP")
                .ok()
                .and_then(|s| s.parse().ok()),
            turn_clusters: if two_stage {
                None
            } else {
                parse_opt_usize("SOLVER_TURN_CLUSTERS")
            },
            river_clusters: if two_stage {
                None
            } else {
                parse_opt_usize("SOLVER_RIVER_CLUSTERS")
            },
            ..Default::default()
        };
        let ti = Instant::now();
        let mut gpu = if two_stage {
            let coarse_iters = std::env::var("SOLVER_COARSE_ITERS")
                .ok()
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|&n| n > 0)
                .unwrap_or(solver::multiway::gpu::DEFAULT_WARM_START_COARSE_ITERS)
                .min(iters.saturating_sub(1))
                .max(1);
            let mut c_opts = solver::multiway::gpu::MwGpuOptions::two_stage_coarse(
                spot.tree.root_street,
                None,
            );
            if let Some(tc) = parse_opt_usize("SOLVER_TURN_CLUSTERS") {
                c_opts.turn_clusters = Some(tc);
            }
            if let Some(rc) = parse_opt_usize("SOLVER_RIVER_CLUSTERS") {
                c_opts.river_clusters = Some(rc);
            }
            let mut g1 = solver::multiway::gpu::MwGpuSolver::with_options(
                spot.clone(),
                algo,
                &c_opts,
            )
            .expect("gpu stage-1 init");
            println!(
                "gpu stage 1/2: {} ({coarse_iters} iters, init {:.1}s)",
                g1.describe(),
                ti.elapsed().as_secs_f64()
            );
            for _ in 0..coarse_iters {
                g1.iterate().expect("gpu stage-1 iterate");
            }
            g1.synchronize().expect("gpu stage-1 sync");
            let warm = g1.to_cpu_regrets().expect("gpu stage-1 to_cpu_regrets");
            drop(g1);
            solver::multiway::gpu::MwGpuSolver::from_solver_with(&warm, &opts)
                .expect("gpu stage-2 init")
        } else {
            solver::multiway::gpu::MwGpuSolver::with_options(spot.clone(), algo, &opts)
                .expect("gpu init")
        };
        println!(
            "gpu: {} (init {:.1}s)",
            gpu.describe(),
            ti.elapsed().as_secs_f64()
        );
        let profiling = std::env::var("SOLVER_PROFILE").as_deref() == Ok("1");
        gpu.set_profiling(profiling);
        let t = Instant::now();
        let mut solve_time = 0.0;
        for it in 1..=iters {
            let ti = Instant::now();
            gpu.iterate().expect("gpu iterate");
            gpu.synchronize().expect("gpu sync");
            solve_time += ti.elapsed().as_secs_f64();
            if it == 1 {
                println!("first iteration (includes JIT): {:.1} ms", solve_time * 1e3);
            }
            if it % check == 0 || it == iters {
                let te = Instant::now();
                let pr = gpu
                    .progress(t.elapsed().as_secs_f64())
                    .expect("gpu exploitability");
                println!(
                    "iter {:5} {:8.2}s  {:.2} ms/iter  exploit {:.3}% pot  gaps {:?}  (eval {:.0} ms)",
                    it,
                    pr.elapsed_secs,
                    solve_time * 1e3 / it as f64,
                    pr.exploit_pct_pot,
                    pr.gaps.map(|g| (g * 1000.0).round() / 1000.0),
                    te.elapsed().as_secs_f64() * 1e3
                );
            }
        }
        if profiling {
            println!("kernel profile (iterations and evaluations):");
            for (name, secs, n) in gpu.profile() {
                println!("  {name:16} {:9.1} ms  {n:7} launches", secs * 1e3);
            }
        }
        if std::env::var("SOLVER_VERIFY").as_deref() == Ok("1") {
            let s = gpu.to_cpu().expect("download");
            let pr = s.progress(0.0);
            println!(
                "cpu check of gpu arenas: exploit {:.3}% pot",
                pr.exploit_pct_pot
            );
        }
        return;
    }
    let mut s = MwSolver::new(spot, storage);
    s.algo = algo;
    s.use_isomorphism = std::env::var("SOLVER_ISO").as_deref() != Ok("0");
    let t = Instant::now();
    let mut solve_time = 0.0;
    for it in 1..=iters {
        let ti = Instant::now();
        s.iterate();
        solve_time += ti.elapsed().as_secs_f64();
        if it % check == 0 || it == iters {
            let pr = s.progress(t.elapsed().as_secs_f64());
            println!(
                "iter {:5} {:8.2}s  {:.1} ms/iter  exploit {:.3}% pot  gaps {:?}",
                it,
                pr.elapsed_secs,
                solve_time * 1e3 / it as f64,
                pr.exploit_pct_pot,
                pr.gaps.map(|g| (g * 1000.0).round() / 1000.0)
            );
        }
    }
}
