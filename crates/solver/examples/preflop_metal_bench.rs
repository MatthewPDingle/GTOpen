//! Rounds of the Preflop Lab on an Apple silicon GPU against the CPU engine.
//!
//!   cargo run --release -p solver --features metal --example preflop_metal_bench -- \
//!       [2|4|6|8|6icm|settings.json]... [--pairs N] [--reversed] [--metal-only] [--deck] \
//!       [--samples 64|256|1024]
//!
//! To be run in the repo root. A game first goes through 52 rounds on the GPU,
//! so that both engines are timed on a solve that is under way (later rounds
//! have more pots to price than the first). Then every pair times both for a
//! second or more, one after the other, the order changing from pair to pair.
//! `cores` is how many processors the CPU engine really got: on a busy machine
//! its times say little. Pots of three go by the exact table as in the app's new
//! games, with `--deck` by the sample deals as in older ones. The GPU learns on
//! 64 of the 1,024 sample deals, which is one of the steps a solve goes through in
//! the app (`preflop/sample_steps.rs`), or on what `--samples` says, and the CPU on
//! what it reads at that step (`preflop/sample_share.rs`).
//!
//! The leaf nets are not in the time of a round. A line of its own says what they
//! cost a solve on the GPU, asked there and asked by the CPU: at a refresh, with
//! all that comes with it, and at a check.

#[cfg(not(all(feature = "metal", target_os = "macos")))]
fn main() {
    eprintln!("needs macOS and --features metal");
}

