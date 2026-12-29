//! Preflop Lab STOP over HTTP: the solve ends with one last accuracy check,
//! so the gap it reports belongs to the strategies it leaves; a session that
//! is being replaced ends without one. The last tests: the EVs a game has once
//! HERO is off again, and SOLVE while EVs are being worked out.
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use tower::ServiceExt;

use super::*;

fn app(state: &Arc<AppState>) -> Router {
    Router::new()
        .route("/api/preflop/solve", post(pf_solve))
        .route("/api/preflop/stop", post(pf_stop))
        .route("/api/preflop/status", get(pf_status))
        .route("/api/preflop/save", post(pf_save_game))
        .route("/api/preflop/load", post(pf_load_game))
        .with_state(state.clone())
}

async fn call(state: &Arc<AppState>, request: Request<Body>) -> (StatusCode, serde_json::Value) {
    let response = app(state).oneshot(request).await.unwrap();
    let status = response.status();
    let text = String::from_utf8(
        to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    (
        status,
        serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text)),
    )
}

async fn post_json(
    state: &Arc<AppState>,
    path: &str,
    body: serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    call(
        state,
        Request::post(path)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await
}

async fn http_status(state: &Arc<AppState>) -> serde_json::Value {
    call(
        state,
        Request::get("/api/preflop/status")
            .body(Body::empty())
            .unwrap(),
    )
    .await
    .1
}

/// A fresh 3-handed 20bb game, nothing solved.
fn session(realization: serde_json::Value) -> Arc<AppState> {
    static EQ: std::sync::OnceLock<Arc<solver::preflop::equity::EquityTable>> =
        std::sync::OnceLock::new();
    let eq = EQ
        .get_or_init(|| Arc::new(solver::preflop::equity::EquityTable::build(1000)))
        .clone();
    let mut cfg = serde_json::json!({
        "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 20.0,
        "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 2, "add_allin": true,
        "limp": false
    });
    cfg.as_object_mut()
        .unwrap()
        .extend(realization.as_object().unwrap().clone());
    let s = solver::preflop::PreflopSolver::new(serde_json::from_value(cfg).unwrap(), eq).unwrap();
    let status = PreflopStatus {
        state: "idle".into(),
        ..Default::default()
    };
    let state = Arc::new(AppState::default());
    *state.preflop.lock().unwrap() = Some(PreflopSession {
        solver: Arc::new(Mutex::new(s)),
        stop: Arc::new(AtomicBool::new(false)),
        abandon: Arc::new(AtomicBool::new(false)),
        status: Arc::new(Mutex::new(status)),
        worker: None,
    });
    state
}

/// Start a solve that never ends by itself and wait until it has `iterations` behind it.
async fn solve_until(state: &Arc<AppState>, check_every: u32, iterations: u32) {
    let (code, out) = post_json(
        state,
        "/api/preflop/solve",
        serde_json::json!({"iterations": 1_000_000, "check_every": check_every, "target_gap": 0.0}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{out}");
    let (_, _, status) = pf_session(state).unwrap();
    while status.lock().unwrap().iteration < iterations {
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
}

async fn join(state: &Arc<AppState>) -> PreflopStatus {
    let handle = state
        .preflop
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .worker
        .take()
        .unwrap();
    tokio::task::spawn_blocking(move || handle.join().unwrap())
        .await
        .unwrap();
    pf_session(state).unwrap().2.lock().unwrap().clone()
}

/// How far apart two measurements of the same strategies may be: a graphics
/// card measures in single precision.
const CLOSE: f64 = if cfg!(feature = "card") { 1e-4 } else { 1e-9 };

fn assert_close(a: &[f64], b: &[f64]) {
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(b) {
        assert!((x - y).abs() < CLOSE, "{a:?} vs {b:?}");
    }
}

#[tokio::test]
async fn stop_ends_with_the_gap_of_the_strategies_it_leaves() {
    let state = session(serde_json::json!({"realization": "raw"}));
    // no scheduled check ever comes: the only measurement is the one STOP asks for
    solve_until(&state, 1_000_000, 5).await;
    assert_eq!(http_status(&state).await["stopping"], false);
    let (code, _) = post_json(&state, "/api/preflop/stop", serde_json::json!({})).await;
    assert_eq!(code, StatusCode::OK);
    let st = join(&state).await;
    assert_eq!(
        (
            st.state.as_str(),
            st.stop_reason.as_str(),
            st.phase.as_str()
        ),
        ("stopped", "stopped", "idle"),
        "{}",
        st.error
    );
    assert!(st.iteration >= 5);
    assert_eq!(st.published_iteration, st.iteration);
    assert_eq!(st.accuracy_iteration, Some(st.iteration));
    assert!(st.preview_note.is_empty(), "{}", st.preview_note);
    assert!(st.gap_total > 0.0 && !st.publication().converged);
    // the reported gaps are the gaps of what the solver now holds
    let (solver, stop, _) = pf_session(&state).unwrap();
    {
        let mut s = solver.lock().unwrap();
        assert_eq!(s.iteration, st.iteration);
        let (gaps, evs) = pf_measured_gaps(&mut s);
        assert_close(&st.gaps, &gaps);
        assert_close(&st.evs, &evs);
        assert_close(&[st.gap_total], &[gaps.iter().sum::<f64>()]);
    }
    // the run is over: nothing is "stopping" any more, though the flag stays up
    assert!(stop.load(Ordering::Relaxed));
    assert_eq!(http_status(&state).await["stopping"], false);
}

/// A game that was stopped early still says so after it was saved and opened
/// again, and one that was changed since the check says nothing.
#[tokio::test]
async fn a_saved_game_says_how_far_its_solve_got() {
    let state = session(serde_json::json!({"realization": "raw"}));
    solve_until(&state, 1_000_000, 5).await;
    post_json(&state, "/api/preflop/stop", serde_json::json!({})).await;
    let before = join(&state).await;
    assert!(before.gap_total > 0.0);
    let again = || async {
        for path in ["/api/preflop/save", "/api/preflop/load"] {
            let (code, out) = post_json(&state, path, serde_json::json!({"name": "mine"})).await;
            assert_eq!(code, StatusCode::OK, "{out}");
        }
        pf_session(&state).unwrap().2.lock().unwrap().clone()
    };
    let after = again().await;
    assert_eq!(after.accuracy_iteration, Some(before.iteration));
    assert_eq!(after.stop_reason, "stopped");
    assert_close(&after.gaps, &before.gaps);
    assert_close(&after.evs, &before.evs);
    assert_close(&[after.gap_total], &[before.gap_total]);
    assert!(!after.publication().converged);

    let (_, _, status) = pf_session(&state).unwrap();
    status.lock().unwrap().invalidate_accuracy(before.iteration);
    let after = again().await;
    assert_eq!(after.accuracy_iteration, None);
    assert!(after.gaps.is_empty() && after.stop_reason.is_empty());
}

/// About how long the solve still takes (`time_left.rs`), from its checks: in
/// the status while it runs, and only there.
#[tokio::test]
async fn a_running_solve_says_how_long_it_still_takes() {
    let state = session(serde_json::json!({"realization": "raw"}));
    assert!(http_status(&state).await["left_secs"].is_null());
    solve_until(&state, 5, 40).await;
    // Switching to all 1024 samples resets the clock. Allow enough checks
    // at the new pace, but fail if no estimate comes within 200 rounds.
    let mut st = http_status(&state).await;
    let start = std::time::Instant::now();
    while st["left_secs"].is_null()
        && st["state"] == "running"
        && st["iteration"].as_u64().unwrap_or_default() < 200
        && start.elapsed() < std::time::Duration::from_secs(30)
    {
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        st = http_status(&state).await;
    }
    // its rounds get quicker between two checks, so the last one is timed too
    let (_, _, status) = pf_session(&state).unwrap();
    let timed = status.lock().unwrap().round_at.is_some();
    post_json(&state, "/api/preflop/stop", serde_json::json!({})).await;
    let stopping = http_status(&state).await;
    assert_eq!(join(&state).await.state, "stopped");
    // Assert after joining so a failed estimate cannot leave the card busy.
    let a_round = st["left_secs"].as_f64().expect("a time") / 1e6;
    assert!(a_round > 0.0 && a_round < 10.0, "{st}");
    assert!(timed);
    assert!(stopping["left_secs"].is_null());
    assert!(http_status(&state).await["left_secs"].is_null());
    // SOLVE goes on: the checks of the solve before it do not count
    solve_until(&state, 1_000_000, 45).await;
    assert!(http_status(&state).await["left_secs"].is_null());
    post_json(&state, "/api/preflop/stop", serde_json::json!({})).await;
    join(&state).await;
}

#[tokio::test]
async fn stop_during_a_check_keeps_that_check() {
    let state = session(serde_json::json!({"realization": "raw"}));
    // every iteration is followed by a check, so STOP lands in or right beside one
    solve_until(&state, 1, 5).await;
    post_json(&state, "/api/preflop/stop", serde_json::json!({})).await;
    let st = join(&state).await;
    assert_eq!(
        (st.state.as_str(), st.stop_reason.as_str()),
        ("stopped", "stopped"),
        "{}",
        st.error
    );
    assert_eq!(st.accuracy_iteration, Some(st.iteration));
    let (solver, _, _) = pf_session(&state).unwrap();
    let (gaps, _) = pf_measured_gaps(&mut solver.lock().unwrap());
    assert_close(&st.gaps, &gaps);
}

#[tokio::test]
async fn stop_with_learned_flop_values_measures_and_settles_at_the_final_strategies() {
    let state = session(serde_json::json!({"realization": "leafnet", "leaf_net": "v1"}));
    // a check after every iteration: the net has always just been run for the
    // current iteration count when STOP cuts the next pass short
    solve_until(&state, 1, 3).await;
    post_json(&state, "/api/preflop/stop", serde_json::json!({})).await;
    let st = join(&state).await;
    assert_eq!(
        (st.state.as_str(), st.stop_reason.as_str()),
        ("stopped", "stopped"),
        "{}",
        st.error
    );
    assert_eq!(st.accuracy_iteration, Some(st.iteration));
    let (solver, _, _) = pf_session(&state).unwrap();
    let mut s = solver.lock().unwrap();
    assert!(!s.leaf_values_stale());
    // priced with the net's output at exactly these strategies (no drift), and
    // the reported gaps are the ones that pricing gives
    let (gaps, evs, drift) = s.consistent_gaps_and_evs().expect("learned model");
    assert!(
        drift < CLOSE,
        "left priced {drift} of the pot away from the net's output"
    );
    assert_close(&st.gaps, &gaps);
    assert_close(&st.evs, &evs);
}

#[tokio::test]
async fn a_replaced_session_ends_without_the_last_check() {
    let state = session(serde_json::json!({"realization": "raw"}));
    solve_until(&state, 1_000_000, 5).await;
    let (_, _, status) = pf_session(&state).unwrap();
    pf_stop_and_join(&state, None).await.unwrap();
    let st = status.lock().unwrap().clone();
    assert_eq!(
        (st.state.as_str(), st.stop_reason.as_str()),
        ("stopped", "stopped")
    );
    assert!(st.accuracy_iteration.is_none() && st.gaps.is_empty());
    assert!(st.preview_note.contains("accuracy has not been measured"));
    // the next solve starts clean and its own STOP measures again
    solve_until(&state, 1_000_000, st.iteration + 3).await;
    post_json(&state, "/api/preflop/stop", serde_json::json!({})).await;
    let st = join(&state).await;
    assert_eq!(st.accuracy_iteration, Some(st.iteration));
}

#[tokio::test]
async fn status_says_a_stop_is_on_its_way_while_the_solve_is_still_running() {
    let state = session(serde_json::json!({"realization": "raw"}));
    let (_, stop, status) = pf_session(&state).unwrap();
    status.lock().unwrap().state = "running".into();
    assert_eq!(http_status(&state).await["stopping"], false);
    stop.store(true, Ordering::Relaxed);
    assert_eq!(http_status(&state).await["stopping"], true);
}

/// HERO off brings the table's play back, so every EV on the chart is what it
/// was before HERO: none may keep the flop values of the hero's solve.
#[tokio::test]
async fn action_values_are_the_tables_again_once_hero_is_off() {
    let state = session(serde_json::json!({"realization": "leafnet", "leaf_net": "v1"}));
    let solve = || async {
        let body = serde_json::json!({"iterations": 60, "check_every": 60, "target_gap": 0.0});
        let (code, out) = post_json(&state, "/api/preflop/solve", body).await;
        assert_eq!(code, StatusCode::OK, "{out}");
        assert_eq!(join(&state).await.state, "done");
    };
    let hero = |seat: Option<usize>| {
        let request = serde_json::from_value(serde_json::json!({ "seat": seat })).unwrap();
        pf_hero(State(state.clone()), Json(request))
    };
    // the small blind facing the button's raise
    let evs = || async {
        let request = serde_json::from_value(serde_json::json!({"path": [1]})).unwrap();
        let Json(out) = pf_action_evs(State(state.clone()), Json(request))
            .await
            .unwrap();
        serde_json::from_value::<Vec<f64>>(out["evs"].clone()).unwrap()
    };
    let apart = |a: &[f64], b: &[f64]| {
        let gaps = a.iter().zip(b).map(|(x, y)| (x - y).abs());
        gaps.fold(0f64, f64::max)
    };
    solve().await;
    let table = evs().await;
    let _ = hero(Some(0)).await.unwrap();
    solve().await;
    let against_hero = apart(&evs().await, &table);
    assert!(against_hero > 0.05, "only {against_hero} bb apart");
    let _ = hero(None).await.unwrap();
    let after = apart(&evs().await, &table);
    assert!(after < 1e-4, "{after} bb from what the table had");
}

/// The EVs of a big game take seconds. SOLVE must not wait for them: they are
/// worked out on the side and stop for whoever waits for the game.
#[tokio::test]
async fn action_values_on_the_side_stop_for_a_solve() {
    let state = session(serde_json::json!({"realization": "raw"}));
    let (solver, _, _) = pf_session(&state).unwrap();
    // holds the game as such a request does
    let (busy, is_busy) = std::sync::mpsc::channel();
    let (enough, until) = std::sync::mpsc::channel::<()>();
    let aside = std::thread::spawn(move || {
        let _game = solver.lock().unwrap();
        busy.send(()).unwrap();
        until.recv().unwrap();
    });
    is_busy.recv().unwrap();
    let body = serde_json::json!({"iterations": 1, "target_gap": 0.0});
    let (code, out) = post_json(&state, "/api/preflop/solve", body).await;
    assert_eq!(code, StatusCode::OK, "{out}");
    // what the request looks at. The other tests share it and may have it move
    // for a moment, so it has to stay.
    let mut wanted = 0;
    for _ in 0..1000 {
        let waits = PF_WAITERS.load(Ordering::SeqCst) > PF_ASIDE.load(Ordering::SeqCst);
        wanted = if waits { wanted + 1 } else { 0 };
        if wanted == 50 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    enough.send(()).unwrap();
    aside.join().unwrap();
    assert_eq!(join(&state).await.state, "done");
    assert_eq!(wanted, 50, "nobody told the request that a solve waits");
}
