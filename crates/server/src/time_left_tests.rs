//! A solve after the flop says about how long it still takes, with two, three
//! and four players. (The guess itself is tested in `time_left.rs`, the Preflop
//! Lab in `preflop_stop_tests.rs`.)
use super::*;
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use serde_json::{json, Value};
use solver::query::LockMode;
use std::time::Duration;
use tower::ServiceExt;

/// One of the three, over HTTP: `at` is "/api", "/api/mw" or "/api/mw4".
struct Api {
    app: Arc<AppState>,
    at: &'static str,
    /// The round the last solve began at: a check from before it (three players
    /// keep one on show) tells nothing.
    from: std::cell::Cell<u64>,
}

impl Api {
    async fn call(&self, path: &str, body: Option<Value>) -> Value {
        let router = Router::new()
            .route("/api/spot", post(build_spot))
            .route("/api/solve", post(start_solve))
            .route("/api/stop", post(stop_solve))
            .route("/api/status", get(get_status))
            .merge(multiway_api::routes())
            .merge(multiway4_api::routes())
            .with_state(self.app.clone());
        let path = format!("{}/{path}", self.at);
        let request = match body {
            Some(data) => Request::post(&path)
                .header("content-type", "application/json")
                .body(Body::from(data.to_string())),
            None => Request::get(&path).body(Body::empty()),
        };
        let reply = router.oneshot(request.unwrap()).await.unwrap();
        let ok = reply.status().is_success();
        let bytes = to_bytes(reply.into_body(), 16 << 20).await.unwrap();
        assert!(ok, "{path}: {}", String::from_utf8_lossy(&bytes));
        serde_json::from_slice(&bytes).unwrap()
    }

    fn new(app: Arc<AppState>, at: &'static str) -> Api {
        let from = Default::default();
        Api { app, at, from }
    }

    async fn solve(&self, rounds: u32) {
        let st = self.call("status", None).await;
        self.from.set(st["iteration"].as_u64().unwrap());
        let req = json!({"max_iterations": rounds, "target_exploit_pct": 0.0});
        self.call("solve", Some(req)).await;
    }

