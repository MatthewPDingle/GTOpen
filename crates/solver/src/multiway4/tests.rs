use super::*;
use crate::{
    cards::*,
    evaluator::evaluate7,
    exit::Exit,
    icm::{
        bounty::Bounties,
        postflop::{IcmPricer, PostflopIcm},
    },
    parse_sizes,
};
use tree::{Kind, Node};

fn spot_config(board: &str, ranges: [&str; 4], bets: &str, raises: &str) -> Mw4SpotConfig {
    Mw4SpotConfig::new(
        board,
        ranges,
        Mw4TreeConfig::uniform(
            20.0,
            12.0,
            &parse_sizes(bets).unwrap(),
            &parse_sizes(raises).unwrap(),
        ),
    )
}

const RANGES: [&str; 4] = [
    "AA,JsJc,Td9d,7h6h,8s8c,5c5d:0.23",
    "AdAc,QJs,JsJc,7c6c,JhTd,8h8s,3h4h",
    "7h6h,7d6d,AsAc,3c4c,Ts9s,JsJc,8c8d,QdJh",
    "4s3s,5d5s,JsJc,AdAh,7s6s,AhQd,8h8d,Th9c",
];

fn tournament() -> PostflopIcm {
    PostflopIcm {
        before_hand: None,
        payouts: vec![90.0, 50.0, 32.0, 18.0, 12.0],
        behind: None,
        others: vec![20.0, 8.0],
        field_groups: vec![],
        bounties: Some(Bounties {
            start: 5.0,
            seats: vec![7.0, 23.0, 12.5, 15.0],
            elsewhere: 22.0,
            paid: 0.5,
        }),
    }
}

#[test]
fn full_deck_mass_and_board_plays_for_every_hand() {
    let all = (0..NUM_COMBOS)
        .map(|i| {
            let (a, b) = combo_from_index(i);
            combo_to_string(a, b)
        })
        .collect::<Vec<_>>()
        .join(",");
    let s = Mw4Spot::new(spot_config("AsKsQsJsTs", [&all; NP], "", "")).unwrap();
    let pairs = |n: usize| n * (n - 1) / 2;
    let beside = (pairs(45) * pairs(43) * pairs(41)) as f64;
    assert_eq!(s.root_mass(), pairs(47) as f64 * beside);
    let mut v = eval::compatible_mass(&s, 0, 0, s.reach()).unwrap();
    assert!(v.iter().all(|&x| x == beside));
    eval::terminal_cfv(&s, follow(&s, &[0, 0, 0, 0]), 0, 0, s.reach(), &mut v).unwrap();
    let max = v.iter().fold(0.0f64, |m, x| m.max(x.abs()));
    assert!(max < 1e-5 * 20.0, "board chop residual {max:e}");
}

#[test]
fn nested_pair_cancellation_cannot_create_a_royal_flush_deal() {
    // The board removes the spades, leaving C(9,2) J/Q/K combos.
    let ahx = (0..35)
        .map(|x| format!("Ah{}:0.9", card_to_string(x)))
        .collect::<Vec<_>>()
        .join(",");
    let cfg = spot_config(
        "AsKsQsJsTs",
        [
            "AdAc,JJ:1e-22,QQ:1e-22,KK:1e-22,QJ:1e-22,KJ:1e-22,KQ:1e-22",
            &format!("{ahx},AdAc:5e-7"),
            &format!("{ahx},AhAc:0.9"),
            "JJ,QQ,KK,QJ,KJ,KQ",
        ],
        "",
        "",
    );
    let spot = Arc::new(Mw4Spot::new(cfg).unwrap());
    assert_eq!(spot.hands.each_ref().map(Vec::len), [37, 36, 36, 36]);
    let aces = spot.hands[0]
        .iter()
        .position(|h| combo_to_string(h.c1, h.c2) == "AdAc")
        .unwrap();
    let mass = eval::compatible_mass(&spot, 0, 0, spot.reach()).unwrap();
    assert_eq!(mass[aces], 0.);
    // P1 must hold AdAc, P2 one of 35 AhX. Each P0 hand leaves
    // C(7,2) choices for P3. Range::parse stores the priors in f32.
    let node = &spot.tree.nodes[follow(&spot, &[0; NP])];
    let unit = [1.; NUM_COMBOS];
    let deals = brute(&spot, node, &[], [&unit; NP]);
    assert_eq!(deals[0].iter().map(|v| v[0]).sum::<f64>(), 26_460.);
    let expected = 26_460. * f64::from(1e-22f32) * f64::from(5e-7f32) * f64::from(0.9f32);
    assert!(spot.root_mass().to_bits().abs_diff(expected.to_bits()) <= 1);
    assert_eq!(format!("{:.6e}", spot.root_mass()), "1.190700e-24");
    let s = Mw4Solver::new(spot, Storage::F32);
    assert_eq!(s.progress().evs, [0.; NP]);
}

// Independent settlement: peel the smallest remaining contribution,
// return uncalled chips, then award matched layers by actual hand ranks.
fn oracle_pay(cfg: &Mw4TreeConfig, node: &Node, ranks: [u32; NP]) -> [f64; NP] {
    let mut left = node.put;
    let mut net = node.put.map(|x| -x);
    let mut sorted = left;
    sorted.sort_by(f64::total_cmp);
    let matched = sorted.iter().sum::<f64>() - (sorted[3] - sorted[2]);
    let drop = if cfg.rake_cap == 0.0 {
        matched * cfg.rake_pct
    } else {
        (matched * cfg.rake_pct).min(cfg.rake_cap)
    };
    let mut last = [0; NP];
    while let Some(step) = left
        .iter()
        .copied()
        .filter(|&x| x > 0.0)
        .min_by(f64::total_cmp)
    {
        let paying: Vec<_> = (0..NP).filter(|&i| left[i] > 0.0).collect();
        for &i in &paying {
            left[i] -= step;
        }
        if paying.len() == 1 {
            net[paying[0]] += step;
            break;
        }
        let live: Vec<_> = paying
            .iter()
            .copied()
            .filter(|i| node.live & (1 << i) != 0)
            .collect();
        let best = live.iter().map(|&i| ranks[i]).max().unwrap();
        let win: Vec<_> = live.iter().copied().filter(|&i| ranks[i] == best).collect();
        for &i in &win {
            net[i] += step * paying.len() as f64 * (matched - drop) / matched / win.len() as f64;
        }
        if live.len() > 1 {
            for i in live {
                last[i] = win.iter().map(|j| 1u32 << j).sum();
            }
        }
    }
    if let Some(icm) = &cfg.icm {
        let start = cfg.stacks.map(|s| s + cfg.starting_pot / 4.0);
        let after: [f64; NP] = std::array::from_fn(|i| start[i] + net[i]);
        let value = IcmPricer::new(icm, start.to_vec()).value(&after, |i| last[i]);
        return std::array::from_fn(|i| value[i]);
    }
    net
}

type Oracle = [Vec<[f64; 2]>; NP];

fn brute(spot: &Mw4Spot, node: &Node, dealt: &[u8], reach: eval::Reach<'_>) -> Oracle {
    let board = [&spot.board[..], dealt].concat();
    let mask = board.iter().fold(0, |m, &c| m | card_mask(c));
    let hs = spot.hands.each_ref().map(|hands| {
        hands
            .iter()
            .enumerate()
            .filter(|(_, h)| h.mask & mask == 0)
            .map(|(i, h)| (i, h.mask, evaluate7(&[&board[..], &[h.c1, h.c2]].concat())))
            .collect::<Vec<_>>()
    });
    let mut out: Oracle = spot.hands.each_ref().map(|h| vec![[0.0; 2]; h.len()]);
    let mut cache = std::collections::HashMap::new();
    for &(a, ma, ra) in &hs[0] {
        for &(b, mb, rb) in &hs[1] {
            if ma & mb != 0 {
                continue;
            }
            for &(c, mc, rc) in &hs[2] {
                if (ma | mb) & mc != 0 {
                    continue;
                }
                for &(d, md, rd) in &hs[3] {
                    if (ma | mb | mc) & md != 0 {
                        continue;
                    }
                    let rank = [ra, rb, rc, rd];
                    let key = rank.map(|x| rank.iter().filter(|&&v| v < x).count());
                    let pay = cache
                        .entry(key)
                        .or_insert_with(|| oracle_pay(&spot.config.tree, node, rank));
                    let idx = [a, b, c, d];
                    for i in 0..NP {
                        let w: f64 = (0..NP)
                            .filter(|&j| j != i)
                            .map(|j| reach[j][idx[j]])
                            .product();
                        out[i][idx[i]][0] += w;
                        out[i][idx[i]][1] += w * pay[i];
                    }
                }
            }
        }
    }
    out
}

fn verify(spot: &Mw4Spot, dealt: &[u8], idx: usize, seed: usize) -> f64 {
    let board = spot.board_id(dealt).unwrap();
    let node = &spot.tree.nodes[idx];
    // Deliberately leave public-card collisions nonzero and zero some
    // perfectly legal hands. Own reach must never leak into a CFV.
    let reach: [Vec<_>; NP] = std::array::from_fn(|p| {
        spot.weights[p]
            .iter()
            .enumerate()
            .map(|(i, w)| w * ((19 * i + 7 * p + seed) % 29) as f64 / 29.0)
            .collect()
    });
    let rr = reach.each_ref().map(Vec::as_slice);
    let want = brute(spot, node, dealt, rr);
    let mut err = 0.0f64;
    for (p, expected) in want.iter().enumerate() {
        let mass = eval::compatible_mass(spot, board, p, rr).unwrap();
        let mut got = vec![f64::NAN; expected.len()];
        eval::terminal_cfv(spot, idx, board, p, rr, &mut got).unwrap();
        for (i, &[m, v]) in expected.iter().enumerate() {
            assert!(
                (mass[i] - m).abs() < 1e-8,
                "mass {} != {m} for p={p} h={i}",
                mass[i]
            );
            err = err.max((got[i] - v).abs());
            assert!(
                (got[i] - v).abs() < 1e-5 * spot.config.tree.starting_pot,
                "p={p} h={i} {} != {v}, {node:?}",
                got[i]
            );
        }
    }
    err
}

