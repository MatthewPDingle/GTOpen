//! ICM payoffs: chip-EV equivalence under winner-take-all payouts, the
//! ladder value of a folded seat, a heads-up ICM jam/fold oracle, saves and
//! validation.

use std::sync::{Arc, OnceLock};

use super::super::{
    equity::{class_prob, EquityTable, NUM_CLASSES},
    *,
};
use crate::icm::{icm_after_hand, malmuth_harville_groups};

fn table() -> Arc<EquityTable> {
    static T: OnceLock<Arc<EquityTable>> = OnceLock::new();
    T.get_or_init(|| Arc::new(EquityTable::build(200))).clone()
}

fn cfg(json: serde_json::Value) -> PreflopConfig {
    serde_json::from_value(json).unwrap()
}

fn with_icm(mut c: PreflopConfig, payouts: &[f64], field: &[f64]) -> PreflopConfig {
    c.icm = Some(IcmConfig {
        payouts: payouts.to_vec(),
        field: field.to_vec(),
        field_groups: vec![],
        stack_off: 1.0,
        stack_off_3p: None,
        hands_ahead: 0,
        bounties: None,
    });
    c
}

fn weights(n: usize) -> Vec<Vec<f32>> {
    (0..n)
        .map(|p| {
            (0..NUM_CLASSES)
                .map(|h| class_prob(h) * ((h * 7 + p * 17) % 23 + 1) as f32 / 25.0)
                .collect()
        })
        .collect()
}

/// Winner-take-all prizes are linear in chips, so every terminal of an ICM
/// game must pay exactly its chip-EV value: fold-wins, single pots under
/// each continuation model, multiway pots and side pots alike.
#[test]
fn winner_take_all_reproduces_chip_ev() {
    let games = [
        cfg(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0],
            "stack": 30.0, "stacks": [30.0, 10.0, 30.0],
            "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3,
            "add_allin": true, "realization": "raw"
        })),
        cfg(serde_json::json!({
            "positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.5, 1.0],
            "stack": 30.0, "stacks": [12.0, 30.0, 6.0, 20.0], "ante": 0.1,
            "limp": true, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3,
            "add_allin": true, "realization": "static"
        })),
        cfg(serde_json::json!({
            "positions": ["HJ", "CO", "BTN", "SB", "BB"], "posts": [0, 0, 0, 0.5, 1],
            "stack": 20.0, "ante": 0.125, "open_raises": [2.0], "raise_mults": [2.5],
            "max_raises": 2, "add_allin": true, "realization": "balanced"
        })),
    ];
    let blockers = games.clone().map(|mut c| {
        (c.card_removal, c.folded_cards) = (true, true);
        c
    });
    for c in games.into_iter().chain(blockers) {
        let n = c.positions.len();
        let chip = PreflopSolver::new(c.clone(), table()).unwrap();
        let icm = PreflopSolver::new(with_icm(c, &[100.0], &[25.0]), table()).unwrap();
        assert_eq!(chip.nodes.len(), icm.nodes.len());
        let w = weights(n);
        let (mut a, mut b) = ([0f32; NUM_CLASSES], [0f32; NUM_CLASSES]);
        let mut side = 0;
        for node in 0..chip.nodes.len() {
            if chip.nodes[node].kind == KIND_ACTION {
                continue;
            }
            side += usize::from(!chip.nodes[node].side_pots.is_empty());
            for p in 0..n {
                chip.terminal_value(node, p, &w, &mut a);
                icm.terminal_value(node, p, &w, &mut b);
                for h in 0..NUM_CLASSES {
                    assert!(
                        (a[h] - b[h]).abs() <= 2e-4 * a[h].abs().max(1.0),
                        "node {node} seat {p} class {h}: chip {} vs icm {}",
                        a[h],
                        b[h]
                    );
                }
            }
        }
        if n <= 4 {
            assert!(side > 0, "expected side-pot terminals");
        }
        let tables = icm.icm.as_ref().unwrap();
        assert!(
            tables.terms.iter().any(|t| t.stack_off.is_some()),
            "expected flop pots with a stack-off"
        );
    }
}

/// A prize terminal starts from the chips' value and takes out what the seat
/// has put in, so both must give the others' ranges the same weight, to the
/// last digit: a bounty makes much of what they are apart.
#[test]
fn prizes_and_chips_weigh_the_others_alike() {
    let game = cfg(serde_json::json!({
        "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0],
        "stack": 20.0, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 1,
        "realization": "raw"
    }));
    let chip = PreflopSolver::new(game.clone(), table()).unwrap();
    let icm = PreflopSolver::new(with_icm(game, &[100.0], &[]), table()).unwrap();
    // one hand, and of the others less than counts next to it
    let mut range = vec![3e-8f32; NUM_CLASSES];
    range[0] = 1.0;
    let w = vec![range; 3];
    let (mut a, mut b) = ([0f32; NUM_CLASSES], [0f32; NUM_CLASSES]);
    let mut seen = 0;
    for node in (0..chip.nodes.len()).filter(|&i| chip.nodes[i].kind == KIND_FOLD_WIN) {
        for p in 0..3 {
            chip.terminal_value(node, p, &w, &mut a);
            icm.terminal_value(node, p, &w, &mut b);
            let apart = (a[0] - b[0]).abs();
            assert!(
                apart <= 1e-6 * a[0].abs(),
                "node {node} seat {p}: {} and {}",
                a[0],
                b[0]
            );
            seen += usize::from(a[0] != 0.0);
        }
    }
    assert!(seen > 5, "{seen}");
}

/// With blockers, a heads-up terminal must pay a hand what a count over real
/// cards gives: every opponent combo that shares no card with it, times the
/// prize money of winning or losing the pot against that combo. A third
/// player at another table keeps the prizes away from chips.
#[test]
fn heads_up_prizes_with_blockers_match_a_count_over_real_cards() {
    let mut c = with_icm(
        cfg(serde_json::json!({
            "positions": ["SB", "BB"], "posts": [0.5, 1.0], "stack": 15.0, "ante": 0.125,
            "open_raises": [2.0], "raise_mults": [2.5], "max_raises": 3, "add_allin": true,
            "limp": true, "realization": "raw", "card_removal": true
        })),
        &[50.0, 30.0, 20.0],
        &[20.0],
    );
    // the plain pot lottery: a pot is won or lost, whatever is behind
    c.icm.as_mut().unwrap().stack_off = 0.0;
    let s = PreflopSolver::new(c, table()).unwrap();
    let tables = s.icm.as_ref().unwrap();
    let combos: Vec<(usize, u8, u8)> = (0..52u8)
        .flat_map(|a| (a + 1..52).map(move |b| (a, b)))
        .map(|(a, b)| {
            let (ra, rb, suited) = (a / 4, b / 4, a % 4 == b % 4);
            (equity::class_index(ra.max(rb), ra.min(rb), suited), a, b)
        })
        .collect();
    let w = weights(2);
    let ties = &equity::TieTable::standard().t;
    let mut out = [0f32; NUM_CLASSES];
    let (mut checked, mut moved) = (0, 0f64);
    for node in 0..s.nodes.len() {
        let nd = &s.nodes[node];
        if nd.kind == KIND_ACTION {
            continue;
        }
        let term = &tables.terms[tables.index[node] as usize];
        for p in 0..2 {
            let q = 1 - p;
            let prize = |winner: usize| -> f64 {
                let won = term.outcomes.iter().find(|(w, _)| w[0] as usize == winner);
                won.unwrap().1[p] as f64
            };
            s.terminal_value(node, p, &w, &mut out);
            for h in (0..NUM_CLASSES).step_by(5) {
                let hero = combos.iter().find(|c| c.0 == h).unwrap();
                let (mut want, mut chance) = (0f64, 0f64);
                for o in combos
                    .iter()
                    .filter(|o| ![o.1, o.2].iter().any(|c| *c == hero.1 || *c == hero.2))
                {
                    let reach = w[q][o.0] as f64 / class_prob(o.0) as f64 / 1225.0;
                    let value = if nd.kind == KIND_FOLD_WIN {
                        term.outcomes[0].1[p] as f64
                    } else {
                        let e = s.eq.eq(h, o.0) as f64;
                        let base = e * prize(p) + (1.0 - e) * prize(q);
                        if term.split.is_some() {
                            // Equal starting stacks: an all-in split returns both seats to start (0 prize change).
                            let tied = ties[h * NUM_CLASSES + o.0] as f64;
                            base + tied * (0.0 - 0.5 * (prize(p) + prize(q)))
                        } else {
                            base
                        }
                    };
                    want += reach * value;
                    chance += reach;
                }
                assert!(
                    (out[h] as f64 - want).abs() < 1e-4 * want.abs().max(1.0),
                    "node {node} seat {p} class {h}: {} vs {want}",
                    out[h]
                );
                moved = moved.max((chance / w[q].iter().sum::<f32>() as f64 - 1.0).abs());
                checked += 1;
            }
        }
    }
    assert!(checked > 300 && moved > 0.01, "{checked} {moved}");
}

