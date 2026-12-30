//! Bit-exact parity tests for Browse queries (`node_view`, `exploit_view`,
//! `runouts`), `lock_profile`, and `hand_runouts`.
//!
//! `plain` evaluates each query one node and one player at a time through
//! `traverse_avg` / `traverse_br` / `equity` so any discrepancy in batched
//! walks, suit isomorphism, storage backends, or locks fails immediately.

use std::{fmt::Debug, sync::Arc};

use solver::{
    cards::*,
    icm::postflop::PostflopIcm,
    query::{
        BettingKind, ContextualBetCell, ContextualBetting, HandEdit, PostflopPotType, PostflopStats,
    },
    LockMode, PathStep, Solver, Spot, SpotConfig, Storage, StreetSizing, TreeConfig,
};

/// "0 1 Qs 0": action indices and cards.
fn path(steps: &str) -> Vec<PathStep> {
    steps
        .split_whitespace()
        .map(|s| match s.parse() {
            Ok(index) => PathStep::Action { index },
            Err(_) => PathStep::Card { card: s.into() },
        })
        .collect()
}

fn stats() -> PostflopStats {
    PostflopStats {
        contextual_betting: None,
        cbet: [65.0, 55.0, 45.0],
        fold_to_bet: [45.0, 48.0, 52.0],
        fold_to_pot: None,
        raise_bet: 9.0,
        donk: 8.0,
        bet_size: "min".into(),
        lead: Some(5.0),
        stab: Some(40.0),
        bet_pct: Some(50.0),
    }
}

fn contextual_stats() -> PostflopStats {
    let mut s = stats();
    let cell = |kind, street, bets| ContextualBetCell {
        kind,
        street,
        pot_type: PostflopPotType::SingleRaised,
        opportunities: 400,
        bets,
    };
    s.contextual_betting = Some(ContextualBetting {
        version: 1,
        source: "parity_test".into(),
        cells: vec![
            cell(BettingKind::Donk, 0, 48),
            cell(BettingKind::Lead, 1, 48),
            cell(BettingKind::Lead, 2, 48),
            cell(BettingKind::Stab, 0, 176),
            cell(BettingKind::Stab, 1, 176),
            cell(BettingKind::Stab, 2, 176),
        ],
    });
    s
}

/// Compact ranges and short stacks, two bet sizes and one raise size on flop.
fn narrow(board: &str) -> SpotConfig {
    let flop = || StreetSizing {
        bet: solver::parse_sizes("50,a").unwrap(),
        raise: solver::parse_sizes("60").unwrap(),
        ..Default::default()
    };
    let later = || StreetSizing {
        bet: solver::parse_sizes("50,a").unwrap(),
        ..Default::default()
    };
    SpotConfig {
        board: board.into(),
        range_oop: "KK,AKs,KQ:0.4,88,A8s".into(),
        range_ip: "AA,KQs,KJ:0.5,77,44:0.7".into(),
        tree: TreeConfig {
            starting_pot: 10.0,
            effective_stack: 16.0,
            oop: [flop(), later(), later()],
            ip: [flop(), later(), later()],
            ..Default::default()
        },
    }
}

fn solve(config: SpotConfig, storage: Storage, rounds: u32) -> Solver {
    let mut s = Solver::with_storage(Arc::new(Spot::new(config).unwrap()), storage);
    for _ in 0..rounds {
        s.iterate();
    }
    s.ensure_symmetric();
    s
}

// ================================= parity ==================================

/// Direct single-node / single-player oracle for `node_view`, `exploit_view`,
/// and `runouts` using the solver's exact summation order.
mod plain {
    use solver::{
        query::{ExploitHandView, HandView, RunoutRow},
        tree::{Node, KIND_ACTION, SENTINEL},
    };

    use super::*;

    fn valid(s: &Solver, p: usize, reach_o: &[f32]) -> Vec<f64> {
        let (mut all, mut with) = (0f64, [0f64; 52]);
        for (h, &r) in s.spot.hands[1 - p].iter().zip(reach_o) {
            all += r as f64;
            with[h.c1 as usize] += r as f64;
            with[h.c2 as usize] += r as f64;
        }
        s.spot.hands[p]
            .iter()
            .zip(&s.spot.same_combo[p])
            .map(|(h, &same)| {
                let same = if same == SENTINEL {
                    0.0
                } else {
                    reach_o[same as usize] as f64
                };
                all - with[h.c1 as usize] - with[h.c2 as usize] + same
            })
            .collect()
    }