#[test]
fn blockers_cash_and_tournament_against_all_four_hands() {
    let mut max = 0.0f64;
    let mut count = 0;
    for mode in 0..4 {
        let mut cfg = spot_config("Ks9d4c2h8d", RANGES, "50 a", "a");
        cfg.dead = "As6d".into();
        if mode > 0 {
            cfg.tree.stacks = [4.25, 8.5, 12.0, 17.0];
        }
        match mode {
            1 => {
                cfg.tree.rake_pct = 0.08;
                cfg.tree.rake_cap = 2.75;
            }
            2 => {
                cfg.tree.icm = Some(PostflopIcm {
                    bounties: None,
                    ..tournament()
                });
            }
            3 => {
                cfg.tree.icm = Some(tournament());
            }
            _ => {}
        }
        let spot = Mw4Spot::new(cfg).unwrap();
        let mut seen = std::collections::HashSet::new();
        let mut masks = [false; 16];
        for (idx, node) in spot.tree.nodes.iter().enumerate() {
            if !matches!(node.kind, Kind::Showdown | Kind::Fold)
                || !seen.insert((node.put.map(f64::to_bits), node.live))
            {
                continue;
            }
            masks[node.live as usize] = true;
            max = max.max(verify(&spot, &[], idx, count));
            count += 1;
        }
        assert!(masks[1..].iter().all(|&x| x));
    }
    eprintln!("checked {count} distinct terminals x 4 seats, max absolute CFV error {max:e}");
}

#[test]
fn two_three_four_way_ties_and_river_blockers() {
    let mut cfg = spot_config(
        "AsKsQsJs",
        [
            "2c3c,AdAc,9h8h,ThTd",
            "2d3d,7c6c,AdKc,Th9d",
            "2s3s,5h4h,AhKd,TdTc",
            "2h3h,4d5d,AcKh,Tc9h",
        ],
        "a",
        "",
    );
    cfg.tree.icm = Some(tournament());
    let mut max = 0.0f64;
    for icm in [true, false] {
        if !icm {
            cfg.tree.icm = None;
        }
        let s = Mw4Spot::new(cfg.clone()).unwrap();
        let idx = s
            .tree
            .nodes
            .iter()
            .position(|n| n.kind == Kind::Showdown && n.live == 15 && n.put[0] > 5.0)
            .unwrap();
        for card in ["Ts", "2c", "4h", "9h", "Ad"] {
            max = max.max(verify(&s, &parse_cards(card).unwrap(), idx, 6));
        }
    }
    eprintln!("max tie CFV error {max:e}");
}

use crate::{Algorithm, RunOptions, Storage};
use std::sync::{atomic::AtomicBool, Arc};

fn convergence(board: &str, storage: Storage, algo: Algorithm) {
    let spot = Arc::new(Mw4Spot::new(spot_config(board, RANGES, "50", "")).unwrap());
    let mut solver = Mw4Solver::new(spot.clone(), storage);
    solver.algo = algo;
    let before = solver.progress();
    assert!(before.exploit_pct_pot > 0.5);
    assert!((before.evs.iter().sum::<f64>()).abs() < 1e-5);
    let pr = solver.run(
        &RunOptions {
            max_iterations: 200,
            check_every: 10,
            target_exploit_pct: 0.499,
        },
        &AtomicBool::new(false),
        |p| {
            eprintln!(
                "{board} {} {:.6}% {:.3}s",
                p.iteration, p.exploit_pct_pot, p.elapsed_secs
            )
        },
    );
    assert!(pr.exploit_pct_pot < 0.5, "{pr:?}");
    assert!(pr.evs.iter().sum::<f64>().abs() < 1e-4);
}

#[test]
fn river_dcfr_f32_converges() {
    convergence("Ks9d4c2h8d", Storage::F32, Algorithm::Dcfr);
}

#[test]
fn turn_pcfr_compressed_converges() {
    convergence("Ks9d4c2h", Storage::Compressed, Algorithm::PcfrPlus);
}

use crate::{query::HandEdit, tree::Action, LockMode, PathStep};

fn actions(indices: &[usize]) -> Vec<PathStep> {
    indices
        .iter()
        .map(|&index| PathStep::Action { index })
        .collect()
}

fn follow(spot: &Mw4Spot, indices: &[usize]) -> usize {
    indices
        .iter()
        .fold(0, |idx, &a| spot.tree.nodes[idx].actions[a].1)
}

#[test]
fn four_levels_uncalled_excess_capped_and_uncapped_rake() {
    // First player bets 10, two short calls to 6 and 3, deep stack folds.
    // 20 + 9 for all three left and 6 for two of them are contested, the
    // fourth layer of 4 is returned.
    for cap in [0.0, 1.25] {
        let mut cfg = spot_config("2c4d7h9sJc", ["AhAd", "KsKh", "QcQd", "TcTh"], "50", "");
        cfg.tree.stacks = [20.0, 6.0, 3.0, 23.0];
        cfg.tree.rake_pct = 0.1;
        cfg.tree.rake_cap = cap;
        assert_eq!(cfg.tree.rake(35.0, 0), 0.0);
        assert_eq!(cfg.tree.rake(35.0, 3), if cap == 0.0 { 3.5 } else { cap });
        let s = Mw4Spot::new(cfg).unwrap();
        let idx = follow(&s, &[1, 1, 1, 0]);
        assert_eq!(s.tree.nodes[idx].put, [15.0, 11.0, 8.0, 5.0]);
        let table = s.payoffs.tables[idx].as_ref().unwrap();
        let contenders: Vec<_> = table.pots.iter().map(|pot| pot.eligible).collect();
        assert_eq!(contenders, [0b0111, 0b0011]);
        assert_eq!(table.base[0], -11.0);
        let mut v = [0.0];
        eval::terminal_cfv(&s, idx, 0, 0, s.reach(), &mut v).unwrap();
        let drop = if cap == 0.0 { 3.5 } else { cap };
        assert!((v[0] - (24.0 - drop)).abs() < 1e-10);
        verify(&s, &[], idx, 3);
    }
    // A preflop terminal cannot incur any rake in this postflop module.
    assert!(Mw4Spot::new(spot_config("2c4d", RANGES, "", "")).is_err());
}

#[test]
fn short_shoves_only_reopen_after_a_full_increment() {
    let mut cfg = spot_config("Ks9d4c2h8d", RANGES, "50", "2x");
    cfg.tree.stacks = [50.0, 14.0, 50.0, 50.0];
    let s = Mw4Spot::new(cfg.clone()).unwrap();
    let closed = &s.tree.nodes[follow(&s, &[1, 2, 1, 1])];
    assert_eq!(closed.kind, Kind::Action(0));
    assert_eq!(closed.actions.len(), 2);
    assert_eq!(closed.actions[1].0, Action::Call(14.0));
    let after_short = &s.tree.nodes[follow(&s, &[1, 2])];
    assert_eq!(after_short.actions[2].0, Action::Raise(28.0));
    cfg.tree.stacks[2] = 20.0;
    cfg.tree.max_raises = 3;
    let s = Mw4Spot::new(cfg).unwrap();
    let reopened = &s.tree.nodes[follow(&s, &[1, 2, 2, 1])];
    assert_eq!(reopened.kind, Kind::Action(0));
    assert_eq!(reopened.actions[2].0, Action::Raise(40.0));
}

#[test]
fn pko_split_bounty_and_simultaneous_bust_order() {
    let mut cfg = spot_config("2c4d7h9sJc", ["AhAd", "AsAc", "QcQd", "TcTh"], "a", "");
    cfg.tree.stacks = [10.0; 4];
    cfg.tree.icm = Some(PostflopIcm {
        before_hand: None,
        payouts: vec![100.0, 60.0, 30.0, 10.0],
        behind: None,
        others: vec![],
        field_groups: vec![],
        bounties: Some(Bounties {
            start: 2.0,
            seats: vec![2.0, 6.0, 12.0, 16.0],
            elsewhere: 0.0,
            paid: 0.5,
        }),
    });
    let outcome = |s: &Mw4Spot| {
        let idx = follow(s, &[0, 1, 1, 1, 1]);
        assert_eq!(s.tree.nodes[idx].put, s.config.tree.stacks.map(|x| x + 5.0));
        std::array::from_fn::<_, NP, _>(|p| {
            let mut out = [0.0];
            eval::terminal_cfv(s, idx, 0, p, s.reach(), &mut out).unwrap();
            out[0] / s.prize_scale() + s.start_equity()[p]
        })
    };
    let s = Mw4Spot::new(cfg.clone()).unwrap();
    // Two winners get 80 in prizes, 7 each in bounty cash, 11 remaining.
    // The other two started level and split 3rd and 4th place.
    for (x, y) in outcome(&s).into_iter().zip([98.0, 98.0, 20.0, 20.0]) {
        assert!((x - y).abs() < 1e-9);
    }
    cfg.ranges = ["ThTd", "KsKh", "QcQd", "AhAd"].map(String::from);
    cfg.tree.stacks = [5.0, 10.0, 10.0, 10.0];
    let s = Mw4Spot::new(cfg).unwrap();
    // The shorter bust is fourth. The two deeper busts split second and third.
    for (x, y) in outcome(&s).into_iter().zip([10.0, 45.0, 45.0, 136.0]) {
        assert!((x - y).abs() < 1e-9);
    }
}

#[test]
fn side_pot_bounty_goes_to_the_winner_of_the_last_contested_layer() {
    let mut cfg = spot_config("2c4d7h9sJc", ["AhAd", "KsKh", "QcQd", "TcTh"], "a", "");
    cfg.tree.stacks = [4.0, 8.0, 12.0, 12.0];
    cfg.tree.icm = Some(tournament());
    let s = Mw4Spot::new(cfg).unwrap();
    let idx = follow(&s, &[0, 0, 1, 1, 1, 1]);
    let reference = vec![9.0, 13.0, 17.0, 17.0];
    let pricer = IcmPricer::new(s.config.tree.icm.as_ref().unwrap(), reference);
    let expected = pricer.value(&[36.0, 12.0, 8.0, 0.0], |q| if q == 3 { 1 << 2 } else { 0 });
    for (p, want) in expected.iter().enumerate() {
        let mut v = [0.0];
        eval::terminal_cfv(&s, idx, 0, p, s.reach(), &mut v).unwrap();
        assert!((v[0] - want).abs() < 1e-9);
    }
}

