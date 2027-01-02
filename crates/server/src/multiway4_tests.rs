//! Exercise the public JSON routes, including real session replacement.
//! Tighter budgets are per-router; no process-wide test environment changes.
use super::*;
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use serde_json::{json, Value};
use solver::multiway4::Mw4Solver;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tower::ServiceExt;

pub(super) fn routes(app: &Arc<AppState>, max_nodes: usize, mb: f64) -> Router {
    Router::new()
        .route("/api/spot", post(build_spot))
        .route("/api/load", post(load_solve))
        .route("/api/save", post(save_solve))
        .route("/api/solve", post(start_solve))
        .route("/api/status", get(get_status))
        .route("/api/saves", get(saves::solves))
        .merge(multiway_api::routes())
        .merge(multiway4_api::routes_with_limits(max_nodes, mb))
        .with_state(app.clone())
}

pub(super) fn river() -> Value {
    json!({
        "board":"Ks9d4c2h8d", "dead":"3s",
        "ranges":["AA,76s","QQ,JTs","JJ,87s","TT,65s"],
        "starting_pot":20, "stacks":[12,18,32,32],
        "seats":["SB","BB","CO","BTN"],
        "sizes":[{"bet":"","raise":""},{"bet":"","raise":""},{"bet":"50","raise":""}],
        "max_raises":0, "allin_threshold":85
    })
}

pub(super) fn actions(indices: &[usize]) -> Vec<Value> {
    indices
        .iter()
        .map(|i| json!({"type":"action","index":i}))
        .collect()
}

async fn call(router: &Router, path: &str, body: Option<Value>, status: StatusCode) -> Value {
    let request = match body {
        Some(data) => Request::post(path)
            .header("content-type", "application/json")
            .body(Body::from(data.to_string())),
        None => Request::get(path).body(Body::empty()),
    }
    .unwrap();
    let reply = router.clone().oneshot(request).await.unwrap();
    let code = reply.status();
    let bytes = to_bytes(reply.into_body(), 16 << 20).await.unwrap();
    assert_eq!(code, status, "{path}: {}", String::from_utf8_lossy(&bytes));
    if code.is_success() {
        serde_json::from_slice(&bytes).unwrap()
    } else {
        Value::String(String::from_utf8(bytes.to_vec()).unwrap())
    }
}

pub(super) async fn read(r: &Router, path: &str) -> Value {
    call(r, path, None, StatusCode::OK).await
}

pub(super) async fn send(r: &Router, path: &str, data: Value) -> Value {
    call(r, path, Some(data), StatusCode::OK).await
}

async fn bad(r: &Router, path: &str, data: Value) -> String {
    call(r, path, Some(data), StatusCode::BAD_REQUEST)
        .await
        .as_str()
        .unwrap()
        .into()
}

async fn listed(r: &Router, name: &str, players: u8) -> bool {
    let list = read(r, "/api/saves").await;
    let mut saves = list.as_array().unwrap().iter();
    saves.any(|s| s["name"] == name && s["players"] == players)
}

async fn wait_for(r: &Router, done: impl Fn(&Value) -> bool) -> Value {
    let start = Instant::now();
    loop {
        let st = read(r, "/api/mw4/status").await;
        assert_eq!(st["error"], "", "{st}");
        if done(&st) {
            return st;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "timed out: {st}");
        std::thread::sleep(Duration::from_millis(4));
    }
}

pub(super) async fn close() {
    tokio::task::spawn_blocking(|| {
        multiway4_api::drop_session();
        multiway_api::drop_session();
    })
    .await
    .unwrap();
}

pub(super) struct Files(pub(super) Vec<PathBuf>);
impl Drop for Files {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[tokio::test]
async fn estimate_compression_and_caps_preserve_live_spot() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    close().await;
    let app = Arc::new(AppState::default());
    let r = routes(&app, 1_000_000, 256.);
    let req = river();
    let estimate = send(&r, "/api/mw4/estimate", req.clone()).await;
    assert_eq!(estimate["fits_memory"], true);
    assert_eq!(estimate["recommended_storage"], "F32");
    assert_eq!(read(&r, "/api/mw4/status").await["state"], "idle");
    let nodes = estimate["nodes"].as_u64().unwrap() as usize;
    let tree = estimate["tree_bytes"].as_f64().unwrap();
    let f32 = estimate["arena_bytes_f32"].as_f64().unwrap();
    let q16 = estimate["arena_bytes_compressed"].as_f64().unwrap();
    assert!(tree > 0. && f32 > q16 && q16 > 0.);
    let small = routes(&app, nodes, (tree + q16 + 1.) / 1e6);
    let tiny = routes(&app, nodes, (tree + q16 - 1.) / 1e6);
    let few = routes(&app, nodes - 1, 256.);
    let estimate = send(&small, "/api/mw4/estimate", req.clone()).await;
    assert_eq!(estimate["recommended_storage"], "Compressed");
    let built = send(&small, "/api/mw4/spot", req.clone()).await;
    assert_eq!(built["storage"], "Compressed");
    assert_eq!(built["nodes"], nodes);
    assert_eq!(built["arena_mb"], q16 / 1e6);
    let st = read(&r, "/api/mw4/status").await;
    assert_eq!(st["state"], "ready");
    assert_eq!(st["tree"], built);
    assert_eq!(st["spot_request"]["dead"], "3s");
    // Identical bets create only one action but the menus still take RAM.
    let mut repeated = req.clone();
    repeated["sizes"][2]["bet"] = json!("50 ".repeat(100));
    let large_menu = send(&small, "/api/mw4/estimate", repeated.clone()).await;
    assert_eq!(large_menu["nodes"], nodes);
    assert_eq!(large_menu["arena_bytes_compressed"], q16);
    assert_eq!(large_menu["fits_memory"], false);
    assert!(bad(&small, "/api/mw4/spot", repeated)
        .await
        .contains("RAM cap"));
    assert_eq!(read(&r, "/api/mw4/status").await, st);

    let mut pred = req.clone();
    pred["algorithm"] = json!("pcfr+");
    let need = send(&small, "/api/mw4/estimate", pred).await;
    assert_eq!(need["arena_bytes_f32"], f32 * 1.5);
    assert_eq!(need["fits_memory"], false);
    assert!(bad(&small, "/api/mw4/solve", json!({"algorithm":"pcfr+"}))
        .await
        .contains("RAM"));
    assert_eq!(read(&r, "/api/mw4/status").await, st);

    send(
        &r,
        "/api/mw4/solve",
        json!({"max_iterations":1000000,"target_exploit_pct":0,"check_every":1000000}),
    )
    .await;
    let before = wait_for(&r, |s| s["iteration"].as_u64().unwrap() > 0).await;
    assert_eq!(before["state"], "running");
    // Starting Auto sets the engine fields. The tree itself must still
    // match the build, and rejections must preserve the entire live view.
    let mut running = built;
    for key in ["gpu_available", "gpu_fits", "gpu", "gpu_note"] {
        running[key] = before[key].clone();
    }
    assert_eq!(before["tree"], running);
    assert_eq!(
        send(&tiny, "/api/mw4/estimate", req.clone()).await["fits_memory"],
        false
    );
    assert!(bad(&tiny, "/api/mw4/spot", req.clone())
        .await
        .contains("RAM cap"));
    assert!(bad(&few, "/api/mw4/spot", req.clone())
        .await
        .contains("node limit"));
    for (field, invalid) in [
        ("board", json!("KsKs4c")),
        ("dead", json!("9d")),
        ("stacks", json!([1, 2, 0, 4])),
        ("ranges", json!(["AsAh", "AsAh", "KK", "JJ"])),
        ("rake_pct", json!(110)),
        ("allin_threshold", json!(0)),
        ("sizes", json!([{"bet":"2.5x","raise":""}])),
    ] {
        let mut bad_req = req.clone();
        bad_req[field] = invalid;
        bad(&r, "/api/mw4/estimate", bad_req.clone()).await;
        bad(&r, "/api/mw4/spot", bad_req).await;
    }
    let after = read(&r, "/api/mw4/status").await;
    assert_eq!(after["state"], "running");
    assert_eq!(after["tree"], before["tree"]);
    assert!(after["iteration"].as_u64() >= before["iteration"].as_u64());
    send(&r, "/api/mw4/stop", json!({})).await;
    close().await;
}

