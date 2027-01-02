//! Solves on an Apple silicon GPU through the server: which go there, what
//! they leave, and how locks, trust and STOP reach a running one. (Solve Postflop
//! with three players: metal_three_tests.rs.)
use super::{card_lock_tests::*, *};
use solver::warm::WARM_CLOCK;

#[tokio::test]
async fn a_flop_and_its_lock_solve_on_the_gpu() {
    let state = Arc::new(AppState::default());
    let solver = build(&state, "KsQs2d").await;
    assert!(status(&state).tree.unwrap().gpu_available);
    start(&state, 0.5, 2000).await;
    let st = end(&state).await;
    assert!(st.gpu && st.gpu_note.is_empty(), "{}", st.gpu_note);
    assert_eq!(st.state, "done", "{}", st.error);
    assert!(st.exploit_pct <= 0.5);
    assert_shown_is_real(&solver, &st);

    // a lock: from the last answer, on the GPU again
    bets_little(&solver);
    start(&state, 0.2, 2000).await;
    let st = end(&state).await;
    assert!(st.gpu && st.state == "done", "{}", st.gpu_note);
    assert!(st.exploit_pct <= 0.2);
    assert_shown_is_real(&solver, &st);
    let s = lock_unpoisoned(&solver);
    assert!(s.node_view(&[]).unwrap().locked);
}

#[tokio::test]
async fn small_trees_stay_on_the_cpu() {
    let state = Arc::new(AppState::default());
    let solver = build(&state, "KsQs2d7h4c").await;
    assert!(!status(&state).tree.unwrap().gpu_available);
    start(&state, 0.3, 2000).await;
    let st = end(&state).await;
    assert!(!st.gpu && st.gpu_note.is_empty(), "{}", st.gpu_note);
    assert_shown_is_real(&solver, &st);
}

/// A tree too big by the quick estimate: what the solve needs is counted, and
/// the page says "too big" only when there is no room for that, now or in a
/// moment.
#[tokio::test]
async fn the_page_hears_before_the_solve_that_a_tree_is_too_big() {
    let state = Arc::new(AppState::default());
    let solver = build(&state, "KsQs2d").await;
    let built = status(&state).tree.unwrap();
    let s = lock_unpoisoned(&solver);
    // (a Mac with little memory free has counted this tree by now)
    let quick = TreeInfo {
        vram_mb: s.spot.vram_estimate_bytes() as f64 / 1e6,
        gpu_min_mb: 0.0,
        ..built
    };
    let need = solver::metal::MetalSolver::new(&s).unwrap().bytes();
    assert!((need as f64) < quick.vram_mb * 1e6);
    let (enough, short) = (need + 1_000_000, need - 1_000_000);
    for (now, soon, fits) in [
        (enough, enough, true),
        (short, enough, true),
        (short, short, false),
    ] {
        let info = metal::plan_in(&s, quick.clone(), |n| {
            Some(if n < need { now } else { soon })
        });
        assert_eq!(info.gpu_available, fits);
        assert_eq!(info.gpu_cap_mb, soon / 1_000_000);
        assert_eq!(info.vram_mb, need as f64 / 1e6);
        assert_eq!(info.gpu_min_mb, if fits { 0.0 } else { info.vram_mb });
    }
}

/// A lock set while the GPU solves: it picks it up and starts its averages
/// again. STOP then measures what it leaves.
#[tokio::test]
async fn a_running_solve_takes_a_lock_and_stops() {
    let state = Arc::new(AppState::default());
    let solver = build(&state, "KsQs2d").await;
    start(&state, 0.0, 1_000_000).await;
    while status(&state).iteration < 300 {
        pause().await;
    }
    assert!(status(&state).gpu);
    bets_little(&solver);
    let (_, lock_gen) = session_solver(&state).unwrap();
    lock_gen.fetch_add(1, Ordering::Relaxed);
    // the clock went back
    while status(&state).iteration >= 300 {
        pause().await;
    }
    while status(&state).iteration < WARM_CLOCK + 100 {
        pause().await;
    }
    let _ = stop_solve(State(state.clone())).await;
    let st = end(&state).await;
    assert!(st.gpu && st.state == "stopped", "{}", st.gpu_note);
    assert_shown_is_real(&solver, &st);
    let s = lock_unpoisoned(&solver);
    let view = s.node_view(&[]).unwrap();
    assert!(view.locked);
    let hand = view.players[0].hands.iter().find(|h| h.reach > 0.0);
    let bets = hand.unwrap().strategy.as_ref().unwrap()[1];
    assert!(bets < 0.9, "the lock holds: bets {bets}");
}