#[test]
fn exact_weight_group_dead_cards_and_impossible_ranges() {
    let mut cfg = spot_config(
        "AsKsQsJs",
        ["AcKc:0.5,AdKd:0.5000001,AhKh:0.5", "QQ", "TT", "66"],
        "",
        "",
    );
    let s = Mw4Spot::new(cfg.clone()).unwrap();
    assert_eq!(s.symmetry_count(), 2);
    cfg.dead = "2c".into();
    let s = Mw4Spot::new(cfg.clone()).unwrap();
    assert_eq!(s.symmetry_count(), 1);
    assert!(s.board_id(&parse_cards("2c").unwrap()).is_err());
    cfg.dead = "Ks".into();
    assert!(Mw4Spot::new(cfg).is_err());
    assert!(Mw4Spot::new(spot_config("2c4d7h9sJc", ["AA"; NP], "", "")).is_err());
    assert!(Mw4Spot::new_with_limit(spot_config("AsKsQs", RANGES, "a", ""), Some(1000)).is_err());
}

fn symmetrical_turn() -> Arc<Mw4Spot> {
    Arc::new(
        Mw4Spot::new(spot_config(
            "Ks9s4s2s",
            ["AA,76s", "QQ,JTs", "JJ,87s", "TT,65s"],
            "a",
            "",
        ))
        .unwrap(),
    )
}

#[test]
fn suit_folding_matches_full_turn_and_materializes_pcfr_predictions() {
    let spot = symmetrical_turn();
    assert_eq!(spot.symmetry_count(), 6);
    let mut iso = Mw4Solver::new(spot.clone(), Storage::Compressed);
    let mut full = Mw4Solver::new(spot.clone(), Storage::Compressed);
    full.set_use_isomorphism(false).unwrap();
    iso.algo = Algorithm::PcfrPlus;
    full.algo = iso.algo;
    for _ in 0..3 {
        iso.iterate();
        full.iterate();
    }
    let a = iso.progress();
    let b = full.progress();
    for p in 0..NP {
        assert!((a.evs[p] - b.evs[p]).abs() < 5e-4, "{a:?} {b:?}");
        assert!((a.gaps[p] - b.gaps[p]).abs() < 5e-4, "{a:?} {b:?}");
    }
    let mut path = actions(&[0, 0, 0, 0]);
    path.push(PathStep::Card { card: "6h".into() });
    let prior = iso.node_view(&path).unwrap();
    assert_eq!(prior.board.last().unwrap(), "6h");
    let blocked = prior.players[0]
        .hands
        .iter()
        .find(|h| h.combo == "7h6h")
        .unwrap();
    assert_eq!((blocked.valid, blocked.reach, blocked.ev), (0.0, 0.0, None));
    iso.ensure_symmetric();
    iso.set_use_isomorphism(false).unwrap();
    let after = iso.node_view(&path).unwrap();
    assert_eq!(
        serde_json::to_value(&prior.players).unwrap(),
        serde_json::to_value(&after.players).unwrap()
    );
    iso.iterate();
    full.iterate();
    assert!((iso.progress().exploit_pct_pot - full.progress().exploit_pct_pot).abs() < 0.005);
}

#[test]
fn node_and_exploit_views_condition_on_reach_and_blockers() {
    let spot = Arc::new(Mw4Spot::new(spot_config("Ks9d4c2h8d", RANGES, "40 80", "")).unwrap());
    let mut s = Mw4Solver::new(spot.clone(), Storage::F32);
    for _ in 0..5 {
        s.iterate();
    }
    let root = s.node_view(&[]).unwrap();
    let (ev, gaps) = s.exploitability();
    let mut total_eq = 0.0;
    for p in 0..NP {
        let v = s.exploit_view(&[], p).unwrap();
        let mut sum = 0.0;
        for h in &root.players[p].hands {
            let w = h.reach as f64 * h.valid as f64 / spot.root_mass();
            total_eq += w * h.eq.unwrap_or_default() as f64;
            sum += w * h.ev.unwrap_or_default() as f64;
        }
        assert!((sum - ev[p] - 5.0).abs() < 2e-6);
        assert!((v.avg_cur_ev.unwrap() as f64 - sum).abs() < 2e-6);
        assert!((v.avg_gain.unwrap() as f64 - gaps[p]).abs() < 2e-6);
    }
    assert!((total_eq - 1.0).abs() < 1e-6);
    assert!(s.node_view(&actions(&[55])).is_err());
    assert!(s.exploit_view(&[], 4).is_err());
}

#[test]
fn locks_bind_best_response_and_can_break_symmetry_locally() {
    let mut s = Mw4Solver::new(symmetrical_turn(), Storage::Compressed);
    s.iterate();
    let mut path = actions(&[0, 0, 0, 0]);
    path.push(PathStep::Card { card: "6h".into() });
    let mut twin = actions(&[0, 0, 0, 0]);
    twin.push(PathStep::Card { card: "6d".into() });
    let hands = |combo: &str| LockMode::Hands {
        edits: vec![HandEdit {
            combo: combo.into(),
            freqs: vec![0.0, 1.0],
        }],
    };
    assert!(s.lock_node(&path, hands("7h6h")).is_err());
    assert!(s.uses_isomorphism());
    s.lock_node(&path, hands("7c6c")).unwrap();
    assert!(!s.uses_isomorphism());
    assert!(!s.node_view(&twin).unwrap().locked);
    let hand = s
        .exploit_view(&path, 0)
        .unwrap()
        .hands
        .into_iter()
        .find(|h| h.combo == "7c6c")
        .unwrap();
    assert_eq!(hand.br_strategy, Some(vec![0.0, 1.0]));
    assert_eq!(hand.gain, Some(0.0));
    assert!(s.unlock_node(&path).unwrap());
    s.lock_node(&[], LockMode::Freeze).unwrap();
    let before = s.average(0, 0).to_vec();
    s.iterate();
    assert_eq!(before, s.average(0, 0).to_vec());
    assert!(s
        .lock_node(
            &[],
            LockMode::Range {
                freqs: vec![f32::NAN, 1.0]
            }
        )
        .is_err());
    assert!(s.unlock_node(&[]).unwrap());
    let mut s = Mw4Solver::new(symmetrical_turn(), Storage::F32);
    s.lock_node(
        &[],
        LockMode::Range {
            freqs: vec![1.0, 3.0],
        },
    )
    .unwrap();
    let view = s.node_view(&[]).unwrap();
    assert!(view.players[0]
        .hands
        .iter()
        .all(|h| (h.strategy.as_ref().unwrap()[1] - 0.75).abs() < 1e-6));
}

// A second oracle for the whole game. It carries a list of concrete
// private deals, not factorized ranges. Maximize only after summing all
// opponent deals for a single hero hand at one public information set.
#[derive(Clone, Copy)]
struct Deal {
    idx: [usize; NP],
    mask: u64,
    weight: f64,
}

fn direct(s: &Mw4Solver, idx: usize, board: usize, p: usize, deals: &[Deal]) -> [f64; 2] {
    if deals.is_empty() {
        return [0.0; 2];
    }
    let spot = s.spot();
    let node = &spot.tree.nodes[idx];
    let b = &spot.boards[board];
    let mut total = [0.0; 2];
    match node.kind {
        Kind::Showdown | Kind::Fold => {
            for d in deals {
                let rank = std::array::from_fn(|i| {
                    let h = &spot.hands[i][d.idx[i]];
                    evaluate7(&[spot.board.as_slice(), &b.dealt, &[h.c1, h.c2]].concat())
                });
                let value = oracle_pay(&spot.config.tree, node, rank)[p];
                total[0] += value * d.weight;
            }
            total[1] = total[0];
        }
        Kind::Chance(child) => {
            for d in &b.next {
                let sub: Vec<_> = deals
                    .iter()
                    .copied()
                    .filter(|x| x.mask & card_mask(d.card) == 0)
                    .collect();
                let val = direct(s, child, d.board, p, &sub);
                for i in 0..2 {
                    total[i] += val[i];
                }
            }
            let n = 52
                - spot.board.len()
                - b.dealt.len()
                - 8
                - parse_cards(&spot.config.dead).unwrap().len();
            total = total.map(|v| v / n as f64);
        }
        Kind::Action(actor) => {
            let sigma = s.average(idx, board);
            let nh = spot.hands[actor].len();
            let free = actor == p && !s.locks.contains_key(&s.lock_id(idx, board));
            if free {
                total[1] = f64::NEG_INFINITY;
            }
            for (a, &(_, child)) in node.actions.iter().enumerate() {
                let prob = |d: &Deal| sigma[a * nh + d.idx[actor]] as f64;
                let branch: Vec<_> = deals
                    .iter()
                    .map(|d| Deal {
                        weight: d.weight * prob(d),
                        ..*d
                    })
                    .collect();
                if free {
                    let value = direct(s, child, board, p, deals);
                    total[0] += value[0] * prob(&deals[0]);
                    total[1] = total[1].max(value[1]);
                } else {
                    let value = direct(s, child, board, p, &branch);
                    for i in 0..2 {
                        total[i] += value[i];
                    }
                }
            }
        }
    }
    total
}

fn verify_game(s: &Mw4Solver) {
    let spot = s.spot();
    let mut deals = vec![Deal {
        idx: [0; NP],
        weight: 1.0,
        mask: 0,
    }];
    for p in 0..NP {
        let mut next = vec![];
        for d in &deals {
            for (j, h) in spot.hands[p].iter().enumerate() {
                if d.mask & h.mask != 0 {
                    continue;
                }
                let mut deal = *d;
                deal.idx[p] = j;
                deal.mask |= h.mask;
                deal.weight *= h.weight as f64;
                next.push(deal);
            }
        }
        deals = next;
    }
    let mass = deals.iter().map(|d| d.weight).sum::<f64>();
    assert!(mass > 0.0 && (mass - spot.root_mass()).abs() < 1e-10);
    let (ev, gaps) = s.exploitability();
    for p in 0..NP {
        let mut sums = [0.0; 2];
        for i in 0..spot.hands[p].len() {
            let hs: Vec<_> = deals.iter().copied().filter(|d| d.idx[p] == i).collect();
            let v = direct(s, 0, 0, p, &hs);
            for k in 0..2 {
                sums[k] += v[k] / mass;
            }
        }
        assert!(
            (ev[p] - sums[0]).abs() < 2e-5,
            "seat {p} EV {:?} != {sums:?}",
            ev[p]
        );
        assert!(
            (gaps[p] - (sums[1] - sums[0])).abs() < 2e-5,
            "seat {p} gap {:?} != {sums:?}",
            gaps[p]
        );
    }
}