#[tokio::test]
async fn solve_converges_and_four_seats_match_the_node_and_exploit() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    let r = routes(&Arc::new(AppState::default()), 1_000_000, 256.);
    let mut req = river();
    req["seats"] = json!([" <SB> ", "BB", "CO", "<long-name-123456>&"]);
    send(&r, "/api/mw4/spot", req).await;
    let root = json!({"path":[]});
    let result = send(&r, "/api/mw4/node", root.clone()).await;
    assert_eq!(result["player"], 0);
    assert_eq!(result["dead"], json!(["3s"]));
    assert_eq!(result["history"][0]["actions"], result["actions"]);
    assert_eq!(result["history"][0]["stack"], 12.);
    assert_eq!(result["players"].as_array().unwrap().len(), 4);
    assert_eq!(result["put"], json!([5., 5., 5., 5.]));
    for p in 0..4 {
        let node = send(&r, "/api/mw4/node", json!({"path":actions(&vec![0;p])})).await;
        assert_eq!(node["player"], p);
        assert_eq!(node["history"].as_array().unwrap().len(), p + 1);
        assert_eq!(node["history"][p]["player"], p);
        let h = &node["players"][p]["hands"][0];
        assert!(h["ev"].is_number() && h["eq"].is_number() && h["strategy"].is_array());
        let reply = send(
            &r,
            "/api/mw4/exploit",
            json!({"path":actions(&vec![0;p]),"exploiter":p}),
        )
        .await;
        assert_eq!(reply["exploiter"], p);
        assert_eq!(reply["player"], p);
        assert!(reply["hands"][0]["br_strategy"].is_array());
    }
    bad(&r, "/api/mw4/node", json!({"path":actions(&[90])})).await;
    bad(&r, "/api/mw4/exploit", json!({"path":[],"exploiter":4})).await;
    bad(&r, "/api/mw4/solve", json!({"engine":"unknown"})).await;
    bad(&r, "/api/mw4/solve", json!({"algorithm":"wrong"})).await;
    bad(&r, "/api/mw4/solve", json!({"target_exploit_pct":-1})).await;
    send(
        &r,
        "/api/mw4/solve",
        json!({"algorithm":"DCFR","max_iterations":400,"check_every":5,"target_exploit_pct":0.5}),
    )
    .await;
    let st = wait_for(&r, |s| s["state"] == "done").await;
    assert_eq!(st["algorithm"], "dcfr");
    assert_eq!(
        st["spot_request"]["seats"],
        json!(["SB", "BB", "CO", "long-name-12"])
    );
    assert!(
        (1..400).contains(&st["iteration"].as_u64().unwrap()),
        "{st}"
    );
    assert!(st["exploit_pct"].as_f64().unwrap() <= 0.5);
    let mut gains = 0.0;
    let mut pot = 0.0;
    for p in 0..4 {
        let v = send(&r, "/api/mw4/exploit", json!({"path":[],"exploiter":p})).await;
        let ev = v["avg_cur_ev"].as_f64().unwrap();
        pot += ev;
        assert!((ev - 5.0 - st["evs"][p].as_f64().unwrap()).abs() < 1e-5);
        let gain = v["avg_gain"].as_f64().unwrap();
        assert!((gain - st["gaps"][p].as_f64().unwrap()).abs() < 1e-5);
        gains += gain;
    }
    assert!((pot - 20.).abs() < 1e-5);
    assert!((gains * 100. / (4. * 20.) - st["exploit_pct"].as_f64().unwrap()).abs() < 1e-5);
    send(
        &r,
        "/api/mw4/solve",
        json!({"algorithm":"pcfr+","max_iterations":2,"target_exploit_pct":0.0}),
    )
    .await;
    let resumed = wait_for(&r, |s| s["state"] == "done").await;
    assert_eq!(resumed["solves"], 2);
    assert_eq!(resumed["iteration"], st["iteration"].as_u64().unwrap() + 2);
    assert_eq!(resumed["algorithm"], "pcfr+");
    assert_eq!(resumed["spot_request"]["algorithm"], "pcfr+");
    assert!(
        (resumed["tree"]["arena_mb"].as_f64().unwrap() / st["tree"]["arena_mb"].as_f64().unwrap()
            - 1.5)
            .abs()
            < 1e-9
    );
    close().await;
}

// Independent cash settlement, with no strategic choices. This catches
// a seat permutation or a missing rake cap even if all three views agree.
#[tokio::test]
async fn checkdown_pays_the_right_seat_and_splits_the_raked_pot() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    let r = routes(&Arc::new(AppState::default()), 1_000, 32.);
    let mut ranges = ["AsAh", "KdKh", "QsQh", "JdJc"];
    for winner in 0..=4 {
        let split = winner == 4;
        let board = if split { "AsKsQsJsTs" } else { "2c3d4h7s9c" };
        if split {
            ranges = ["AcAh", "KdKh", "QdQh", "JdJc"];
        }
        // 5% of 40 is 2. Alternate between capped and uncapped rake.
        let (cap, payout) = if winner % 2 == 0 {
            (1.5, 38.5)
        } else {
            (5., 38.)
        };
        let request = json!({
            "board":board, "ranges":ranges, "starting_pot":40,
            "stacks":[17,21,35,52], "sizes":[], "rake_pct":5, "rake_cap":cap
        });
        send(&r, "/api/mw4/spot", request).await;
        send(&r, "/api/mw4/solve", json!({"max_iterations":1})).await;
        let status = wait_for(&r, |s| s["state"] == "done").await;
        let node = send(&r, "/api/mw4/node", json!({"path":[]})).await;
        assert_eq!(status["exploit_pct"], 0.);
        for p in 0..4 {
            let share = if split { 0.25 } else { f64::from(p == winner) };
            let hand = &node["players"][p]["hands"][0];
            assert_eq!(hand["eq"], share);
            assert_eq!(hand["ev"], payout * share);
            assert_eq!(status["evs"][p], payout * share - 10.);
            assert_eq!(status["gaps"][p], 0.);
        }
        ranges.rotate_right(1);
    }
    close().await;
}

#[tokio::test]
async fn stop_joins_worker_and_rejects_all_mid_solve_mutations() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    let r = routes(&Arc::new(AppState::default()), 1_000_000, 256.);
    send(&r, "/api/mw4/spot", river()).await;
    send(
        &r,
        "/api/mw4/solve",
        json!({"max_iterations":1_000_000,"target_exploit_pct":0.0,"check_every":1_000_000}),
    )
    .await;
    let active = wait_for(&r, |s| s["iteration"].as_u64().unwrap() > 0).await;
    assert!(active["elapsed_secs"].as_f64().unwrap() > 0.);
    let node = send(&r, "/api/mw4/node", json!({"path":[]})).await;
    assert_eq!(node["player"], 0);
    for (method, body) in [
        ("solve", json!({})),
        ("lock", json!({"path":[],"mode":{"kind":"freeze"}})),
        ("unlock", json!({"path":[]})),
        ("locks/undo", json!({})),
        ("locks/redo", json!({})),
        ("locks/clear", json!({})),
        ("save", json!({"name":"must-not-write-four-way"})),
    ] {
        call(
            &r,
            &format!("/api/mw4/{method}"),
            Some(body),
            StatusCode::CONFLICT,
        )
        .await;
    }
    send(&r, "/api/mw4/stop", json!({})).await;
    let st = read(&r, "/api/mw4/status").await;
    assert_eq!(st["state"], "stopped");
    assert_eq!(st["lock_count"], 0);
    assert_eq!(st["history"][0]["iteration"], st["iteration"]);
    assert_eq!(st["history"][0]["exploit_pct"], st["exploit_pct"]);
    send(&r, "/api/mw4/stop", json!({})).await;
    assert_eq!(read(&r, "/api/mw4/status").await, st);
    close().await;
}

/// STOP does not wait for the end of a round, nor for a last check that
/// cannot be done soon, and neither does the spot that is opened next. How
/// far the solve got by then depends on the machine.
#[tokio::test]
async fn stop_leaves_a_long_round() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    let r = routes(&Arc::new(AppState::default()), 10_000_000, 2000.);
    let wide = "22+,A2s+,K7s+,Q8s+,J8s+,T8s+,97s+,86s+,75s+,A9o+,KTo+,QTo+,JTo";
    let mut req = river();
    req["board"] = json!("Ks9d4c2h");
    req["dead"] = json!("");
    req["ranges"] = json!([wide, wide, wide, wide]);
    req["sizes"] = json!([{"bet":"","raise":""},{"bet":"50","raise":""},{"bet":"50","raise":""}]);
    req["stacks"] = json!([200, 200, 200, 200]);
    let run = json!({"max_iterations":1_000_000,"target_exploit_pct":0.0});
    for next in ["stop", "spot"] {
        send(&r, "/api/mw4/spot", req.clone()).await;
        send(&r, "/api/mw4/solve", run.clone()).await;
        std::thread::sleep(Duration::from_millis(50));
        let asked = Instant::now();
        if next == "spot" {
            send(&r, "/api/mw4/spot", river()).await;
            assert!(asked.elapsed() < Duration::from_secs(3), "{asked:?}");
            assert_eq!(read(&r, "/api/mw4/status").await["state"], "ready");
            continue;
        }
        send(&r, "/api/mw4/stop", json!({})).await;
        assert!(asked.elapsed() < Duration::from_secs(12), "{asked:?}");
        let st = read(&r, "/api/mw4/status").await;
        assert_eq!(st["state"], "stopped");
        let done = st["iteration"].as_u64().unwrap();
        if done == 0 {
            // no round, so no accuracy and no EVs to show
            assert_eq!(st["history"], json!([]));
            assert_eq!(st["evs"], json!([0., 0., 0., 0.]));
        }
        // SOLVE goes on from there
        let more = json!({"max_iterations":1,"target_exploit_pct":0.0});
        send(&r, "/api/mw4/solve", more).await;
        let st = wait_for(&r, |s| s["state"] != "running").await;
        assert_eq!(st["state"], "done");
        assert_eq!(st["iteration"].as_u64().unwrap(), done + 1);
        assert_eq!(st["history"][0]["iteration"], st["iteration"]);
    }
    close().await;
}

