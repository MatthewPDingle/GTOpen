//! How well do the values of flops three players see hold up in a tournament
//! (ICM) preflop game, against flops really solved with the same payouts?
//!
//!     cargo run --release --example leafnet_icm_check3 -- GAME.json LEAVES FLOPS [SEED] [ROUNDS] > rows.jsonl
//!
//! `leafnet_icm_check` for three players, on the processor. GAME.json is a
//! preflop game with payouts and equal stacks; it is solved here for ROUNDS
//! rounds first and kept as GAME.gtop. Takes its LEAVES most reached flops of three players and
//! solves FLOPS random flops of each twice with the pool's bet menu
//! (`datagen3::menu_tree3`): for chips and with the game's payouts.
//! `MENU=turn` leaves out its raise on the turn and `MENU=lean` that on the
//! flop too, which takes a tenth of the time. Hands a range holds less than
//! one time in a hundred (`LEAST=0.01`) are left out, `SKIP=n` starts after
//! the n most reached pots, `RAISED=1` takes only pots with a raise before
//! the flop and `RAISED=0` only the others, `GAP` is where a solve ends (all
//! three players' gaps together, 0.3% of the pot). Prints one
//! JSON line per pot: every class's average over the flops, both as solved,
//! beside its check-down share and the three-player net's, and the prices the
//! preflop ICM model lies between (win or lose the pot, win or lose the
//! stacks; who else wins matters, so there are two for losing). Values are
//! bb, measured from the pot split evenly. `tools/stack_off/fit3.py` reads
//! the rows.
use std::{sync::Arc, time::Instant};

use solver::{
    datagen::{random_flop, Rng, CHIPS_PER_BB},
    datagen3::{class_values, Inputs3, Values3},
    icm::postflop::{IcmPricer, PostflopIcm},
    multiway::{solver::Dealt, MwSolver, MwSpot, MwSpotConfig, NP},
    preflop::{
        equity::{EquityTable, NUM_CLASSES},
        leaf3::LeafNet3,
        leafnet::pot_type_for_raises,
        PreflopConfig, PreflopSolver,
    },
    Storage,
};

/// Per seat and class: the sum of weight x value and of weight, over flops.
type Sums = [Vec<[f64; 2]>; NP];

fn zero() -> Sums {
    std::array::from_fn(|_| vec![[0.0; 2]; NUM_CLASSES])
}

fn add(sums: &mut Sums, weights: &Values3, values: &[Vec<Option<f32>>; NP]) {
    for p in 0..NP {
        for k in 0..NUM_CLASSES {
            if let Some(v) = values[p][k] {
                let w = weights.reach[p][k] as f64;
                sums[p][k][0] += w * v as f64;
                sums[p][k][1] += w;
            }
        }
    }
}

fn setting(name: &str, or: f64) -> f64 {
    let v = std::env::var(name).ok();
    v.and_then(|v| v.parse().ok()).unwrap_or(or)
}

/// A flop solved to 0.3% of the pot: values as shares of the pot, the gap in
/// percent and the rounds it took.
fn solve(config: MwSpotConfig) -> Result<(Values3, f64, u32), String> {
    let spot = Arc::new(MwSpot::new(config)?);
    let pot = spot.tree.config.starting_pot;
    let mut solver = MwSolver::new(spot.clone(), Storage::Compressed);
    let began = Instant::now();
    let gap = loop {
        solver.iterate();
        if solver.iteration.is_multiple_of(20) {
            let (evs, gaps) = solver.exploitability();
            let pct = gaps.iter().sum::<f64>() / pot * 100.0;
            if std::env::var("SAY").is_ok() {
                let shares = |x: [f64; NP]| x.map(|v| (v / pot * 1e4).round() / 100.0);
                eprintln!(
                    "  round {}: gaps {:?}% = {pct:.2}%, evs {:?}%, {:.0} s",
                    solver.iteration,
                    shares(gaps),
                    shares(evs),
                    began.elapsed().as_secs_f64()
                );
            }
            if pct <= setting("GAP", 0.3) || solver.iteration >= 240 {
                break pct;
            }
        }
    };
    solver.ensure_symmetric();
    let w = &spot.weights;
    let reach = [&w[0][..], &w[1][..], &w[2][..]];
    let cfv = std::array::from_fn(|p| solver.node_values(0, p, reach, Dealt::default(), false));
    Ok((class_values(&spot, &cfv), gap, solver.iteration))
}