#[cfg(all(feature = "metal", target_os = "macos"))]
fn main() {
    use solver::{
        metal::preflop::MetalPreflop,
        preflop::{
            equity::EquityTable,
            multiway,
            sample_steps::{SampleSteps, STEPS},
            three_way, PreflopSolver,
        },
    };
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

    let args: Vec<String> = std::env::args().skip(1).collect();
    let pairs = args
        .iter()
        .position(|a| a == "--pairs")
        .map_or(3, |i| args[i + 1].parse::<usize>().expect("--pairs N"));
    let samples = args
        .iter()
        .position(|a| a == "--samples")
        .map_or(64, |i| args[i + 1].parse::<u32>().expect("--samples N"));
    let metal_only = args.iter().any(|a| a == "--metal-only");
    let reversed = args.iter().any(|a| a == "--reversed") as usize;
    let mut names: Vec<&str> = Vec::new();
    let mut words = args.iter().map(String::as_str);
    while let Some(word) = words.next() {
        match word {
            "--pairs" | "--samples" => drop(words.next()),
            _ if word.starts_with("--") => {}
            _ => names.push(word),
        }
    }
    if names.is_empty() {
        names = vec!["2", "4", "6", "8", "6icm"];
    }
    // seconds of processor time so far
    let cpu_time = || unsafe {
        let mut u: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut u);
        let s = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 * 1e-6;
        s(u.ru_utime) + s(u.ru_stime)
    };
    println!(
        "{} CPU threads, the GPU's rounds on {samples} samples",
        rayon::current_num_threads()
    );
    let equity = Arc::new(EquityTable::standard());
    let model = match args.iter().any(|a| a == "--deck") {
        true => multiway::MODEL,
        false => three_way::MODEL,
    };
    for name in names {
        let config = serde_json::from_value(game(name)).expect("a game's settings");
        let mut s = PreflopSolver::new(config, equity.clone()).unwrap();
        assert!(s.realization_note.is_empty(), "{}", s.realization_note);
        s.set_multiway_equity_model(model).unwrap();
        let step = STEPS.iter().find(|(_, deals)| *deals == samples);
        let gap = step.map_or(0.0, |(gap, _)| *gap);
        s.learn_on(Some(&SampleSteps::new(false).go_on(gap)));
        let mut gpu = MetalPreflop::new(&s).unwrap();
        gpu.learn_on(samples).unwrap();
        println!(
            "\n{name}: {} nodes, {:.0} MB on the CPU, {:.0} MB more on the GPU",
            s.nodes.len(),
            s.arena_mb(),
            gpu.bytes() as f64 / 1e6
        );
        const START: u32 = 52;
        while s.iteration < START {
            gpu.iterate(&mut s, None).unwrap();
        }
        gpu.sync_to_cpu(&mut s).unwrap();
        drop(gpu);
        let has_nets = s.leaf_terminals().is_some();
        s.leaf_refresh_every(u32::MAX);

        // milliseconds a round, over a second at least
        let time = |round: &mut dyn FnMut(u32)| {
            let (t, mut rounds) = (Instant::now(), 0);
            while rounds < 2 || t.elapsed().as_secs_f64() < 1.0 {
                round(START + rounds % 40);
                rounds += 1;
            }
            (t, rounds as f64)
        };
        let mut best = [f64::MAX; 2];
        for pair in 0..pairs {
            let mut order = if metal_only { vec![1] } else { vec![0, 1] };
            if (pair + reversed) % 2 == 1 {
                order.reverse();
            }
            for which in order {
                print!("  pair {} {}", pair + 1, ["cpu  ", "metal"][which]);
                let ms = if which == 0 {
                    let c = cpu_time();
                    let (t, rounds) = time(&mut |at| {
                        s.iteration = at;
                        s.iterate();
                    });
                    let secs = t.elapsed().as_secs_f64();
                    let cores = (cpu_time() - c) / secs;
                    let t = Instant::now();
                    s.check_accuracy();
                    let check = t.elapsed().as_secs_f64() * 1e3;
                    let ms = secs * 1e3 / rounds;
                    println!(" {ms:10.3} ms/round  check {check:9.2} ms  cores {cores:.2}");
                    ms
                } else {
                    // (a GPU that has rested is up to half as fast again for some
                    // seconds, so every engine gets the same rest)
                    std::thread::sleep(Duration::from_secs(2));
                    let t = Instant::now();
                    let mut gpu = MetalPreflop::new(&s).unwrap();
                    gpu.learn_on(samples).unwrap();
                    let start = t.elapsed().as_secs_f64();
                    let (t, rounds) = time(&mut |mut at| {
                        gpu.try_iterate(&mut at, None).unwrap();
                    });
                    gpu.synchronize().unwrap();
                    let ms = t.elapsed().as_secs_f64() * 1e3 / rounds;
                    let t = Instant::now();
                    gpu.gaps_and_evs().unwrap();
                    let check = t.elapsed().as_secs_f64() * 1e3;
                    let t = Instant::now();
                    gpu.sync_to_cpu(&mut s).unwrap();
                    let copy = t.elapsed().as_secs_f64() * 1e3;
                    println!(
                        " {ms:10.3} ms/round  check {check:9.2} ms  start {start:.2} s  copy {copy:.1} ms"
                    );
                    if has_nets {
                        nets(&mut gpu, &mut s);
                    }
                    ms
                };
                best[which] = best[which].min(ms);
            }
        }
        if !metal_only {
            println!("  the best of each: {:.1} times", best[0] / best[1]);
        }
    }
}