/// A save has the accuracy of the play in it, or none.
#[tokio::test]
async fn a_part_of_a_round_nobody_measured_is_saved_without_an_accuracy() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    let r = routes(&Arc::new(AppState::default()), 1_000_000, 256.);
    send(&r, "/api/mw4/spot", river()).await;
    send(&r, "/api/mw4/solve", json!({"max_iterations":2})).await;
    wait_for(&r, |s| s["state"] == "done").await;
    let name = format!("4p-part-of-round-{}", std::process::id());
    let interrupted = format!("{name}-partial");
    let _cleanup = Files(vec![
        saves_dir().join(format!("{name}.gto4")),
        saves_dir().join(format!("{interrupted}.gto4")),
    ]);
    send(&r, "/api/mw4/save", json!({"name":name})).await;
    for reason in [None, Some("download interrupted")] {
        send(&r, "/api/mw4/load", json!({"name":name})).await;
        multiway4_api::left_in_a_round(reason);
        let before = read(&r, "/api/mw4/status").await;
        assert_eq!(before["partial_round"], true);
        assert_eq!(before["error"], reason.unwrap_or_default());
        assert_eq!(before["history"].as_array().unwrap().len(), 1);
        send(&r, "/api/mw4/save", json!({"name":interrupted})).await;
        send(&r, "/api/mw4/load", json!({"name":interrupted})).await;
        let st = read(&r, "/api/mw4/status").await;
        assert_eq!(st["iteration"], 2);
        assert!(st["history"].as_array().unwrap().is_empty());
        assert_eq!(st["error"], "");
    }
    close().await;
}

/// Browse prices the whole tree at the start of a flop. Nothing waits for an
/// answer that nobody wants any more.
#[tokio::test]
async fn nothing_waits_for_a_long_look() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    let r = routes(&Arc::new(AppState::default()), 10_000_000, 2000.);
    let wide = "22+,A2s+,K2s+,Q2s+,J2s+,T5s+,96s+,85s+,74s+,A2o+,K8o+,Q9o+,J9o+,T9o";
    let mut req = river();
    req["board"] = json!("Ks9d4c");
    req["dead"] = json!("");
    req["ranges"] = json!([wide, wide, wide, wide]);
    req["sizes"] = json!([{"bet":"50","raise":""},{"bet":"","raise":""},{"bet":"","raise":""}]);
    req["stacks"] = json!([200, 200, 200, 200]);
    let root = json!({"path":[]});
    let look = |status| call(&r, "/api/mw4/node", Some(root.clone()), status);
    let soon = Duration::from_secs(3);

    // the page hangs up: the next question has the game to itself
    send(&r, "/api/mw4/spot", req).await;
    let hung_up = tokio::time::timeout(Duration::from_millis(200), look(StatusCode::OK));
    assert!(hung_up.await.is_err(), "too quick to test with");
    let asked = Instant::now();
    let freeze = json!({"path":[], "mode":{"kind":"freeze"}, "label":"SB"});
    send(&r, "/api/mw4/lock", freeze).await;
    assert!(asked.elapsed() < soon, "{asked:?}");

    // another spot takes its place: both are answered at once
    let asked = Instant::now();
    tokio::join!(look(StatusCode::CONFLICT), async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        send(&r, "/api/mw4/spot", river()).await;
    });
    assert!(asked.elapsed() < soon, "{asked:?}");
    assert_eq!(look(StatusCode::OK).await["street"], 2);
    close().await;
}

#[tokio::test]
async fn freeze_range_hands_line_history_and_moved_flag() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    let r = routes(&Arc::new(AppState::default()), 1_000_000, 256.);
    send(&r, "/api/mw4/spot", river()).await;
    let root = json!({"path":[]});
    let freeze = json!({"path":[], "mode":{"kind":"freeze"}, "label":"SB"});
    let out = send(&r, "/api/mw4/lock", freeze).await;
    assert_eq!(out["history"]["locked_nodes"], 1);
    assert_eq!(read(&r, "/api/mw4/locks").await, json!(["SB"]));
    assert_eq!(
        send(&r, "/api/mw4/node", root.clone()).await["locked"],
        true
    );
    let mix = json!({"path":[], "mode":{"kind":"range","freqs":[3,1]}, "label":"SB 25%"});
    send(&r, "/api/mw4/lock", mix).await;
    let locked = read(&r, "/api/mw4/locks/list").await;
    assert_eq!(locked["locks"][0]["freqs"], json!([0.75, 0.25]));
    let before = send(&r, "/api/mw4/node", root.clone()).await;
    let hands =
        json!({"path":[], "mode":{"kind":"hands","edits":[{"combo":"AcAd","freqs":[0,1]}]}});
    send(&r, "/api/mw4/lock", hands).await;
    let hand = |v: &Value| {
        v["players"][0]["hands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["combo"] == "AdAc")
            .unwrap()["strategy"]
            .clone()
    };
    assert_eq!(
        hand(&send(&r, "/api/mw4/node", root.clone()).await),
        json!([0., 1.])
    );
    send(&r, "/api/mw4/locks/undo", json!({})).await;
    assert_eq!(
        hand(&send(&r, "/api/mw4/node", root.clone()).await),
        hand(&before)
    );
    let journal = read(&r, "/api/mw4/locks/history").await;
    assert_eq!(journal["redo"].as_array().unwrap().len(), 1);
    for mode in [
        json!({"kind":"hands","edits":[{"combo":"KsJd","freqs":[0,1]}]}),
        json!({"kind":"range","freqs":[-1,1]}),
        json!({"kind":"fit","freqs":[1,0]}),
    ] {
        bad(
            &r,
            "/api/mw4/lock",
            json!({"path":actions(&[0,0,0]),"mode":mode,"lock_path":true}),
        )
        .await;
    }
    assert_eq!(read(&r, "/api/mw4/locks/history").await, journal);
    send(&r, "/api/mw4/locks/redo", json!({})).await;
    let hand_lock = send(&r, "/api/mw4/node", root.clone()).await;
    assert_eq!(hand(&hand_lock), json!([0., 1.]));
    let removed = send(&r, "/api/mw4/unlock", root.clone()).await;
    assert_eq!(removed["removed"], true);
    assert_eq!(
        send(&r, "/api/mw4/unlock", root.clone()).await["removed"],
        false
    );
    send(&r, "/api/mw4/solve", json!({"max_iterations":4})).await;
    let done = wait_for(&r, |s| s["state"] == "done").await;
    assert_eq!(done["locks_moved"], false);
    send(&r, "/api/mw4/locks/undo", json!({})).await;
    let after = send(&r, "/api/mw4/node", root.clone()).await;
    for (a, b) in after["players"][0]["hands"]
        .as_array()
        .unwrap()
        .iter()
        .zip(hand_lock["players"][0]["hands"].as_array().unwrap())
    {
        assert_eq!(
            a["strategy"], b["strategy"],
            "undo must restore the pre-solve strategy"
        );
    }
    let st = read(&r, "/api/mw4/status").await;
    assert_eq!(st["locks_moved"], true);
    assert_eq!(st["history"], json!([]));
    let out = send(
        &r,
        "/api/mw4/lock",
        json!({"path":actions(&[0,0,0]),"mode":{"kind":"freeze"},"lock_path":true}),
    )
    .await;
    assert_eq!(out["frozen"], 2); // SB already locked
    assert_eq!(out["history"]["locked_nodes"], 4);
    assert_eq!(out["history"]["redo"], json!([]));
    let locks = read(&r, "/api/mw4/locks/list").await;
    assert_eq!(locks["locks"][1]["kind"], "kept");
    assert_eq!(locks["locks"][3]["player"], 3);
    assert_eq!(
        locks["locks"][3]["line"],
        json!(["Check", "Check", "Check"])
    );
    assert_eq!(
        send(&r, "/api/mw4/locks/clear", json!({})).await["removed"],
        4
    );
    assert_eq!(read(&r, "/api/mw4/locks").await, json!([]));
    send(&r, "/api/mw4/locks/undo", json!({})).await;
    assert_eq!(read(&r, "/api/mw4/locks/list").await, locks);
    send(&r, "/api/mw4/locks/undo", json!({})).await;
    assert_eq!(read(&r, "/api/mw4/status").await["lock_count"], 1);
    close().await;
}