    fn above_giving_up(s: &Solver, idx: u32, p: usize) -> impl Fn(f32, f64) -> f64 {
        let loss = match &s.spot.icm {
            Some(pays) => pays.lose[p][idx as usize] as f64,
            None => -s.spot.tree.nodes[idx as usize].put[p],
        };
        let priced = s.spot.icm.is_some();
        move |value, mass| {
            if priced {
                (value as f64 - (loss * mass) as f32 as f64) / mass
            } else {
                value as f64 / mass - loss
            }
        }
    }

    fn kids<'a>(s: &'a Solver, node: &Node) -> &'a [u32] {
        &s.spot.tree.children[node.children_start as usize..][..node.num_children as usize]
    }

    pub fn node_view(s: &Solver, path: &[PathStep]) -> [Vec<HandView>; 2] {
        let walk = s.walk_path(path).unwrap();
        let node = &s.spot.tree.nodes[walk.node_idx as usize];
        [0, 1].map(|p| {
            let reach_o = &walk.reach[1 - p];
            let valid = valid(s, p, reach_o);
            let eq = s.equity(p, reach_o, walk.dealt);
            let ev = above_giving_up(s, walk.node_idx, p);
            let value = |idx: u32| s.traverse_avg(idx, p, reach_o, walk.dealt);
            let hands = &s.spot.hands[p];
            let acts = node.kind == KIND_ACTION && node.player as usize == p;
            let sigma = acts.then(|| s.average_strategy(walk.node_idx, node));
            let values: Vec<Vec<f32>> = if acts {
                kids(s, node).iter().map(|&kid| value(kid)).collect()
            } else {
                vec![value(walk.node_idx)]
            };
            hands
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    let met = valid[i] > 1e-9;
                    let evs = values.iter().map(|v| ev(v[i], valid[i]));
                    let play = |s: &Vec<f32>| -> Vec<f32> {
                        s.iter().skip(i).step_by(hands.len()).copied().collect()
                    };
                    let strategy = sigma.as_ref().map(play);
                    let all = match &strategy {
                        Some(play) => evs
                            .clone()
                            .zip(play)
                            .fold(0.0, |t, (e, &s)| t + s as f64 * e),
                        None => evs.clone().next().unwrap(),
                    };
                    HandView {
                        combo: combo_to_string(h.c1, h.c2),
                        c1: h.c1,
                        c2: h.c2,
                        weight: h.weight,
                        reach: walk.reach[p][i],
                        valid: valid[i] as f32,
                        eq: (!eq[i].is_nan()).then_some(eq[i]),
                        ev: met.then_some(all as f32),
                        evs: acts.then(|| evs.map(|e| met.then_some(e as f32)).collect()),
                        strategy,
                    }
                })
                .collect()
        })
    }

    pub fn exploit_view(s: &Solver, path: &[PathStep], p: usize) -> Vec<ExploitHandView> {
        let walk = s.walk_path(path).unwrap();
        let node = &s.spot.tree.nodes[walk.node_idx as usize];
        let reach_o = &walk.reach[1 - p];
        let valid = valid(s, p, reach_o);
        let ev = above_giving_up(s, walk.node_idx, p);
        let hands = &s.spot.hands[p];
        let nh = hands.len();
        let best = |idx: u32| s.traverse_br(idx, p, reach_o, walk.dealt);
        let acts = node.kind == KIND_ACTION && node.player as usize == p;
        let values: Vec<Vec<f32>> = if acts {
            kids(s, node).iter().map(|&kid| best(kid)).collect()
        } else {
            vec![best(walk.node_idx)]
        };
        let now = s.traverse_avg(walk.node_idx, p, reach_o, walk.dealt);
        let lock = s.locks.get(&walk.node_idx).filter(|_| acts);
        hands
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let ev = |value: f32| (valid[i] > 1e-9).then(|| ev(value, valid[i]) as f32);
                let of = |a: usize| values[a][i];
                let most = (0..values.len()).map(of).fold(f32::NEG_INFINITY, f32::max);
                let (value, strategy) = match lock {
                    Some(lock) => (
                        (0..values.len()).map(|a| lock[a * nh + i] * of(a)).sum(),
                        (0..values.len()).map(|a| lock[a * nh + i]).collect(),
                    ),
                    None => {
                        let near = (most.abs() * 1e-5).max(1e-5);
                        let wins = |a: &usize| most - of(*a) <= near;
                        let n = (0..values.len()).filter(wins).count().max(1) as f32;
                        let play = |a: usize| if wins(&a) { 1.0 / n } else { 0.0 };
                        (most, (0..values.len()).map(play).collect::<Vec<f32>>())
                    }
                };
                let (br_ev, cur_ev) = (ev(value), ev(now[i]));
                ExploitHandView {
                    combo: combo_to_string(h.c1, h.c2),
                    c1: h.c1,
                    c2: h.c2,
                    weight: h.weight,
                    reach: walk.reach[p][i],
                    valid: valid[i] as f32,
                    br_ev,
                    cur_ev,
                    gain: br_ev.zip(cur_ev).map(|(b, c)| b - c),
                    br_strategy: acts.then_some(strategy),
                    evs: acts.then(|| (0..values.len()).map(|a| ev(of(a))).collect()),
                }
            })
            .collect()
    }

    pub fn runouts(s: &Solver, path: &[PathStep]) -> Vec<RunoutRow> {
        let walk = s.walk_path(path).unwrap();
        let node = &s.spot.tree.nodes[walk.node_idx as usize];
        let mut rows = Vec::new();
        for c in (0..52u8).rev().filter(|&c| !walk.dealt.contains(c)) {
            let idx = kids(s, node)[c as usize];
            if idx == SENTINEL {
                continue;
            }
            let next = &s.spot.tree.nodes[idx as usize];
            let dealt = walk.dealt.push(c);
            let reach = [0, 1].map(|p| -> Vec<f32> {
                s.spot.hands[p]
                    .iter()
                    .zip(&walk.reach[p])
                    .map(|(h, &r)| if h.mask & card_mask(c) == 0 { r } else { 0.0 })
                    .collect()
            });
            let mut freqs = Vec::new();
            if next.kind == KIND_ACTION {
                let reach = &reach[next.player as usize];
                let all: f64 = reach.iter().fold(0.0, |t, &r| t + r as f64);
                for play in s.average_strategy(idx, next).chunks(reach.len()) {
                    let sum = reach
                        .iter()
                        .zip(play)
                        .fold(0.0, |t, (&r, &s)| t + r as f64 * s as f64);
                    freqs.push(if all > 1e-12 { (sum / all) as f32 } else { 0.0 });
                }
            }
            let (mut eq, mut ev) = ([None; 2], [None; 2]);
            for p in 0..2 {
                let valid = valid(s, p, &reach[1 - p]);
                let above = above_giving_up(s, idx, p);
                let average = |of: &dyn Fn(usize) -> Option<f64>| {
                    let (mut sum, mut all) = (0f64, 0f64);
                    for (i, &r) in reach[p].iter().enumerate() {
                        if let Some(x) = of(i) {
                            sum += r as f64 * valid[i] * x;
                            all += r as f64 * valid[i];
                        }
                    }
                    (all > 1e-12).then_some((sum / all) as f32)
                };
                let equity = s.equity(p, &reach[1 - p], dealt);
                eq[p] = average(&|i| (!equity[i].is_nan()).then_some(equity[i] as f64));
                let value = s.traverse_avg(idx, p, &reach[1 - p], dealt);
                let met = |i: usize| valid[i] > 1e-9 && reach[p][i] > 0.0;
                ev[p] = average(&|i| met(i).then(|| above(value[i], valid[i])));
            }
            rows.push(RunoutRow {
                card: card_to_string(c),
                freqs,
                eq,
                ev,
            });
        }
        rows
    }
}

