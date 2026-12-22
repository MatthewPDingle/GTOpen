//! (trial) time to target on the card, everything visited against idle
//! branches left out.
#![cfg(feature = "gpu")]
use std::{sync::Arc, time::Instant};

use solver::{
    gpu::GpuSolver,
    tree::{parse_sizes, StreetSizing},
    Solver, Spot, SpotConfig, Storage,
};

const V3: &str = "88+,A2s-A5s,ATs+,KTs+,QTs+,JTs,T9s,98s,AJo+,KQo";
const W3: &str =
    "22-JJ,A2s-A9s,ATs-AQs,K9s-KQs,Q9s-QJs,J9s-JTs,T8s-T9s,97s-98s,87s,76s,65s,ATo-AQo,KJo-KQo";

fn env(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

/// name, menu, stack, 3-bet pot
const SPOTS: [(&str, &str, f64, bool); 6] = [
    ("lean", "33 75/60|75/60|75/60", 600.0, false),
    (
        "three-3bet",
        "33 75 125/60|33 75 125/60|33 75 125/60",
        200.0,
        true,
    ),
    (
        "five-3bet",
        "25 50 75 100 150/60|25 50 75 100 150/60|25 50 75 100 150/60",
        200.0,
        true,
    ),
    (
        "mixed",
        "33 75 125/60|75 125/60|33 75 125 200/60",
        600.0,
        false,
    ),
    (
        "four",
        "25 50 75 125/60|50 75 125/60|50 75 125/60",
        400.0,
        false,
    ),
    (
        "three",
        "33 75 125/60|33 75 125/60|33 75 125/60",
        600.0,
        false,
    ),
];

fn spot(board: &str, menu: &str, stack: f64, three: bool) -> Arc<Spot> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../bench_spot.json");
    let mut cfg: SpotConfig =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    cfg.board = board.into();
    if three {
        cfg.range_oop = V3.into();
        cfg.range_ip = W3.into();
    }
    let street = |text: &str| {
        let (bet, raise) = text.split_once('/').unwrap();
        StreetSizing {
            bet: parse_sizes(bet).unwrap(),
            raise: parse_sizes(raise).unwrap(),
            donk: vec![],
        }
    };
    let streets: Vec<StreetSizing> = menu.split('|').map(street).collect();
    let streets: [StreetSizing; 3] = streets.try_into().unwrap();
    cfg.tree.effective_stack = stack;
    cfg.tree.max_raises = 3;
    cfg.tree.allin_threshold = 0.67;
    cfg.tree.oop = streets.clone();
    cfg.tree.ip = streets;
    Arc::new(Spot::new(cfg).unwrap())
}

#[test]
#[ignore]
fn idle_bench() {
    let targets: Vec<f64> = env("TARGETS", "1,0.5,0.3,0.2")
        .split(',')
        .map(|x| x.parse().unwrap())
        .collect();
    let every = 10u32;
    let names = env("SPOTS", "lean,three-3bet,five-3bet");
    let ways = env("WAYS", "0,1e-5,0,1e-5");
    let spots: Vec<_> = env("BOARDS", "Ks7h2d,9h8h6d")
        .split(',')
        .flat_map(|b| {
            SPOTS
                .iter()
                .filter(|s| names.split(',').any(|n| n == s.0))
                .map(|s| (format!("{b} {}", s.0), spot(b, s.1, s.2, s.3)))
                .collect::<Vec<_>>()
        })
        .collect();
    let turn = solver::gpu_turn::take();
    println!("got the card");
    for (name, spot) in &spots {
        println!("== {name}: {} nodes", spot.tree.nodes.len());
        let mut base: Vec<f64> = vec![];
        for way in ways.split(',') {
            // SAFETY: one test, one thread
            unsafe { std::env::set_var("GTOPEN_IDLE", way) };
            let s = Solver::with_storage(spot.clone(), Storage::Compressed);
            let mut gpu = match GpuSolver::new(&s) {
                Ok(g) => g,
                Err(e) => {
                    println!("  {way}: {e}");
                    continue;
                }
            };
            let pot = spot.tree.config.starting_pot;
            let (mut time, mut before) = (0.0, (f64::INFINITY, 0.0, 0.0));
            let mut line = format!("  {way:6}");
            let (mut k, mut pace) = (0, String::new());
            while k < targets.len() && gpu.iteration < 600 {
                gpu.synchronize().unwrap();
                let t = Instant::now();
                for _ in 0..every {
                    gpu.iterate().unwrap();
                }
                gpu.synchronize().unwrap();
                let step = t.elapsed().as_secs_f64();
                time += step;
                if gpu.iteration % 40 == 0 {
                    let live = if way == "0" {
                        String::new()
                    } else {
                        let l = gpu.idle_live(&s).unwrap();
                        let part = |k: usize| 100 * l[k].0 / l[k].1.max(1);
                        format!(" ({}% {}% {}%)", part(0), part(2), part(3))
                    };
                    pace += &format!(" {:.1}{live}", step * 1000.0 / every as f64);
                }
                let pct = gpu.exploitability(&s).unwrap() / pot * 100.0;
                // where between two checks the target was met
                while k < targets.len() && pct <= targets[k] {
                    let part = if before.0.is_finite() {
                        (before.0.ln() - targets[k].ln()) / (before.0.ln() - pct.ln())
                    } else {
                        1.0
                    };
                    let at = before.1 + part * (time - before.1);
                    let round = before.2 + part * every as f64;
                    if base.len() == k {
                        base.push(at);
                    }
                    line += &format!(
                        " | {}%: {round:.0} rounds {at:.2} s x{:.2}",
                        targets[k],
                        base[k] / at
                    );
                    k += 1;
                }
                before = (pct, time, gpu.iteration as f64);
            }
            println!("{line}\n         ms a round at 40, 80, ..{pace}");
            if env("PROFILE", "0") == "1" {
                let p = gpu.iterate_profiled().unwrap();
                println!("         copy, down action, down card, fold, showdown, card, up action: {:.1?} ms", p.ms);
            }
        }
    }
    drop(turn);
}