/// Flop pots with chips behind carry the risk of the stacks behind: the
/// share of the pot a heads-up flat needs to break even rises with the
/// stack-off rate.
#[test]
fn stack_off_raises_the_price_of_flop_calls() {
    let break_even = |stack: f64, stack_off: f64| -> (f64, f64) {
        let mut c = with_icm(
            cfg(serde_json::json!({
                "positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.5, 1.0], "stack": stack,
                "ante": 0.125, "open_raises": [2.0], "raise_mults": [], "max_raises": 1,
                "add_allin": false, "realization": "raw"
            })),
            &[50.0, 30.0, 20.0],
            &[],
        );
        c.icm.as_mut().unwrap().stack_off = stack_off;
        let s = PreflopSolver::new(c, table()).unwrap();
        // CO folds, BTN opens, SB folds, BB calls: a heads-up flop pot.
        let pick = |node: usize, kind: &str| {
            let a = s.nodes[node]
                .actions
                .iter()
                .position(|a| a.kind == kind)
                .unwrap();
            s.child(node, a)
        };
        let t = pick(pick(pick(pick(0, "fold"), "raise"), "fold"), "call");
        assert_eq!(s.nodes[t].live.count_ones(), 2);
        let (bb, nd) = (3, &s.nodes[t]);
        let w = weights(4);
        let (mut chip, mut value) = ([0f32; NUM_CLASSES], [0f32; NUM_CLASSES]);
        s.chip_terminal_value(t, bb, &w, &mut chip);
        s.terminal_value(t, bb, &w, &mut value);
        // Value is linear in the chip share b: fit it across classes.
        let prob: f64 = (0..4)
            .filter(|&q| q != bb)
            .map(|q| w[q].iter().sum::<f32>() as f64)
            .product();
        let b: Vec<f64> = chip
            .iter()
            .map(|&v| (v as f64 / prob + nd.invested[bb]) / nd.pot)
            .collect();
        let (lo, hi) = (0..NUM_CLASSES).fold((0, 0), |(lo, hi), h| {
            (
                if b[h] < b[lo] { h } else { lo },
                if b[h] > b[hi] { h } else { hi },
            )
        });
        let slope = (value[hi] - value[lo]) as f64 / (b[hi] - b[lo]);
        let at_zero = value[lo] as f64 / prob - slope / prob * b[lo];
        (-at_zero / (slope / prob), nd.invested[bb] / nd.pot)
    };
    let ((plain, chip), (half, _), (full, _)) = (
        break_even(15.0, 0.0),
        break_even(15.0, 0.5),
        break_even(15.0, 1.0),
    );
    // ICM already charges a premium on the pot itself.
    assert!(
        plain > chip + 0.005 && plain < chip + 0.1,
        "pot lottery break-even {plain} vs chip {chip}"
    );
    assert!(
        half > plain + 0.005 && full > half + 0.005,
        "{plain} {half} {full}"
    );
    let short = break_even(8.0, 1.0).0;
    eprintln!("8bb stacks, stack-off 1: {short:.3}");
    eprintln!("BB flat break-even: chip {chip:.3}, pot lottery {plain:.3}, stack-off 0.5 {half:.3}, 1 {full:.3}");
}

/// A flop three players see goes all-in at its own rate when the game has
/// one, and at the two-player rate in every game from before it.
#[test]
fn three_player_flops_have_their_own_stack_off_rate() {
    let config = |three: Option<f64>| {
        let mut c = with_icm(
            cfg(serde_json::json!({
                "positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.5, 1.0], "stack": 15.0,
                "open_raises": [2.0], "raise_mults": [], "max_raises": 1, "limp": true,
                "add_allin": false, "realization": "raw"
            })),
            &[50.0, 30.0, 20.0],
            &[],
        );
        let icm = c.icm.as_mut().unwrap();
        (icm.stack_off, icm.stack_off_3p) = (0.4, three);
        c
    };
    for (three, rate) in [(None, 0.4), (Some(0.1), 0.1), (Some(0.0), 0.0)] {
        let s = PreflopSolver::new(config(three), table()).unwrap();
        let tables = s.icm.as_ref().unwrap();
        let mut seen = [0; 5];
        for (node, nd) in s.nodes.iter().enumerate() {
            if nd.kind != KIND_POT_SHARE {
                continue;
            }
            let players = nd.live.count_ones() as usize;
            let k = if players > 2 { rate } else { 0.4 };
            // (equal stacks: everybody has the same behind)
            let q = nd.live.trailing_zeros() as usize;
            let spr = s.cfg.left(q, nd.invested[q]) / nd.pot;
            let got = tables.terms[tables.index[node] as usize].stack_off.as_ref();
            let weight = got.map_or(0.0, |a| a.weight);
            assert!(
                (weight - k / (k + spr)).abs() < 1e-12,
                "{players} players, {three:?}: {weight}"
            );
            seen[players] += 1;
        }
        assert!(seen[2] > 0 && seen[3] > 0 && seen[4] > 0, "{seen:?}");
    }
    // Somebody all in for less than the two who called: only those two can still
    // go all in, and they do it at the rate of two.
    let mut c = with_icm(
        cfg(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 20.0,
            "stacks": [8.0, 20.0, 20.0], "open_raises": [2.0], "raise_mults": [], "max_raises": 1,
            "limp": false, "add_allin": true, "realization": "raw"
        })),
        &[50.0, 30.0, 20.0],
        &[],
    );
    let icm = c.icm.as_mut().unwrap();
    (icm.stack_off, icm.stack_off_3p) = (0.4, Some(0.1));
    let s = PreflopSolver::new(c, table()).unwrap();
    let called = |nd: &PNode| nd.kind == KIND_POT_SHARE && nd.invested == [8.0; 3];
    let node = s.nodes.iter().position(called).unwrap();
    let tables = s.icm.as_ref().unwrap();
    let got = tables.terms[tables.index[node] as usize].stack_off.as_ref();
    assert!((got.unwrap().weight - 0.4 / (0.4 + 12.0 / 24.0)).abs() < 1e-12);
    let wrong = PreflopSolver::new(config(Some(-0.1)), table())
        .err()
        .unwrap();
    assert!(wrong.contains("stack_off_3p"), "{wrong}");
    // a game without the rate is written as it always was
    let text = serde_json::to_string(&config(None).icm).unwrap();
    assert!(!text.contains("stack_off_3p"), "{text}");
}

/// With equal stacks at a three-handed final table, a folded seat gains a
/// guaranteed pay jump when the other two get all in.
#[test]
fn folded_seat_collects_the_ladder() {
    let c = with_icm(
        cfg(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 10.0,
            "open_raises": [], "raise_mults": [], "max_raises": 1, "add_allin": true,
            "realization": "raw"
        })),
        &[50.0, 30.0, 20.0],
        &[],
    );
    let s = PreflopSolver::new(c, table()).unwrap();
    let fold = s.nodes[0]
        .actions
        .iter()
        .position(|a| a.kind == "fold")
        .unwrap();
    let sb = s.child(0, fold);
    let jam = s.nodes[sb]
        .actions
        .iter()
        .position(|a| a.kind == "jam")
        .unwrap();
    let bb = s.child(sb, jam);
    let call = s.nodes[bb]
        .actions
        .iter()
        .position(|a| a.kind == "call")
        .unwrap();
    let t = s.child(bb, call);
    let w = weights(3);
    let mut out = [0f32; NUM_CLASSES];
    s.terminal_value(t, 0, &w, &mut out);
    let prob: f64 = w[1].iter().sum::<f32>() as f64 * w[2].iter().sum::<f32>() as f64;
    // After the hand: when one busts, BTN (10) vs winner (20) with loser 3rd (20)
    // gives BTN 50/3 + 2/3*30 = 36.67 vs 33.33 before: +3.33 prize units,
    // times 30 chips / 100 prize = +1.0 bb equivalent. When SB and BB split,
    // nobody busts and BTN's equity change is 0.
    let ties = &equity::TieTable::standard().t;
    let (m1, m2): (f64, f64) = (
        w[1].iter().map(|&x| x as f64).sum(),
        w[2].iter().map(|&x| x as f64).sum(),
    );
    let mut p_split = 0f64;
    for j in 0..NUM_CLASSES {
        for h in 0..NUM_CLASSES {
            p_split +=
                (w[1][h] as f64 / m1) * (w[2][j] as f64 / m2) * ties[j * NUM_CLASSES + h] as f64;
        }
    }
    assert!(
        p_split > 0.02,
        "expected non-trivial tie rate, got {p_split}"
    );
    let want = 1.0 - p_split;
    for v in out {
        assert!(
            (v as f64 / prob - want).abs() < 1e-4,
            "{} vs {want}",
            v as f64 / prob
        );
    }
    let summary = s.icm_summary().unwrap();
    assert!((summary.bb_per_prize - 0.3).abs() < 1e-12);
    assert!(summary
        .seat_equity
        .iter()
        .all(|e| (e - 100.0 / 3.0).abs() < 1e-9));
    assert!(summary.field.is_empty());
}

