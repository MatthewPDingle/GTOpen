//! Record how a solve's accuracy moves round by round and what the rounds,
//! the accuracy checks and the downloads cost, to judge WHEN a solve should
//! check its accuracy (`check_plan.rs`). A check never changes the solve, so
//! one densely checked run answers for every way of timing the checks:
//! `tools/research/check_timing.py` plays them on the recording.
//!
//! cargo run --release --features gpu -p solver --example check_trace -- preflop config.json out.jsonl [every] [max rounds] [stop gap]
//! cargo run --release --features gpu -p solver --example check_trace -- postflop spot.json out.jsonl [every] [max rounds] [stop %]
//! cargo run --release -p solver --example check_trace -- replay every first target[,target] recording.jsonl [recording.jsonl ...]
//! Env: TRACE_BOARD (postflop: another board), TRACE_CPU=1 (stay on the processor),
//!      TRACE_BUDGET_MB (preflop: a smaller card, for large-game mode),
//!      TRACE_SWITCH_EVERY (preflop: rounds between looks at the sample share, default 50),
//!      TRACE_DECK=1 (preflop: pots of three on the sample deals, as in a game from before
//!      January 2027), GTOPEN_FULL_SAMPLES=1 (preflop on the processor: every round on all deals).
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
    let cpu = env("TRACE_CPU").is_some() || cfg!(not(feature = "card"));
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
    #[cfg(feature = "card")]
    let mut gpu = (!cpu).then(|| solver::gpu::GpuSolver::new(&s).expect("card"));
    #[cfg(feature = "card")]
    if let Some(g) = gpu.as_mut() {
        // the first of each compiles and warms up; leave that out of the times
        let _ = g.exploitability(&s);
        let _ = g.exploitability(&s);
        g.synchronize().unwrap();
    }
    for round in 1..=max {
        let t = Instant::now();
        #[cfg(feature = "card")]
        match gpu.as_mut() {
            Some(g) => {
                g.iterate().unwrap();
                g.synchronize().unwrap();
            }
            None => s.iterate(),
        }
        #[cfg(not(feature = "card"))]
        s.iterate();
        out.line(serde_json::json!({"event": "round", "round": round, "seconds": t.elapsed().as_secs_f64()}));
        if round % every != 0 {
            continue;
        }
        let t = Instant::now();
        #[cfg(feature = "card")]
        let e = match gpu.as_mut() {
            Some(g) => g.exploitability(&s).unwrap(),
            None => s.exploitability(),
        };
        #[cfg(not(feature = "card"))]
        let e = s.exploitability();
        let gap = e / pot * 100.0;
        out.line(serde_json::json!({"event": "check", "round": round, "gap": gap, "seconds": t.elapsed().as_secs_f64()}));
        if gap <= stop {
            break;
        }
    }
    #[cfg(feature = "card")]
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
    let cpu = env("TRACE_CPU").is_some() || cfg!(not(feature = "card"));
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
    if env("TRACE_DECK").is_none() {
        // as the app builds a new game
        s.set_multiway_equity_model(solver::preflop::three_way::MODEL)
            .expect("model");
    }
    out.line(
        serde_json::json!({"event": "game", "kind": "preflop", "nodes": s.nodes.len(), "cpu": cpu}),
    );
    let _turn = turn(cpu);
    if cpu {
        use solver::preflop::sample_steps::SampleSteps;
        let mut steps = std::env::var_os("GTOPEN_FULL_SAMPLES")
            .is_none()
            .then(|| SampleSteps::new(s.cfg.icm.is_some()));
        for round in 1..=max {
            s.learn_on(steps.as_ref());
            let t = Instant::now();
            s.iterate();
            let refresh = s.leaf_refresh_due(round);
            out.line(serde_json::json!({"event": "round", "round": round, "seconds": t.elapsed().as_secs_f64(),
                "samples": steps.as_ref().map(SampleSteps::samples), "refresh": refresh}));
            if round % every != 0 {
                continue;
            }
            let t = Instant::now();
            s.leaf_measure_begin();
            let leaf = t.elapsed().as_secs_f64();
            let gap = s.check_accuracy().0.iter().sum::<f64>();
            s.leaf_measure_end();
            out.line(serde_json::json!({"event": "check", "round": round, "gap": gap, "leaf_seconds": leaf,
                "seconds": t.elapsed().as_secs_f64()}));
            if gap < stop {
                break;
            }
            if let Some(steps) = &mut steps {
                steps.measured(round, gap);
            }
        }
    }
    #[cfg(feature = "card")]
    if !cpu {
        use solver::preflop::{
            gpu::{PreflopGpu, LEARN_SAMPLES, LEARN_SEED},
            sample_steps::SampleSteps,
        };
        let switch_every: u32 = env("TRACE_SWITCH_EVERY")
            .and_then(|v| v.parse().ok())
            .unwrap_or(50);
        let budget = env("TRACE_BUDGET_MB")
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| {
                let (free, _) = solver::gpu::vram_info_mb().expect("no graphics card");
                free.saturating_sub(512)
            });
        let (mut g, selection) = PreflopGpu::new_throughput(&s, budget).expect("card");
        let mut steps = SampleSteps::new(s.cfg.icm.is_some());
        let rotates = g
            .learn_on_samples(&s, LEARN_SAMPLES, LEARN_SEED)
            .and_then(|()| g.set_learning_samples(steps.samples()));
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
                let samples = steps.measured(round, gap);
                if g.learning_samples() != samples {
                    g.set_learning_samples(samples).expect("sample share");
                    out.line(serde_json::json!({"event": "samples", "round": round, "samples": g.learning_samples()}));
                }
            }
            if gap < stop {
                break;
            }
        }
    }
}

