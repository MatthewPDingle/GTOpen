//! Record how a solve's accuracy moves round by round and what the rounds,
//! the accuracy checks and the downloads cost, to judge WHEN a solve should
//! check its accuracy (`check_plan.rs`). A check never changes the solve, so
//! one densely checked run answers for every way of timing the checks:
//! `tools/research/check_timing.py` plays them on the recording.
//!
//! cargo run --release --features gpu -p solver --example check_trace -- preflop config.json out.jsonl [every] [max rounds] [stop gap]
//! cargo run --release --features gpu -p solver --example check_trace -- postflop spot.json out.jsonl [every] [max rounds] [stop %]
//! cargo run --release -p solver --example check_trace -- replay cost first grid target[,target] recording.jsonl [recording.jsonl ...]
//! Env: TRACE_BOARD (postflop: another board), TRACE_CPU=1 (stay on the processor),
//!      TRACE_BUDGET_MB (preflop: a smaller card, for large-game mode),
//!      TRACE_SWITCH_EVERY (preflop: rounds between looks at the sample share, default 50).
//! Takes the card's turn itself, for the solve alone.
use std::{io::Write, sync::Arc, time::Instant};

use solver::{gpu_turn::GpuTurn, Solver, Spot, SpotConfig, Storage};

struct Out(std::io::BufWriter<std::fs::File>);
impl Out {
    fn line(&mut self, v: serde_json::Value) {
        writeln!(self.0, "{v}").unwrap();
    }
}

