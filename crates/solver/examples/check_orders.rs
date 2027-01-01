//! Compare default, locked-profile repricing and a fresh full-deck solve.
//! Run from the repository root, with the data installed. Writes a new directory.
use serde_json::{json, Value};
use solver::preflop::{
    equity::{class_label, EquityTable},
    PreflopConfig, PreflopSolver,
};
use std::{path::Path, sync::Arc, time::Instant};

const PATHS: [&[usize]; 6] = [&[], &[1], &[1, 1], &[1, 0], &[0], &[0, 1]];
fn record(s: &PreflopSolver, id: &str, step: u32) -> Result<Value, String> {
    let mut nodes = Vec::new();
    for path in PATHS {
        let node = s.node_view(path)?;
        let vals = s.node_evs(path)?;
        assert_eq!(node.actions.len(), 2);
        assert_eq!(node.actions[0].kind, "fold");
        nodes.push(
            json!({"seat":node.actor_pos,"actions":node.actions,"pot":node.pot,
        "strategy":node.strategy,"ev":vals.actions}),
        );
    }
    let (gaps, _) = s.gaps_and_evs();
    Ok(
        json!({"id":id,"iterations":step,"model":s.multiway_equity_model(),"cfg":s.cfg,"nodes":nodes,"gaps":gaps}),
    )
}
fn save(folder: &Path, name: &str, values: &[Value]) -> Result<(), String> {
    let classes: Vec<_> = (0..169).map(class_label).collect();
    let p = folder.join(format!("{name}.json"));
    let tmp = folder.join(format!("{name}.tmp"));
    let data = serde_json::to_vec(&json!({"classes":classes,"records":values}))
        .map_err(|e| e.to_string())?;
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    std::fs::rename(tmp, p).map_err(|e| e.to_string())
}
fn solve(s: &mut PreflopSolver, id: &str, dst: &mut Vec<Value>) -> Result<(), String> {
    let now = Instant::now();
    for step in 1..=2000 {
        if !s.try_iterate() {
            return Err("interrupted".into());
        }
        if matches!(step, 200 | 500 | 2000) {
            dst.push(record(s, id, step)?);
            eprintln!(
                "{id} {} {step} {:.3} s",
                s.multiway_equity_model(),
                now.elapsed().as_secs_f64()
            );
        }
    }
    Ok(())
}

fn main() -> Result<(), String> {
    let name = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "orders-out".to_string());
    let dst = Path::new(&name);
    let bytes = std::fs::read(solver::files::shipped("cache/preflop_order3.bin"))
        .map_err(|e| format!("install cache/preflop_order3.bin first ({e})"))?;
    std::fs::create_dir(dst).map_err(|e| format!("choose a new output directory ({e})"))?;
    let eq = Arc::new(EquityTable::load_or_build_exact(
        "cache/preflop_eq169_exact.bin",
    ));
    let mut base = Vec::new();
    let mut fixed = Vec::new();
    let mut exact = Vec::new();
    for line in include_str!("../../../docs/three-orders/cases.jsonl").lines() {
        let case: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        let id = case["id"].as_str().ok_or("missing id")?;
        let cfg: PreflopConfig =
            serde_json::from_value(case["config"].clone()).map_err(|e| e.to_string())?;
        let mut orig = PreflopSolver::new(cfg.clone(), eq.clone())?;
        solve(&mut orig, id, &mut base)?;
        save(dst, "base", &base)?;
        {
            let mut locked = PreflopSolver::new_order3(cfg.clone(), eq.clone(), &bytes)?;
            for path in PATHS {
                locked.lock_point_strategy(
                    path,
                    orig.node_view(path)?.strategy.ok_or("missing strategy")?,
                )?;
            }
            // The step labels the source profile. No training on the locked copy.
            fixed.push(record(&locked, id, orig.iteration)?);
            save(dst, "fixed", &fixed)?;
        }
        let start = Instant::now();
        let mut fresh = PreflopSolver::new_order3(cfg, eq.clone(), &bytes)?;
        eprintln!("{id} prepare {:.3} s", start.elapsed().as_secs_f64());
        solve(&mut fresh, id, &mut exact)?;
        save(dst, "exact", &exact)?;
    }
    Ok(())
}
