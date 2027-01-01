//! Manual paired timings. Build the same test on both revisions, alternate
//! fresh processes on one card. PF_CASE selects the game. PF_SAVE optionally
//! names a new save for an independent CPU check, outside the timers.
use solver::preflop::{equity::EquityTable, PreflopSolver};
use std::{env, sync::Arc};

fn equity() -> Arc<EquityTable> {
    Arc::new(EquityTable::load_or_build_exact(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../cache/preflop_eq169_exact.bin"
    )))
}

#[test]
#[ignore = "requires PF_SAVE and the corresponding PF_LOG from to_gap"]
fn reprice_on_cpu() {
    let mut s = PreflopSolver::load_game(&env::var("PF_SAVE").unwrap(), equity()).unwrap();
    let log = std::fs::read_to_string(env::var("PF_LOG").unwrap()).unwrap();
    let result: serde_json::Value = serde_json::from_str(
        log.lines()
            .rev()
            .find_map(|l| l.strip_prefix("RESULT "))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(result["iteration"], s.iteration);
    s.leaf_settle(true);
    let (gaps, evs) = s.gaps_and_evs();
    let error = |key: &str, values: &[f64]| {
        let expected = result[key].as_array().unwrap();
        assert_eq!(expected.len(), s.n);
        assert_eq!(values.len(), s.n);
        values
            .iter()
            .zip(expected)
            .map(|(x, y)| {
                let d = (x - y.as_f64().unwrap()).abs();
                assert!(d.is_finite(), "{key}: {x} vs {y}");
                d
            })
            .fold(0., f64::max)
    };
    let total = gaps.iter().sum::<f64>();
    let delta = (total - result["gap"].as_f64().unwrap()).abs();
    let gap_error = error("gaps", &gaps);
    let ev_error = error("evs", &evs);
    println!(
        "CPU {}",
        serde_json::json!({"case":result["case"], "iteration":s.iteration,
        "total":total,"total_error":delta,"gap_error":gap_error,"ev_error":ev_error})
    );
    assert!(ev_error <= 1e-6 && gap_error <= 1e-6 && delta <= 1e-6 && total <= 0.005);
}

#[cfg(feature = "gpu")]
mod gpu {
    use super::*;
    use serde_json::json;
    use solver::check_plan::CheckPlan;
    use solver::preflop::{
        gpu::{PreflopGpu, LEARN_SAMPLES, LEARN_SEED},
        sample_steps::SampleSteps,
        PreflopConfig,
    };
    use std::time::Instant;

    fn game(case: &str) -> PreflopConfig {
        // The extra "e" games complete the equal/mixed 6/8/9-seat matrix.
        let n = match case {
            "icm6" | "icm6e" | "pko6" | "pko6e" | "sq6" | "sq6e" => 6,
            "final9" | "final9e" | "pko9" | "pko9e" | "sq9" | "sq9e" => 9,
            "mixed8" | "mixed150" | "bubble8" | "chips8" | "squid8" | "cash8" | "pko8"
            | "pko8e" | "sq8" | "sq8e" => 8,
            _ => panic!("unknown case {case}"),
        };
        let mut posts = vec![0.; n];
        posts[n - 2..].copy_from_slice(&[0.5, 1.]);
        let mut cfg = json!({
            "positions":(0..n).map(|p|format!("S{p}")).collect::<Vec<_>>(),
            "stack":20,"posts":posts,"ante":0.125,"open_raises":[2.0],
            "raise_mults":[3.0],"max_raises":2,"add_allin":true,"limp":false,
            "allin_threshold":0.300000001,"card_removal":true,"realization":"leafnet","leaf_net":"v4"
        });
        if !case.ends_with('e') && !matches!(case, "bubble8" | "chips8") {
            let stacks = match n {
                6 => vec![20, 12, 20, 26, 10, 20],
                9 => vec![28, 12, 20, 28, 20, 12, 28, 20, 16],
                _ => vec![20, 12, 20, 28, 20, 12, 28, 20],
            };
            cfg["stack"] = json!(stacks.iter().max().unwrap());
            cfg["stacks"] = json!(stacks);
        }
        if matches!(case, "chips8" | "cash8") || case.starts_with("sq") {
            cfg["leaf_net_3p"] = json!("v1");
            if case.starts_with("sq") {
                cfg["rake_pct"] = json!(5);
                cfg["rake_cap"] = json!(1.5);
                let amount = if case == "squid8" { 2 } else { 1 };
                cfg["side_game"] =
                    json!({"kind":"squid","amount":amount,"held":&[0,2,0,1,0,1,0,0,0][..n]});
            }
        } else {
            // The 1,000-entry payout preset, truncated for final tables.
            let harmonic: f64 = (1..=150).map(|p| 1. / p as f64).sum();
            let raw: Vec<_> = (1..=150)
                .map(|p| (1. / p as f64 / harmonic).max(0.0015))
                .collect();
            let sum: f64 = raw.iter().sum();
            let mut prizes: Vec<_> = raw.iter().map(|p| (1e6 * p / sum).round() / 1e4).collect();
            cfg["leaf_net_icm"] = json!("v1");
            if n == 8 && !case.starts_with("pko") {
                let left = if case == "mixed150" {
                    prizes.truncate(149);
                    150
                } else {
                    152
                };
                cfg["icm"] = json!({"payouts":prizes,"field_groups":[{"stack":20,"count":left-n}]});
            } else {
                prizes.truncate(n);
                cfg["icm"] = json!({"payouts":prizes});
                if case.starts_with("pko") {
                    cfg["icm"]["bounties"] =
                        json!({"seats":&[5,2,6,8,2,4,7,3,6][..n],"elsewhere":0,"paid":0.5});
                }
            }
        }
        serde_json::from_value(cfg).unwrap()
    }

    // Live and high-water allocations of this process, in decimal MB.
    fn pool_mb() -> Option<[f64; 2]> {
        use cudarc::driver::{result, sys::CUmemPool_attribute::*, CudaContext};
        let ctx = CudaContext::new(0).ok()?;
        if !ctx.has_async_alloc() {
            return None;
        }
        unsafe {
            let pool = result::device::get_mem_pool(ctx.cu_device()).ok()?;
            let query = |attribute| {
                let mut bytes = 0u64;
                result::mem_pool::get_attribute(pool, attribute, (&mut bytes as *mut u64).cast())
                    .ok()?;
                Some(bytes as f64 / 1e6)
            };
            Some([
                query(CU_MEMPOOL_ATTR_USED_MEM_CURRENT)?,
                query(CU_MEMPOOL_ATTR_USED_MEM_HIGH)?,
            ])
        }
    }

    #[test]
    #[ignore = "manual GPU timing and convergence trace"]
    fn to_gap() {
        let case = env::var("PF_CASE").unwrap_or_else(|_| "mixed8".into());
        let cfg = game(&case);
        let eq = equity();
        let start = Instant::now();
        let mut s = PreflopSolver::new(cfg, eq).unwrap();
        assert!(s.fit.is_some() && s.live_seats().iter().all(|l| *l));
        let build = start.elapsed().as_secs_f64();
        let target = 0.005;
        let mut plan = CheckPlan::preflop(0, target, true);
        let init = Instant::now();
        let (mut g, selection) = PreflopGpu::new_throughput(&s, 4000).unwrap();
        g.learn_on_samples(&s, LEARN_SAMPLES, LEARN_SEED).unwrap();
        let mut steps = SampleSteps::new(s.cfg.icm.is_some(), None);
        g.set_learning_samples(steps.samples()).unwrap();
        assert!(g.rotating() && g.can_refresh_leaf_gpu(&s));
        assert!(!g.has_leaf3() || g.can_refresh_leaf3_gpu(&s));
        let setup = init.elapsed().as_secs_f64();
        println!(
            "SETUP {}",
            json!({"case":case,"nodes":s.nodes.len(),"build":build,"setup":setup,
            "side":s.nodes.iter().filter(|n|!n.side_pots.is_empty()).count(),"plan":selection})
        );
        let solve = Instant::now();
        let mut rounds = [0; 2];
        let mut checks = 0.;
        let (gaps, evs, gap) = loop {
            rounds[usize::from(!g.rotating())] += 1;
            g.iterate(&mut s).unwrap();
            let i = s.iteration;
            if s.leaf_refresh_due(i) {
                assert!(g.refresh_leaf_on_gpu(&mut s, i).unwrap());
            }
            if g.has_leaf3() && s.leaf3_refresh_due(i) {
                assert!(g.refresh_leaf3_on_gpu(&mut s, i).unwrap());
            }
            assert!(i <= 30000, "target not reached");
            if !plan.due(i) {
                continue;
            }
            let t = Instant::now();
            assert!(g.leaf_measure_begin_on_gpu(&mut s, i).unwrap());
            let (gaps, evs) = g.gaps_and_evs().unwrap();
            g.leaf_measure_end_on_gpu(&mut s).unwrap();
            g.sync_to_cpu(&mut s).unwrap();
            g.sync_leaf_corr_to_cpu(&mut s).unwrap();
            checks += t.elapsed().as_secs_f64();
            let gap = gaps.iter().sum::<f64>();
            assert!(gap.is_finite() && evs.iter().all(|x| x.is_finite()));
            println!(
                "CHECK {}",
                json!({"i":i,"gap":gap,"gaps":gaps,"evs":evs,"samples":g.learning_samples()})
            );
            if gap <= target {
                break (gaps, evs, gap);
            }
            plan.measured(i, gap);
            g.set_learning_samples(steps.measured(i, gap)).unwrap();
        };
        let iteration = s.iteration;
        assert!(g.leaf_settle_on_gpu(&mut s, iteration).unwrap());
        let elapsed = solve.elapsed().as_secs_f64();
        let total = start.elapsed().as_secs_f64();
        let memory = pool_mb();
        let (r, a) = s.arena_snapshot();
        let hash = r.iter().chain(&a).fold(0xcbf29ce484222325u64, |v, x| {
            (v ^ x.to_bits() as u64).wrapping_mul(0x100000001b3)
        });
        println!(
            "RESULT {}",
            json!({"case":case,"iteration":iteration,"rounds":rounds,"gap":gap,
            "gaps":gaps,"evs":evs,"solve":elapsed,"checks":checks,"total":total,"pool_mb":memory,
            "words":r.len()+a.len(),"arena":format!("{hash:016x}")})
        );
        if let Ok(path) = env::var("PF_SAVE") {
            assert!(!std::path::Path::new(&path).exists());
            s.save_game(&path).unwrap();
        }
    }
}