fn same<T: Debug>(what: &str, now: &[T], plain: &[T]) {
    assert_eq!(now.len(), plain.len(), "{what}");
    for (now, plain) in now.iter().zip(plain) {
        let (now, plain) = (format!("{now:?}"), format!("{plain:?}"));
        assert_eq!(now, plain, "{what}");
        assert!(
            !now.contains("NaN") && !now.contains("inf"),
            "{what}: {now}"
        );
    }
}

fn places(s: &Solver, hands: usize) -> Vec<Vec<PathStep>> {
    let mut seed = 7u64;
    let mut draw = |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let mut places = vec![Vec::new()];
    for _ in 0..hands {
        let mut at = Vec::new();
        loop {
            let view = s.node_view(&at).unwrap();
            at.push(match (&view.available_cards, view.actions.len()) {
                (Some(cards), _) => PathStep::Card {
                    card: cards[draw(cards.len())].clone(),
                },
                (None, 0) => break,
                (None, n) => PathStep::Action { index: draw(n) },
            });
            if !places.contains(&at) {
                places.push(at.clone());
            }
        }
    }
    places
}

fn check_queries(s: &mut Solver, what: &str, hands: usize) {
    let mut checked_maps = 0usize;
    for at in places(s, hands) {
        let what = format!("{what}, {at:?}");
        let view = s.node_view(&at).unwrap();
        for (now, plain) in view.players.iter().zip(plain::node_view(s, &at)) {
            same(&what, &now.hands, &plain);
        }
        let solved = s.walk_path(&s.canonical_path(&at)).unwrap().node_idx;
        assert_eq!(view.locked, s.locks.contains_key(&solved), "{what}");
        if view.node_type == "chance" {
            let report = s.runouts(&at).unwrap();
            same(&what, &report.rows, &plain::runouts(s, &at));
        }
        let cards = at.iter().any(|x| matches!(x, PathStep::Card { .. }));
        for p in 0..2 {
            if !cards || s.spot.suit_perms.len() == 1 {
                let view = s.exploit_view(&at, p).unwrap();
                same(&what, &view.hands, &plain::exploit_view(s, &at, p));
            }
        }
    }
    // Determinism & validity check on `hand_runouts` for root combos (full
    // cell-by-cell oracle lives in `hand_runouts::tests`).
    if s.spot.board.len() < 5 {
        for p in 0..2 {
            let n = s.spot.hands[p].len();
            let h = &s.spot.hands[p][n / 3];
            let combo = combo_to_string(h.c1, h.c2);
            let a = s.hand_runouts(&[], p, &combo).unwrap();
            let b = s.hand_runouts(&[], p, &combo).unwrap();
            assert_eq!(format!("{a:?}"), format!("{b:?}"), "{what} {combo}");
            for &idx in a.line_idx.iter().flatten() {
                assert!((idx as usize) < a.legend.len(), "{what} {combo}");
            }
            for &v in a.line_prob.iter().flatten() {
                assert!(v.is_finite() && (0.0..=1.0001).contains(&v));
            }
            for &v in a.river_prob.iter().flatten() {
                assert!(v.is_finite() && (0.0..=1.0001).contains(&v));
            }
            for &v in a.put_in.iter().flatten() {
                assert!(v.is_finite() && v >= 0.0);
            }
            checked_maps += 1;
        }
        assert_eq!(checked_maps, 2);
    }
}

