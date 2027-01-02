//! A bet and a raise menu per seat in a three-player spot, over HTTP.

mod mw_server;

use mw_server::{strategy, Server};
use serde_json::{json, Value};

fn spot(sizes: (&str, Value)) -> Value {
    let mut spot = json!({
        "board": "Ks9d4c7h2s",
        "ranges": ["AA,KK,AK,QJ,T8s", "QQ-99,AK,KQ,JTs", "KK,TT-77,AQ,65s"],
        "starting_pot": 30, "stacks": [90, 90, 90], "allin_threshold": 100,
        "seats": ["SB", "BB", "BTN"],
    });
    spot[sizes.0] = sizes.1;
    spot
}

fn menu(bet: &str, raise: &str) -> Value {
    json!([{"bet": "", "raise": ""}, {"bet": "", "raise": ""}, {"bet": bet, "raise": raise}])
}

/// The amounts bet or raised to at the end of a line of action indices.
fn amounts(s: &Server, line: &[usize]) -> Vec<f64> {
    let node = s.post("node", at(line));
    let actions = node["actions"].as_array().unwrap();
    let sized = actions
        .iter()
        .filter(|a| a["kind"] == "bet" || a["kind"] == "raise");
    sized.map(|a| a["amount"].as_f64().unwrap()).collect()
}

fn at(line: &[usize]) -> Value {
    let steps: Vec<_> = line
        .iter()
        .map(|i| json!({"type": "action", "index": i}))
        .collect();
    json!({ "path": steps })
}

#[test]
fn a_menu_per_seat_over_http() {
    let s = Server::start("mw-sizes");

    // one menu, sent the old way and as three equal ones: the same tree and
    // the same answer
    let shared = spot(("sizes", menu("50", "a")));
    let info = s.post("spot", shared.clone());
    assert_eq!(s.get("status")["spot_request"]["sizes"], shared["sizes"]);
    s.solve("cpu");
    let play = strategy(&s.post("node", at(&[])));
    let one = menu("50", "a");
    let info2 = s.post("spot", spot(("seat_sizes", json!([one, one, one]))));
    for k in ["nodes", "action_nodes", "entries", "arena_mb"] {
        assert_eq!(info[k], info2[k], "{k}");
    }
    s.solve("cpu");
    assert_eq!(strategy(&s.post("node", at(&[]))), play);
    s.post("save", json!({"name": "same"}));

    // a menu each: the pot is 30, so 50% is 15
    let apart = spot((
        "seat_sizes",
        json!([menu("50", ""), menu("20 100", "3x"), menu("", "a")]),
    ));
    let info3 = s.post("spot", apart.clone());
    assert_ne!(info["nodes"], info3["nodes"]);
    let st = s.get("status");
    assert_eq!(st["spot_request"]["seat_sizes"], apart["seat_sizes"]);
    assert!(st["spot_request"].get("sizes").is_none());
    assert_eq!(amounts(&s, &[]), [15.0], "SB");
    assert_eq!(amounts(&s, &[0]), [6.0, 30.0], "BB after a check");
    assert!(amounts(&s, &[0, 0]).is_empty(), "BTN has no bet");
    assert_eq!(amounts(&s, &[1]), [45.0], "BB raises to 3x");
    assert_eq!(amounts(&s, &[1, 0]), [90.0], "BTN goes all-in");
    assert!(amounts(&s, &[0, 1, 0]).is_empty(), "SB never raises");

    // a refused spot says whose size it is and leaves the loaded one alone
    let bad = json!([menu("50", ""), menu("fifty", ""), menu("", "")]);
    let (code, why) = s.refused("spot", spot(("seat_sizes", bad)));
    assert!(
        code == 400 && why.starts_with("BB river bet"),
        "{code} {why}"
    );
    assert_eq!(s.get("status")["tree"]["nodes"], info3["nodes"]);

    // solve, lock, save, load: menus, locks and strategies come back
    let st = s.solve("cpu");
    assert!(st["exploit_pct"].as_f64().unwrap() <= 0.5, "{st}");
    s.post("save", json!({"name": "unlocked"}));
    let lock = json!({"path": [], "mode": {"kind": "range", "freqs": [50, 50]}});
    s.post("lock", lock);
    let st = s.solve("cpu");
    assert_eq!(st["state"], "done", "{st}");
    let play = strategy(&s.post("node", at(&[0])));
    s.post("save", json!({"name": "apart"}));
    let st = s.post("load", json!({"name": "same"}));
    assert_eq!(
        st["spot_request"]["sizes"][2],
        json!({"bet": "50", "raise": "a"})
    );
    let st = s.post("load", json!({"name": "apart"}));
    assert_eq!(st["spot_request"]["seat_sizes"], apart["seat_sizes"]);
    assert_eq!(st["tree"]["nodes"], info3["nodes"]);
    assert_eq!(s.get("locks").as_array().unwrap().len(), 1);
    // a save keeps the play to about a tenth of a percent
    let back = strategy(&s.post("node", at(&[0])));
    assert_eq!(back.len(), play.len());
    for (x, y) in back.iter().flatten().zip(play.iter().flatten()) {
        assert!((x - y).abs() < 0.002, "{x} was {y}");
    }

    // the first line of a file says which it is: an older GTOpen opens the
    // one with a menu for all, and refuses the others. After a lock the play
    // from before it is in there too
    let line = |name: &str| {
        let file = std::fs::read(s.dir.join(format!("saves/3way/{name}.gtomw"))).unwrap();
        String::from_utf8_lossy(&file[..7]).into_owned()
    };
    assert_eq!(line("same"), "GTOMWT\n");
    assert_eq!(line("unlocked"), "GTOMWM\n");
    assert_eq!(line("apart"), "GTOMWU\n");

    // "Play as model" for BB, who has two bets and a raise of their own: the
    // model holds BB's decisions, the others answer it, and a save keeps it
    // beside the lock from before
    let nit = json!({"cbet": [30, 25, 20], "fold_to_bet": [75, 75, 75], "raise_bet": 3, "donk": 5});
    let model = json!({"player": 1, "stats": nit, "aggressor": 2, "name": "Nit"});
    let out = s.post("profile_locks", model);
    let held = out["locked"].as_u64().unwrap();
    assert!(held > 0, "{out}");
    assert_eq!(out["history"]["profile_players"], json!([1]));
    let st = s.solve("cpu");
    assert_eq!(st["state"], "done", "{st}");
    s.post("save", json!({"name": "model"}));
    assert_eq!(line("model"), "GTOMWU\n");
    s.post("spot", shared);
    let st = s.post("load", json!({"name": "model"}));
    assert_eq!(st["spot_request"]["seat_sizes"], apart["seat_sizes"]);
    let list = s.get("locks/list");
    assert_eq!(list["profile"], json!([0, held, 0]));
    assert_eq!(list["locks"].as_array().unwrap().len(), 1);
}
