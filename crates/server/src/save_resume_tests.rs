//! In-process save/resume checks: no listener, server process, or GPU.
use super::*;

// Keep the RAM-cap override private to a child test process rather than
// mutating the environment under concurrently running server tests.
#[test]
fn loaded_pcfr_checks_ram_cap_without_algorithm_override() {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "save_resume_tests::loaded_pcfr_cap_child",
            "--ignored",
            "--nocapture",
        ])
        .env("GTO_PCFR_CAP_CHILD", "1")
        .env("SOLVER_MEM_MB", "0.000001")
        .env("SOLVER_GPU", "0")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}\n{}",
        stdout,
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains("test result: ok. 1 passed;"),
        "the isolated child must execute exactly one regression: {stdout}"
    );
}

#[tokio::test]
#[ignore = "invoked by loaded_pcfr_checks_ram_cap_without_algorithm_override"]
async fn loaded_pcfr_cap_child() {
    if std::env::var("GTO_PCFR_CAP_CHILD").as_deref() != Ok("1") {
        return;
    }
    let config: SpotConfig = serde_json::from_str(
        r#"{
        "board":"QcJc9c3d2d", "range_oop":"AcKc,8h7h", "range_ip":"QdQh",
        "tree":{"starting_pot":100.0,"effective_stack":100.0,
            "oop":[{},{},{"bet":[{"PotPct":100.0}]}],"ip":[{},{},{}]}
    }"#,
    )
    .unwrap();
    let mut saved = Solver::new(Arc::new(Spot::new(config).unwrap()));
    saved.algo = Algorithm::PcfrPlus;
    saved.iterate();
    let path = std::env::temp_dir().join(format!("gtopen-pcfr-cap-{}.gto", std::process::id()));
    saved.save(path.to_str().unwrap()).unwrap();
    let loaded = Solver::load(path.to_str().unwrap()).unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(loaded.algo, Algorithm::PcfrPlus);
    assert!(!loaded.has_preds());
    let solver = Arc::new(Mutex::new(loaded));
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
            state: "done".into(),
            ..Default::default()
        },
    );

    for algorithm in [None, Some("pcfr+".to_string())] {
        // Invalid trust is a sentinel: even a regressed cap check must fail
        // before it can launch a worker or allocate prediction arenas.
        let req = SolveRequest {
            max_iterations: 1,
            target_exploit_pct: 0.0,
            check_every: Some(1),
            algorithm,
            trust: Some(-1.0),
            sweep: None,
        };
        let err = start_solve(State(state.clone()), Json(req))
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert!(
            err.1.contains("prediction arenas"),
            "RAM gate was bypassed: {}",
            err.1
        );
        let current = lock_unpoisoned(&solver);
        assert_eq!(current.iteration, 1);
        assert_eq!(current.algo, Algorithm::PcfrPlus);
        assert!(!current.has_preds());
        assert!(lock_unpoisoned(&state.session)
            .as_ref()
            .unwrap()
            .worker
            .is_none());
        assert_eq!(lock_unpoisoned(&state.status).state, "done");
    }

    // An explicit switch away must not be charged for predictions it will
    // not allocate. The invalid-trust sentinel still prevents worker launch.
    let req = SolveRequest {
        max_iterations: 1,
        target_exploit_pct: 0.0,
        check_every: Some(1),
        algorithm: Some("dcfr".into()),
        trust: Some(-1.0),
        sweep: None,
    };
    let err = start_solve(State(state.clone()), Json(req))
        .await
        .unwrap_err();
    assert!(err.1.contains("trust must be between"), "{}", err.1);
    // a refused request changes nothing, the algorithm included
    assert_eq!(lock_unpoisoned(&solver).algo, Algorithm::PcfrPlus);
    assert!(!lock_unpoisoned(&solver).has_preds());
}

