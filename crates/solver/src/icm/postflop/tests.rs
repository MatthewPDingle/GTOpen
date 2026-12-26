//! Postflop ICM: winner-take-all is chip EV, and a bubble river jam spot
//! solves to tighter calls than chip EV.
use std::sync::Arc;

use super::*;
use crate::{
    cfr::Solver,
    game::{Spot, SpotConfig},
    tree::{BetSize, StreetSizing, TreeConfig, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN},
};

fn sizing(bet: &[f64], raise: &[f64]) -> [StreetSizing; 3] {
    let s = StreetSizing {
        bet: bet.iter().map(|&p| BetSize::PotPct(p)).collect(),
        raise: raise.iter().map(|&p| BetSize::PotPct(p)).collect(),
        donk: vec![],
    };
    [s.clone(), s.clone(), s]
}

fn spot(board: &str, oop: &str, ip: &str, tree: TreeConfig) -> Arc<Spot> {
    Arc::new(
        Spot::new(SpotConfig {
            board: board.into(),
            range_oop: oop.into(),
            range_ip: ip.into(),
            tree,
        })
        .unwrap(),
    )
}

#[test]
fn winner_take_all_pays_chips() {
    let tree = TreeConfig {
        starting_pot: 12.0,
        effective_stack: 30.0,
        oop: sizing(&[50.0], &[100.0]),
        ip: sizing(&[33.0, 75.0], &[100.0]),
        add_allin: true,
        max_raises: 2,
        icm: Some(PostflopIcm {
            payouts: vec![100.0],
            behind: Some(vec![30.0, 47.5]),
            others: vec![20.0, 15.0],
            field_groups: vec![FieldGroup {
                stack: 25.0,
                count: 4,
            }],
            bounties: None,
        }),
        ..TreeConfig::default()
    };
    let s = spot("Ks7d2c4h", "AA,KQ,76s", "QQ,AK,98s", tree);
    let icm = s.icm.as_ref().unwrap();
    let (mut folds, mut shows) = (0, 0);
    for (ni, node) in s.tree.nodes.iter().enumerate() {
        let close = |a: f32, b: f64| {
            assert!(
                (a as f64 - b).abs() < 1e-4,
                "node {ni}: icm {a} vs chips {b}"
            )
        };
        match node.kind {
            KIND_TERM_FOLD => {
                folds += 1;
                for p in 0..2 {
                    let chips = if node.player as usize == p {
                        node.t_lose
                    } else {
                        node.t_win
                    };
                    close(s.fold_payoff(ni as u32, node, p), chips);
                }
            }
            KIND_TERM_SHOWDOWN => {
                shows += 1;
                for p in 0..2 {
                    let (w, l, t) = s.showdown_payoffs(ni as u32, node, p);
                    close(w, node.t_win);
                    close(l, node.t_lose);
                    close(t, node.t_tie);
                }
            }
            _ => {}
        }
    }
    assert!(folds > 3 && shows > 3, "{folds} folds, {shows} showdowns");
    // Bigger stacks hold more of a winner-take-all prize.
    assert!(icm.start_equity[1] > icm.start_equity[0]);
}