#[test]
fn nashconv_matches_explicit_deals_with_folded_blockers_and_locks() {
    for prizes in [false, true] {
        let ranges = ["AdAc,6s5s:0.31", "KcKh,QcJc", "5c6c,AdQc:0.67", "AsAh,QdJs"];
        let mut cfg = spot_config(
            if prizes { "Ks9d4c2h8d" } else { "Ks9d4c2h" },
            ranges,
            "a",
            "",
        );
        cfg.dead = "7h3c".into();
        if prizes {
            cfg.tree.icm = Some(tournament());
            cfg.tree.stacks = [6.0, 9.0, 11.0, 11.0];
        } else {
            cfg.tree.rake_pct = 0.07;
            cfg.tree.rake_cap = 1.5;
        }
        let mut s = Mw4Solver::new(Arc::new(Mw4Spot::new(cfg).unwrap()), Storage::F32);
        s.iterate();
        s.iterate();
        s.lock_node(
            &actions(&[1]),
            LockMode::Hands {
                edits: vec![HandEdit {
                    combo: "KcKh".into(),
                    freqs: vec![0.4, 0.6],
                }],
            },
        )
        .unwrap();
        verify_game(&s);
    }
}

#[test]
fn flop_all_ordered_runouts_have_the_right_conditional_probability() {
    let mut cfg = spot_config("Ks9s4s", ["AhAd", "KcKh", "8d8h", "5d6d"], "", "");
    cfg.dead = "7s3d".into();
    let s = Mw4Solver::new(Arc::new(Mw4Spot::new(cfg).unwrap()), Storage::F32);
    verify_game(&s);
    let root = s.node_view(&[]).unwrap();
    let sum: f32 = root.players.iter().map(|p| p.hands[0].eq.unwrap()).sum();
    assert!((sum - 1.0).abs() < 1e-6);
}

#[test]
fn all_weak_orders_for_nested_pots() {
    // Board quads and one suit per seat. Any combination of the four
    // kickers is legal, even four identical ranks.
    let mut cfg = spot_config(
        "2c2d2h2s3c",
        [
            "Ac4c,Kc4c,Qc4c,Jc4c",
            "Ad4d,Kd4d,Qd4d,Jd4d",
            "Ah4h,Kh4h,Qh4h,Jh4h",
            "As4s,Ks4s,Qs4s,Js4s",
        ],
        "a",
        "",
    );
    cfg.tree.stacks = [3.0, 6.0, 9.0, 9.0];
    cfg.tree.icm = Some(tournament());
    let s = Mw4Spot::new(cfg).unwrap();
    let idx = follow(&s, &[0, 0, 1, 1, 1, 1]);
    let node = &s.tree.nodes[idx];
    assert_eq!(node.put, [8.0, 11.0, 14.0, 14.0]);
    let mut count = 0;
    for code in 0..=u8::MAX {
        let rank: [u32; NP] = std::array::from_fn(|i| ((code >> (2 * i)) & 3) as u32 + 1);
        let max = *rank.iter().max().unwrap();
        if (1..=max).any(|x| !rank.contains(&x)) {
            continue;
        }
        count += 1;
        let mut reach = [[0f64; 4]; 4];
        for i in 0..NP {
            reach[i][rank[i] as usize - 1] = 1.0;
        }
        let expected = oracle_pay(&s.config.tree, node, rank);
        for (p, want) in expected.iter().enumerate() {
            let mut out = [0.0; 4];
            eval::terminal_cfv(&s, idx, 0, p, reach.each_ref().map(|r| &r[..]), &mut out).unwrap();
            assert!(
                (out[rank[p] as usize - 1] - want).abs() < 1e-9,
                "order {rank:?}, seat {p}"
            );
        }
    }
    assert_eq!(count, 75);
}

#[test]
fn ordered_suit_twins_across_two_streets() {
    // Limit branching to one bettor on the river. Both future cards move
    // under the root group, only the second under a turn stabilizer.
    let mut cfg = spot_config("Ks9s4s", ["AA", "QQ", "65s", "JJ"], "", "");
    cfg.tree.sizing[0][2].bet = parse_sizes("a").unwrap();
    let spot = Arc::new(Mw4Spot::new(cfg).unwrap());
    assert_eq!(spot.symmetry_count(), 6);
    let mut iso = Mw4Solver::new(spot.clone(), Storage::F32);
    let mut full = Mw4Solver::new(spot.clone(), Storage::F32);
    full.set_use_isomorphism(false).unwrap();
    for _ in 0..2 {
        iso.iterate();
        full.iterate();
    }
    let a = iso.progress();
    let b = full.progress();
    for p in 0..NP {
        assert!((a.evs[p] - b.evs[p]).abs() < 2e-6);
        assert!((a.gaps[p] - b.gaps[p]).abs() < 2e-6);
    }
    let mut path = vec![];
    for card in ["6h", "Qd"] {
        path.extend(actions(&[0; 4]));
        path.push(PathStep::Card { card: card.into() });
    }
    let id = spot.board_id(&parse_cards("6hQd").unwrap()).unwrap();
    let other = spot.board_id(&parse_cards("Qd6h").unwrap()).unwrap();
    assert_ne!(spot.boards[id].canonical.0, id);
    assert_ne!(spot.boards[id].ordinal, spot.boards[other].ordinal);
    assert!(Arc::ptr_eq(
        &spot.boards[id].hands,
        &spot.boards[other].hands
    ));
    let before = iso.node_view(&path).unwrap();
    iso.set_use_isomorphism(false).unwrap();
    let after = iso.node_view(&path).unwrap();
    assert_eq!(
        serde_json::to_value(before).unwrap(),
        serde_json::to_value(after).unwrap()
    );
}

#[test]
fn all_in_threshold_and_effective_caps_deduplicate_sizes() {
    let mut cfg = spot_config("Ks9d4c2h8d", RANGES, "40 50 51 98 a", "");
    cfg.tree.stacks = [12.0, 40.0, 20.0, 5.0];
    cfg.tree.add_allin = true;
    let spot = Mw4Spot::new(cfg).unwrap();
    let menu = |path| {
        spot.tree.nodes[follow(&spot, path)]
            .actions
            .iter()
            .map(|x| x.0)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        menu(&[]),
        [
            Action::Check,
            Action::Bet(8.0),
            Action::Bet(10.0),
            Action::Bet(12.0)
        ]
    );
    assert_eq!(menu(&[0]).last(), Some(&Action::Bet(20.0)));
    assert_eq!(menu(&[0, 0, 0]), [Action::Check, Action::Bet(5.0)]);
}

#[test]
fn checkpoints_resume_bit_for_bit_and_check_budgets() {
    for (storage, algo) in [
        (Storage::F32, Algorithm::Dcfr),
        (Storage::Compressed, Algorithm::PcfrPlus),
    ] {
        let mut original = Mw4Solver::new(symmetrical_turn(), storage);
        original.algo = algo;
        original.iterate();
        original.iterate();
        if storage == Storage::F32 {
            original
                .lock_node(
                    &actions(&[1]),
                    LockMode::Range {
                        freqs: vec![0.31, 0.69],
                    },
                )
                .unwrap();
        }
        let mut saved = vec![];
        original.save(&mut saved).unwrap();
        assert!(saved.starts_with(b"GTO4PF01"));
        let limit = original.arena_bytes();
        let load = |bytes: &[u8]| Mw4Solver::load(bytes, 10_000_000, limit);
        // A three-player save with locks must never be treated as ours.
        let mut three = saved.clone();
        three[..7].copy_from_slice(b"GTOMW4\n");
        assert!(load(&three).is_err());
        assert!(Mw4Solver::load(saved.as_slice(), 5, limit).is_err());
        assert!(Mw4Solver::load(saved.as_slice(), 10_000_000, limit - 1).is_err());
        assert!(load(&saved[..saved.len() - 1]).is_err());
        let mut restored = load(&saved).unwrap();
        assert_eq!(restored.iteration(), 2);
        assert_eq!(restored.storage(), storage);
        assert_eq!(restored.algo, algo);
        assert_eq!(restored.exploitability(), original.exploitability());
        original.iterate();
        restored.iterate();
        let mut a = vec![];
        let mut b = vec![];
        original.save(&mut a).unwrap();
        restored.save(&mut b).unwrap();
        assert!(a == b, "the next iteration diverged");
        let last = saved.len() - 4;
        saved[last..].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(load(&saved).is_err());
        saved[0] = 0;
        assert!(load(&saved).is_err());
    }
}

#[test]
fn broad_overlapping_ranges_across_two_side_pots_and_folds() {
    // At least 36 nonzero hands after the reach perturbation in verify():
    // exercise the incident-card algorithm as well as the small-range path.
    let mut cfg = spot_config("Ks9d4c2h8d", ["TT+,AKs,AQs,KQs,76s,65s"; 4], "a", "");
    cfg.tree.stacks = [3., 6., 9., 9.];
    cfg.tree.rake_pct = 0.05;
    cfg.tree.rake_cap = 2.;
    let s = Mw4Spot::new(cfg.clone()).unwrap();
    assert!(s.hands.iter().all(|v| v.len() >= 40));
    let mut max = 0.0f64;
    for (seed, line) in [
        [0, 0, 1, 1, 1, 1],
        [0, 0, 1, 1, 0, 1],
        [0, 0, 1, 1, 0, 0],
        [0, 0, 1, 0, 0, 0],
    ]
    .iter()
    .enumerate()
    {
        let idx = follow(&s, line);
        assert_eq!(s.tree.nodes[idx].live.count_ones() as usize, 4 - seed);
        max = max.max(verify(&s, &[], idx, seed));
    }
    cfg.tree.rake_pct = 0.0;
    cfg.tree.icm = Some(tournament());
    let pko = Mw4Spot::new(cfg).unwrap();
    for (i, line) in [[0, 0, 1, 1, 1, 1], [0, 0, 1, 1, 0, 1], [0, 0, 1, 1, 0, 0]]
        .iter()
        .enumerate()
    {
        max = max.max(verify(&pko, &[], follow(&pko, line), i + 4));
    }
    eprintln!(
        "broad H={} max absolute CFV error {max:e}",
        s.hands[0].len()
    );
}

