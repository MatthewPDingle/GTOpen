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
    if crate::storage_policy() == crate::StoragePolicy::Auto {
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
        if crate::storage_policy() == crate::StoragePolicy::Auto {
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

/// A river for three with a bet of half the pot, solved, with a model on each
/// of `models` (their seat and stats) and solved again.
async fn three_with_models(app: &Router, models: &[(usize, Value)]) -> Value {
    let spot = json!({
        "board":"Ks8s4d2c7h", "ranges":["AA,TT,KQs,76s","QQ,JJ,AJs,98s","KK,99,AQs,87s"],
        "starting_pot":30, "stacks":[75,60,90], "seats":["SB","BB","BTN"],
        "sizes":[{"bet":"","raise":""},{"bet":"","raise":""},{"bet":"50","raise":"3x"}]
    });
    ok(app, "/api/mw/spot", spot).await;
    let solve = json!({"engine":"cpu", "max_iterations":80});
    ok(app, "/api/mw/solve", solve.clone()).await;
    done(app, "/api/mw/status").await;
    for (player, stats) in models {
        let read = json!({"player":player,"stats":stats,"aggressor":0,"name":"A read"});
        let on = ok(app, "/api/mw/profile_locks", read).await;
        assert!(on["locked"].as_u64().unwrap() > 0, "{on}");
    }
    let root = ok(app, "/api/mw/node", json!({"path":[]})).await;
    let early = json!({"solve":root["solve"],"path":[],"menus":["33"]});
    let e = call(app, "/api/resize", early, StatusCode::BAD_REQUEST).await;
    assert!(e.as_str().unwrap().contains("Solve again"), "{e}");
    ok(app, "/api/mw/solve", solve).await;
    done(app, "/api/mw/status").await;
    ok(app, "/api/mw/node", json!({"path":[]})).await
}

fn folds() -> Value {
    json!({"cbet":[40,35,30],"fold_to_bet":[70,72,74],"raise_bet":9,"donk":12})
}

fn calls() -> Value {
    json!({"cbet":[45,41,33],"fold_to_bet":[18,16,14],"raise_bet":10,"donk":14,"stab":46})
}

/// One of three players has a model, or two have one each. The solve's own size
/// and every menu are solved without it, and then answered with it on.
#[tokio::test]
async fn three_player_models_are_put_on_each_menu_and_answered() {
    let _guard = mw::MW_TEST_LOCK.lock().await;
    let state = Arc::new(AppState::default());
    let app = routes().merge(mw::routes()).with_state(state.clone());
    let one = vec![(1, folds())];
    let two = vec![(1, folds()), (2, calls())];
    let mut earned = Vec::new();
    for models in [one, two] {
        let root = three_with_models(&app, &models).await;
        let on: Vec<usize> = models.iter().map(|m| m.0).collect();
        // SB bets, BB answers, and BTN when BB has folded
        let (bb, btn) = (json!([action(1)]), json!([action(1), action(0)]));
        let mut parent = Vec::new();
        for path in [&bb, &btn] {
            parent.push(ok(&app, "/api/mw/node", json!({"path":path})).await);
        }
        assert_eq!(parent[0]["locked"], true);
        assert_eq!(parent[1]["locked"], on.contains(&2));

        // (the last one is a new size, so that its answer is what was done last)
        let ask = json!({"solve":root["solve"],"path":[],"menus":["50","33","125"]});
        let started = ok(&app, "/api/resize", ask).await;
        assert_eq!(started["model"], true);
        assert_eq!(started["player"], 0);
        let st = done(&app, "/api/resize").await;
        assert_eq!(st["model"], true);
        assert_eq!(st["own_again"], false);
        assert_eq!(st["answering"], true, "the answer to the model was solved");
        let rows = st["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        for r in rows {
            let gap = r["gap"].as_f64().unwrap() / st["pot"].as_f64().unwrap() * 100.0;
            assert!(gap <= TARGET + 1e-6, "{r}");
            assert!(r["ev"].as_f64().unwrap().is_finite() && r["kept"] == true);
        }
        // a size is level with itself, which the loaded solve could not promise
        for what in ["ev", "gap"] {
            assert_eq!(rows[0][what], st[what]);
        }
        assert_eq!(rows[0]["freqs"], st["own"]["freqs"]);
        assert_eq!(rows[0]["actions"], st["own"]["actions"]);
        println!("models on {on:?}: {rows:#?}");
        earned.push(rows[2]["ev"].as_f64().unwrap());

        // what BB is told goes by the size of the bet
        let mut told = Vec::new();
        for row in 0..rows.len() {
            for (path, seat) in [(&bb, 1), (&btn, 2)] {
                let show = json!({"id":st["id"],"row":row,"path":path});
                let v = ok(&app, "/api/resize/node", show).await;
                assert_eq!(v["player"], seat);
                assert_eq!(v["locked"], on.contains(&seat), "row {row}, player {seat}");
            }
            let job = lock_unpoisoned(&state.resize.job);
            let Game::Three(r) = job.kept[row].as_deref().unwrap() else {
                unreachable!()
            };
            assert!(!r.preparing_model());
            let held = r.solver.profile_lock_counts();
            for (p, held) in held.into_iter().enumerate() {
                assert_eq!(held > 0, on.contains(&p), "row {row}, player {p}");
            }
            let to = [PathStep::Action { index: 1 }];
            let at = solver::multiway::query::walk(&r.solver, &to).unwrap().0;
            told.push(r.solver.lock_labels[&at].clone());
            if crate::storage_policy() == crate::StoragePolicy::Auto {
                assert_eq!(r.solver.storage, Storage::F32);
            }
        }
        println!("{told:?}");
        assert!(told
            .iter()
            .all(|l| l.starts_with("profile: BB river fold ")));
        assert!(told[0] != told[1] && told[1] != told[2] && told[0] != told[2]);

        // the open solve is as it was, and an edit of it ends all this
        for (path, was) in [&bb, &btn].into_iter().zip(&parent) {
            assert_eq!(&ok(&app, "/api/mw/node", json!({"path":path})).await, was);
        }
        assert_eq!(ok(&app, "/api/mw/node", json!({"path":[]})).await, root);
        assert!(state.resize.held_mb() > 0.0);
        ok(&app, "/api/mw/locks/undo", json!({})).await;
        assert_eq!(state.resize.held_mb(), 0.0);
        assert_eq!(ok(&app, "/api/resize", Value::Null).await["id"], 0);
    }
    // a big bet earns more with a caller behind
    assert!(earned[1] > earned[0], "{earned:?}");
    mw::drop_session();
}

/// A model of who has folded is no reason to solve everything twice, and one
/// with less memory than it wants is learned in 16 bits, as heads-up.
#[tokio::test]
async fn three_player_models_cost_what_they_are_used_for() {
    let _guard = mw::MW_TEST_LOCK.lock().await;
    let state = Arc::new(AppState::default());
    let app = routes().merge(mw::routes()).with_state(state.clone());
    let root = three_with_models(&app, &[(1, folds())]).await;
    let source = || mw::resize_source(&state).unwrap().0;
    let sizes = parse_sizes("33 125").unwrap();
    let entries = |spot: &solver::multiway::MwSpot| spot.tree.data_size.iter().sum::<u64>();
    let [with, without] = [vec![], vec![1, 0]].map(|path| {
        let path: Vec<_> = path
            .iter()
            .map(|&index| PathStep::Action { index })
            .collect();
        Arc::new(mw::handler_lock(&source()).branch_at(&path).unwrap())
    });
    assert!(with.has_model() && !without.has_model());
    let spot = with.spot(Some(&sizes), None).unwrap();
    let need = |storage| (with.solve_bytes(&spot, storage) + spot.tree.bytes()) as f64 / 1e6;
    let (tight, wide) = (need(Storage::Compressed), need(Storage::F32));
    let decision = Decision::Three(with.clone());
    assert_eq!(decision.about(), (0, 30.0, true));
    let built = |room: f64| build(&decision, Some(&sizes), room);
    if crate::storage_policy() == crate::StoragePolicy::Auto {
        for (room, storage) in [
            (tight, Storage::Compressed),
            (wide - 1e-6, Storage::Compressed),
            (wide, Storage::F32),
        ] {
            let menu = built(room).unwrap();
            assert!(menu.mb <= room);
            let Game::Three(mut r) = (menu.start)() else {
                unreachable!()
            };
            assert_eq!(r.solver.storage, storage);
            // it can be read in either
            assert!(r.preparing_model());
            for _ in 0..20 {
                r.solver.iterate();
            }
            assert!(r.apply_model().unwrap() && !r.preparing_model());
        }
        assert!(built(tight / 2.0).err().unwrap().contains("more memory"));
    }
    // both passes count for what may start by itself
    assert_eq!(built(1e4).unwrap().work, entries(&spot) * 3 * 2);
    let spot = without.spot(None, None).unwrap();
    let decision = Decision::Three(without);
    let built = build(&decision, None, 1e4).unwrap();
    assert_eq!(built.work, entries(&spot) * 3);

    let line = json!([action(1), action(0)]);
    let ask = json!({"solve":root["solve"],"path":line,"menus":["3x"]});
    let started = ok(&app, "/api/resize", ask).await;
    let st = done(&app, "/api/resize").await;
    assert_eq!(st["model"], false);
    assert_eq!(st["answering"], false);
    // so the menus are held against the loaded solve
    assert_eq!(st["ev"], started["ev"]);
    assert_eq!(st["own"], started["own"]);
    assert_eq!(st["rows"].as_array().unwrap().len(), 1);
    mw::drop_session();
}

/// On a turn that is big enough for it, the GPU of a Mac solves the sizes that
/// somebody asked for and the processor those the page starts by itself, to the
/// same answer.
#[cfg(all(feature = "metal", target_os = "macos", not(feature = "card")))]
#[tokio::test]
async fn a_macs_gpu_solves_what_somebody_asked_for() {
    use crate::card_lock_tests as spot;
    let state = Arc::new(AppState::default());
    let app = routes()
        .route("/api/node", post(crate::get_node))
        .with_state(state.clone());
    let mut turn = spot::request("KsQs2d7h");
    for street in turn.oop.iter_mut().chain(&mut turn.ip) {
        street.bet = "33 75".into();
    }
    turn.max_raises = 3;
    let _ = crate::build_spot(State(state.clone()), Json(turn))
        .await
        .unwrap();
    spot::start(&state, 0.1, 2000).await;
    spot::end(&state).await;
    // nothing starts by itself beside a three-player solve (building the spot takes this too)
    let _guard = mw::MW_TEST_LOCK.lock().await;
    for path in [json!([]), json!([action(0)])] {
        let node = ok(&app, "/api/node", json!({"path":path})).await;
        let menus = ["33 75", "50 125"];
        let mut answers = Vec::new();
        for by_itself in [true, false] {
            let ask =
                json!({"solve":node["solve"],"path":path,"menus":menus,"by_itself":by_itself});
            ok(&app, "/api/resize", ask).await;
            let st = done(&app, "/api/resize").await;
            let pot = st["pot"].as_f64().unwrap();
            let rows = st["rows"].as_array().unwrap();
            assert_eq!(rows.len(), menus.len());
            for r in rows {
                assert_eq!(r["gpu"], !by_itself, "{r}");
                let [ev, gap] = ["ev", "gap"].map(|k| r[k].as_f64().unwrap() / pot * 100.0);
                assert!(gap <= TARGET + 0.01, "{r}");
                answers.push((ev, gap));
            }
        }
        println!("{path}: EV and gap in % of the pot: {answers:.3?}");
        let (cpu, gpu) = answers.split_at(menus.len());
        for (a, b) in cpu.iter().zip(gpu) {
            assert!((a.0 - b.0).abs() <= a.1 + b.1, "{a:?} {b:?}");
        }
    }
    // a solve that was stopped and still holds its memory is waited for
    let held = crate::card::take(&Arc::new(AtomicBool::new(true)), || {});
    let node = ok(&app, "/api/node", json!({"path":[]})).await;
    let ask = json!({"solve":node["solve"],"path":[],"menus":["60"]});
    ok(&app, "/api/resize", ask).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let st = ok(&app, "/api/resize", Value::Null).await;
    assert!(st["running"] == true && st["exploit_pct"].is_null(), "{st}");
    drop(held);
    assert_eq!(done(&app, "/api/resize").await["rows"][0]["gpu"], true);
}
