//! WHY for a three-player solve, over HTTP.

mod mw_server;

use mw_server::{strategy, Server};
use serde_json::{json, Value};

fn spot(board: &str, stack: u32, turn_raise: &str) -> Value {
    let sizes = ["", turn_raise, ""].map(|raise| json!({"bet": "60", "raise": raise}));
    json!({
        "board": board,
        "ranges": ["AA,KK,AK,QJ,T8s", "QQ-99,AK,KQ,JTs", "KK,TT-77,AQ,65s"],
        "starting_pot": 30, "stacks": [stack, stack, stack], "sizes": sizes,
        "seats": ["SB", "BB", "BTN"],
    })
}

/// The question at `path`, every hand labelled by its first card's rank.
fn ask(s: &Server, path: &[usize]) -> Value {
    let path: Vec<Value> = path
        .iter()
        .map(|index| json!({"type": "action", "index": index}))
        .collect();
    let node = s.post("node", json!({"path": path}));
    let label = |h: &Value| "23456789TJQKA".find(&h["combo"].as_str().unwrap()[..1]);
    let of = |p: usize| -> Vec<_> {
        let hands = node["players"][p]["hands"].as_array().unwrap();
        hands.iter().map(label).collect()
    };
    json!({"path": path, "groups": [of(0), of(1), of(2)]})
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("{v}"))
}

#[test]
fn why_over_http() {
    let s = Server::start("mw-why");
    let nothing = json!({"path": [], "groups": [[], [], []]});
    let (code, why) = s.refused("why", nothing.clone());
    assert_eq!((code, why.as_str()), (400, "no 3-way spot built yet"));
    s.post("spot", spot("Ks9d4c7h", 60, "a"));
    let (code, why) = s.refused("why", nothing.clone());
    assert!(code == 400 && why.contains("not solved yet"), "{why}");
    s.solve("cpu");

    // BTN after two checks: with everybody in there are four ways it can go
    let q = ask(&s, &[0, 0]);
    let view = s.post("why", q.clone());
    assert_eq!(
        (&view["player"], &view["base"], &view["target"]),
        (&json!(2), &json!(0), &json!(1))
    );
    let folds: Vec<&Value> = view["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| &g["folds"])
        .collect();
    assert_eq!(
        folds,
        [&json!([0, 1]), &json!([0]), &json!([1]), &json!([])]
    );
    // every hand's groups add up to what its best replies are worth
    let best = s.post("exploit", json!({"path": q["path"], "exploiter": 2}));
    let hands = view["hands"].as_array().unwrap();
    let plays = strategy(&s.post("node", json!({"path": q["path"]})));
    assert_eq!(hands.len(), plays.len());
    for ((h, b), play) in hands
        .iter()
        .zip(best["hands"].as_array().unwrap())
        .zip(plays)
    {
        assert_eq!(h["combo"], b["combo"]);
        assert_eq!([num(&h["base_freq"]), num(&h["freq"])], play[..]);
        let groups = h["groups"].as_array().unwrap();
        let sum = |k: &str| groups.iter().map(|g| num(&g[k])).sum::<f64>();
        assert!((sum("often") - 1.0).abs() < 1e-4, "{h}");
        assert!((sum("gain") - num(&h["gain"])).abs() < 1e-3, "{h}");
        let gap = num(&b["evs"][1]) - num(&b["evs"][0]);
        assert!((gap - num(&h["gain"])).abs() < 2e-3, "{h} {b}");
    }
    let rest = s.get("why/progress");
    assert!(
        rest["running"] == false && rest["done"] == rest["total"],
        "{rest}"
    );
    assert!(num(&rest["total"]) > 0.0);
    // the same question again is remembered: nothing is counted for it
    assert_eq!(s.post("why", q.clone()), view);

    // what cannot be split says so
    let (_, why) = s.refused("why", json!({"path": q["path"], "groups": [[], [], []]}));
    assert!(why.contains("label every hand"), "{why}");
    let mut other = q.clone();
    other["target"] = json!(0);
    let (_, why) = s.refused("why", other);
    assert!(why.contains("must be the louder of the two"), "{why}");
    // (against an all-in there is nothing to raise with)
    let (_, why) = s.refused("why", ask(&s, &[1, 2]));
    assert!(why.contains("no bet or raise"), "{why}");

    // SB never bets after this lock, so nothing behind his bet is solved
    let lock = json!({"path": [], "mode": {"kind": "range", "freqs": [98, 2]}});
    s.post("lock", lock);
    let (code, why) = s.refused("why", q.clone());
    assert!(code == 400 && why.contains("Solve again"), "{code} {why}");
    s.solve("cpu");
    for path in [&[][..], &[1]] {
        let (code, why) = s.refused("why", ask(&s, path));
        assert_eq!(code, 400);
        assert!(
            why.starts_with("Nothing after \"Bet ")
                && why.contains("on the turn is solved: SB takes it only 2.0% of the time.")
                && why.len() <= 500, // the page cuts longer ones off (MAX_DETAIL in api.js)
            "{why}"
        );
    }
    assert_ne!(s.post("why", q.clone()), view, "the new answer is split");
    let endless = json!({"max_iterations": 100000000, "target_exploit_pct": 0});
    s.post("solve", endless);
    let (code, why) = s.refused("why", q);
    assert!(code == 409 && why.contains("a solve is running"), "{why}");
    s.post("stop", Value::Null);
}

#[test]
fn a_newer_question_and_a_new_solve_end_the_one_being_worked_on() {
    let s = Server::start("mw-why-turns");
    // (a flop takes many turns)
    s.post("spot", spot("Ks9d4c", 40, ""));
    let brief = json!({"max_iterations": 5, "target_exploit_pct": 0, "engine": "cpu"});
    s.post("solve", brief.clone());
    while s.get("status")["state"] == "running" {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let [first, second] = [ask(&s, &[]), ask(&s, &[0])];
    let ended_by = |next: &dyn Fn()| {
        std::thread::scope(|sc| {
            let old = sc.spawn(|| s.refused("why", first.clone()));
            while !old.is_finished() && s.get("why/progress")["running"] == false {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            // the page can still browse meanwhile
            s.post("node", json!({"path": []}));
            next();
            old.join().unwrap()
        })
    };
    let (code, why) = ended_by(&|| assert_eq!(s.post("why", second.clone())["player"], 1));
    assert!(code == 409 && why.contains("newer request"), "{why}");
    // so does one whose answer is remembered, and then nothing is under way
    let (code, _) = ended_by(&|| assert_eq!(s.post("why", second.clone())["player"], 1));
    assert_eq!(code, 409);
    assert_eq!(s.get("why/progress")["running"], false);
    let (code, why) = ended_by(&|| {
        s.post("solve", brief.clone());
    });
    assert!(code == 409 && why.contains("strategies changed"), "{why}");
}