fn main() -> Result<(), String> {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        return Err("usage: leafnet_icm_check3 GAME.json LEAVES FLOPS [SEED] [ROUNDS]".into());
    }
    let num = |i: usize, or: u64| match a.get(i) {
        Some(v) => v.parse().map_err(|_| format!("{v} is not a number")),
        None => Ok(or),
    };
    let (want, flops) = (num(2, 1)? as usize, num(3, 1)? as usize);
    let (seed, rounds) = (num(4, 1)?, num(5, 200)?);
    let text = std::fs::read_to_string(&a[1]).map_err(|e| format!("{}: {e}", a[1]))?;
    let cfg: PreflopConfig = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let icm = cfg.icm.clone().ok_or("the game has no payouts")?;
    let eq = Arc::new(EquityTable::load_or_build_exact(
        "cache/preflop_eq169_exact.bin",
    ));
    // solved once: kept beside GAME.json
    let kept = format!("{}.gtop", a[1].trim_end_matches(".json"));
    let game = match PreflopSolver::load_game(&kept, eq.clone()) {
        Ok(game) => game,
        Err(_) => {
            let mut game = PreflopSolver::new(cfg, eq)?;
            for _ in 0..rounds {
                game.iterate();
            }
            let gap: f64 = game.gaps_and_evs().0.iter().sum();
            eprintln!("{}: gap {gap:.3} after {rounds} rounds", a[1]);
            game.save_game(&kept)?;
            game
        }
    };
    let net = LeafNet3::load_shipped("v1")?;
    let sizes = std::env::var("SIZES").is_ok();
    let least = setting("LEAST", 0.01) as f32;

    let mut leaves = game.three_way_flop_leaves();
    leaves.sort_by(|x, y| y.reach.total_cmp(&x.reach));
    if let Ok(raised) = std::env::var("RAISED") {
        leaves.retain(|leaf| (leaf.raises > 0) == (raised == "1"));
    }
    let mut rng = Rng::new(seed);
    let skip = setting("SKIP", 0.0) as usize;
    for mut leaf in leaves.into_iter().skip(skip).take(want) {
        let started = Instant::now();
        // the line as action indices, to ask the game for its own flop export
        let mut path = Vec::new();
        for step in &leaf.path {
            let v = game.node_view(&path)?;
            let actor = v.actor_pos.clone().unwrap_or_default();
            let i = v
                .actions
                .iter()
                .position(|x| *step == format!("{actor} {}", x.label))
                .ok_or_else(|| format!("no step {step}"))?;
            path.push(i);
        }
        let ex = game.export_spot_3way(&path)?;
        let spot_icm: PostflopIcm = ex.icm.ok_or("the export has no payouts")?;
        let third = leaf.pot_bb / 3.0;
        let reference: Vec<f64> = ex.stacks_bb.iter().map(|b| b + third).collect();
        let pricer = IcmPricer::new(&spot_icm, reference.clone());
        // everybody puts in `stake` more and `winner` takes it all
        let after = |winner: usize, stake: f64| -> Vec<f64> {
            let mut s: Vec<f64> = reference.iter().map(|r| r - third - stake).collect();
            s[winner] += leaf.pot_bb + NP as f64 * stake;
            pricer.value(&s, |_| 1 << winner)
        };
        let ends = [0.0, leaf.stack_bb].map(|stake| [0, 1, 2].map(|w| after(w, stake)));

        let x = LeafNet3::features(
            [&leaf.range[0], &leaf.range[1], &leaf.range[2]],
            leaf.pot_bb,
            leaf.stack_bb,
            0.0,
            0.0,
            pot_type_for_raises(leaf.raises),
        );
        let learned = net.correction(&x);

        for range in &mut leaf.range {
            let most = range.iter().cloned().fold(0.0, f32::max);
            let few = |w: &&mut f32| **w < least * most;
            range.iter_mut().filter(few).for_each(|w| *w = 0.0);
        }
        if sizes {
            eprintln!(
                "{} | reach {:.4} pot {:.2} stack {:.2}",
                leaf.path.join(", "),
                leaf.reach,
                leaf.pot_bb,
                leaf.stack_bb
            );
        }

        let (mut chips, mut prize, mut check_down) = (zero(), zero(), zero());
        let (mut gaps, mut took) = ([0f64; 2], [0u32; 2]);
        for _ in 0..flops {
            let inputs = Inputs3 {
                job: 0,
                index: 0,
                board: random_flop(&mut rng),
                pot_type: String::new(),
                pot_bb: leaf.pot_bb,
                stack_bb: leaf.stack_bb,
                rake_pct: 0.0,
                rake_cap_bb: 0.0,
                range: leaf.range.clone(),
                attempt: 0,
                pot_scale: 1.0,
            };
            let mut config = inputs.spot_config();
            let cut = match std::env::var("MENU").as_deref() {
                Ok("lean") => 0..2,
                Ok("turn") => 1..2,
                _ => 0..0,
            };
            for seat in &mut config.tree.sizing {
                seat[cut.clone()].iter_mut().for_each(|s| s.raise.clear());
            }
            if sizes {
                let spot = MwSpot::new(config)?;
                eprintln!(
                    "  {} hands, {} nodes, {:.0}M entries, {:.1} GB",
                    spot.hands.iter().map(|h| h.len()).sum::<usize>(),
                    spot.tree.nodes.len(),
                    spot.tree.data_size.iter().sum::<u64>() as f64 / 1e6,
                    spot.arena_bytes(Storage::Compressed) as f64 / 1e9,
                );
                continue;
            }
            let (plain, gap, n) = solve(config.clone())?;
            (gaps[0], took[0]) = (gaps[0].max(gap), took[0].max(n));
            add(&mut chips, &plain, &plain.value);
            add(&mut check_down, &plain, &plain.eq);
            let mut icm = spot_icm.clone();
            icm.others.iter_mut().for_each(|v| *v *= CHIPS_PER_BB);
            icm.field_groups
                .iter_mut()
                .for_each(|g| g.stack *= CHIPS_PER_BB);
            config.tree.icm = Some(icm);
            let (paid, gap, n) = solve(config)?;
            (gaps[1], took[1]) = (gaps[1].max(gap), took[1].max(n));
            add(&mut prize, &paid, &paid.value);
        }
        if sizes {
            continue;
        }
        let mean = |s: &Sums, p: usize| -> Vec<Option<f64>> {
            let of = |x: &[f64; 2]| (x[1] > 0.0).then(|| x[0] / x[1]);
            s[p].iter().map(of).collect()
        };
        // (from a share of the pot to bb from an even split)
        let in_bb = |v: Vec<Option<f64>>| -> Vec<Option<f64>> {
            let bb = |s: f64| s * leaf.pot_bb - third;
            v.into_iter().map(|s| s.map(bb)).collect()
        };
        let sides: Vec<serde_json::Value> = (0..NP)
            .map(|p| {
                let others: Vec<usize> = (0..NP).filter(|&q| q != p).collect();
                let prices = ends
                    .iter()
                    .map(|e| [e[p][p], e[others[0]][p], e[others[1]][p]])
                    .collect::<Vec<_>>();
                serde_json::json!({
                    "seat": leaf.positions[p], "others": others, "prices": prices,
                    "weight": chips[p].iter().map(|x| x[1]).collect::<Vec<_>>(),
                    "chips": in_bb(mean(&chips, p)), "icm": in_bb(mean(&prize, p)),
                    "check_down": in_bb(mean(&check_down, p)),
                    "net": learned[p * NUM_CLASSES..(p + 1) * NUM_CLASSES],
                })
            })
            .collect();
        eprintln!(
            "{} | pot {:.2} stack {:.2} | worst gap {:.2}% in {} rounds chips, {:.2}% in {} prizes | {:.0} s",
            leaf.path.join(", "),
            leaf.pot_bb,
            leaf.stack_bb,
            gaps[0],
            took[0],
            gaps[1],
            took[1],
            started.elapsed().as_secs_f64()
        );
        println!(
            "{}",
            serde_json::json!({
                "game": a[1], "line": leaf.path, "reach": leaf.reach, "raises": leaf.raises, "pot": leaf.pot_bb,
                "stack": leaf.stack_bb, "stack_off": icm.stack_off, "flops": flops, "gaps": gaps, "sides": sides,
            })
        );
    }
    Ok(())
}
