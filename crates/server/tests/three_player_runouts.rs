//! Every next card of a three-player solve over HTTP: `/api/mw/runouts`, and
//! the node reads the turn and river reports are made of.

mod mw_server;

use mw_server::{strategy, Server};
use serde_json::{json, Value};

fn at(line: &[usize], cards: &[&str]) -> Vec<Value> {
    let mut steps: Vec<_> = line
        .iter()
        .map(|i| json!({"type": "action", "index": i}))
        .collect();
    steps.extend(cards.iter().map(|c| json!({"type": "card", "card": c})));
    steps
}

/// The acting range's share of each action at a node.
fn freqs(node: &Value) -> Vec<f64> {
    let p = node["player"].as_u64().unwrap() as usize;
    let hands = node["players"][p]["hands"].as_array().unwrap();
    let weight = |h: &Value| h["reach"].as_f64().unwrap() * h["valid"].as_f64().unwrap();
    let mass: f64 = hands.iter().map(weight).sum();
    let play = strategy(node);
    (0..play[0].len())
        .map(|a| {
            let sum: f64 = hands.iter().zip(&play).map(|(h, s)| weight(h) * s[a]).sum();
            sum / mass
        })
        .collect()
}

#[test]
fn every_next_card_over_http() {
    let s = Server::start("mw-runouts");
    let (code, _) = s.refused("runouts", json!({"path": []}));
    assert_eq!(code, 400, "no spot yet");
    let row = |bet: &str| json!({"bet": bet, "raise": ""});
    s.post(
        "spot",
        json!({
            // hearts, diamonds and clubs mirror each other
            "board": "AsKsQs2s", "ranges": ["AA,JJ,AKs,QJs", "KK,JJ,AKs,QJs", "QQ,JJ,AKs"],
            "starting_pot": 30, "stacks": [60, 60, 60],
            "sizes": [row(""), row("75"), row("75")], "seats": ["SB", "BB", "BTN"],
        }),
    );
    s.solve("cpu");
    let line = [0, 0, 0];
    // a lock on one card counts for the cards that mirror it
    let mode = json!({"kind": "range", "freqs": [0, 100]});
    s.post("lock", json!({"path": at(&line, &["7h"]), "mode": mode}));

    let rep = s.post("runouts", json!({"path": at(&line, &[])}));
    assert_eq!(rep["player"], 0);
    assert_eq!(rep["pot"], 30.0);
    let rows = rep["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 48);
    let num = |v: &Value| v.as_f64().unwrap();
    for r in rows {
        let card = r["card"].as_str().unwrap();
        let node = s.post("node", json!({"path": at(&line, &[card])}));
        assert_eq!(node["next"], json!(["action", "action"]));
        for (a, f) in freqs(&node).iter().enumerate() {
            assert!((f - num(&r["freqs"][a])).abs() < 1e-4, "{card}");
        }
        let evs: f64 = r["ev"].as_array().unwrap().iter().map(num).sum();
        assert!((evs - 30.0).abs() < 0.01, "{card}: {evs}");
        let mirrored = card.starts_with('7') && card != "7s";
        assert_eq!(node["locked"], mirrored, "{card}");
        if mirrored {
            assert!((num(&r["freqs"][1]) - 1.0).abs() < 1e-5, "{card} {r}");
        }
    }

    // the strategy alone is the same strategy, without the numbers
    let path = at(&line, &["7d"]);
    let full = s.post("node", json!({"path": path}));
    let light = s.post("node", json!({"path": path, "strategy_only": true}));
    assert_eq!(strategy(&light), strategy(&full));
    assert!(full["players"][1]["hands"][0]["ev"].is_number());
    assert!(light["players"][1]["hands"][0]["ev"].is_null());

    let (code, why) = s.refused("runouts", json!({"path": []}));
    assert!(code == 400 && why.contains("chance"), "{code} {why}");
}
