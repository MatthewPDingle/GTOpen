//! Browse while a solve runs: a node is answered between rounds, the status
//! says how accurate it is, looking changes nothing in the solve, and a lock
//! that is set meanwhile gets into its answer.
use super::*;
use solver::query::LockMode;

fn spot() -> SpotRequest {
    let sizes = |bet: &str| SizesRequest {
        bet: bet.into(),
        raise: "60".into(),
        donk: String::new(),
    };
    SpotRequest {
        // spades and diamonds are alike here: a look fills the twin branches
        board: "Kh9h5h2c".into(),
        range_oop: "AA,KK,99,55,AK,KQ,KJs,QJs,JTs,T9s,T8s,76s,A5s,A4s,65s".into(),
        range_ip: "AK,KQ,KJ,KTs,QQ,JJ,TT,A9s,98s,55,22,QJs,JTs,87s,A5s".into(),
        starting_pot: 100.0,
        effective_stack: 400.0,
        rake_pct: 0.0,
        rake_cap: 0.0,
        allin_threshold: 67.0,
        add_allin: false,
        max_raises: 3,
        oop: vec![sizes(""), sizes("75"), sizes("75")],
        ip: vec![sizes(""), sizes("50"), sizes("75")],
        icm: None,
        side_gains: None,
        seven_deuce: None,
        positions: None,
    }
}

fn request(target: f64) -> SolveRequest {
    SolveRequest {
        max_iterations: 5000,
        target_exploit_pct: target,
        check_every: None,
        algorithm: None,
        trust: None,
        sweep: None,
    }
}

/// The river after two checks, where OOP acts again.
fn river(card: &str) -> Vec<PathStep> {
    let check = PathStep::Action { index: 0 };
    vec![check.clone(), check, PathStep::Card { card: card.into() }]
}

/// Solve the spot to 0.2%, looking at three nodes all the while or not at all:
/// the status and every number of the nodes at the end, and the statuses seen
/// while it ran. With `lock` it is a RE-SOLVE after two locks.
async fn solved(look: bool, lock: bool) -> (StatusInfo, Vec<String>, Vec<StatusInfo>) {
    let state = Arc::new(AppState::default());
    let _ = build_spot(State(state.clone()), Json(spot()))
        .await
        .unwrap();
    let status = || lock_unpoisoned(&state.status).clone();
    let pause = || tokio::time::sleep(std::time::Duration::from_millis(1));
    if lock {
        let _ = start_solve(State(state.clone()), Json(request(2.0)))
            .await
            .unwrap();
        while status().state == "running" {
            pause().await;
        }
        assert!(status().shown_pct.is_some());
        for path in [vec![], river("3s")] {
            let req = LockRequest {
                path,
                mode: LockMode::Range {
                    freqs: vec![0.25, 0.75],
                },
                label: String::new(),
                lock_path: false,
                lock_path_own: false,
            };
            let _ = lock_node(State(state.clone()), Json(req)).await.unwrap();
        }
        assert_eq!(status().shown_pct, None, "it was that of another game");
    }
    let paths = [
        vec![],
        vec![PathStep::Action { index: 0 }, PathStep::Action { index: 1 }],
        river("3d"),
    ];
    let node = |path: &Vec<PathStep>| {
        let (state, path) = (state.clone(), path.clone());
        async move {
            let view = get_node(
                State(state),
                Json(super::NodeViewRequest {
                    path,
                    also_without_locks: Also::No,
                }),
            )
            .await
            .unwrap()
            .0;
            serde_json::to_string(&view).unwrap()
        }
    };
    let _ = start_solve(State(state.clone()), Json(request(0.2)))
        .await
        .unwrap();
    let mut seen = Vec::new();
    let st = loop {
        if look {
            for path in &paths {
                node(path).await;
            }
        }
        let st = status();
        if st.state != "running" {
            break st;
        }
        seen.push(st);
        pause().await;
    };
    assert_eq!(st.state, "done", "{}", st.error);
    let mut nodes = Vec::new();
    for path in &paths {
        nodes.push(node(path).await);
    }
    (st, nodes, seen)
}

