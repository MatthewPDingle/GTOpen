//! Time a Preflop Lab game on the CPU, the normal GPU plan or the GPU's
//! large-game mode, and fingerprint the solve so two runs can be compared
//! bit for bit.
//!
//! cargo run --release --features gpu -p solver --example large_game_bench -- config.json MODE [iterations] [parts]
//!   MODE  cpu | auto (what the app picks) | normal | large
//!   parts pins the large-game cut (2, 3, 4, 6, 8, 12, 16, ...)
//! Env: BENCH_BUDGET_MB (default: free graphics memory less 512 MB),
//!      BENCH_PIN=batch,cache (large mode: e.g. "32,true", to match a normal run's layout),
//!      BENCH_LEARN_SAMPLES=64 (learn on a rotating share of the 1,024 multiway samples;
//!      checks keep all of them), BENCH_LEARN_SEED (default 1),
//!      BENCH_CHECK_EVERY=N (a full accuracy check every N rounds, timed apart),
//!      BENCH_SAMPLE_STEPS=1 (with those: more of them from check to check, as the app),
//!      BENCH_CPU_CHECK=1 (also check the result on the processor),
//!      BENCH_LEAF_GPU=1 (refresh the learned nets on the card, as the app
//!      does when it can; otherwise on the processor),
//!      BENCH_SAVE=path.gtop (save the solved game, for preflop_compare).
use std::{sync::Arc, time::Instant};

use solver::preflop::{
    equity::EquityTable, gpu::PreflopGpu, sample_steps::SampleSteps, PreflopConfig, PreflopSolver,
};

