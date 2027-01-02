//! Saves of three-player solves over HTTP, against a server of their own (the
//! spot is one per program).

mod mw_server;

use mw_server::Server;
use serde_json::{json, Value};

fn river(board: &str) -> Value {
    let none = json!({"bet": "", "raise": ""});
    json!({
        "board": board, "ranges": ["AA", "QQ", "JJ"],
        "starting_pot": 30, "stacks": [60, 60, 60], "sizes": [none, none, none],
    })
}

/// The saves in the list by name, each with the board that opens under it.
fn saves(s: &Server) -> Vec<(String, String)> {
    let list = s.get("saves");
    let open = |save: &Value| {
        let name = save["name"].as_str().unwrap().to_string();
        let opened = s.post("load", json!({ "name": name }));
        let board = opened["tree"]["board"].as_str().unwrap().to_string();
        (name, board)
    };
    let mut all: Vec<_> = list.as_array().unwrap().iter().map(open).collect();
    all.sort();
    all
}

/// Letters outside a to z became dashes, so that two names of one length were
/// one file and the second save took the place of the first.
#[test]
fn a_save_keeps_its_name_in_any_alphabet() {
    let s = Server::start("mw-names");
    let [first, second, third] = ["Ks9d4c7h2s", "Qs8d3c6h2s", "Js7d3c5h2s"];
    for (name, board) in [("가나다", first), ("라마바", second)] {
        s.post("spot", river(board));
        s.post("save", json!({ "name": name }));
    }
    let own = |name: &str, board: &str| (name.to_string(), board.to_string());
    assert_eq!(saves(&s), [own("가나다", first), own("라마바", second)]);

    // a save from then has a name of dashes: it is in the list and opens, and
    // a new one under the name it was given leaves it alone
    let file = |name: &str| s.dir.join(format!("saves/3way/{name}.gtomw"));
    std::fs::rename(file("가나다"), file("---")).unwrap();
    s.post("spot", river(third));
    s.post("save", json!({"name": "가나다"}));
    assert_eq!(
        saves(&s),
        [
            own("---", first),
            own("가나다", third),
            own("라마바", second)
        ]
    );
}
