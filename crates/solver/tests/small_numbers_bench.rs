#![cfg(feature = "gpu")]
//! Spots too big for the card, on the ways left to solve them: what a normal
//! solve has (a part at a time, or the processor) against small numbers
//! (`RiverMode`), each to the same measured accuracy. Manual benchmark:
//!   cargo test --release --features gpu -p solver --test small_numbers_bench -- --ignored --nocapture
//! Env: SMALL_BENCH=whole,locked,three (default all), SMALL_BOARDS (comma
//! separated), SMALL_TARGET (% pot, default 0.3), SMALL_MENU ("bets/raises"
//! of the flop, the turn and the river, separated by "|"), SMALL_CPU=0 (leave
//! the processor out), SMALL_GROUPS (cards per group, comma separated).

use std::{sync::Arc, time::Instant};

use solver::{
    Algorithm, Solver, Spot, SpotConfig, Storage,
    gpu::{GpuSolver, HuGpuOptions, RiverMode},
    multiway::{
        MwSolver, MwSpot, MwSpotConfig, MwTreeConfig,
        gpu::{MwGpuOptions, MwGpuSolver, SmallNumbers},
    },
    query::LockMode,
    tree::{StreetSizing, parse_sizes},
};

const MAX_ROUNDS: u32 = 1200;
/// Rounds between two accuracy checks, and rounds timed on the processor.
const EVERY: u32 = 10;
const CPU_ROUNDS: u32 = 10;

fn env(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

fn wants(case: &str) -> bool {
    env("SMALL_BENCH", "whole,locked,three")
        .split(',')
        .any(|c| c == case)
}

fn target() -> f64 {
    env("SMALL_TARGET", "0.3").parse().unwrap()
}

fn cards_per_group() -> Vec<usize> {
    env("SMALL_GROUPS", "0,10,1")
        .split(',')
        .map(|c| c.parse().unwrap())
        .collect()
}

/// `bench_spot.json` (wide ranges) on `board`, one menu for both players.
fn spot(board: &str) -> Arc<Spot> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../bench_spot.json");
    let mut cfg: SpotConfig =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    cfg.board = board.into();
    let menu = env("SMALL_MENU", "33 75/60|75/60|75/60");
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
    cfg.tree.effective_stack = 600.0;
    cfg.tree.max_raises = 3;
    cfg.tree.allin_threshold = 0.67;
    cfg.tree.oop = streets.clone();
    cfg.tree.ip = streets;
    Arc::new(Spot::new(cfg).unwrap())
}

fn boards() -> Vec<String> {
    let boards = env("SMALL_BOARDS", "Ks7h2d,9h8h6d");
    boards.split(',').map(String::from).collect()
}

/// Rounds, seconds and % of the pot of a solve to the target.
fn solve(mut round: impl FnMut(), mut check: impl FnMut() -> f64) -> (u32, f64, f64) {
    let t = Instant::now();
    let (mut rounds, mut pct) = (0, f64::INFINITY);
    while pct > target() && rounds < MAX_ROUNDS {
        for _ in 0..EVERY {
            round();
        }
        rounds += EVERY;
        pct = check();
    }
    (rounds, t.elapsed().as_secs_f64(), pct)
}

fn report(what: &str, gigabytes: f64, (rounds, seconds, pct): (u32, f64, f64), ms: f64) {
    println!(
        "  {seconds:7.2} s  {rounds:4} rounds  {ms:7.1} ms a round  {pct:.3}%  {gigabytes:5.2} GB  {what}"
    );
}

/// One layout of a two-player solve.
fn heads_up(s: &Solver, o: &HuGpuOptions) {
    let mut g = match GpuSolver::with_options(s, o) {
        Ok(g) => g,
        Err(err) => return println!("  {err}"),
    };
    let g = std::cell::RefCell::new(&mut g);
    // the kernels compile and settle in the first rounds
    let pot = s.spot.tree.config.starting_pot;
    let check = || g.borrow_mut().exploitability(s).unwrap() / pot * 100.0;
    let round = || g.borrow_mut().iterate().unwrap();
    let run = solve(round, check);
    let t = Instant::now();
    (0..30).for_each(|_| round());
    check();
    let one = t.elapsed();
    let t = Instant::now();
    (0..90).for_each(|_| round());
    check();
    let ms = (t.elapsed() - one).as_secs_f64() / 60.0 * 1e3;
    let gigabytes = g.borrow().device_bytes().total() as f64 / 1e9;
    let what = g.borrow().describe();
    report(&what, gigabytes, run, ms);
}

fn low_memory(small: Option<RiverMode>, cards: usize) -> HuGpuOptions {
    HuGpuOptions {
        budget_bytes: Some(u64::MAX),
        terminal_scratch: Some(true),
        full_arenas: None,
        max_cards_per_group: Some(cards),
        small,
        ..Default::default()
    }
}

