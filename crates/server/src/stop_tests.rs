//! Postflop STOP: the exploitability shown for a stopped solve is measured on
//! the strategies it stops with, not carried over from an earlier check.
use super::*;

fn session() -> (Arc<AppState>, Arc<Mutex<Solver>>) {
    let config: SpotConfig = serde_json::from_str(r#"{
        "board":"QcJc9c3d2d", "range_oop":"AA,KK,QQ,JJ,AcKc,8h7h,7s6s", "range_ip":"QQ,TT,99,AdKd,KhTh,6d5d",
        "tree":{"starting_pot":100.0,"effective_stack":100.0,
            "oop":[{},{},{"bet":[{"PotPct":50.0},{"PotPct":100.0}]}],"ip":[{},{},{"bet":[{"PotPct":75.0}]}]}
    }"#).unwrap();
    let solver = Arc::new(Mutex::new(Solver::new(Arc::new(
        Spot::new(config).unwrap(),
    ))));
    let state = Arc::new(AppState::default());
    install_session(
        &state,
        Session {
            solver: solver.clone(),
            stop: Arc::new(AtomicBool::new(false)),
            worker: None,
            lock_gen: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        },
        StatusInfo {
            state: "ready".into(),
            ..Default::default()
        },
    );
    // installing replaced nothing that was running; a real solve start clears this too
    state.discard_solve.store(false, Ordering::Relaxed);
    (state, solver)
}