#[tokio::test]
async fn ordered_cards_dead_cards_suit_twins_and_saved_locks() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    let r = routes(&Arc::new(AppState::default()), 2_000_000, 256.);
    let mut req = river();
    req["board"] = json!("Ks9s4s2s");
    req["dead"] = json!("3s");
    let estimate = send(&r, "/api/mw4/estimate", req.clone()).await;
    // The turn has four check decisions and a chance node. Each legal
    // river carries the same betting tree as a standalone river solve.
    let river_nodes = send(&r, "/api/mw4/estimate", river()).await["nodes"]
        .as_u64()
        .unwrap();
    assert_eq!(estimate["nodes"], 5 + 47 * river_nodes);
    send(&r, "/api/mw4/spot", req.clone()).await;
    send(
        &r,
        "/api/mw4/solve",
        json!({"max_iterations":2,"algorithm":"pcfr+"}),
    )
    .await;
    wait_for(&r, |s| s["state"] == "done").await;
    let checks = actions(&[0, 0, 0, 0]);
    let chance = send(&r, "/api/mw4/node", json!({"path":checks})).await;
    assert_eq!(chance["street"], 2);
    assert_eq!(chance["history"][4]["street"], 2);
    let cards = chance["available_cards"].as_array().unwrap();
    assert_eq!(cards.len(), 47);
    assert!(!cards.contains(&json!("3s")));
    let line = |card: &str| {
        let mut path = checks.clone();
        path.push(json!({"type":"card","card":card}));
        path
    };
    bad(&r, "/api/mw4/node", json!({"path":line("3s")})).await;
    let node = |c: &str| json!({"path":line(c)});
    let original = send(&r, "/api/mw4/node", node("6h")).await;
    assert_eq!(original["history"][4]["card"], "6h");
    assert_eq!(original["history"][4]["street"], 2);
    assert_eq!(original["history"][5]["street"], 2);
    assert_eq!(original["board"][4], "6h");
    for c in ["6d", "6h"] {
        let v = send(
            &r,
            "/api/mw4/exploit",
            json!({"path":line(c),"exploiter":3}),
        )
        .await;
        assert!(v["avg_cur_ev"].is_number());
        assert_eq!(v["exploiter"], 3);
    }
    let edit = |hand: &str| {
        json!({"path":line("6h"),"label":"river","lock_path_own":true,
        "mode":{"kind":"hands","edits":[{"combo":hand,"freqs":[0,1]}]}})
    };
    bad(&r, "/api/mw4/lock", edit("7h6h")).await;
    let out = send(&r, "/api/mw4/lock", edit("7c6c")).await;
    assert_eq!(out["frozen"], 1);
    assert_eq!(out["history"]["locked_nodes"], 2);
    let frozen_labels: Vec<String> = read(&r, "/api/mw4/locks/list").await["locks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["label"].as_str().unwrap().to_string())
        .collect();
    assert!(
        frozen_labels
            .iter()
            .any(|l| l.starts_with("Ks9s4s2s root (frozen on the line to ")),
        "frozen ancestor label must match Browse's node-label format: {frozen_labels:?}"
    );
    assert_eq!(send(&r, "/api/mw4/node", node("6d")).await["locked"], false);
    let view = send(&r, "/api/mw4/node", node("6h")).await;
    assert_eq!(view["locked"], true);
    let name = format!("4p twins.{}", std::process::id());
    let file = saves_dir().join(format!("{name}.gto4"));
    let _cleanup = Files(vec![file.clone()]);
    let save = json!({"name":name});
    send(&r, "/api/mw4/save", save.clone()).await;
    let expected = read(&r, "/api/mw4/locks/list").await;
    send(&r, "/api/mw4/locks/clear", json!({})).await;
    let loaded = send(&r, "/api/mw4/load", save.clone()).await;
    assert_eq!(loaded["locks_moved"], true);
    assert_eq!(loaded["history"], json!([]));
    assert_eq!(loaded["spot_request"]["seats"], req["seats"]);
    assert_eq!(loaded["spot_request"]["dead"], "3s");
    assert_eq!(read(&r, "/api/mw4/locks/list").await, expected);
    assert_eq!(send(&r, "/api/mw4/node", node("6h")).await, view);
    // A native re-save drops UI labels. Block ordinals still have to
    // recover the correct public line, including this noncanonical card.
    let mut native =
        Mw4Solver::load(std::fs::File::open(&file).unwrap(), 2_000_000, 256_000_000).unwrap();
    native.save(std::fs::File::create(&file).unwrap()).unwrap();
    send(&r, "/api/mw4/load", save).await;
    assert_eq!(
        read(&r, "/api/mw4/locks/list").await["locks"][1]["path"],
        json!(line("6h"))
    );
    send(&r, "/api/mw4/locks/clear", json!({})).await;
    assert_eq!(send(&r, "/api/mw4/node", node("6h")).await["locked"], false);
    send(&r, "/api/mw4/locks/undo", json!({})).await;
    assert_eq!(send(&r, "/api/mw4/node", node("6h")).await["locked"], true);
    close().await;
}

#[tokio::test]
async fn native_save_keeps_each_seats_menu_when_rebuilt() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    let r = routes(&Arc::new(AppState::default()), 1_000_000, 256.);
    let mut req = river();
    let mut rows = vec![req["sizes"].clone(); 4];
    for (row, bet) in rows.iter_mut().zip(["25", "", "75", "33 75"]) {
        row[2]["bet"] = json!(bet);
    }
    req["sizes"] = json!(rows);
    let built = send(&r, "/api/mw4/spot", req.clone()).await;
    let name = format!("4p menus.{}", std::process::id());
    let file = saves_dir().join(format!("{name}.gto4"));
    let _cleanup = Files(vec![file.clone(), file.with_extension("gto4.tmp")]);
    let save = json!({"name":name});
    send(&r, "/api/mw4/save", save.clone()).await;
    // Open a native file without the page metadata.
    let mut native =
        Mw4Solver::load(std::fs::File::open(&file).unwrap(), 1_000_000, 256_000_000).unwrap();
    native.save(std::fs::File::create(&file).unwrap()).unwrap();
    send(&r, "/api/mw4/spot", river()).await;
    let loaded = send(&r, "/api/mw4/load", save).await;
    let form = loaded["spot_request"].clone();
    assert_eq!(form["sizes"], req["sizes"]);
    let estimate = send(&r, "/api/mw4/estimate", form.clone()).await;
    assert_eq!(estimate["nodes"], built["nodes"]);
    let rebuilt = send(&r, "/api/mw4/spot", form).await;
    assert_eq!(rebuilt["entries"], built["entries"]);
    for (p, amounts) in [vec![5.], vec![], vec![15.], vec![6.6, 15.]]
        .iter()
        .enumerate()
    {
        let v = send(&r, "/api/mw4/node", json!({"path":actions(&vec![0;p])})).await;
        assert_eq!(v["player"], p);
        let acts = v["actions"].as_array().unwrap();
        assert_eq!(acts.len(), amounts.len() + 1);
        for (a, expected) in acts.iter().skip(1).zip(amounts) {
            assert_eq!(a["kind"], "bet");
            assert!((a["amount"].as_f64().unwrap() - expected).abs() < 1e-8);
        }
    }
    close().await;
}

/// "a300", all-in up to 300% of the pot: with two, three and four players a
/// save gives the size back as it was typed and builds the same tree again.
#[tokio::test]
async fn an_all_in_limit_comes_back_from_a_save() {
    let r = routes(&Arc::new(AppState::default()), 1_000_000, 256.);
    let name = format!("all-in limit.{}", std::process::id());
    let _cleanup = Files(vec![
        saves_dir().join(format!("{name}.gto")),
        saves_dir().join("3way").join(format!("{name}.gtomw")),
        saves_dir().join(format!("{name}.gto4")),
    ]);
    let save = json!({"name":name});
    for (players, api, menus) in [
        (2, "/api", ["oop", "ip"].as_slice()),
        (3, "/api/mw", &["sizes"]),
        (4, "/api/mw4", &["sizes"]),
    ] {
        // the two-player routes take it themselves
        let _guard = match players {
            2 => None,
            _ => Some(multiway_api::MW_TEST_LOCK.lock().await),
        };
        let with = |bet: &str| {
            let mut req = [hu, three, river][players - 2]();
            // 32 behind into 20 is 160% of the pot
            req["effective_stack"] = json!(32);
            req["stacks"] = json!([32, 32, 32, 32][..players]);
            req.as_object_mut().unwrap().remove(match players {
                2 => "stacks",
                _ => "effective_stack",
            });
            for menu in menus {
                req[menu][2]["bet"] = json!(bet);
                req[menu][2]["raise"] = json!("a87.5");
            }
            req["max_raises"] = json!(2);
            req
        };
        let nodes = |v: &Value| v["nodes"].as_u64().unwrap();
        let every = nodes(&send(&r, &format!("{api}/spot"), with("50 a")).await);
        let built = nodes(&send(&r, &format!("{api}/spot"), with("50 a150.5")).await);
        assert!(built < every, "{players} players: {built} of {every}");
        send(&r, &format!("{api}/save"), save.clone()).await;
        send(&r, &format!("{api}/spot"), with("50")).await;
        send(&r, &format!("{api}/load"), save.clone()).await;
        let form = read(&r, &format!("{api}/status")).await["spot_request"].clone();
        for menu in menus {
            assert_eq!(form[menu][2]["bet"], "50 a150.5", "{players} players");
            assert_eq!(form[menu][2]["raise"], "a87.5");
        }
        assert_eq!(nodes(&send(&r, &format!("{api}/spot"), form).await), built);
        if players > 2 {
            close().await; // nothing is live when the next test has its turn
        }
    }
}

