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
        .route("/api/preflop/locks", get(pf_locks))
        .route("/api/preflop/locks/clear", post(pf_locks_clear))
        .route("/api/preflop/hero", post(pf_hero))
        .route("/api/preflop/session", get(pf_session_info))
        .route("/api/preflop/node", post(pf_node))
        .route("/api/preflop/save", post(pf_save_game))
        .route("/api/preflop/load", post(pf_load_game))
        .route("/api/preflop/export3", post(pf_export3))
        .with_state(state.clone())
}

async fn post_raw(
    state: &Arc<AppState>,
    path: &str,
    body: serde_json::Value,
) -> (StatusCode, serde_json::Value) {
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
    let text = String::from_utf8(
        to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    (
        code,
        serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text)),
    )
}

async fn get_json(state: &Arc<AppState>, path: &str) -> (StatusCode, serde_json::Value) {
    let response = app(state)
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let code = response.status();
    let text = String::from_utf8(
        to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    (
        code,
        serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text)),
    )
}

async fn post_json(state: &Arc<AppState>, path: &str, body: serde_json::Value) {
    let (code, body) = post_raw(state, path, body).await;
    assert_eq!(code, StatusCode::OK, "{body}");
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

fn test_eq() -> Arc<solver::preflop::equity::EquityTable> {
    static EQ: std::sync::OnceLock<Arc<solver::preflop::equity::EquityTable>> =
        std::sync::OnceLock::new();
    EQ.get_or_init(|| Arc::new(solver::preflop::equity::EquityTable::build(1000)))
        .clone()
}

fn session_with_iters(iters: u32, open_raises: &[f64]) -> (Arc<AppState>, Vec<usize>) {
    let cfg = serde_json::from_value(serde_json::json!({
        "positions": ["SB", "BB"], "posts": [0.5, 1.0], "stack": 25.0,
        "open_raises": open_raises, "raise_mults": [3.0], "max_raises": 3, "add_allin": false,
        "limp": true, "realization": "raw"
    }))
    .unwrap();
    let mut s = solver::preflop::PreflopSolver::new(cfg, test_eq()).unwrap();
    for _ in 0..iters {
        s.iterate();
    }
    let raise = s.nodes[0]
        .actions
        .iter()
        .position(|a| a.kind == "raise")
        .unwrap();
    let state = Arc::new(AppState::default());
    *state.preflop.lock().unwrap() = Some(PreflopSession {
        solver: Arc::new(Mutex::new(s)),
        stop: Arc::new(AtomicBool::new(false)),
        abandon: Arc::new(AtomicBool::new(false)),
        status: Arc::new(Mutex::new(PreflopStatus {
            state: "idle".into(),
            iteration: iters,
            published_iteration: iters,
            ..Default::default()
        })),
        worker: None,
    });
    (state, vec![raise])
}

async fn solve_for(state: &Arc<AppState>, iterations: u32, target_gap: f64) -> PreflopStatus {
    post_json(
        state,
        "/api/preflop/solve",
        serde_json::json!({
            "iterations": iterations,
            "check_every": iterations,
            "target_gap": target_gap
        }),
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

struct RemoveFile(std::path::PathBuf);
impl Drop for RemoveFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_dir("saves/preflop");
        let _ = std::fs::remove_dir("saves");
    }
}

/// Locking at iteration 0 or during a young solve (`<= WARM_CLOCK`) must clear
/// `locks_moved` on the next solve so a subsequent solve continues instead of
/// restarting back to `WARM_CLOCK`.
#[tokio::test]
async fn lock_at_iter_zero_and_young_solve_does_not_restart_next_solve() {
    let flat = |v: f32| vec![v; 169];
    let policy = serde_json::json!({
        "call": flat(0.12), "raise": flat(0.03), "jam": flat(0.0), "raise_size": "max"
    });
    for start in [0u32, 10u32] {
        let (state, answer) = session_with_iters(start, &[2.5]);
        post_json(
            &state,
            "/api/preflop/lock",
            serde_json::json!({"path": &answer, "policy": &policy}),
        )
        .await;
        assert!(pf_session(&state).unwrap().0.lock().unwrap().locks_moved());

        let first = solve_for(&state, 100, 0.0).await;
        assert_eq!(first.iteration, start + 100, "start={start}");

        // Second solve with no new lock change must continue, not restart to 20.
        let second = solve_for(&state, 50, 0.0).await;
        assert_eq!(second.iteration, start + 150, "start={start}");
    }
}

/// A lock changed just before or during hero mode restarts the hero's solve
/// only; the table's own answer goes on as it was (docs/agents/solving.md).
#[tokio::test]
async fn hero_mode_lock_restarts_hero_only_and_leaves_table_unrestarted() {
    let flat = |v: f32| vec![v; 169];
    let tight = serde_json::json!({
        "call": flat(0.12), "raise": flat(0.03), "jam": flat(0.0), "raise_size": "max"
    });

    // Part A: lock changed just before entering hero mode.
    let (state, answer) = solved_session();
    post_json(
        &state,
        "/api/preflop/lock",
        serde_json::json!({"path": &answer, "policy": &tight}),
    )
    .await;
    post_json(&state, "/api/preflop/hero", serde_json::json!({"seat": 0})).await;
    {
        let (solver, _, _) = pf_session(&state).unwrap();
        let s = solver.lock().unwrap();
        assert_eq!(s.iteration, 0);
        assert!(!s.locks_moved());
    }
    let hero_st = solve_for(&state, 50, 0.0).await;
    assert_eq!(hero_st.iteration, 50);
    post_json(
        &state,
        "/api/preflop/hero",
        serde_json::json!({"seat": null}),
    )
    .await;
    {
        let (solver, _, _) = pf_session(&state).unwrap();
        let s = solver.lock().unwrap();
        assert_eq!(s.iteration, BEFORE);
        assert!(!s.locks_moved());
    }
    let table_st = solve_for(&state, 50, 0.0).await;
    assert_eq!(
        table_st.iteration,
        BEFORE + 50,
        "table solve must continue from {BEFORE}"
    );

    // Part B: lock changed during hero mode restarts hero, not the table.
    let (state, answer) = solved_session();
    post_json(&state, "/api/preflop/hero", serde_json::json!({"seat": 0})).await;
    let hero_st = solve_for(&state, 100, 0.0).await;
    assert_eq!(hero_st.iteration, 100);
    post_json(
        &state,
        "/api/preflop/lock",
        serde_json::json!({"path": &answer, "policy": &tight}),
    )
    .await;
    let hero_restarted = solve_for(&state, 50, TARGET).await;
    assert_eq!(
        hero_restarted.iteration,
        solver::warm::WARM_CLOCK + 50,
        "hero solve should restart from WARM_CLOCK"
    );

    // Another lock change in hero mode followed by exiting hero before solving:
    // the table's own solve still continues from BEFORE.
    post_json(
        &state,
        "/api/preflop/unlock",
        serde_json::json!({"path": &answer}),
    )
    .await;
    post_json(
        &state,
        "/api/preflop/hero",
        serde_json::json!({"seat": null}),
    )
    .await;
    assert!(!pf_session(&state).unwrap().0.lock().unwrap().locks_moved());
    let table_st = solve_for(&state, 50, 0.0).await;
    assert_eq!(table_st.iteration, BEFORE + 50);
}

/// HTTP E2E for per-hand raise-size `strategy` locks, mutual exclusion,
/// `GET /api/preflop/locks`, `/session`, `/load`, `/locks/clear`, no-op lock
/// accuracy preservation, and `PfPathRequest` rejecting unknown fields.
#[tokio::test]
async fn http_point_locks_strategy_list_clear_and_load_roundtrip() {
    use solver::preflop::equity::{class_index, NUM_CLASSES};

    let (state, answer) = session_with_iters(0, &[2.0, 2.5]);
    let (code, body) = get_json(&state, "/api/preflop/locks").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["locks"], serde_json::json!([]));

    // PfPathRequest rejects unknown keys with 422.
    for ep in ["/api/preflop/node", "/api/preflop/unlock"] {
        let (code, _) = post_raw(&state, ep, serde_json::json!({"path": [], "extra": 1})).await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{ep}");
    }

    let (na, fold, small, big) = {
        let (solver, _, _) = pf_session(&state).unwrap();
        let s = solver.lock().unwrap();
        let nd = &s.nodes[0];
        let fold = nd.actions.iter().position(|a| a.kind == "fold").unwrap();
        let mut raises: Vec<(f64, usize)> = nd
            .actions
            .iter()
            .enumerate()
            .filter(|(_, a)| a.kind == "raise")
            .map(|(i, a)| (a.to, i))
            .collect();
        raises.sort_by(|a, b| a.0.total_cmp(&b.0));
        (nd.actions.len(), fold, raises[0].1, raises[1].1)
    };
    let aa = class_index(12, 12, false);
    let kk = class_index(11, 11, false);
    let mut strat = vec![0f32; na * NUM_CLASSES];
    for h in 0..NUM_CLASSES {
        strat[fold * NUM_CLASSES + h] = 1.0;
    }
    strat[fold * NUM_CLASSES + aa] = 0.0;
    strat[big * NUM_CLASSES + aa] = 1.0;
    strat[fold * NUM_CLASSES + kk] = 0.0;
    strat[small * NUM_CLASSES + kk] = 1.0;

    // Mutual exclusion: policy + strategy together -> 400.
    let flat = |v: f32| vec![v; 169];
    let policy = serde_json::json!({
        "call": flat(0.2), "raise": flat(0.3), "jam": flat(0.0), "raise_size": "max"
    });
    let (code, _) = post_raw(
        &state,
        "/api/preflop/lock",
        serde_json::json!({"path": [], "policy": &policy, "strategy": &strat}),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);

    // Per-hand raise-size lock works at iteration 0 and returns active locks.
    let (code, body) = post_raw(
        &state,
        "/api/preflop/lock",
        serde_json::json!({"path": [], "strategy": &strat}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], true);
    assert_eq!(body["locks"].as_array().unwrap().len(), 1);
    assert_eq!(body["locks"][0]["path"], serde_json::json!([]));
    assert_eq!(body["locks"][0]["reachable"], true);

    let (code, listed) = get_json(&state, "/api/preflop/locks").await;
    assert_eq!(code, StatusCode::OK, "{listed}");
    assert_eq!(listed["locks"].as_array().unwrap().len(), 1);

    let (code, sess) = get_json(&state, "/api/preflop/session").await;
    assert_eq!(code, StatusCode::OK, "{sess}");
    assert_eq!(sess["locks"].as_array().unwrap().len(), 1);

    let (code, node) = post_raw(&state, "/api/preflop/node", serde_json::json!({"path": []})).await;
    assert_eq!(code, StatusCode::OK, "{node}");
    assert_eq!(node["point_locked"], true);
    let node_strat = node["strategy"].as_array().unwrap();
    assert!((node_strat[big * NUM_CLASSES + aa].as_f64().unwrap() - 1.0).abs() < 1e-6);
    assert!((node_strat[small * NUM_CLASSES + kk].as_f64().unwrap() - 1.0).abs() < 1e-6);

    // No-op re-lock does not invalidate measured accuracy; changing it does.
    let st = solve_for(&state, 50, 0.0).await;
    assert_eq!(st.accuracy_iteration, Some(50));
    post_json(
        &state,
        "/api/preflop/lock",
        serde_json::json!({"path": [], "strategy": &strat}),
    )
    .await;
    assert_eq!(
        pf_session(&state)
            .unwrap()
            .2
            .lock()
            .unwrap()
            .accuracy_iteration,
        Some(50),
        "identical re-lock must keep accuracy_iteration"
    );
    let mut strat2 = strat.clone();
    strat2[big * NUM_CLASSES + aa] = 0.5;
    strat2[small * NUM_CLASSES + aa] = 0.5;
    post_json(
        &state,
        "/api/preflop/lock",
        serde_json::json!({"path": [], "strategy": &strat2}),
    )
    .await;
    assert_eq!(
        pf_session(&state)
            .unwrap()
            .2
            .lock()
            .unwrap()
            .accuracy_iteration,
        None,
        "changed lock must invalidate accuracy_iteration"
    );

    // Save + unlock + load restores locks in the /load response.
    {
        let _save_guard = crate::PF_SAVE_TEST_LOCK.lock().await;
        let save_name = format!("pf-locks-e2e-{}", std::process::id());
        let _cleanup = RemoveFile(pf_game_path(&save_name).unwrap());
        post_json(
            &state,
            "/api/preflop/save",
            serde_json::json!({"name": &save_name}),
        )
        .await;
        let (code, unlocked) = post_raw(
            &state,
            "/api/preflop/unlock",
            serde_json::json!({"path": []}),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{unlocked}");
        assert_eq!(unlocked["removed"], true);
        assert_eq!(unlocked["locks"], serde_json::json!([]));

        let (code, loaded) = post_raw(
            &state,
            "/api/preflop/load",
            serde_json::json!({"name": &save_name}),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{loaded}");
        assert_eq!(loaded["locks"].as_array().unwrap().len(), 1);
        assert_eq!(loaded["locks"][0]["path"], serde_json::json!([]));
    }

    // Lock a second node, check 409 while running, then clear all locks.
    post_json(
        &state,
        "/api/preflop/lock",
        serde_json::json!({"path": &answer, "policy": &policy}),
    )
    .await;
    let (_, listed) = get_json(&state, "/api/preflop/locks").await;
    assert_eq!(listed["locks"].as_array().unwrap().len(), 2);

    pf_session(&state).unwrap().2.lock().unwrap().state = "running".into();
    let (code, _) = post_raw(&state, "/api/preflop/locks/clear", serde_json::json!(null)).await;
    assert_eq!(code, StatusCode::CONFLICT);
    pf_session(&state).unwrap().2.lock().unwrap().state = "idle".into();

    let (code, cleared) =
        post_raw(&state, "/api/preflop/locks/clear", serde_json::json!(null)).await;
    assert_eq!(code, StatusCode::OK, "{cleared}");
    assert_eq!(
        cleared,
        serde_json::json!({"ok": true, "removed": 2, "locks": []})
    );
    let (_, listed) = get_json(&state, "/api/preflop/locks").await;
    assert_eq!(listed["locks"], serde_json::json!([]));
}

/// An unsolved three-way flop must report `exportable3: false` in `/node` and
/// be refused by `/export3`, matching two-way `/export`.
#[tokio::test]
async fn unsolved_three_way_flop_is_not_exportable_and_export3_rejects_it() {
    let cfg = serde_json::from_value(serde_json::json!({
        "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 20.0,
        "open_raises": [2.5], "raise_mults": [], "max_raises": 1, "add_allin": false,
        "limp": true, "realization": "raw"
    }))
    .unwrap();
    let s = solver::preflop::PreflopSolver::new(cfg, test_eq()).unwrap();
    let act = |node: usize, kind: &str| {
        s.nodes[node]
            .actions
            .iter()
            .position(|a| a.kind == kind)
            .unwrap()
    };
    let btn_raise = act(0, "raise");
    let sb_node = s.child(0, btn_raise);
    let sb_call = act(sb_node, "call");
    let bb_node = s.child(sb_node, sb_call);
    let bb_call = act(bb_node, "call");
    let flop3 = vec![btn_raise, sb_call, bb_call];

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

    let (code, view) = post_raw(
        &state,
        "/api/preflop/node",
        serde_json::json!({"path": &flop3}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{view}");
    assert!(view["strategy_note"].is_string(), "{view}");
    assert_eq!(view["exportable"], false);
    assert_eq!(view["exportable3"], false);

    let (code, _) = post_raw(
        &state,
        "/api/preflop/export3",
        serde_json::json!({"path": &flop3}),
    )
    .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);

    // Once solved, the same 3-way flop becomes exportable.
    pf_session(&state).unwrap().0.lock().unwrap().iterate();
    let (code, view) = post_raw(
        &state,
        "/api/preflop/node",
        serde_json::json!({"path": &flop3}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{view}");
    assert!(view["strategy_note"].is_null(), "{view}");
    assert_eq!(view["exportable3"], true);
    let (code, exported) = post_raw(
        &state,
        "/api/preflop/export3",
        serde_json::json!({"path": &flop3}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{exported}");
}
