//! Rounds of a three-player solve on an Apple silicon GPU against the CPU
//! engine; `metal_bench` is the same for two players.
//!
//!   cargo run --release -p solver --features metal --example metal_three_bench -- \
//!       [river|turn-tiny|turn-small|turn|turn-side|turn-prizes|turn-big|flop-small|
//!        flop-prizes|flop]... \
//!       [--pairs N] [--rounds N] [--reversed] [--metal-only]
//!
//! Every pair runs both engines from nothing for the same number of rounds,
//! one after the other, the order changing from pair to pair. `cores` is how
//! many processors the CPU engine really got: on a busy machine its times say
//! little, the processor time a round takes still does.

#[cfg(not(all(feature = "metal", target_os = "macos")))]
fn main() {
    eprintln!("needs macOS and --features metal");
}

#[cfg(all(feature = "metal", target_os = "macos"))]
fn main() {
    use solver::{
        metal::three::{self, MwMetalSolver},
        multiway::{MwSolver, MwSpot, MwSpotConfig},
        tree::{parse_sizes, StreetSizing},
        Storage,
    };
    use std::{sync::Arc, time::Instant};

    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |name: &str| {
        let at = args.iter().position(|a| a == name)?;
        Some(args[at + 1].parse::<usize>().expect("a number"))
    };
    let pairs = number("--pairs").unwrap_or(3);
    let metal_only = args.iter().any(|a| a == "--metal-only");
    let reversed = args.iter().any(|a| a == "--reversed") as usize;
    let mut names: Vec<&str> = (args.iter().map(String::as_str))
        .filter(|a| !a.starts_with("--") && a.parse::<usize>().is_err())
        .collect();
    if names.is_empty() {
        names = vec!["river", "turn-small", "turn", "flop-small", "turn-prizes"];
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
        // a single-raised pot 100 bb deep, 10 chips a bb
        let text = std::fs::read_to_string("bench/multiway/turn_srp.json");
        let mut cfg: MwSpotConfig =
            serde_json::from_str(&text.expect("run in the repo root")).unwrap();
        let menu = |cfg: &mut MwSpotConfig, bets: [&str; 3], raises: [&str; 3]| {
            let of = |i: usize| StreetSizing {
                bet: parse_sizes(bets[i]).unwrap(),
                raise: parse_sizes(raises[i]).unwrap(),
                donk: vec![],
            };
            cfg.tree.sizing = std::array::from_fn(|_| std::array::from_fn(of));
        };
        let narrow = [
            "TT-22,AQs-ATs,KQs-KTs,QJs,JTs,T9s,98s,87s,76s,AQo,KQo",
            "QQ-22,AKs-A8s,KQs-KTs,QJs-QTs,JTs,T9s,98s,87s,AKo-AJo,KQo",
            "AA-88,AKs-ATs,A5s-A4s,KQs-KJs,QJs,JTs,AKo-AQo,KQo",
        ]
        .map(String::from);
        // (what My Hands gives a flop with the fewest bet sizes)
        let lean = |cfg: &mut MwSpotConfig| menu(cfg, ["50", "75", "75"], ["", "", ""]);
        // (side pots too: then every kind of prize comes up)
        let prizes = |cfg: &mut MwSpotConfig| {
            cfg.tree.stacks = [975.0, 400.0, 650.0];
            let prizes = r#"{"payouts": [50, 30, 20], "others": [1200.0, 300.0]}"#;
            cfg.tree.icm = Some(serde_json::from_str(prizes).unwrap());
        };
        match name {
            "river" => cfg.board = "Ks7h2d5c3s".into(),
            "turn-tiny" => {
                (cfg.tree.starting_pot, cfg.tree.stacks) = (240.0, [150.0; 3]);
                cfg.ranges = narrow;
                lean(&mut cfg);
            }
            "turn-small" => {
                (cfg.tree.starting_pot, cfg.tree.stacks) = (240.0, [760.0; 3]);
                cfg.ranges = narrow;
                lean(&mut cfg);
            }
            "turn" => {}
            "turn-side" => cfg.tree.stacks = [975.0, 400.0, 650.0],
            "turn-big" => menu(&mut cfg, ["33 75"; 3], ["100"; 3]),
            "flop-small" => {
                cfg.board = "Ks7s2s".into();
                lean(&mut cfg);
            }
            "flop" => {
                cfg.board = "Ks7h2d".into();
                lean(&mut cfg);
            }
            "turn-prizes" => prizes(&mut cfg),
            "flop-prizes" => {
                cfg.board = "Ks7s2s".into();
                lean(&mut cfg);
                prizes(&mut cfg);
            }
            _ => panic!("no such spot: {name}"),
        }
        let spot = Arc::new(MwSpot::new(cfg).unwrap());
        let entries = three::walked_entries(&spot);
        // enough for a second or so of the slower engine
        let rounds = (3e8 / entries).clamp(4.0, 500.0) as usize;
        let rounds = number("--rounds").unwrap_or(rounds);
        println!(
            "\n{name}: {} nodes, {:.2} million entries a round, {:?} hands, {rounds} rounds",
            spot.tree.nodes.len(),
            entries / 1e6,
            [0, 1, 2].map(|p| spot.hands[p].len()),
        );
        let pot = spot.tree.config.starting_pot;
        let run = |which: usize| -> Result<(), String> {
            let storage = [Storage::Compressed, Storage::F32, Storage::Compressed][which];
            let mut s = MwSolver::new(spot.clone(), storage);
            let before = load();
            let (t, c) = (Instant::now(), cpu_time());
            let (secs, check, extra, gap, cores);
            if which < 2 {
                (0..rounds).for_each(|_| s.iterate());
                secs = t.elapsed().as_secs_f64();
                cores = (cpu_time() - c) / secs;
                extra = 0.0;
                let t = Instant::now();
                gap = s.progress(0.0).exploit_chips;
                check = t.elapsed().as_secs_f64();
            } else {
                let mut m = MwMetalSolver::new(&s)?;
                let setup = t.elapsed().as_secs_f64();
                let t = Instant::now();
                (0..rounds).try_for_each(|_| m.iterate())?;
                m.synchronize()?;
                secs = t.elapsed().as_secs_f64();
                cores = 0.0;
                let t = Instant::now();
                gap = m.progress(0.0)?.exploit_chips;
                check = t.elapsed().as_secs_f64();
                let t = Instant::now();
                m.sync_to_cpu(&mut s)?;
                extra = setup + t.elapsed().as_secs_f64();
                if metal_only {
                    println!("  {:.0} MB of GPU buffers", m.bytes() as f64 / 1e6);
                }
            }
            println!(
                "  {:8} {:9.3} ms/round  check {:8.2} ms  start+copy {:6.2} s  gap {:.4}% pot  load {before:.1}  cores {cores:.2} ({:.3} core-ms/round)",
                ["cpu i16", "cpu f32", "metal"][which],
                secs * 1e3 / rounds as f64,
                check * 1e3,
                extra,
                gap / pot * 100.0,
                secs * cores * 1e3 / rounds as f64
            );
            Ok(())
        };
        for pair in 0..pairs {
            println!(" pair {}", pair + 1);
            let mut order = if metal_only { vec![2] } else { vec![0, 1, 2] };
            if (pair + reversed) % 2 == 1 {
                order.reverse();
            }
            for which in order {
                if let Err(why) = run(which) {
                    println!("  metal    refused: {why}");
                }
            }
        }
    }
}