/// The processor's time for a round: the solve that a spot too big for the
/// card gets otherwise.
fn processor(round: impl FnMut()) {
    if env("SMALL_CPU", "1") == "0" {
        return;
    }
    let mut round = round;
    round();
    let t = Instant::now();
    (0..CPU_ROUNDS).for_each(|_| round());
    let ms = t.elapsed().as_secs_f64() / CPU_ROUNDS as f64 * 1e3;
    println!("  {ms:.0} ms a round on the processor");
}

#[test]
#[ignore = "manual benchmark"]
fn too_big_for_the_card() {
    for board in boards() {
        let spot = spot(&board);
        let nodes = spot.tree.nodes.len();
        let mut s = Solver::with_storage(spot, Storage::Compressed);
        if wants("whole") {
            println!("{board}, {nodes} nodes, two players");
            let turn = solver::gpu_turn::take();
            let normal = HuGpuOptions {
                terminal_scratch: Some(false),
                ..low_memory(None, 0)
            };
            heads_up(&s, &normal);
            for small in [None].into_iter().chain(RiverMode::ALL.map(Some)) {
                for cards in cards_per_group() {
                    heads_up(&s, &low_memory(small, cards));
                }
            }
            drop(turn);
            processor(|| s.iterate());
        }
        if wants("locked") {
            println!("{board}, {nodes} nodes, two players, the first decision locked");
            let mut s = Solver::with_storage(s.spot.clone(), Storage::Compressed);
            (0..5).for_each(|_| s.iterate());
            s.lock_node(&[], LockMode::Freeze, "root".into()).unwrap();
            let turn = solver::gpu_turn::take();
            for small in [None].into_iter().chain(RiverMode::ALL.map(Some)) {
                heads_up(&s, &low_memory(small, 0));
            }
            drop(turn);
            processor(|| s.iterate());
        }
    }
    if wants("three") {
        for board in boards() {
            three_players(&board);
        }
    }
}

fn three_players(board: &str) {
    let ranges = [
        "22+,A2s+,K9s+,Q9s+,J9s+,T8s+,97s+,87s,76s,65s,ATo+,KTo+,QJo",
        "22-JJ,A2s-AJs,KTs+,QTs+,JTs,T9s,98s,87s,76s,ATo-AQo,KJo+",
        "22-TT,A2s-ATs,K8s+,Q8s+,J8s+,T8s+,97s+,86s+,75s+,64s+,54s,A8o-AJo,KTo+,QTo+,JTo",
    ];
    let config = MwSpotConfig {
        board: board.into(),
        ranges: ranges.map(String::from),
        tree: MwTreeConfig::uniform(
            30.0,
            200.0,
            &parse_sizes("60").unwrap(),
            &parse_sizes("a").unwrap(),
        ),
        seats: None,
    };
    let spot = Arc::new(MwSpot::new(config).unwrap());
    println!("{board}, {} nodes, three players", spot.tree.nodes.len());
    let turn = solver::gpu_turn::take();
    let normal = [
        (Some(Storage::F32), SmallNumbers::Never),
        (Some(Storage::Compressed), SmallNumbers::Never),
    ];
    let small = RiverMode::ALL.map(|river| (None, SmallNumbers::Always(river)));
    for (storage, small) in normal.into_iter().chain(small) {
        for cards in cards_per_group() {
            let options = MwGpuOptions {
                storage,
                small,
                max_cards_per_group: Some(if cards == 0 { 52 } else { cards }),
                budget_bytes: Some(u64::MAX),
                ..Default::default()
            };
            let g = MwGpuSolver::with_options(spot.clone(), Algorithm::Dcfr, &options);
            let mut g = match g {
                Ok(g) => g,
                Err(err) => {
                    println!("  {err}");
                    continue;
                }
            };
            (0..2).for_each(|_| g.iterate().unwrap());
            g.synchronize().unwrap();
            let (what, gigabytes) = (g.describe(), g.device_bytes() as f64 / 1e9);
            let g = std::cell::RefCell::new(g);
            let check = || g.borrow_mut().progress(0.0).unwrap().exploit_pct_pot;
            let run = solve(|| g.borrow_mut().iterate().unwrap(), check);
            let t = Instant::now();
            for _ in 0..20 {
                g.borrow_mut().iterate().unwrap();
            }
            g.borrow().synchronize().unwrap();
            let ms = t.elapsed().as_secs_f64() / 20.0 * 1e3;
            report(&what, gigabytes, run, ms);
        }
    }
    drop(turn);
    let mut s = MwSolver::new(spot, Storage::Compressed);
    processor(|| s.iterate());
}