#[tokio::test]
async fn compressed_flop_keeps_ordered_runouts_and_prediction_store_on_disk() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    let app = Arc::new(AppState::default());
    let r = routes(&app, 2_000_000, 256.);
    // The short deck of live cards makes it cheap to exercise both chance
    // nodes. Two orders of the same pair share a rank table, never a lock.
    let mut req = river();
    req["board"] = json!("ks, 7s 2s");
    req["dead"] = json!("2c, 2d 2h3c3d3h3s4d4h4s5c5d5h5s6c6d6s7c7d7h8c8d8h8s9c9d9h9sKcKdKh");
    req["ranges"] = json!(["AA", "QQ", "JJ", "TT"]);
    req["algorithm"] = json!("PCFR+");
    req["rake_pct"] = json!(5);
    req["rake_cap"] = json!(0.75);
    let probe = send(&r, "/api/mw4/estimate", req.clone()).await;
    let tree = probe["tree_bytes"].as_f64().unwrap();
    let f32 = probe["arena_bytes_f32"].as_f64().unwrap();
    let q16 = probe["arena_bytes_compressed"].as_f64().unwrap();
    let budget = routes(&app, 2_000_000, (tree + (f32 + q16) / 2.) / 1e6);
    let built = send(&budget, "/api/mw4/spot", req).await;
    assert_eq!(built["storage"], "Compressed");
    let run = json!({"max_iterations":1,"target_exploit_pct":0.0});
    send(&budget, "/api/mw4/solve", run.clone()).await;
    let done = wait_for(&budget, |s| s["state"] == "done").await;
    assert_eq!(done["tree"]["arena_mb"], q16 / 1e6);
    assert_eq!(done["spot_request"]["board"], "Ks7s2s");
    assert_eq!(done["spot_request"]["rake_pct"], 5.);
    let line = |turn, river| {
        let mut path = vec![];
        for card in [turn, river] {
            path.extend(actions(&[0; 4]));
            path.push(json!({"type":"card","card":card}));
        }
        path.extend(actions(&[0; 3]));
        path
    };
    let path = line("Tc", "6h");
    let other = line("6h", "Tc");
    send(
        &budget,
        "/api/mw4/lock",
        json!({
            "path":path,"mode":{"kind":"range","freqs":[0,1]},"label":"last seat"
        }),
    )
    .await;
    let expected = send(&budget, "/api/mw4/node", json!({"path":path})).await;
    assert_eq!(expected["player"], 3);
    assert_eq!(expected["board"], json!(["Ks", "7s", "2s", "Tc", "6h"]));
    assert_eq!(expected["history"][4]["street"], 1);
    assert_eq!(expected["history"][9]["street"], 2);
    let name = format!("4p ordered.{}", std::process::id());
    let file = saves_dir().join(format!("{name}.gto4"));
    let _cleanup = Files(vec![file.clone(), file.with_extension("gto4.tmp")]);
    let save = json!({"name":name});
    send(&budget, "/api/mw4/save", save.clone()).await;
    // A cap that only fits two arenas must reject the third one on load.
    let two_stores = routes(&app, 2_000_000, (tree + q16 * 0.8) / 1e6);
    assert!(bad(&two_stores, "/api/mw4/load", save.clone())
        .await
        .contains("RAM cap"));
    assert_eq!(read(&budget, "/api/mw4/status").await["lock_count"], 1);
    send(&budget, "/api/mw4/locks/clear", json!({})).await;
    let loaded = send(&budget, "/api/mw4/load", save).await;
    assert_eq!(loaded["tree"]["storage"], "Compressed");
    assert_eq!(loaded["algorithm"], "pcfr+");
    let locks = read(&budget, "/api/mw4/locks/list").await;
    assert_eq!(locks["locks"][0]["path"], json!(path));
    assert_eq!(locks["locks"][0]["label"], "last seat");
    assert_eq!(
        send(&budget, "/api/mw4/node", json!({"path":path})).await,
        expected
    );
    assert_eq!(
        send(&budget, "/api/mw4/node", json!({"path":other})).await["locked"],
        false
    );
    send(&budget, "/api/mw4/solve", run).await;
    let resumed = wait_for(&budget, |s| s["state"] == "done").await;
    assert_eq!(resumed["iteration"], 2);
    assert_eq!(resumed["locks_moved"], false);
    assert_eq!(resumed["lock_count"], 1);
    close().await;
}

#[tokio::test]
async fn save_and_load_are_bounded_atomic_and_keep_live_session_on_bad_payload() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    let app = Arc::new(AppState::default());
    let r = routes(&app, 1_000_000, 256.);
    let pid = std::process::id();
    let name = format!("4p clean.{pid}");
    let file = saves_dir().join(format!("{name}.gto4"));
    let tmp = file.with_extension("gto4.tmp");
    let _cleanup = Files(vec![file.clone(), tmp.clone()]);
    let mut req = river();
    req["icm"] = json!({"payouts":[50,30,20],"others":[45.0],
        "bounties":{"start":2.5,"seats":[2.5,5.,7.5,10.],"elsewhere":2.5,"paid":0.5}});
    req["stacks"] = json!([4.125, 7.5, 10., 11.25]);
    let tree = send(&r, "/api/mw4/spot", req.clone()).await;
    send(
        &r,
        "/api/mw4/solve",
        json!({"algorithm":"pcfr+","max_iterations":2}),
    )
    .await;
    let st = wait_for(&r, |s| s["state"] == "done").await;
    let before = send(&r, "/api/mw4/node", json!({"path":[]})).await;
    let save = json!({"name":name});
    for invalid in ["", "/", "...", "con.foo", "NUL"] {
        bad(&r, "/api/mw4/save", json!({"name":invalid})).await;
    }
    send(
        &r,
        "/api/mw4/save",
        json!({"name":format!("4p cl/ean.{pid}")}),
    )
    .await;
    assert!(file.is_file() && !tmp.exists());
    send(&r, "/api/mw4/save", save.clone()).await;
    let bytes = std::fs::read(&file).unwrap();
    assert!(bytes.starts_with(b"GTO4PF01"));
    assert!(!tmp.exists());
    assert!(listed(&r, &name, 4).await);
    send(&r, "/api/mw4/spot", river()).await;
    let restored = send(&r, "/api/mw4/load", save.clone()).await;
    assert_eq!(restored["algorithm"], "pcfr+");
    assert_eq!(restored["iteration"], st["iteration"]);
    assert_eq!(restored["spot_request"]["icm"], st["spot_request"]["icm"]);
    assert_eq!(restored["spot_request"]["stacks"], req["stacks"]);
    assert_eq!(restored["tree"]["arena_mb"], st["tree"]["arena_mb"]);
    assert!(
        (restored["exploit_pct"].as_f64().unwrap() - st["exploit_pct"].as_f64().unwrap()).abs()
            < 1e-10
    );
    assert_eq!(send(&r, "/api/mw4/node", json!({"path":[]})).await, before);
    let no_nodes = routes(&app, tree["nodes"].as_u64().unwrap() as usize - 1, 256.);
    let no_ram = routes(&app, 1_000_000, st["tree"]["arena_mb"].as_f64().unwrap());
    send(&r, "/api/mw4/spot", river()).await;
    send(
        &r,
        "/api/mw4/solve",
        json!({"max_iterations":1_000_000, "target_exploit_pct":0.0, "check_every":1_000_000}),
    )
    .await;
    assert!(bad(&no_nodes, "/api/mw4/load", save.clone())
        .await
        .contains("node limit"));
    assert!(bad(&no_ram, "/api/mw4/load", save.clone())
        .await
        .contains("RAM cap"));
    let mut wrong_magic = bytes.clone();
    wrong_magic[0] = 0;
    let mut nan = bytes.clone();
    nan[bytes.len() - 4..].copy_from_slice(&f32::NAN.to_le_bytes());
    for corrupt in [
        wrong_magic,
        bytes[..bytes.len() - 1].to_vec(),
        [bytes.clone(), vec![1]].concat(),
        nan,
    ] {
        std::fs::write(&file, corrupt).unwrap();
        bad(&r, "/api/mw4/load", save.clone()).await;
        let live = read(&r, "/api/mw4/status").await;
        assert_eq!(live["state"], "running");
        assert_eq!(live["spot_request"]["board"], "Ks9d4c2h8d");
        assert_eq!(live["algorithm"], "dcfr");
    }
    std::fs::write(&file, &bytes).unwrap();
    send(&r, "/api/mw4/load", save).await;
    assert_eq!(read(&r, "/api/mw4/status").await["algorithm"], "pcfr+");
    close().await;
}