/// BTN jams, SB calls and BB folds QQ. For each of the six ways to hold AA
/// only one AA but all six KK can sit beside it. With equal stacks BB cares
/// only about a split; with unequal stacks it also matters who wins outright.
#[test]
fn folded_blind_prices_the_live_ranges_on_compatible_deals() {
    let [aa, kk, qq] = [12, 11, 10].map(|r| equity::class_index(r, r, false));
    let payouts = [50.0, 30.0, 20.0];
    for (sb, reverse, freq) in [(4.0, false, 1.0), (7.0, false, 0.25), (7.0, true, 1.0)] {
        for blockers in [false, true] {
            let stacks = [4.0, sb, 4.0];
            let c = cfg(serde_json::json!({
                "positions": ["BTN", "SB", "BB"], "posts": [0, 0.5, 1], "stack": 4,
                "stacks": stacks, "open_raises": [], "raise_mults": [], "max_raises": 1,
                "add_allin": true, "realization": "raw", "card_removal": blockers
            }));
            let s = PreflopSolver::new(with_icm(c, &payouts, &[]), exact_table()).unwrap();
            let mut node = 0;
            for kind in ["jam", "call", "fold"] {
                let a = s.nodes[node]
                    .actions
                    .iter()
                    .position(|a| a.kind == kind)
                    .unwrap();
                node = s.child(node, a);
            }
            let mut w = vec![vec![0.0; NUM_CLASSES]; 3];
            w[0][aa] = class_prob(aa);
            w[1][aa] = class_prob(aa);
            w[usize::from(!reverse)][kk] = class_prob(kk) * freq as f32;
            let mut out = [0.0; NUM_CLASSES];
            s.terminal_value(node, 2, &w, &mut out);
            let scale = stacks.iter().sum::<f64>() / payouts.iter().sum::<f64>();
            let got = out[qq] as f64 / s.opponent_mass(2, &w)[qq] / scale;

            let win = brute_icm(&[9.0, sb - 4.0, 3.0], &payouts)[2];
            let lose = brute_icm(&[0.0, sb + 5.0, 3.0], &payouts)[2];
            let split = brute_icm(&[4.5, sb + 0.5, 3.0], &payouts)[2];
            // Wins, ties and losses over all C(48, 5) boards for each legal
            // pair of hands, as in the two-player model (no folded cards).
            let price = |w: f64, t: f64, l: f64| (w * win + t * split + l * lose) / (w + t + l);
            let aces = price(223_260., 9_827_304., 223_260.);
            let kings = if reverse {
                price(10_986_372., 285_228., 50_371_344.)
            } else {
                price(50_371_344., 285_228., 10_986_372.)
            };
            let ratio = freq * if blockers { 6.0 } else { 1.0 };
            let want = (aces + ratio * kings) / (1.0 + ratio) - brute_icm(&stacks, &payouts)[2];
            assert!(
                (got - want).abs() < 1e-5,
                "{sb} {reverse} {blockers}: {got} vs {want}"
            );
        }
    }
}

fn brute_icm(stacks: &[f64], payouts: &[f64]) -> Vec<f64> {
    fn rec(
        st: &[f64],
        pay: &[f64],
        left: &mut Vec<usize>,
        prob: f64,
        place: usize,
        out: &mut [f64],
    ) {
        let rest: f64 = left.iter().map(|&i| st[i]).sum();
        for k in 0..left.len() {
            let i = left[k];
            let p = prob * st[i] / rest;
            out[i] += p * pay.get(place).copied().unwrap_or(0.0);
            left.remove(k);
            rec(st, pay, left, p, place + 1, out);
            left.insert(k, i);
        }
    }
    let mut out = vec![0.0; stacks.len()];
    let alive: Vec<usize> = (0..stacks.len()).filter(|&i| stacks[i] > 0.0).collect();
    let mut sub = vec![0.0; alive.len()];
    let st: Vec<f64> = alive.iter().map(|&i| stacks[i]).collect();
    rec(
        &st,
        payouts,
        &mut (0..alive.len()).collect(),
        1.0,
        0,
        &mut sub,
    );
    for (k, &i) in alive.iter().enumerate() {
        out[i] = sub[k];
    }
    // One bust per hand in this game: it takes the next place down.
    for i in 0..stacks.len() {
        if stacks[i] <= 0.0 {
            out[i] = payouts.get(alive.len()).copied().unwrap_or(0.0);
        }
    }
    out
}

/// Heads-up jam/fold at 10bb with a 20bb player at another table and
/// 50/30/20 payouts: CFR must match an independent fictitious-play oracle
/// on the same equity table and ICM prizes, and call tighter than chip EV.
#[test]
fn icm_push_fold_matches_oracle() {
    let eq = table();
    let payouts = [50.0, 30.0, 20.0];
    let base = cfg(serde_json::json!({
        "positions": ["SB", "BB"], "posts": [0.5, 1.0], "stack": 10.0,
        "open_raises": [], "raise_mults": [], "max_raises": 1, "add_allin": true,
        "allin_threshold": 0.85, "realization": "raw"
    }));
    let mut s = PreflopSolver::new(with_icm(base.clone(), &payouts, &[20.0]), eq.clone()).unwrap();
    let mut chip = PreflopSolver::new(base, eq.clone()).unwrap();
    for _ in 0..3000 {
        s.iterate();
        chip.iterate();
    }

    let scale = 40.0 / 100.0;
    let start = brute_icm(&[10.0, 10.0, 20.0], &payouts);
    let u = |st: [f64; 3]| -> [f64; 2] {
        let v = brute_icm(&st, &payouts);
        [(v[0] - start[0]) * scale, (v[1] - start[1]) * scale]
    };
    let sb_fold = u([9.5, 10.5, 20.0]);
    let bb_fold = u([11.0, 9.0, 20.0]);
    let sb_wins = u([20.0, 0.0, 20.0]);
    let bb_wins = u([0.0, 20.0, 20.0]);
    let split = u([10.0, 10.0, 20.0]);
    let split_extra = [
        split[0] - 0.5 * (sb_wins[0] + bb_wins[0]),
        split[1] - 0.5 * (sb_wins[1] + bb_wins[1]),
    ];
    let ties = &equity::TieTable::standard().t;
    let tie_vs_dist = |h: usize, dist: &[f32]| -> f64 {
        (0..NUM_CLASSES)
            .map(|j| dist[j] as f64 * ties[h * NUM_CLASSES + j] as f64)
            .sum()
    };

    let prob: Vec<f64> = (0..NUM_CLASSES).map(|h| class_prob(h) as f64).collect();
    let total: f64 = prob.iter().sum();
    let mut jam_mix = vec![1f64; NUM_CLASSES];
    let mut call_mix = vec![0f64; NUM_CLASSES];
    let (mut jam_margin, mut call_margin) = (vec![0f64; NUM_CLASSES], vec![0f64; NUM_CLASSES]);
    let normalized = |mix: &[f64]| -> Vec<f32> {
        let mut d: Vec<f32> = (0..NUM_CLASSES)
            .map(|j| (prob[j] * mix[j]) as f32)
            .collect();
        let t: f32 = d.iter().sum();
        if t > 0.0 {
            d.iter_mut().for_each(|x| *x /= t);
        }
        d
    };
    for t in 1..=4000u32 {
        let dist = normalized(&jam_mix);
        let mut call_br = vec![0f64; NUM_CLASSES];
        for h in 0..NUM_CLASSES {
            let e = eq.eq_vs_dist(h, &dist) as f64;
            let p_tie = tie_vs_dist(h, &dist);
            call_margin[h] =
                e * bb_wins[1] + (1.0 - e) * sb_wins[1] + p_tie * split_extra[1] - bb_fold[1];
            call_br[h] = f64::from(call_margin[h] > 0.0);
        }
        let p_call = (0..NUM_CLASSES).map(|j| prob[j] * call_mix[j]).sum::<f64>() / total;
        let cdist = normalized(&call_mix);
        let mut jam_br = vec![0f64; NUM_CLASSES];
        for h in 0..NUM_CLASSES {
            let e = eq.eq_vs_dist(h, &cdist) as f64;
            let p_tie = tie_vs_dist(h, &cdist);
            let ev = (1.0 - p_call) * bb_fold[0]
                + p_call * (e * sb_wins[0] + (1.0 - e) * bb_wins[0] + p_tie * split_extra[0]);
            jam_margin[h] = ev - sb_fold[0];
            jam_br[h] = f64::from(jam_margin[h] > 0.0);
        }
        let w = 1.0 / t as f64;
        for h in 0..NUM_CLASSES {
            call_mix[h] += w * (call_br[h] - call_mix[h]);
            jam_mix[h] += w * (jam_br[h] - jam_mix[h]);
        }
    }

    let jam_a = s.nodes[0]
        .actions
        .iter()
        .position(|a| a.kind == "jam")
        .unwrap();
    let bb = s.child(0, jam_a);
    let call_a = s.nodes[bb]
        .actions
        .iter()
        .position(|a| a.kind == "call")
        .unwrap();
    let (sb_avg, bb_avg) = (s.average_strategy(0), s.average_strategy(bb));
    let mut checked = 0;
    for h in 0..NUM_CLASSES {
        if jam_margin[h].abs() > 0.10 {
            let f = sb_avg[jam_a * NUM_CLASSES + h];
            let want = jam_mix[h] > 0.5;
            assert!(
                if want { f > 0.85 } else { f < 0.15 },
                "SB {}: oracle jam={want} margin={:.3}, CFR {f:.3}",
                equity::class_label(h),
                jam_margin[h]
            );
            checked += 1;
        }
        if call_margin[h].abs() > 0.10 {
            let f = bb_avg[call_a * NUM_CLASSES + h];
            let want = call_mix[h] > 0.5;
            assert!(
                if want { f > 0.85 } else { f < 0.15 },
                "BB {}: oracle call={want} margin={:.3}, CFR {f:.3}",
                equity::class_label(h),
                call_margin[h]
            );
            checked += 1;
        }
    }
    assert!(checked > 200, "only {checked} clear decisions");

    let combos = |s: &PreflopSolver, node: usize, a: usize| -> f64 {
        let avg = s.average_strategy(node);
        (0..NUM_CLASSES)
            .map(|h| avg[a * NUM_CLASSES + h] as f64 * prob[h])
            .sum::<f64>()
            / total
    };
    let chip_bb = chip.child(0, jam_a);
    let (icm_call, chip_call) = (combos(&s, bb, call_a), combos(&chip, chip_bb, call_a));
    assert!(
        icm_call < chip_call - 0.05,
        "ICM calls {icm_call:.3} vs chip EV {chip_call:.3}"
    );
}

