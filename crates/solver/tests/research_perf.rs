//! Frozen, manual workloads for the 2026-09-07 autoresearch run.
use std::{sync::Arc, time::Instant};

use solver::{
    preflop::{equity::EquityTable, PreflopConfig, PreflopSolver},
    query::PostflopStats,
    tree::{parse_sizes, StreetSizing, TreeConfig},
    Solver, Spot, SpotConfig, Storage,
};

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}
fn hash(bytes: &[u8]) -> String {
    let h = bytes.iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ *b as u64).wrapping_mul(0x100000001b3)
    });
    format!("{h:016x}")
}
fn spot_config() -> SpotConfig {
    let sizing = |bet, raise| StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    };
    SpotConfig {
        board: "Qs7h2d".into(),
        range_oop: "AA,KK,QQ,99,77,55,AQs,KQs,QJs,T9s,87s,AQo,KQo,A5s".into(),
        range_ip: "AA,KK,QQ,JJ,TT,88,66,AKs,AQs,KQs,JTs,98s,76s,AKo,AJo".into(),
        tree: TreeConfig {
            starting_pot: 10.0,
            effective_stack: 40.0,
            oop: [sizing("50", "100"), sizing("50", ""), sizing("50", "")],
            ip: [sizing("50", "100"), sizing("50", ""), sizing("50", "")],
            ..Default::default()
        },
    }
}

#[test]
#[ignore = "manual CPU timing and deterministic state fingerprint"]
fn cpu_preflop() {
    let eq_path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../cache/preflop_eq169.bin");
    let eq = Arc::new(EquityTable::load_or_build(eq_path, 20000));
    let cfg: PreflopConfig = serde_json::from_value(serde_json::json!({
        "positions":["UTG","HJ","CO","BTN","SB","BB"], "stack":100.0,
        "posts":[0.0,0.0,0.0,0.0,0.5,1.0], "ante":0.0, "limp":true,
        "open_raises":[2.5,4.0], "raise_mults":[3.0], "max_raises":3,
        "add_allin":false, "allin_threshold":0.85,
        "rake_pct":5.0, "rake_cap":3.0, "no_flop_no_drop":true,
        "realization":"static"
    }))
    .unwrap();
    let mut s = PreflopSolver::new(cfg, eq).unwrap();
    for _ in 0..3 {
        s.iterate();
    }
    let mut times = Vec::new();
    let mut checks = Vec::new();
    let mut last = (Vec::new(), Vec::new());
    for _ in 0..3 {
        let start = Instant::now();
        for _ in 0..5 {
            s.iterate();
        }
        times.push(start.elapsed().as_secs_f64() * 200.0);
        let start = Instant::now();
        last = s.gaps_and_evs();
        checks.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    let (r, t) = s.arena_snapshot();
    let bytes: Vec<u8> = r.iter().chain(&t).flat_map(|v| v.to_le_bytes()).collect();
    println!(
        "METRIC_JSON {}",
        serde_json::json!({
            "metrics":{"cpu.preflop.iteration_ms":median(times),
                "cpu.preflop.check_ms":median(checks), "cpu.preflop.arena_mb":s.arena_mb()},
            "nodes":s.nodes.len(), "iteration":s.iteration, "arena_hash":hash(&bytes),
            "gaps":last.0, "evs":last.1
        })
    );
}

#[test]
#[ignore = "manual CPU, reports, profiles, build and save/load timings"]
fn lifecycle() {
    let mut builds = Vec::new();
    for _ in 0..3 {
        let start = Instant::now();
        let spot = Spot::new(spot_config()).unwrap();
        builds.push(start.elapsed().as_secs_f64() * 1000.0);
        std::hint::black_box(&spot);
    }
    let mut s = Solver::new(Arc::new(Spot::new(spot_config()).unwrap()));
    for _ in 0..3 {
        s.iterate();
    }
    let mut times = Vec::new();
    for _ in 0..3 {
        let start = Instant::now();
        for _ in 0..5 {
            s.iterate();
        }
        times.push(start.elapsed().as_secs_f64() * 200.0);
    }
    s.ensure_symmetric();
    let exploit = s.exploitability();
    let mut reports = Vec::new();
    let mut report_hash = String::new();
    for _ in 0..3 {
        let start = Instant::now();
        let lines = s.report_lines();
        reports.push(start.elapsed().as_secs_f64() * 1000.0);
        let h = hash(&serde_json::to_vec(&lines).unwrap());
        if !report_hash.is_empty() {
            assert_eq!(h, report_hash);
        }
        report_hash = h;
    }
    std::fs::create_dir_all("target/research-fixtures").unwrap();
    let file = "target/research-fixtures/lifecycle.gto";
    let mut saves = Vec::new();
    let mut loads = Vec::new();
    let mut compressed_loads = Vec::new();
    let mut save_hash = String::new();
    for _ in 0..3 {
        let start = Instant::now();
        s.save(file).unwrap();
        saves.push(start.elapsed().as_secs_f64() * 1000.0);
        let h = hash(&std::fs::read(file).unwrap());
        if !save_hash.is_empty() {
            assert_eq!(h, save_hash);
        }
        save_hash = h;
        let start = Instant::now();
        let loaded = Solver::load(file).unwrap();
        loads.push(start.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(loaded.iteration, s.iteration);
        assert_eq!(loaded.exploitability().to_bits(), exploit.to_bits());
        drop(loaded);
        let start = Instant::now();
        let loaded = Solver::load_with_storage(file, Storage::Compressed).unwrap();
        compressed_loads.push(start.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(loaded.iteration, s.iteration);
        assert!((loaded.exploitability() - exploit).abs() < 1e-3);
    }
    let save_mb = std::fs::metadata(file).unwrap().len() as f64 / 1e6;
    let stats = PostflopStats {
        contextual_betting: None,
        cbet: [80.0, 60.0, 40.0],
        fold_to_bet: [65.0, 60.0, 55.0],
        fold_to_pot: None,
        raise_bet: 8.0,
        donk: 10.0,
        bet_size: "min".into(),
        lead: None,
        stab: None,
        bet_pct: None,
    };
    let mut profiles = Vec::new();
    let mut profile_hash = String::new();
    for _ in 0..3 {
        let start = Instant::now();
        let summary = s.lock_profile(1, &stats, Some(1)).unwrap();
        profiles.push(start.elapsed().as_secs_f64() * 1000.0);
        let h = hash(&serde_json::to_vec(&summary).unwrap());
        if !profile_hash.is_empty() {
            assert_eq!(h, profile_hash);
        }
        profile_hash = h;
    }
    println!(
        "METRIC_JSON {}",
        serde_json::json!({
            "metrics":{"lifecycle.build_ms":median(builds), "cpu.postflop.iteration_ms":median(times),
                "lifecycle.report_lines_ms":median(reports), "lifecycle.profile_ms":median(profiles),
                "lifecycle.save_ms":median(saves), "lifecycle.load_ms":median(loads),
                "lifecycle.compressed_load_ms":median(compressed_loads), "lifecycle.save_mb":save_mb,
                "cpu.postflop.arena_mb":s.arena_bytes() as f64 / 1e6},
            "nodes":s.spot.tree.nodes.len(), "iteration":s.iteration, "exploitability":exploit,
            "report_hash":report_hash, "profile_hash":profile_hash, "save_hash":save_hash
        })
    );
}
