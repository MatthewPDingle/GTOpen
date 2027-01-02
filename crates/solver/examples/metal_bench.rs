//! Rounds a second on an Apple silicon GPU against the CPU engine.
//!
//!   cargo run --release -p solver --features metal --example metal_bench -- \
//!       [river|river-wide|river-big|turn-small|turn-mid|turn|flop-small|bench]... [--pairs N] [--reversed] [--metal-only]
//!       [--prize CHIPS]
//!
//! Every pair runs both engines from nothing for the same number of rounds,
//! one after the other, the order changing from pair to pair. The CPU runs
//! with both of its stores (f32 and 16-bit), the GPU as the app would use it.
//! `cores` is how many processors the CPU engine really got: on a busy machine
//! its times say little, the processor time a round takes still does.
//!
//! `--prize` puts 7-2 into both ranges and a seven-deuce prize on it. With 0
//! chips there is none: the same hands, to compare with.

#[cfg(not(all(feature = "metal", target_os = "macos")))]
fn main() {
    eprintln!("needs macOS and --features metal");
}

#[cfg(all(feature = "metal", target_os = "macos"))]
fn main() {
    use solver::{
        metal::MetalSolver, seven_deuce::SevenDeucePrize, Solver, Spot, SpotConfig, Storage,
    };
    use std::{sync::Arc, time::Instant};

    let args: Vec<String> = std::env::args().skip(1).collect();
    let pairs = args
        .iter()
        .position(|a| a == "--pairs")
        .map_or(3, |i| args[i + 1].parse::<usize>().expect("--pairs N"));
    let prize = (args.iter().position(|a| a == "--prize"))
        .map(|i| args[i + 1].parse::<u32>().expect("--prize CHIPS") as f64);
    let metal_only = args.iter().any(|a| a == "--metal-only");
    let reversed = args.iter().any(|a| a == "--reversed") as usize;
    let mut names: Vec<&str> = (args.iter().map(String::as_str))
        .filter(|a| !a.starts_with("--") && a.parse::<usize>().is_err())
        .collect();
    if names.is_empty() {
        names = vec!["river", "river-wide", "turn", "flop-small", "bench"];
    }
    let load = || {
        let mut l = [0f64; 3];
        unsafe { libc::getloadavg(l.as_mut_ptr(), 3) };
        l[0]
    };
    // seconds of processor time so far: how many cores a run really got
    let cpu_time = || unsafe {
        let mut u: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut u);
        let s = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 * 1e-6;
        s(u.ru_utime) + s(u.ru_stime)
    };
    println!("{} CPU threads", rayon::current_num_threads());
    for name in names {
        let text = std::fs::read_to_string("bench_spot.json").expect("run in the repo root");
        let mut cfg: SpotConfig = serde_json::from_str(&text).unwrap();
        // rounds: enough for a second or so of the slower engine
        let rounds = match name {
            "river" => {
                cfg.board = "Ks7h2d9c4s".into();
                2000
            }
            "river-wide" => {
                cfg.board = "Ks7h2d9c4s".into();
                cfg.range_oop = "22+,A2s+,K2s+,Q2s+,J2s+,T2s+,92s+,82s+,72s+,62s+,52s+,42s+,32s,A2o+,K2o+,Q2o+,J2o+,T2o+,92o+,82o+,72o+,62o+,52o+,42o+,32o".into();
                cfg.range_ip = "22+,A2s+,K2s+,Q2s+,J2s+,T2s+,92s+,82s+,72s+,62s+,52s+,42s+,32s,A2o+,K2o+,Q2o+,J2o+,T2o+,92o+,82o+,72o+,62o+,52o+,42o+,32o".into();
                1000
            }
            "river-big" => {
                cfg.board = "Ks7h2d9c4s".into();
                for street in cfg.tree.oop.iter_mut().chain(cfg.tree.ip.iter_mut()) {
                    street.bet = solver::parse_sizes("25,50,75,150").unwrap();
                    street.raise = solver::parse_sizes("50,100").unwrap();
                }
                1000
            }
            "turn-small" => {
                cfg.board = "Ks7h2d9c".into();
                cfg.tree.effective_stack = 60.0;
                cfg.range_oop = "TT,99,88,77,AQs,AJs,JTs,T9s,87s,KQo".into();
                cfg.range_ip = "QQ,JJ,TT,KQs,QJs,T9s,98s,AQo".into();
                1000
            }
            "turn-mid" => {
                cfg.board = "Ks7h2d9c".into();
                cfg.tree.effective_stack = 60.0;
                1000
            }
            "turn" => {
                cfg.board = "Ks7h2d9c".into();
                200
            }
            "flop-small" => {
                cfg.tree.effective_stack = 150.0;
                60
            }
            "bench" => 20,
            _ => panic!("no such spot: {name}"),
        };
        if let Some(gain) = prize {
            cfg.range_oop += ",72";
            cfg.range_ip += ",72";
            cfg.tree.seven_deuce = (gain > 0.0).then_some(SevenDeucePrize {
                gain,
                pay: gain,
                suited: true,
            });
        }
        let spot = Arc::new(Spot::new(cfg).unwrap());
        println!(
            "\n{name}: {} nodes, work {}, {}x{} hands, {rounds} rounds",
            spot.tree.nodes.len(),
            solver::metal::tree_work(&spot),
            spot.hands[0].len(),
            spot.hands[1].len()
        );
        let run = |which: usize| {
            let storage = [Storage::Compressed, Storage::F32, Storage::Compressed][which];
            let mut s = Solver::with_storage(spot.clone(), storage);
            let before = load();
            let (t, c) = (Instant::now(), cpu_time());
            if which < 2 {
                for _ in 0..rounds {
                    s.iterate();
                }
                let secs = t.elapsed().as_secs_f64();
                let cores = (cpu_time() - c) / secs;
                let t = Instant::now();
                let e = s.exploitability();
                let check = t.elapsed().as_secs_f64();
                (secs, check, 0.0, e, before, cores)
            } else {
                let mut m = MetalSolver::new(&s).unwrap();
                let setup = t.elapsed().as_secs_f64();
                let t = Instant::now();
                for _ in 0..rounds {
                    m.iterate().unwrap();
                }
                m.synchronize().unwrap();
                let secs = t.elapsed().as_secs_f64();
                let t = Instant::now();
                let e = m.exploitability(&s).unwrap();
                let check = t.elapsed().as_secs_f64();
                let t = Instant::now();
                m.sync_to_cpu(&mut s).unwrap();
                let extra = setup + t.elapsed().as_secs_f64();
                if metal_only {
                    println!("  {:.0} MB of GPU buffers", m.bytes() as f64 / 1e6);
                }
                (secs, check, extra, e, before, 0.0)
            }
        };
        let pot = spot.tree.config.starting_pot;
        for pair in 0..pairs {
            let mut order = if metal_only { vec![2] } else { vec![0, 1, 2] };
            if (pair + reversed) % 2 == 1 {
                order.reverse();
            }
            for which in order {
                let (secs, check, extra, e, load, cores) = run(which);
                println!(
                    "  pair {} {:8} {:9.3} ms/round  check {:8.2} ms  start+copy {:6.2} s  gap {:.4}% pot  load {load:.1}  cores {cores:.2} ({:.3} core-ms/round)",
                    pair + 1,
                    ["cpu i16", "cpu f32", "metal"][which],
                    secs * 1e3 / rounds as f64,
                    check * 1e3,
                    extra,
                    e / pot * 100.0,
                    secs * cores * 1e3 / rounds as f64
                );
            }
        }
    }
}