#[test]
fn final_table_game_solves() {
    let mut c = with_icm(
        cfg(serde_json::json!({
            "positions": ["HJ", "CO", "BTN", "SB", "BB"], "posts": [0, 0, 0, 0.5, 1],
            "stack": 25.0, "stacks": [25.0, 12.0, 40.0, 8.0, 18.0], "ante": 0.125,
            "open_raises": [2.0], "raise_mults": [2.5], "max_raises": 2, "add_allin": true,
            "realization": "balanced"
        })),
        &[40.0, 25.0, 16.0, 11.0, 8.0],
        &[],
    );
    for blockers in [false, true] {
        (c.card_removal, c.folded_cards) = (blockers, blockers);
        let mut s = PreflopSolver::new(c.clone(), table()).unwrap();
        let mut first = None;
        for i in 0..60 {
            s.iterate();
            if i == 5 {
                first = Some(s.br_gaps().iter().sum::<f64>());
            }
        }
        let gaps = s.br_gaps();
        assert!(
            gaps.iter().all(|g| g.is_finite() && *g >= -1e-6),
            "{gaps:?}"
        );
        assert!(
            gaps.iter().sum::<f64>() < first.unwrap(),
            "{gaps:?} vs {first:?}"
        );
        assert!(s.evs().iter().all(|v| v.is_finite()));
    }
}

#[test]
fn icm_saves_use_v6_and_round_trip() {
    let c = with_icm(
        cfg(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 15.0,
            "open_raises": [2.0], "raise_mults": [], "max_raises": 2, "add_allin": true,
            "realization": "raw", "card_removal": true
        })),
        &[50.0, 30.0, 20.0],
        &[12.0],
    );
    let mut s = PreflopSolver::new(c.clone(), table()).unwrap();
    for _ in 0..3 {
        s.iterate();
    }
    let path = std::env::temp_dir().join(format!("gtopen-icm-save-{}.gtop", std::process::id()));
    let path = path.to_str().unwrap();
    s.save_game(path).unwrap();
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[..12], super::super::save::MAGIC_ICM);
    let loaded = PreflopSolver::load_game(path, table()).unwrap();
    assert_eq!(loaded.cfg.icm, c.icm);
    assert!(loaded.icm.is_some());
    assert_eq!(loaded.arena_snapshot(), s.arena_snapshot());
    // A v6 file whose header lost its payouts must not load as chip EV.
    let end = 12 + bytes[12..].iter().position(|&b| b == b'\n').unwrap();
    let mut header: serde_json::Value = serde_json::from_slice(&bytes[12..end]).unwrap();
    header["config"].as_object_mut().unwrap().remove("icm");
    let mut out = bytes[..12].to_vec();
    out.extend(serde_json::to_vec(&header).unwrap());
    out.extend_from_slice(&bytes[end..]);
    std::fs::write(path, out).unwrap();
    assert!(PreflopSolver::load_game(path, table())
        .err()
        .unwrap()
        .contains("v6"));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn icm_config_is_validated() {
    let base = cfg(serde_json::json!({
        "positions": ["SB", "BB"], "posts": [0.5, 1.0], "stack": 10.0,
        "open_raises": [], "raise_mults": [], "max_raises": 1, "add_allin": true
    }));
    let err = |c: PreflopConfig| PreflopSolver::new(c, table()).err().unwrap();
    let mut raked = with_icm(base.clone(), &[1.0], &[]);
    raked.rake_pct = 5.0;
    assert!(err(raked).contains("rake"));
    assert!(err(with_icm(base.clone(), &[], &[])).contains("payout"));
    // a stack of its own for each of 20 players elsewhere, and for too many
    let distinct = |n: usize| -> Vec<f64> { (1..=n).map(|k| k as f64).collect() };
    let twenty = with_icm(base.clone(), &[1.0; 20], &distinct(20));
    assert!(PreflopSolver::new(twenty, table()).is_ok());
    assert!(err(with_icm(base.clone(), &[1.0; 300], &distinct(300))).contains("too large"));
    assert!(err(with_icm(base.clone(), &[1.0], &[0.0])).contains("field"));
    assert!(err(with_icm(base.clone(), &[-1.0], &[])).contains("negative"));
    let mut huge_count = with_icm(base.clone(), &[50.0, 30.0], &[]);
    huge_count.icm.as_mut().unwrap().field_groups = vec![FieldGroup {
        stack: 10.0,
        count: usize::MAX,
    }];
    assert!(err(huge_count).contains("too many"));
    assert!(err(with_icm(base.clone(), &[1e308, 1e308], &[])).contains("finite"));
    assert!(err(with_icm(base.clone(), &[1.0], &[1e308, 1e308])).contains("finite"));
    let huge_total = with_bounties(with_icm(base, &[1e308], &[]), &[1e308, 0.0], 0.0, 0.5);
    assert!(err(huge_total).contains("finite"));
    let bad: Result<PreflopConfig, _> = serde_json::from_value(serde_json::json!({
        "positions": ["SB", "BB"], "posts": [0.5, 1.0], "stack": 10.0,
        "open_raises": [], "raise_mults": [], "icm": {"payouts": [1.0], "feild": [3.0]}
    }));
    assert!(bad.is_err());
}

/// `c` with a bounty on every seat, `elsewhere` on the other tables' players.
fn with_bounties(mut c: PreflopConfig, seats: &[f64], elsewhere: f64, paid: f64) -> PreflopConfig {
    c.icm.as_mut().unwrap().bounties = Some(Bounties {
        start: 0.0,
        seats: seats.to_vec(),
        elsewhere,
        paid,
    });
    c
}

/// The exact two-player table, which the shipped split-pot table belongs to.
fn exact_table() -> Arc<EquityTable> {
    static T: std::sync::OnceLock<Arc<EquityTable>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");
        let path = format!("{root}{}", equity::EXACT_PATH);
        Arc::new(EquityTable::load_or_build_exact(&path))
    })
    .clone()
}

/// BTN opens AA and KK. SB raises, BB calls all-in with KK, BTN jams and SB
/// folds. A raise above 5 creates a side pot only BTN can win. BB still sees
/// six combinations of AA and one of KK in the 15 bb main pot.
#[test]
fn heads_up_blockers_survive_an_uncontested_side_pot() {
    let (aa, kk) = (
        equity::class_index(12, 12, false),
        equity::class_index(11, 11, false),
    );
    let mut reaches = vec![(0..NUM_CLASSES).map(class_prob).collect::<Vec<_>>(); 3];
    reaches[0].fill(0.0);
    reaches[0][aa] = class_prob(aa);
    reaches[0][kk] = class_prob(kk);
    let payouts = [100.0, 60.0, 30.0];
    for bet in [5.0, 5.001, 6.0] {
        let chip = cfg(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0],
            "stack": 20.0, "stacks": [20.0, 20.0, 5.0], "open_raises": [2.5],
            "raise_mults": [bet / 2.5], "max_raises": 3, "add_allin": true,
            "limp": false, "realization": "raw"
        }));
        let bounty = with_bounties(with_icm(chip.clone(), &payouts, &[]), &[5.0; 3], 0.0, 0.5);
        for (mut c, blockers) in [(chip.clone(), false), (chip, true), (bounty, true)] {
            (c.card_removal, c.folded_cards) = (blockers, blockers);
            let s = PreflopSolver::new(c, exact_table()).unwrap();
            let mut chance = [0.0; NUM_CLASSES];
            s.others_reach(2, &reaches, &mut chance);
            let value = |live, bb| {
                let i = s
                    .nodes
                    .iter()
                    .position(|nd| {
                        nd.kind != KIND_ACTION
                            && nd.live == live
                            && nd.invested[2] == bb
                            && (nd.invested[1] - bet).abs() < 1e-8
                    })
                    .unwrap();
                if bb == 5.0 {
                    assert_eq!(s.nodes[i].side_pots.is_empty(), bet == 5.0);
                }
                let mut out = [0.0; NUM_CLASSES];
                s.terminal_value(i, 2, &reaches, &mut out);
                out[kk] as f64 / chance[kk]
            };
            let delta = value(0b101, 5.0) - value(0b001, 1.0);
            let mix = |a: f32, k: f32| {
                let n = if blockers { 6.0 } else { 1.0 };
                (n * a as f64 + k as f64) / (n + 1.0)
            };
            let eq = mix(s.eq.eq(kk, aa), s.eq.eq(kk, kk));
            let expected = if let Some(summary) = s.icm_summary() {
                let ties = &equity::TieTable::standard().t[kk * NUM_CLASSES..];
                let tie = mix(ties[aa], ties[kk]);
                // BB cannot bust either opponent and shares the remaining pool by chips.
                let worth =
                    |bb| brute_icm(&[25.0 + bet - bb, 20.0 - bet, bb], &payouts)[2] + bb / 3.0;
                let win = eq - tie / 2.0;
                let call = win * worth(15.0) + tie * worth(7.5) + (1.0 - win - tie) * worth(0.0);
                (call - worth(4.0)) * summary.bb_per_prize
            } else {
                15.0 * eq - 4.0
            };
            assert!(
                (delta - expected).abs() < 1e-5,
                "bet {bet}: {delta} vs {expected}"
            );
            assert_eq!(delta < 0.0, blockers);
        }
    }
}

