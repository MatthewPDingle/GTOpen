//! Practice hands from a three-player solve, over HTTP.

mod mw_server;

use mw_server::{strategy, Server};
use serde_json::{json, Value};

fn turn(stacks: [u32; 3]) -> Value {
    json!({
        "board": "Ks9d4c7h",
        "ranges": ["AA,KK,AK,QJ,T8s", "QQ-99,AK,KQ,JTs", "KK,TT-77,AQ,65s"],
        "starting_pot": 30, "stacks": stacks, "rake_pct": 5, "rake_cap": 3,
        "sizes": [{"bet": "", "raise": ""}, {"bet": "60", "raise": ""}, {"bet": "60", "raise": "a"}],
        "seats": ["SB", "BB", "BTN"],
    })
}

/// The hand `cards` of the player to act, in a node's or an exploit's list.
fn hand<'a>(hands: &'a Value, cards: &str) -> &'a Value {
    let same = |h: &&Value| h["combo"] == cards;
    hands.as_array().unwrap().iter().find(same).unwrap()
}

/// Equal lists of numbers, to a float's own accuracy.
fn same(a: &Value, b: &Value) {
    let read = |v: &Value| serde_json::from_value::<Vec<Option<f64>>>(v.clone()).unwrap();
    let (x, y) = (read(a), read(b));
    let near = |(x, y): (&Option<f64>, &Option<f64>)| match (x, y) {
        (Some(x), Some(y)) => (x - y).abs() <= 1e-6 * (1.0 + y.abs()),
        _ => x == y,
    };
    assert!(x.len() == y.len() && x.iter().zip(&y).all(near), "{a} {b}");
}

/// A decision of a deal says what `/node` and `/exploit` say of those cards.
fn check(s: &Server, d: &Value, hero: usize, cards: &str) {
    let node = s.post("node", json!({"path": d["path"]}));
    let best = s.post("exploit", json!({"path": d["path"], "exploiter": hero}));
    assert_eq!(node["player"], hero);
    for k in ["street", "board", "pot", "actions"] {
        assert_eq!(d[k], node[k], "{k}");
    }
    let live = node["live"].as_array().unwrap();
    let still_in = live.iter().filter(|l| l.as_bool() == Some(true)).count();
    assert_eq!(d["players"], still_in);
    let h = hand(&node["players"][hero]["hands"], cards);
    same(&d["mine"], &h["strategy"]);
    same(&d["evs"], &hand(&best["hands"], cards)["evs"]);
    same(&json!([d["eq"]]), &json!([h["eq"]]));
    assert_eq!(d["unpriced"], false);
    let n = d["actions"].as_array().unwrap().len();
    for k in ["freqs", "evs", "folds", "ends"] {
        assert_eq!(d[k].as_array().unwrap().len(), n, "{k}");
    }
    let all: f64 = serde_json::from_value::<Vec<f64>>(d["freqs"].clone())
        .unwrap()
        .iter()
        .sum();
    assert!((all - 1.0).abs() < 1e-4);
}

fn act(s: &Server, deal: &Value, d: &Value, chosen: usize) -> Value {
    let body = json!({
        "solve": deal["solve"], "path": d["path"], "hero": deal["hero"],
        "cards": deal["cards"], "chosen": chosen,
    });
    s.post("practice/act", body)
}

/// WHY for an answer, against every other action that has solved play behind
/// it; each split's parts add up to the difference of the two values shown.
/// An answer without such play is refused in words (`false`).
fn check_why(s: &Server, deal: &Value, d: &Value, cards: &str, chosen: usize) -> bool {
    let body = json!({"solve": deal["solve"], "path": d["path"], "cards": cards, "chosen": chosen});
    let num = |v: &Value| v.as_f64().unwrap_or_else(|| panic!("{v} in {d}"));
    let solved = |a: usize| d["actions"][a]["kind"] == "fold" || num(&d["freqs"][a]) >= 0.05;
    let others = 0..d["actions"].as_array().unwrap().len();
    let others: Vec<usize> = others.filter(|&a| a != chosen && solved(a)).collect();
    if !solved(chosen) {
        let (code, why) = s.refused("practice/why", body);
        assert!(code == 400 && why.starts_with("Nothing after"), "{why}");
        return false;
    }
    let reply = s.post("practice/why", body);
    // (there, and null: the page takes one that is missing for an old check)
    assert_eq!(reply.get("why"), Some(&Value::Null));
    let whys = reply["whys"].as_array().unwrap();
    assert_eq!(whys.len(), others.len(), "{d} {reply}");
    for (w, other) in whys.iter().zip(others) {
        let [base, target] = [chosen.min(other), chosen.max(other)];
        assert_eq!((&w["base"], &w["target"]), (&json!(base), &json!(target)));
        let hands = w["hands"].as_array().unwrap();
        assert_eq!((hands.len(), &hands[0]["combo"]), (1, &json!(cards)));
        let parts = hands[0]["groups"].as_array().unwrap();
        let gain: f64 = parts.iter().map(|g| num(&g["gain"])).sum();
        let gap = num(&d["evs"][target]) - num(&d["evs"][base]);
        assert!((gain - gap).abs() < 2e-3, "{gap}: {w}");
    }
    true
}

