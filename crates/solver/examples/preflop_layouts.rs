//! Time the app's usual GPU plan and the part-at-a-time layout ("large-game
//! mode") on the same Preflop Lab games, to see from which size on the parts
//! are faster on this card.
//!
//! cargo run --release --features gpu -p solver --example preflop_layouts -- a.json b.json ...
//! Env: LAYOUTS=whole,large    what to time: auto (what the app picks), whole (the tree
//!                             in one piece), large (in parts), large:PARTS, or
//!                             whole:BATCH (one piece, on the least memory that gives
//!                             multiway batches of BATCH samples)
//!      LAYOUT_ROUNDS=60       learning rounds on a rotating share of the samples
//!      LAYOUT_FULL_ROUNDS=8   learning rounds on every sample after those
//!      LAYOUT_BUDGET_MB       graphics memory a plan may use (default: free less 1,024 MB)
//!
//! Learned flop values are never refreshed here, so the rounds alone are
//! timed. The next game is built while the card works on this one, and the
//! turn on the card (`gpu_turn.rs`) is held per plan, not across games.
use std::{sync::Arc, time::Instant};

use solver::preflop::{
    PreflopConfig, PreflopSolver,
    equity::EquityTable,
    gpu::{LEARN_SAMPLES, LEARN_SEED, PreflopGpu},
};