pub(super) fn hu() -> Value {
    let menu = json!({"bet":"50","raise":"","donk":""});
    json!({"board":"Ks9d4c2h8d", "range_oop":"AA,76s","range_ip":"QQ,JTs",
        "starting_pot":20.0,"effective_stack":30.0,"oop":vec![menu.clone();3],"ip":vec![menu;3]})
}

pub(super) fn three() -> Value {
    let mut v = river();
    v.as_object_mut().unwrap().remove("dead");
    for k in ["ranges", "stacks", "seats"] {
        v[k].as_array_mut().unwrap().pop();
    }
    v
}

async fn only(r: &Router, players: usize) {
    for (i, url) in ["/api/status", "/api/mw/status", "/api/mw4/status"]
        .iter()
        .enumerate()
    {
        let st = read(r, url).await;
        assert_eq!(!st["tree"].is_null(), i + 2 == players, "{url} {st}");
        if i + 2 != players {
            assert_ne!(st["state"], "running");
        }
    }
}

#[tokio::test]
async fn one_live_postflop_session_across_all_build_and_load_routes() {
    let app = Arc::new(AppState::default());
    let r = routes(&app, 1_000_000, 256.);
    let name = format!("postflop-switch-{}", std::process::id());
    let _cleanup = Files(vec![
        saves_dir().join(format!("{name}.gto")),
        saves_dir().join("3way").join(format!("{name}.gtomw")),
        saves_dir().join(format!("{name}.gto4")),
    ]);
    let save = json!({"name":name});
    let long = json!({"max_iterations":1_000_000,"target_exploit_pct":0.0,"check_every":1_000_000});
    send(&r, "/api/spot", hu()).await;
    send(&r, "/api/save", save.clone()).await;
    let guard = multiway_api::MW_TEST_LOCK.lock().await;
    only(&r, 2).await;
    send(&r, "/api/solve", long.clone()).await;
    let tiny = routes(&app, 1_000_000, 0.000001);
    bad(&tiny, "/api/mw4/spot", river()).await;
    assert_eq!(read(&r, "/api/status").await["state"], "running");
    send(&r, "/api/mw4/spot", river()).await;
    only(&r, 4).await;
    send(&r, "/api/mw4/save", save.clone()).await;
    send(&r, "/api/mw4/solve", long.clone()).await;
    send(&r, "/api/mw/spot", three()).await;
    only(&r, 3).await;
    send(&r, "/api/mw/save", save.clone()).await;
    send(&r, "/api/mw/solve", long.clone()).await;
    bad(&tiny, "/api/mw4/load", save.clone()).await;
    assert_eq!(read(&r, "/api/mw/status").await["state"], "running");
    send(&r, "/api/mw4/load", save.clone()).await;
    only(&r, 4).await;
    for n in 2..=4 {
        assert!(listed(&r, &name, n).await);
    }
    send(&r, "/api/mw4/solve", long.clone()).await;
    send(&r, "/api/mw/load", save.clone()).await;
    only(&r, 3).await;
    send(&r, "/api/mw4/spot", river()).await;
    send(&r, "/api/mw4/solve", long.clone()).await;
    // HU routes acquire the same multiway test guard for their own swap.
    drop(guard);
    send(&r, "/api/load", save.clone()).await;
    let guard = multiway_api::MW_TEST_LOCK.lock().await;
    only(&r, 2).await;
    send(&r, "/api/mw4/load", save).await;
    only(&r, 4).await;
    send(&r, "/api/mw4/solve", long).await;
    drop(guard);
    send(&r, "/api/spot", hu()).await;
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    only(&r, 2).await;
    close().await;
}

/// The geometric size as the page sends it, with two, three and four players:
/// a save gives back what was typed, and the same tree.
#[tokio::test]
async fn a_geometric_size_comes_back_from_a_save_as_it_was_typed() {
    let r = routes(&Arc::new(AppState::default()), 1_000_000, 256.);
    let name = format!("geometric-{}", std::process::id());
    let _cleanup = Files(vec![
        saves_dir().join(format!("{name}.gto")),
        saves_dir().join("3way").join(format!("{name}.gtomw")),
        saves_dir().join(format!("{name}.gto4")),
    ]);
    let save = json!({"name":name});
    // a river: "e" is all-in there and "2e" the bet with a street to come
    let typed = json!({"bet":"2e 3e45.5 e","raise":"e150"});
    let mut two = hu();
    two["oop"][2] = json!({"bet":"2e 3e45.5 e","raise":"e150","donk":""});
    let (mut three, mut four) = (three(), river());
    three["sizes"][2] = typed.clone();
    four["sizes"][2] = typed.clone();

    let built = send(&r, "/api/spot", two).await;
    send(&r, "/api/save", save.clone()).await;
    let back = send(&r, "/api/load", save.clone()).await;
    let status = read(&r, "/api/status").await;
    let row = &status["spot_request"]["oop"][2];
    assert_eq!(
        (&row["bet"], &row["raise"]),
        (&typed["bet"], &typed["raise"])
    );
    assert_eq!(back["nodes"], built["nodes"]);

    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    for (api, spot) in [("/api/mw", three), ("/api/mw4", four)] {
        let built = send(&r, &format!("{api}/spot"), spot).await;
        let root = |r: Router| async move {
            let node = send(&r, &format!("{api}/node"), json!({"path":[]})).await;
            node["actions"].clone()
        };
        let offered = root(r.clone()).await;
        assert_eq!(offered.as_array().unwrap().len(), 4, "{offered}");
        send(&r, &format!("{api}/save"), save.clone()).await;
        let back = send(&r, &format!("{api}/load"), save.clone()).await;
        assert_eq!(back["spot_request"]["sizes"][2], typed);
        assert_eq!(back["tree"]["nodes"], built["nodes"]);
        assert_eq!(root(r.clone()).await, offered);
    }
    close().await;
}

#[tokio::test]
async fn racing_three_and_four_player_builds_install_just_one_session() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    let r = routes(&Arc::new(AppState::default()), 1_000_000, 256.);
    for _ in 0..4 {
        tokio::join!(
            send(&r, "/api/mw4/spot", river()),
            send(&r, "/api/mw/spot", three())
        );
        let four = read(&r, "/api/mw4/status").await;
        only(&r, if four["tree"].is_null() { 3 } else { 4 }).await;
    }
    close().await;
}

#[tokio::test]
async fn stale_tmp_does_not_block_save_and_corrupt_measured_is_rejected() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    let r = routes(&Arc::new(AppState::default()), 1_000_000, 256.);
    send(&r, "/api/mw4/spot", river()).await;
    send(&r, "/api/mw4/solve", json!({"max_iterations":2})).await;
    wait_for(&r, |s| s["state"] == "done").await;
    let name = format!("4p-tmp-guard-{}", std::process::id());
    let file = saves_dir().join(format!("{name}.gto4"));
    let stale_tmp = file.with_extension("gto4.tmp");
    let _cleanup = Files(vec![file.clone(), stale_tmp.clone()]);
    std::fs::write(&stale_tmp, b"leftover").unwrap();
    send(&r, "/api/mw4/save", json!({"name":name})).await;
    // Patch a negative gap into the saved postflop_ui.measured payload and verify load rejects it.
    let raw = std::fs::read(&file).unwrap();
    let json_len = u32::from_le_bytes(raw[8..12].try_into().unwrap()) as usize;
    let mut hdr: Value = serde_json::from_slice(&raw[12..12 + json_len]).unwrap();
    hdr["config"]["postflop_ui"]["measured"]["gaps"] = json!([-1.0, 0.0, 0.0, 0.0]);
    let new_json = serde_json::to_vec(&hdr).unwrap();
    let mut bad_file = Vec::with_capacity(12 + new_json.len() + raw.len() - 12 - json_len);
    bad_file.extend_from_slice(&raw[..8]);
    bad_file.extend_from_slice(&(new_json.len() as u32).to_le_bytes());
    bad_file.extend_from_slice(&new_json);
    bad_file.extend_from_slice(&raw[12 + json_len..]);
    std::fs::write(&file, bad_file).unwrap();
    let err = bad(&r, "/api/mw4/load", json!({"name":name})).await;
    assert!(
        err.contains("corrupt measurement"),
        "expected corrupt measurement rejection, got: {err}"
    );
    close().await;
}

