//! Manual benchmark of solves that go on from an earlier answer (`warm.rs`):
//! after a lock, after a player model, after an edit of the spot, and a tree
//! with many sizes started from a small one. Every case is solved the old way
//! and the new way to the same measured accuracy; with a reference both
//! answers are also compared, hand by hand, with one long solve.
//!   cargo test --release -p solver --test resolve_bench -- --ignored --nocapture
//! (`--features gpu` to run on the card). Env: RESOLVE_BENCH=locks,model,edits,rich
//! (default all), RESOLVE_BOARDS (comma separated), RESOLVE_TARGET (% pot,
//! default 0.3), RESOLVE_EVERY (rounds between checks, default 10),
//! RESOLVE_REFERENCE (% pot of the long solve; none by default),
//! RESOLVE_CLOCK (discount clocks an edited spot starts with, comma separated),
//! RESOLVE_CPU=1 (stay on the processor in a gpu build).

use std::{sync::Arc, time::Instant};

use rayon::prelude::*;
use solver::{
    gpu_turn::GpuTurn,
    query::{HandEdit, LockMode, NodeView, PathStep, PostflopStats},
    tree::{parse_sizes, StreetSizing},
    warm::WARM_CLOCK,
    Algorithm, Solver, Spot, SpotConfig, Storage,
};

const MAX_ROUNDS: u32 = 4000;