/// Heads-up all-ins with bounties, against prizes worked out by hand: a win
/// pays the other player's bounty (half of it now, half on the winner's own
/// head), a loss leaves nothing, and a split pot pays nobody. With and
/// without blockers.
#[test]
fn a_bounty_is_won_with_the_pot_and_never_in_a_split() {
    let (payouts, bounties, field) = ([50.0, 30.0, 20.0], [12.0, 7.0], 20.0);
    let (stack, elsewhere) = (10.0, 9.0);
    for blockers in [false, true] {
        let mut c = with_bounties(
            with_icm(
                cfg(serde_json::json!({
                    "positions": ["SB", "BB"], "posts": [0.5, 1.0], "stack": stack,
                    "open_raises": [], "raise_mults": [], "max_raises": 1, "add_allin": true,
                    "realization": "raw"
                })),
                &payouts,
                &[field],
            ),
            &bounties,
            elsewhere,
            0.5,
        );
        c.card_removal = blockers;
        let s = PreflopSolver::new(c, exact_table()).unwrap();
        // bb per unit of money: 40 bb of chips, 100 of prizes and 28 of bounties
        let (chips, pool) = (2.0 * stack + field, 28.0);
        let scale = chips / (100.0 + pool);
        assert!((s.icm_summary().unwrap().bb_per_prize - scale).abs() < 1e-12);
        let start = brute_icm(&[stack, stack, field], &payouts);
        let worth = |stacks: [f64; 2], left: f64, cash: [f64; 2], p: usize| -> f64 {
            let prize = brute_icm(&[stacks[0], stacks[1], field], &payouts)[p] - start[p];
            (prize + cash[p] + left * stacks[p] / chips - pool * stack / chips) * scale
        };
        let jam = s.nodes[0]
            .actions
            .iter()
            .position(|a| a.kind == "jam")
            .unwrap();
        let bb = s.child(0, jam);
        let call = s.nodes[bb]
            .actions
            .iter()
            .position(|a| a.kind == "call")
            .unwrap();
        let t = s.child(bb, call);
        let w = weights(2);
        let ties = &equity::TieTable::standard().t;
        let deal = super::super::removal::weights();
        let mut out = [0f32; NUM_CLASSES];
        for p in 0..2 {
            let q = 1 - p;
            let mut won = [0.0; 2];
            won[p] = 2.0 * stack;
            let mut lost = [0.0; 2];
            lost[q] = 2.0 * stack;
            let (mut cash, mut paid) = ([0.0; 2], [0.0; 2]);
            cash[p] = bounties[q] / 2.0;
            paid[q] = bounties[p] / 2.0;
            let win = worth(won, pool - bounties[q] / 2.0, cash, p);
            let lose = worth(lost, pool - bounties[p] / 2.0, paid, p);
            let split = worth([stack, stack], pool, [0.0; 2], p);
            assert!(split.abs() < 1e-9 && win > 0.0 && lose < 0.0);
            s.terminal_value(t, p, &w, &mut out);
            for (h, &got) in out.iter().enumerate() {
                let mut want = 0f64;
                for (j, &reach) in w[q].iter().enumerate() {
                    let k = h * NUM_CLASSES + j;
                    let tied = ties[k] as f64;
                    let wins = s.eq.eq(h, j) as f64 - tied / 2.0;
                    let value = wins * win + tied * split + (1.0 - wins - tied) * lose;
                    let deals = if blockers { deal[k] as f64 } else { 1.0 };
                    want += reach as f64 * deals * value;
                }
                assert!(
                    (got as f64 - want).abs() < 2e-5 * want.abs().max(1.0),
                    "blockers {blockers} seat {p} {}: {got} vs {want}",
                    equity::class_label(h)
                );
            }
        }
    }
}

/// Three all-in for different amounts: the short stack's bounty goes with the
/// main pot and the middle one's with the side pot, whoever wins them, and
/// at a final table no money appears or disappears in any hand.
#[test]
fn bounties_follow_the_pot_with_the_last_chips() {
    let bounties = [40.0, 20.0, 8.0, 4.0];
    let stacks = [30.0, 12.0, 6.0, 20.0];
    let payouts = [40.0, 25.0, 15.0, 10.0];
    let c = with_bounties(
        with_icm(
            cfg(serde_json::json!({
                "positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.5, 1.0],
                "stack": 30.0, "stacks": stacks, "open_raises": [], "raise_mults": [],
                "max_raises": 1, "add_allin": true, "realization": "raw"
            })),
            &payouts,
            &[],
        ),
        &bounties,
        0.0,
        0.5,
    );
    let s = PreflopSolver::new(c, exact_table()).unwrap();
    let tables = s.icm.as_ref().unwrap();
    let (chips, pool) = (68.0, 72.0);
    let start_prize = malmuth_harville_groups(&stacks, &[], &payouts).0;
    let (mut three_way, mut splits) = (0, 0);
    let w = weights(4);
    let mut out = [0f32; NUM_CLASSES];
    for (node, nd) in s.nodes.iter().enumerate() {
        if nd.kind == KIND_ACTION {
            continue;
        }
        let term = &tables.terms[tables.index[node] as usize];
        // CO, BTN and SB all in, BB folded
        if nd.live == 0b0111 {
            three_way += 1;
            assert_eq!(term.pots.len(), 2);
            for (won, value) in &term.outcomes {
                let (main, side) = (won[0] as usize, won[1] as usize);
                let mut fin: Vec<f64> = (0..4).map(|i| stacks[i] - nd.invested[i]).collect();
                fin[main] += term.pots[0].0;
                fin[side] += term.pots[1].0;
                let mut cash = [0.0; 4];
                let mut left = pool;
                if main != 2 {
                    cash[main] += bounties[2] / 2.0;
                    left -= bounties[2] / 2.0;
                }
                if main != 1 && side != 1 {
                    cash[side] += bounties[1] / 2.0;
                    left -= bounties[1] / 2.0;
                }
                let prize = icm_after_hand(&stacks, &fin, &[], &payouts).0;
                for i in 0..4 {
                    let money = prize[i] - start_prize[i] + cash[i] + left * fin[i] / chips
                        - pool * stacks[i] / chips;
                    let want = money * chips / (90.0 + pool);
                    assert!((value[i] as f64 - want).abs() < 1e-5, "{won:?} seat {i}");
                }
            }
        }
        for (won, value) in &term.outcomes {
            let sum: f32 = value.iter().sum();
            assert!(sum.abs() < 1e-4, "{won:?}: {sum}");
        }
        // range against range: what every seat gets adds up to nothing
        if nd.live.count_ones() <= 2 {
            splits += usize::from(term.split.is_some());
            let mut sum = 0f64;
            for p in 0..4 {
                s.terminal_value(node, p, &w, &mut out);
                sum += (0..NUM_CLASSES)
                    .map(|h| (w[p][h] * out[h]) as f64)
                    .sum::<f64>();
            }
            assert!(sum.abs() < 1e-4, "node {node}: {sum}");
        }
    }
    assert!(three_way > 0 && splits >= 6, "{three_way} {splits}");
}

/// What a bounty does to the price of a call: a player who covers the all-in
/// needs clearly less equity, because a win busts the other one. One who is
/// covered wins no bounty and only gains what chips are worth in the others'
/// bounties. Both games still solve.
#[test]
fn a_bounty_lowers_the_price_of_a_call_that_can_win_it() {
    let price = |stacks: [f64; 2], bounty: f64| {
        let c = with_bounties(
            with_icm(
                cfg(serde_json::json!({
                    "positions": ["SB", "BB"], "posts": [0.5, 1.0], "stack": 20.0, "stacks": stacks,
                    "open_raises": [], "raise_mults": [], "max_raises": 1, "add_allin": true,
                    "realization": "raw", "card_removal": true
                })),
                &[50.0, 30.0, 20.0],
                &[20.0],
            ),
            &[bounty; 2],
            bounty,
            0.5,
        );
        let mut s = PreflopSolver::new(c, exact_table()).unwrap();
        let act = |s: &PreflopSolver, node: usize, kind: &str| {
            let a = s.nodes[node].actions.iter().position(|a| a.kind == kind);
            s.child(node, a.unwrap())
        };
        let jam = act(&s, 0, "jam");
        let (fold, call) = (act(&s, jam, "fold"), act(&s, jam, "call"));
        let tables = s.icm.as_ref().unwrap();
        let term = |node: usize| &tables.terms[tables.index[node] as usize];
        let end = |winner: usize| {
            let won = |o: &&(Vec<u8>, Vec<f32>)| o.0[0] as usize == winner;
            term(call).outcomes.iter().find(won).unwrap().1[1]
        };
        let (fold, win, lose) = (term(fold).outcomes[0].1[1], end(1), end(0));
        for _ in 0..400 {
            s.iterate();
        }
        let gaps = s.br_gaps();
        assert!(gaps.iter().sum::<f64>() < 0.05, "{gaps:?}");
        (fold - lose) / (win - lose)
    };
    let covering = [0.0, 30.0].map(|b| price([10.0, 20.0], b));
    let covered = [0.0, 30.0].map(|b| price([20.0, 10.0], b));
    eprintln!(
        "equity needed without and with bounties: covering {covering:.3?}, covered {covered:.3?}"
    );
    let (drop, less) = (covering[0] - covering[1], covered[0] - covered[1]);
    assert!(drop > 0.05 && less > 0.0 && less < drop - 0.02);
}