#[test]
fn same_heads_up_showdown_opposite_result_when_the_folded_card_changes() {
    // The price of incorrectly dropping a folded range is visible even
    // when the remaining two players and all their actions are identical.
    for (folded, expected) in [("Qs6c", -17.0), ("Js6c", 27.0)] {
        let cfg = spot_config("2c4d7h9sJc", ["AhAd", "QsQh,JsJd", folded, "5d3d"], "a", "");
        let s = Mw4Spot::new(cfg).unwrap();
        let idx = follow(&s, &[1, 1, 0, 0]);
        assert_eq!(s.tree.nodes[idx].live, 0b0011);
        assert_eq!(s.root_mass(), 1.0);
        let mut cfv = [0.0];
        eval::terminal_cfv(&s, idx, 0, 0, s.reach(), &mut cfv).unwrap();
        assert_eq!(cfv[0], expected);
    }
}

#[test]
fn stopped_run_reports_the_last_completed_iteration() {
    let spot = Arc::new(Mw4Spot::new(spot_config("Ks9d4c2h8d", RANGES, "50", "")).unwrap());
    let mut s = Mw4Solver::new(spot, Storage::F32);
    let opts = RunOptions {
        max_iterations: 30,
        check_every: 3,
        target_exploit_pct: 0.0,
    };
    let stop = AtomicBool::new(false);
    let mut iterations = vec![];
    let last = s.run(&opts, &stop, |p| {
        iterations.push(p.iteration);
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    assert_eq!(iterations, [3]);
    assert_eq!(last.iteration, 3);
    let already_stopped = s.run(&opts, &stop, |p| iterations.push(p.iteration));
    assert_eq!(iterations, [3, 3]);
    assert_eq!(last.gaps, already_stopped.gaps);
    assert_eq!(last.evs, already_stopped.evs);
}

/// Says "leave" from the `n`th time it is asked on.
fn after(n: usize) -> impl Fn() -> bool + Sync {
    let asked = std::sync::atomic::AtomicUsize::new(0);
    move || asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= n
}

/// Behind an opponent who never comes a decision can have only a fold and an all-in
/// before it. No card is dealt there on which somebody acts, so it has to ask by itself
/// whether to stop. The lines of the first street are walked side by side: it was learned
/// when no other line had an answer yet.
#[test]
fn a_stop_from_before_the_round_changes_nothing() {
    let mut cfg = spot_config("Ks9d4c2h", RANGES, "a", "");
    cfg.tree.stacks = [12., 18., 32., 32.];
    cfg.tree.icm = Some(tournament());
    let mut s = Mw4Solver::new(Arc::new(Mw4Spot::new(cfg).unwrap()), Storage::F32);
    // After a check the second seat always checks too: its all-in never comes.
    let freqs = vec![1., 0.];
    let lock = crate::LockMode::Range { freqs };
    s.lock_node(&[PathStep::Action { index: 0 }], lock).unwrap();
    for _ in 0..3 {
        s.iterate();
    }
    let mut saved = [vec![], vec![]];
    s.save(&mut saved[0]).unwrap();
    // Whoever asks first waits for the answer, and the others go on.
    assert!(!s.iterate_until(&|| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        true
    }));
    s.save(&mut saved[1]).unwrap();
    assert!(saved[0] == saved[1]);
}

#[test]
fn a_long_round_can_be_left_and_taken_up_again() {
    let bytes = |s: &mut Mw4Solver| {
        s.ensure_symmetric();
        let mut out = vec![];
        s.save(&mut out).unwrap();
        out
    };
    for (storage, algo) in [
        (Storage::F32, Algorithm::Dcfr),
        (Storage::Compressed, Algorithm::PcfrPlus),
    ] {
        let spot = Arc::new(Mw4Spot::new(spot_config("Ks9d4c2h", RANGES, "50", "")).unwrap());
        let mut s = Mw4Solver::new(spot.clone(), storage);
        s.algo = algo;
        let mut fresh = Mw4Solver::new(spot.clone(), storage);
        fresh.algo = algo;
        let untouched = bytes(&mut fresh);

        // left in the first round: the spot is as it was built
        for n in [0, 1, 40, 300] {
            assert!(!s.iterate_until(&after(n)));
            assert_eq!(s.iteration(), 0);
            assert!(bytes(&mut s) == untouched, "left after {n} cards");
        }

        // never asked to leave: the same round as ever
        while s.iteration() < 6 {
            assert!(s.iterate_until(&|| false));
            fresh.iterate();
        }
        assert!(bytes(&mut s) == bytes(&mut fresh));

        // an accuracy check that is left changes nothing
        assert!(s.progress_until(&after(30)).is_none());
        assert!(bytes(&mut s) == bytes(&mut fresh));

        // nor does a look at a decision, and a finished one is the usual one
        let root: &[PathStep] = &[];
        assert!(s.node_view_until(root, &after(30)).unwrap().is_none());
        assert!(s.exploit_view_until(root, 1, &after(30)).unwrap().is_none());
        assert_eq!(
            serde_json::to_string(&s.node_view_until(root, &|| false).unwrap()).unwrap(),
            serde_json::to_string(&fresh.node_view(root).unwrap()).unwrap()
        );
        assert!(bytes(&mut s) == bytes(&mut fresh));

        // left later on: what it knew is not spoiled, and it still converges
        let before = s.progress();
        for n in [10, 200, 700] {
            assert!(!s.iterate_until(&after(n)));
            assert_eq!(s.iteration(), 6);
        }
        assert!(s.progress().exploit_pct_pot < 2.0 * before.exploit_pct_pot);
        while s.iteration() < 60 {
            s.iterate();
            fresh.iterate();
        }
        // which branches were left depends on the threads, so only roughly:
        // it was 36 to 50 times closer in 30 runs, untouched 49
        let (left, whole) = (s.progress(), fresh.progress());
        assert!(left.exploit_pct_pot < before.exploit_pct_pot / 20.0);
        for (a, b) in left.evs.iter().zip(whole.evs) {
            assert!((a - b).abs() < 0.05, "{a} {b}");
        }
        let back = Mw4Solver::load(&bytes(&mut s)[..], 1_000_000, 1 << 30).unwrap();
        assert_eq!(back.progress().gaps, left.gaps);
    }

    // a river has no cards to come and always finishes its round
    let spot = Arc::new(Mw4Spot::new(spot_config("Ks9d4c2h8d", RANGES, "50", "")).unwrap());
    let mut s = Mw4Solver::new(spot, Storage::F32);
    assert!(s.iterate_until(&|| true));
    assert!(s.progress_until(&|| true).is_some());
}

#[test]
fn exact_two_three_and_four_way_split_of_a_raked_pot() {
    // All players use the board quads. Distinct aces tie for best kicker.
    for winners in 2..=4 {
        let mut hands = ["Ac4c", "Ad4d", "Ah4h", "As4s"];
        hands[winners..].copy_from_slice(&["Kc4c", "Kd4d", "Kh4h", "Ks4s"][winners..]);
        let mut cfg = spot_config("2c2d2h2s3c", hands, "", "");
        cfg.tree.rake_pct = 0.15;
        cfg.tree.rake_cap = 2.0;
        let s = Mw4Spot::new(cfg).unwrap();
        let idx = follow(&s, &[0; 4]);
        for p in 0..4 {
            let mut out = [0.0];
            eval::terminal_cfv(&s, idx, 0, p, s.reach(), &mut out).unwrap();
            let share = if p < winners {
                18.0 / winners as f64
            } else {
                0.0
            };
            assert!((out[0] + 5.0 - share).abs() < 1e-12);
        }
        verify(&s, &[], idx, winners);
    }
}

#[test]
fn subnormal_opponent_reach_preserves_half_pot_on_quads() {
    let cfg = spot_config("2c2d2h2s3c", ["Ac4c", "Kd4d", "Ad5d,As5s", "Qh5h"], "", "");
    let spot = Mw4Spot::new(cfg).unwrap();
    let tiny = [f64::from_bits(1); 2];
    let mut reach = spot.reach();
    reach[2] = &tiny;
    let mass = eval::compatible_mass(&spot, 0, 0, reach).unwrap()[0];
    assert_eq!(mass, f64::from_bits(2));
    let mut cfv = [0.];
    eval::terminal_cfv(&spot, follow(&spot, &[0; NP]), 0, 0, reach, &mut cfv).unwrap();
    assert_eq!(cfv[0] / mass, 5.);
}

fn closed_form_river() -> Mw4SpotConfig {
    let mut cfg = spot_config(
        "2c4d7h9sJc",
        ["AhAd:0.375", "KsKh:0.5", "QcQd:0.25", "TcTd"],
        "",
        "",
    );
    cfg.tree.sizing[0][2].bet = parse_sizes("a").unwrap();
    cfg
}

#[test]
fn first_regrets_and_average_against_a_closed_form_river() {
    // Only AA can bet. It always wins, and three independently uniform
    // callers put 3 * 12/2 extra chips in when it jams. Its two action
    // returns are 20 and 38, its best-response gain is 9. The CFV includes
    // all three opponent weights (1/8), never AA's own weight (3/8).
    let spot = Arc::new(Mw4Spot::new(closed_form_river()).unwrap());
    for algo in [Algorithm::Dcfr, Algorithm::PcfrPlus] {
        let mut s = Mw4Solver::new(spot.clone(), Storage::F32);
        s.algo = algo;
        let (ev, gaps) = s.exploitability();
        assert_eq!((ev[0], gaps[0]), (24., 9.));
        assert_eq!(
            s.measure(0, 0, 0, spot.reach(), &Exit::when(&|| false)),
            [29. / 8., 38. / 8.]
        );
        s.iterate();
        let crate::store::Store::F32(r) = &s.regrets else {
            unreachable!()
        };
        // Stored regrets use chips per compatible root deal.
        assert_eq!(&r.as_slice()[..2], &[-9., 9.]);
        // Second round plays the jam. River DCFR and PCFR+ discount the
        // old average by 4/9, leaving check probability (2/9)/(13/9).
        s.iterate();
        let mix = s.average(0, 0);
        assert!((mix[0] - 2. / 13.).abs() < 1e-6);
        assert!((mix[1] - 11. / 13.).abs() < 1e-6);
    }
}

#[test]
fn training_and_range_locks_are_invariant_to_tiny_priors() {
    // Same unique deal, even when only a tiny unblocked tail survives.
    for ranges in [
        ["AhAd", "KsKh", "QcQd", "TcTd"],
        ["AhAd:1e-6", "KsKh:1e-6", "QcQd:1e-6", "TcTd:1e-6"],
        ["AhAd:1e-16", "KsKh:1e-16", "QcQd:1e-16", "TcTd:1e-16"],
        ["AhAd", "KsKh", "QcQd", "AhJh,TcTd:1e-22"],
    ] {
        let mut cfg = spot_config("2c4d7h9sJc", ranges, "", "");
        cfg.tree.sizing[0][2].bet = parse_sizes("a").unwrap();
        let spot = Arc::new(Mw4Spot::new(cfg).unwrap());
        for storage in [Storage::F32, Storage::Compressed] {
            for algo in [Algorithm::Dcfr, Algorithm::PcfrPlus] {
                let mut s = Mw4Solver::new(spot.clone(), storage);
                s.algo = algo;
                assert!((s.progress().exploit_pct_pot - 22.5).abs() < 1e-8);
                s.iterate();
                s.iterate();
                assert!((s.average(0, 0)[0] - 2. / 13.).abs() < 1e-5);
                for _ in 2..50 {
                    s.iterate();
                }
                assert!(s.progress().exploit_pct_pot < 0.01);
                s.lock_node(
                    &[],
                    LockMode::Range {
                        freqs: vec![1., 3.],
                    },
                )
                .unwrap();
                let v = s.node_view(&[]).unwrap();
                let h = &v.players[0].hands[0];
                assert!((h.strategy.as_ref().unwrap()[0] - 0.25).abs() < 1e-6);
                assert_eq!(h.eq, Some(1.));
                let mass = s.compatible_mass(&[], 0).unwrap()[0];
                assert!(mass > 0.0);
                assert!((mass * h.reach as f64 / spot.root_mass() - 1.).abs() < 1e-12);
                let jam = s.compatible_mass(&actions(&[1]), 1).unwrap()[0];
                assert!(
                    (jam * v.players[1].hands[0].reach as f64 / spot.root_mass() - 0.75).abs()
                        < 1e-6
                );
                assert!(s.compatible_mass(&[], NP).is_err());
            }
        }
    }
}

#[test]
fn no_phantom_valid_mass_and_no_cutoff_on_tiny_positive_reach() {
    // Every hand in the fourth range uses Ah, except a possible 1e-14
    // tail. For AhAc only that tail can survive. Count the other two
    // ranges directly in positive arithmetic as an independent control.
    let board = "Ks9d4c2h8d";
    let dead = parse_cards("Ks9d4c2h8dAh").unwrap();
    let forced = (0..52)
        .filter(|c| !dead.contains(c))
        .map(|c| format!("Ah{}:{}", card_to_string(c), 20 + (37 * c as u16) % 81))
        .collect::<Vec<_>>()
        .join(",");
    for common in [
        "AA,KK:0.37,QQ:0.79",
        "TT+:0.71,AKs:0.33,AQs,KQs:0.81,76s,65s:0.57",
    ] {
        for extra in ["", ",3s2s:1e-14"] {
            let fourth = format!("{forced}{extra}");
            let s = Mw4Spot::new(spot_config(
                board,
                [common, common, common, &fourth],
                "",
                "",
            ))
            .unwrap();
            let mask =
                card_mask(card_from_str("Ah").unwrap()) | card_mask(card_from_str("Ac").unwrap());
            let index = s.hands[0].iter().position(|h| h.mask == mask).unwrap();
            let mut pairs = 0.;
            for q in &s.hands[1] {
                for r in &s.hands[2] {
                    if mask & (q.mask | r.mask) == 0 && q.mask & r.mask == 0 {
                        pairs += q.weight as f64 * r.weight as f64;
                    }
                }
            }
            let mass = eval::compatible_mass(&s, 0, 0, s.reach()).unwrap()[index];
            if extra.is_empty() {
                assert_eq!(mass, 0.0);
                let root = Mw4Solver::new(Arc::new(s), Storage::F32)
                    .node_view(&[])
                    .unwrap();
                assert!(root.players[0].hands[index].ev.is_none());
            } else {
                let expected = pairs * 1e-14f32 as f64;
                assert!(
                    (mass / expected - 1.0).abs() < 1e-10,
                    "{mass:e} != {expected:e}"
                );
            }
        }
    }
}

#[test]
fn winner_take_all_with_an_outside_stack_reproduces_cash() {
    // All chip shares are linear in this prize game. This check compares
    // both ICM kernels with the chip solver, without calling the ICM oracle.
    let mut cfg = spot_config("Ks9d4c2h8d", RANGES, "a", "");
    cfg.tree.stacks = [3., 6., 9., 9.];
    let cash = Mw4Spot::new(cfg.clone()).unwrap();
    cfg.tree.icm = Some(PostflopIcm {
        payouts: vec![100.],
        others: vec![16.],
        bounties: None,
        ..tournament()
    });
    let prizes = Mw4Spot::new(cfg).unwrap();
    for (i, n) in cash.tree.nodes.iter().enumerate() {
        if !matches!(n.kind, Kind::Showdown | Kind::Fold) {
            continue;
        }
        for p in 0..NP {
            let mut a = vec![0.; cash.hands[p].len()];
            let mut b = a.clone();
            eval::terminal_cfv(&cash, i, 0, p, cash.reach(), &mut a).unwrap();
            eval::terminal_cfv(&prizes, i, 0, p, prizes.reach(), &mut b).unwrap();
            assert!(
                a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-8),
                "seat {p} {n:?}"
            );
        }
    }
}