#[test]
fn bad_icm_configs_are_rejected() {
    let base = PostflopIcm {
        payouts: vec![50.0, 30.0, 20.0],
        behind: None,
        others: vec![10.0],
        field_groups: vec![],
        bounties: None,
    };
    assert!(base.validate(2, 20.0, 0.0).is_ok());
    assert!(base.validate(2, 20.0, 0.05).is_err());
    let short = PostflopIcm {
        behind: Some(vec![20.0, 15.0]),
        ..base.clone()
    };
    assert!(short.validate(2, 20.0, 0.0).is_err());
    let negative = PostflopIcm {
        payouts: vec![50.0, -1.0],
        ..base.clone()
    };
    assert!(negative.validate(2, 20.0, 0.0).is_err());
    let empty = PostflopIcm {
        others: vec![0.0],
        ..base.clone()
    };
    assert!(empty.validate(2, 20.0, 0.0).is_err());
    // Shorter behind stack strictly above effective leaves chips behind on all-in.
    let too_deep = PostflopIcm {
        behind: Some(vec![25.0, 40.0]),
        ..base.clone()
    };
    assert!(too_deep.validate(2, 20.0, 0.0).is_err());
    // Six places are rounding, not chips left behind; more than that is not.
    let rounded = PostflopIcm {
        behind: Some(vec![20.0 + 5e-7, 40.0]),
        ..base.clone()
    };
    assert!(rounded.validate(2, 20.0, 0.0).is_ok());
    let crumbs = PostflopIcm {
        behind: Some(vec![20.001, 40.0]),
        ..base.clone()
    };
    assert!(crumbs.validate(2, 20.0, 0.0).is_err());
    let matched = PostflopIcm {
        behind: Some(vec![20.0, 40.0]),
        ..base.clone()
    };
    assert!(matched.validate(2, 20.0, 0.0).is_ok());
    // Overflowing sums and group counts must be rejected cleanly.
    let huge_payouts = PostflopIcm {
        payouts: vec![1e308, 1e308],
        ..base.clone()
    };
    assert!(huge_payouts.validate(2, 20.0, 0.0).is_err());
    let huge_chips = PostflopIcm {
        others: vec![1e308, 1e308],
        ..base.clone()
    };
    assert!(huge_chips.validate(2, 20.0, 0.0).is_err());
    let huge_prize_plus_bounty = PostflopIcm {
        payouts: vec![1e308],
        bounties: Some(Bounties {
            start: 0.0,
            seats: vec![1e308, 0.0],
            elsewhere: 0.0,
            paid: 0.5,
        }),
        ..base.clone()
    };
    assert!(huge_prize_plus_bounty.validate(2, 20.0, 0.0).is_err());
    let huge_count = PostflopIcm {
        field_groups: vec![FieldGroup {
            stack: 10.0,
            count: usize::MAX,
        }],
        ..base.clone()
    };
    assert!(huge_count.validate(2, 20.0, 0.0).is_err());
    let overflow_merge = PostflopIcm {
        field_groups: vec![
            FieldGroup {
                stack: 10.0,
                count: usize::MAX,
            },
            FieldGroup {
                stack: 10.0,
                count: 1,
            },
        ],
        ..base
    };
    assert!(overflow_merge.validate(2, 20.0, 0.0).is_err());
}

/// IP's chance of calling OOP's river jam with its range, and the solve's
/// exploitability.
fn jam_call_rate(icm: Option<PostflopIcm>) -> (f64, f64) {
    let tree = TreeConfig {
        starting_pot: 10.0,
        effective_stack: 20.0,
        oop: sizing(&[], &[]),
        ip: sizing(&[], &[]),
        add_allin: true,
        icm,
        ..TreeConfig::default()
    };
    let s = spot(
        "AsKd7c4h2s",
        "AA,KK,77,QJs,JTs,T9s,98s,65s",
        "AQ,AJ,AT,KQ",
        tree,
    );
    let mut solver = Solver::new(s.clone());
    for _ in 0..1500 {
        solver.iterate();
    }
    let expl = solver.exploitability();
    // Root: OOP checks or jams; IP then calls or folds the jam.
    let tree = &s.tree;
    let root = &tree.nodes[0];
    let jam = (0..root.num_children as usize)
        .find(|&a| {
            matches!(
                tree.actions[root.actions_start as usize + a],
                crate::tree::Action::Bet(_)
            )
        })
        .unwrap();
    let facing = &tree.nodes[tree.children[root.children_start as usize + jam] as usize];
    let call = (0..facing.num_children as usize)
        .find(|&a| {
            matches!(
                tree.actions[facing.actions_start as usize + a],
                crate::tree::Action::Call(_)
            )
        })
        .unwrap();
    let nh = s.hands[1].len();
    let mut sigma = vec![0f32; facing.num_children as usize * nh];
    solver.solved_strategy_into(facing, &mut sigma);
    let (mut called, mut mass) = (0f64, 0f64);
    for (i, h) in s.hands[1].iter().enumerate() {
        called += h.weight as f64 * sigma[call * nh + i] as f64;
        mass += h.weight as f64;
    }
    (called / mass, expl)
}

#[test]
fn bubble_calls_tighter_than_chips() {
    let (chips, chip_expl) = jam_call_rate(None);
    // Three left, two paid, the third player covers neither: losing the
    // all-in busts on the bubble.
    let bubble = PostflopIcm {
        payouts: vec![50.0, 50.0],
        behind: None,
        others: vec![30.0],
        field_groups: vec![],
        bounties: None,
    };
    let (icm, icm_expl) = jam_call_rate(Some(bubble));
    eprintln!("call rate vs river jam: chips {chips:.3} (expl {chip_expl:.4}), bubble {icm:.3} (expl {icm_expl:.4})");
    assert!(
        icm_expl.is_finite() && icm_expl < 0.05,
        "bubble exploitability {icm_expl}"
    );
    assert!(
        icm < chips - 0.05,
        "bubble call rate {icm} vs chips {chips}"
    );
}

