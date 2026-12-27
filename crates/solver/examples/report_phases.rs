//! Where the time of a report flop (or a My Hands flop) goes, step by step:
//! building the tree, the arenas, the card's plan, the upload, the rounds,
//! the accuracy checks, the read-back and the read-out for the report. Then
//! the same spot on the processor, for spots small enough to compare.
//!
//! cargo run --release -p solver --features gpu --example report_phases -- [--cpu] [--spots a,b] [--repeat n] [--ahead]
//! cargo run --release -p solver --features gpu --example report_phases -- --batch srp-rainbow,3bp-lean [--flops 8] [--lanes 0,1,2] [--repeat n] [--ahead]
//!
//! `--ahead`: the card's start is worked out before the card is free, as a
//! batch in the app does (`GpuReady`, `KeepStaging`).
//!
//! Each line is one solve, in milliseconds. The solve loop is the server's
//! (`gpu_run_loop`: an accuracy check every 20 rounds).

use std::sync::Arc;
use std::time::Instant;

use solver::cfr::Solver;
use solver::store::Storage;
use solver::{Spot, SpotConfig};

const OOP: &str = "55-22,A8s-A2s,K9s-K6s,Q9s-Q6s,J9s-J7s,T8s-T7s,97s,98s,86s,87s,75s,76s,64s,65s,53s,54s,43s,AJo-A8o,KTo-K9o,QTo,QJo,JTo,T9o,98o";
const IP: &str = "22+,A2s+,K6s+,Q8s+,J8s+,T8s+,97s+,87s,76s,65s,A8o+,KTo+,QTo+,JTo";
const OOP3: &str = "TT+,AQs+,AKo,A5s-A4s,KQs,76s,65s";
const IP3: &str = "99-66,AJs-ATs,KJs+,QJs,JTs,T9s,98s,87s,AQo";

fn spot(name: &str) -> SpotConfig {
    let (board, oop, ip, pot, stack, rich) = match name {
        "srp-rainbow" => ("Ks7h2d", OOP, IP, 5.5, 97.0, true),
        "srp-twotone" => ("Td9d4s", OOP, IP, 5.5, 97.0, true),
        "srp-mono" => ("5s4s3s", OOP, IP, 5.5, 97.0, true),
        "srp-paired" => ("7c7dAh", OOP, IP, 5.5, 97.0, true),
        "srp-lean" => ("Ks7h2d", OOP, IP, 5.5, 97.0, false),
        "3bp-rainbow" => ("Ks7h2d", OOP3, IP3, 20.0, 90.0, true),
        "3bp-lean" => ("Ks7h2d", OOP3, IP3, 20.0, 90.0, false),
        "4bp-lean" => ("Ks7h2d", OOP3, IP3, 45.0, 77.0, false),
        "turn" => ("Ks7h2d5c", OOP, IP, 12.0, 90.0, true),
        "turn-3bp" => ("Ks7h2d5c", OOP3, IP3, 40.0, 80.0, true),
        "river" => ("Ks7h2d5cJd", OOP, IP, 30.0, 80.0, true),
        other => panic!("no spot {other}"),
    };
    let street = |b: &str| serde_json::json!({"bet": b.split(' ').map(|s| serde_json::json!({"PotPct": s.parse::<f64>().unwrap()})).collect::<Vec<_>>(), "raise": [{"PotPct": 60.0}], "donk": []});
    let side = serde_json::json!([
        street(if rich { "33 75" } else { "50" }),
        street("75"),
        street("75")
    ]);
    serde_json::from_value(serde_json::json!({
        "board": board, "range_oop": oop, "range_ip": ip,
        "tree": {"starting_pot": pot, "effective_stack": stack, "rake_pct": 0.0, "rake_cap": 0.0,
                 "oop": side, "ip": side, "allin_threshold": 0.67, "max_raises": 3},
    }))
    .expect("spot")
}

const NAMES: &str = "srp-rainbow,srp-twotone,srp-mono,srp-paired,srp-lean,3bp-rainbow,3bp-lean,4bp-lean,turn,turn-3bp,river";
const TARGET: f64 = 0.35;
const ROUNDS: u32 = 600;

