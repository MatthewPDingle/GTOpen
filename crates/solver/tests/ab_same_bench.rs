#![cfg(feature = "gpu")]
//! Is everything that fits the card the same as before, and as fast? Compiled
//! unchanged on master and on the branch; prints digests of whole solves (bit
//! for bit where the card's solve repeats) and times. Not for the repository.
use solver::{
    gpu::GpuSolver,
    multiway::{
        gpu::{MwGpuOptions, MwGpuSolver},
        MwSolver, MwSpot, MwSpotConfig, MwTreeConfig,
    },
    query::LockMode,
    store::Store,
    tree::parse_sizes,
    Algorithm, Solver, Spot, SpotConfig, Storage,
};
use std::{hash::Hasher, sync::Arc, time::Instant};

fn spot(board: &str) -> Arc<Spot> {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../bench_spot.json");
    let mut c: SpotConfig = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
    c.board = board.into();
    Arc::new(Spot::new(c).unwrap())
}
fn digest(stores: &[&Store]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for s in stores {
        match s {
            Store::F32(b) => b.as_slice().iter().for_each(|v| h.write_u32(v.to_bits())),
            Store::I16 { q, scale } => {
                q.as_slice().iter().for_each(|v| h.write_i16(*v));
                scale
                    .as_slice()
                    .iter()
                    .for_each(|v| h.write_u32(v.to_bits()))
            }
            Store::U16 { q, scale } => {
                q.as_slice().iter().for_each(|v| h.write_u16(*v));
                scale
                    .as_slice()
                    .iter()
                    .for_each(|v| h.write_u32(v.to_bits()))
            }
        }
    }
    h.finish()
}
fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// start-up, ms a round (median of six blocks of 40), a check, the download
fn heads_up(label: &str, s: &mut Solver, start: impl Fn(&Solver) -> GpuSolver) {
    let turn = solver::gpu_turn::take();
    let warm = start(s);
    drop(warm);
    let t = Instant::now();
    let mut g = start(s);
    let up = t.elapsed().as_secs_f64() * 1e3;
    (0..20).for_each(|_| g.iterate().unwrap());
    g.exploitability(s).unwrap();
    let (mut rounds, mut checks) = (vec![], vec![]);
    let mut e = 0.0;
    for _ in 0..6 {
        let t = Instant::now();
        (0..40).for_each(|_| g.iterate().unwrap());
        e = g.exploitability(s).unwrap();
        let a = t.elapsed().as_secs_f64();
        let t = Instant::now();
        e = e.max(g.exploitability(s).unwrap());
        let c = t.elapsed().as_secs_f64();
        rounds.push((a - c) / 40.0 * 1e3);
        checks.push(c * 1e3);
    }
    let what = g.describe();
    let t = Instant::now();
    g.sync_to_cpu(s).unwrap();
    let down = t.elapsed().as_secs_f64() * 1e3;
    drop(g);
    drop(turn);
    let d = digest(&[&s.regrets[0], &s.regrets[1], &s.strat[0], &s.strat[1]]);
    println!(
        "SAME {label}: exploit {:016x} solve {d:016x} | {what}",
        e.to_bits()
    );
    println!(
        "TIME {label}: start {up:.0} ms, round {:.3} ms, check {:.2} ms, copy back {down:.0} ms",
        median(rounds),
        median(checks)
    );
}

#[test]
#[ignore]
fn same_and_as_fast() {
    let only = std::env::var("AB_ONLY").unwrap_or_default();
    let on = |k: &str| only.is_empty() || only.split(',').any(|x| x == k);
    for board in ["Ks7h2d", "9h9d6h"] {
        let sp = spot(board);
        let fresh = |st| Solver::with_storage(sp.clone(), st);
        if on("fits") {
            heads_up(
                &format!("{board} app, fits"),
                &mut fresh(Storage::Compressed),
                |s| GpuSolver::new_auto(s, 27_000_000_000).unwrap(),
            );
        }
        if on("parts") {
            heads_up(
                &format!("{board} app, a part at a time"),
                &mut fresh(Storage::Compressed),
                |s| GpuSolver::new_auto(s, 4_300_000_000).unwrap(),
            );
        }
        if on("report") {
            heads_up(
                &format!("{board} report and My Hands"),
                &mut fresh(Storage::F32),
                |s| GpuSolver::new(s).unwrap(),
            );
        }
        if on("locked") {
            let mut s = fresh(Storage::Compressed);
            (0..3).for_each(|_| s.iterate());
            s.lock_node(&[], LockMode::Freeze, "root".into()).unwrap();
            heads_up(&format!("{board} app, locked, fits"), &mut s, |s| {
                GpuSolver::new_auto(s, 27_000_000_000).unwrap()
            });
        }
    }
    if !on("three") {
        return;
    }
    for (board, group) in [("Ks7h2d", None), ("Ks7h2d", Some(6)), ("9h9d6h", None)] {
        let r = [
            "22+,A2s+,K9s+,Q9s+,J9s+,T8s+,97s+,87s,76s,65s,ATo+,KTo+,QJo",
            "22-JJ,A2s-AJs,KTs+,QTs+,JTs,T9s,98s,87s,76s,ATo-AQo,KJo+",
            "22-TT,A2s-ATs,K8s+,Q8s+,J8s+,T8s+,97s+,86s+,75s+,64s+,54s,A8o-AJo,KTo+,QTo+,JTo",
        ];
        let c = MwSpotConfig {
            board: board.into(),
            ranges: r.map(String::from),
            tree: MwTreeConfig::uniform(
                30.0,
                90.0,
                &parse_sizes("60").unwrap(),
                &parse_sizes("a").unwrap(),
            ),
            seats: None,
        };
        let sp = Arc::new(MwSpot::new(c).unwrap());
        let host = MwSolver::new(sp.clone(), Storage::Compressed);
        let o = MwGpuOptions {
            max_cards_per_group: group,
            ..Default::default()
        };
        let turn = solver::gpu_turn::take();
        let warm = MwGpuSolver::from_solver_with(&host, &o).unwrap();
        drop(warm);
        let t = Instant::now();
        let mut g = MwGpuSolver::from_solver_with(&host, &o).unwrap();
        let up = t.elapsed().as_secs_f64() * 1e3;
        (0..5).for_each(|_| g.iterate().unwrap());
        g.synchronize().unwrap();
        let mut v = vec![];
        for _ in 0..5 {
            let t = Instant::now();
            (0..10).for_each(|_| g.iterate().unwrap());
            g.synchronize().unwrap();
            v.push(t.elapsed().as_secs_f64() * 100.0)
        }
        let t = Instant::now();
        let e = g.progress(0.0).unwrap().exploit_pct_pot;
        let check = t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now();
        let cpu = g.to_cpu().unwrap();
        let down = t.elapsed().as_secs_f64() * 1e3;
        let _ = Algorithm::Dcfr;
        println!(
            "SAME {board} three players {group:?}: {} | nodes {}",
            g.describe(),
            sp.tree.nodes.len()
        );
        drop(g);
        drop(turn);
        drop(cpu);
        println!("TIME {board} three players {group:?}: start {up:.0} ms, round {:.2} ms, check {check:.1} ms, copy back {down:.0} ms, {e:.4}% after 55", median(v));
    }
}