/// STOP before the first round with a new lock, on a solve too young to start
/// over for it: nobody has played it yet.
#[tokio::test]
async fn a_lock_right_before_stop_is_left_to_the_next_solve() {
    let state = Arc::new(AppState::default());
    let solver = build(&state, "KsQs2d").await;
    start(&state, 0.0, 5).await;
    assert!(end(&state).await.gpu);
    bets_little(&solver);
    let stop = Arc::new(AtomicBool::new(true));
    let req = serde_json::from_value(serde_json::json!({})).unwrap();
    let lock_gen = std::sync::atomic::AtomicU64::new(0);
    assert!(metal::solve(&solver, &stop, &lock_gen, &state, &req, 5));
    let s = lock_unpoisoned(&solver);
    assert_eq!((s.iteration, s.locks_moved()), (5, true));
}

/// The seven-deuce prize is the CPU's: the tree says so before the solve, and
/// the solve why.
#[tokio::test]
async fn the_seven_deuce_prize_is_solved_on_the_cpu() {
    let state = Arc::new(AppState::default());
    // (a turn big enough for the GPU)
    let mut req = request("KsQs2d7h");
    for street in req.oop.iter_mut().chain(&mut req.ip) {
        street.bet = "33 75".into();
    }
    req.max_raises = 3;
    req.range_ip += ",72s";
    req.seven_deuce = Some(solver::seven_deuce::SevenDeucePrize {
        gain: 30.0,
        pay: 30.0,
        suited: true,
    });
    let _ = build_spot(State(state.clone()), Json(req)).await.unwrap();
    assert!(!status(&state).tree.unwrap().gpu_available);
    let (solver, _) = session_solver(&state).unwrap();
    assert!(solver::metal::worthwhile(&lock_unpoisoned(&solver).spot));
    start(&state, 2.0, 2000).await;
    let st = end(&state).await;
    assert!(!st.gpu && st.state == "done", "{}", st.error);
    assert!(st.gpu_note.contains("seven-deuce"), "{}", st.gpu_note);
    assert_shown_is_real(&solver, &st);
}

/// Trust in a player model below 100% is the CPU's: a running solve goes on
/// there from what the GPU has learned, and says so.
#[tokio::test]
async fn trust_moves_a_running_solve_to_the_cpu() {
    let state = Arc::new(AppState::default());
    let solver = build(&state, "KsQs2d").await;
    // a player model starts from a solve: here from a poor one
    start(&state, 0.0, 5).await;
    let poor = end(&state).await.exploit_pct;
    // (without a check there is no copy either: only the GPU has the rest)
    let req = SolveRequest {
        max_iterations: 1_000_000,
        target_exploit_pct: 0.0,
        check_every: Some(1_000_000),
        algorithm: None,
        trust: None,
        sweep: None,
    };
    let _ = start_solve(State(state.clone()), Json(req)).await.unwrap();
    while status(&state).iteration < 200 {
        pause().await;
    }
    assert!(status(&state).gpu);
    assert_eq!(lock_unpoisoned(&solver).iteration, 5);
    let stats: solver::query::PostflopStats = serde_json::from_value(serde_json::json!({
        "cbet": [0.6, 0.5, 0.4], "fold_to_bet": [0.5, 0.4, 0.4], "raise_bet": 0.1, "donk": 0.1
    }))
    .unwrap();
    {
        let mut s = lock_unpoisoned(&solver);
        s.lock_profile_context(1, &stats, None, None).unwrap();
        s.set_trust(Some(0.5)).unwrap();
    }
    let (_, lock_gen) = session_solver(&state).unwrap();
    lock_gen.fetch_add(1, Ordering::Relaxed);
    while status(&state).gpu {
        pause().await;
    }
    assert!(status(&state).gpu_note.contains("CPU"));
    let moved = status(&state).iteration;
    while status(&state).iteration < moved + 3 {
        pause().await;
    }
    let _ = stop_solve(State(state.clone())).await;
    let st = end(&state).await;
    assert_eq!(st.state, "stopped", "{}", st.error);
    assert_shown_is_real(&solver, &st);
    println!("{poor}% after 5 rounds, {}% after the move", st.exploit_pct);
    assert!(st.exploit_pct < poor / 4.0);
}

