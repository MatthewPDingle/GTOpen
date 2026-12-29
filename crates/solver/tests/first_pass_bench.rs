#![cfg(feature = "card")]
//! Manual benchmark of the quick first pass (`first_pass.rs`): every spot is
//! solved to the same measured accuracy from nothing and after a first pass.
//!
//! cargo test --release --features gpu -p solver --test first_pass_bench -- --ignored --nocapture
//!
//! Env: FP_BENCH=hu,mw  FP_BOARDS  FP_TREE=small,mid,rich,3bet  FP_TARGET (% pot)
//! FP_BOARDS3  FP_POT3=pot:stacks in bb (three players)
//! FP_PLANS=rounds:turns:rivers, comma separated (0 = no first pass). A fourth
//! number is the round the real game's clock starts at, in place of
//! `WARM_CLOCK`. The totals of every plan over all boards come last.

use std::{sync::Arc, time::Instant};

use solver::{
    check_plan::CheckPlan,
    clusters::Clusters,
    datagen3,
    first_pass::{FirstPass, MwFirstPass, Plan},
    gpu::GpuSolver,
    multiway::{gpu::MwGpuSolver, MwSolver, MwSpot, MwSpotConfig},
    tree::{parse_sizes, StreetSizing},
    warm::WARM_CLOCK,
    Solver, Spot, SpotConfig, Storage,
};

const MAX_ROUNDS: u32 = 3000;

fn env(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

fn words(name: &str, default: &str) -> Vec<String> {
    env(name, default).split(',').map(String::from).collect()
}

/// A first pass and the clock after it, or none.
#[derive(Clone, Copy)]
struct Start(Option<(Plan, u32)>);

fn starts(default: &str) -> Vec<Start> {
    let start = |text: &String| {
        let n: Vec<u32> = text.split(':').map(|x| x.parse().unwrap()).collect();
        Start((n[0] > 0).then(|| {
            let clusters = Clusters {
                turns: n[1] as usize,
                rivers: n[2] as usize,
            };
            let rounds = n[0];
            let clock = n.get(3).copied().unwrap_or(WARM_CLOCK);
            (Plan { rounds, clusters }, clock)
        }))
    };
    words("FP_PLANS", default).iter().map(start).collect()
}

impl std::fmt::Display for Start {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let text = self.0.map_or("today".into(), |(p, clock)| {
            let size = p.clusters;
            format!("{}:{}:{}:{clock}", p.rounds, size.turns, size.rivers)
        });
        f.pad(&text)
    }
}

/// Run `solve` for every start and board; the sums per start at the end.
fn compare(
    what: &str,
    boards: &[String],
    default: &str,
    solve: impl Fn(&str, Start) -> (f64, u32),
) {
    let starts = starts(default);
    let mut sums = vec![(0.0, 0); starts.len()];
    for board in boards {
        println!("{board} {what}");
        for (start, sum) in starts.iter().zip(&mut sums) {
            let (secs, rounds) = solve(board, *start);
            *sum = (sum.0 + secs, sum.1 + rounds);
        }
    }
    println!("{what}, all {} boards", boards.len());
    for (start, (secs, rounds)) in starts.iter().zip(sums) {
        println!("  {start:14} {secs:7.2} s  {rounds:5} rounds");
    }
}

fn config(board: &str, tree: &str) -> SpotConfig {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../bench_spot.json");
    let mut cfg: SpotConfig =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    cfg.board = board.into();
    let menu = match tree {
        "small" => "33/60|75/60|75/60",
        "mid" | "3bet" => "33 75/60|75/60|75/60",
        "rich" => "33 75/60|33 75/60|33 75 125/60",
        other => panic!("no tree {other}"),
    };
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
    (cfg.tree.starting_pot, cfg.tree.effective_stack) = match tree {
        "3bet" => (200.0, 900.0),
        _ => (60.0, 970.0),
    };
    cfg.tree.max_raises = 3;
    cfg.tree.allin_threshold = 0.67;
    cfg.tree.oop = streets.clone();
    cfg.tree.ip = streets;
    cfg
}

struct Clock(Instant);
impl Clock {
    fn lap(&mut self) -> f64 {
        let s = self.0.elapsed().as_secs_f64();
        self.0 = Instant::now();
        s
    }
}

fn heads_up(board: &str, tree: &str, start: Start, target: f64) -> (f64, u32) {
    let spot = Arc::new(Spot::new(config(board, tree)).unwrap());
    let pot = spot.tree.config.starting_pot;
    let mut s = Solver::with_storage(spot, Storage::Compressed);
    let budget = solver::gpu::vram_info_mb().map_or(u64::MAX, |(free, _)| free * 1_000_000);
    let _turn = solver::gpu_turn::take();
    let all = Instant::now();
    let mut lap = Clock(Instant::now());
    let mut parts = String::new();
    let mut ready = None;
    if let Some((plan, clock)) = start.0 {
        let mut first = FirstPass::new(&s, plan, budget).unwrap();
        let build = lap.lap();
        while first.round().unwrap() {}
        let rounds = lap.lap();
        ready = Some(first.hand_over(&mut s).unwrap());
        s.iteration = clock;
        parts = format!(
            "first: build {build:.2} + rounds {rounds:.2} + carry {:.2}, ",
            lap.lap()
        );
    }
    let base = s.iteration;
    let mut g = GpuSolver::new_auto_from(&s, budget, ready).unwrap();
    parts += &format!("build {:.2}, ", lap.lap());
    let mut checks = CheckPlan::postflop(base, target);
    let mut path = String::new();
    let mut check_secs = 0.0;
    loop {
        g.iterate().unwrap();
        if checks.due(g.iteration) {
            g.synchronize().unwrap();
            let t = Instant::now();
            let pct = g.exploitability(&s).unwrap() / pot * 100.0;
            check_secs += t.elapsed().as_secs_f64();
            checks.measured(g.iteration, pct);
            path += &format!(" {}:{pct:.2}", g.iteration - base);
            if pct <= target || g.iteration - base >= MAX_ROUNDS {
                break;
            }
        }
    }
    let solve = lap.lap();
    let (secs, rounds) = (all.elapsed().as_secs_f64(), g.iteration - base);
    println!(
        "  {start:14} {secs:6.2} s  {rounds:4} rounds  ({parts}rounds {:.2}, checks {check_secs:.2}) [{path} ]",
        solve - check_secs,
    );
    (secs, rounds)
}

