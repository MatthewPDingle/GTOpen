//! What a prize for 7-2 adds to every terminal on the GPU, against what the CPU's
//! solver makes of the same ranges. Needs a Mac with Apple silicon:
//!
//!     cargo test --release -p solver --features metal --lib seven_deuce_tests
use std::sync::{Arc, OnceLock};

use serde_json::{json, Value};

use super::*;
use crate::preflop::{equity::EquityTable, metal_plan::FOLDED};

fn table() -> Arc<EquityTable> {
    static TABLE: OnceLock<Arc<EquityTable>> = OnceLock::new();
    TABLE
        .get_or_init(|| Arc::new(EquityTable::build(300)))
        .clone()
}

/// `n` seats, 25 bb, `prize` and whatever `changes` says, with the nets' answers
/// where the game has them.
fn game(n: usize, prize: &Value, changes: &Value, model: &str) -> PreflopSolver {
    let mut posts = vec![0.0; n];
    posts[n - 2..].copy_from_slice(&[0.5, 1.0]);
    let mut config = json!({
        "positions": (0..n).map(|i| format!("P{i}")).collect::<Vec<_>>(), "posts": posts,
        "stack": 25.0, "limp": true, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 1,
        "add_allin": true, "rake_pct": 5.0, "rake_cap": 1.5, "no_flop_no_drop": false,
        "realization": "raw", "side_game": prize,
    });
    for (key, value) in changes.as_object().unwrap() {
        config[key] = value.clone();
    }
    let mut s = PreflopSolver::new(serde_json::from_value(config).unwrap(), table()).unwrap();
    assert!(s.realization_note.is_empty(), "{}", s.realization_note);
    s.set_multiway_equity_model(model).unwrap();
    if changes["realization"] == "leafnet" {
        s.refresh_leaf_values().unwrap();
        s.refresh_leaf3_values();
        let (_, _, corrections) = s.leaf_terminals().unwrap();
        assert!(corrections.iter().any(|x| x.abs() > 0.01));
    }
    s
}

fn worst(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).fold(0.0, |worst: f32, (x, y)| {
        // (max() would pass over a NaN)
        assert!(x.is_finite() && y.is_finite());
        worst.max((x - y).abs())
    })
}

