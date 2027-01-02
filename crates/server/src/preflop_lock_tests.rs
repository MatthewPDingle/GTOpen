//! Solving a Preflop Lab game again over HTTP after its point locks changed:
//! a real change starts the averages again and is solved to the target, one
//! the old answer survives goes on from that answer.
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use serde_json::{json, Value};
use tower::ServiceExt;

use super::*;

const TARGET: f64 = 0.005;
/// Rounds of the solve before the lock.
const BEFORE: u32 = 600;

fn app(state: &Arc<AppState>) -> Router {
    Router::new()
        .route("/api/preflop/spot", post(pf_build))
        .route("/api/preflop/status", get(pf_status))
        .route("/api/preflop/solve", post(pf_solve))
        .route("/api/preflop/lock", post(pf_lock))
        .route("/api/preflop/unlock", post(pf_unlock))
        .route("/api/preflop/locks", get(pf_locks))
        .route("/api/preflop/locks/clear", post(pf_locks_clear))
        .route("/api/preflop/locks/undo", post(pf_locks_undo))
        .route("/api/preflop/locks/redo", post(pf_locks_redo))
        .route("/api/preflop/hero", post(pf_hero))
        .route("/api/preflop/table", post(pf_table))
        .route("/api/preflop/generate", post(pf_generate))
        .route("/api/preflop/trust", post(pf_trust))
        .route("/api/preflop/stop", post(pf_stop))
        .route("/api/preflop/saves", get(saves::games))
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

/// A lock binds the table as well as the hero: one that changes just before or
/// during hero mode restarts the hero's solve, and the table's own once hero
/// mode is off (docs/agents/solving.md).
#[tokio::test]
async fn a_lock_changed_around_hero_mode_restarts_the_hero_and_then_the_table() {
    let flat = |v: f32| vec![v; 169];
    let tight = serde_json::json!({
        "call": flat(0.12), "raise": flat(0.03), "jam": flat(0.0), "raise_size": "max"
    });
    let hero = |seat: Option<usize>| serde_json::json!({ "seat": seat });
    let clock = |state: &Arc<AppState>| {
        let (solver, _, _) = pf_session(state).unwrap();
        let s = solver.lock().unwrap();
        (s.iteration, s.locks_moved())
    };
    let restarted = solver::warm::WARM_CLOCK + 50;

    // changed just before: the hero starts from nothing anyway
    let (state, answer) = solved_session();
    let lock = serde_json::json!({"path": &answer, "policy": &tight});
    post_json(&state, "/api/preflop/lock", lock.clone()).await;
    post_json(&state, "/api/preflop/hero", hero(Some(0))).await;
    assert_eq!(clock(&state), (0, false));
    assert_eq!(solve_for(&state, 50, 0.0).await.iteration, 50);
    post_json(&state, "/api/preflop/hero", hero(None)).await;
    assert_eq!(
        clock(&state),
        (BEFORE, true),
        "the table was not solved since"
    );
    assert_eq!(solve_for(&state, 50, TARGET).await.iteration, restarted);

    // changed during hero mode
    let (state, _) = solved_session();
    post_json(&state, "/api/preflop/hero", hero(Some(0))).await;
    assert_eq!(solve_for(&state, 100, 0.0).await.iteration, 100);
    post_json(&state, "/api/preflop/lock", lock.clone()).await;
    assert_eq!(solve_for(&state, 50, TARGET).await.iteration, restarted);
    // another hero: the table is still behind
    post_json(&state, "/api/preflop/hero", hero(Some(1))).await;
    assert_eq!(clock(&state), (0, false));
    post_json(&state, "/api/preflop/hero", hero(None)).await;
    assert_eq!(clock(&state), (BEFORE, true));
    assert_eq!(solve_for(&state, 50, TARGET).await.iteration, restarted);

    // no change: hero mode leaves the table's answer as it was
    post_json(&state, "/api/preflop/hero", hero(Some(0))).await;
    post_json(&state, "/api/preflop/lock", lock).await;
    post_json(&state, "/api/preflop/hero", hero(None)).await;
    assert_eq!(clock(&state), (restarted, false));
}

/// `locks_mark` of the game: My Hands tells by it whether a session was checked
/// against the same locks.
async fn mark(state: &Arc<AppState>) -> Value {
    let (code, game) = get_json(state, "/api/preflop/session").await;
    assert_eq!(code, StatusCode::OK, "{game}");
    game["locks_mark"].clone()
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
    let first = mark(&state).await;
    assert!(first.is_string(), "{first}");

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
    assert_eq!(mark(&state).await, first, "the solve went on, same locks");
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
    let second = mark(&state).await;
    assert!(second.is_string() && second != first);

    // Save + unlock + load restores locks in the /load response.
    {
        let save_name = "locks";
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
        assert_eq!(mark(&state).await, Value::Null);

        let (code, loaded) = post_raw(
            &state,
            "/api/preflop/load",
            serde_json::json!({"name": &save_name}),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{loaded}");
        assert_eq!(loaded["locks"].as_array().unwrap().len(), 1);
        assert_eq!(loaded["locks"][0]["path"], serde_json::json!([]));
        assert_eq!(mark(&state).await, second, "the save has the same locks");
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
    assert_ne!(mark(&state).await, second);

    pf_session(&state).unwrap().2.lock().unwrap().state = "running".into();
    let (code, _) = post_raw(&state, "/api/preflop/locks/clear", serde_json::json!(null)).await;
    assert_eq!(code, StatusCode::CONFLICT);
    pf_session(&state).unwrap().2.lock().unwrap().state = "idle".into();

    let (code, cleared) =
        post_raw(&state, "/api/preflop/locks/clear", serde_json::json!(null)).await;
    assert_eq!(code, StatusCode::OK, "{cleared}");
    assert_eq!(cleared["ok"], true);
    assert_eq!(cleared["removed"], 2);
    assert_eq!(cleared["locks"], json!([]));
    assert_eq!(cleared["lock_state"]["can_undo"], true);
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

async fn node_at(state: &Arc<AppState>, path: &[usize]) -> Value {
    let (code, node) = post_raw(state, "/api/preflop/node", json!({"path":path})).await;
    assert_eq!(code, StatusCode::OK, "{node}");
    node
}

#[tokio::test]
async fn preflop_four_bet_profile_survives_generate_table_and_node() {
    let (state, mut path) = solved_session();
    let mut req = json!({"seat":1,"adaptive_from":null,"stats":{
        "vpip":42,"pfr":38,"threebet":12,"fold_to_3bet":35,"squeeze":10,
        "cont_vs_raise":45,"fourbet":10,"flatten":0.2,"raise_size":"min"
    }});
    let generate = "/api/preflop/generate";
    let (code, old) = post_raw(&state, generate, req.clone()).await;
    assert_eq!(code, StatusCode::OK, "{old}");
    assert!(old["profile"]["response"].get("vs_4bet").is_none());
    assert!(old["implied"].get("cont_vs_4bet").is_none());
    for bad in [-0.1, 100.1] {
        req["stats"]["fold_to_4bet"] = json!(bad);
        let (code, error) = post_raw(&state, generate, req.clone()).await;
        assert_eq!(code, StatusCode::BAD_REQUEST);
        assert!(error.to_string().contains("fold_to_4bet"));
    }
    req["stats"]["fold_to_4bet"] = json!(75);
    let (code, out) = post_raw(&state, generate, req).await;
    assert_eq!(code, StatusCode::OK, "{out}");
    let profile = &out["profile"];
    assert_eq!(profile["buckets"], old["profile"]["buckets"]);
    assert_eq!(profile["response"]["source_stats"]["fold_to_4bet"], 75.0);
    assert_eq!(
        out["implied"]["model_evidence"]["vs_4bet"]["kind"],
        "stat_derived"
    );
    check_profile_file(profile).unwrap();
    post_json(
        &state,
        "/api/preflop/table",
        json!({"seats":[
            {"frozen":false}, {"frozen":false,"profile":profile}
        ]}),
    )
    .await;
    for _ in 0..2 {
        let view = node_at(&state, &path).await;
        let actions = view["actions"].as_array().unwrap();
        path.push(
            actions
                .iter()
                .position(|a| a["kind"] == "raise" || a["kind"] == "jam")
                .unwrap(),
        );
    }
    let node = node_at(&state, &path).await;
    assert_eq!(node["model_evidence"]["policy_key"], "vs_4bet");
    let fold = node["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["kind"] == "fold")
        .unwrap();
    // 75 is for a 4-bet to 2.5 times the 3-bet. This one is all-in, 25 over 7.5,
    // so a few more fold (the law: `--test preflop_price` of the solver).
    let folds = fold["freq"].as_f64().unwrap();
    assert!((folds - 0.904).abs() < 0.005, "{folds}");
}

fn expected(st: &Value) -> String {
    format!(
        "{}.{}",
        st["session_id"].as_str().unwrap(),
        st["revision"].as_u64().unwrap()
    )
}

fn action(node: &Value, kind: &str) -> usize {
    node["actions"]
        .as_array()
        .unwrap()
        .iter()
        .position(|a| a["kind"] == kind)
        .unwrap()
}

fn freq(node: &Value, kind: &str) -> f64 {
    node["actions"][action(node, kind)]["freq"]
        .as_f64()
        .unwrap()
}

/// The decision in #312. Walk the actual menus instead of assuming action
/// indices. The frequencies in the mock-up are illustrative, not fixtures.
#[tokio::test]
async fn six_max_bb_folds_seventy_percent_to_btn_and_the_table_adapts() {
    let state = Arc::new(AppState::default());
    post_json(
        &state,
        "/api/preflop/spot?expected=empty",
        json!({
            "positions":["UTG","HJ","CO","BTN","SB","BB"],"posts":[0,0,0,0,0.5,1],
            "stack":100,"open_raises":[2.5],"raise_mults":[3],"max_raises":2,
            "limp":false,"add_allin":false,"card_removal":true,"rake_pct":5,"rake_cap":3,
            "no_flop_no_drop":true,"realization":"balanced"
        }),
    )
    .await;
    let base = solve(&state).await;
    assert_eq!(base.stop_reason, "target_reached", "gap {}", base.gap_total);
    let mut path = vec![];
    for kind in ["fold", "fold", "fold", "raise", "fold"] {
        let v = node_at(&state, &path).await;
        path.push(action(&v, kind));
    }
    let before = node_at(&state, &path).await;
    assert_eq!(before["actor_pos"], "BB");
    assert_eq!(before["history"][3]["actor_pos"], "BTN");
    assert_eq!(before["history"][3]["actions"][path[3]]["to"], 2.5);
    assert_eq!(before["actions"][action(&before, "raise")]["to"], 7.5);
    let mut freqs = vec![0.0; before["actions"].as_array().unwrap().len()];
    let goals = [("fold", 0.7), ("call", 0.2), ("raise", 0.1)];
    for (kind, f) in goals {
        freqs[action(&before, kind)] = f;
    }
    let url = format!(
        "/api/preflop/lock?expected={}",
        expected(&before["publication"])
    );
    let (code, edit) = post_raw(
        &state,
        &url,
        json!({
            "path":path,"target":{"method":"least_loss","freqs":freqs}
        }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{edit}");
    let locked = &edit["locks"][0];
    assert_eq!(locked["actor_pos"], "BB");
    assert_eq!(locked["line"][3]["actor_pos"], "BTN");
    assert_eq!(locked["path"], json!(path));
    let (_, stale) = get_json(&state, "/api/preflop/status").await;
    assert_eq!(stale["locks_moved"], true);
    assert_eq!(stale["lock_count"], 1);
    assert!(stale["accuracy_iteration"].is_null());
    assert_eq!(stale["evs"], json!([]));
    let changed = solve(&state).await;
    let after = node_at(&state, &path).await;
    let btn = |n: &Value| freq(&n["history"][3], "raise");
    let sb = |n: &Value| freq(&n["history"][4], "fold");
    println!("6-max (balanced): rounds {} -> {}, gap {:.7} -> {:.7} bb; BTN open {:.4}% -> {:.4}%, SB fold {:.4}% -> {:.4}%",
        base.iteration,changed.iteration,base.gap_total,changed.gap_total,
        100.*btn(&before),100.*btn(&after),100.*sb(&before),100.*sb(&after));
    for (kind, goal) in goals {
        println!(
            "BB {kind} {:.5}% -> {:.5}%",
            100. * freq(&before, kind),
            100. * freq(&after, kind)
        );
        assert!((freq(locked, kind) - goal).abs() < 1e-6);
        assert!((freq(&after, kind) - goal).abs() < 1e-6);
    }
    assert_eq!(changed.stop_reason, "target_reached");
    assert!(changed.gap_total < TARGET);
    assert!((btn(&before) - btn(&after)).abs() > 0.01);
    assert_eq!(after["publication"]["locks_moved"], false);
    assert_eq!(after["publication"]["converged"], true);
    assert_eq!(after["point_locked"], true);
}

async fn change(state: &Arc<AppState>, route: &str, body: Value) -> Value {
    let (_, current) = get_json(state, "/api/preflop/locks").await;
    let uri = format!(
        "/api/preflop/{route}?expected={}",
        expected(&current["lock_state"])
    );
    let (code, response) = post_raw(state, &uri, body).await;
    assert_eq!(code, StatusCode::OK, "{uri}: {response}");
    let (_, listed) = get_json(state, "/api/preflop/locks").await;
    assert_eq!(listed["locks"], response["locks"]);
    assert_eq!(listed["lock_state"], response["lock_state"]);
    assert_eq!(
        listed["lock_state"]["lock_count"],
        listed["locks"].as_array().unwrap().len()
    );
    response
}

#[tokio::test]
async fn scale_validates_before_editing_and_matches_each_raise_size() {
    let (state, _) = session_with_iters(80, &[2., 2.5]);
    let root = node_at(&state, &[]).await;
    assert_eq!(root["actions"].as_array().unwrap().len(), 4);
    let initial = get_json(&state, "/api/preflop/locks").await.1;
    let target = json!({"method":"scale","freqs":[0.7,0.2,0.06,0.04]});
    let policy = json!({"call":vec![0.4;169], "raise":vec![0.2;169], "jam":vec![0.;169], "raise_size":"max"});
    let terminal = action(&root, "fold");
    for invalid in [
        json!({"path":[],"target":target,"strategy":[]}),
        json!({"path":[],"target":target,"policy":policy}),
        json!({"path":[terminal],"target":target}),
        json!({"path":[99],"target":target}),
        json!({"path":[],"target":{"method":"least_loss","freqs":[1,2]}}),
        json!({"path":[],"target":{"method":"scale","freqs":[0,0,0,0]}}),
        json!({"path":[],"target":{"method":"scale","freqs":[1,1,-1,0]}}),
        json!({"path":[],"target":{"method":"hands","freqs":[1,0,0,0],"hands":[]}}),
        json!({"path":[],"target":{"method":"hands","freqs":[1,0,0,0],"hands":[168,169]}}),
        json!({"path":[],"target":{"method":"hands","freqs":[1,0,0,0],"hands":vec![0;170]}}),
    ] {
        let (code, reply) = post_raw(&state, "/api/preflop/lock", invalid).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{reply}");
    }
    for bad in [
        Value::Null,
        json!({"method":"hands","freqs":[1,0,0,0]}),
        json!({"method":"scale","freqs":[1,0,0,0],"hands":[0]}),
        json!({"method":"unknown","freqs":[1,0,0,0]}),
    ] {
        let (code, _) =
            post_raw(&state, "/api/preflop/lock", json!({"path":[],"target":bad})).await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert_eq!(get_json(&state, "/api/preflop/locks").await.1, initial);
    assert_eq!(node_at(&state, &[]).await["strategy"], root["strategy"]);
    let body = json!({"path":[],"target":target});
    let edit = change(&state, "lock", body.clone()).await;
    assert_eq!(edit["changed"], true);
    let live = node_at(&state, &[]).await;
    for (i, want) in [0.7, 0.2, 0.06, 0.04].into_iter().enumerate() {
        for v in [&live, &edit["locks"][0]] {
            let got = v["actions"][i]["freq"].as_f64().unwrap();
            assert!((got - want).abs() < 1e-6, "{i}: {got} vs {want}");
        }
    }
    let repeat = change(&state, "lock", body).await;
    assert_eq!(repeat["changed"], false);
    assert_eq!(repeat["lock_state"], edit["lock_state"]);
    let pure = change(
        &state,
        "lock",
        json!({"path":[],"target":{"method":"scale","freqs":[0,0,1,0]}}),
    )
    .await;
    assert_eq!(pure["locks"][0]["actions"][2]["freq"], 1.0);
    let snap = node_at(&state, &[]).await;
    for (i, weight) in snap["strategy"].as_array().unwrap().iter().enumerate() {
        assert_eq!(
            weight.as_f64().unwrap(),
            if i / 169 == 2 { 1.0 } else { 0.0 }
        );
    }
}

#[tokio::test]
async fn picked_columns_freeze_multi_node_history_and_saved_edits() {
    let (state, answer) = session_with_iters(80, &[2., 2.5]);
    let root = node_at(&state, &[]).await;
    let values = [0.05, 0.15, 0.3, 0.5];
    let hands = [168, 167, 155]; // AA, AKs, AKo
    let edit = change(
        &state,
        "lock",
        json!({"path":[],"target":{"method":"hands","freqs":values,"hands":hands}}),
    )
    .await;
    let picked = node_at(&state, &[]).await;
    assert_eq!(edit["locks"][0]["hands"], json!([155, 167, 168]));
    for (i, &f) in values.iter().enumerate() {
        assert!((edit["locks"][0]["hand_freqs"][i].as_f64().unwrap() - f).abs() < 1e-7);
    }
    for (i, v) in picked["strategy"].as_array().unwrap().iter().enumerate() {
        if hands.contains(&(i % 169)) {
            assert!((v.as_f64().unwrap() - values[i / 169]).abs() < 1e-7);
        } else {
            assert_eq!(v, &root["strategy"][i], "unpicked column {}", i % 169);
        }
    }
    let additional = change(
        &state,
        "lock",
        json!({"path":[],"target":{"method":"hands","freqs":[1,0,0,0],"hands":[0]}}),
    )
    .await;
    assert_eq!(additional["locks"][0]["hands"], json!([0, 155, 167, 168]));
    assert!(additional["locks"][0].get("hand_freqs").is_none());
    let sigma = node_at(&state, &answer).await["strategy"].clone();
    let both = change(&state, "lock", json!({"path":answer})).await; // Freeze, with no rounding
    assert_eq!(both["locks"].as_array().unwrap().len(), 2);
    assert_eq!(node_at(&state, &answer).await["strategy"], sigma);
    let clear = change(&state, "locks/clear", Value::Null).await;
    assert_eq!(clear["removed"], 2);
    assert_eq!(clear["locks"], json!([]));
    let restored = change(&state, "locks/undo", Value::Null).await;
    assert_eq!(restored["locks"], both["locks"]);
    assert_eq!(restored["lock_state"]["can_redo"], true);
    let noop = change(&state, "lock", json!({"path":answer})).await;
    assert_eq!(noop["changed"], false);
    assert_eq!(noop["lock_state"], restored["lock_state"]);
    let redone = change(&state, "locks/redo", Value::Null).await;
    assert_eq!(redone["locks"], json!([]));
    assert_eq!(redone["lock_state"]["can_redo"], false);
    change(&state, "locks/undo", Value::Null).await;
    let remove = change(&state, "unlock", json!({"path":answer})).await;
    assert_eq!(remove["locks"], additional["locks"]);
    assert_eq!(remove["lock_state"]["can_redo"], false);
    assert_eq!(
        change(&state, "locks/redo", Value::Null).await["changed"],
        false
    );

    let name = "picked";
    for stale in [true, false] {
        let current = get_json(&state, "/api/preflop/locks").await.1;
        let old = expected(&current["lock_state"]);
        post_json(
            &state,
            "/api/preflop/save",
            json!({"name":name,"expected":old}),
        )
        .await;
        let cleared = change(&state, "locks/clear", Value::Null).await;
        let (code, _) = post_raw(
            &state,
            "/api/preflop/load",
            json!({"name":name,"expected":old}),
        )
        .await;
        assert_eq!(code, StatusCode::CONFLICT);
        let (code, loaded) = post_raw(
            &state,
            "/api/preflop/load",
            json!({"name":name,"expected":expected(&cleared["lock_state"])}),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{loaded}");
        assert_eq!(loaded["locks"], current["locks"]);
        assert_eq!(loaded["lock_state"]["lock_count"], 1);
        assert_eq!(loaded["lock_state"]["locks_moved"], stale);
        assert_eq!(loaded["lock_state"]["can_undo"], false);
        assert_eq!(loaded["lock_state"]["can_redo"], false);
        assert_ne!(
            loaded["lock_state"]["session_id"],
            current["lock_state"]["session_id"]
        );
        assert_eq!(
            get_json(&state, "/api/preflop/status").await.1["locks_moved"],
            stale
        );
        assert_eq!(
            get_json(&state, "/api/preflop/session").await.1["locks"],
            current["locks"]
        );
        assert_eq!(
            post_raw(
                &state,
                &format!("/api/preflop/locks/clear?expected={old}"),
                Value::Null
            )
            .await
            .0,
            StatusCode::CONFLICT
        );
        if stale {
            solve_for(&state, 50, 0.0).await;
        }
    }
}

#[tokio::test]
async fn stale_requests_cannot_change_or_replace_the_game_and_running_edits_do_not_queue() {
    let (state, _) = session_with_iters(50, &[2.5]);
    let (solver, stop, status) = pf_session(&state).unwrap();
    let v = node_at(&state, &[]).await;
    let stamp = expected(&v["publication"]);
    let locked = change(&state, "lock", json!({"path":[]})).await;
    let mutations = [
        ("lock", json!({"path":[]})),
        ("unlock", json!({"path":[]})),
        ("locks/undo", Value::Null),
        ("locks/redo", Value::Null),
        ("locks/clear", Value::Null),
    ];
    for (route, body) in &mutations {
        let uri = format!("/api/preflop/{route}?expected={stamp}");
        let (code, err) = post_raw(&state, &uri, body.clone()).await;
        assert_eq!(code, StatusCode::CONFLICT, "{route}: {err}");
    }
    let (code, err) = post_raw(
        &state,
        "/api/preflop/solve",
        json!({"expected":stamp,"iterations":5}),
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT, "{err}");
    let (code, err) = post_raw(
        &state,
        "/api/preflop/save",
        json!({"expected":stamp,"name":"pf-stale"}),
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT, "{err}");
    let cfg = json!({"positions":["SB","BB"],"posts":[0.5,1],"stack":10,"open_raises":[],
        "raise_mults":[3.0],"max_raises":1,"add_allin":true,"limp":false,"realization":"raw"});
    for token in [&stamp, "empty"] {
        let uri = format!("/api/preflop/spot?expected={token}");
        let (code, err) = post_raw(&state, &uri, cfg.clone()).await;
        assert_eq!(code, StatusCode::CONFLICT, "{err}");
    }

    // An edit that raced the build invalidates the second check at the swap.
    let other = session_with_iters(0, &[2.5])
        .0
        .preflop
        .lock()
        .unwrap()
        .take()
        .unwrap();
    let err = pf_install_session(&state, other, Some(&stamp))
        .await
        .unwrap_err();
    assert_eq!(err.0, StatusCode::CONFLICT);
    assert!(!stop.load(Ordering::Relaxed));

    // Hold the real solver mutex, as the worker does during a long sweep.
    // 409 should come from the status without waiting for that mutex.
    status.lock().unwrap().state = "running".into();
    let (ready, held) = std::sync::mpsc::channel();
    let (done, release) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let _solver = solver.lock().unwrap();
        ready.send(()).unwrap();
        release
            .recv_timeout(std::time::Duration::from_secs(10))
            .is_ok()
    });
    held.recv().unwrap();
    for (route, body) in mutations {
        let (code, err) = post_raw(&state, &format!("/api/preflop/{route}"), body).await;
        assert_eq!(code, StatusCode::CONFLICT, "{route}: {err}");
    }
    let (_, active) = get_json(&state, "/api/preflop/status").await;
    assert_eq!(active["locks_moved"], true);
    done.send(()).unwrap();
    assert!(worker.join().unwrap());
    status.lock().unwrap().state = "idle".into();
    assert_eq!(
        get_json(&state, "/api/preflop/locks").await.1["locks"],
        locked["locks"]
    );

    let old = expected(&locked["lock_state"]);
    let (code, replacement) =
        post_raw(&state, &format!("/api/preflop/spot?expected={old}"), cfg).await;
    assert_eq!(code, StatusCode::OK, "{replacement}");
    assert_ne!(
        replacement["lock_state"]["session_id"],
        locked["lock_state"]["session_id"]
    );
    assert_eq!(replacement["lock_state"]["can_undo"], false);
    let stale = format!("/api/preflop/lock?expected={old}");
    assert_eq!(
        post_raw(&state, &stale, json!({"path":[]})).await.0,
        StatusCode::CONFLICT
    );
    let (_, list) = get_json(&state, "/api/preflop/locks").await;
    assert_eq!(list["locks"], json!([]));
}

#[tokio::test]
async fn stale_through_the_restart_check_and_interruption_until_an_answer_is_published() {
    let (state, _) = session_with_iters(80, &[2.5]);
    change(&state, "lock", json!({"path":[]})).await;
    let (solver, _, status) = pf_session(&state).unwrap();
    {
        let mut s = solver.lock().unwrap();
        status.lock().unwrap().state = "running".into();
        assert!(pf_restart_for_locks(&mut s, 0.1, TARGET).is_some());
        assert!(!s.locks_moved()); // the solver consumed the flag
        let st = status.lock().unwrap();
        assert!(st.publication().locks.locks_moved); // the page has not
        assert!(!st.publication().converged);
        assert!(st.check_edit(None).is_ok());
    }
    let (_, active) = get_json(&state, "/api/preflop/status").await;
    assert_eq!(active["locks_moved"], true);
    pf_finish_preflop(
        &mut solver.lock().unwrap(),
        &status,
        "stopped",
        PfEnd::Interrupted,
        None,
    );
    assert!(
        solver.lock().unwrap().locks_moved(),
        "a saved interrupted game must remember the edit"
    );
    assert_eq!(
        node_at(&state, &[]).await["publication"]["locks_moved"],
        true
    );
    let st = solve_for(&state, 50, 0.).await;
    assert!(!st.locks.locks_moved);
    assert_eq!(
        node_at(&state, &[]).await["publication"]["locks_moved"],
        false
    );
}

#[tokio::test]
async fn model_writes_reserve_the_game_before_waiting_and_reject_stale_requests() {
    for (route, mut body) in [
        ("table", json!({"seats":[{"frozen":true},{}]})),
        ("hero", json!({"seat":1})),
        ("trust", json!({"trust":1.0})),
    ] {
        let (state, _) = session_with_iters(5, &[2.5]);
        let (solver, stop, status) = pf_session(&state).unwrap();
        let initial = get_json(&state, "/api/preflop/status").await.1;
        let stamp = expected(&initial);
        let uri = format!("/api/preflop/{route}");
        body["expected"] = json!("another-session.0");
        assert_eq!(
            post_raw(&state, &uri, body.clone()).await.0,
            StatusCode::CONFLICT
        );
        assert_eq!(get_json(&state, "/api/preflop/status").await.1, initial);

        // Delay the real handler at the solver mutex, then start a solve
        // with the still-published revision. Neither request can slip past.
        let (ready, held) = std::sync::mpsc::channel();
        let (done, release) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _guard = solver.lock().unwrap();
            ready.send(()).unwrap();
            release
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
        });
        held.recv().unwrap();
        body["expected"] = json!(stamp);
        let request = post_raw(&state, &uri, body.clone());
        tokio::pin!(request);
        tokio::select! {
            biased;
            result = &mut request => panic!("write returned before acquiring solver: {result:?}"),
            _ = std::future::ready(()) => {}
        }
        assert!(status.lock().unwrap().writing, "{route}");
        let solve = json!({"iterations":2, "expected":stamp});
        assert_eq!(
            post_raw(&state, "/api/preflop/solve", solve.clone())
                .await
                .0,
            StatusCode::CONFLICT
        );
        done.send(()).unwrap();
        worker.join().unwrap();
        let (code, out) = request.await;
        assert_eq!(code, StatusCode::OK, "{route}: {out}");
        assert_eq!(out["lock_state"]["revision"], 1);
        assert!(!status.lock().unwrap().writing);
        assert_eq!(
            post_raw(&state, "/api/preflop/solve", solve).await.0,
            StatusCode::CONFLICT
        );
        assert_eq!(post_raw(&state, &uri, body).await.0, StatusCode::CONFLICT);
        let stop_uri = |s: &str| format!("/api/preflop/stop?expected={s}");
        assert_eq!(
            post_raw(&state, &stop_uri(&stamp), Value::Null).await.0,
            StatusCode::CONFLICT
        );
        assert!(!stop.load(Ordering::Relaxed));
        post_json(
            &state,
            &stop_uri(&expected(&out["lock_state"])),
            Value::Null,
        )
        .await;
        assert!(stop.load(Ordering::Relaxed));
    }
}

#[tokio::test]
async fn default_state_can_list_and_reject_missing_saves_without_setup() {
    let state = Arc::new(AppState::default());
    assert_eq!(get_json(&state, "/api/preflop/saves").await.1, json!([]));
    let dir = state.pf_games_dir().to_owned();
    assert!(dir.starts_with(std::env::temp_dir()) && dir.is_dir());
    let (code, _) = post_raw(&state, "/api/preflop/load", json!({"name":"missing"})).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(state.pf_games_dir(), dir);
    drop(state);
    assert!(!dir.exists());
}

#[tokio::test]
async fn same_name_saves_are_exclusive_to_their_test_directory() {
    let (a, _) = session_with_iters(3, &[2.5]);
    let (b, _) = session_with_iters(7, &[2.5]);
    let first = pf_game_path(a.pf_games_dir(), "same").unwrap();
    let second = pf_game_path(b.pf_games_dir(), "same").unwrap();
    assert_ne!(a.pf_games_dir(), b.pf_games_dir());
    assert!(a.pf_games_dir().starts_with(std::env::temp_dir()));
    let name = json!({"name":"same"});
    post_json(&a, "/api/preflop/save", name.clone()).await;
    assert_eq!(get_json(&b, "/api/preflop/saves").await.1, json!([]));
    let bytes = std::fs::read(&first).unwrap();
    post_json(&b, "/api/preflop/save", name).await;
    assert_ne!(std::fs::read(&second).unwrap(), bytes);
    drop(b);
    assert_eq!(std::fs::read(first).unwrap(), bytes);
    assert!(!second.parent().unwrap().exists());
}

#[tokio::test]
async fn write_reservation_excludes_solves_and_swaps_and_rechecks_after_waiting() {
    let (state, _) = session_with_iters(40, &[2.5]);
    let (_, _, status) = pf_session(&state).unwrap();
    let first = get_json(&state, "/api/preflop/status").await.1;
    let token = expected(&first);
    let write = PfWrite::begin(&state, Some(&token)).unwrap();
    assert_eq!(get_json(&state, "/api/preflop/status").await.1, first);
    for (endpoint, body) in [
        ("solve", json!({"iterations":2})),
        ("lock", json!({"path":[]})),
        ("hero", json!({"seat":0})),
        ("locks/clear", Value::Null),
    ] {
        let uri = format!("/api/preflop/{endpoint}");
        let (code, err) = post_raw(&state, &uri, body).await;
        assert_eq!(code, StatusCode::CONFLICT, "{uri}: {err}");
    }
    assert_eq!(
        pf_stop_and_join(&state, None).await.unwrap_err().0,
        StatusCode::CONFLICT
    );
    // Model change already holding the solver when the reservation began.
    status.lock().unwrap().locks.revision += 1;
    assert!(matches!(write.solver(), Err((StatusCode::CONFLICT, _))));
    drop(write);
    assert_eq!(
        change(&state, "lock", json!({"path":[]})).await["changed"],
        true
    );
}

/// What a page is told of the save of its game: its name, and whether the
/// game was opened from it and not solved since.
async fn on_disk(state: &Arc<AppState>) -> (Value, Value) {
    let status = get_json(state, "/api/preflop/status").await.1;
    let session = get_json(state, "/api/preflop/session").await.1;
    assert_eq!(status["saved"], session["saved"]);
    (status["saved"].clone(), status["opened"].clone())
}

async fn save_as(state: &Arc<AppState>, name: &str) -> Value {
    let (code, reply) = post_raw(state, "/api/preflop/save", json!({ "name": name })).await;
    assert_eq!(code, StatusCode::OK, "{reply}");
    assert_eq!(on_disk(state).await.0, reply["saved"]);
    reply["saved"].clone()
}

/// A page that is opened again, or a second one, finds the game on the server
/// and asks whether it is on the disk.
#[tokio::test]
async fn a_game_has_the_name_of_its_save_until_something_in_it_changes() {
    let (state, answer) = session_with_iters(30, &[2.5]);
    assert_eq!(on_disk(&state).await, (Value::Null, json!(false)));
    for (route, body) in [
        ("lock", json!({"path": &answer})),
        ("locks/undo", Value::Null),
        (
            "table",
            json!({"seats": [{"frozen": true}, {}], "keep_learned": true}),
        ),
        ("trust", json!({"trust": 1.0})),
        ("hero", json!({"seat": 1})),
        ("hero", json!({"seat": null})),
    ] {
        assert_eq!(save_as(&state, "my game").await, "my game");
        post_json(&state, &format!("/api/preflop/{route}"), body).await;
        assert_eq!(on_disk(&state).await.0, Value::Null, "{route}");
    }

    // An opened game is the one in its file. As soon as a solve starts it is not.
    save_as(&state, "my game").await;
    post_json(&state, "/api/preflop/load", json!({"name": "my game"})).await;
    assert_eq!(on_disk(&state).await, (json!("my game"), json!(true)));
    let long = json!({"iterations": 1_000_000, "target_gap": 0.0});
    post_json(&state, "/api/preflop/solve", long).await;
    assert_eq!(on_disk(&state).await, (Value::Null, json!(false)));
    pf_stop_and_join(&state, None).await.unwrap();
    assert_eq!(on_disk(&state).await, (Value::Null, json!(false)));
}

/// A solve after a change of the locks starts over at round 20 and can end at
/// the very round the save was made at. It is another solve all the same.
#[tokio::test]
async fn a_game_solved_again_to_the_same_round_is_not_the_saved_one() {
    let (state, answer) = session_with_iters(30, &[2.5]);
    save_as(&state, "round 30").await;
    let before = pf_session(&state)
        .unwrap()
        .0
        .lock()
        .unwrap()
        .arena_snapshot();
    for route in ["lock", "unlock"] {
        change(&state, route, json!({"path": &answer})).await;
        assert_eq!(solve_for(&state, 10, 0.0).await.iteration, 30);
    }
    let after = pf_session(&state)
        .unwrap()
        .0
        .lock()
        .unwrap()
        .arena_snapshot();
    assert!(before != after);
    assert_eq!(on_disk(&state).await.0, Value::Null);
}

#[tokio::test]
async fn a_save_that_is_gone_or_another_one_does_not_name_the_game() {
    let (state, _) = session_with_iters(5, &[2.5]);
    let file = pf_game_path(state.pf_games_dir(), "my game").unwrap();
    save_as(&state, "my game").await;
    std::fs::remove_file(&file).unwrap();
    assert_eq!(on_disk(&state).await.0, Value::Null);

    // another game copied over it
    save_as(&state, "my game").await;
    std::fs::write(&file, "another game").unwrap();
    assert_eq!(on_disk(&state).await.0, Value::Null);
}

/// macOS and Windows keep "Mine" and "MINE" as one file, under the name it was
/// given first. The page looks the name up in the list of saves.
#[tokio::test]
async fn a_save_has_the_name_it_has_in_the_list() {
    let (state, _) = session_with_iters(5, &[2.5]);
    for typed in ["Mine", "MINE", "mine"] {
        let saved = save_as(&state, typed).await;
        let (_, list) = get_json(&state, "/api/preflop/saves").await;
        let mut listed = list.as_array().unwrap().iter();
        assert!(listed.any(|s| s["name"] == saved), "{saved}: {list}");
    }
    // a link keeps its own name
    #[cfg(unix)]
    {
        let dir = state.pf_games_dir();
        std::os::unix::fs::symlink(dir.join("Mine.gtop"), dir.join("link.gtop")).unwrap();
        post_json(&state, "/api/preflop/load", json!({"name": "link"})).await;
        assert_eq!(on_disk(&state).await.0, "link");
    }
}

/// A tournament game from before an update changed what its hands are worth:
/// an old solve without its accuracy, and no lock is to blame. Here nothing
/// really changed, so the next solve goes on from the play as it is.
#[tokio::test]
async fn a_save_with_older_values_is_an_old_solve() {
    let state = Arc::new(AppState::default());
    let game = json!({
        "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 5.0,
        "stacks": [5.0, 4.0, 6.0], "open_raises": [], "raise_mults": [], "max_raises": 1,
        "add_allin": true, "limp": false, "realization": "raw",
        "icm": {"payouts": [50.0, 30.0, 20.0]}
    });
    post_json(&state, "/api/preflop/spot", game).await;
    let solved = solve(&state).await;
    save_as(&state, "old").await;
    let marks = |st: &Value| {
        let keys = [
            "locks_moved",
            "old_values",
            "accuracy_iteration",
            "stop_reason",
        ];
        keys.map(|k| st[k].clone())
    };
    let open = async || {
        post_json(&state, "/api/preflop/load", json!({"name": "old"})).await;
        marks(&get_json(&state, "/api/preflop/status").await.1)
    };
    let done = json!([false, false, solved.iteration, "target_reached"]);
    assert_eq!(json!(open().await), done);

    let file = state.pf_games_dir().join("old.gtop");
    let bytes = std::fs::read(&file).unwrap();
    let text = br#","values":1"#;
    let at = (bytes.windows(text.len()).position(|w| w == text)).expect("no number");
    std::fs::write(&file, [&bytes[..at], &bytes[at + text.len()..]].concat()).unwrap();
    assert_eq!(json!(open().await), json!([true, true, null, ""]));

    let again = solve(&state).await;
    assert!(again.iteration > solved.iteration, "no new start");
    let now = get_json(&state, "/api/preflop/status").await.1;
    let solved_again = json!([false, false, again.iteration, "target_reached"]);
    assert_eq!(json!(marks(&now)), solved_again);
}