#[test]
fn invalid_sizes_and_mixed_cash_tournament_inputs_are_rejected() {
    let base = spot_config("As9d4c2h8d", RANGES, "50", "2x");
    for bad in [0., f64::NAN, f64::INFINITY] {
        let mut cfg = base.clone();
        cfg.tree.stacks[2] = bad;
        assert!(Mw4Spot::new(cfg).is_err());
        let mut cfg = base.clone();
        cfg.tree.sizing[3][2].bet = vec![crate::BetSize::PotPct(bad)];
        assert!(Mw4Spot::new(cfg).is_err());
    }
    let mut cfg = base.clone();
    cfg.tree.sizing[0][2].bet = parse_sizes("2x").unwrap();
    assert!(Mw4Spot::new(cfg).is_err());
    let mut cfg = base;
    cfg.tree.icm = Some(tournament());
    cfg.tree.rake_pct = 0.01;
    assert!(Mw4Spot::new(cfg.clone()).is_err());
    cfg.tree.rake_pct = 0.;
    cfg.tree.icm.as_mut().unwrap().behind = Some(vec![100.; 4]);
    assert!(Mw4Spot::new(cfg).is_err());
}

#[test]
fn mutually_blocked_ranges_leave_only_a_tiny_tail() {
    // All the ordinary hands of two seats use Ah. The two small exceptions
    // are disjoint, and the KcKd seat does not block them. Blocking Ah at
    // hero would be the easier, single-range cancellation case.
    for ranges in [
        ["AsAd", "KcKd", "AhQc", "AhJc,3c3s:1e-22"],
        ["AsAd", "KcKd", "AhQc,5c5s:1e-22", "AhJc,3c3s:1e-22"],
    ] {
        let s = Mw4Spot::new(spot_config("Ks9d4c2h8d", ranges, "", "")).unwrap();
        let tiny = 1e-22f32 as f64;
        let expected = if ranges[2].contains(',') {
            2. * tiny + tiny * tiny
        } else {
            tiny
        };
        assert!((s.root_mass() / expected - 1.).abs() < 1e-12);
        for p in 0..NP {
            let valid = eval::compatible_mass(&s, 0, p, s.reach()).unwrap();
            let total: f64 = valid.iter().zip(s.reach()[p]).map(|(v, &w)| v * w).sum();
            assert!((total / expected - 1.).abs() < 1e-12, "seat {p}");
        }
    }
}

#[test]
fn fractional_chips_resume_without_repricing() {
    let mut cfg = spot_config("Ks9d4c2h8d", RANGES, "", "");
    cfg.tree.stacks = [632. / 7., 44. / 3., 14.66666666666667, 13.127891234567895];
    let mut icm = tournament();
    icm.payouts.truncate(2);
    icm.others = vec![633. / 7., 634. / 7.];
    cfg.tree.icm = Some(icm);
    let mut s = Mw4Solver::new(Arc::new(Mw4Spot::new(cfg).unwrap()), Storage::F32);
    let mut saved = vec![];
    s.save(&mut saved).unwrap();
    let t = Mw4Solver::load(saved.as_slice(), 100000, s.arena_bytes()).unwrap();
    let original = &s.spot.config.tree;
    let loaded = &t.spot.config.tree;
    assert_eq!(original.stacks, loaded.stacks);
    assert_eq!(original.icm, loaded.icm);
    assert_eq!(s.exploitability(), t.exploitability());
}

#[test]
fn all_in_flop_uses_each_unordered_pair_once_even_with_suit_twins() {
    // Clubs and hearts are interchangeable. The order of the public
    // cards still matters after a check-through, but never after a jam.
    let mut cfg = spot_config("Ks9s4s", ["AsAd", "KcKh", "8s8d", "5s6d"], "", "");
    cfg.dead = "7s3d".into();
    cfg.tree.stacks = [9., 6., 3., 9.];
    cfg.tree.sizing[0][0].bet = parse_sizes("a").unwrap();
    let spot = Arc::new(Mw4Spot::new(cfg).unwrap());
    assert_eq!(spot.symmetry_count(), 2);
    let (pairs, denom) = spot.deals(0, true);
    assert_eq!(pairs.len(), 47 * 46 / 2);
    assert_eq!(denom, (39 * 38 / 2) as f64);
    for d in pairs {
        let map = spot.group[d.perm].suits;
        let mask = spot.boards[d.board]
            .dealt
            .iter()
            .fold(0, |m, &c| m | card_mask(permute_card(c, &map)));
        assert_eq!(mask, spot.boards[pairs[d.rep].board].mask);
    }
    let mut s = Mw4Solver::new(spot, Storage::F32);
    s.iterate();
    verify_game(&s); // concrete deals, separate turn and river loops
    let folded = s.exploitability();
    s.set_use_isomorphism(false).unwrap();
    let expanded = s.exploitability();
    for p in 0..NP {
        assert!((folded.0[p] - expanded.0[p]).abs() < 1e-8);
        assert!((folded.1[p] - expanded.1[p]).abs() < 1e-8);
    }
}