/// What the leaf nets cost: on the GPU and on the CPU, one right after the other.
#[cfg(all(feature = "metal", target_os = "macos"))]
fn nets(gpu: &mut solver::metal::preflop::MetalPreflop, s: &mut solver::preflop::PreflopSolver) {
    use std::{sync::atomic::AtomicBool, time::Instant};

    const DUE: u32 = 100;
    let stop = AtomicBool::new(true);
    print!("          nets:");
    for asks in ["on the GPU", "on the CPU"] {
        if asks == "on the CPU" {
            gpu.leave_nets_to_cpu();
        }
        assert_eq!(gpu.runs_the_nets(s), asks == "on the GPU");
        // (a round that is stopped before it starts leaves the current
        // strategies' reaches, as a refresh in a solve finds and leaves them)
        let mut at = DUE;
        gpu.try_iterate(&mut at, Some(&stop)).unwrap();
        s.leaf_refresh_every(DUE);
        let t = Instant::now();
        gpu.refresh_leaves(s, DUE).unwrap();
        gpu.try_iterate(&mut at, Some(&stop)).unwrap();
        let refresh = t.elapsed().as_secs_f64() * 1e3;
        // off the schedule, so that the check has to ask as well
        s.iteration = DUE + 1;
        let t = Instant::now();
        gpu.leaf_measure_begin(s).unwrap();
        gpu.gaps_and_evs().unwrap();
        s.leaf_measure_end();
        gpu.upload_leaf_corr(s).unwrap();
        let check = t.elapsed().as_secs_f64() * 1e3;
        s.leaf_refresh_every(u32::MAX);
        print!(" {asks} {refresh:.2} ms a refresh, {check:.2} ms a check;");
    }
    println!();
}

/// The games the Lab's page builds from its own settings, for so many seats.
#[cfg(all(feature = "metal", target_os = "macos"))]
fn game(name: &str) -> serde_json::Value {
    use serde_json::json;
    let cash = |positions: &[&str]| {
        let mut posts = vec![0.0; positions.len()];
        posts[positions.len() - 2..].copy_from_slice(&[0.5, 1.0]);
        json!({"positions": positions, "posts": posts, "stack": 100.0, "limp": true,
            "open_raises": [2.5, 4.0], "raise_mults": [3.0], "raise_mults_oop": [4.0],
            "fourbet_mults": [2.3], "fourbet_mults_oop": [2.7], "limper_extra": 1.0,
            "caller_extra": 1.0, "max_raises": 3, "allin_threshold": 0.3, "rake_pct": 5.0,
            "rake_cap": 3.0, "no_flop_no_drop": true, "realization": "leafnet",
            "leaf_net": "v4", "leaf_net_3p": "v1", "card_removal": true,
            "folded_cards": positions.len() > 2})
    };
    match name {
        "2" => cash(&["SB", "BB"]),
        "4" => cash(&["CO", "BTN", "SB", "BB"]),
        "6" => cash(&["UTG", "HJ", "CO", "BTN", "SB", "BB"]),
        // a live game with two blinds of the same size
        "8" => json!({"positions": ["UTG", "UTG1", "MP", "HJ", "CO", "BTN", "SB", "BB"],
            "posts": [0, 0, 0, 0, 0, 0, 1, 1], "stack": 150.0, "limp": true,
            "open_raises": [7.5, 10.0], "raise_mults": [3.0], "raise_mults_oop": [4.0],
            "limper_extra": 1.0, "caller_extra": 1.0, "max_raises": 2, "allin_threshold": 0.3,
            "rake_pct": 10.0, "rake_cap": 8.5, "no_flop_no_drop": true,
            "realization": "leafnet", "leaf_net": "v4", "leaf_net_3p": "v1",
            "card_removal": true, "folded_cards": true}),
        // six left of eight, with six prizes
        "6icm" => json!({"positions": ["UTG", "MP", "CO", "BTN", "SB", "BB"],
            "posts": [0.0, 0.0, 0.0, 0.0, 0.5, 1.0], "stack": 20.0, "bb_ante": 1.0,
            "limp": true, "open_raises": [2.0], "raise_mults": [3.0], "max_raises": 3,
            "add_allin": true, "allin_threshold": 0.3, "realization": "leafnet",
            "leaf_net": "v4", "leaf_net_3p": "v1", "leaf_net_icm": "v1", "card_removal": true,
            "folded_cards": true,
            "icm": {"payouts": [40, 25, 15, 10, 6, 4], "field": [15, 30], "stack_off_3p": 0.2}}),
        path => {
            let text = std::fs::read_to_string(path).expect("no such game, and no such file");
            serde_json::from_str(&text).unwrap()
        }
    }
}