    /// The next status that is `wanted`. Every one on the way says a time as
    /// soon as its checks tell it, and only while the solve runs.
    async fn next(&self, what: &str, wanted: impl Fn(&Value) -> bool) -> Value {
        let began = std::time::Instant::now();
        loop {
            let st = self.call("status", None).await;
            assert_eq!(st["error"], "", "{st}");
            let rounds = |st: &Value| {
                let seen = st["history"].as_array().unwrap().iter();
                let seen = seen.map(|h| h["iteration"].as_u64().unwrap());
                let seen: Vec<u64> = seen.filter(|n| *n > self.from.get()).collect();
                Some(seen.last()? - seen.first()?)
            };
            let tells = st["state"] == "running" && rounds(&st) >= Some(20);
            assert_eq!(st["left_secs"].is_f64(), tells, "{what}: {st}");
            if wanted(&st) {
                return st;
            }
            assert!(began.elapsed() < Duration::from_secs(120), "{what}: {st}");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}

const ROUNDS: u32 = 100_000_000;

fn two_players() -> Value {
    let row = |bet: &str| json!({"bet": bet, "raise": "60", "donk": ""});
    let sizes = [row(""), row(""), row("50 100")];
    json!({
        "board": "Kh9h5h2c7d",
        "range_oop": "AA,KK,99,55,AK,KQ,KJs,QJs,JTs,T9s,T8s,76s,A5s,A4s,65s",
        "range_ip": "AK,KQ,KJ,KTs,QQ,JJ,TT,A9s,98s,55,22,QJs,JTs,87s,A5s",
        "starting_pot": 100, "effective_stack": 400, "max_raises": 3,
        "allin_threshold": 67, "add_allin": false, "oop": sizes, "ip": sizes
    })
}

fn more_players(ranges: &[&str]) -> Value {
    let sizes =
        json!([{"bet": "", "raise": ""}, {"bet": "", "raise": ""}, {"bet": "50", "raise": ""}]);
    json!({
        "board": "Ks9d4c2h8d", "ranges": ranges, "starting_pot": 20,
        "stacks": vec![32; ranges.len()], "sizes": sizes, "max_raises": 0, "allin_threshold": 85
    })
}

/// Solve it, stop it and let it go on: a time as soon as there is one, and none
/// when it is over.
async fn tells(at: &'static str, spot: Value) {
    let app = Arc::new(AppState::default());
    let api = Api::new(app, at);
    api.call("spot", Some(spot)).await;
    api.next("built", |st| st["state"] == "ready").await;
    for _ in 0..2 {
        api.solve(ROUNDS).await;
        let st = api.next("told", |st| st["left_secs"].is_f64()).await;
        // it cannot meet its target: the rounds it may take, at the pace so far
        let a_round = st["left_secs"].as_f64().unwrap() / ROUNDS as f64;
        let so_far = st["elapsed_secs"].as_f64().unwrap();
        assert!(a_round > 0.0 && a_round < so_far / 10.0, "{st}");
        // it counts down between two checks as well
        let last =
            |st: &Value| st["history"].as_array().unwrap().last().unwrap()["iteration"].as_u64();
        api.next("counted", |st| st["iteration"].as_u64() > last(st))
            .await;
        api.call("stop", Some(json!({}))).await;
        api.next("stopped", |st| st["state"] == "stopped").await;
        // the time nobody solved does not count when it goes on
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    // gone on from there, it ends by itself
    api.solve(50).await;
    api.next("done", |st| st["state"] == "done").await;
}

#[tokio::test]
async fn a_two_player_solve_says_how_long_it_still_takes() {
    tells("/api", two_players()).await; // (building it takes the lock below)
}

#[tokio::test]
async fn with_three_and_four_players_it_does_too() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    let three = ["AA,76s,KQ", "QQ,JTs,AK", "JJ,87s,KJs"];
    tells("/api/mw", more_players(&three)).await;
    let four = ["AA,76s", "QQ,JTs", "JJ,87s", "TT,65s"];
    tells("/api/mw4", more_players(&four)).await;
    tokio::task::spawn_blocking(multiway4_api::drop_session)
        .await
        .unwrap();
}

/// A lock that is set while the solve runs starts its averages again: what the
/// checks before it showed says nothing any more.
#[tokio::test]
async fn after_a_lock_the_guess_begins_again() {
    let app = Arc::new(AppState::default());
    let api = Api::new(app, "/api");
    api.call("spot", Some(two_players())).await;
    api.solve(ROUNDS).await;
    let first = |st: &Value| st["history"][0]["iteration"].as_u64();
    let st = api.next("told", |st| st["left_secs"].is_f64()).await;
    let before = first(&st);
    let lock = LockRequest {
        path: vec![],
        mode: LockMode::Range {
            freqs: vec![0.25, 0.5, 0.25],
        },
        label: String::new(),
        lock_path: false,
        lock_path_own: false,
    };
    let _ = lock_node(State(api.app.clone()), Json(lock)).await.unwrap();
    // (the round count goes back to 20, not to 0)
    api.next("begun again", |st| first(st) > before).await;
    api.next("told again", |st| st["left_secs"].is_f64()).await;
    api.call("stop", Some(json!({}))).await;
}

/// Two kinds of solve do not end when the gap is at its target.
#[test]
fn a_fit_and_a_trust_sweep_do_not_guess() {
    let stop = Arc::default();
    let st = StatusInfo {
        state: "running".into(),
        iteration: 40,
        run: time_left::Run::new(0.3, 1000, 10, &stop),
        history: (1..=4)
            .map(|n| HistoryPoint::now(10 * n, 9.0 / n as f64))
            .collect(),
        ..Default::default()
    };
    assert!(st.time_left().is_some());
    let sweep = |current, running| StatusInfo {
        trust_sweep: Some(TrustSweep {
            levels: vec![1.0, 0.5],
            current,
            running,
            points: Vec::new(),
        }),
        ..st.clone()
    };
    assert!(
        sweep(0, true).time_left().is_none(),
        "a level comes after this one"
    );
    assert!(sweep(1, true).time_left().is_some(), "the last one");
    assert!(sweep(0, false).time_left().is_some(), "an earlier sweep");
    let fit = solver::fit::FitView {
        label: String::new(),
        path: Vec::new(),
        player: 0,
        target: Vec::new(),
        achieved: Vec::new(),
        bounty_pct_pot: Vec::new(),
        max_error: 0.1,
        current: Vec::new(),
    };
    let fitting = StatusInfo {
        fits: vec![fit],
        ..st.clone()
    };
    assert!(fitting.time_left().is_none(), "it also waits for the fit");
}
