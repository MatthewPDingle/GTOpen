//! A file of the user's that is gone by the time it is asked for.

mod mw_server;

use mw_server::Server;
use serde_json::json;

#[test]
fn a_file_that_is_gone_is_named_in_plain_words() {
    let s = Server::start("gone");
    let none = json!({"bet": "", "raise": ""});
    s.post(
        "spot",
        json!({
            "board": "Ks9d4c7h2s", "ranges": ["AA", "QQ", "JJ"],
            "starting_pot": 30, "stacks": [60, 60, 60], "sizes": [none, none, none],
        }),
    );
    let gone = json!({"name": "my flop"});
    for path in [
        "/api/load",
        "/api/mw/load",
        "/api/mw4/load",
        "/api/preflop/load",
        "/api/preflop/profiles/get",
        "/api/reports/get",
        "/api/reports/lines",
    ] {
        let (code, words) = s.refused(path, gone.clone());
        let plain = "\"my flop\" is not there any more";
        assert_eq!((code, words.as_str()), (400, plain), "{path}");
    }
    assert!(s.get("status")["tree"].is_object(), "the open spot is gone");
    // to delete what is gone already is no fault
    for path in [
        "/api/reports/delete",
        "/api/hands/delete",
        "/api/preflop/scenarios/delete",
    ] {
        s.post(path, gone.clone());
    }
}