fn check_profile(s: &mut Solver, what: &str, keep_manual: bool) {
    let manual_before = keep_manual.then(|| s.locks.get(&0).cloned().unwrap());
    for (villain, aggressor, profile) in [
        (0, Some(1), stats()),
        (1, Some(1), stats()),
        (0, Some(1), contextual_stats()),
    ] {
        let first = s.lock_profile(villain, &profile, aggressor).unwrap();
        let snap_locks = s.locks.clone();
        let second = s.lock_profile(villain, &profile, aggressor).unwrap();
        assert!(first.locked > 0, "{what}");
        assert_eq!(first.locked, second.locked, "{what}");
        same(what, &first.rows, &second.rows);
        assert_eq!(snap_locks.len(), s.locks.len(), "{what}");
        for (node, sigma) in &s.locks {
            assert!(sigma.iter().all(|x| x.is_finite()), "{what} node {node}");
            let bits_a: Vec<u32> = snap_locks[node].iter().map(|x| x.to_bits()).collect();
            let bits_b: Vec<u32> = sigma.iter().map(|x| x.to_bits()).collect();
            assert_eq!(bits_a, bits_b, "{what} node {node}");
        }
        if let Some(ref manual) = manual_before {
            if villain == 0 {
                assert_eq!(&s.locks[&0], manual, "{what}: manual lock overwritten");
            }
        }
    }
}