fn number(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn median(times: &[f64]) -> f64 {
    let mut sorted = times.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted.get(sorted.len() / 2).copied().unwrap_or(0.0)
}

fn engine(s: &PreflopSolver, layout: &str, budget: u64) -> Result<(PreflopGpu, String), String> {
    match layout.split_once(':') {
        None if layout == "auto" || layout == "whole" => {
            let (g, picked) = if layout == "auto" {
                PreflopGpu::new_throughput(s, budget)?
            } else {
                PreflopGpu::new_in_one_piece(s, budget)?
            };
            let packed = if picked.static_cdf { "+packed" } else { "" };
            let why = picked.fallback_reason.map(|why| format!(" ({why})"));
            let why = why.unwrap_or_default();
            Ok((g, format!("{}{packed}{why}", picked.mode)))
        }
        None if layout == "large" => Ok((PreflopGpu::new_large(s, budget)?, "large_game".into())),
        Some(("whole", batch)) => {
            let batch = batch.parse().map_err(|_| format!("bad layout {layout}"))?;
            let budget = budget_for_batch(s, batch, budget)?;
            let (g, plan) = engine(s, "whole", budget)?;
            Ok((g, format!("{plan} in {budget} MB")))
        }
        Some(("large", parts)) => {
            let parts = parts.parse().map_err(|_| format!("bad layout {layout}"))?;
            let g = PreflopGpu::new_large_pinned(s, budget, Some(parts), None)?;
            Ok((g, "large_game".into()))
        }
        _ => Err(format!("unknown layout {layout}")),
    }
}

/// The least memory that gives the plan in one piece batches of `batch`
/// samples, found by building it (batches grow with the memory).
fn budget_for_batch(s: &PreflopSolver, batch: usize, most: u64) -> Result<u64, String> {
    let least = solver::preflop::gpu::minimum_need_mb(s).ceil() as u64;
    let given = |budget| PreflopGpu::new(s, budget).map_or(0, |g| g.layout().0);
    let (mut low, mut high) = (least, most);
    while low < high {
        let middle = (low + high) / 2;
        if given(middle) >= batch {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    match given(low) {
        found if found == batch => Ok(low),
        found => Err(format!("batches of {found}, not {batch}, in {low} MB")),
    }
}

/// One layout on a built game, as one JSON line.
fn time_layout(s: &mut PreflopSolver, layout: &str) -> Result<serde_json::Value, String> {
    let (rounds, full_rounds) = (number("LAYOUT_ROUNDS", 60), number("LAYOUT_FULL_ROUNDS", 8));
    s.iteration = 0;
    let _turn = solver::gpu_turn::take();
    let (free, _) = solver::gpu::vram_info_mb().ok_or("no CUDA card")?;
    let budget = number("LAYOUT_BUDGET_MB", free.saturating_sub(1024));
    let t = Instant::now();
    let (mut g, plan) = engine(s, layout, budget)?;
    // the app learns on every sample where the plan declines to rotate them
    let refused = g.learn_on_samples(s, LEARN_SAMPLES, LEARN_SEED).err();
    let ready = t.elapsed().as_secs_f64();
    let (after, _) = solver::gpu::vram_info_mb().unwrap_or((0, 0));
    let mut round = |g: &mut PreflopGpu| -> Result<f64, String> {
        let t = Instant::now();
        g.iterate(s)?;
        Ok(t.elapsed().as_secs_f64())
    };
    let mut share = Vec::new();
    for _ in 0..rounds {
        share.push(round(&mut g)?);
    }
    g.set_rotating(false)?;
    let mut full = Vec::new();
    for _ in 0..full_rounds {
        full.push(round(&mut g)?);
    }
    // the first check also loads kernels, the second records its launches
    let mut checks = Vec::new();
    let mut evs = Vec::new();
    let mut gap = 0.0;
    for _ in 0..3 {
        let t = Instant::now();
        let (gaps, seats) = g.gaps_and_evs()?;
        checks.push(t.elapsed().as_secs_f64());
        gap = gaps.iter().sum::<f64>();
        evs = seats;
    }
    let (batch, eq_cache) = g.layout();
    Ok(serde_json::json!({
        "layout": layout, "plan": plan, "parts": g.large_game().map(|l| l.chunks),
        "batch": batch, "hu_cache": eq_cache, "budget_mb": budget,
        "no_rotation": refused, "used_mb": free.saturating_sub(after), "ready_seconds": ready,
        "share_round": median(&share[share.len() / 2..]), "share_seconds": share.iter().sum::<f64>(),
        "full_round": median(&full[full.len().min(2)..]), "check": checks[2], "checks": checks,
        // equal to the last digit when two layouts did the same arithmetic
        "gap_total": gap, "evs": evs,
    }))
}

fn main() {
    // rounds only: no refresh of the learned flop values falls in the run
    // SAFETY: set before any thread is started, and the example reads no other value.
    unsafe { std::env::set_var("PREFLOP_LEAF_REFRESH", "1000000") };
    let games: Vec<String> = std::env::args().skip(1).collect();
    if games.is_empty() {
        eprintln!("usage: preflop_layouts config.json ...");
        std::process::exit(2);
    }
    let layouts = std::env::var("LAYOUTS").unwrap_or_else(|_| "whole,large".into());
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../cache/preflop_eq169.bin");
    let data = std::fs::read(path).expect("equity table");
    let eq = Arc::new(EquityTable::load_or_build(
        path,
        u32::from_le_bytes(data[..4].try_into().unwrap()),
    ));
    // built one ahead of the card
    let (built, next) = std::sync::mpsc::sync_channel(0);
    std::thread::spawn(move || {
        for path in games {
            let config: PreflopConfig =
                serde_json::from_str(&std::fs::read_to_string(&path).expect("config file"))
                    .expect("config json");
            let s = PreflopSolver::new(config, eq.clone()).expect("build");
            if built.send((path, s)).is_err() {
                return;
            }
        }
    });
    for (game, mut s) in next {
        let need = (
            solver::preflop::gpu::minimum_need_mb(&s),
            solver::preflop::gpu::large_need_mb(&s),
        );
        println!(
            "{}",
            serde_json::json!({"game": game, "nodes": s.nodes.len(), "least_mb": need.0, "least_mb_in_parts": need.1})
        );
        for layout in layouts.split(',') {
            let row = time_layout(&mut s, layout.trim())
                .unwrap_or_else(|err| serde_json::json!({"layout": layout, "error": err}));
            println!("{row}");
        }
    }
}