struct Clock(Vec<(&'static str, f64)>, Instant);
impl Clock {
    fn mark(&mut self, what: &'static str) {
        self.add(what, self.1.elapsed().as_secs_f64() * 1e3);
        self.1 = Instant::now();
    }
    fn add(&mut self, what: &'static str, ms: f64) {
        match self.0.iter_mut().find(|x| x.0 == what) {
            Some(x) => x.1 += ms,
            None => self.0.push((what, ms)),
        }
    }
}

#[cfg_attr(not(feature = "gpu"), allow(unused_variables))]
fn run(name: &str, on_card: bool, storage: Storage, ahead: bool) {
    let mut c = Clock(Vec::new(), Instant::now());
    let built = Arc::new(Spot::new(spot(name)).expect("spot"));
    c.mark("tree");
    let nodes = built.tree.nodes.len();
    let need = built.vram_estimate_bytes() as f64 / 1e6;
    c.mark("estimate");
    let mut s = Solver::with_storage(built, storage);
    c.mark("arenas");
    let pot = s.spot.tree.config.starting_pot;
    let mut rounds = 0u32;
    let pct;
    if on_card {
        #[cfg(not(feature = "gpu"))]
        return;
        #[cfg(feature = "gpu")]
        {
            // what a batch works out while the card is still busy
            let ready = ahead.then(|| solver::gpu::GpuReady::of_new(&s).expect("new"));
            c.mark("(ahead)");
            let start = match ready {
                Some(ready) => solver::gpu::GpuSolver::from_ready(&s, ready),
                None => solver::gpu::GpuSolver::new(&s),
            };
            let mut g = match start {
                Ok(g) => g,
                Err(e) => return println!("{name}: not on the card: {e}"),
            };
            c.mark("start");
            loop {
                g.iterate().expect("round");
                rounds += 1;
                if rounds.is_multiple_of(20) || rounds >= ROUNDS {
                    g.synchronize().expect("wait");
                    c.mark("rounds");
                    let now = g.exploitability(&s).expect("check") / pot * 100.0;
                    c.mark("checks");
                    if now <= TARGET || rounds >= ROUNDS {
                        pct = now;
                        break;
                    }
                }
            }
            g.sync_strategy(&mut s).expect("read back");
            c.mark("back");
            drop(g);
            c.mark("free card");
        }
    } else {
        loop {
            s.iterate();
            rounds += 1;
            if rounds.is_multiple_of(20) || rounds >= ROUNDS {
                c.mark("rounds");
                let now = s.exploitability() / pot * 100.0;
                c.mark("checks");
                if now <= TARGET || rounds >= ROUNDS {
                    pct = now;
                    break;
                }
            }
        }
    }
    s.ensure_symmetric();
    c.mark("suits");
    let view = s.node_view(&[]).expect("root");
    if let Some(ci) = view.actions.iter().position(|a| a.kind == "check") {
        let _ = s.node_view(&[solver::query::PathStep::Action { index: ci }]);
    }
    c.mark("views");
    let lines = s.report_lines();
    c.mark("lines");
    let text = serde_json::to_string(&lines).expect("lines");
    let file = std::env::temp_dir().join("report_phases.json");
    std::fs::write(&file, &text).expect("write");
    c.mark("write");
    let mb = s.arena_bytes() as f64 / 1e6;
    drop(s);
    c.mark("free");
    let total: f64 = c.0.iter().map(|x| x.1).sum();
    let parts: Vec<String> = c.0.iter().map(|(k, v)| format!("{k} {v:.1}")).collect();
    println!(
        "{name:12} {} {storage:?} nodes {nodes} card {need:.0} MB arenas {mb:.0} MB rounds {rounds} {pct:.4}% total {total:.0} | {}",
        if on_card { "card" } else { "cpu " },
        parts.join(", ")
    );
}

/// Flops for a batch: every suit pattern, paired boards among them.
#[cfg(feature = "gpu")]
const FLOPS: [&str; 16] = [
    "Ks7h2d", "AsQd4c", "9h8h6d", "7c7dAh", "Td9d4s", "5s4s3s", "QcJc2h", "8s5d2c", "KhKd5s",
    "Jh7h3h", "Ac8d3s", "6s6d2h", "QhTs9d", "Ad5d2c", "Kc9s4h", "Th8c7c",
];

/// The first `n` flops of `kind` solved like a report does, one after the
/// other (`lanes` 0) or with the steps overlapped: one thread sets up the
/// next flop, `lanes` threads solve on the card, one thread reads out.
/// Prints the wall time and a digest of every flop's report lines: the same
/// digests mean the same answers to the last digit.
#[cfg(feature = "gpu")]
fn batch(kind: &str, n: usize, lanes: usize, ahead: bool) {
    use std::hash::{Hash, Hasher};
    use std::sync::{Mutex, mpsc::sync_channel};
    type Ready = (Solver, Option<solver::gpu::GpuReady>);
    let _keep = ahead.then(solver::gpu::KeepStaging::new);
    let set_up = |i: usize| -> Ready {
        let mut cfg = spot(kind);
        cfg.board = FLOPS[i].into();
        let s = Solver::with_storage(Arc::new(Spot::new(cfg).expect("spot")), Storage::F32);
        let ready = ahead.then(|| solver::gpu::GpuReady::of_new(&s).expect("new"));
        (s, ready)
    };
    let on_card = |(mut s, ready): Ready| -> Solver {
        let pot = s.spot.tree.config.starting_pot;
        let mut g = match ready {
            Some(ready) => solver::gpu::GpuSolver::from_ready(&s, ready),
            None => solver::gpu::GpuSolver::new(&s),
        }
        .expect("card");
        for round in 1..=ROUNDS {
            g.iterate().expect("round");
            if round.is_multiple_of(20)
                && g.exploitability(&s).expect("check") / pot * 100.0 <= TARGET
            {
                break;
            }
        }
        g.sync_strategy(&mut s).expect("read back");
        drop(g);
        s
    };
    let read_out = |mut s: Solver| -> u64 {
        s.ensure_symmetric();
        let text = serde_json::to_string(&s.report_lines()).expect("lines");
        let mut h = std::hash::DefaultHasher::new();
        text.hash(&mut h);
        h.finish()
    };
    let t0 = Instant::now();
    let mut out = vec![0u64; n];
    if lanes == 0 {
        for (i, digest) in out.iter_mut().enumerate() {
            *digest = read_out(on_card(set_up(i)));
        }
    } else {
        std::thread::scope(|scope| {
            let (to_card, ready) = sync_channel::<(usize, Ready)>(1);
            let (to_read, solved) = sync_channel::<(usize, Solver)>(1);
            let ready = Arc::new(Mutex::new(ready));
            scope.spawn(move || {
                for i in 0..n {
                    to_card.send((i, set_up(i))).expect("lane");
                }
            });
            for _ in 0..lanes {
                let (ready, to_read, on_card) = (ready.clone(), to_read.clone(), &on_card);
                scope.spawn(move || {
                    loop {
                        let next = ready.lock().expect("lane").recv();
                        let Ok((i, ready)) = next else { return };
                        to_read.send((i, on_card(ready))).expect("reader");
                    }
                });
            }
            drop(to_read);
            for (i, s) in solved {
                out[i] = read_out(s);
            }
        });
    }
    let wall = t0.elapsed().as_secs_f64();
    let all: Vec<String> = out.iter().map(|d| format!("{d:016x}")).collect();
    println!(
        "batch {kind} {n} flops, {}{} : {wall:.2} s, {:.3} s a flop | {}",
        if lanes == 0 {
            "one after the other".into()
        } else {
            format!("overlapped, {lanes} on the card")
        },
        if ahead { ", starts made ahead" } else { "" },
        wall / n as f64,
        all.join(" ")
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |k: &str| {
        args.iter()
            .position(|a| a == k)
            .and_then(|i| args.get(i + 1).cloned())
    };
    let names = value("--spots").unwrap_or(NAMES.into());
    let repeat: usize = value("--repeat").map_or(1, |v| v.parse().expect("repeat"));
    let cpu = args.iter().any(|a| a == "--cpu");
    let card = cfg!(feature = "gpu") && !args.iter().any(|a| a == "--no-card");
    let ahead = args.iter().any(|a| a == "--ahead");
    #[cfg(feature = "gpu")]
    if let Some(kinds) = value("--batch") {
        let _turn = solver::gpu_turn::take();
        let n = value("--flops").map_or(8, |v| v.parse().expect("flops"));
        let lanes = value("--lanes").unwrap_or("0,1,2".into());
        // the kernels are compiled once a process: not a flop's time
        batch("4bp-lean", 1, 0, ahead);
        for kind in kinds.split(',') {
            for _ in 0..repeat {
                for l in lanes.split(',') {
                    batch(kind, n, l.parse().expect("lanes"), ahead);
                }
            }
        }
        return;
    }
    let turn = card.then(solver::gpu_turn::take);
    #[cfg(feature = "gpu")]
    let _keep = (card && ahead).then(solver::gpu::KeepStaging::new);
    for name in names.split(',') {
        for _ in 0..repeat {
            if card {
                run(name, true, Storage::F32, ahead);
            }
        }
        if cpu {
            run(name, false, Storage::F32, false);
            run(name, false, Storage::Compressed, false);
        }
    }
    drop(turn);
}