#[test]
fn icm_saves_round_trip_under_their_own_magic() {
    let tree = TreeConfig {
        starting_pot: 10.0,
        effective_stack: 20.0,
        oop: sizing(&[], &[]),
        ip: sizing(&[], &[]),
        add_allin: true,
        icm: Some(PostflopIcm {
            payouts: vec![50.0, 50.0],
            behind: Some(vec![20.0, 26.0]),
            others: vec![30.0],
            field_groups: vec![],
            bounties: None,
        }),
        ..TreeConfig::default()
    };
    let s = spot("AsKd7c4h2s", "AA,KK,QJs", "AQ,KQ", tree);
    let mut solver = Solver::new(s.clone());
    for _ in 0..20 {
        solver.iterate();
    }
    let dir = std::env::temp_dir().join(format!("gtopen-icm-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("icm.gto");
    let path = path.to_str().unwrap();
    solver.save(path).unwrap();
    assert!(std::fs::read(path).unwrap().starts_with(b"GTOSOLVE3\n"));
    let back = Solver::load(path).unwrap();
    assert_eq!(back.spot.config.tree.icm, s.config.tree.icm);
    assert!((back.exploitability() - solver.exploitability()).abs() < 1e-9);
    std::fs::remove_dir_all(&dir).ok();
}

/// A river jam between the short stack and the player who covers it, every
/// payoff counted by hand: the prizes, the bounty taken, what goes on the
/// winner's own head and a split pot, which knocks nobody out.
#[test]
fn a_bounty_goes_to_whoever_wins_the_stack() {
    let (pot, short, deep, field) = (10.0, 20.0, 32.0, 28.0);
    let payouts = vec![50.0, 30.0, 20.0];
    let bounties = Bounties {
        start: 0.0,
        seats: vec![12.0, 6.0],
        elsewhere: 4.0,
        paid: 0.5,
    };
    let s = spot(
        "AsKd7c4h2s",
        "AA,KK,QJs",
        "AQ,KQ",
        TreeConfig {
            starting_pot: pot,
            effective_stack: short,
            oop: sizing(&[50.0], &[]),
            ip: sizing(&[], &[]),
            add_allin: true,
            icm: Some(PostflopIcm {
                payouts: payouts.clone(),
                behind: Some(vec![short, deep]),
                others: vec![field],
                field_groups: vec![],
                bounties: Some(bounties),
            }),
            ..TreeConfig::default()
        },
    );
    let icm = s.icm.as_ref().unwrap();
    let (chips, pool) = (pot + short + deep + field, 22.0);
    let scale = chips / (100.0 + pool);
    assert!((icm.scale - scale).abs() < 1e-12);
    let root = [short + pot / 2.0, deep + pot / 2.0];
    let prize = |stacks: [f64; 2], p: usize| {
        icm_after_hand(
            &root,
            &stacks,
            &[Group {
                stack: field,
                count: 1,
            }],
            &payouts,
        )
        .0[p]
    };
    let worth = |stacks: [f64; 2], cash: [f64; 2], p: usize| {
        let left = pool - cash[0] - cash[1];
        prize(stacks, p) + cash[p] + left * stacks[p] / chips
    };
    let change = |stacks, cash, p| (worth(stacks, cash, p) - worth(root, [0.0; 2], p)) * scale;
    let (mut jams, mut small, mut folds) = (0, 0, 0);
    for (ni, node) in s.tree.nodes.iter().enumerate() {
        let put = node.put;
        let won = |w: usize| {
            let mut x = [root[0] - put[0], root[1] - put[1]];
            x[w] += put[0] + put[1];
            x
        };
        let near = |a: f32, b: f64| assert!((a as f64 - b).abs() < 1e-5, "node {ni}: {a} vs {b}");
        match node.kind {
            KIND_TERM_SHOWDOWN => {
                let all_in = put[0] > root[0] - 1e-9;
                // OOP is the short stack: only its bounty can be taken
                let oop_out = if all_in { [0.0, 6.0] } else { [0.0; 2] };
                for p in 0..2 {
                    let (w, l, t) = s.showdown_payoffs(ni as u32, node, p);
                    let of = |winner: usize| {
                        change(won(winner), if winner == 1 { oop_out } else { [0.0; 2] }, p)
                    };
                    near(w, of(p));
                    near(l, of(1 - p));
                    near(t, 0.0);
                }
                if all_in {
                    jams += 1
                } else {
                    small += 1
                }
            }
            KIND_TERM_FOLD => {
                folds += 1;
                for p in 0..2 {
                    let w = 1 - node.player as usize;
                    near(
                        s.fold_payoff(ni as u32, node, p),
                        change(won(w), [0.0; 2], p),
                    );
                }
            }
            _ => {}
        }
    }
    assert!(jams > 0 && small > 0 && folds > 0, "{jams} {small} {folds}");
}

/// A player who covers a river jam needs less equity to call it when the
/// jammer has a bounty, and the game still solves. (How often they call
/// barely moves: that is set by what the jammer's bluffs risk.)
#[test]
fn a_bounty_lowers_the_price_of_calling_a_jam() {
    let icm = |bounties: Option<Bounties>| PostflopIcm {
        payouts: vec![50.0, 30.0, 20.0],
        behind: Some(vec![20.0, 32.0]),
        others: vec![28.0],
        field_groups: vec![],
        bounties,
    };
    let bounties = Bounties {
        start: 0.0,
        seats: vec![30.0, 10.0],
        elsewhere: 10.0,
        paid: 0.5,
    };
    // the caller has 32 behind of a pot of 10, and the jam is for 20
    let price = |icm: &PostflopIcm| {
        let p = IcmPricer::new(icm, vec![25.0, 37.0]);
        let ip = |oop: f64, ip: f64| p.value_heads_up([oop, ip])[1];
        let (fold, win, lose) = (ip(30.0, 32.0), ip(0.0, 62.0), ip(50.0, 12.0));
        (fold - lose) / (win - lose)
    };
    let (without, with) = (price(&icm(None)), price(&icm(Some(bounties.clone()))));
    eprintln!("equity needed to call: payouts {without:.3}, with bounties {with:.3}");
    assert!(with < without - 0.05, "{with} vs {without}");
    let (called, expl) = jam_call_rate(Some(icm(Some(bounties))));
    assert!(expl.is_finite() && expl < 0.05, "exploitability {expl}");
    assert!(called > 0.0 && called < 1.0, "{called}");
}

#[test]
fn flop_prices_are_chips_for_one_prize_and_show_the_bounty() {
    let mut icm = PostflopIcm {
        payouts: vec![100.0],
        behind: Some(vec![17.5, 24.0]),
        others: vec![20.0, 38.5],
        field_groups: vec![],
        bounties: None,
    };
    let (pot, stack) = (5.0, 17.5);
    for p in icm.flop_prices(pot, stack) {
        let want = [2.5, -2.5, 20.0, -20.0, 2.5 + 0.999 * 17.5];
        for (got, want) in p.iter().zip(want) {
            assert!((got - want).abs() < 1e-9, "{got} for {want}");
        }
    }
    // the short player can be knocked out, the deep one keeps 6.5 bb
    let heads = [10.0, 30.0];
    icm.payouts = vec![50.0, 30.0, 20.0];
    icm.bounties = Some(Bounties {
        start: 0.0,
        seats: heads.to_vec(),
        elsewhere: 60.0,
        paid: 1.0,
    });
    let chips = 17.5 + 24.0 + 5.0 + 20.0 + 38.5;
    let scale = chips / (100.0 + 100.0);
    let [short, deep] = icm.flop_prices(pot, stack);
    let jump = |p: [f64; 5]| (p[2] - p[4]) / scale;
    assert!(jump(short).abs() < 0.5, "nobody is out: {}", jump(short));
    let less_shared = heads[0] * (24.0 + 2.5 + 20.0) / chips;
    assert!(
        (jump(deep) - (heads[0] - less_shared)).abs() < 0.5,
        "the bounty, less its share by chips: {}",
        jump(deep)
    );
}

#[test]
fn hu_pko_fold_never_pays_bounty_for_micro_stack() {
    let (pot, short, deep, field) = (10.0, 0.005, 10_000.0, 500.0);
    let payouts = vec![50.0, 30.0, 20.0];
    let bounties = Bounties {
        start: 0.0,
        seats: vec![30.0, 10.0],
        elsewhere: 10.0,
        paid: 1.0,
    };
    let s = spot(
        "AsKd7c4h2s",
        "AA,KK,QJs",
        "AQ,KQ",
        TreeConfig {
            starting_pot: pot,
            effective_stack: short,
            oop: sizing(&[], &[]),
            ip: sizing(&[], &[]),
            add_allin: true,
            icm: Some(PostflopIcm {
                payouts: payouts.clone(),
                behind: Some(vec![short, deep]),
                others: vec![field],
                field_groups: vec![],
                bounties: Some(bounties),
            }),
            ..TreeConfig::default()
        },
    );
    let root = [short + pot / 2.0, deep + pot / 2.0];
    let chips = pot + short + deep + field;
    let pool = 50.0;
    let scale = chips / (100.0 + pool);
    let group = [Group {
        stack: field,
        count: 1,
    }];
    let start = malmuth_harville_groups(&root, &group, &payouts).0;
    let start_worth = |p: usize| start[p] + pool * root[p] / chips;
    let (mut oop_folds, mut folds, mut allins) = (0, 0, 0);
    for (ni, node) in s.tree.nodes.iter().enumerate() {
        let put = node.put;
        let won = |w: usize| {
            let mut x = [root[0] - put[0], root[1] - put[1]];
            x[w] += put[0] + put[1];
            x
        };
        match node.kind {
            KIND_TERM_FOLD => {
                folds += 1;
                if node.player == 0 {
                    oop_folds += 1;
                }
                let w = 1 - node.player as usize;
                let stacks = won(w);
                let eq = icm_after_hand(&root, &stacks, &group, &payouts).0;
                for p in 0..2 {
                    // A fold never awards a bounty; the full pool is shared by chips.
                    let want = (eq[p] + pool * stacks[p] / chips - start_worth(p)) * scale;
                    let got = s.fold_payoff(ni as u32, node, p) as f64;
                    assert!(
                        (got - want).abs() < 1e-2,
                        "fold node {ni} p{p}: got {got} want {want}"
                    );
                }
            }
            KIND_TERM_SHOWDOWN if put[0] > root[0] - 1e-9 => {
                allins += 1;
                let stacks = won(1);
                let eq = icm_after_hand(&root, &stacks, &group, &payouts).0;
                let left = pool - 30.0;
                let want_ip = (eq[1] + 30.0 + left * stacks[1] / chips - start_worth(1)) * scale;
                let (win_ip, _, _) = s.showdown_payoffs(ni as u32, node, 1);
                assert!(
                    (win_ip as f64 - want_ip).abs() < 1e-2,
                    "all-in node {ni} IP win: got {win_ip} want {want_ip}"
                );
            }
            _ => {}
        }
    }
    assert!(
        oop_folds > 0 && folds > 0 && allins > 0,
        "{oop_folds} oop folds, {folds} folds, {allins} allins"
    );
}

#[test]
fn flop_prices_shallow_pko_behind_preserves_bounty_jump() {
    let (pot, deep_behind, short_behind, field) = (20.0, 60.0, 0.05, 40.0);
    let icm = PostflopIcm {
        payouts: vec![50.0, 30.0, 20.0],
        behind: Some(vec![deep_behind, short_behind]),
        others: vec![field],
        field_groups: vec![],
        bounties: Some(Bounties {
            start: 0.0,
            seats: vec![10.0, 10.0],
            elsewhere: 10.0,
            paid: 0.5,
        }),
    };
    let chips = pot + deep_behind + short_behind + field;
    let scale = chips / (100.0 + 30.0);
    let [deep, short] = icm.flop_prices(pot, short_behind);
    assert!(
        deep[2] > deep[4],
        "expected positive bounty jump: win_all {} vs before {}",
        deep[2],
        deep[4]
    );
    let jump_deep = (deep[2] - deep[4]) / scale;
    let expected_jump = 5.0 * (1.0 - (deep_behind + pot + short_behind) / chips);
    assert!(
        (jump_deep - expected_jump).abs() < 0.05,
        "deep bounty jump {jump_deep} vs expected {expected_jump}"
    );
    let jump_short = (short[2] - short[4]) / scale;
    assert!(
        jump_short.abs() < 0.05,
        "short player cannot bust deep stack: {jump_short}"
    );
}

#[test]
fn repeating_decimal_stack_busts_and_pays_bounty() {
    // 5000 chips at 150/300 blinds after a 2 bb open: 14.666666666666668 bb.
    let (pot, short, deep, field) = (6.5, 5000.0 / 300.0 - 2.0, 30.0, 20.0);
    let payouts = vec![50.0, 30.0, 20.0];
    let bounties = Bounties {
        start: 0.0,
        seats: vec![12.0, 6.0],
        elsewhere: 4.0,
        paid: 0.5,
    };
    let s = spot(
        "AsKd7c4h2s",
        "AA,KK,QJs",
        "AQ,KQ",
        TreeConfig {
            starting_pot: pot,
            effective_stack: short,
            oop: sizing(&[], &[]),
            ip: sizing(&[], &[]),
            add_allin: true,
            icm: Some(PostflopIcm {
                payouts: payouts.clone(),
                behind: Some(vec![short, deep]),
                others: vec![field],
                field_groups: vec![],
                bounties: Some(bounties),
            }),
            ..TreeConfig::default()
        },
    );
    let root = [short + pot / 2.0, deep + pot / 2.0];
    let chips = pot + short + deep + field;
    let pool = 22.0;
    let scale = chips / (100.0 + pool);
    let group = [Group {
        stack: field,
        count: 1,
    }];
    let start = malmuth_harville_groups(&root, &group, &payouts).0;
    let start_worth_ip = start[1] + pool * root[1] / chips;
    let (ni, node) = s
        .tree
        .nodes
        .iter()
        .enumerate()
        .find(|(_, n)| n.kind == KIND_TERM_SHOWDOWN && n.put[0] > root[0] - 1e-9)
        .expect("all-in showdown node");
    let after = [0.0, deep + pot + short];
    let eq = icm_after_hand(&root, &after, &group, &payouts).0;
    let want_with = (eq[1] + 6.0 + (pool - 6.0) * after[1] / chips - start_worth_ip) * scale;
    let want_without = (eq[1] + pool * after[1] / chips - start_worth_ip) * scale;
    let (win_ip, _, _) = s.showdown_payoffs(ni as u32, node, 1);
    assert!(
        (win_ip as f64 - want_with).abs() < 1e-4,
        "repeating-decimal all-in IP win: got {win_ip} want {want_with}"
    );
    assert!(
        (win_ip as f64 - want_without).abs() > 0.5,
        "bounty must not be dropped: {win_ip} vs no-bounty {want_without}"
    );
}

#[test]
fn lenient_load_accepts_pre_fix_mismatched_behind_while_strict_rejects() {
    let cfg = SpotConfig {
        board: "AsKd7c4h2s".into(),
        range_oop: "AA,KK".into(),
        range_ip: "AQ,KQ".into(),
        tree: TreeConfig {
            starting_pot: 10.0,
            effective_stack: 20.0,
            oop: sizing(&[], &[]),
            ip: sizing(&[], &[]),
            add_allin: true,
            icm: Some(PostflopIcm {
                payouts: vec![50.0, 30.0, 20.0],
                behind: Some(vec![25.0, 40.0]),
                others: vec![15.0],
                field_groups: vec![],
                bounties: None,
            }),
            ..TreeConfig::default()
        },
    };
    assert!(Spot::new(cfg.clone()).is_err());
    assert!(Spot::new_lenient_with_limit(cfg, None).is_ok());
}

/// The page used to round `behind` to six places. A save written then, and a
/// spot it filled in, must price an all-in as the exact stacks do.
#[test]
fn a_stack_rounded_to_six_places_still_pays_the_bounty() {
    for short in [14.0 + 2.0 / 3.0, 14.0 + 1.0 / 3.0] {
        let spot_of = |behind: f64| SpotConfig {
            board: "AsKd7c4h2s".into(),
            range_oop: "AA,KK".into(),
            range_ip: "AQ,KQ".into(),
            tree: TreeConfig {
                starting_pot: 6.5,
                effective_stack: short,
                oop: sizing(&[], &[]),
                ip: sizing(&[], &[]),
                add_allin: true,
                icm: Some(PostflopIcm {
                    payouts: vec![50.0, 30.0, 20.0],
                    behind: Some(vec![behind, 30.0]),
                    others: vec![20.0],
                    field_groups: vec![],
                    bounties: Some(Bounties {
                        start: 0.0,
                        seats: vec![12.0, 6.0],
                        elsewhere: 4.0,
                        paid: 0.5,
                    }),
                }),
                ..TreeConfig::default()
            },
        };
        let rounded = (short * 1e6).round() / 1e6;
        assert_ne!(rounded, short);
        let exact = Spot::new(spot_of(short)).unwrap();
        for other in [
            Spot::new_lenient_with_limit(spot_of(rounded), None).unwrap(),
            Spot::new(spot_of(rounded)).unwrap(),
        ] {
            let (a, b) = (exact.icm.as_ref().unwrap(), other.icm.as_ref().unwrap());
            assert_eq!(a.win, b.win);
            assert_eq!(a.lose, b.lose);
        }
    }
}