fn number<T: std::str::FromStr>(args: &[String], i: usize, default: T) -> T {
    args.get(i).and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn turn(cpu: bool) -> Option<GpuTurn> {
    (!cpu).then(solver::gpu_turn::take)
}

fn postflop(args: &[String]) {
    let mut cfg: SpotConfig =
        serde_json::from_str(&std::fs::read_to_string(&args[2]).expect("spot file")).expect("spot");
    if let Some(board) = env("TRACE_BOARD") {
        cfg.board = board;
    }
    let every: u32 = number(args, 4, 1);
    let max: u32 = number(args, 5, 600);
    let stop: f64 = number(args, 6, 0.1);
    let cpu = env("TRACE_CPU").is_some() || cfg!(not(feature = "gpu"));
    let mut out = Out(std::io::BufWriter::new(
        std::fs::File::create(&args[3]).expect("out file"),
    ));
    let mut s = Solver::with_storage(Arc::new(Spot::new(cfg).expect("build")), Storage::F32);
    let pot = s.spot.tree.config.starting_pot;
    out.line(
        serde_json::json!({"event": "game", "kind": "postflop", "board": s.spot.config.board,
        "nodes": s.spot.tree.nodes.len(), "cpu": cpu}),
    );
    let _turn = turn(cpu);
    #[cfg(feature = "gpu")]
    let mut gpu = (!cpu).then(|| solver::gpu::GpuSolver::new(&s).expect("card"));
    #[cfg(feature = "gpu")]
    if let Some(g) = gpu.as_mut() {
        // the first of each compiles and warms up; leave that out of the times
        let _ = g.exploitability(&s);
        let _ = g.exploitability(&s);
        g.synchronize().unwrap();
    }
    for round in 1..=max {
        let t = Instant::now();
        #[cfg(feature = "gpu")]
        match gpu.as_mut() {
            Some(g) => {
                g.iterate().unwrap();
                g.synchronize().unwrap();
            }
            None => s.iterate(),
        }
        #[cfg(not(feature = "gpu"))]
        s.iterate();
        out.line(serde_json::json!({"event": "round", "round": round, "seconds": t.elapsed().as_secs_f64()}));
        if round % every != 0 {
            continue;
        }
        let t = Instant::now();
        #[cfg(feature = "gpu")]
        let e = match gpu.as_mut() {
            Some(g) => g.exploitability(&s).unwrap(),
            None => s.exploitability(),
        };
        #[cfg(not(feature = "gpu"))]
        let e = s.exploitability();
        let gap = e / pot * 100.0;
        out.line(serde_json::json!({"event": "check", "round": round, "gap": gap, "seconds": t.elapsed().as_secs_f64()}));
        if gap <= stop {
            break;
        }
    }
    #[cfg(feature = "gpu")]
    if let Some(g) = gpu.as_mut() {
        for _ in 0..3 {
            let t = Instant::now();
            g.sync_to_cpu(&mut s).unwrap();
            out.line(
                serde_json::json!({"event": "download", "seconds": t.elapsed().as_secs_f64()}),
            );
        }
    }
}

fn preflop(args: &[String]) {
    use solver::preflop::{equity::EquityTable, PreflopConfig, PreflopSolver};
    let cfg: PreflopConfig =
        serde_json::from_str(&std::fs::read_to_string(&args[2]).expect("config file"))
            .expect("config");
    let every: u32 = number(args, 4, 10);
    let max: u32 = number(args, 5, 2000);
    let stop: f64 = number(args, 6, 0.004);
    let cpu = env("TRACE_CPU").is_some() || cfg!(not(feature = "gpu"));
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../cache/preflop_eq169.bin");
    let data = std::fs::read(path).expect("equity table");
    let eq = Arc::new(EquityTable::load_or_build(
        path,
        u32::from_le_bytes(data[..4].try_into().unwrap()),
    ));
    let mut out = Out(std::io::BufWriter::new(
        std::fs::File::create(&args[3]).expect("out file"),
    ));
    let mut s = PreflopSolver::new(cfg, eq).expect("build");
    out.line(
        serde_json::json!({"event": "game", "kind": "preflop", "nodes": s.nodes.len(), "cpu": cpu}),
    );
    let _turn = turn(cpu);
    if cpu {
        for round in 1..=max {
            let t = Instant::now();
            s.iterate();
            let refresh = s.leaf_refresh_due(round);
            out.line(serde_json::json!({"event": "round", "round": round, "seconds": t.elapsed().as_secs_f64(), "refresh": refresh}));
            if round % every != 0 {
                continue;
            }
            let t = Instant::now();
            s.leaf_measure_begin();
            let leaf = t.elapsed().as_secs_f64();
            let gap = s.gaps_and_evs().0.iter().sum::<f64>();
            s.leaf_measure_end();
            out.line(serde_json::json!({"event": "check", "round": round, "gap": gap, "leaf_seconds": leaf,
                "seconds": t.elapsed().as_secs_f64()}));
            if gap < stop {
                break;
            }
        }
    }
    #[cfg(feature = "gpu")]
    if !cpu {
        use solver::preflop::gpu::{PreflopGpu, LEARN_SAMPLES, LEARN_SEED, ROTATE_ABOVE_GAP};
        let switch_every: u32 = env("TRACE_SWITCH_EVERY")
            .and_then(|v| v.parse().ok())
            .unwrap_or(50);
        let budget = env("TRACE_BUDGET_MB")
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| {
                let (free, _) = solver::gpu::vram_info_mb().expect("no CUDA card");
                free.saturating_sub(512)
            });
        let (mut g, selection) = PreflopGpu::new_throughput(&s, budget).expect("card");
        let rotates = g
            .learn_on_samples(&s, LEARN_SAMPLES, LEARN_SEED)
            .and_then(|()| g.set_rotating(true));
        out.line(serde_json::json!({"event": "engine", "selection": selection, "rotates": rotates.is_ok()}));
        let mut iteration = 0u32;
        let mut synced;
        for round in 1..=max {
            let t = Instant::now();
            assert!(g.try_iterate_counter(&mut iteration, None).expect("round"));
            let seconds = t.elapsed().as_secs_f64();
            synced = false;
            // the refreshes, as `pf_solve` in the server runs them
            let t = Instant::now();
            let mut refresh = false;
            if s.leaf_refresh_due(iteration) {
                refresh = true;
                if !g.refresh_leaf_on_gpu(&mut s, iteration).expect("refresh") {
                    g.sync_to_cpu(&mut s).expect("sync");
                    s.iteration = iteration;
                    synced = true;
                    s.refresh_leaf_values();
                    g.upload_leaf_corr(&s).expect("upload");
                }
            }
            if g.has_leaf3() && s.leaf3_refresh_due(iteration) {
                refresh = true;
                if !g
                    .refresh_leaf3_on_gpu(&mut s, iteration)
                    .expect("refresh 3")
                {
                    if !synced {
                        g.sync_to_cpu(&mut s).expect("sync");
                        g.sync_leaf_corr_to_cpu(&mut s).expect("sync corrections");
                        s.iteration = iteration;
                    }
                    s.refresh_leaf3_values();
                    g.upload_leaf3_corr(&s).expect("upload 3");
                }
            }
            out.line(serde_json::json!({"event": "round", "round": round, "seconds": seconds,
                "samples": g.learning_samples(), "refresh_seconds": refresh.then(|| t.elapsed().as_secs_f64())}));
            if round % every != 0 {
                continue;
            }
            let t = Instant::now();
            let on_card = g
                .leaf_measure_begin_on_gpu(&mut s, iteration)
                .expect("measure");
            if !on_card && s.leaf_terminals().is_some() {
                if s.leaf_values_stale_at(iteration) {
                    g.sync_to_cpu(&mut s).expect("sync");
                    s.iteration = iteration;
                }
                s.leaf_measure_begin();
                g.upload_leaf_corr(&s).expect("upload");
            }
            let leaf = t.elapsed().as_secs_f64();
            let gap = g.gaps_and_evs().expect("check").0.iter().sum::<f64>();
            if on_card {
                g.leaf_measure_end_on_gpu(&mut s).expect("measure end");
            } else if s.leaf_terminals().is_some() {
                s.leaf_measure_end();
                g.upload_leaf_corr(&s).expect("upload");
            }
            let seconds = t.elapsed().as_secs_f64();
            out.line(serde_json::json!({"event": "check", "round": round, "gap": gap, "leaf_seconds": leaf, "seconds": seconds}));
            if round % 50 == 0 {
                let t = Instant::now();
                g.sync_to_cpu(&mut s).expect("sync");
                g.sync_leaf_corr_to_cpu(&mut s).expect("sync corrections");
                s.iteration = iteration;
                out.line(serde_json::json!({"event": "download", "round": round, "seconds": t.elapsed().as_secs_f64()}));
            }
            if round % switch_every == 0 && g.can_rotate() {
                let share = gap >= ROTATE_ABOVE_GAP;
                if g.rotating() != share {
                    g.set_rotating(share).expect("sample share");
                    out.line(serde_json::json!({"event": "samples", "round": round, "samples": g.learning_samples()}));
                }
            }
            if gap < stop {
                break;
            }
        }
    }
}

