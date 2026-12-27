//! How well do the flop values of a tournament (ICM) preflop game hold up
//! against flops that are really solved with the same payouts?
//!
//!     cargo run --release --features gpu --example leafnet_icm_check -- GAME.gtop LEAVES FLOPS [SEED] > rows.jsonl
//!
//! Takes the LEAVES most reached heads-up flop pots of a solved ICM game
//! (half single-raised or limped, half re-raised, where the game has them)
//! and solves FLOPS random flops of each twice with the pool's bet menu:
//! once for chips and once with the game's payouts. Prints one JSON line per
//! pot with every class's average over the flops, both as solved, next to
//! the leaf net's and the balanced model's chip share, and the four prices
//! the preflop ICM model interpolates between (win or lose the pot, win or
//! lose the stacks). Values are bb, measured from the pot split evenly.
//!
//! In a game with bounties every flop is solved a third time with the
//! payouts alone: `plain` and `plain_prices` are `icm` and `prices` without
//! the bounties, for the same ranges and flops.
use std::sync::Arc;

use solver::{
    Solver, Spot, SpotConfig,
    datagen::{CHIPS_PER_BB, Rng, menu_tree, random_flop, range_text},
    icm::postflop::{IcmPricer, PostflopIcm},
    preflop::{
        PreflopConfig, PreflopSolver,
        equity::{EquityTable, NUM_CLASSES},
        leafnet::{LeafNet, LeafSpot, pot_type_for_raises},
    },
};

/// Per class: the sum of weight x value and of weight, over flops.
type Sums = [Vec<[f64; 2]>; 2];

/// The turn on the card, kept over several flops: a flop takes seconds, and
/// whoever waits in line takes minutes. Dropped once it has lasted `LONGEST`.
#[cfg(feature = "gpu")]
type Turn = Option<(solver::gpu_turn::GpuTurn, std::time::Instant)>;
#[cfg(not(feature = "gpu"))]
type Turn = Option<()>;
#[cfg(feature = "gpu")]
const LONGEST: std::time::Duration = std::time::Duration::from_secs(150);

fn solve(config: SpotConfig, pot_bb: f64, sums: &mut Sums, turn: &mut Turn) -> Result<f64, String> {
    let mut solver = Solver::new(Arc::new(Spot::new(config)?));
    let pot = solver.spot.tree.config.starting_pot;
    let (most, target) = (600u32, 0.15);
    #[cfg(feature = "gpu")]
    let gap = {
        turn.get_or_insert_with(|| (solver::gpu_turn::take(), std::time::Instant::now()));
        let mut gpu = solver::gpu::GpuSolver::new_with_budget(&solver, 12 << 30)?;
        loop {
            gpu.iterate()?;
            if gpu.iteration.is_multiple_of(40) {
                let pct = gpu.exploitability(&solver)? / pot * 100.0;
                if pct <= target || gpu.iteration >= most {
                    gpu.sync_to_cpu(&mut solver)?;
                    break pct;
                }
            }
        }
    };
    #[cfg(not(feature = "gpu"))]
    let gap = {
        let _ = (most, target, pot, pot_bb, &mut solver, &sums, turn);
        return Err("build with --features gpu".into());
        #[allow(unreachable_code)]
        0.0
    };
    #[cfg(feature = "gpu")]
    if turn.as_ref().is_some_and(|t| t.1.elapsed() > LONGEST) {
        *turn = None;
    }
    solver.ensure_symmetric();
    let view = solver.node_view(&[])?;
    for p in 0..2 {
        for h in &view.players[p].hands {
            let Some(ev) = h.ev.filter(|v| v.is_finite()) else {
                continue;
            };
            let (r1, r2) = (solver::cards::rank(h.c1), solver::cards::rank(h.c2));
            let suited = solver::cards::suit(h.c1) == solver::cards::suit(h.c2);
            let k = solver::preflop::equity::class_index(r1.max(r2), r1.min(r2), suited);
            let w = h.reach as f64 * h.valid as f64;
            sums[p][k][0] += w * (ev as f64 - pot / 2.0) / pot * pot_bb;
            sums[p][k][1] += w;
        }
    }
    Ok(gap)
}