#[tokio::test]
async fn gpu_refusal_preserves_trained_spot_and_auto_falls_back() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    close().await;
    let app = Arc::new(AppState::default());
    let r = routes(&app, 1_000_000, 256.);
    let small = multiway4_api::routes_with_budgets(1_000_000, 256., 0).with_state(app.clone());
    let quote = send(&r, "/api/mw4/estimate", river()).await;
    let built = send(&r, "/api/mw4/spot", river()).await;
    let ready = read(&r, "/api/mw4/status").await;
    for reply in [&quote, &built, &ready] {
        assert!(reply["gpu_available"].is_boolean());
        assert_eq!(reply["gpu"], false);
        assert_eq!(reply["gpu_note"], "");
        assert!(reply["gpu_mb"].as_f64().unwrap() > 0.);
        assert_eq!(reply["gpu_mb"], quote["gpu_mb"]);
        #[cfg(not(feature = "card"))]
        assert_eq!(reply["gpu_available"], false);
    }
    send(
        &r,
        "/api/mw4/solve",
        json!({"engine":"cpu","max_iterations":3,"target_exploit_pct":0}),
    )
    .await;
    let done = wait_for(&r, |st| st["state"] == "done").await;
    assert_eq!(done["gpu"], false);
    assert_eq!(done["gpu_note"], "");
    let root = json!({"path":[]});
    send(
        &r,
        "/api/mw4/lock",
        json!({"path":[], "mode":{"kind":"freeze"}}),
    )
    .await;
    let before = read(&r, "/api/mw4/status").await;
    let node = send(&r, "/api/mw4/node", root.clone()).await;
    assert!(before["gpu_mb"].as_f64() > done["gpu_mb"].as_f64());
    let err = bad(
        &small,
        "/api/mw4/solve",
        json!({"engine":"gpu","algorithm":"pcfr+"}),
    )
    .await;
    assert!(err.contains("GPU"), "{err}");
    if built["gpu_available"] == true {
        assert!(err.contains("GPU memory"), "{err}");
    }
    #[cfg(not(feature = "card"))]
    assert!(
        err.contains("NVIDIA") && !err.contains("--features"),
        "{err}"
    );
    assert_eq!(before, read(&r, "/api/mw4/status").await);
    assert_eq!(node, send(&r, "/api/mw4/node", root).await);

    for more in [
        json!({"max_iterations":1}),
        json!({"engine":"auto","max_iterations":1}),
    ] {
        send(&small, "/api/mw4/solve", more).await;
        let st = wait_for(&r, |s| s["state"] == "done").await;
        assert_eq!(st["gpu"], false);
        assert_eq!(st["gpu_fits"], false);
        assert_eq!(
            st["gpu_note"].as_str().unwrap().contains("CPU"),
            built["gpu_available"] == true
        );
        assert!(!st["gpu_note"].as_str().unwrap().contains("--features"));
        assert_eq!(st["tree"]["gpu_note"], st["gpu_note"]);
        assert_eq!(st["lock_count"], 1);
        assert_eq!(st["algorithm"], "dcfr");
    }
    let st = read(&r, "/api/mw4/status").await;
    assert_eq!(st["iteration"], done["iteration"].as_u64().unwrap() + 2);
    close().await;
}

#[cfg(feature = "card")]
#[tokio::test]
async fn auto_uses_a_warm_card_for_a_turn() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    close().await;
    let r = routes(&Arc::new(AppState::default()), 1_000_000, 256.);
    // The card program gets ready as soon as a four-player spot is set
    // up, before any explicit GPU run.
    let start = Instant::now();
    let empty = read(&r, "/api/mw4/status").await;
    assert_eq!(empty["gpu_available"], true);
    let status = start.elapsed();
    let mut spot = river();
    spot["board"] = json!("Ks9d4c2h");
    spot["ranges"] = json!(["TT+,AK", "TT+,AK", "TT+,AK", "TT+,AK"]);
    if solver::device::is_amd() {
        // Auto has the processor solve a tree as small as that, and this
        // larger one too when it has many cores (`worth_upload_amd`).
        spot["ranges"] = json!(["77+,AT+,KQ", "77+,AT+,KQ", "77+,AT+,KQ", "77+,AT+,KQ"]);
        spot["sizes"][1]["bet"] = json!("50");
        if rayon::current_num_threads() > 10 {
            return;
        }
    }
    let setup = Instant::now();
    let built = send(&r, "/api/mw4/spot", spot).await;
    assert_eq!(built["gpu_fits"], true);
    let setup = setup.elapsed();
    // A cold checkout should be usable immediately. A later test in
    // the same process, or a cached driver image, may already be warm.
    let first = Instant::now();
    send(
        &r,
        "/api/mw4/solve",
        json!({"engine":"auto", "max_iterations":10, "target_exploit_pct":0}),
    )
    .await;
    let accepted = first.elapsed();
    let done = wait_for(&r, |st| st["state"] == "done").await;
    assert_eq!(done["iteration"], 10);
    if done["gpu"] == true {
        assert_eq!(done["gpu_note"], "");
    } else {
        assert_eq!(done["gpu"], false);
        assert_eq!(done["gpu_note"], "Using the CPU while the GPU gets ready.");
    }
    eprintln!(
        "four-player status {status:?}, setup {setup:?}, first Auto accepted in {accepted:?}, done in {:?}, gpu {}",
        first.elapsed(),
        done["gpu"]
    );
    while let Some(reason) = solver::multiway4::gpu::auto_cpu_reason(false) {
        assert!(start.elapsed() < Duration::from_secs(90), "{reason}");
        std::thread::sleep(Duration::from_millis(10));
    }
    eprintln!("four-player ready by {:?}", start.elapsed());
    for (i, engine) in ["auto", "gpu", "auto"].into_iter().enumerate() {
        let warm = Instant::now();
        send(
            &r,
            "/api/mw4/solve",
            json!({
                "engine":engine, "max_iterations":10, "target_exploit_pct":0
            }),
        )
        .await;
        let accepted = warm.elapsed();
        let done = wait_for(&r, |st| st["state"] == "done").await;
        eprintln!(
            "four-player warm {engine} accepted in {accepted:?}, done in {:?}",
            warm.elapsed()
        );
        assert_eq!(done["iteration"], 10 * (i + 2));
        assert_eq!(done["gpu"], true, "{done}");
        assert_eq!(done["gpu_note"], "");
    }
    close().await;
}

#[cfg(feature = "card")]
#[tokio::test]
async fn gpu_auto_explicit_and_cpu_resume_match_browse_and_exploit_after_lock_edits() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    close().await;
    let r = routes(&Arc::new(AppState::default()), 1_000_000, 256.);
    let built = send(&r, "/api/mw4/spot", river()).await;
    assert_eq!(built["gpu_available"], true);
    assert_eq!(built["gpu_fits"], true);
    let freeze = json!({"path":[], "mode":{"kind":"freeze"}});
    let range = json!({"path":[], "mode":{"kind":"range","freqs":[3,1]}});
    let hands =
        json!({"path":[], "mode":{"kind":"hands","edits":[{"combo":"AcAd","freqs":[0,1]}]}});
    let mut total = 0;
    for (op, body, engine) in [
        ("lock", freeze, "auto"),
        ("lock", range, "gpu"),
        ("lock", hands, "gpu"),
        ("locks/undo", json!({}), "gpu"),
        ("locks/redo", json!({}), "gpu"),
        ("unlock", json!({"path":[]}), "gpu"),
        ("locks/undo", json!({}), "cpu"),
        ("locks/clear", json!({}), "gpu"),
    ] {
        send(&r, &format!("/api/mw4/{op}"), body).await;
        let root = json!({"path":[]});
        let before = send(&r, "/api/mw4/node", root.clone()).await;
        send(&r,"/api/mw4/solve", json!({"engine":engine, "max_iterations":2, "algorithm":"pcfr+", "target_exploit_pct":0})).await;
        let st = wait_for(&r, |s| s["state"] == "done").await;
        total += 2;
        assert_eq!(st["iteration"], total);
        assert_eq!(st["gpu"], engine == "gpu");
        assert_eq!(st["tree"]["gpu"], st["gpu"]);
        assert_eq!(st["tree"]["gpu_mb"], st["gpu_mb"]);
        if engine == "auto" {
            assert!(st["gpu_note"]
                .as_str()
                .unwrap()
                .contains("faster for this spot"));
        } else {
            assert_eq!(st["gpu_note"], "");
        }
        let after = send(&r, "/api/mw4/node", root).await;
        if before["locked"] == true {
            for (i, h) in before["players"][0]["hands"]
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
            {
                assert_eq!(h["strategy"], after["players"][0]["hands"][i]["strategy"]);
            }
        }
        for p in 0..4 {
            let v = send(&r, "/api/mw4/exploit", json!({"path":[],"exploiter":p})).await;
            let ev = v["avg_cur_ev"].as_f64().unwrap() - 5.;
            let gain = v["avg_gain"].as_f64().unwrap();
            assert!((ev - st["evs"][p].as_f64().unwrap()).abs() < 1e-5);
            assert!((gain - st["gaps"][p].as_f64().unwrap()).abs() < 1e-5);
        }
    }
    close().await;
}

#[cfg(feature = "card")]
#[tokio::test]
#[ignore = "run in a separate process with CUDA_VISIBLE_DEVICES=-1"]
async fn no_visible_cuda_card_preserves_spot_and_explains_fallback() {
    unavailable_gpu(false).await;
}

#[cfg(feature = "card")]
#[tokio::test]
#[ignore = "run in a separate process with a visible card and SOLVER_GPU_MEM_MB=0"]
async fn zero_vram_limit_preserves_spot_and_explains_fallback() {
    unavailable_gpu(true).await;
}

