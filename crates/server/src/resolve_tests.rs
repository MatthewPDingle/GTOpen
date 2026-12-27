//! Solving again: after an edit of the spot and after a lock the solve goes
//! on from the last answer instead of from nothing (or from an average that
//! holds hundreds of rounds of the old one).
use super::*;
use solver::{query::PathStep, warm::WARM_CLOCK, LockMode};

fn spot(ip_range: &str, turn_bets: &str) -> SpotRequest {
    let sizes = |bet: &str| SizesRequest {
        bet: bet.into(),
        raise: "60".into(),
        donk: String::new(),
    };
    SpotRequest {
        board: "Kh9d5c2h".into(),
        range_oop: "AA,KK,99,55,AK,KQ,KJs,QJs,JTs,T9s,T8s,76s,A5s,A4s,65s".into(),
        range_ip: ip_range.into(),
        starting_pot: 100.0,
        effective_stack: 400.0,
        rake_pct: 0.0,
        rake_cap: 0.0,
        allin_threshold: 67.0,
        add_allin: false,
        max_raises: 3,
        oop: vec![sizes(""), sizes("75"), sizes("75")],
        ip: vec![sizes(""), sizes(turn_bets), sizes("75")],
        icm: None,
        positions: None,
    }
}

const IP: &str = "AK,KQ,KJ,KTs,QQ,JJ,TT,A9s,98s,55,22,QJs,JTs,87s,A5s";

/// Build a spot and return the session's solver, untouched yet.
async fn build(state: &Arc<AppState>, req: SpotRequest) -> Arc<Mutex<Solver>> {
    let _ = build_spot(State(state.clone()), Json(req)).await.unwrap();
    let guard = lock_unpoisoned(&state.session);
    guard.as_ref().unwrap().solver.clone()
}

/// Solve to `target` % pot; the status at the end.
async fn solve_checking(
    state: &Arc<AppState>,
    target: f64,
    check_every: Option<u32>,
) -> StatusInfo {
    let req = SolveRequest {
        max_iterations: 5000,
        target_exploit_pct: target,
        check_every,
        algorithm: None,
        trust: None,
        sweep: None,
    };
    let _ = start_solve(State(state.clone()), Json(req)).await.unwrap();
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let st = lock_unpoisoned(&state.status).clone();
        if st.state != "running" {
            assert_eq!(st.state, "done", "{}", st.error);
            assert!(st.exploit_pct <= target);
            return st;
        }
    }
}

/// The status at the end of a solve to `target` and the rounds it took.
async fn solve(state: &Arc<AppState>, target: f64) -> (StatusInfo, u32) {
    let st = solve_checking(state, target, Some(10)).await;
    // checks come every 10 rounds
    let rounds = 10 * st.history.len() as u32;
    (st, rounds)
}

/// Left alone, a solve looks at its accuracy less often than every 10 rounds
/// and still ends at the same round with the same gap.
#[tokio::test]
async fn a_solve_ends_where_checks_every_10_rounds_would_end_it() {
    for target in [1.0, 0.1] {
        let mut ends = vec![];
        for check_every in [Some(10), None] {
            let state = Arc::new(AppState::default());
            drop(build(&state, spot(IP, "50")).await);
            ends.push(solve_checking(&state, target, check_every).await);
        }
        let (plain, own) = (&ends[0], &ends[1]);
        assert_eq!(plain.iteration, own.iteration);
        assert!((plain.exploit_pct - own.exploit_pct).abs() < 1e-3);
        assert!(own.history.len() <= plain.history.len());
        if target < 1.0 {
            let (own, plain) = (own.history.len(), plain.history.len());
            assert!(own * 3 < plain * 2, "{own} checks, {plain} before");
        }
    }
}

#[tokio::test]
async fn an_edited_spot_goes_on_from_the_last_answer() {
    let state = Arc::new(AppState::default());
    let first = build(&state, spot(IP, "50")).await;
    drop(first); // (a reader of the old solve would keep it from being used)
    let (st, _) = solve(&state, 0.15).await;
    assert_eq!(st.solves, 1);

    // the edit: one more size, two classes of hands less
    let edit = spot(&IP.replace(",87s,A5s", ""), "50,125");
    let edited = build(&state, edit.clone()).await;
    {
        let s = lock_unpoisoned(&edited);
        assert_eq!(s.iteration, 0, "a built spot is not a solved one");
        let st = lock_unpoisoned(&state.status);
        assert_eq!(
            (st.state.as_str(), st.iteration, st.solves),
            ("ready", 0, 0)
        );
    }
    let (st, warm) = solve(&state, 0.15).await;
    assert_eq!(st.iteration, WARM_CLOCK + warm);
    drop(edited);

    // the same spot after one that has nothing to do with it starts cold
    let other = SpotRequest {
        board: "Td8d4s2c".into(),
        ..edit.clone()
    };
    drop(build(&state, other).await);
    solve(&state, 1.0).await;
    drop(build(&state, edit).await);
    let (st, cold) = solve(&state, 0.15).await;
    assert_eq!(st.iteration, cold);
    assert!(warm < cold, "{warm} vs {cold}");
}