/// Reports, with and without a player model to answer.
#[test]
fn reports_solve_on_the_gpu() {
    let villain: ReportVillain = serde_json::from_value(serde_json::json!({
        "player": 1, "name": "X", "aggressor": 1,
        "stats": {
            "cbet": [75.0, 60.0, 50.0], "fold_to_bet": [30.0, 30.0, 30.0],
            "raise_bet": 3.0, "donk": 10.0, "bet_size": "min"
        }
    }))
    .unwrap();
    let stop = AtomicBool::new(false);
    for villain in [None, Some(&villain)] {
        let b = solve_board(
            &stop,
            &request("KsQs2d"),
            "KsQs2d",
            villain,
            400,
            0.5,
            StoragePolicy::Fixed(Storage::Compressed),
            4000.0,
            None,
            false,
            None,
            None,
        )
        .unwrap_or_else(|_| panic!("board solve failed"));
        assert_eq!(b.engine, "gpu");
        assert!(b.exploit_pct <= 0.5, "{}", b.exploit_pct);
        assert!(b.adapt_exploit_pct.is_none_or(|e| e <= 0.5));
    }
}

/// A flop of a three-player report, and one that is stopped.
#[test]
fn a_three_player_report_solves_on_the_gpu() {
    let spot = serde_json::json!({
        "board": "", "ranges": ["AA,QQ,99,AKs,KQs,QJs", "JJ,TT,88,AQs,KJs,JTs", "KK,TT,77,AJs,KTs,T9s"],
        "starting_pot": 9.0, "stacks": [20.0, 24.0, 20.0], "max_raises": 1,
        "sizes": [{"bet": "50", "raise": ""}, {"bet": "50", "raise": ""}, {"bet": "a", "raise": ""}],
    });
    let spot: multiway_api::MwSpotRequest = serde_json::from_value(spot).unwrap();
    let (stop, two) = (AtomicBool::new(false), request("KsQs2d"));
    let job = BoardJob {
        stop: &stop,
        spot: &two,
        villain: None,
        max_iterations: 400,
        target: 0.5,
        storage: StoragePolicy::Fixed(Storage::Compressed),
        cap_mb: 4000.0,
        lines_dir: None,
        why: false,
        share: None,
        batch: None,
    };
    let set_up =
        || three_reports::set_up(&job, &spot, "KsQs2d").unwrap_or_else(|_| panic!("no tree"));
    let played = three_reports::play(&job, set_up()).unwrap_or_else(|_| panic!("no solve"));
    let b = three_reports::read(&job, "KsQs2d", played).unwrap_or_else(|_| panic!("no answer"));
    assert_eq!(b.engine, "gpu");
    assert!(
        b.exploit_pct <= 0.5 && b.iterations < 400,
        "{}",
        b.exploit_pct
    );
    assert!(b.n_lines > 0 && b.players.len() == 3);
    let ready = set_up();
    stop.store(true, Ordering::Relaxed);
    let end = three_reports::play(&job, ready);
    assert!(matches!(end, Err(BoardErr::Stopped)));
}
