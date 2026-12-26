//! Solving a Preflop Lab game again over HTTP after its point locks changed:
//! a real change starts the averages again and is solved to the target, one
//! the old answer survives goes on from that answer.
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use tower::ServiceExt;

use super::*;

const TARGET: f64 = 0.005;
/// Rounds of the solve before the lock.
const BEFORE: u32 = 600;

fn app(state: &Arc<AppState>) -> Router {
    Router::new()
        .route("/api/preflop/solve", post(pf_solve))
        .route("/api/preflop/lock", post(pf_lock))
        .route("/api/preflop/unlock", post(pf_unlock))
        .with_state(state.clone())
}

async fn post_json(state: &Arc<AppState>, path: &str, body: serde_json::Value) {
    let response = app(state)
        .oneshot(
            Request::post(path)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let code = response.status();
    let text = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(code, StatusCode::OK, "{}", String::from_utf8_lossy(&text));
}

/// Small blind against big blind, 25 bb, solved for `BEFORE` rounds. Returns
/// the path to the big blind's answer to a raise, too.
fn solved_session() -> (Arc<AppState>, Vec<usize>) {
    let eq = Arc::new(solver::preflop::equity::EquityTable::build(1000));
    let cfg = serde_json::from_value(serde_json::json!({
        "positions": ["SB", "BB"], "posts": [0.5, 1.0], "stack": 25.0,
        "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3, "add_allin": false,
        "limp": true, "realization": "raw"
    }))
    .unwrap();
    let mut s = solver::preflop::PreflopSolver::new(cfg, eq).unwrap();
    for _ in 0..BEFORE {
        s.iterate();
    }
    let raise = s.nodes[0].actions.iter().position(|a| a.kind == "raise");
    let state = Arc::new(AppState::default());
    *state.preflop.lock().unwrap() = Some(PreflopSession {
        solver: Arc::new(Mutex::new(s)),
        stop: Arc::new(AtomicBool::new(false)),
        abandon: Arc::new(AtomicBool::new(false)),
        status: Arc::new(Mutex::new(PreflopStatus {
            state: "idle".into(),
            ..Default::default()
        })),
        worker: None,
    });
    (state, vec![raise.unwrap()])
}

async fn solve(state: &Arc<AppState>) -> PreflopStatus {
    post_json(
        state,
        "/api/preflop/solve",
        serde_json::json!({"iterations": 1000, "target_gap": TARGET}),
    )
    .await;
    let handle = {
        let mut guard = state.preflop.lock().unwrap();
        guard.as_mut().unwrap().worker.take().unwrap()
    };
    tokio::task::spawn_blocking(move || handle.join().unwrap())
        .await
        .unwrap();
    let (solver, _, status) = pf_session(state).unwrap();
    assert!(!solver.lock().unwrap().locks_moved(), "left for the next");
    let st = status.lock().unwrap().clone();
    assert_eq!(st.state, "done", "{}", st.error);
    st
}

#[tokio::test]
async fn a_lock_that_changes_the_game_restarts_the_solve_and_reaches_the_target() {
    let (state, answer) = solved_session();
    let flat = |v: f32| vec![v; 169];
    // the big blind folds most hands it should defend
    let policy = serde_json::json!({
        "call": flat(0.12), "raise": flat(0.03), "jam": flat(0.0), "raise_size": "max"
    });
    post_json(
        &state,
        "/api/preflop/lock",
        serde_json::json!({"path": &answer, "policy": policy}),
    )
    .await;
    let st = solve(&state).await;
    assert_eq!(st.stop_reason, "target_reached", "gap {}", st.gap_total);
    assert!(st.gap_total < TARGET);
    assert!(st.iteration < BEFORE, "no restart: {} rounds", st.iteration);

    // and back again
    post_json(
        &state,
        "/api/preflop/unlock",
        serde_json::json!({"path": &answer}),
    )
    .await;
    let st = solve(&state).await;
    assert_eq!(st.stop_reason, "target_reached", "gap {}", st.gap_total);
    assert!(st.iteration < BEFORE, "no restart: {} rounds", st.iteration);
}

#[tokio::test]
async fn a_lock_the_old_answer_survives_goes_on_from_it() {
    let (state, answer) = solved_session();
    // as solved: nobody has anything to relearn
    post_json(
        &state,
        "/api/preflop/lock",
        serde_json::json!({"path": &answer}),
    )
    .await;
    let st = solve(&state).await;
    assert_eq!(st.stop_reason, "target_reached", "gap {}", st.gap_total);
    assert_eq!(st.iteration, BEFORE + 50, "one check after the first");
}
