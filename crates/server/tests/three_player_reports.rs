//! Flop reports of a three-player spot over HTTP: the same calls as the
//! two-player ones, with the spot as `three`.

mod mw_server;

use std::time::Duration;

use mw_server::{strategy, Server};
use serde_json::{json, Value};

fn spot() -> Value {
    let row = |bet: &str| json!({"bet": bet, "raise": ""});
    json!({
        "board": "AhKhQh",
        "ranges": ["JJ-77,AKs,QJs,AJo", "JJ,TT,99,AKs,AQs,KQo", "AA,JJ,88,KTs,QJo"],
        "starting_pot": 30, "stacks": [60, 60, 60],
        "sizes": [row("75"), row("75"), row("")], "seats": ["SB", "BB", "BTN"],
    })
}

fn request(name: &str, boards: &[&str], rounds: u32) -> Value {
    json!({
        "name": name, "three": spot(), "boards": boards, "max_iterations": rounds, "target": 1e-6,
    })
}

fn wait(s: &Server, until: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..6000 {
        let st = s.get("/api/reports/status");
        if until(&st) {
            return st;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the report did not get there");
}

fn close(a: &Value, b: f64, eps: f64) -> bool {
    (a.as_f64().unwrap() - b).abs() < eps
}

/// A range's mean over its hands, each counted by how often it is there.
fn mean(node: &Value, p: usize, of: impl Fn(usize, &Value) -> f64) -> f64 {
    let hands = node["players"][p]["hands"].as_array().unwrap();
    let (mut sum, mut mass) = (0.0, 0.0);
    for (i, h) in hands.iter().enumerate() {
        let w = h["reach"].as_f64().unwrap() * h["valid"].as_f64().unwrap();
        if w > 0.0 {
            sum += w * of(i, h);
            mass += w;
        }
    }
    sum / mass
}

#[test]
fn a_flop_report_of_three_players() {
    // A report solves in 16-bit numbers and Browse in full ones where they fit,
    // and after a few rounds the two are not the same solve. This is room for
    // the former only (34 to 37 MB a flop, and 43 to 50 in full).
    let s = Server::start_with("mw-reports", &[("SOLVER_MEM_MB", "40")]);
    let boards = ["AhKhQh", "9s5s2s"];
    // nothing to go by yet, and what is for two players only is refused
    let first = s.post("/api/reports/estimate", request("", &boards, 8));
    assert_eq!(first["flops"], 2);
    assert!(first["estimate"].is_null());
    for (field, value) in [
        ("why", json!(true)),
        ("sweep", json!({"player": 0, "sizes": [50]})),
    ] {
        let mut req = request("no", &boards, 8);
        req[field] = value;
        let (code, why) = s.refused("/api/reports/run", req);
        assert_eq!(code, 400);
        assert!(why.contains("two players only"), "{why}");
    }
    let mut empty = request("no", &boards, 8);
    empty["three"]["ranges"][1] = json!("");
    let (_, why) = s.refused("/api/reports/run", empty);
    assert!(why.contains("BB range"), "{why}");
    let mut side = request("no", &boards, 8);
    side["three"]["side_gains"] = json!([[2, -2], [-2, 2]]);
    let (code, why) = s.refused("/api/reports/run", side);
    assert!(code == 400 && why.contains("side_gains needs 3"), "{why}");
    let (_, why) = s.refused("/api/reports/run", json!({"name": "no"}));
    assert!(why.contains("spot"), "{why}");

    // one runs, the next waits for it and starts on its own
    let run = s.post("/api/reports/queue", request("three", &boards, 8));
    assert_eq!(run["queued"], false);
    let next = s.post("/api/reports/queue", request("next", &["7s7h2s"], 8));
    if next["queued"] == true {
        wait(&s, |st| st["name"] == "next");
    }
    let end = wait(&s, |st| st["running"] == false && st["name"] == "next");
    assert_eq!(end["error"], "");

    let file = s.post("/api/reports/get", json!({"name": "three"}));
    // an older GTOpen looks for `lines: true` and leaves the file alone
    assert_eq!(file["kind"], "three");
    assert_eq!(file["lines"], 3);
    assert_eq!(file["complete"], true);
    assert_eq!(file["spot"]["seats"], json!(["SB", "BB", "BTN"]));
    let flops = file["flops"].as_array().unwrap();
    assert_eq!(flops.len(), 2);
    assert_eq!(flops[0]["players"].as_array().unwrap().len(), 3);
    let library = s.get("/api/reports");
    let entry = library.as_array().unwrap().iter();
    let entry = entry.rev().find(|r| r["name"] == "three").unwrap();
    assert_eq!(entry["lines"], true);
    assert_eq!(entry["summary"]["stacks"], json!([60.0, 60.0, 60.0]));

    // each flop reads as the same flop solved in Browse
    let lines = |line: &str| s.post("/api/reports/lines", json!({"name": "three", "line": line}));
    for (k, board) in boards.iter().enumerate() {
        let mut one = spot();
        one["board"] = json!(board);
        s.post("spot", one);
        s.post(
            "solve",
            json!({"max_iterations": 8, "target_exploit_pct": 1e-6, "engine": "cpu"}),
        );
        while s.get("status")["state"] == "running" {
            std::thread::sleep(Duration::from_millis(20));
        }
        for path in [&[][..], &[0], &[1], &[1, 0]] {
            let steps: Vec<_> = path
                .iter()
                .map(|i| json!({"type": "action", "index": i}))
                .collect();
            let node = s.post("node", json!({"path": steps}));
            let key: Vec<_> = path.iter().map(|i| format!("a{i}")).collect();
            let at = lines(&key.join(","));
            let row = &at["rows"][k];
            assert_eq!(row["board"], *board);
            let who = node["player"].as_u64().unwrap() as usize;
            assert_eq!(row["s"]["actor"], who);
            let play = strategy(&node);
            for (a, f) in row["s"]["freqs"].as_array().unwrap().iter().enumerate() {
                assert!(close(f, mean(&node, who, |i, _| play[i][a]), 2e-3));
            }
            let now = at["history"].as_array().unwrap().last().unwrap();
            for p in 0..3 {
                let folded = node["live"][p] == false;
                assert_eq!(now["out"][p], folded);
                let seat = &row["s"]["players"][p];
                assert_eq!(seat["out"] == true, folded);
                if !folded {
                    let ev = mean(&node, p, |_, h| h["ev"].as_f64().unwrap());
                    assert!(close(&seat["ev"], ev, 0.02), "{board} {seat} {ev}");
                }
            }
        }
    }
    // a turn decision, pooled over its cards
    let turn = lines("a0,a0,a0,c");
    assert_eq!(
        turn["rows"][0]["s"]["turns"][0]["ev"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // now there is a report to go by, for three players only
    let e = s.post("/api/reports/estimate", request("", &boards, 8));
    assert_eq!(e["estimate"]["basis"], "same");
    let row = |bet: &str| json!({"bet": bet, "raise": "", "donk": ""});
    let two = json!({"name": "", "flops": 47, "spot": {
        "board": "AhKhQh", "range_oop": "JJ", "range_ip": "AA", "starting_pot": 30,
        "effective_stack": 60, "oop": [row("75"), row("75"), row("75")],
        "ip": [row("75"), row("75"), row("75")]}});
    assert!(s.post("/api/reports/estimate", two)["estimate"].is_null());

    // STOP keeps the flops that are finished
    let mut long = request("long", &[], 8);
    long.as_object_mut().unwrap().remove("boards");
    long["flops"] = json!(47);
    s.post("/api/reports/run", long);
    wait(&s, |st| st["done"].as_u64().unwrap() >= 2);
    // each flop can be read as soon as it is done
    let so_far = s.post("/api/reports/get", json!({"name": "long"}));
    assert!(!so_far["flops"].as_array().unwrap().is_empty());
    s.post("/api/reports/stop", Value::Null);
    let end = wait(&s, |st| st["running"] == false);
    let kept = s.post("/api/reports/get", json!({"name": "long"}));
    let n = kept["flops"].as_array().unwrap().len();
    assert!((2..47).contains(&n), "{n}");
    assert_eq!(end["done"], n);
    assert_eq!(kept["complete"], false);
    let rows = s.post("/api/reports/lines", json!({"name": "long"}));
    assert_eq!(rows["rows"].as_array().unwrap().len(), n);
}