/// Every terminal of `s` for every seat, on ranges that differ from seat to seat
/// and from hand to hand, and again with some that hold no hand at all. `plain` is
/// the game without the prize.
fn same_terminals(name: &str, s: &PreflopSolver, plain: &PreflopSolver) {
    let plan = Plan::new(s).unwrap();
    let mut gpu = MetalPreflop::new(s).unwrap();
    let schedule = |prize: bool| Schedule {
        plan: &plan,
        blockers: s.cfg.card_removal,
        folded_cards: s.cfg.folded_cards,
        prize,
    };
    let seats = plan.by_seat.iter().map(|seat| seat.blocks);
    let blocks: Vec<Blocks> = seats.chain([plan.roots]).collect();
    let mut weigh = Vec::new();
    schedule(true).weigh(&blocks, &mut weigh);
    let mut reaches = vec![0f32; plan.reach_blocks * NUM_CLASSES];
    for (i, x) in reaches.iter_mut().enumerate() {
        let (block, h) = (i / NUM_CLASSES, i % NUM_CLASSES);
        *x = class_prob(h) * (1 + (h * 7 + block) % 5) as f32 / 3.0;
    }
    // how far apart in all, as a part of the pot, and in what the prize adds, in bb
    let (mut most, mut most_added) = (0f32, 0f32);
    let (mut largest, mut reached, mut empty) = (0f32, 0, 0);
    for somebody_gone in [false, true] {
        let ranges = reaches.as_chunks_mut::<NUM_CLASSES>().0;
        for (block, range) in ranges.iter_mut().enumerate().skip(s.n) {
            if somebody_gone && block % 5 == 3 {
                range.fill(0.0);
            }
        }
        // SAFETY: nothing is queued.
        unsafe { gpu.work[0].part(0, reaches.len()) }.copy_from_slice(&reaches);
        gpu.run(&weigh, None).unwrap();
        // twice, because a pass has to write over what the last one left
        for p in (0..s.n).chain(0..s.n) {
            let mut values = |prize: bool| -> Vec<f32> {
                let mut ops = Vec::new();
                schedule(prize).price(p, false, &mut ops);
                gpu.run(&ops, None).unwrap();
                gpu.synchronize().unwrap();
                // SAFETY: nothing is queued any more.
                unsafe { gpu.work[3].slice() }.to_vec()
            };
            let (chips, all) = (values(false), values(true));
            let (first, count) = plan.by_seat[p].leaves;
            for leaf in &plan.leaves[first as usize..][..count as usize] {
                let node = leaf.node as usize;
                let held =
                    |&block: &u32| reaches[block as usize * NUM_CLASSES..][..NUM_CLASSES].to_vec();
                let ranges: Vec<_> = plan.sources[node * s.n..][..s.n].iter().map(held).collect();
                match (0..s.n).any(|q| q != p && ranges[q][0] == 0.0) {
                    true => empty += 1,
                    false => reached += 1,
                }
                let at = (leaf.slot & !FOLDED) as usize * NUM_CLASSES;
                let (chips, all) = (&chips[at..][..NUM_CLASSES], &all[at..][..NUM_CLASSES]);
                let of = |s| metal_plan::terminal_value(s, node, p, &ranges);
                let (right_chips, right) = (of(plain), of(s));
                let added = |all: &[f32], chips: &[f32]| -> Vec<f32> {
                    all.iter().zip(chips).map(|(a, c)| a - c).collect()
                };
                let (here, there) = (added(all, chips), added(&right, &right_chips));
                let off = worst(all, &right) / (1.0 + s.nodes[node].pot as f32);
                let off_added = worst(&here, &there);
                assert!(
                    off < 2e-5 && off_added < 5e-5,
                    "{name}, seat {p} at {node}, live {:b}: {off:.1e} of the pot, {off_added:.1e} bb",
                    s.nodes[node].live
                );
                (most, most_added) = (most.max(off), most_added.max(off_added));
                largest = there.iter().fold(largest, |most, x| most.max(x.abs()));
            }
        }
    }
    println!(
        "{name}: {most:.1e} of the pot apart, the prize {most_added:.1e} bb of {largest:.1}; \
         {reached} terminals, {empty} that nobody gets to"
    );
    assert!(empty > 5 && reached > empty, "{empty} of {reached}");
    assert!(largest > 1.0, "{largest}");
}

#[test]
fn a_prize_for_seven_deuce_at_every_terminal() {
    let three = json!({"stacks": [25.0, 4.0, 18.0], "ante": 0.125, "max_raises": 3});
    let four = json!({"stacks": [25.0, 8.0, 15.0, 22.0]});
    let five = json!({"realization": "balanced", "add_allin": false});
    let nets = json!({"stack": 60.0, "realization": "leafnet", "leaf_net": "v4",
        "leaf_net_3p": "v1"});
    // (seats, whether suited 7-2 wins it, whether everyone pays)
    let games = [
        (2, true, true, json!({"max_raises": 3})),
        (2, false, false, json!({"max_raises": 3})),
        (2, false, true, json!({"realization": "calibrated"})),
        (3, true, true, three.clone()),
        (3, true, false, three),
        (4, false, true, four),
        (5, true, true, five),
        (2, true, true, nets.clone()),
        (3, true, true, nets.clone()),
        (4, true, true, nets.clone()),
        (4, false, false, nets),
    ];
    for (n, suited, everyone, mut changes) in games {
        let prize = json!({"kind": "seven_deuce", "amount": 6.0, "suited": suited,
            "everyone": everyone});
        for (blockers, folded_cards, model) in [
            (true, true, "three_way_table_v1"),
            (true, false, "three_way_table_v1"),
            (false, false, "three_way_table_v1"),
            (true, true, "coupled_deck_v1"),
            (true, false, "legacy_product"),
            (false, false, "legacy_product"),
        ] {
            // (these tell pots of three apart, and the last does without that net)
            let three_net = changes.get("leaf_net_3p").is_some();
            if n == 2 && model != "three_way_table_v1" || three_net && model == "legacy_product" {
                continue;
            }
            changes["card_removal"] = json!(blockers);
            changes["folded_cards"] = json!(folded_cards);
            let [s, plain] = [&prize, &Value::Null].map(|prize| game(n, prize, &changes, model));
            let name = format!("{n} seats, {prize}, {changes}, {model}");
            same_terminals(&name, &s, &plain);
        }
    }
}
