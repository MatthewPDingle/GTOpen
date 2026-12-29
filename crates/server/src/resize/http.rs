//! Exercise the routes used by Browse, including the state sent with a
//! three-player node, the comparison itself and SHOW.
use super::*;
use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
};
use serde_json::{json, Value};
use tower::ServiceExt;

async fn call(app: &Router, path: &str, body: Value, expected: StatusCode) -> Value {
    let request = if body == Value::Null {
        Request::get(path).body(Body::empty())
    } else {
        Request::post(path)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
    };
    let reply = app.clone().oneshot(request.unwrap()).await.unwrap();
    let code = reply.status();
    let data = to_bytes(reply.into_body(), usize::MAX).await.unwrap();
    assert_eq!(code, expected, "{path}: {}", String::from_utf8_lossy(&data));
    serde_json::from_slice(&data).unwrap_or_else(|_| json!(String::from_utf8_lossy(&data)))
}

async fn ok(app: &Router, path: &str, body: Value) -> Value {
    call(app, path, body, StatusCode::OK).await
}

async fn done(app: &Router, path: &str) -> Value {
    let start = Instant::now();
    loop {
        let v = ok(app, path, Value::Null).await;
        if v["state"] != "running" && v["running"] != true {
            assert_eq!(v["error"], "", "{v}");
            return v;
        }
        assert!(start.elapsed().as_secs() < 60, "{v}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn action(i: usize) -> Value {
    json!({"type":"action","index":i})
}

#[tokio::test]
async fn compare_three_show_follow_a_lock_and_forget_after_edits() {
    let _guard = mw::MW_TEST_LOCK.lock().await;
    let state = Arc::new(AppState::default());
    let app = routes().merge(mw::routes()).with_state(state.clone());
    let spot = json!({
        "board":"Ks8s4d2c7h", "ranges":["AA,TT,KQs,76s","QQ,JJ,AJs,98s","KK,99,AQs,87s"],
        "starting_pot":30, "stacks":[75,60,90], "seats":["SB","BB","BTN"],
        "sizes":[{"bet":"","raise":""},{"bet":"","raise":""},{"bet":"50","raise":"3x"}]
    });
    ok(&app, "/api/mw/spot", spot.clone()).await;
    let solve = json!({"engine":"cpu", "max_iterations":4});
    ok(&app, "/api/mw/solve", solve.clone()).await;
    done(&app, "/api/mw/status").await;
    let line = json!([action(0), action(0)]);
    let parent = ok(&app, "/api/mw/node", json!({"path":line})).await;
    assert_eq!(parent["player"], 2);
    assert!(parent["solve"].as_str().unwrap().starts_with("3-"));
    let req = json!({"solve":parent["solve"],"path":line,"menus":["33","75","33 75"]});
    let started = ok(&app, "/api/resize", req.clone()).await;
    assert_eq!(started["state"], parent["state"]);
    let st = done(&app, "/api/resize").await;
    assert_eq!(st["rows"].as_array().unwrap().len(), 3);
    assert_eq!(st["player"], 2);
    assert_eq!(st["rows"][0]["gpu"], false);
    assert_eq!(st["rows"][2]["freqs"].as_array().unwrap().len(), 2);
    let show = json!({"id":st["id"],"row":2,"path":line});
    let shown = ok(&app, "/api/resize/node", show.clone()).await;
    assert_eq!(shown["players"].as_array().unwrap().len(), 3);
    assert_eq!(shown["actions"][2]["amount"], 22.5);
    assert_eq!(shown["history"].as_array().unwrap().len(), 3);
    let path = json!([action(0), action(0), action(1), action(0)]);
    let after = ok(
        &app,
        "/api/resize/node",
        json!({"id":st["id"],"row":2,"path":path}),
    )
    .await;
    assert_eq!(after["live"], json!([false, true, true]));
    assert_eq!(after["history"].as_array().unwrap().len(), 5);
    assert_eq!(ok(&app, "/api/mw/node", json!({"path":line})).await, parent);
    assert!(state.resize.held_mb() > 0.0);

    let lock = json!({"path":[action(1)],"mode":{"kind":"freeze"}});
    ok(&app, "/api/mw/lock", lock).await;
    assert_eq!(state.resize.held_mb(), 0.0);
    assert_eq!(ok(&app, "/api/resize", Value::Null).await["id"], 0);
    call(&app, "/api/resize/node", show, StatusCode::CONFLICT).await;
    let root = ok(&app, "/api/mw/node", json!({"path":[]})).await;
    assert_eq!(root["solve"], parent["solve"]);
    assert_ne!(root["state"], parent["state"]);
    let ask = |menu: &str| json!({"solve":parent["solve"],"path":[],"menus":[menu]});
    let e = call(&app, "/api/resize", ask("50"), StatusCode::BAD_REQUEST).await;
    assert!(e.as_str().unwrap().contains("Solve again"));
    ok(&app, "/api/mw/solve", solve.clone()).await;
    done(&app, "/api/mw/status").await;
    let e = call(&app, "/api/resize", ask("33"), StatusCode::BAD_REQUEST).await;
    assert!(e.as_str().unwrap().contains("missing"));
    let one = ok(&app, "/api/resize", ask("25 50")).await;
    done(&app, "/api/resize").await;
    let locked = ok(
        &app,
        "/api/resize/node",
        json!({"id":one["id"],"row":0,"path":[action(2)]}),
    )
    .await;
    assert_eq!(locked["locked"], true);
    ok(&app, "/api/mw/solve", solve).await;
    assert_eq!(state.resize.held_mb(), 0.0);
    done(&app, "/api/mw/status").await;
    ok(&app, "/api/mw/spot", spot).await;
    call(&app, "/api/resize", req, StatusCode::CONFLICT).await;
    mw::drop_session();
}

#[tokio::test]
async fn a_model_is_reapplied_to_each_menu_and_the_parent_is_read_only() {
    let (state, solver) = tests::session(100);
    let app = routes()
        .route("/api/profile_locks", post(crate::profile_locks))
        .route("/api/trust", post(crate::set_trust))
        .route("/api/lock", post(crate::lock_node))
        .route("/api/node", post(crate::get_node))
        .with_state(state.clone());
    let read = json!({"player":1,"name":"Nit","aggressor":0,
        "stats":{"cbet":[75,60,45],"fold_to_bet":[65,60,50],"raise_bet":12,"donk":15}});
    ok(&app, "/api/profile_locks", read).await;
    ok(
        &app,
        "/api/lock",
        json!({"path":[action(1)],"mode":{"kind":"freeze"},"label":"manual"}),
    )
    .await;
    {
        let mut s = browse_lock(&solver);
        s.set_trust(Some(0.65)).unwrap();
        for _ in 0..30 {
            s.iterate();
        }
    }
    let root = ok(&app, "/api/node", json!({"path":[]})).await;
    let req = |menus: Value| json!({"path":[],"solve":root["solve"],"menus":menus});
    if crate::batch_storage_policy() == crate::StoragePolicy::Auto {
        let b = Arc::new(browse_lock(&solver).branch_at(&[]).unwrap());
        let sizes = parse_sizes("25 50").unwrap();
        let spot = b.spot(Some(&sizes), None).unwrap();
        let room = (b.solve_bytes(&spot, Storage::Compressed) + spot.tree_bytes()) as f64 / 1e6;
        let decision = Decision::Two(b);
        let tight = build(&decision, Some(&sizes), room).unwrap();
        let Game::Two(r) = (tight.start)() else {
            unreachable!()
        };
        assert_eq!(r.solver.storage, Storage::Compressed);
        assert!(build(&decision, Some(&sizes), room / 2.).is_err());
    }
    // Validate all menus up front. The missing lock is in the second.
    let bad = call(
        &app,
        "/api/resize",
        req(json!(["25 50", "100"])),
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert!(bad.as_str().unwrap().contains("Bet 10 (50%), missing"));
    ok(&app, "/api/resize", req(json!(["25 50", "50 100"]))).await;
    let st = done(&app, "/api/resize").await;
    assert_eq!(st["model"], true);
    assert_eq!(st["rows"].as_array().unwrap().len(), 2);
    for (row, slot, target) in [
        (0, 1, "fold 33% / raise 16%"),
        (1, 2, "fold 67% / raise 8%"),
    ] {
        let shown = ok(
            &app,
            "/api/resize/node",
            json!({"id":st["id"],"row":row,"path":[action(slot)]}),
        )
        .await;
        assert_eq!(shown["locked"], true);
        let job = lock_unpoisoned(&state.resize.job);
        let Game::Two(r) = job.kept[row].as_deref().unwrap() else {
            unreachable!()
        };
        let label = |index| {
            let at = r.solver.walk_path(&[PathStep::Action { index }]).unwrap();
            &r.solver.lock_labels[&at.node_idx]
        };
        assert!(label(slot).ends_with(target), "{}", label(slot));
        assert_eq!(label(3 - slot), "manual");
        assert_eq!(r.solver.trust(), Some(0.65));
        if crate::batch_storage_policy() == crate::StoragePolicy::Auto {
            assert_eq!(r.solver.storage, Storage::F32);
        }
    }
    assert_eq!(ok(&app, "/api/node", json!({"path":[]})).await, root);
    let stop = lock_unpoisoned(&state.resize.job).stop.clone();
    assert!(state.resize.held_mb() > 0.0);
    // An edit finishing for an older session cannot cancel this one.
    crate::note_lock_edit(&state, &Arc::new(AtomicU64::default()));
    assert!(!stop.load(Ordering::Relaxed));
    ok(&app, "/api/trust", json!({"trust":0.7})).await;
    assert!(stop.load(Ordering::Relaxed));
    assert_eq!(state.resize.held_mb(), 0.0);
    assert_eq!(ok(&app, "/api/resize", Value::Null).await["id"], 0);
}

/// A model takes its play from the solve it is put on, and the loaded one came
/// to other play than a new one. So the solve's own size is solved here too: the
/// same size is never better or worse than itself.
#[tokio::test]
async fn with_a_model_the_solves_own_size_is_level_with_itself() {
    let (state, solver) = tests::session(100);
    let app = routes()
        .route("/api/profile_locks", post(crate::profile_locks))
        .route("/api/node", post(crate::get_node))
        .with_state(state.clone());
    let read = json!({"player":1,"name":"Nit","aggressor":0,
        "stats":{"cbet":[75,60,45],"fold_to_bet":[65,60,50],"raise_bet":12,"donk":15}});
    ok(&app, "/api/profile_locks", read).await;
    for _ in 0..30 {
        browse_lock(&solver).iterate();
    }
    let root = ok(&app, "/api/node", json!({"path":[]})).await;
    let own = json!({"path":[],"solve":root["solve"],"menus":["25","50"]});
    ok(&app, "/api/resize", own).await;
    let st = done(&app, "/api/resize").await;
    assert_eq!(st["own_again"], false);
    assert_eq!(st["rows"].as_array().unwrap().len(), 2);
    let own = &st["rows"][1];
    assert_eq!(own["actions"], st["own"]["actions"]);
    assert_eq!(own["freqs"], st["own"]["freqs"]);
    assert_eq!((&own["ev"], &own["gap"]), (&st["ev"], &st["gap"]));
    assert_ne!(st["rows"][0]["ev"], st["ev"]);
}