#[tokio::test]
async fn looking_at_a_running_solve_changes_nothing_in_it() {
    for lock in [false, true] {
        let (alone, untouched, _) = solved(false, lock).await;
        let (watched, nodes, seen) = solved(true, lock).await;
        assert_eq!(nodes[0].contains(r#""locked":true"#), lock);
        assert_eq!(watched.iteration, alone.iteration);
        assert_eq!(watched.exploit_pct, alone.exploit_pct);
        assert!(nodes == untouched, "the same solve to the last digit");
        // the looks were answered while it ran, not when it was over (a card is
        // done after a few of them, and copies its strategies off now and then)
        let few = if cfg!(feature = "card") { 1 } else { 3 };
        assert!(seen.len() > few, "{} looks", seen.len());
        if cfg!(feature = "card") {
            continue;
        }
        for st in &seen {
            assert_eq!(st.shown_pct, st.history.last().map(|h| h.exploit_pct));
        }
        assert!(seen.iter().any(|st| st.shown_pct.is_some()));
        assert_eq!(watched.shown_pct, Some(watched.exploit_pct));
    }
}

#[tokio::test]
async fn a_new_solve_does_not_show_the_last_ones_accuracy() {
    let state = Arc::new(AppState::default());
    let _ = build_spot(State(state.clone()), Json(spot()))
        .await
        .unwrap();
    {
        let mut st = lock_unpoisoned(&state.status);
        (st.exploit_pct, st.shown_pct) = (0.1, Some(0.1));
    }
    let req = SolveRequest {
        max_iterations: 100_000,
        check_every: Some(100_000),
        ..request(0.0)
    };
    let _ = start_solve(State(state.clone()), Json(req)).await.unwrap();
    assert_eq!(lock_unpoisoned(&state.status).shown_pct, None);
    let _ = stop_solve(State(state.clone())).await;
    let st = lock_unpoisoned(&state.status).clone();
    // STOP measures what it leaves (nothing, when it came before a round)
    assert_eq!(st.shown_pct, st.history.last().map(|h| h.exploit_pct));
}

/// SOLVE once more for a finer answer: until something newer is measured,
/// Browse reads the answer that is there, and the status says how good it is.
#[tokio::test]
async fn a_solve_that_goes_on_shows_the_accuracy_it_goes_on_from() {
    let state = Arc::new(AppState::default());
    let _ = build_spot(State(state.clone()), Json(spot()))
        .await
        .unwrap();
    let status = || lock_unpoisoned(&state.status).clone();
    // nothing is measured in this one until STOP
    let unmeasured = || SolveRequest {
        max_iterations: 100_000,
        check_every: Some(100_000),
        ..request(0.0)
    };
    let _ = start_solve(State(state.clone()), Json(request(5.0)))
        .await
        .unwrap();
    while status().state == "running" {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let first = status();
    assert!(first.exploit_pct > 0.0 && first.shown_pct == Some(first.exploit_pct));
    let _ = start_solve(State(state.clone()), Json(unmeasured()))
        .await
        .unwrap();
    assert_eq!(status().shown_pct, Some(first.exploit_pct));
    assert!(status().history.is_empty());
    let _ = stop_solve(State(state.clone())).await;

    // with a lock it is another game, and the old figure says nothing of it
    {
        let session = lock_unpoisoned(&state.session);
        let mut s = lock_unpoisoned(&session.as_ref().unwrap().solver);
        let mode = LockMode::Range {
            freqs: vec![1.0, 0.0],
        };
        let path = [PathStep::Action { index: 0 }];
        s.lock_node(&path, mode, "x".into()).unwrap();
    }
    let _ = start_solve(State(state.clone()), Json(unmeasured()))
        .await
        .unwrap();
    assert_eq!(status().shown_pct, None);
    let _ = stop_solve(State(state.clone())).await;
}

/// Browse gets in between a round and the accuracy check after it, too. A lock
/// that comes there while the last check is made is not left out: the solve
/// goes on until its answer has it.
#[tokio::test]
async fn a_lock_set_during_the_last_check_is_in_the_answer() {
    let state = Arc::new(AppState::default());
    let _ = build_spot(State(state.clone()), Json(spot()))
        .await
        .unwrap();
    let spot = {
        let session = lock_unpoisoned(&state.session);
        let solver = lock_unpoisoned(&session.as_ref().unwrap().solver);
        solver.spot.clone()
    };
    let req = SolveRequest {
        max_iterations: 1,
        ..request(0.0)
    };
    for _ in 0..500 {
        let solver = Arc::new(Mutex::new(Solver::new(spot.clone())));
        lock_unpoisoned(&state.status).state = "running".into();
        let in_time = std::thread::scope(|threads| {
            threads.spawn(|| cpu_solve_loop(&solver, &AtomicBool::new(false), &state, &req, 0));
            loop {
                let Ok(mut s) = solver.try_lock() else {
                    std::hint::spin_loop();
                    continue;
                };
                if s.iteration > 0 {
                    let mode = LockMode::Range {
                        freqs: vec![1.0, 0.0],
                    };
                    s.lock_node(&[], mode, "x".into()).unwrap();
                    break lock_unpoisoned(&state.status).state == "running";
                }
            }
        });
        if in_time {
            let s = lock_unpoisoned(&solver);
            assert!(!s.locks_moved() && s.iteration > 1);
            return;
        }
    }
    panic!("the lock always came after the end");
}