#[test]
fn practice_over_http() {
    let s = Server::start("mw-practice");
    let (code, why) = s.refused("practice/deal", json!({}));
    assert_eq!(
        (code, why.as_str()),
        (
            400,
            "No solve of three players is open. Open or solve one, then practice against it."
        )
    );
    s.post("spot", turn([40, 60, 60]));
    let (code, why) = s.refused("practice/deal", json!({}));
    assert!(code == 400 && why.contains("not solved yet"), "{why}");
    s.solve("cpu");
    for body in [json!({"seat": 3}), json!({"street": 3})] {
        assert_eq!(s.refused("practice/deal", body).0, 400);
    }

    // hands of every seat from their first decision to their end
    let mut ends = std::collections::HashMap::new();
    let mut refused = 0;
    for n in 0..45usize {
        let hero = n % 3;
        let street = 1 + n % 2;
        let ask = json!({"seat": hero, "street": street, "close": n % 5 == 0});
        let deal = s.post("practice/deal", ask);
        assert_eq!(deal["hero"], hero);
        assert_eq!(deal["stacks"], json!([40.0, 60.0, 60.0]));
        assert_eq!(deal["positions"], json!(["SB", "BB", "BTN"]));
        assert!(deal["decision"]["street"].as_u64().unwrap() >= street as u64);
        let cards = deal["cards"][hero].as_str().unwrap();
        let mut d = deal["decision"].clone();
        let end = loop {
            check(&s, &d, hero, cards);
            for chosen in 0..d["actions"].as_array().unwrap().len() {
                refused += usize::from(!check_why(&s, &deal, &d, cards, chosen));
            }
            // an answer the solve makes: the first, or the last there is
            let freqs: Vec<f64> = serde_json::from_value(d["freqs"].clone()).unwrap();
            let mut made = (0..freqs.len()).filter(|&a| freqs[a] >= 0.05);
            let chosen = if n % 4 == 0 {
                made.next()
            } else {
                made.next_back()
            };
            let out = act(&s, &deal, &d, chosen.unwrap());
            if out["end"].is_object() {
                break out;
            }
            d = out["decision"].clone();
        };
        let kind = end["end"]["kind"].as_str().unwrap().to_string();
        let node = s.post("node", json!({"path": end["path"]}));
        if kind != "out" {
            let won: Vec<f64> = serde_json::from_value(end["end"]["won"].clone()).unwrap();
            let mut put: Vec<f64> = serde_json::from_value(node["put"].clone()).unwrap();
            put.sort_by(f64::total_cmp);
            // the pot that was called, less the rake of 5%, 3 at most
            let pot = put[0] + 2.0 * put[1];
            let paid: f64 = won.iter().sum();
            assert!((paid - (pot - (0.05 * pot).min(3.0))).abs() < 1e-3, "{end}");
        }
        *ends.entry(kind).or_insert(0) += 1;
    }
    for kind in ["out", "fold", "showdown"] {
        assert!(ends.contains_key(kind), "{ends:?}");
    }
    assert!(refused > 0, "no answer was too rare for WHY");

    // a drill: every hand stands at the decision asked for
    let line = |acts: &[usize]| -> Value {
        acts.iter()
            .map(|i| json!({"type": "action", "index": i}))
            .collect()
    };
    let at = line(&[0, 0]);
    let drill = |path: &Value| s.post("node", json!({"path": path}))["drill"].clone();
    assert_eq!((drill(&json!([])), drill(&at)), (json!(true), json!(true)));
    assert_eq!(drill(&line(&[0, 0, 0])), false, "a card comes next");
    let mut solve = Value::Null;
    let mut dealt = std::collections::HashSet::new();
    for n in 0..12 {
        // (the seat and street do not count beside a path)
        let ask = json!({"path": at, "solve": solve, "close": n % 3 == 0, "seat": 0, "street": 2});
        let deal = s.post("practice/deal", ask);
        assert_eq!((&deal["path"], &deal["hero"]), (&at, &json!(2)));
        check(&s, &deal["decision"], 2, deal["cards"][2].as_str().unwrap());
        dealt.insert(deal["cards"].to_string());
        solve = deal["solve"].clone();
    }
    assert!(dealt.len() > 6);
    // Browse knows the solve by the same name, so its first drill hand is one of it too
    assert_eq!(s.post("node", json!({"path": at}))["solve"], solve);
    let (code, why) = s.refused("practice/deal", json!({"path": at, "solve": "x"}));
    assert!(code == 400 && why.starts_with("Another spot"), "{why}");

    // a lock is dealt and graded as soon as it is set, without a solve: the
    // prices kept from before it are not used
    let first = s.post("practice/deal", json!({"seat": 0, "street": 1}));
    assert_eq!(first["path"], json!([]));
    let lock = json!({"path": [{"type": "action", "index": 1}], "mode": {"kind": "range", "freqs": [100, 0]}});
    s.post("lock", lock);
    let deal = s.post("practice/deal", json!({"seat": 0, "street": 1}));
    check(&s, &deal["decision"], 0, deal["cards"][0].as_str().unwrap());
    let node = s.post("node", json!({"path": [{"type": "action", "index": 1}]}));
    assert!(strategy(&node).iter().all(|x| x[0] == 1.0));
    // a drill waits until the solve knows the lock
    assert_eq!(drill(&json!([])), false);
    let (code, why) = s.refused("practice/deal", json!({"path": []}));
    assert!(code == 400 && why.contains("solve again"), "{why}");
    s.solve("cpu");
    assert_eq!(drill(&json!([])), true);
    // the second player never calls now, so nothing is dealt behind a call
    let called = line(&[1, 1]);
    assert_eq!(drill(&called), false);
    let (code, why) = s.refused("practice/deal", json!({"path": called}));
    assert!(code == 400 && why.contains("hardly ever gets"), "{why}");

    // wrong answers are refused
    for (k, v) in [
        ("hero", json!(1)),
        ("chosen", json!(9)),
        ("solve", json!("x")),
    ] {
        let mut body = json!({
            "solve": deal["solve"], "path": [], "hero": 0, "cards": deal["cards"], "chosen": 0,
        });
        body[k] = v;
        assert_eq!(s.refused("practice/act", body).0, 400, "{k}");
    }
    // so is a card that lies in two places: in two hands, on the board the
    // spot begins with, or on the river that came since
    let river = json!([
        {"type": "action", "index": 0}, {"type": "action", "index": 0}, {"type": "action", "index": 0},
        {"type": "card", "card": "8s"},
    ]);
    for (path, cards, why) in [
        (json!([]), ["AhAd", "AdKd", "7s7d"], "share a card"),
        (json!([]), ["AhAd", "KsKd", "7s7d"], "with the board"),
        (river, ["Ts8s", "JhTh", "7s7d"], "with the board"),
    ] {
        let body =
            json!({"solve": deal["solve"], "path": path, "hero": 0, "cards": cards, "chosen": 0});
        let (code, says) = s.refused("practice/act", body);
        assert!(code == 400 && says.contains(why), "{says}");
    }
    // and a WHY that asks for something that is not there
    let asked = json!({"solve": deal["solve"], "path": [], "cards": deal["cards"][0], "chosen": 0});
    for (k, v) in [
        ("cards", json!("2c2d")),
        ("chosen", json!(9)),
        ("solve", json!("x")),
    ] {
        let mut body = asked.clone();
        body[k] = v;
        assert_eq!(s.refused("practice/why", body).0, 400, "{k}");
    }
    // the hand cannot go on in another spot, and a drill does not begin in one
    s.post("spot", turn([60, 60, 60]));
    s.solve("cpu");
    let (code, why) = s.refused("practice/deal", json!({"path": at, "solve": solve}));
    assert!(code == 400 && why.starts_with("Another spot"), "{why}");
    let body =
        json!({"solve": deal["solve"], "path": [], "hero": 0, "cards": deal["cards"], "chosen": 0});
    let (code, why) = s.refused("practice/act", body);
    assert!(code == 400 && why.starts_with("Another spot"), "{why}");
    let (code, why) = s.refused("practice/why", asked);
    assert!(code == 400 && why.starts_with("Another spot"), "{why}");

    // a seat that plays a player model is not dealt: there is no answer to
    // learn in it. Any seat is one of the two others, and what was worked out
    // for them before the model is not used
    let before = s.post("practice/deal", json!({"seat": 0, "street": 1}));
    assert_eq!(before["path"], json!([]));
    let stats =
        json!({"cbet": [40, 40, 40], "fold_to_bet": [15, 15, 15], "raise_bet": 2, "donk": 10});
    s.post(
        "profile_locks",
        json!({"player": 2, "stats": stats, "aggressor": 2}),
    );
    let (code, why) = s.refused("practice/deal", json!({"seat": 2, "street": 1}));
    assert!(code == 400 && why.contains("player model"), "{why}");
    let mut seats = [0; 3];
    for _ in 0..20 {
        let deal = s.post("practice/deal", json!({"street": 1}));
        let hero = deal["hero"].as_u64().unwrap() as usize;
        let cards = deal["cards"][hero].as_str().unwrap();
        check(&s, &deal["decision"], hero, cards);
        seats[hero] += 1;
    }
    assert!(seats[2] == 0 && seats[0] > 0 && seats[1] > 0, "{seats:?}");
}