/// Start a solve that never ends by itself (no check ever comes due) and wait for some iterations.
async fn solve_until(state: &Arc<AppState>, iterations: u32) {
    let req = SolveRequest {
        max_iterations: 100_000_000,
        target_exploit_pct: 0.0,
        check_every: Some(100_000_000),
        algorithm: None,
        trust: None,
        sweep: None,
    };
    let _ = start_solve(State(state.clone()), Json(req)).await.unwrap();
    while lock_unpoisoned(&state.status).iteration < iterations {
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
}

/// SPEED is for the rounds of this solve, not for those a save brought along.
#[tokio::test]
async fn the_speed_leaves_out_the_rounds_of_the_solve_before() {
    let (state, solver) = session();
    lock_unpoisoned(&solver).iteration = 1_000_000;
    let req = SolveRequest {
        max_iterations: 10,
        target_exploit_pct: 0.0,
        check_every: Some(10),
        algorithm: None,
        trust: None,
        sweep: None,
    };
    let _ = start_solve(State(state.clone()), Json(req)).await.unwrap();
    while lock_unpoisoned(&state.status).state == "running" {
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    let st = lock_unpoisoned(&state.status).clone();
    assert_eq!((&st.state[..], st.iteration), ("done", 1_000_010));
    // (the clock of `elapsed_secs` starts a moment earlier)
    let rounds = st.iters_per_sec * st.elapsed_secs;
    assert!((9.9..100_000.0).contains(&rounds), "{rounds} rounds");
}

#[tokio::test]
async fn stop_measures_what_the_solve_leaves() {
    let (state, solver) = session();
    solve_until(&state, 20).await;
    assert!(
        lock_unpoisoned(&state.status).history.is_empty(),
        "no check has run"
    );
    let _ = stop_solve(State(state.clone())).await;
    let st = lock_unpoisoned(&state.status).clone();
    assert_eq!(st.state, "stopped", "{}", st.error);
    let s = lock_unpoisoned(&solver);
    assert!(s.iteration >= 20);
    assert_eq!(st.iteration, s.iteration);
    let last = st.history.last().expect("measured at the stop");
    assert_eq!(last.iteration, s.iteration);
    let e = s.exploitability();
    assert!(e > 0.0);
    // a graphics card measures in single precision
    let tolerance = if cfg!(feature = "card") {
        1e-3 * e.max(1.0)
    } else {
        1e-9
    };
    assert!(
        (st.exploit_chips - e).abs() < tolerance,
        "{} vs {e}",
        st.exploit_chips
    );
    assert!(
        (st.exploit_pct - st.exploit_chips / 100.0 * 100.0).abs() < 1e-9,
        "percent of the 100 pot"
    );
    assert!((last.exploit_pct - st.exploit_pct).abs() < 1e-12);
}

#[test]
fn no_last_measurement_when_it_would_be_wasted() {
    let (state, _) = session();
    assert!(!measure_at_stop(&state, 0), "nothing solved");
    assert!(measure_at_stop(&state, 37));
    // the number on show already belongs to this iteration
    lock_unpoisoned(&state.status)
        .history
        .push(HistoryPoint::now(37, 1.5));
    assert!(!measure_at_stop(&state, 37));
    assert!(measure_at_stop(&state, 41));
    // the session is being replaced: nobody will read it
    state.discard_solve.store(true, Ordering::Relaxed);
    assert!(!measure_at_stop(&state, 41));
}

#[tokio::test]
async fn replacing_the_session_marks_the_solve_as_discarded() {
    let (state, _) = session();
    solve_until(&state, 5).await;
    assert!(!state.discard_solve.load(Ordering::Relaxed));
    let st = state.clone();
    tokio::task::spawn_blocking(move || stop_current(&st, true))
        .await
        .unwrap();
    assert!(state.discard_solve.load(Ordering::Relaxed));
    assert!(lock_unpoisoned(&state.session).is_none());
}

/// SOLVE or a lock can wait for the solver, which SAVE has until its file is
/// written. If another spot is opened meanwhile, the request is refused and
/// leaves the new spot alone.
#[tokio::test]
async fn what_was_asked_of_a_spot_is_not_done_to_the_next_one() {
    type Reply = Result<Json<serde_json::Value>, ApiError>;
    type Asked = std::pin::Pin<Box<dyn std::future::Future<Output = Reply> + Send>>;
    fn json<T: serde::de::DeserializeOwned>(v: serde_json::Value) -> Json<T> {
        Json(serde_json::from_value(v).unwrap())
    }
    type Ask = fn(State<Arc<AppState>>) -> Asked;
    let asks: [(&str, Ask); 6] = [
        ("solve", |app| {
            Box::pin(start_solve(app, json(serde_json::json!({}))))
        }),
        ("lock", |app| {
            let lock = serde_json::json!({"path": [], "mode": {"kind": "freeze"}});
            Box::pin(lock_node(app, json(lock)))
        }),
        ("fit", |app| {
            let fit = serde_json::json!({"path": [], "freqs": [0.5, 0.25, 0.25]});
            Box::pin(start_fit(app, json(fit)))
        }),
        ("clear", |app| Box::pin(clear_locks(app))),
        ("undo", |app| Box::pin(lock_undo(app))),
        ("trust", |app| {
            Box::pin(set_trust(app, json(serde_json::json!({"trust": 0.5}))))
        }),
    ];
    for (what, ask) in asks {
        let (state, solver) = session();
        {
            let mut s = lock_unpoisoned(&solver);
            (0..3).for_each(|_| s.iterate());
            s.record_lock_edit(|s| {
                let freeze = solver::query::LockMode::Freeze;
                s.lock_node(&[], freeze, "x".into())?;
                Ok(((), "x".into()))
            })
            .unwrap();
        }
        let (written, saving) = std::sync::mpsc::channel::<()>();
        let (has_it, had) = std::sync::mpsc::channel();
        let its = solver.clone();
        let save = std::thread::spawn(move || {
            let _file = lock_unpoisoned(&its);
            has_it.send(()).unwrap();
            saving.recv().unwrap();
        });
        had.recv().unwrap();
        let asked = tokio::spawn(ask(State(state.clone())));
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(!asked.is_finished(), "{what} waits for the solver");

        let (other, _) = session();
        let next = lock_unpoisoned(&other.session).take().unwrap();
        let status = StatusInfo {
            state: "ready".into(),
            trust: Some(0.3),
            ..Default::default()
        };
        install_session(&state, next, status);
        written.send(()).unwrap();
        save.join().unwrap();

        let refused = asked.await.unwrap().map(|_| ()).unwrap_err();
        assert_eq!(refused, why::conflict(why::OTHER_SPOT), "{what}");
        let st = lock_unpoisoned(&state.status);
        assert_eq!((&st.state[..], st.trust), ("ready", Some(0.3)), "{what}");
        assert!(st.fits.is_empty() && st.without_locks.is_none(), "{what}");
        let open = lock_unpoisoned(&state.session);
        assert!(open.as_ref().unwrap().worker.is_none(), "{what}");
    }
}

/// A solve that is at its last accuracy check until `end` is told, and its stop flag.
fn last_check(
    state: &AppState,
    then: impl FnOnce() + Send + 'static,
) -> (std::sync::mpsc::Sender<()>, Arc<AtomicBool>) {
    let (end, ended) = std::sync::mpsc::channel::<()>();
    let mut open = lock_unpoisoned(&state.session);
    let session = open.as_mut().unwrap();
    session.stop.store(false, Ordering::Relaxed);
    session.worker = Some(std::thread::spawn(move || {
        ended.recv().unwrap();
        then();
    }));
    (end, session.stop.clone())
}

fn wait_for(stop: &AtomicBool) {
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// STOP waits for the solve to end, and so does what replaces the spot. Every
/// request takes the session for a moment on one of the few threads that
/// answer the page, so it has to be free all that time.
#[test]
fn the_session_is_free_while_a_solve_is_waited_for() {
    let (state, _) = session();
    for goes in [false, true] {
        let (end, stop) = last_check(&state, || ());
        std::thread::scope(|s| {
            let stopping = s.spawn(|| stop_current(&state, goes).is_some());
            wait_for(&stop);
            let free = (0..500).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(2));
                state.session.try_lock().is_ok()
            });
            let waits = !stopping.is_finished();
            end.send(()).unwrap();
            assert!(free, "the session is held until the solve has ended");
            assert!(waits, "the end of the solve was not waited for");
            assert_eq!(stopping.join().unwrap(), goes);
        });
    }
}