#[tokio::test]
async fn a_lock_goes_on_from_the_last_answer() {
    let state = Arc::new(AppState::default());
    let solver = build(&state, spot(IP, "50")).await;
    let (st, _) = solve(&state, 0.15).await;
    let old = st.iteration;
    let lock = |s: &mut Solver, freqs: Vec<f32>| {
        let path = [PathStep::Action { index: 0 }];
        s.lock_node(&path, LockMode::Range { freqs }, "x".into())
            .unwrap()
    };
    // the button never bets the turn
    let went_on = {
        let mut s = lock_unpoisoned(&solver);
        lock(&mut s, vec![1.0, 0.0]);
        let mut on = s.fork().unwrap();
        while on.exploitability() > 0.15 {
            for _ in 0..10 {
                on.iterate();
            }
        }
        on.iteration - old
    };
    let (st, rounds) = solve(&state, 0.15).await;
    assert_eq!((st.iteration, st.solves), (WARM_CLOCK + rounds, 2));
    assert!(rounds < went_on, "{rounds} vs {went_on}");

    // nothing to relearn: the solve goes on as it was
    let now = {
        let mut s = lock_unpoisoned(&solver);
        lock(&mut s, vec![1.0, 0.0]);
        s.iteration
    };
    let (st, rounds) = solve(&state, 0.15).await;
    assert_eq!((st.iteration, rounds), (now + 10, 10));
}

/// A report gives the answer to a player half the rounds of the solve. With
/// every round of the plain solve still in the averages that was too few, and
/// the report showed an answer well short of the best one.
#[test]
fn a_report_answers_a_player_in_full() {
    let villain: ReportVillain = serde_json::from_value(serde_json::json!({
        "player": 1, "name": "X", "aggressor": 1,
        "stats": {
            "cbet": [75.0, 60.0, 50.0], "fold_to_bet": [30.0, 30.0, 30.0],
            "raise_bet": 3.0, "donk": 10.0, "bet_size": "min"
        }
    }))
    .unwrap();
    let stop = AtomicBool::new(false);
    let target = 0.3;
    let b = solve_board(
        &stop,
        &spot(IP, "50"),
        "Kh9d5c2h",
        Some(&villain),
        200,
        target,
        StoragePolicy::Fixed(Storage::Compressed),
        4000.0,
        None,
        false,
        None,
        None,
    )
    .unwrap_or_else(|_| panic!("board solve failed"));
    let (plain, answer) = (b.exploit_pct, b.adapt_exploit_pct.unwrap());
    assert!(plain <= target, "{plain}");
    assert!(answer <= target, "{answer}");
}

/// STOP during the quick first pass of a flop (`solver::first_pass`): the
/// solve ends on the real game, and the accuracy shown is the real one of the
/// strategy it leaves.
#[cfg(feature = "gpu")]
#[tokio::test]
async fn stop_in_the_first_pass_shows_the_real_accuracy() {
    let state = Arc::new(AppState::default());
    let wide = "22+,A2s+,K9s+,Q9s+,J9s+,T8s+,97s+,87s,76s,65s,ATo+,KTo+,QJo";
    let mut flop = spot(wide, "75");
    flop.range_oop = wide.into();
    flop.board = "Kh9d5c".into();
    (flop.starting_pot, flop.effective_stack) = (60.0, 970.0);
    (flop.oop[0].bet, flop.ip[0].bet) = ("75".into(), "75".into());
    let solver = build(&state, flop).await;
    let plan = solver::first_pass::Plan::of(&lock_unpoisoned(&solver), 0.1);
    assert!(plan.is_some(), "a flop this big gets a first pass");
    let req = SolveRequest {
        max_iterations: 5000,
        target_exploit_pct: 0.1,
        check_every: None,
        algorithm: None,
        trust: None,
        sweep: None,
    };
    let _ = start_solve(State(state.clone()), Json(req)).await.unwrap();
    let status = || lock_unpoisoned(&state.status).clone();
    while status().iteration == 0 && status().state == "running" {
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    let st = status();
    assert!(st.gpu && st.iteration < WARM_CLOCK);
    assert!(st.history.is_empty() && st.exploit_pct == 0.0);
    let _ = stop_solve(State(state.clone())).await;
    while status().state == "running" {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let st = status();
    assert_eq!(
        (st.state.as_str(), st.iteration),
        ("stopped", WARM_CLOCK + 1),
        "{}",
        st.error
    );
    let mut s = lock_unpoisoned(&solver);
    s.ensure_symmetric();
    let real = s.exploitability() / 60.0 * 100.0;
    assert!(
        (st.exploit_pct - real).abs() < 0.05,
        "{} shown, really {real}",
        st.exploit_pct
    );
}

/// The card has room for the first pass and not for the real game: the
/// processor goes on from what was learned, not from nothing.
#[cfg(feature = "gpu")]
#[tokio::test]
async fn the_processor_goes_on_from_the_first_pass() {
    std::env::set_var("SOLVER_FIRST_PASS", "1");
    let mut room_mb = 400.0f64;
    let end = loop {
        std::env::set_var("SOLVER_GPU_MEM_MB", format!("{}", room_mb as u64));
        let state = Arc::new(AppState::default());
        let mut flop = spot("QQ+,AKs,76s", "75");
        flop.board = "Kh9d5c".into();
        let solver = build(&state, flop).await;
        let req = SolveRequest {
            max_iterations: 1,
            target_exploit_pct: 0.1,
            check_every: None,
            algorithm: None,
            trust: None,
            sweep: None,
        };
        let _ = start_solve(State(state.clone()), Json(req)).await.unwrap();
        while lock_unpoisoned(&state.status).state == "running" {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let st = lock_unpoisoned(&state.status).clone();
        println!(
            "{room_mb:.0} MB: gpu {} round {} {}",
            st.gpu, st.iteration, st.gpu_note
        );
        if !st.gpu || room_mb < 1.0 {
            let rounds = lock_unpoisoned(&solver).iteration;
            break (rounds, st.iteration, st.gpu_note);
        }
        room_mb *= 0.9;
    };
    std::env::remove_var("SOLVER_GPU_MEM_MB");
    std::env::remove_var("SOLVER_FIRST_PASS");
    assert_eq!(
        (end.0, end.1),
        (WARM_CLOCK + 1, WARM_CLOCK + 1),
        "{}",
        end.2
    );
}