const R0: &str = "22+,A2s+,K9s+,Q9s+,J9s+,T8s+,97s+,87s,76s,65s,ATo+,KTo+,QJo";
const R1: &str = "22-JJ,A2s-AJs,KTs+,QTs+,JTs,T9s,98s,87s,76s,ATo-AQo,KJo+";
const R2: &str = "22-TT,A2s-ATs,K8s+,Q8s+,J8s+,T8s+,97s+,86s+,75s+,64s+,54s,A8o-AJo,KTo+,QTo+,JTo";

/// `pot`: pot and stacks in big blinds, "9:97".
fn three(board: &str, pot: &str, start: Start, target: f64) -> (f64, u32) {
    let (pot, stack) = pot.split_once(':').unwrap();
    let spot = Arc::new(
        MwSpot::new(MwSpotConfig {
            board: board.into(),
            ranges: [R0, R1, R2].map(String::from),
            tree: datagen3::menu_tree3(pot.parse().unwrap(), stack.parse().unwrap(), 0.05, 3.0),
            seats: None,
        })
        .unwrap(),
    );
    let mut s = MwSolver::new(spot, Storage::Compressed);
    let _turn = solver::gpu_turn::take();
    let all = Instant::now();
    let mut lap = Clock(Instant::now());
    let mut parts = String::new();
    let mut ready = None;
    if let Some((plan, clock)) = start.0 {
        let mut first = MwFirstPass::new(&s, plan, None).unwrap();
        let build = lap.lap();
        while first.round().unwrap() {}
        let rounds = lap.lap();
        let (warm, next) = first.hand_over().unwrap();
        (s, ready) = (warm, Some(next));
        s.iteration = clock;
        parts = format!(
            "first: build {build:.2} + rounds {rounds:.2} + carry {:.2}, ",
            lap.lap()
        );
    }
    let base = s.iteration;
    let mut g = MwGpuSolver::from_solver_ready(&s, &Default::default(), ready).unwrap();
    parts += &format!("build {:.2}, ", lap.lap());
    let mut checks = CheckPlan::postflop(base, target);
    let mut path = String::new();
    let mut check_secs = 0.0;
    loop {
        g.iterate().unwrap();
        if checks.due(g.iteration) {
            g.synchronize().unwrap();
            let t = Instant::now();
            let pct = g.progress(0.0).unwrap().exploit_pct_pot;
            check_secs += t.elapsed().as_secs_f64();
            checks.measured(g.iteration, pct);
            path += &format!(" {}:{pct:.2}", g.iteration - base);
            if pct <= target || g.iteration - base >= MAX_ROUNDS {
                break;
            }
        }
    }
    let solve = lap.lap();
    let (secs, rounds) = (all.elapsed().as_secs_f64(), g.iteration - base);
    println!(
        "  {start:14} {secs:6.2} s  {rounds:4} rounds  ({parts}rounds {:.2}, checks {check_secs:.2}) [{path} ]",
        solve - check_secs,
    );
    (secs, rounds)
}

#[test]
#[ignore = "benchmark: needs a CUDA device"]
fn bench_first_pass() {
    let what = words("FP_BENCH", "hu,mw");
    let target: f64 = env("FP_TARGET", "0.3").parse().unwrap();
    // the kernels compile on first use
    let clusters = Clusters {
        turns: 0,
        rivers: 16,
    };
    let small = Start(Some((
        Plan {
            rounds: 2,
            clusters,
        },
        WARM_CLOCK,
    )));
    if what.iter().any(|w| w == "hu") {
        println!("(warming up)");
        heads_up("Ks7h2d5c", "small", small, 5.0);
        for tree in words("FP_TREE", "mid") {
            let boards = words("FP_BOARDS", "Ks7h2d,9h8h6d");
            compare(&tree, &boards, "0,100:20:16", |board, start| {
                heads_up(board, &tree, start, target)
            });
        }
    }
    if what.iter().any(|w| w == "mw") {
        println!("(warming up)");
        three("Ks9d4c2h", "9:97", small, 5.0);
        let boards = words("FP_BOARDS3", "Ks9d4c,Ks9s4c");
        for pot in words("FP_POT3", "9:97") {
            let what = format!("three players {pot}");
            compare(&what, &boards, "0,100:16:16", |board, start| {
                three(board, &pot, start, target)
            });
        }
    }
}
