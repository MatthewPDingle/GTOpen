//! Exact traversal checks against explicitly masked rivers and enumerated hands.

use solver::{
    game::Dealt,
    tree::{KIND_ACTION, KIND_CHANCE, KIND_TERM_SHOWDOWN, SENTINEL},
    Solver, Spot, SpotConfig, TreeConfig,
};
use std::sync::Arc;

#[test]
fn river_chance_masks_both_ranges_before_summing_suit_twins() {
    let spot = Arc::new(
        Spot::new(SpotConfig {
            board: "Kh9h8h7h".into(),
            range_oop: "22+,AKs,87s,76s,65s,54s".into(),
            range_ip: "JJ+,T9s,87s,76s,AKo,32s".into(),
            tree: TreeConfig {
                starting_pot: 55.,
                effective_stack: 275.,
                rake_pct: 0.05,
                rake_cap: 10.,
                add_allin: true,
                ..Default::default()
            },
        })
        .unwrap(),
    );
    assert!(spot.suit_perms.len() > 1);
    let mut solver = Solver::new(spot.clone());
    let tree = &spot.tree;
    let mut betting = false;
    let mut showdown = false;
    for (n, node) in tree
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.kind == KIND_CHANCE)
    {
        let children = &tree.children[node.children_start as usize..][..52];
        assert_eq!(children.iter().filter(|&&c| c != SENTINEL).count(), 48);
        for p in 0..2 {
            for sparse in [false, true] {
                let mut reach = spot.weights[1 - p].clone();
                if sparse {
                    // Two river cards then leave the opponent with zero mass.
                    reach[1..].fill(0.);
                }
                for visit in [Solver::traverse_avg, Solver::traverse_br] {
                    solver.use_isomorphism = false;
                    let mut expected = vec![0f32; spot.hands[p].len()];
                    for (card, &child) in children.iter().enumerate() {
                        if child == SENTINEL {
                            continue;
                        }
                        let kind = tree.nodes[child as usize].kind;
                        betting |= kind == KIND_ACTION;
                        showdown |= kind == KIND_TERM_SHOWDOWN;
                        let mask = 1u64 << card;
                        let mut filtered = reach.clone();
                        for (r, h) in filtered.iter_mut().zip(&spot.hands[1 - p]) {
                            if h.mask & mask != 0 {
                                *r = 0.;
                            }
                        }
                        let vals = visit(
                            &solver,
                            child,
                            p,
                            &filtered,
                            Dealt::default().push(card as u8),
                        );
                        for ((sum, h), v) in expected.iter_mut().zip(&spot.hands[p]).zip(vals) {
                            if h.mask & mask == 0 {
                                *sum += v;
                            }
                        }
                    }
                    for v in &mut expected {
                        *v *= 1. / 44.; // 48 rivers less the four hole cards
                    }
                    // A single arbitrary combo need not be suit symmetric.
                    solver.use_isomorphism = !sparse;
                    let actual = visit(&solver, n as u32, p, &reach, Dealt::default());
                    assert_eq!(actual.len(), expected.len());
                    assert!(
                        actual
                            .iter()
                            .zip(&expected)
                            .all(|(a, b)| a.to_bits() == b.to_bits()),
                        "chance {n}, player {p}, sparse {sparse}"
                    );
                }
            }
        }
    }
    assert!(betting && showdown);
}

#[test]
fn three_way_showdowns_reset_pair_sums_when_ranges_shrink_and_grow() {
    use solver::{
        icm::postflop::PostflopIcm,
        multiway::{
            eval::{compatible_mass, terminal_cfv, terminal_cfv_brute},
            tree::KIND_TERM_SHOWDOWN,
            MwSpot, MwSpotConfig, MwTreeConfig, NP,
        },
    };

    // All evaluations on one thread reuse the same scratch arrays. Exercise
    // chip EV (`load`/`add`) and tournament ICM (`weigh`/`pair_up`/`only`, both
    // 3-way showdown and 2-live-1-folded `all_in_order`), on mixed and split pots.
    let icm = PostflopIcm {
        before_hand: None,
        payouts: vec![50., 30., 20.],
        behind: None,
        others: vec![50.],
        field_groups: vec![],
        bounties: None,
    };
    for use_icm in [false, true] {
        for board in ["Ks7h2dQc3h", "TsJsQsKsAs"] {
            let mut tree = MwTreeConfig::uniform(30., 60., &[solver::BetSize::PotPct(50.)], &[]);
            if use_icm {
                tree.icm = Some(icm.clone());
            }
            let spot = MwSpot::new(MwSpotConfig {
                board: board.into(),
                ranges: std::array::from_fn(|_| "22+,AKs,87s".into()),
                tree,
                seats: None,
            })
            .unwrap();
            let show3 = spot
                .tree
                .nodes
                .iter()
                .find(|n| n.kind == KIND_TERM_SHOWDOWN && n.live.count_ones() == 3)
                .unwrap();
            let show2 = spot
                .tree
                .nodes
                .iter()
                .find(|n| n.kind == KIND_TERM_SHOWDOWN && n.live.count_ones() == 2)
                .unwrap();
            let tol = if use_icm { 1e-4 } else { 0.0 };
            for stride in [1, 5, 19, 0, 3, 1] {
                // Powers of two make chip-EV sums exact, including the split pot.
                let weights: [Vec<f32>; NP] = std::array::from_fn(|p| {
                    (0..spot.hands[p].len())
                        .map(|i| {
                            if stride == 0 || !(i + p).is_multiple_of(stride) {
                                0.0
                            } else {
                                [0.25, 0.5, 1.0][(i + p) % 3]
                            }
                        })
                        .collect()
                });
                let reach = weights.each_ref().map(Vec::as_slice);
                for show in [show3, show2] {
                    for p in 0..NP {
                        let expected = terminal_cfv_brute(&spot, show, &[], p, reach);
                        let mut mass = vec![f32::NAN; expected.len()];
                        compatible_mass(&spot, p, reach, &mut mass);
                        for evaluate in [terminal_cfv::<f32>, terminal_cfv::<f64>] {
                            let mut out = vec![f32::NAN; expected.len()];
                            let mut pairs = out.clone();
                            evaluate(&spot, show, &[], p, reach, &mut out, Some(&mut pairs));
                            assert_eq!(
                                pairs, mass,
                                "icm={use_icm} live={} {board} stride {stride}, player {p}",
                                show.live
                            );
                            for (i, &v) in out.iter().enumerate() {
                                let err = (v as f64 - expected[i]).abs();
                                assert!(
                                    err <= tol * mass[i].max(1.0) as f64,
                                    "icm={use_icm} live={} {board} stride {stride}, player {p}, hand {i}: got {v}, want {} (err {err})",
                                    show.live,
                                    expected[i]
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