fn fingerprint(s: &PreflopSolver) -> String {
    let (regrets, strategy) = s.arena_snapshot();
    let hash = regrets
        .iter()
        .chain(&strategy)
        .fold(0xcbf29ce484222325u64, |h, x| {
            x.to_bits()
                .to_le_bytes()
                .iter()
                .fold(h, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
        });
    format!("{hash:016x}")
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: large_game_bench config.json cpu|auto|normal|large [iterations] [parts]");
        std::process::exit(2);
    }
    let config: PreflopConfig =
        serde_json::from_str(&std::fs::read_to_string(&args[1]).expect("config file"))
            .expect("config json");
    let mode = args[2].as_str();
    let iterations: u32 = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(10);
    let parts: Option<usize> = args.get(4).and_then(|v| v.parse().ok());
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../cache/preflop_eq169.bin");
    let data = std::fs::read(path).expect("equity table");
    let eq = Arc::new(EquityTable::load_or_build(
        path,
        u32::from_le_bytes(data[..4].try_into().unwrap()),
    ));
    let t = Instant::now();
    let mut s = PreflopSolver::new(config, eq).expect("build");
    println!(
        "{}",
        serde_json::json!({"event": "built", "nodes": s.nodes.len(), "tables_mb": s.arena_mb(), "seconds": t.elapsed().as_secs_f64()})
    );

    if mode == "cpu" {
        let mut times = Vec::new();
        for _ in 0..iterations {
            let t = Instant::now();
            s.iterate();
            times.push(t.elapsed().as_secs_f64());
            println!(
                "{}",
                serde_json::json!({"event": "iteration", "engine": "cpu", "iteration": s.iteration, "seconds": times.last()})
            );
        }
        let t = Instant::now();
        let (gaps, evs) = s.gaps_and_evs();
        println!(
            "{}",
            serde_json::json!({"event": "done", "engine": "cpu", "iteration_seconds": times, "check_seconds": t.elapsed().as_secs_f64(),
            "gap_total": gaps.iter().sum::<f64>(), "gaps": gaps, "evs": evs, "fingerprint": fingerprint(&s)})
        );
        if let Ok(path) = std::env::var("BENCH_SAVE") {
            s.save_game(&path).expect("save");
        }
        return;
    }

    let (normal_least, large_least) = (
        solver::preflop::gpu::minimum_need_mb(&s),
        solver::preflop::gpu::large_need_mb(&s),
    );
    // One user of the card at a time, from the look at its free memory to
    // the last download.
    let turn = solver::gpu_turn::take();
    let budget: u64 = std::env::var("BENCH_BUDGET_MB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| {
            let (free, _) = solver::gpu::vram_info_mb().expect("no card");
            free.saturating_sub(512)
        });
    let pin: Option<(usize, bool)> = std::env::var("BENCH_PIN").ok().map(|v| {
        let (batch, cache) = v.split_once(',').expect("BENCH_PIN=batch,cache");
        (
            batch.trim().parse().expect("batch"),
            cache.trim().parse().expect("cache true|false"),
        )
    });
    println!(
        "{}",
        serde_json::json!({"event": "need", "budget_mb": budget,
        "normal_least_mb": normal_least, "large_least_mb": large_least})
    );
    let t = Instant::now();
    let (mut g, selection) = match mode {
        "auto" => {
            let (g, selection) = PreflopGpu::new_throughput(&s, budget).expect("gpu");
            (g, serde_json::to_value(&selection).unwrap())
        }
        "normal" => (
            PreflopGpu::new(&s, budget).expect("normal plan"),
            serde_json::json!("normal"),
        ),
        "large" => (
            PreflopGpu::new_large_pinned(&s, budget, parts, pin).expect("large-game mode"),
            serde_json::json!("large"),
        ),
        other => panic!("unknown mode {other}"),
    };
    println!(
        "{}",
        serde_json::json!({"event": "engine", "selection": selection, "large_game": g.large_game(),
        "multiway_batch": g.layout().0, "hu_equity_cache": g.layout().1, "seconds": t.elapsed().as_secs_f64()})
    );
    if let Some(samples) = std::env::var("BENCH_LEARN_SAMPLES")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
    {
        let seed = std::env::var("BENCH_LEARN_SEED")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1u64);
        g.learn_on_samples(&s, samples, seed)
            .expect("sample rotation");
        println!(
            "{}",
            serde_json::json!({"event": "rotation", "learning_samples": g.learning_samples(), "seed": seed})
        );
    }
    let check_every: Option<u32> = std::env::var("BENCH_CHECK_EVERY")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&n| n > 0);
    let mut check_plan = std::env::var("BENCH_CHECK_PLAN")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .map(|target| {
            let slow = s.leaf_terminals().is_some();
            solver::check_plan::CheckPlan::preflop(0, target, slow)
        });
    let mut steps = std::env::var_os("BENCH_SAMPLE_STEPS")
        .is_some()
        .then(|| SampleSteps::new(s.cfg.icm.is_some()));
    if let Some(steps) = steps.as_ref().filter(|_| g.can_rotate()) {
        g.set_learning_samples(steps.samples()).expect("samples");
    }
    let refresh_first = std::env::var_os("BENCH_REFRESH_FIRST").is_some();
    let leaf_gpu = std::env::var("BENCH_LEAF_GPU").is_ok();
    let (mut times, mut refreshes) = (Vec::new(), Vec::new());
    let (mut learning, mut checking) = (0f64, 0f64);
    for _ in 0..iterations {
        let t = Instant::now();
        g.iterate(&mut s).expect("iterate");
        times.push(t.elapsed().as_secs_f64());
        learning += times.last().unwrap();
        println!(
            "{}",
            serde_json::json!({"event": "iteration", "engine": mode, "iteration": s.iteration, "seconds": times.last()})
        );
        let maybe_refresh = |g: &mut PreflopGpu,
                             s: &mut PreflopSolver,
                             learning: &mut f64,
                             refreshes: &mut Vec<f64>| {
            let iteration = s.iteration;
            let two = if leaf_gpu && g.can_refresh_leaf_gpu(s) {
                s.leaf_refresh_due_gpu(iteration)
            } else {
                s.leaf_refresh_due(iteration)
            };
            let three = g.has_leaf3()
                && if leaf_gpu {
                    s.leaf3_refresh_due_gpu(iteration)
                } else {
                    s.leaf3_refresh_due(iteration)
                };
            if two || three {
                let t = Instant::now();
                let two_on_card = two
                    && leaf_gpu
                    && g.refresh_leaf_on_gpu(s, iteration)
                        .expect("refresh on the card");
                let two_seconds = t.elapsed().as_secs_f64();
                let three_on_card = three
                    && leaf_gpu
                    && g.refresh_leaf3_on_gpu(s, iteration)
                        .expect("three-player refresh on the card");
                let three_seconds = t.elapsed().as_secs_f64() - two_seconds;
                // what the card did not do: the host, after a download
                let (two_host, three_host) = (two && !two_on_card, three && !three_on_card);
                let mut host = serde_json::Value::Null;
                if two_host || three_host {
                    let t = Instant::now();
                    g.sync_to_cpu(s).expect("sync");
                    g.sync_leaf_corr_to_cpu(s).expect("sync");
                    let download = t.elapsed().as_secs_f64();
                    if two_host {
                        s.refresh_leaf_values();
                    }
                    let net = t.elapsed().as_secs_f64() - download;
                    if three_host {
                        s.refresh_leaf3_values();
                    }
                    let net3 = t.elapsed().as_secs_f64() - download - net;
                    g.upload_leaf_corr(s).expect("upload");
                    g.upload_leaf3_corr(s).expect("upload");
                    let upload = t.elapsed().as_secs_f64() - download - net - net3;
                    host = serde_json::json!({"download": download, "net": net, "net_steps": s.leaf_seconds(),
                        "three_player_net": net3, "upload": upload});
                }
                refreshes.push(t.elapsed().as_secs_f64());
                *learning += refreshes.last().unwrap();
                println!(
                    "{}",
                    serde_json::json!({"event": "refresh", "iteration": iteration, "seconds": refreshes.last(),
                    "leaf_drift_bb": g.last_leaf_drift_bb(),
                    "card": {"net": two_on_card.then_some(two_seconds), "three_player_net": three_on_card.then_some(three_seconds)},
                    "host": host})
                );
            }
        };
        if refresh_first {
            maybe_refresh(&mut g, &mut s, &mut learning, &mut refreshes);
        }
        // the app's accuracy check, on every sample; its time is kept apart from learning
        let check_now = check_plan.as_ref().map_or_else(
            || check_every.is_some_and(|n| s.iteration % n == 0),
            |p| p.due(s.iteration),
        );
        if check_now {
            let t = Instant::now();
            let (gaps, _) = g.gaps_and_evs().expect("evaluate");
            let seconds = t.elapsed().as_secs_f64();
            checking += seconds;
            let total = gaps.iter().sum::<f64>();
            if let Some(plan) = check_plan.as_mut() {
                plan.measured(s.iteration, total);
            }
            println!(
                "{}",
                serde_json::json!({"event": "check", "iteration": s.iteration, "gap_total": total,
                "gaps": gaps, "seconds": seconds, "learning_seconds": learning, "checking_seconds": checking,
                "learning_samples": g.learning_samples()})
            );
            if let Some(steps) = &mut steps {
                let want = steps.measured(s.iteration, total);
                if g.can_rotate() && g.learning_samples() != want {
                    g.set_learning_samples(want).expect("samples");
                    println!(
                        "{}",
                        serde_json::json!({"event": "sample_share", "iteration": s.iteration, "gap_total": total,
                        "learning_samples": g.learning_samples()})
                    );
                }
            }
        }
        // learned flop values, on the app's schedule: on the card, or on the
        // host from the device's averages
        if !refresh_first {
            maybe_refresh(&mut g, &mut s, &mut learning, &mut refreshes);
        }
    }
    let t = Instant::now();
    let (gaps, evs) = g.gaps_and_evs().expect("evaluate");
    let first_check = t.elapsed().as_secs_f64();
    let t = Instant::now();
    g.gaps_and_evs().expect("evaluate");
    let check = t.elapsed().as_secs_f64();
    g.sync_to_cpu(&mut s).expect("sync");
    drop(turn);
    println!(
        "{}",
        serde_json::json!({"event": "done", "engine": mode, "large_game": g.large_game(),
        "multiway_batch": g.layout().0, "hu_equity_cache": g.layout().1,
        "iteration_seconds": times, "refresh_seconds": refreshes, "first_check_seconds": first_check, "check_seconds": check,
        "learning_samples": g.learning_samples(), "learning_seconds": learning,
        "gap_total": gaps.iter().sum::<f64>(), "gaps": gaps, "evs": evs, "fingerprint": fingerprint(&s)})
    );
    // the processor's own check of the same strategies, on every sample: it must agree with the card's
    if std::env::var("BENCH_CPU_CHECK").is_ok() {
        let t = Instant::now();
        let (gaps, evs) = s.gaps_and_evs();
        println!(
            "{}",
            serde_json::json!({"event": "cpu_check", "seconds": t.elapsed().as_secs_f64(),
            "gap_total": gaps.iter().sum::<f64>(), "gaps": gaps, "evs": evs})
        );
    }
    if let Ok(path) = std::env::var("BENCH_SAVE") {
        s.save_game(&path).expect("save");
        println!("{}", serde_json::json!({"event": "saved", "path": path}));
    }
}