/// Play the fixed spacings and a `CheckPlan` on recordings: seconds until a
/// check meets each target, against a solve that knows the round.
fn replay(args: &[String]) {
    use solver::check_plan::CheckPlan;
    let cost: f64 = number(args, 2, 1.0);
    let first: u32 = number(args, 3, 10);
    let grid: u32 = number(args, 4, 1);
    let targets: Vec<f64> = args[5].split(',').map(|t| t.parse().unwrap()).collect();
    let switch: f64 = env("REPLAY_MARK")
        .and_then(|v| v.parse().ok())
        .unwrap_or(f64::MAX);
    let mut sums: Vec<(String, f64, f64, f64, usize)> = Vec::new();
    for file in &args[6..] {
        let (mut rounds, mut gaps, mut checks) = (vec![0.0f64], Vec::new(), Vec::new());
        for l in std::fs::read_to_string(file).expect("recording").lines() {
            // a recording cut short ends in half a line
            let Ok(v) = serde_json::from_str::<serde_json::Value>(l) else {
                break;
            };
            let seconds = v["seconds"].as_f64().unwrap_or(0.0);
            match v["event"].as_str().unwrap() {
                "round" => rounds.push(
                    rounds.last().unwrap() + seconds + v["refresh_seconds"].as_f64().unwrap_or(0.0),
                ),
                "check" => {
                    gaps.push((
                        v["round"].as_u64().unwrap() as u32,
                        v["gap"].as_f64().unwrap(),
                    ));
                    checks.push(seconds);
                }
                _ => {}
            }
        }
        let check = |round: u32| gaps.iter().position(|g| g.0 == round);
        let name = std::path::Path::new(file)
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .to_string();
        for &target in &targets {
            let Some(met) = gaps.iter().find(|g| g.1 <= target) else {
                continue;
            };
            let ideal = rounds[met.0 as usize] + checks[check(met.0).unwrap()];
            let marks: Vec<f64> = [switch, target]
                .into_iter()
                .filter(|&m| m < f64::MAX && m >= target)
                .collect();
            let mut row = format!("{name:24} {target:6} meets it at {:5}", met.0);
            for (label, every) in [
                ("every 10", Some(10)),
                ("every 20", Some(20)),
                ("every 50", Some(50)),
                ("plan", None),
            ] {
                let mut plan = CheckPlan::new(0, &marks, cost, first, grid).every(every);
                let (mut spent, mut n, mut end) = (0.0, 0, None);
                for round in 1..rounds.len() as u32 {
                    if !plan.due(round) {
                        continue;
                    }
                    let Some(i) = check(round) else {
                        panic!("no check recorded at round {round}")
                    };
                    spent += checks[i];
                    n += 1;
                    if gaps[i].1 <= target {
                        end = Some((round, gaps[i].1));
                        break;
                    }
                    plan.measured(round, gaps[i].1);
                }
                let Some((round, gap)) = end else {
                    row += &format!(" | {label}: beyond the recording");
                    continue;
                };
                let all = rounds[round as usize] + spent;
                row += &format!(" | {label}: {round} {n:2}x {:.3}", all / ideal);
                match sums.iter_mut().find(|s| s.0 == label) {
                    Some(s) => {
                        s.1 += all / ideal;
                        s.2 += gap / target;
                        s.3 += n as f64;
                        s.4 += 1;
                    }
                    None => sums.push((label.into(), all / ideal, gap / target, n as f64, 1)),
                }
            }
            println!("{row}");
        }
    }
    for (label, time, gap, checks, n) in sums {
        let n = n as f64;
        println!("{label:9} time over the ideal {:.3}, end gap / target {:.2}, checks {:.1} ({n} solves)", time / n, gap / n, checks / n);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!(
            "usage: check_trace preflop|postflop config.json out.jsonl [every] [max rounds] [stop], or see the top of the file for replay"
        );
        std::process::exit(2);
    }
    match args[1].as_str() {
        "preflop" => preflop(&args),
        "postflop" => postflop(&args),
        "replay" => replay(&args),
        other => panic!("unknown kind {other}"),
    }
}