fn assert_bad_save_rejected_before_load(
    tag: &str,
    prefix: &str,
    edit: impl Fn(&mut serde_json::Value),
) {
    let config: SpotConfig = serde_json::from_str(
        r#"{
        "board":"QcJc9c3d2d", "range_oop":"AcKc,8h7h", "range_ip":"QdQh",
        "tree":{"starting_pot":100.0,"effective_stack":100.0,
            "oop":[{},{},{"bet":[{"PotPct":100.0}]}],"ip":[{},{},{}]}
    }"#,
    )
    .unwrap();
    let mut solver = Solver::new(Arc::new(Spot::new(config).unwrap()));
    for small in [false, true] {
        let path = std::env::temp_dir().join(format!(
            "gtopen-header-{tag}-{small}-{}.gto",
            std::process::id()
        ));
        if small {
            solver.save_small(path.to_str().unwrap(), None).unwrap();
        } else {
            solver.save(path.to_str().unwrap()).unwrap();
        }
        let bytes = std::fs::read(&path).unwrap();
        let end = 10 + bytes[10..].iter().position(|&b| b == b'\n').unwrap();
        let mut header: serde_json::Value = serde_json::from_slice(&bytes[10..end]).unwrap();
        edit(&mut header);
        let mut bad = bytes[..10].to_vec();
        bad.extend_from_slice(serde_json::to_string(&header).unwrap().as_bytes());
        bad.extend_from_slice(&bytes[end..]);
        std::fs::write(&path, bad).unwrap();
        let load = Solver::load(path.to_str().unwrap());
        let peek = peek_save(path.to_str().unwrap(), 1000.0, Storage::F32);
        std::fs::remove_file(path).unwrap();
        assert!(matches!(load, Err(ref e) if e.starts_with(prefix)));
        assert!(
            matches!(peek, Err(ref e) if e.starts_with(prefix)),
            "preflight must reject {tag} before the live session can be discarded"
        );
    }
}

fn assert_bad_header_rejected_before_load(tag: &str, edit: impl Fn(&mut serde_json::Value)) {
    assert_bad_save_rejected_before_load(tag, "bad header:", edit);
}

#[test]
fn peek_rejects_missing_iteration() {
    assert_bad_header_rejected_before_load("missing-iteration", |h| {
        h.as_object_mut().unwrap().remove("iteration");
    });
}

#[test]
fn peek_rejects_bad_player_models_before_losing_the_open_solve() {
    for (tag, player, fold) in [("bad-aggressor", 2, 60), ("bad-fold", 0, 110)] {
        assert_bad_header_rejected_before_load(tag, |h| {
            h["model"] = serde_json::json!({
                "aggressor": player,
                "stats": {"cbet": [60, 50, 40], "fold_to_bet": [50, 45, 50],
                          "fold_to_pot": fold}
            });
        });
    }
}

#[test]
fn peek_rejects_malformed_lock_labels() {
    assert_bad_header_rejected_before_load("bad-labels", |h| {
        h["lock_labels"] = serde_json::json!([[0, {"not": "a label string"}]]);
    });
}

#[test]
fn peek_rejects_out_of_range_and_unlocked_lock_labels() {
    assert_bad_save_rejected_before_load("oob-labels", "bad lock_labels section:", |h| {
        h["lock_labels"] = serde_json::json!([[999_999, "oob"]]);
    });
    assert_bad_save_rejected_before_load("unlocked-labels", "bad lock_labels section:", |h| {
        h["lock_labels"] = serde_json::json!([[0, "profile:nit"]]);
    });
}