#[test]
fn bounty_settings_are_checked_and_saved() {
    let base = with_icm(
        cfg(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 10.0,
            "open_raises": [], "raise_mults": [], "max_raises": 1, "add_allin": true,
            "realization": "raw"
        })),
        &[50.0, 30.0, 20.0],
        &[],
    );
    let err = |c: PreflopConfig| PreflopSolver::new(c, table()).err().unwrap();
    assert!(err(with_bounties(base.clone(), &[1.0; 2], 0.0, 0.5)).contains("3 players"));
    assert!(err(with_bounties(base.clone(), &[-1.0; 3], 0.0, 0.5)).contains("negative"));
    assert!(err(with_bounties(base.clone(), &[1.0; 3], 0.0, 1.5)).contains("between 0 and 1"));
    let c = with_bounties(base, &[10.0, 5.0, 5.0], 0.0, 1.0);
    let mut s = PreflopSolver::new(c.clone(), table()).unwrap();
    s.iterate();
    // 30 bb of chips over 120 of prizes and bounties
    assert_eq!(s.icm_summary().unwrap().knockout_bb, vec![2.5, 1.25, 1.25]);
    let path = std::env::temp_dir().join(format!("gtopen-bounty-save-{}.gtop", std::process::id()));
    let path = path.to_str().unwrap();
    s.save_game(path).unwrap();
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[..12], super::super::save::MAGIC_BOUNTIES);
    let loaded = PreflopSolver::load_game(path, table()).unwrap();
    assert_eq!(loaded.cfg.icm, c.icm);
    assert_eq!(loaded.arena_snapshot(), s.arena_snapshot());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn icm_pair_odds_sparse_side_matches_direct() {
    let c = with_icm(
        cfg(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 15.0,
            "open_raises": [2.0], "raise_mults": [], "max_raises": 1, "add_allin": true,
            "realization": "raw"
        })),
        &[50.0, 30.0, 20.0],
        &[],
    );
    let s = PreflopSolver::new(c, table()).unwrap();
    let tables = s.icm.as_ref().unwrap();
    // Verify exact 0.5 diagonal and anti-symmetry on tables.bal.
    for h in 0..NUM_CLASSES {
        assert_eq!(tables.bal[h * NUM_CLASSES + h], 0.5);
        for j in 0..NUM_CLASSES {
            let sum = tables.bal[j * NUM_CLASSES + h] + tables.bal[h * NUM_CLASSES + j];
            assert!(
                (sum - 1.0).abs() <= 1e-6,
                "bal[{j},{h}] + bal[{h},{j}] = {sum}"
            );
        }
    }
    let direct = |a: &[f32], b: &[f32]| -> f64 {
        let mut total = 0f32;
        for (j, &db) in b.iter().enumerate() {
            if db == 0.0 {
                continue;
            }
            total += db * super::dot(&tables.bal[j * NUM_CLASSES..(j + 1) * NUM_CLASSES], a);
        }
        total as f64
    };
    let normalize = |mut v: Vec<f32>| -> Vec<f32> {
        let sum: f32 = v.iter().sum();
        if sum > 0.0 {
            for x in &mut v {
                *x /= sum;
            }
        }
        v
    };
    let dense_a = normalize(
        (0..NUM_CLASSES)
            .map(|h| ((h * 7 + 1) % 19 + 1) as f32)
            .collect(),
    );
    let dense_b = normalize(
        (0..NUM_CLASSES)
            .map(|h| ((h * 11 + 3) % 17 + 1) as f32)
            .collect(),
    );
    let sparse_a = normalize(
        (0..NUM_CLASSES)
            .map(|h| if h % 37 == 0 { (h + 1) as f32 } else { 0.0 })
            .collect(),
    );
    let sparse_b = normalize(
        (0..NUM_CLASSES)
            .map(|h| if h % 29 == 3 { (h + 2) as f32 } else { 0.0 })
            .collect(),
    );
    let single = |h: usize| {
        let mut v = vec![0f32; NUM_CLASSES];
        v[h] = 1.0;
        v
    };
    let s0 = single(0);
    let s168 = single(168);
    let zeros = vec![0f32; NUM_CLASSES];
    let cases = [
        (&sparse_a, &dense_b),
        (&dense_a, &sparse_b),
        (&sparse_a, &sparse_b),
        (&dense_a, &dense_b),
        (&s0, &s0),
        (&s0, &s168),
        (&s168, &dense_b),
        (&zeros, &dense_b),
        (&dense_a, &zeros),
    ];
    for (i, (a, b)) in cases.iter().enumerate() {
        let got = PreflopSolver::icm_pair_odds(tables, a, b);
        let want = direct(a, b);
        assert!(
            (got - want).abs() <= 2e-6,
            "case {i}: got {got} vs direct {want}"
        );
    }
}

#[test]
fn needs_odds_bitmask_matches_full_evaluation() {
    let equal = with_icm(
        cfg(serde_json::json!({
            "positions": ["HJ", "CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.0, 0.5, 1.0],
            "stack": 20.0, "ante": 0.125, "open_raises": [2.0], "raise_mults": [2.5],
            "max_raises": 2, "add_allin": true, "limp": true, "realization": "balanced"
        })),
        &[40.0, 25.0, 15.0, 10.0, 10.0],
        &[],
    );
    let equal_bounty = with_bounties(equal.clone(), &[10.0; 5], 0.0, 0.5);
    let unequal = with_bounties(
        with_icm(
            cfg(serde_json::json!({
                "positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.5, 1.0],
                "stack": 25.0, "stacks": [25.0, 8.0, 14.0, 20.0], "ante": 0.125,
                "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 2,
                "add_allin": true, "limp": true, "realization": "raw"
            })),
            &[40.0, 25.0, 15.0, 10.0, 10.0],
            &[12.0],
        ),
        &[15.0, 5.0, 8.0, 12.0],
        10.0,
        0.5,
    );
    for (idx, c) in [equal, equal_bounty, unequal].into_iter().enumerate() {
        let n = c.positions.len();
        let mut s = PreflopSolver::new(c, table()).unwrap();
        let w = weights(n);
        let saved_masks: Vec<u16> = s
            .icm
            .as_ref()
            .unwrap()
            .terms
            .iter()
            .map(|t| t.needs_odds)
            .collect();
        let mut skipped_multi = 0usize;
        for (node, nd) in s.nodes.iter().enumerate() {
            if nd.kind != KIND_POT_SHARE {
                continue;
            }
            let ti = s.icm.as_ref().unwrap().index[node] as usize;
            let mask = saved_masks[ti];
            for p in 0..n {
                let others = nd.live & !(1 << p);
                if others.count_ones() >= 2 && (mask & (1u16 << p)) == 0 {
                    skipped_multi += 1;
                }
            }
        }
        if idx < 2 {
            assert!(
                skipped_multi > 0,
                "case {idx}: expected invariant multi-opponent seats with needs_odds == 0"
            );
        }
        let mut fast = vec![[0f32; NUM_CLASSES]; s.nodes.len() * n];
        for (node, nd) in s.nodes.iter().enumerate() {
            if nd.kind == KIND_ACTION {
                continue;
            }
            for p in 0..n {
                s.terminal_value(node, p, &w, &mut fast[node * n + p]);
            }
        }
        for t in &mut std::sync::Arc::get_mut(s.icm.as_mut().unwrap())
            .unwrap()
            .terms
        {
            t.needs_odds = u16::MAX;
        }
        let mut full = [0f32; NUM_CLASSES];
        for (node, nd) in s.nodes.iter().enumerate() {
            if nd.kind == KIND_ACTION {
                continue;
            }
            for p in 0..n {
                s.terminal_value(node, p, &w, &mut full);
                let got = &fast[node * n + p];
                for h in 0..NUM_CLASSES {
                    assert!(
                        (got[h] - full[h]).abs() <= 1e-5 * (1.0 + full[h].abs()),
                        "case {idx} node {node} seat {p} class {h}: fast {} vs full {}",
                        got[h],
                        full[h]
                    );
                }
            }
        }
    }
}

/// Non-linear ICM without bounties must price two-player all-in split pots
/// identically to an attached all-zero `Bounties` struct, match exact
/// concavity values on a satellite bubble (including folded seats), and skip
/// split tables when payouts are winner-take-all.
#[test]
fn freezeout_icm_split_correction_and_zero_bounty_equivalence() {
    let bubble_base = with_icm(
        cfg(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 10.0,
            "open_raises": [], "raise_mults": [], "max_raises": 1, "add_allin": true,
            "realization": "raw"
        })),
        &[50.0, 50.0],
        &[],
    );
    let side_pot_base = with_icm(
        cfg(serde_json::json!({
            "positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.5, 1.0],
            "stack": 30.0, "stacks": [30.0, 12.0, 6.0, 20.0],
            "open_raises": [], "raise_mults": [], "max_raises": 1, "add_allin": true,
            "realization": "raw"
        })),
        &[40.0, 25.0, 15.0, 10.0],
        &[],
    );

    // 1. Zero-bounty equivalence across freezeout ICM games, with and without blockers.
    for base in [&bubble_base, &side_pot_base] {
        let n = base.positions.len();
        let w = weights(n);
        for blockers in [false, true] {
            let mut none_cfg = base.clone();
            none_cfg.card_removal = blockers;
            let zero_cfg = with_bounties(none_cfg.clone(), &vec![0.0; n], 0.0, 0.0);

            let mut s_none = PreflopSolver::new(none_cfg, exact_table()).unwrap();
            let mut s_zero = PreflopSolver::new(zero_cfg, exact_table()).unwrap();
            let t_none = s_none.icm.as_ref().unwrap();
            let t_zero = s_zero.icm.as_ref().unwrap();
            assert!(
                t_none.has_splits(),
                "freezeout ICM must enable split corrections"
            );
            assert!(t_zero.has_splits());
            assert_eq!(t_none.terms.len(), t_zero.terms.len());
            for (a, b) in t_none.terms.iter().zip(&t_zero.terms) {
                assert_eq!(a.split, b.split);
            }

            let (mut out_none, mut out_zero) = ([0f32; NUM_CLASSES], [0f32; NUM_CLASSES]);
            for node in (0..s_none.nodes.len()).filter(|&i| s_none.nodes[i].kind != KIND_ACTION) {
                for p in 0..n {
                    s_none.terminal_value(node, p, &w, &mut out_none);
                    s_zero.terminal_value(node, p, &w, &mut out_zero);
                    assert_eq!(
                        out_none, out_zero,
                        "blockers {blockers} node {node} seat {p}"
                    );
                }
            }
            for _ in 0..30 {
                s_none.iterate();
                s_zero.iterate();
            }
            assert_eq!(s_none.arena_snapshot(), s_zero.arena_snapshot());
        }
    }

    // 2. Exact satellite bubble check for AA vs AA (BTN folds, SB jams, BB calls).
    // Stacks [10, 10, 10], payouts [50, 50]: start equity = 100/3, scale = 0.3 bb/prize.
    // Win = +5 bb, Lose = -10 bb, Split = 0 bb, Folded BTN = +5 bb on bust / 0 bb on split.
    let s = PreflopSolver::new(bubble_base.clone(), exact_table()).unwrap();
    let pick = |node: usize, kind: &str| {
        let a = s.nodes[node]
            .actions
            .iter()
            .position(|a| a.kind == kind)
            .unwrap();
        s.child(node, a)
    };
    let allin_node = pick(pick(pick(0, "fold"), "jam"), "call");
    let aa = equity::class_index(12, 12, false);
    let mut pure_aa = vec![vec![0f32; NUM_CLASSES]; 3];
    for r in &mut pure_aa {
        r[aa] = 1.0;
    }
    let p_tie = equity::TieTable::standard().t[aa * NUM_CLASSES + aa] as f64;
    let mut out = [0f32; NUM_CLASSES];
    let mut seat_vals = [0f64; 3];
    for (p, slot) in seat_vals.iter_mut().enumerate() {
        s.terminal_value(allin_node, p, &pure_aa, &mut out);
        *slot = out[aa] as f64;
    }
    let want_live = -2.5 * (1.0 - p_tie);
    let want_btn = 5.0 * (1.0 - p_tie);
    assert!(
        (seat_vals[0] - want_btn).abs() < 1e-4,
        "BTN folded EV {} vs {want_btn}",
        seat_vals[0]
    );
    assert!(
        (seat_vals[1] - want_live).abs() < 1e-4 && (seat_vals[2] - want_live).abs() < 1e-4,
        "SB/BB AA vs AA EV {:?} vs {want_live}",
        &seat_vals[1..]
    );
    assert!(
        seat_vals.iter().sum::<f64>().abs() < 1e-4,
        "table EV sum must be zero: {seat_vals:?}"
    );

    // 3. Affine payouts without bounties (winner-take-all, ITM floor + 1st bonus,
    //    and 2-player payouts) are linear in chips: split tables stay off and still
    //    match an attached all-zero Bounties struct.
    for payouts in [vec![100.0], vec![70.0, 30.0, 30.0], vec![50.0, 50.0, 50.0]] {
        let mut affine_cfg = bubble_base.clone();
        affine_cfg.icm.as_mut().unwrap().payouts = payouts;
        let zero_cfg = with_bounties(affine_cfg.clone(), &[0.0; 3], 0.0, 0.0);
        let s_aff = PreflopSolver::new(affine_cfg, exact_table()).unwrap();
        let s_zero = PreflopSolver::new(zero_cfg, exact_table()).unwrap();
        assert!(!s_aff.icm.as_ref().unwrap().has_splits());
        assert!(!s_zero.icm.as_ref().unwrap().has_splits());
    }
    let hu_cfg = with_icm(
        cfg(serde_json::json!({
            "positions": ["SB", "BB"], "posts": [0.5, 1.0], "stack": 10.0,
            "open_raises": [], "raise_mults": [], "max_raises": 1, "add_allin": true,
            "realization": "raw"
        })),
        &[65.0, 35.0],
        &[],
    );
    let s_hu = PreflopSolver::new(hu_cfg, exact_table()).unwrap();
    assert!(!s_hu.icm.as_ref().unwrap().has_splits());
}