fn env(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

fn number(name: &str, default: &str) -> f64 {
    env(name, default).parse().unwrap()
}

fn list(name: &str, default: &str) -> Vec<u32> {
    let text = env(name, default);
    text.split(',').map(|x| x.parse().unwrap()).collect()
}

fn boards() -> Vec<String> {
    let default = if cfg!(feature = "card") {
        "Ks7h2d,9h8h6d"
    } else {
        "Ks7h2d5c,9h8h6d2c"
    };
    env("RESOLVE_BOARDS", default)
        .split(',')
        .map(String::from)
        .collect()
}

/// `bench_spot.json` on `board` with the sizes of `menu` for both players:
/// "bets/raises" of the flop, the turn and the river, separated by "|".
fn config(board: &str, menu: &str) -> SpotConfig {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../bench_spot.json");
    let mut cfg: SpotConfig =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    cfg.board = board.into();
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
    cfg
}

const MENU: &str = "33 75/60|75/60|75/60";

fn solver(cfg: SpotConfig) -> Solver {
    Solver::with_storage(Arc::new(Spot::new(cfg).unwrap()), Storage::Compressed)
}

struct Run {
    rounds: u32,
    seconds: f64,
    pct: f64,
}

/// Solve on to `target` % pot, on the card when there is one.
fn run(s: &mut Solver, target: f64) -> Run {
    run_every(s, target, number("RESOLVE_EVERY", "10") as u32)
}

/// The same, measured every so many rounds.
fn run_every(s: &mut Solver, target: f64, every: u32) -> Run {
    let pot = s.spot.tree.config.starting_pot;
    let t = Instant::now();
    let mut out = Run {
        rounds: 0,
        seconds: 0.0,
        pct: f64::INFINITY,
    };
    let mut step = |rounds: &mut dyn FnMut(u32) -> f64| {
        while out.pct > target && out.rounds < MAX_ROUNDS {
            out.pct = rounds(every) / pot * 100.0;
            out.rounds += every;
        }
    };
    #[cfg(feature = "card")]
    if env("RESOLVE_CPU", "0") != "1" {
        let mut gpu = solver::gpu::GpuSolver::new(s).unwrap();
        step(&mut |n| {
            for _ in 0..n {
                gpu.iterate().unwrap();
            }
            gpu.exploitability(s).unwrap()
        });
        gpu.sync_to_cpu(s).unwrap();
        s.accept_locks();
        s.ensure_symmetric();
        out.seconds = t.elapsed().as_secs_f64();
        return out;
    }
    step(&mut |n| {
        for _ in 0..n {
            s.iterate();
        }
        s.exploitability()
    });
    s.ensure_symmetric();
    out.seconds = t.elapsed().as_secs_f64();
    out
}

/// This process's turn on the card (`gpu_turn.rs`). Held while a board is
/// solved, with the comparisons beside it on other threads, so that whoever
/// waits for the card never waits for the processor. A caller that holds the
/// turn itself sets GTOPEN_GPU_TURN=0.
fn turn() -> Option<GpuTurn> {
    let card = cfg!(feature = "card") && env("RESOLVE_CPU", "0") != "1";
    card.then(solver::gpu_turn::take)
}

/// One way to solve a case, solved.
struct Side {
    solver: Solver,
    run: Run,
}

fn solve(mut solver: Solver) -> Side {
    let run = run(&mut solver, number("RESOLVE_TARGET", "0.3"));
    Side { solver, run }
}

impl Side {
    /// The solve every case of a board goes on from.
    fn print(&self, board: &str) {
        println!(
            "{board}: {} nodes, from nothing {} rounds {:.1} s",
            self.solver.spot.tree.nodes.len(),
            self.run.rounds,
            self.run.seconds
        );
    }
}

/// Every decision of the first street, by its actions, as `s` plays it.
fn first_street(s: &Solver) -> Vec<(Vec<PathStep>, NodeView)> {
    let street = s.node_view(&[]).unwrap().street;
    let (mut found, mut todo) = (vec![], vec![vec![]]);
    while !todo.is_empty() {
        let views: Vec<_> = todo
            .into_par_iter()
            .map(|path| (s.node_view(&path), path))
            .collect();
        todo = vec![];
        for (view, path) in views {
            let Ok(view) = view else { continue };
            if view.player.is_none() || view.street != street {
                continue;
            }
            for index in 0..view.actions.len() {
                todo.push([&path[..], &[action(index)]].concat());
            }
            found.push((path, view));
        }
    }
    found
}

/// How far `s` is from the long solve on the first street: the mean EV
/// difference per hand (% pot) and the mean share of a hand's play that is on
/// another action (%), both over the hands that get there.
fn distance(s: &Solver, truth: &[(Vec<PathStep>, NodeView)]) -> (f64, f64) {
    let pot = s.spot.tree.config.starting_pot;
    let (mut ev, mut ev_mass, mut play, mut play_mass) = (0f64, 0f64, 0f64, 0f64);
    let views: Vec<NodeView> = truth
        .par_iter()
        .map(|(path, _)| s.node_view(path).unwrap())
        .collect();
    for (a, (_, b)) in views.iter().zip(truth) {
        for p in 0..2 {
            for (x, y) in a.players[p].hands.iter().zip(&b.players[p].hands) {
                let w = (y.reach * y.valid) as f64;
                if let (Some(u), Some(v)) = (x.ev, y.ev) {
                    ev += w * (u - v).abs() as f64;
                    ev_mass += w;
                }
                if let (Some(u), Some(v)) = (&x.strategy, &y.strategy) {
                    let moved: f32 = u.iter().zip(v).map(|(u, v)| (u - v).abs()).sum();
                    play += w * moved as f64 / 2.0;
                    play_mass += w;
                }
            }
        }
    }
    (ev / ev_mass / pot * 100.0, play / play_mass * 100.0)
}

/// The long solve of `case` (its spot and locks), if one is asked for: from
/// nothing and by another algorithm, so that it owes nothing to the start or
/// the path of either side.
fn long_solve(case: &Solver) -> Option<Solver> {
    let pct = std::env::var("RESOLVE_REFERENCE").ok()?;
    let mut s = Solver::with_storage(case.spot.clone(), Storage::F32);
    s.algo = Algorithm::CfrPlus;
    s.locks = case.locks.clone();
    let long = run(&mut s, pct.parse().unwrap());
    assert!(long.rounds < MAX_ROUNDS, "the long solve stopped early");
    Some(s)
}

/// (old, new) rounds and seconds of a case.
type Row = [f64; 4];

/// A case solved the old way and in one or more new ways.
struct Case {
    old: Side,
    /// Name, seconds before the first round, and the solve.
    new: Vec<(String, f64, Side)>,
    /// With locks: what an ordinary solve of this game leaves at the same
    /// target (without them the old way is that solve).
    cold: Option<Side>,
    truth: Option<Solver>,
}

impl Case {
    /// What each side took and how far each is from the long solve: a line
    /// and a row for each new way.
    fn compare(self) -> Vec<(String, Row)> {
        let truth = self.truth.as_ref().map(first_street);
        let off = |side: &Side| truth.as_ref().map(|t| distance(&side.solver, t));
        let (old, cold) = (off(&self.old), self.cold.as_ref().map(|c| (c, off(c))));
        let a = &self.old.run;
        let row = |(name, spent, side): &(String, f64, Side)| {
            let b = &side.run;
            let seconds = b.seconds + spent;
            let mut line = format!(
                "  {name:38} old {:4} rounds {:6.1} s ({:.3}%) | new {:4} rounds {seconds:6.1} s ({:.3}%)",
                a.rounds, a.seconds, a.pct, b.rounds, b.pct
            );
            if let (Some((e0, s0)), Some((e1, s1))) = (old, off(side)) {
                line += &format!(
                    " | off the long solve: EV {e0:.3} / {e1:.3}% pot, play {s0:.1} / {s1:.1}%"
                );
            }
            if let Some((c, Some((e, s)))) = &cold {
                line += &format!(" (from nothing {} rounds, {e:.3}, {s:.1})", c.run.rounds);
            }
            (line, [a.rounds as f64, b.rounds as f64, a.seconds, seconds])
        };
        self.new.iter().map(row).collect()
    }
}

/// A comparison running beside the card.
type Beside<'scope> = Option<std::thread::ScopedJoinHandle<'scope, Vec<(String, Row)>>>;

/// Wait for it, print its lines and return its rows.
fn finish(beside: &mut Beside) -> Vec<Row> {
    let Some(case) = beside.take() else {
        return vec![];
    };
    let print = |(line, row)| {
        println!("{line}");
        row
    };
    case.join().unwrap().into_iter().map(print).collect()
}

fn total(what: &str, rows: &[Row]) {
    let sum = |i: usize| rows.iter().map(|r| r[i]).sum::<f64>();
    println!(
        "{what}: old {:.0} rounds {:.1} s, new {:.0} rounds {:.1} s",
        sum(0),
        sum(2),
        sum(1),
        sum(3)
    );
}

fn action(index: usize) -> PathStep {
    PathStep::Action { index }
}

/// Lock the decision at `path`: the first action gets what the bets leave.
fn lock_bets(s: &mut Solver, path: &[PathStep], bets: f32) {
    let n = s.node_view(path).unwrap().actions.len();
    let mut freqs = vec![bets / (n - 1) as f32; n];
    freqs[0] = 1.0 - bets;
    s.lock_node(path, LockMode::Range { freqs }, "lock".into())
        .unwrap();
}

fn player_model(s: &mut Solver, villain: usize, fold: f32) {
    let stats = PostflopStats {
        contextual_betting: None,
        cbet: [75.0, 60.0, 50.0],
        fold_to_bet: [fold; 3],
        fold_to_pot: None,
        raise_bet: 3.0,
        donk: 10.0,
        bet_size: "min".into(),
        lead: None,
        stab: None,
        bet_pct: None,
    };
    s.lock_profile(villain, &stats, Some(1)).unwrap();
}

/// A name and a change of a solved spot's locks.
type LockChange = (&'static str, fn(&mut Solver));

/// Every change on every board: go on as before, or restart.
fn locked(cases: &[LockChange], what: &str) {
    let mut rows = vec![];
    // the same for both sides, so not in their times
    let mut setting = 0.0;
    for board in boards() {
        let base = solver(config(&board, MENU));
        std::thread::scope(|scope| {
            let turn = turn();
            let base = solve(base);
            base.print(&board);
            let mut beside = None;
            for (name, change) in cases {
                let mut old = base.solver.fork().unwrap();
                let t = Instant::now();
                change(&mut old);
                setting += t.elapsed().as_secs_f64();
                let mut new = old.fork().unwrap();
                old.accept_locks();
                new.restart_after_locks(new.iteration);
                let truth = long_solve(&old);
                let cold = truth.is_some().then(|| {
                    let mut cold = Solver::with_storage(old.spot.clone(), Storage::Compressed);
                    cold.locks = old.locks.clone();
                    solve(cold)
                });
                let case = Case {
                    old: solve(old),
                    new: vec![(name.to_string(), 0.0, solve(new))],
                    cold,
                    truth,
                };
                // two cases in memory at most
                rows.extend(finish(&mut beside));
                beside = Some(scope.spawn(|| case.compare()));
            }
            drop(turn);
            rows.extend(finish(&mut beside));
        });
    }
    total(what, &rows);
    println!("  setting the {} locks took {setting:.1} s", rows.len());
}

#[test]
#[ignore]
fn resolve_bench() {
    let which = env("RESOLVE_BENCH", "locks,model,edits,rich");
    for part in which.split(',') {
        match part {
            "locks" => locked(
                &[
                    ("IP never bets", |s| lock_bets(s, &[action(0)], 0.0)),
                    ("IP bets 90%", |s| lock_bets(s, &[action(0)], 0.9)),
                    ("OOP leads 40%", |s| lock_bets(s, &[], 0.4)),
                    ("OOP folds 70% to a bet", |s| {
                        let path = [action(0), action(1)];
                        let mut freqs = vec![0.0; s.node_view(&path).unwrap().actions.len()];
                        (freqs[0], freqs[1]) = (0.7, 0.3);
                        s.lock_node(&path, LockMode::Range { freqs }, "lock".into())
                            .unwrap();
                    }),
                    ("IP QcQs always checks", |s| {
                        let mut freqs = vec![0.0; s.node_view(&[action(0)]).unwrap().actions.len()];
                        freqs[0] = 1.0;
                        let combo = "QsQc".to_string();
                        let edits = vec![HandEdit { combo, freqs }];
                        s.lock_node(&[action(0)], LockMode::Hands { edits }, "lock".into())
                            .unwrap();
                    }),
                ],
                "LOCKS",
            ),
            "model" => locked(
                &[
                    ("model on IP, folds 60%", |s| player_model(s, 1, 60.0)),
                    ("model on OOP, folds 60%", |s| player_model(s, 0, 60.0)),
                    ("model on IP, folds 30%", |s| player_model(s, 1, 30.0)),
                    ("model on OOP, folds 30%", |s| player_model(s, 0, 30.0)),
                ],
                "PLAYER MODELS",
            ),
            "edits" => edits(),
            "rich" => rich(),
            other => panic!("no such part: {other}"),
        }
    }
}

type Edit = (&'static str, fn(&mut SpotConfig));

fn edits() {
    fn sizes(c: &mut SpotConfig, menu: &str) {
        let other = config(&c.board, menu).tree;
        (c.tree.oop, c.tree.ip) = (other.oop, other.ip);
    }
    let cases: [Edit; 12] = [
        ("a turn size more", |c| sizes(c, "33 75/60|33 75/60|75/60")),
        ("a flop size more", |c| sizes(c, "33 75 125/60|75/60|75/60")),
        ("a flop size less", |c| sizes(c, "33/60|75/60|75/60")),
        ("other bets", |c| sizes(c, "50 100/60|66/60|66/60")),
        ("other raises", |c| sizes(c, "33 75/100|75/100|75/100")),
        ("OOP a bit tighter", |c| {
            c.range_oop = c.range_oop.replace(",AJo-A8o,KTo-K9o", ",AJo-ATo,KTo");
        }),
        ("OOP a bit wider", |c| {
            c.range_oop.push_str(",TT-66,AQo,KJo")
        }),
        ("IP without its best hands", |c| {
            c.range_ip = c.range_ip.replace("22+,", "22-99,");
        }),
        ("stack 600 to 500", |c| c.tree.effective_stack = 500.0),
        ("stack 600 to 300", |c| c.tree.effective_stack = 300.0),
        ("stack 600 to 1200", |c| c.tree.effective_stack = 1200.0),
        ("rake 5%", |c| {
            (c.tree.rake_pct, c.tree.rake_cap) = (0.05, 20.0)
        }),
    ];
    let clocks = list("RESOLVE_CLOCK", &WARM_CLOCK.to_string());
    let mut rows: Vec<Vec<Row>> = vec![vec![]; clocks.len()];
    for board in boards() {
        let base = solver(config(&board, MENU));
        let build = |(name, change): &Edit| {
            let mut cfg = config(&board, MENU);
            change(&mut cfg);
            (*name, Arc::new(Spot::new(cfg).unwrap()))
        };
        let spots: Vec<(&str, Arc<Spot>)> = cases.par_iter().map(build).collect();
        // one row per clock
        let mut keep = |case: Vec<Row>| {
            for (row, rows) in case.into_iter().zip(&mut rows) {
                rows.push(row);
            }
        };
        std::thread::scope(|scope| {
            let turn = turn();
            let base = solve(base);
            base.print(&board);
            let mut beside = None;
            for (name, spot) in spots {
                if !base.solver.is_near(&spot) {
                    println!("  {name}: too far, starts from nothing");
                    continue;
                }
                let start = || Solver::with_storage(spot.clone(), Storage::Compressed);
                let warm = |clock: &u32| {
                    let mut new = start();
                    let t = Instant::now();
                    new.warm_start(&base.solver.warm_source(), *clock).unwrap();
                    let spent = t.elapsed().as_secs_f64();
                    (format!("{name}, clock {clock}"), spent, solve(new))
                };
                let case = Case {
                    old: solve(start()),
                    new: clocks.iter().map(warm).collect(),
                    cold: None,
                    truth: long_solve(&start()),
                };
                // two cases in memory at most
                keep(finish(&mut beside));
                beside = Some(scope.spawn(|| case.compare()));
            }
            drop(turn);
            keep(finish(&mut beside));
        });
    }
    for (clock, rows) in clocks.iter().zip(&rows) {
        total(&format!("EDITS, clock {clock}"), rows);
    }
}

/// A tree with many sizes: from nothing, or from a few rounds of the same
/// spot with one size a street. RESOLVE_RICH and RESOLVE_LEAN are menus
/// separated by ";", RESOLVE_LEAN_ROUNDS and RESOLVE_LEAN_CLOCK lists.
fn rich() {
    let menus = env(
        "RESOLVE_RICH",
        "33 75 125/50 100|33 75 125/50 100|33 75 125/50 100;33 75/60|33 75/60|33 75/60",
    );
    let lean = env("RESOLVE_LEAN", "75/75|75/75|75/75");
    let target = number("RESOLVE_TARGET", "0.3");
    for board in boards() {
        for menu in menus.split(';') {
            let spot = solver(config(&board, menu)).spot;
            let _turn = turn();
            let mut cold = Solver::with_storage(spot.clone(), Storage::Compressed);
            let a = run(&mut cold, target);
            println!(
                "{board} {menu}: {} nodes, from nothing {} rounds {:.1} s",
                spot.tree.nodes.len(),
                a.rounds,
                a.seconds
            );
            for &rounds in &list("RESOLVE_LEAN_ROUNDS", "30,60") {
                for &clock in &list("RESOLVE_LEAN_CLOCK", "10,20") {
                    let t = Instant::now();
                    let mut small = solver(config(&board, &lean));
                    let nodes = small.spot.tree.nodes.len();
                    // one measurement, after the last round
                    let first = run_every(&mut small, f64::MAX, rounds);
                    let mut new = Solver::with_storage(spot.clone(), Storage::Compressed);
                    new.warm_start(&small.into_warm_source(), clock).unwrap();
                    let spent = t.elapsed().as_secs_f64();
                    let b = run(&mut new, target);
                    println!(
                        "  {rounds} rounds of {nodes} nodes ({:.2}%, {spent:.1} s), clock {clock}: {} rounds, {:.1} s in all",
                        first.pct,
                        b.rounds,
                        spent + b.seconds
                    );
                }
            }
        }
    }
}