/// SAVE and LOAD as the page asks for them, in a folder of their own (the
/// saves folder is found from the working directory).
#[test]
fn save_and_load_over_the_api() {
    let dir = std::env::temp_dir().join(format!("gtopen-saves-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "save_resume_tests::save_and_load_child",
            "--ignored",
            "--nocapture",
        ])
        .current_dir(&dir)
        .env("GTO_SAVES_CHILD", "1")
        .env("SOLVER_GPU", "0")
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("test result: ok. 1 passed;"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test]
#[ignore = "invoked by save_and_load_over_the_api"]
async fn save_and_load_child() {
    if std::env::var("GTO_SAVES_CHILD").as_deref() != Ok("1") {
        return;
    }
    let config: SpotConfig = serde_json::from_str(
        r#"{
        "board":"QcJc9c3d", "range_oop":"AcKc,8h7h,8s7s,99,AQ,KJ",
        "range_ip":"QdQh,QdQs,JJ,AJ,T8s",
        "tree":{"starting_pot":100.0,"effective_stack":100.0,
            "oop":[{},{"bet":[{"PotPct":50.0}]},{"bet":[{"PotPct":100.0}]}],
            "ip":[{},{"bet":[{"PotPct":50.0}]},{"bet":[{"PotPct":100.0}]}]}
    }"#,
    )
    .unwrap();
    let mut solver = Solver::new(Arc::new(Spot::new(config).unwrap()));
    for _ in 0..50 {
        solver.iterate();
    }
    let pct = solver.exploitability();
    let solver = Arc::new(Mutex::new(solver));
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
            state: "done".into(),
            iteration: 50,
            exploit_pct: pct,
            history: vec![HistoryPoint::now(50, pct)],
            ..Default::default()
        },
    );
    let ask = |name: &str| {
        let req = SaveRequest { name: name.into() };
        (State(state.clone()), Json(req))
    };
    let save = |name| {
        let (state, req) = ask(name);
        async { drop(save_solve(state, req).await.unwrap()) }
    };
    let load = |name| {
        let (state, req) = ask(name);
        async { load_solve(state, req).await.map(drop) }
    };
    let loaded = || {
        lock_unpoisoned(&state.session)
            .as_ref()
            .unwrap()
            .solver
            .clone()
    };
    let shown = || {
        let st = lock_unpoisoned(&state.status);
        assert_eq!((st.state.as_str(), st.iteration), ("done", 50));
        (st.exploit_pct, st.history.len())
    };

    save("mine").await;
    let small = std::fs::read("saves/mine.gto").unwrap();
    assert!(small.starts_with(b"GTOSOLVER\n"));
    lock_unpoisoned(&solver).save("saves/full.gto").unwrap();
    let full = std::fs::metadata("saves/full.gto").unwrap().len();
    assert!(small.len() as u64 * 10 < full, "{} of {full}", small.len());

    // one flipped bit: refused, and what is loaded stays
    let mut bad = small.clone();
    let at = bad.len() - 100;
    bad[at] ^= 1;
    std::fs::write("saves/bad.gto", &bad).unwrap();
    std::fs::write("saves/cut.gto", &small[..at]).unwrap();
    for (name, says) in [("bad", "damaged"), ("cut", "cut short")] {
        let err = load(name).await.unwrap_err();
        assert!(err.1.contains(says), "{name}");
        assert!(Arc::ptr_eq(&loaded(), &solver));
    }

    // it plays the same and says how close it is
    load("mine").await.unwrap();
    // (the header is text, and reading a number back can move its last digit)
    let (says, points) = shown();
    assert!(
        (says - pct).abs() < 1e-12 && points == 1,
        "{pct}% became {says}%"
    );
    let back = loaded();
    assert!(!Arc::ptr_eq(&back, &solver));
    let after = lock_unpoisoned(&back).exploitability();
    assert!((after - pct).abs() < 0.02, "{pct}% became {after}%");
    // also after a river that the file leaves to its twin in another suit,
    // for EXPLOIT with no look at the node before it
    let act = |index| PathStep::Action { index };
    let river = |card: &str| vec![act(0), act(0), PathStep::Card { card: card.into() }];
    assert_eq!(lock_unpoisoned(&solver).spot.suit_perms.len(), 2);
    lock_unpoisoned(&solver).ensure_symmetric();
    for card in ["2h", "2s"] {
        let (path, exploiter) = (river(card), 0);
        let was = lock_unpoisoned(&solver).exploit_view(&path, 0).unwrap();
        let now = Json(ExploitRequest { path, exploiter });
        let now = exploit_view(State(state.clone()), now).await.unwrap().0;
        let (was, now) = (was.avg_br_ev.unwrap(), now.avg_br_ev.unwrap());
        assert!((was - now).abs() < 0.2, "{card}: {was} became {now}");
    }
    for card in ["2h", "2s"] {
        let was = lock_unpoisoned(&solver).node_view(&river(card)).unwrap();
        let path = river(card);
        let now = get_node(
            State(state.clone()),
            Json(NodeViewRequest {
                path,
                also_without_locks: Also::No,
            }),
        )
        .await;
        let now = now.unwrap().0.view;
        let mut played = 0;
        for (was, now) in was.players[0].hands.iter().zip(&now.players[0].hands) {
            assert_eq!(was.combo, now.combo);
            if let (Some(was), Some(now)) = (&was.strategy, &now.strategy) {
                let near = was.iter().zip(now).all(|(a, b)| (a - b).abs() < 0.02);
                assert!(near, "{card}: {was:?} became {now:?}");
                played += 1;
            }
        }
        assert!(played > 10, "{played} hands");
    }
    // saved again from there it is the same file, but for that digit in the
    // header (its second line)
    save("again").await;
    let play = |file: &[u8]| file.splitn(3, |&b| b == b'\n').nth(2).unwrap().to_vec();
    assert!(play(&std::fs::read("saves/again.gto").unwrap()) == play(&small));

    // with a lock set since, the accuracy is not this game's any more
    let lock = solver::LockMode::Range {
        freqs: vec![0.5, 0.5],
    };
    lock_unpoisoned(&back)
        .lock_node(&[], lock, "half".into())
        .unwrap();
    save("locked").await;
    load("locked").await.unwrap();
    assert_eq!(shown(), (0.0, 0));
    assert_eq!(lock_unpoisoned(&loaded()).locks.len(), 1);

    // a save from before
    load("full").await.unwrap();
    assert_eq!(shown(), (0.0, 0));
}