fn main() -> Result<(), String> {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        return Err("usage: leafnet_icm_check GAME.gtop LEAVES FLOPS [SEED]".into());
    }
    let num = |i: usize| {
        a[i].parse::<usize>()
            .map_err(|_| format!("{} is not a number", a[i]))
    };
    let (want, flops) = (num(2)?, num(3)?);
    let seed = a
        .get(4)
        .map_or(Ok(1), |v| v.parse::<u64>())
        .map_err(|e| e.to_string())?;
    let eq = Arc::new(EquityTable::load_or_build("cache/preflop_eq169.bin", 20000));
    let game = PreflopSolver::load_game(&a[1], eq.clone())?;
    let icm = game.cfg.icm.clone().ok_or("the game has no payouts")?;
    let net = LeafNet::load_named(Some(game.cfg.leaf_net.as_deref().unwrap_or("v4")))?;
    let plain: PreflopConfig = serde_json::from_value(serde_json::json!({
        "positions": ["SB", "BB"], "stack": 100.0, "posts": [0.5, 1.0], "limp": false, "open_raises": [2.5],
        "raise_mults": [3.0], "max_raises": 1, "add_allin": false, "realization": "balanced",
    }))
    .unwrap();
    let mut plain = PreflopSolver::new(plain, eq)?;

    let mut leaves = game.hu_flop_leaves();
    leaves.sort_by(|x, y| y.reach.total_cmp(&x.reach));
    let (low, high): (Vec<_>, Vec<_>) = leaves.into_iter().partition(|l| l.raises < 2);
    let n_high = high.len().min(want / 2);
    let picked: Vec<_> = low
        .into_iter()
        .take(want - n_high)
        .chain(high.into_iter().take(n_high))
        .collect();

    let mut rng = Rng::new(seed);
    let mut turn: Turn = None;
    for leaf in picked {
        let seat = |pos: &String| game.cfg.positions.iter().position(|p| p == pos).unwrap();
        let seats = [seat(&leaf.positions[0]), seat(&leaf.positions[1])];
        // the line as action indices, to ask the game for its own flop export
        let mut path = Vec::new();
        for step in &leaf.path {
            let v = game.node_view(&path)?;
            let i = v
                .actions
                .iter()
                .position(|x| {
                    Some(step.as_str())
                        == v.actor_pos
                            .as_ref()
                            .map(|s| format!("{s} {}", x.label))
                            .as_deref()
                })
                .ok_or_else(|| format!("no step {step}"))?;
            path.push(i);
        }
        let ex = game.export_spot(&path)?;
        let spot_icm: PostflopIcm = ex.icm.ok_or("the export has no payouts")?;
        let behind = spot_icm.behind.clone().unwrap();
        // what the preflop model interpolates between, in bb from an even split
        let half = leaf.pot_bb / 2.0;
        let reference: Vec<f64> = behind.iter().map(|b| b + half).collect();
        let prices_of = |icm: &PostflopIcm| -> Vec<[f64; 4]> {
            let pricer = IcmPricer::new(icm, reference.clone());
            let after = |winner: usize, stake: f64| -> [f64; 2] {
                let mut s = [0, 1].map(|p| reference[p] - half - stake);
                s[winner] += leaf.pot_bb + 2.0 * stake;
                pricer.value_heads_up(s)
            };
            (0..2)
                .map(|p| {
                    let s = leaf.stack_bb;
                    [
                        after(p, 0.0)[p],
                        after(1 - p, 0.0)[p],
                        after(p, s)[p],
                        after(1 - p, s)[p],
                    ]
                })
                .collect()
        };
        let prices = prices_of(&spot_icm);
        let plain_icm = spot_icm.bounties.is_some().then(|| PostflopIcm {
            bounties: None,
            ..spot_icm.clone()
        });
        let plain_prices = plain_icm.as_ref().map(prices_of);

        let balanced = plain.hu_leaf_values(
            [&leaf.range[0], &leaf.range[1]],
            leaf.pot_bb,
            leaf.stack_bb,
            0.0,
            0.0,
        )?;
        let learned = net.values(&LeafSpot {
            range: [&leaf.range[0], &leaf.range[1]],
            balanced: [&balanced[0], &balanced[1]],
            pot_bb: leaf.pot_bb,
            stack_bb: leaf.stack_bb,
            rake_frac: 0.0,
            rake_cap_bb: 0.0,
            pot_type: pot_type_for_raises(leaf.raises),
        });

        let zero = || -> Sums { [vec![[0.0; 2]; NUM_CLASSES], vec![[0.0; 2]; NUM_CLASSES]] };
        let (mut chips, mut prize, mut plain_prize) = (zero(), zero(), zero());
        let mut gaps = [0f64; 3];
        for _ in 0..flops {
            let board = random_flop(&mut rng);
            let config = |payouts: Option<&PostflopIcm>| {
                let mut tree = menu_tree(leaf.pot_bb, leaf.stack_bb, 0.0, 0.0);
                if let Some(x) = payouts {
                    let c = CHIPS_PER_BB;
                    let mut x = x.clone();
                    x.behind = Some(behind.iter().map(|v| v * c).collect());
                    x.others.iter_mut().for_each(|v| *v *= c);
                    x.field_groups.iter_mut().for_each(|g| g.stack *= c);
                    tree.icm = Some(x);
                }
                SpotConfig {
                    board: board.clone(),
                    range_oop: range_text(&leaf.range[0]),
                    range_ip: range_text(&leaf.range[1]),
                    tree,
                }
            };
            let share = 1.0 / flops as f64;
            gaps[0] += share * solve(config(None), leaf.pot_bb, &mut chips, &mut turn)?;
            gaps[1] += share * solve(config(Some(&spot_icm)), leaf.pot_bb, &mut prize, &mut turn)?;
            if let Some(x) = &plain_icm {
                gaps[2] +=
                    share * solve(config(Some(x)), leaf.pot_bb, &mut plain_prize, &mut turn)?;
            }
        }
        let side = |p: usize| {
            let mean = |s: &Sums| -> Vec<Option<f64>> {
                s[p].iter()
                    .map(|x| (x[1] > 0.0).then(|| x[0] / x[1]))
                    .collect()
            };
            serde_json::json!({
                "seat": game.cfg.positions[seats[p]], "behind": behind[p], "prices": prices[p],
                "weight": chips[p].iter().map(|x| x[1]).collect::<Vec<_>>(),
                "chips": mean(&chips), "icm": mean(&prize), "net": learned[p], "balanced": balanced[p],
                "plain": plain_icm.as_ref().map(|_| mean(&plain_prize)),
                "plain_prices": plain_prices.as_ref().map(|x| x[p]),
            })
        };
        eprintln!(
            "{} | pot {:.2} stack {:.2} | gaps {:.2}% chips {:.2}% icm",
            leaf.path.join(", "),
            leaf.pot_bb,
            leaf.stack_bb,
            gaps[0],
            gaps[1]
        );
        println!(
            "{}",
            serde_json::json!({
                "game": a[1], "line": leaf.path, "reach": leaf.reach, "raises": leaf.raises, "pot": leaf.pot_bb, "stack": leaf.stack_bb,
                "stack_off": icm.stack_off, "flops": flops, "gaps": gaps, "sides": [side(0), side(1)],
            })
        );
    }
    Ok(())
}
