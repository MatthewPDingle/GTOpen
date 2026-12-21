//! Where the time of a report flop (or a My Hands flop) goes, step by step:
//! building the tree, the arenas, the card's plan, the upload, the rounds,
//! the accuracy checks, the read-back and the read-out for the report. Then
//! the same spot on the processor, for spots small enough to compare.
//!
//! cargo run --release -p solver --features gpu --example report_phases -- [--cpu] [--spots a,b] [--repeat n]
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

fn run(name: &str, on_card: bool, storage: Storage) {
    let mut c = Clock(Vec::new(), Instant::now());
    let built = Arc::new(Spot::new(spot(name)).expect("spot"));
    c.mark("tree");
    let nodes = built.tree.nodes.len();
    let need = built.vram_estimate_bytes() as f64 / 1e6;
    c.mark("estimate");
    let mut s = Solver::with_storage(built, storage);
    c.mark("arenas");
    let pot = s.spot.tree.config.starting_pot;
    let mut rounds = 0;
    let pct;
    if on_card {
        #[cfg(not(feature = "gpu"))]
        return;
        #[cfg(feature = "gpu")]
        {
            // built again inside `GpuSolver::new`: its share of `start`
            drop(solver::gpu::plan::GpuPlan::build(
                &s.spot,
                s.use_isomorphism,
            ));
            c.mark("(plan)");
            let mut g = match solver::gpu::GpuSolver::new(&s) {
                Ok(g) => g,
                Err(e) => return println!("{name}: not on the card: {e}"),
            };
            c.mark("start");
            loop {
                g.iterate().expect("round");
                rounds += 1;
                if rounds % 20 == 0 || rounds >= ROUNDS {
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
            if rounds % 20 == 0 || rounds >= ROUNDS {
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
    let total: f64 = c.0.iter().filter(|x| x.0 != "(plan)").map(|x| x.1).sum();
    let parts: Vec<String> = c.0.iter().map(|(k, v)| format!("{k} {v:.1}")).collect();
    println!(
        "{name:12} {} {storage:?} nodes {nodes} card {need:.0} MB arenas {mb:.0} MB rounds {rounds} {pct:.4}% total {total:.0} | {}",
        if on_card { "card" } else { "cpu " },
        parts.join(", ")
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
    let turn = card.then(solver::gpu_turn::take);
    for name in names.split(',') {
        for _ in 0..repeat {
            if card {
                run(name, true, Storage::F32);
            }
        }
        if cpu {
            run(name, false, Storage::F32);
            run(name, false, Storage::Compressed);
        }
    }
    drop(turn);
}
