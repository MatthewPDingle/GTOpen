//! `SOLVER_GPU=0`, which the servers of these tests have, keeps three-player
//! solves off the card too. Where the user asked for the card the page says why.

mod mw_server;

use mw_server::Server;
use serde_json::json;

#[test]
fn a_card_that_is_switched_off_is_left_alone() {
    let s = Server::start("mw-switched-off");
    s.post(
        "spot",
        json!({
            "board": "Ks9d4c7h2s",
            "ranges": ["AA,KK,AK,QJ,T8s", "QQ-99,AK,KQ,JTs", "KK,TT-77,AQ,65s"],
            "starting_pot": 30, "stacks": [60, 60, 60],
            "sizes": [{"bet": "", "raise": ""}, {"bet": "", "raise": ""}, {"bet": "75", "raise": ""}],
        }),
    );
    let st = s.solve("gpu");
    let why = st["error"].as_str().unwrap_or_default();
    assert_eq!(st["state"], "error", "{st}");
    // (a GTOpen built without an engine for the GPU has another reason)
    let engine = cfg!(any(
        feature = "card",
        all(feature = "metal", target_os = "macos")
    ));
    let said = if engine {
        "switched off (SOLVER_GPU=0)"
    } else {
        "cannot use a GPU"
    };
    assert!(why.contains(said), "{why}");
    let st = s.solve("auto");
    assert_eq!(
        (&st["state"], &st["gpu"], &st["gpu_note"]),
        (&json!("done"), &json!(false), &json!("")),
        "{st}"
    );
}