#[cfg(feature = "card")]
async fn unavailable_gpu(visible: bool) {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    close().await;
    let r = routes(&Arc::new(AppState::default()), 1_000_000, 256.);
    let built = send(&r, "/api/mw4/spot", river()).await;
    assert_eq!(built["gpu_available"], visible);
    assert_eq!(built["gpu_fits"], false);
    let st = read(&r, "/api/mw4/status").await;
    let why = bad(&r, "/api/mw4/solve", json!({"engine":"gpu"})).await;
    assert!(why.contains("GPU") && why.len() > 30, "{why}");
    if visible {
        assert!(why.contains("GPU memory"), "{why}");
    }
    assert_eq!(st, read(&r, "/api/mw4/status").await);
    send(
        &r,
        "/api/mw4/solve",
        json!({"max_iterations":2,"target_exploit_pct":0}),
    )
    .await;
    let resumed = wait_for(&r, |st| st["state"] == "done").await;
    assert_eq!(resumed["iteration"], 2);
    assert_eq!(resumed["gpu"], false);
    if visible {
        assert!(resumed["gpu_note"].as_str().unwrap().contains("CPU"));
    } else {
        assert_eq!(resumed["gpu_note"], "");
    }
    close().await;
}

#[cfg(feature = "card")]
#[tokio::test]
async fn pko_browse_and_exploit_keep_fold_at_zero_after_gpu_training() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    close().await;
    let r = routes(&Arc::new(AppState::default()), 1_000_000, 256.);
    let mut spot = river();
    spot["stacks"] = json!([9, 3, 9, 6]);
    spot["icm"] = json!({"payouts":[50,30,20],"others":[45.0],
        "bounties":{"start":2.5,"seats":[2.5,5.,7.5,10.],"elsewhere":2.5,"paid":0.5}});
    let mut values = vec![];
    for engine in ["cpu", "gpu"] {
        send(&r, "/api/mw4/spot", spot.clone()).await;
        send(
            &r,
            "/api/mw4/solve",
            json!({"engine":engine, "max_iterations":8, "target_exploit_pct":0.0}),
        )
        .await;
        let st = wait_for(&r, |s| s["state"] == "done").await;
        assert_eq!(st["gpu"], engine == "gpu");
        let path = actions(&[1]); // SB jam, BB can fold or call for less
        let view = send(&r, "/api/mw4/node", json!({"path":path})).await;
        let br = send(&r, "/api/mw4/exploit", json!({"path":path,"exploiter":1})).await;
        assert_eq!(view["actions"][0]["kind"], "fold");
        assert_eq!(view["actions"][1]["kind"], "call");
        let mut calls = vec![];
        for (i, hand) in view["players"][1]["hands"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let best = &br["hands"][i];
            assert_eq!(hand["combo"], best["combo"]);
            if hand["valid"].as_f64().unwrap() > 0. {
                for row in [hand, best] {
                    assert_eq!(row["evs"][0].as_f64(), Some(0.));
                    calls.push(row["evs"][1].as_f64().unwrap());
                }
            }
        }
        assert!(calls.iter().any(|x| x.abs() > 0.01));
        values.push(calls);
    }
    assert_eq!(values[0].len(), values[1].len());
    for (x, y) in values[0].iter().zip(&values[1]) {
        assert!((x - y).abs() < 1e-5, "CPU {x} GPU {y}");
    }
    close().await;
}

#[cfg(feature = "card")]
#[tokio::test]
async fn gpu_checkpoint_continues_on_either_engine_with_the_same_four_seats() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    close().await;
    let r = routes(&Arc::new(AppState::default()), 1_000_000, 256.);
    send(&r, "/api/mw4/spot", river()).await;
    let path = actions(&[0]);
    send(
        &r,
        "/api/mw4/lock",
        json!({"path":path,"mode":{"kind":"range","freqs":[2,1]},"label":"BB"}),
    )
    .await;
    send(
        &r,
        "/api/mw4/solve",
        json!({"engine":"gpu","algorithm":"pcfr+","max_iterations":4,"target_exploit_pct":0.0}),
    )
    .await;
    let trained = wait_for(&r, |s| s["state"] == "done").await;
    assert_eq!(trained["gpu"], true);
    let name = format!("4p cuda.{}", std::process::id());
    let file = saves_dir().join(format!("{name}.gto4"));
    let _cleanup = Files(vec![file.clone(), file.with_extension("gto4.tmp")]);
    let save = json!({"name":name});
    send(&r, "/api/mw4/save", save.clone()).await;
    assert!(std::fs::read(&file).unwrap().starts_with(b"GTO4PF01"));
    let mut samples = vec![];
    for engine in ["cpu", "gpu"] {
        send(&r, "/api/mw4/load", save.clone()).await;
        let loaded = read(&r, "/api/mw4/status").await;
        assert_eq!(loaded["iteration"], 4);
        assert_eq!(loaded["lock_count"], 1);
        assert_eq!(loaded["algorithm"], "pcfr+");
        assert_eq!(loaded["gpu_note"], "");
        send(
            &r,
            "/api/mw4/solve",
            json!({"engine":engine,"max_iterations":3,"target_exploit_pct":0.0}),
        )
        .await;
        let st = wait_for(&r, |s| s["state"] == "done").await;
        assert_eq!(st["gpu"], engine == "gpu");
        assert_eq!(st["iteration"], 7);
        let mut sample = vec![st["exploit_pct"].as_f64().unwrap()];
        for p in 0..4 {
            sample.push(st["evs"][p].as_f64().unwrap());
            sample.push(st["gaps"][p].as_f64().unwrap());
            let v = send(&r, "/api/mw4/node", json!({"path":actions(&vec![0;p])})).await;
            assert_eq!(v["locked"], p == 1);
            for h in v["players"][p]["hands"].as_array().unwrap() {
                sample.extend(
                    h["strategy"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|x| x.as_f64().unwrap()),
                );
            }
        }
        samples.push(sample);
    }
    assert_eq!(samples[0].len(), samples[1].len());
    for (x, y) in samples[0].iter().zip(&samples[1]) {
        assert!((x - y).abs() < 1e-5, "CPU {x} GPU {y}");
    }
    close().await;
}

#[cfg(feature = "card")]
#[tokio::test]
async fn gpu_stop_does_not_wait_for_a_browse_reader_between_rounds() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    close().await;
    let r = routes(&Arc::new(AppState::default()), 2_000_000, 1024.);
    send(&r, "/api/mw4/spot", river()).await;
    send(
        &r,
        "/api/mw4/solve",
        json!({"engine":"gpu","max_iterations":10000,"check_every":10000,"target_exploit_pct":0.0}),
    )
    .await;
    wait_for(&r, |s| s["iteration"].as_u64().unwrap() > 0).await;
    multiway4_api::while_browsing(async {
        let before = read(&r, "/api/mw4/status").await;
        assert_eq!(before["state"], "running");
        let now = Instant::now();
        send(&r, "/api/mw4/stop", json!({})).await;
        let latency = now.elapsed();
        eprintln!("four-way GPU STOP with a Browse reader: {latency:?}");
        assert!(latency < Duration::from_secs(2), "{latency:?}");
        let stopped = read(&r, "/api/mw4/status").await;
        assert_eq!(stopped["iteration"], before["iteration"]);
        assert_eq!(stopped["state"], "stopped");
        assert_eq!(stopped["error"], "");
    })
    .await;
    close().await;
}

#[cfg(feature = "card")]
#[tokio::test]
async fn gpu_stop_during_a_flop_keeps_completed_rounds_without_waiting_for_a_full_check() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    close().await;
    let r = routes(&Arc::new(AppState::default()), 2_000_000, 1024.);
    let mut req = river();
    req["board"] = json!("Ks9d4c");
    req["dead"] = json!("");
    req["stacks"] = json!([10, 10, 10, 10]);
    req["sizes"] = json!([{"bet":"a","raise":""},{"bet":"a","raise":""},{"bet":"a","raise":""}]);
    let range = "TT+,AKs,AQs,KQs,76s,65s";
    req["ranges"] = json!([range, range, range, range]);
    send(&r, "/api/mw4/spot", req).await;
    send(
        &r,
        "/api/mw4/solve",
        json!({"engine":"gpu","max_iterations":10000,"check_every":10000,"target_exploit_pct":0.0}),
    )
    .await;
    let st = wait_for(&r, |s| s["iteration"].as_u64().unwrap() > 0).await;
    assert_eq!(st["state"], "running");
    std::thread::sleep(Duration::from_millis(20));
    let now = Instant::now();
    send(&r, "/api/mw4/stop", json!({})).await;
    let latency = now.elapsed();
    let stopped = read(&r, "/api/mw4/status").await;
    eprintln!("four-way GPU STOP after a completed flop round: {latency:?}");
    // Leave room for polling, the in-flight kernel and readback. A
    // redundant half-second accuracy sweep would fail this bound.
    assert!(latency < Duration::from_millis(450), "{latency:?}");
    assert_eq!(stopped["gpu"], true);
    assert_eq!(stopped["state"], "stopped");
    assert_eq!(stopped["error"], "");
    assert!(stopped["iteration"].as_u64() >= st["iteration"].as_u64());
    close().await;
}
