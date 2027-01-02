//! Every kind of leaf by itself, with reaches at random. Whole solves are in
//! `tests/metal_three.rs`.

use std::collections::HashSet;

use super::*;
use crate::icm::{bounty::Bounties, postflop::PostflopIcm};
use crate::multiway::{
    eval::{folded_cfv, terminal_cfv},
    game::MwSpotConfig,
    tree::{others, MwTreeConfig, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN},
};
use crate::tree::BetSize;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

fn config(board: &str, stacks: [f64; NP]) -> MwSpotConfig {
    let mut tree = MwTreeConfig::uniform(
        6.0,
        20.0,
        &[BetSize::PotPct(60.0)],
        &[BetSize::PotPct(80.0)],
    );
    tree.stacks = stacks;
    tree.add_allin = true;
    MwSpotConfig {
        board: board.into(),
        ranges: [
            "22+,A2s+,K9s+,QTs+,JTs,T9s,98s,AJo+,KQo".into(),
            "55+,A8s+,KTs+,QTs+,J9s+,T8s+,76s,65s,ATo+,KJo+".into(),
            "88+,ATs+,KJs+,QJs,AQo+:0.5".into(),
        ],
        tree,
        seats: None,
    }
}

/// Every leaf's values, against the CPU's in 64 bits. Returns the kinds met.
fn compare(config: MwSpotConfig) -> HashSet<String> {
    let spot = Arc::new(MwSpot::new(config).unwrap());
    let solver = MwSolver::new(spot.clone(), crate::Storage::F32);
    let hands = HandTables::new(&spot);
    let plan = Plan::new(&spot, true, &HashMap::new(), &hands);
    let mut gpu = MwMetalSolver::new(&solver).unwrap();
    let n = by_player(|p| stride(spot.hands[p].len()));
    let mut rng = Rng(0x9E3779B97F4A7C15);
    let mut worst = HashMap::new();
    for p in 0..NP {
        let (q, r) = others(p);
        for k in [q, r] {
            for row in 0..plan.reach_rows[k] {
                let some = rng.next();
                // SAFETY: nothing is queued.
                let to = unsafe { gpu.work[k].part::<f32>(row * n[k], spot.hands[k].len()) };
                to.fill_with(|| match rng.next() {
                    x if x < 0.3 => 0.0,
                    _ => some * rng.next(),
                });
            }
        }
        // hands the board blocks are in no reach
        for (leaf, (_, dealt)) in plan.leaves[p].iter().zip(&plan.at[p]) {
            for (row, k) in leaf.reach.into_iter().zip([q, r]) {
                let to =
                    unsafe { gpu.work[k].part::<f32>(row as usize * n[k], spot.hands[k].len()) };
                for (w, h) in to.iter_mut().zip(&spot.hands[k]) {
                    if dealt.contains(h.c1) || dealt.contains(h.c2) {
                        *w = 0.0;
                    }
                }
            }
        }
        let mut ops = Ops {
            device: &gpu.device,
            plan: &plan,
            tables: &gpu.tables,
            kernels: Vec::new(),
            made: HashMap::new(),
        };
        let mut list = Vec::new();
        ops.leaves(&mut list, p).unwrap();
        gpu.kernels = ops.kernels;
        let none = Discounts {
            pos: 0.0,
            neg: 0.0,
            strat: 0.0,
        };
        gpu.submit(&list, none, &|| false).unwrap();
        gpu.synchronize().unwrap();
        let values = unsafe { gpu.work[NP].slice::<f32>() };
        for (kind, &(from, count)) in Kind::ALL.iter().zip(&plan.kinds[p]) {
            for batch in &plan.batches[p][from as usize..(from + count) as usize] {
                for i in batch.first..batch.first + batch.count {
                    let (leaf, at) = (&plan.leaves[p][i as usize], &plan.at[p][i as usize]);
                    let node = &spot.tree.nodes[at.0 as usize];
                    let mut reach: [&[f32]; NP] = std::array::from_fn(|k| &spot.weights[k][..]);
                    for (row, k) in leaf.reach.into_iter().zip([q, r]) {
                        let from = row as usize * n[k];
                        let all = unsafe { gpu.work[k].slice::<f32>() };
                        reach[k] = &all[from..from + spot.hands[k].len()];
                    }
                    let mut out = vec![0f32; spot.hands[p].len()];
                    if matches!(node.kind, KIND_TERM_FOLD | KIND_TERM_SHOWDOWN) {
                        terminal_cfv::<f64>(&spot, node, at.1.as_slice(), p, reach, &mut out, None);
                    } else {
                        folded_cfv::<f64>(&spot, node, p, reach, &mut out);
                    }
                    let first = spot.mirrors(p, at.1.as_slice());
                    let sum = |k: usize| reach[k].iter().map(|&w| w as f64).sum::<f64>();
                    let size = sum(q) * sum(r) * node.put.iter().map(|&x| x as f64).sum::<f64>();
                    for (h, &cpu) in out.iter().enumerate() {
                        let hand = &spot.hands[p][h];
                        if at.1.contains(hand.c1) || at.1.contains(hand.c2) {
                            continue; // the caller masks it
                        }
                        let first = first.map_or(h, |f| f[h] as usize);
                        let cpu = if first == h { cpu } else { out[first] };
                        let gpu = values[leaf.out as usize * n[p] + h];
                        let off = (gpu - cpu).abs() as f64 / size.max(1e-9);
                        let worst = worst.entry(format!("{kind:?}")).or_insert((0f64, 0));
                        worst.0 = worst.0.max(off);
                        worst.1 += 1;
                        assert!(
                            off < 1e-6,
                            "player {p}, {kind:?}, node {}, hand {h}: {gpu} against {cpu} of {size}",
                            at.0
                        );
                    }
                }
            }
        }
    }
    println!("{worst:?}");
    worst.into_keys().collect()
}