/// A new spot waits for the end of a solve that somebody else is stopping: it
/// still writes into the status they share.
#[test]
fn a_new_spot_waits_for_a_solve_that_is_being_stopped() {
    let (state, solver) = session();
    let its = state.clone();
    let (end, stop) = last_check(&state, move || {
        lock_unpoisoned(&its.status).state = "stopped".into();
    });
    let new = Session {
        solver,
        stop: Arc::new(AtomicBool::new(false)),
        worker: None,
        lock_gen: Arc::new(std::sync::atomic::AtomicU64::new(0)),
    };
    let ready = StatusInfo {
        state: "ready".into(),
        ..Default::default()
    };
    std::thread::scope(|s| {
        s.spawn(|| stop_current(&state, false));
        wait_for(&stop);
        let opening = s.spawn(|| install_session(&state, new, ready));
        std::thread::sleep(std::time::Duration::from_millis(100));
        let waits = !opening.is_finished();
        end.send(()).unwrap();
        assert!(
            waits,
            "the new spot moved in beside a solve that still runs"
        );
    });
    assert_eq!(lock_unpoisoned(&state.status).state, "ready");
}

/// Where nobody can bet there is nothing to gain, and rounding can read that
/// as a hair under zero: an accuracy of zero, not the -1 that says STOP.
#[test]
fn a_spot_without_bets_is_solved_not_stopped() {
    let config: SpotConfig = serde_json::from_str(
        r#"{
        "board":"Ks7d2c", "range_oop":"TT+,AQs+,AKo", "range_ip":"22+,A2s+,K5s+,QTs+,JTs,A8o+,KTo+",
        "tree":{"starting_pot":6.0,"effective_stack":97.0,"oop":[{},{},{}],"ip":[{},{},{}]}
    }"#,
    )
    .unwrap();
    let mut solver = Solver::new(Arc::new(Spot::new(config).unwrap()));
    assert!(
        solver.exploitability() < 0.0,
        "rounds to {}",
        solver.exploitability()
    );
    let stop = AtomicBool::new(false);
    let done = report_solve_cpu(&mut solver, 200, 0.3, &stop, &|_, _| {});
    assert_eq!(done, (20, 0.0, "cpu"));
    stop.store(true, Ordering::Relaxed);
    let (_, pct, _) = report_solve_cpu(&mut solver, 200, 0.3, &stop, &|_, _| {});
    assert_eq!(pct, -1.0);
}