#[test]
fn tiny_compatible_pko_weight_keeps_the_conditional_prize() {
    // All hands use the kicker on the quads board. The losing pair
    // table contains a full-weight hand blocked by hero and a tiny
    // unblocked one with the same rank relation to the other loser.
    let mut cfg = spot_config(
        "2c2d2h2s3c",
        ["QcQd:0.73", "KcKd:0.47", "Ah8c", "8c4d,5s6s:1e-22"],
        "a",
        "",
    );
    cfg.tree.stacks = [3., 6., 9., 9.];
    cfg.tree.icm = Some(tournament());
    let s = Mw4Spot::new(cfg).unwrap();
    let idx = follow(&s, &[0, 0, 1, 1, 1, 1]);
    let node = &s.tree.nodes[idx];
    for factor in [1., 1e-180] {
        let mut reach = s.reach();
        let tail: Vec<_> = reach[3]
            .iter()
            .map(|&w| if w < 1. { w * factor } else { w })
            .collect();
        reach[3] = &tail;
        let expected = brute(&s, node, &[], reach);
        for (p, hs) in expected.iter().enumerate() {
            let mass = eval::compatible_mass(&s, 0, p, reach).unwrap();
            let mut got = vec![0.; hs.len()];
            eval::terminal_cfv(&s, idx, 0, p, reach, &mut got).unwrap();
            for (i, &[w, value]) in hs.iter().enumerate() {
                if w > 0. {
                    assert!((got[i] / mass[i] - value / w).abs() < 1e-9, "seat {p}");
                } else {
                    assert_eq!(got[i], 0.);
                }
            }
        }
    }
}

#[test]
fn wta_three_winners_keep_the_tiny_compatible_hand() {
    let mut cfg = spot_config(
        "2c2d2h2s3c",
        ["Ac4c", "Ac5c,Kd4d:1e-22", "Ad5d", "Ah5h"],
        "",
        "",
    );
    cfg.tree.icm = Some(PostflopIcm {
        payouts: vec![100.],
        others: vec![],
        bounties: None,
        ..tournament()
    });
    let spot = Arc::new(Mw4Spot::new(cfg).unwrap());
    let terminal = follow(&spot, &[0; NP]);
    let mass = eval::compatible_mass(&spot, 0, 0, spot.reach()).unwrap()[0];
    assert_eq!(mass, f64::from(1e-22f32));
    let mut cfv = [0.];
    eval::terminal_cfv(&spot, terminal, 0, 0, spot.reach(), &mut cfv).unwrap();
    let expected = 20. / 3. - 5.;
    assert!((cfv[0] / mass - expected).abs() < 1e-12);
    let pr = Mw4Solver::new(spot, Storage::F32).progress();
    for (ev, want) in pr.evs.into_iter().zip([expected, -5., expected, expected]) {
        assert!((ev - want).abs() < 1e-12);
    }
}

#[test]
fn subnormal_aa_survives_half_probability_in_training_br_and_queries() {
    let make = |aa| {
        let mut cfg = spot_config("2c4d7h9sJc", [aa, "KsKh", "QcQd", "TcTd"], "", "");
        cfg.tree.sizing[0][2].bet = parse_sizes("a").unwrap();
        Mw4Solver::new(Arc::new(Mw4Spot::new(cfg).unwrap()), Storage::F32)
    };
    let mut s = make("AA:1e-45");
    let mut unit = make("AA");
    let pr = s.progress();
    assert_eq!(pr.evs, [24., -8., -8., -8.]);
    assert_eq!(pr.evs.iter().sum::<f64>(), 0.);
    assert_eq!(pr.exploit_pct_pot, 22.5);
    let jam = actions(&[1]);
    assert_eq!(
        s.compatible_mass(&jam, 1).unwrap(),
        [3. * f64::from(f32::from_bits(1))]
    );
    assert_eq!(s.exploit_view(&jam, 1).unwrap().avg_cur_ev, Some(-6.));
    // At the next decision the 12-chip bet already belongs to the pot.
    assert_eq!(s.exploit_view(&jam, 0).unwrap().avg_cur_ev, Some(50.));
    let root = s.node_view(&[]).unwrap();
    assert_eq!(root.players[0].hands[0].evs.as_ref().unwrap()[1], Some(38.));
    for _ in 0..3 {
        s.iterate();
        unit.iterate();
        assert_eq!(s.exploitability(), unit.exploitability());
    }
}

#[test]
fn public_evaluator_rejects_bad_inputs_before_writing() {
    let s = symmetrical_turn();
    let chance = follow(&s, &[0; NP]);
    let Kind::Chance(river) = s.tree.nodes[chance].kind else {
        panic!()
    };
    let terminal = (0..NP).fold(river, |i, _| s.tree.nodes[i].actions[0].1);
    let mut out = vec![42.; s.hands[0].len()];
    let reach = s.reach();
    for (board, p) in [(usize::MAX, 0), (1, NP)] {
        assert!(eval::compatible_mass(&s, board, p, reach).is_err());
        assert!(eval::terminal_cfv(&s, terminal, board, p, reach, &mut out).is_err());
    }
    for (node, board) in [(usize::MAX, 0), (0, 0), (chance, 0), (terminal, 0)] {
        assert!(eval::terminal_cfv(&s, node, board, 0, reach, &mut out).is_err());
    }
    assert!(eval::terminal_cfv(&s, terminal, 1, 0, reach, &mut out[1..]).is_err());
    for i in [0, 2] {
        for bad in [None, Some(-1.), Some(f64::NAN), Some(f64::INFINITY)] {
            let mut r = reach;
            let mut v = r[i].to_vec();
            if let Some(x) = bad {
                v[0] = x;
            } else {
                v.pop();
            }
            r[i] = &v;
            assert!(eval::compatible_mass(&s, 1, 0, r).is_err());
            assert!(eval::terminal_cfv(&s, terminal, 1, 0, r, &mut out).is_err());
        }
    }
    assert!(out.iter().all(|&x| x == 42.));
    eval::terminal_cfv(&s, terminal, 1, 0, reach, &mut out).unwrap();
}

#[test]
fn rejects_finite_icm_inputs_with_infinite_scale() {
    let mut cfg = spot_config("Ks9d4c2h8d", RANGES, "", "");
    cfg.tree.icm = Some(PostflopIcm {
        payouts: vec![1e-310],
        others: vec![],
        bounties: None,
        ..tournament()
    });
    assert_eq!(
        cfg.tree.stacks.iter().sum::<f64>() + cfg.tree.starting_pot,
        68.
    );
    assert!(Mw4Spot::new(cfg).is_err_and(|e| e.contains("ICM scale")));
}

#[test]
fn finite_start_equity_does_not_guarantee_finite_terminal_prices() {
    let mut cfg = spot_config("Ks9d4c2h8d", RANGES, "", "");
    let mut icm = tournament();
    // At 17 chips the bounty share is representable. At 32 chips the
    // winner's share overflows inside the common tournament pricer.
    icm.bounties.as_mut().unwrap().elsewhere = 6e306;
    let pricer = IcmPricer::new(&icm, vec![17.; NP]);
    assert!(pricer.scale.is_finite() && pricer.start_equity().iter().all(|v| v.is_finite()));
    cfg.tree.icm = Some(icm);
    assert!(Mw4Spot::new(cfg).is_err_and(|e| e.contains("non-finite four-player payoff")));
}

fn checkpoint(s: &mut Mw4Solver) -> Vec<u8> {
    let mut buf = vec![];
    s.save(&mut buf).unwrap();
    buf
}

fn restore(buf: &[u8]) -> std::io::Result<Mw4Solver> {
    Mw4Solver::load(buf, 10_000_000, 32 << 20)
}

#[test]
fn pcfr_plus_large_predicted_regrets_round_trip_and_resume() {
    // At 2^124 the two 9 * scale terms overflow only when added.
    // At 2^125 each term also exercises the arena storage limit.
    for scale in [2f64.powi(124), 2f64.powi(125)] {
        let mut cfg = closed_form_river();
        cfg.tree.starting_pot *= scale;
        cfg.tree.stacks = cfg.tree.stacks.map(|v| v * scale);
        let spot = Arc::new(Mw4Spot::new(cfg).unwrap());
        for storage in [Storage::F32, Storage::Compressed] {
            let mut s = Mw4Solver::new(spot.clone(), storage);
            s.algo = Algorithm::PcfrPlus;
            s.iterate();
            let bytes = checkpoint(&mut s);
            let mut resumed = restore(&bytes).unwrap();
            assert_eq!(checkpoint(&mut resumed), bytes);
            resumed.iterate();
            s.iterate();
            assert!((resumed.average(0, 0)[1] - 11. / 13.).abs() < 1e-5);
            let next = checkpoint(&mut resumed);
            assert_eq!(next, checkpoint(&mut s));
            restore(&next).unwrap();
        }
    }
}

#[test]
fn strategy_normalization_and_checkpoint_decode_resist_overflow() {
    use crate::store::Store;
    let cfg = spot_config("2c4d7h9sJc", ["AhAd", "KsKh", "QcQd", "TcTd"], "a", "");
    let spot = Arc::new(Mw4Spot::new(cfg).unwrap());
    let mut s = Mw4Solver::new(spot.clone(), Storage::F32);
    let Store::F32(v) = &mut s.strat else {
        unreachable!()
    };
    v.as_mut_slice()[..2].fill(f32::MAX);
    assert_eq!(&*s.average(0, 0), &[0.5, 0.5]);
    assert!(restore(&checkpoint(&mut s)).is_err());

    // Even a finite scale may overflow during signed decoding.
    let mut s = Mw4Solver::new(spot, Storage::Compressed);
    let Store::I16 { q, scale } = &mut s.regrets else {
        unreachable!()
    };
    q.as_mut_slice()[0] = i16::MIN;
    scale.as_mut_slice()[0] = f32::MAX;
    assert!(restore(&checkpoint(&mut s)).is_err());
}