/// The same for prizes: a final table of five, with the bounties on the three.
fn for_prizes(mut config: MwSpotConfig, bounties: Option<[f64; NP]>) -> MwSpotConfig {
    config.tree.icm = Some(PostflopIcm {
        payouts: vec![50.0, 30.0, 20.0],
        behind: None,
        before_hand: None,
        others: vec![30.0, 12.0],
        field_groups: vec![],
        bounties: bounties.map(|seats| Bounties {
            start: 0.0,
            seats: seats.to_vec(),
            elsewhere: 21.0,
            paid: 0.5,
        }),
    });
    config
}

#[test]
fn prizes_are_worth_what_the_cpu_says() {
    // (the short stack beats both while they play for a side pot)
    let met = compare(for_prizes(config("Qs7h2d8c3s", [9.0, 20.0, 14.0]), None));
    for kind in ["SideInOrder(0)", "SideInOrder(1)", "AllInOrder"] {
        assert!(met.contains(kind), "{kind} not in {met:?}");
    }
    compare(for_prizes(config("Qs7h2d8c3s", [20.0; NP]), None));
    let bounties = Some([12.0, 3.0, 6.0]);
    compare(for_prizes(
        config("9h9d8c8s2c", [20.0, 9.0, 14.0]),
        bounties,
    ));
    // (the board plays: all hands tie)
    compare(for_prizes(config("AsKdQcJhTs", [20.0, 9.0, 14.0]), None));
    compare(for_prizes(config("QsJh7d8c", [5.0, 9.0, 14.0]), None));
    compare(for_prizes(config("QsJsTs8c", [20.0, 9.0, 14.0]), bounties));
}

#[test]
fn leaves_are_worth_what_the_cpu_says() {
    compare(config("Qs7h2d8c3s", [20.0; NP]));
    compare(config("Qs7h2d8c3s", [20.0, 9.0, 14.0]));
    compare(config("QsJhTd8c", [20.0; NP]));
    compare(config("QsJh7d8c", [5.0, 9.0, 14.0]));
}

/// After a command buffer has failed nothing of the solve reaches the CPU's.
#[test]
fn a_failure_leaves_the_cpu_solver_alone() {
    let spot = Arc::new(MwSpot::new(config("Qs7h2d8c3s", [20.0; NP])).unwrap());
    let mut host = MwSolver::new(spot, crate::Storage::F32);
    host.iterate();
    let mut gpu = MwMetalSolver::new(&host).unwrap();
    gpu.iterate().unwrap();
    gpu.failed = Some("lost".into());
    assert!(gpu.iterate().is_err());
    assert!(gpu.progress(0.0).is_err());
    assert!(gpu.sync_to_cpu(&mut host).is_err());
    assert_eq!(host.iteration, 1);
}
