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

/// Solve to `target` % pot; the status at the end and the rounds it took.
async fn solve(state: &Arc<AppState>, target: f64) -> (StatusInfo, u32) {
    let req = SolveRequest {
        max_iterations: 5000,
        target_exploit_pct: target,
        check_every: 10,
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
            // checks come every 10 rounds
            let rounds = 10 * st.history.len() as u32;
            return (st, rounds);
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