fn check_spot(mut s: Solver, hands: usize) {
    let what = s.spot.config.board.clone();
    check_queries(&mut s, &what, hands);
    check_profile(&mut s, &what, false);
    check_queries(&mut s, &format!("{what} profile"), (hands / 2).max(2));

    s.clear_locks();
    let actions = |s: &Solver, at: &str| s.node_view(&path(at)).unwrap().actions.len();
    let (mut torn, mut always) = (vec![0.0; actions(&s, "")], vec![0.0; actions(&s, "0")]);
    torn[..2].copy_from_slice(&[0.49999, 0.50001]);
    always[0] = 1.0;
    let edits = s.spot.hands[0]
        .iter()
        .map(|h| HandEdit {
            combo: combo_to_string(h.c1, h.c2),
            freqs: torn.clone(),
        })
        .collect();
    for (at, lock) in [
        ("", LockMode::Hands { edits }),
        ("0", LockMode::Range { freqs: always }),
        ("1", LockMode::Freeze),
    ] {
        s.lock_node(&path(at), lock, "by hand".into()).unwrap();
    }
    s.ensure_symmetric();
    check_queries(&mut s, &format!("{what} locked"), (hands / 2).max(2));
    check_profile(&mut s, &format!("{what} locked"), true);
}

#[test]
fn flop_with_rake() {
    let mut spot = narrow("Ks8h4d");
    (spot.tree.rake_pct, spot.tree.rake_cap) = (0.05, 1.5);
    check_spot(solve(spot, Storage::Compressed, 3), 2);
}

#[test]
fn monotone_flop_with_icm() {
    let mut spot = narrow("Kh9h5h");
    spot.tree.icm = Some(PostflopIcm {
        payouts: vec![50.0, 30.0, 20.0],
        behind: Some(vec![16.0, 23.0]),
        others: vec![12.0, 25.0],
        field_groups: vec![],
        bounties: None,
    });
    check_spot(solve(spot, Storage::F32, 3), 2);
}

#[test]
fn turn_with_three_sizes_side_game_and_iso() {
    let mut spot = narrow("KsTs7s2s");
    spot.tree.oop[1].bet = solver::parse_sizes("33,75,150").unwrap();
    spot.tree.ip[2].bet = spot.tree.oop[1].bet.clone();
    spot.tree.side_gains = Some(vec![vec![4.0, -1.0], vec![-2.0, 0.5]]);
    for storage in [Storage::F32, Storage::Compressed] {
        check_spot(solve(spot.clone(), storage, 4), 3);
    }
}

#[test]
fn river_with_rake_and_dead_range() {
    let mut spot = narrow("Ks8h4d2c7s");
    (spot.tree.rake_pct, spot.tree.rake_cap) = (0.05, 1.5);
    for storage in [Storage::F32, Storage::Compressed] {
        check_spot(solve(spot.clone(), storage, 6), 4);
        // Zero-reach opponent line: OOP checks 100%, leaving the bet branch empty.
        let mut s = solve(spot.clone(), storage, 6);
        let na = s.node_view(&[]).unwrap().actions.len();
        let mut all_check = vec![0.0; na];
        all_check[0] = 1.0;
        s.lock_node(
            &[],
            LockMode::Range { freqs: all_check },
            "all check".into(),
        )
        .unwrap();
        let at = path("1");
        let view = s.node_view(&at).unwrap();
        for (now, plain) in view.players.iter().zip(plain::node_view(&s, &at)) {
            same("dead branch", &now.hands, &plain);
        }
        for p in 0..2 {
            let ex = s.exploit_view(&at, p).unwrap();
            same(
                "dead branch exploit",
                &ex.hands,
                &plain::exploit_view(&s, &at, p),
            );
        }
    }
}