#[test]
fn checkpoint_verifies_representatives_and_rebuilds_corrupt_twins() {
    let spot = symmetrical_turn();
    let mut s = Mw4Solver::new(spot.clone(), Storage::F32);
    s.algo = Algorithm::PcfrPlus;
    s.iterate();
    let original = checkpoint(&mut s);
    let mirrors = &spot.boards[0].mirrors.as_ref().unwrap()[0];
    let i = (0..mirrors.len()).find(|&i| i != mirrors[i]).unwrap();
    let crate::store::Store::F32(v) = &mut s.strat else {
        unreachable!()
    };
    v.as_mut_slice()[i] += 1.;
    assert!(restore(&checkpoint(&mut s)).is_err());

    let mut s = restore(&original).unwrap();
    let (id, twin) = spot
        .boards
        .iter()
        .enumerate()
        .find(|(i, b)| *i != b.canonical.0)
        .unwrap();
    let Kind::Chance(river) = spot.tree.nodes[follow(&spot, &[0; NP])].kind else {
        panic!()
    };
    let node = &spot.tree.nodes[river];
    let offset =
        node.offset as usize + twin.ordinal as usize * node.actions.len() * spot.hands[0].len();
    for store in [&mut s.regrets, &mut s.strat, s.pred.as_mut().unwrap()] {
        let crate::store::Store::F32(v) = store else {
            unreachable!()
        };
        v.as_mut_slice()[offset] += 1.;
    }
    let damaged = checkpoint(&mut s);
    assert_ne!(damaged, original);
    let mut repaired = restore(&damaged).unwrap();
    assert_eq!(checkpoint(&mut repaired), original);
    let prior = repaired.solved(river, id);
    repaired.set_use_isomorphism(false).unwrap();
    assert_eq!(&*prior, &*repaired.solved(river, id));
}

#[test]
fn checkpoint_iteration_limit_cannot_wrap_or_mutate_a_finished_solve() {
    let cfg = spot_config("Ks9d4c2h8d", RANGES, "a", "");
    let mut s = Mw4Solver::new(Arc::new(Mw4Spot::new(cfg).unwrap()), Storage::F32);
    s.iteration = u32::MAX - 1;
    let mut s = restore(&checkpoint(&mut s)).unwrap();
    assert!(s.iterate());
    assert_eq!(s.iteration(), u32::MAX);
    let final_state = checkpoint(&mut s);
    assert!(!s.iterate());
    assert_eq!(checkpoint(&mut s), final_state);
    assert!(!restore(&final_state).unwrap().iterate());
}

#[test]
fn pcfr_plus_huge_scale_preserves_multi_action_regret_ratios() {
    let mut base = closed_form_river();
    base.tree.sizing[0][2].bet = parse_sizes("40 a").unwrap();
    let mut scaled = base.clone();
    let k = 2f64.powi(128);
    scaled.tree.starting_pot *= k;
    scaled.tree.stacks = scaled.tree.stacks.map(|v| v * k);

    let spot_base = Arc::new(Mw4Spot::new(base).unwrap());
    let spot_scaled = Arc::new(Mw4Spot::new(scaled).unwrap());
    for storage in [Storage::F32, Storage::Compressed] {
        let mut s0 = Mw4Solver::new(spot_base.clone(), storage);
        let mut s1 = Mw4Solver::new(spot_scaled.clone(), storage);
        s0.algo = Algorithm::PcfrPlus;
        s1.algo = Algorithm::PcfrPlus;
        s0.iterate();
        s1.iterate();
        s0.iterate();
        s1.iterate();
        let p0 = s0.average(0, 0);
        let p1 = s1.average(0, 0);
        for (&a, &b) in p0.iter().zip(p1.iter()) {
            assert!(
                (a - b).abs() < 1e-4,
                "ratio distorted: {:?} vs {:?}",
                &*p0,
                &*p1
            );
        }
        // Without proportional scaling, iter 2 clamps bet and jam equally (50/50);
        // with proportional scaling, jam dominates bet (~4:1 on iter 2).
        assert!(p1[2] > p1[1] * 2.0, "expected jam >> bet, got {:?}", &*p1);
        let bytes = checkpoint(&mut s1);
        restore(&bytes).unwrap();
    }
}

#[test]
fn subnormal_and_unit_reach_with_huge_pot_stays_finite() {
    let mut cfg = spot_config("2c2d2h2s3c", ["Ac4c", "Kd4d", "Ad5d,As5s", "Qh5h"], "", "");
    let k = 2f64.powi(970);
    cfg.tree.starting_pot *= k;
    cfg.tree.stacks = cfg.tree.stacks.map(|v| v * k);
    let spot = Mw4Spot::new(cfg).unwrap();
    let mixed = [1.0, f64::from_bits(1)];
    let mut reach = spot.reach();
    reach[2] = &mixed;
    let mass = eval::compatible_mass(&spot, 0, 0, reach).unwrap()[0];
    assert_eq!(mass, 1.0);
    let mut cfv = [0.];
    eval::terminal_cfv(&spot, follow(&spot, &[0; NP]), 0, 0, reach, &mut cfv).unwrap();
    assert!(cfv[0].is_finite());
    assert!((cfv[0] / mass - 5.0 * k).abs() <= 1e-12 * k);
}

/// A hand that cannot lose and has the last check gets all that the pot is
/// worth, which is the pot itself when there is one prize, or none.
#[test]
fn the_best_hand_gets_what_the_pot_is_worth() {
    let ranges = ["AsAd", "QsQc", "QdQh", "KsKd"];
    let view = |icm| {
        let mut cfg = spot_config("2c3d7h8sKh", ranges, "", "");
        cfg.tree.icm = serde_json::from_value(icm).unwrap();
        let s = Mw4Solver::new(Arc::new(Mw4Spot::new(cfg).unwrap()), Storage::F32);
        let check = PathStep::Action { index: 0 };
        let view = s.node_view(&[check.clone(), check.clone(), check]).unwrap();
        let kings = &view.players[3].hands[0];
        assert_eq!(kings.eq, Some(1.0));
        let gets = f64::from(kings.evs.as_ref().unwrap()[0].unwrap());
        (gets, view.worth, view.pot)
    };
    let (gets, worth, pot) = view(serde_json::json!({ "payouts": [50.0, 30.0, 20.0] }));
    assert!((gets - worth.unwrap()[3]).abs() < 1e-4 && (gets - pot).abs() > 0.1);
    for icm in [
        serde_json::json!(null),
        serde_json::json!({ "payouts": [100.0] }),
    ] {
        let (gets, worth, pot) = view(icm);
        assert!((gets - pot).abs() < 1e-4 && worth.is_none());
    }
}

/// With prizes a fold is worth what the others do afterwards, which depends
/// on the cards p holds. Browse measures every EV from there.
#[test]
fn browse_with_payouts_measures_from_a_fold() {
    let act = |index| PathStep::Action { index };
    let mut cfg = spot_config(
        "2c3d7h8sKh",
        ["AsAd", "KsKc,QdQc,AsQs", "KsKd:0.31,QdQh:0.72", "JsJd"],
        "a",
        "",
    );
    cfg.tree.starting_pot = 12.0;
    cfg.tree.stacks = [6.0, 10.0, 14.0, 9.0];
    cfg.tree.max_raises = 0;
    let solve = |payouts: Option<&[f64]>| {
        let mut c = cfg.clone();
        c.tree.icm =
            payouts.map(|p| serde_json::from_value(serde_json::json!({ "payouts": p })).unwrap());
        let mut s = Mw4Solver::new(Arc::new(Mw4Spot::new(c).unwrap()), Storage::F32);
        for _ in 0..7 {
            s.iterate();
        }
        s
    };
    let prizes = solve(Some(&[50.0, 30.0, 20.0]));
    // P0 jams, P1 may fold. Priced from scratch: the change since the root
    // of each action less that of the fold, hand by hand.
    let v = prizes.node_view(&[act(1)]).unwrap();
    let br = prizes.exploit_view(&[act(1)], 1).unwrap();
    assert_eq!(v.actions[0].kind, "fold");
    let l = Exit::when(&|| false);
    let node = &prizes.spot().tree().nodes[prizes.spot().tree().nodes[0].actions[1].1];
    let reach = prizes.reach_at(&[act(1)]).unwrap();
    let raw: Vec<_> = node
        .actions
        .iter()
        .map(|&(_, child)| prizes.measure(child, 0, 1, reach.each_ref().map(Vec::as_slice), &l))
        .collect();
    let mut folds = std::collections::BTreeSet::new();
    for (i, h) in v.players[1].hands.iter().enumerate() {
        let evs = h.evs.as_ref().unwrap();
        if h.valid == 0.0 {
            assert_eq!(evs, &[None, None]);
            continue;
        }
        let fold = raw[0][i] / f64::from(h.valid);
        folds.insert((fold * 1e4) as i64);
        let call = raw[1][i] / f64::from(h.valid) - fold;
        assert_eq!(evs[0], Some(0.0));
        assert!((f64::from(evs[1].unwrap()) - call).abs() < 1e-5);
        assert_eq!(br.hands[i].evs.as_ref().unwrap()[0], Some(0.0));
        assert!(f64::from(br.hands[i].br_ev.unwrap()) >= call.max(0.0) - 1e-5);
    }
    assert!(
        folds.len() > 1,
        "a fold is not one number for all: {folds:?}"
    );

    // Nobody can fold at the root: from giving the pot to each of the other
    // three in turn. A first prize only is the same as chips.
    let root = prizes.node_view(&[]).unwrap();
    let node = &prizes.spot().tree().nodes[0];
    let mut last = 0.0;
    for w in 1..NP {
        last += prizes.spot().payoffs.given_up(node, 1 | 1 << w, 0) / 3.0;
    }
    let zero = prizes.spot().payoffs.given_up(node, 15, 0);
    assert!((zero - last).abs() < 1e-12);
    let aces = &root.players[0].hands[0];
    let net = prizes.progress().evs[0];
    assert!((f64::from(aces.ev.unwrap()) - (net - zero)).abs() < 1e-5);

    let chips = solve(None);
    let first = solve(Some(&[100.0]));
    for path in [vec![], vec![act(1)], vec![act(0)], vec![act(1), act(0)]] {
        let [a, b] = [&chips, &first].map(|s| s.node_view(&path).unwrap());
        for p in 0..NP {
            for (x, y) in a.players[p].hands.iter().zip(&b.players[p].hands) {
                assert_eq!(x.ev.is_some(), a.live[p] && x.valid > 0.0);
                match (x.ev, y.ev) {
                    (Some(x), Some(y)) => assert!((x - y).abs() < 1e-4, "{path:?} {p}: {x} {y}"),
                    (x, y) => assert_eq!(x, y),
                }
            }
        }
    }

    // All fold to the jam: the winner is measured from losing to the last
    // of them, not from nobody.
    let end = [act(1), act(0), act(0), act(0)];
    let v = prizes.node_view(&end).unwrap();
    assert_eq!(v.live, [true, false, false, false]);
    let won = v.players[0].hands[0].ev.unwrap();
    assert!(won.is_finite() && won > 0.0);
}