/// The `share` strongest hands against any two cards, as reach.
fn strongest(eq: &EquityTable, share: f32) -> Vec<f32> {
    let any: Vec<f32> = (0..NUM_CLASSES).map(class_prob).collect();
    let mut strength = [0f32; NUM_CLASSES];
    eq.eqs_vs_dist(&any, &mut strength);
    let mut order: Vec<usize> = (0..NUM_CLASSES).collect();
    order.sort_by(|&a, &b| strength[b].total_cmp(&strength[a]));
    let (mut reach, mut held) = (vec![0.0; NUM_CLASSES], 0.0);
    for h in order {
        if held < share {
            reach[h] = any[h];
            held += any[h];
        }
    }
    reach
}

/// What seat `p` wins or loses on average at an all-in, in bb of prize money,
/// with really dealt cards: it holds any two, the others still in their `ranges`.
fn dealt_prize(s: &PreflopSolver, node: usize, p: usize, ranges: &[Vec<f32>]) -> f64 {
    const DEALS: usize = 400_000;
    let (nd, tables) = (&s.nodes[node], s.icm.as_ref().unwrap());
    let payouts = &s.cfg.icm.as_ref().unwrap().payouts;
    let start: Vec<f64> = (0..s.n)
        .map(|q| s.cfg.stack_of(q) + s.cfg.ante_of(q))
        .collect();
    let pots = super::pots_of(nd);
    // (of those who go out together whoever had more gets the better place, and
    // those who had the same share theirs)
    let prize = |won: &[u32]| {
        let mut chips: Vec<f64> = start.iter().zip(&nd.invested).map(|(s, i)| s - i).collect();
        for (&(amount, _), who) in pots.iter().zip(won) {
            for q in (0..s.n).filter(|q| who & (1 << q) != 0) {
                chips[q] += amount / who.count_ones() as f64;
            }
        }
        chips.iter_mut().for_each(|x| *x = (*x * 1e9).round() / 1e9);
        if chips[p] > 0.0 {
            return brute_icm(&chips, payouts)[p];
        }
        let out = |q: &usize| chips[*q] <= 0.0;
        let first = (0..s.n).filter(|q| !out(q) || start[*q] > start[p]).count();
        let same = (0..s.n).filter(|q| out(q) && start[*q] == start[p]).count();
        payouts[first..first + same].iter().sum::<f64>() / same as f64
    };
    let combos: Vec<(u64, usize)> = (0..52u8)
        .flat_map(|a| (a + 1..52).map(move |b| (a, b)))
        .map(|(a, b)| {
            (
                1 << a | 1 << b,
                equity::class_index(a / 4, b / 4, a % 4 == b % 4),
            )
        })
        .collect();
    let mut seed = 0x1234_5678_9abc_def1u64;
    let mut below = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (((seed >> 32) * n as u64) >> 32) as usize
    };
    let seats: Vec<usize> = (0..s.n).filter(|q| nd.live & (1 << q) != 0).collect();
    let mut known = std::collections::HashMap::new();
    let (mut total, mut deals) = (0.0, 0);
    while deals < DEALS {
        let (mut used, mut hands) = (0u64, [0u64; 9]);
        let fit = seats.iter().all(|&q| {
            let (cards, class) = loop {
                let hand = combos[below(combos.len())];
                if q == p || ranges[q][hand.1] > 0.0 {
                    break hand;
                }
            };
            let free = used & cards == 0;
            (used, hands[q]) = (used | cards, cards);
            free && class < NUM_CLASSES
        });
        if !fit {
            continue;
        }
        let mut board = 0u64;
        while board.count_ones() < 5 {
            board |= 1 << below(52) & !used;
        }
        let strength = hands.map(|hand| {
            let cards: Vec<u8> = (0..52).filter(|c| (hand | board) & (1 << c) != 0).collect();
            crate::evaluator::evaluate7(&cards)
        });
        let won: Vec<u32> = pots
            .iter()
            .map(|&(_, mask)| {
                let its = || seats.iter().filter(|&q| mask & (1 << q) != 0);
                let best = its().map(|&q| strength[q]).max().unwrap();
                its()
                    .filter(|&&q| strength[q] == best)
                    .map(|q| 1 << q)
                    .sum()
            })
            .collect();
        total += *known.entry(won).or_insert_with_key(|won| prize(won));
        deals += 1;
    }
    (total / deals as f64 - tables.start_equity[p]) * tables.scale
}