/// Play a plain spacing and a `CheckPlan` on it on recordings: the round a
/// solve ends at, its checks, and its time next to the plain spacing's.
fn replay(args: &[String]) {
    use solver::check_plan::CheckPlan;
    let every: u32 = number(args, 2, 10);
    let first: u32 = number(args, 3, 1);
    let targets: Vec<f64> = args[4].split(',').map(|t| t.parse().unwrap()).collect();
    let (mut time, mut same, mut solves) = (0.0, 0, 0);
    for file in &args[5..] {
        let (mut rounds, mut gaps) = (vec![0.0f64], std::collections::BTreeMap::new());
        let (mut checks, mut kind) = (0.0, String::new());
        for l in std::fs::read_to_string(file).expect("recording").lines() {
            // a recording cut short ends in half a line
            let Ok(v) = serde_json::from_str::<serde_json::Value>(l) else {
                break;
            };
            let seconds = v["seconds"].as_f64().unwrap_or(0.0);
            match v["event"].as_str().unwrap() {
                "game" => kind = v["kind"].as_str().unwrap_or("").to_string(),
                "round" => rounds.push(
                    rounds.last().unwrap() + seconds + v["refresh_seconds"].as_f64().unwrap_or(0.0),
                ),
                "check" => {
                    gaps.insert(
                        v["round"].as_u64().unwrap() as u32,
                        v["gap"].as_f64().unwrap(),
                    );
                    checks += seconds;
                }
                _ => {}
            }
        }
        let check = checks / gaps.len() as f64;
        let name = std::path::Path::new(file).file_stem().unwrap();
        for &target in &targets {
            // the round it ends at, its checks, its seconds
            let play = |mut plan: CheckPlan| {
                let mut n = 0;
                for round in 1..rounds.len() as u32 {
                    if plan.due(round) {
                        let gap = *gaps.get(&round)?;
                        n += 1;
                        if gap <= target {
                            return Some((round, n, rounds[round as usize] + n as f64 * check));
                        }
                        plan.measured(round, gap);
                    }
                }
                None
            };
            let plan = CheckPlan::new(0, target, every, first);
            let (Some(a), Some(b)) = (play(plan.clone().every(0, Some(every))), play(plan)) else {
                continue;
            };
            println!(
                "{:26} {kind:9} {target:6}: every {every}: round {:4}, {:2} checks | plan: round {:4}, {:2} checks, time {:.3}",
                name.to_string_lossy(), a.0, a.1, b.0, b.1, b.2 / a.2
            );
            time += b.2 / a.2;
            same += (a.0 == b.0) as u32;
            solves += 1;
        }
    }
    println!(
        "{solves} solves: the plan takes {:.3} of the time, {same} end at the same round",
        time / solves as f64
    );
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
