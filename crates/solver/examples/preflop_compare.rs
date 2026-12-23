//! How far saved Preflop Lab solves of one game are from a reference solve.
//!
//! cargo run --release -p solver --example preflop_compare -- REFERENCE.gtop CANDIDATE.gtop [MORE.gtop ...]
//! Prints one JSON line per candidate: the reach-weighted difference in action
//! frequencies, in percentage points (see `StrategyDistance`). Run from crates/solver.
use std::sync::Arc;

use solver::preflop::{PreflopSolver, equity::EquityTable};

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        return Err("REFERENCE.gtop CANDIDATE.gtop [MORE.gtop ...]".into());
    }
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../cache/preflop_eq169.bin");
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let eq = Arc::new(EquityTable::load_or_build(
        path,
        u32::from_le_bytes(data[..4].try_into().unwrap()),
    ));
    let reference = PreflopSolver::load_game(&args[0], eq.clone())?;
    for candidate in &args[1..] {
        let other = PreflopSolver::load_game(candidate, eq.clone())?;
        let distance = reference.strategy_distance(&other)?;
        println!(
            "{}",
            serde_json::json!({"reference": args[0], "reference_iteration": reference.iteration,
            "candidate": candidate, "candidate_iteration": other.iteration, "distance": distance})
        );
    }
    Ok(())
}