/// Shove-or-fold games in which three and more go all in with different stacks,
/// and how often the big blind should call a shove and a call, in percent as the
/// app counts them (of its own hands), by a separate calculation over every way
/// three hands can be dealt. The first two are iseeulie's examples (pull request 680).
fn side_pot_games() -> Vec<(PreflopConfig, Option<f64>)> {
    let game = |stacks: &[f64], ante: f64, bb_ante: f64, payouts: &[f64]| {
        let n = stacks.len();
        let mut posts = vec![0.0; n - 2];
        posts.extend([0.5, 1.0]);
        let seats = &["CO", "BTN", "SB", "BB"][4 - n..];
        let mut c = with_icm(
            cfg(serde_json::json!({
                "positions": seats, "posts": posts,
                "stack": stacks[0], "stacks": stacks, "ante": ante, "bb_ante": bb_ante,
                "open_raises": [], "raise_mults": [], "max_raises": 1, "add_allin": true,
                "realization": "raw", "card_removal": true, "folded_cards": true
            })),
            payouts,
            &[],
        );
        c.stack = stacks.iter().copied().fold(0.0, f64::max);
        c
    };
    vec![
        (
            game(&[4.0, 2.75, 3.875], 0.125, 0.0, &[369.0, 123.0, 88.0]),
            Some(50.2),
        ),
        (
            game(&[4.125, 4.5, 2.375], 0.0, 1.0, &[347.0, 67.0, 40.0]),
            Some(52.3),
        ),
        (
            game(&[10.0, 4.0, 9.0], 0.0, 1.0, &[50.0, 30.0, 20.0]),
            Some(30.9),
        ),
        (
            game(&[6.0, 15.0, 10.0, 3.0], 0.0, 1.0, &[50.0, 30.0, 20.0, 0.0]),
            None,
        ),
        // two who had the same and may go out together
        (
            game(&[12.0, 8.0, 8.0, 5.0], 0.0, 1.0, &[50.0, 30.0, 20.0, 0.0]),
            None,
        ),
    ]
}

/// A seat that loses a side pot has lost it to a hand that has more often won the
/// main pot too, and then the place of whoever had less is left to it. What is
/// still missing is mostly in split pots, which count as part of a win here.
#[test]
fn side_pots_pay_the_prizes_of_really_dealt_hands() {
    let eq = exact_table();
    // before `icm_lost_later` they were up to 0.08, 0.10, 0.19, 0.46 and 0.48 bb off
    for ((c, _), most) in side_pot_games()
        .into_iter()
        .zip([0.06, 0.06, 0.06, 0.17, 0.25])
    {
        let s = PreflopSolver::new(c, eq.clone()).unwrap();
        let shares = [0.45, 0.3, 0.35, 0.25];
        let ranges: Vec<Vec<f32>> = (0..s.n).map(|q| strongest(&eq, shares[q])).collect();
        let all = s
            .nodes
            .iter()
            .position(|nd| nd.kind == KIND_POT_SHARE && nd.live.count_ones() as usize == s.n);
        let node = all.unwrap();
        assert!(s.nodes[node].side_pots.len() > 1);
        for p in 0..s.n {
            let (mut out, mut chance) = ([0f32; NUM_CLASSES], [0f64; NUM_CLASSES]);
            s.terminal_value(node, p, &ranges, &mut out);
            s.reach_chances(p, &ranges, &mut chance);
            let (mut won, mut dealt) = (0.0, 0.0);
            for h in 0..NUM_CLASSES {
                won += class_prob(h) as f64 * out[h] as f64;
                dealt += class_prob(h) as f64 * chance[h];
            }
            let (got, right) = (won / dealt, dealt_prize(&s, node, p, &ranges));
            assert!(
                (got - right).abs() < most,
                "{:?} seat {p}: {got:.3}, not {right:.3}",
                s.cfg.stacks
            );
        }
    }
}

#[test]
fn the_third_player_in_calls_often_enough() {
    let eq = exact_table();
    // they called 39.7, 44.5 and 17.9 times in a hundred before; what the first two
    // still miss is the shared deck's price of a pot for three (three_way.rs)
    for ((c, right), most) in side_pot_games().into_iter().zip([7.5, 8.5, 2.0]) {
        let mut s = PreflopSolver::new(c, eq.clone()).unwrap();
        for _ in 0..500 {
            s.iterate();
        }
        let view = s.node_view(&[1, 1]).unwrap();
        let got = 100.0 * view.actions[1].freq as f64;
        let right = right.unwrap();
        assert!(
            (got - right).abs() < most,
            "{:?}: {got:.1}, not {right}",
            s.cfg.stacks
        );
    }
}

/// Two games alike but for the hands ahead: first to act with a short stack,
/// the next big blind shoves more.
#[test]
fn who_is_about_to_post_shoves_more() {
    let game = cfg(serde_json::json!({
        "positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.5, 1.0],
        "stack": 12.0, "stacks": [4.0, 12.0, 12.0, 11.0], "bb_ante": 1.0,
        "open_raises": [], "raise_mults": [], "max_raises": 1, "add_allin": true,
        "realization": "balanced"
    }));
    let solve = |hands: usize| {
        let mut c = with_icm(game.clone(), &[50.0, 30.0, 20.0], &[]);
        c.icm.as_mut().unwrap().hands_ahead = hands;
        let mut s = PreflopSolver::new(c, table()).unwrap();
        for _ in 0..60 {
            s.iterate();
        }
        s
    };
    let shoves = |s: &PreflopSolver| {
        let fold = s.nodes[0]
            .actions
            .iter()
            .position(|a| a.kind == "fold")
            .unwrap();
        let sigma = s.average_strategy(0);
        let folds = &sigma[fold * NUM_CLASSES..][..NUM_CLASSES];
        1.0 - (0..NUM_CLASSES)
            .map(|h| class_prob(h) * folds[h])
            .sum::<f32>()
    };
    let (plain, ahead) = (solve(0), solve(3));
    let (a, b) = (shoves(&plain), shoves(&ahead));
    assert!(
        b > a + 0.1,
        "shoves {a} of its hands, and {b} looking ahead"
    );
    // The prizes are all there still, whatever comes next: to a twentieth of what
    // the hand changes, where no more than two are all in (the sums are rougher
    // with three).
    let terms = &ahead.icm.as_ref().unwrap().terms;
    for term in terms.iter().filter(|t| t.pots[0].1.count_ones() < 3) {
        for (_, change) in &term.outcomes {
            let most = change.iter().fold(0.0f32, |most, x| most.max(x.abs()));
            let over = change.iter().sum::<f32>();
            assert!(over.abs() < 0.05 * most + 0.01, "{change:?}");
        }
    }
    // and a save keeps it
    let path = std::env::temp_dir().join(format!("gtopen-ahead-{}.gtop", std::process::id()));
    let path = path.to_str().unwrap();
    ahead.save_game(path).unwrap();
    let loaded = PreflopSolver::load_game(path, table()).unwrap();
    std::fs::remove_file(path).ok();
    assert_eq!(loaded.cfg.icm, ahead.cfg.icm);
    assert_eq!(shoves(&loaded), b);
}

/// Three players, three hands ahead, folded to the small blind: how often it
/// shoves, against the same with the next hands counted on real cards, blockers
/// and all (a program of its own, issue 679). Adding the hands up, as for
/// more players, gave 62.6 and 74.2.
#[test]
fn three_players_shove_as_with_the_next_hands_on_real_cards() {
    for (stacks, ante, bb_ante, prizes, right) in [
        ([5.875, 8.875, 3.875], 0.125, 0.0, [100.0, 70.0, 10.0], 70.2),
        ([3.0, 5.0, 8.0], 0.0, 1.0, [100.0, 65.0, 20.0], 64.9),
    ] {
        let game = cfg(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0],
            "stack": stacks[0], "stacks": stacks, "ante": ante, "bb_ante": bb_ante,
            "open_raises": [], "raise_mults": [], "max_raises": 1, "add_allin": true,
            "card_removal": true, "realization": "raw"
        }));
        let mut c = with_icm(game, &prizes, &[]);
        c.icm.as_mut().unwrap().hands_ahead = 3;
        let mut s = PreflopSolver::new(c, table()).unwrap();
        for _ in 0..600 {
            s.iterate();
        }
        let view = s.node_view(&[0]).unwrap();
        let all_in = view.actions.iter().find(|a| a.kind != "fold").unwrap();
        let got = 100.0 * all_in.freq as f64;
        assert!(
            (got - right).abs() < 4.0,
            "{stacks:?}: {got:.1}, not {right}"
        );
    }
}

/// Without the setting a game is written as it always was, and the games the
/// hands ahead do not know are refused.
#[test]
fn hands_ahead_are_checked() {
    let game = |posts: [f64; 3]| {
        cfg(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "posts": posts, "stack": 10.0, "ante": 0.2,
            "open_raises": [], "raise_mults": [], "max_raises": 1, "add_allin": true,
            "realization": "raw"
        }))
    };
    let plain = with_icm(game([0.0, 0.5, 1.0]), &[50.0, 30.0], &[]);
    assert!(!serde_json::to_string(&plain)
        .unwrap()
        .contains("hands_ahead"));
    let refused = |mut c: PreflopConfig, hands: usize| {
        c.icm.as_mut().unwrap().hands_ahead = hands;
        PreflopSolver::new(c, table()).err()
    };
    assert_eq!(refused(plain.clone(), 1), None);
    assert!(refused(plain.clone(), 10).unwrap().contains("at most"));
    let knockout = with_bounties(plain.clone(), &[1.0, 1.0, 1.0], 0.0, 1.0);
    assert!(refused(knockout, 3).unwrap().contains("no bounties"));
    let mut straddled = plain;
    straddled.posts[0] = 2.0;
    straddled.utg_straddle = true;
    assert!(refused(straddled, 3).unwrap().contains("no straddle"));
    let no_blinds = with_icm(game([0.0, 0.0, 0.0]), &[50.0, 30.0], &[]);
    assert!(refused(no_blinds, 3).unwrap().contains("big blind"));
}
