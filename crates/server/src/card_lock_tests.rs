//! A lock that is set while a graphics card solves, NVIDIA's or a Mac's: the
//! accuracy on show counts it, however late it comes. (Needs one of them;
//! metal_tests.rs uses the spot and the helpers here.)
use super::*;
use solver::{warm::WARM_CLOCK, LockMode};

const OOP: &str = "TT,99,88,77,AKs,AQs,AJs,KQs,QJs,JTs,T9s,98s,87s,AKo,AQo,KQo";
const IP: &str = "QQ,JJ,TT,99,88,AKs,AQs,AJs,KQs,QJs,JTs,T9s,98s,87s,AKo,AQo,KQo";

pub(crate) fn request(board: &str) -> SpotRequest {
    let street = || SizesRequest {
        bet: "50".into(),
        raise: "60".into(),
        donk: String::new(),
    };
    SpotRequest {
        board: board.into(),
        range_oop: OOP.into(),
        range_ip: IP.into(),
        starting_pot: 60.0,
        effective_stack: 200.0,
        rake_pct: 0.0,
        rake_cap: 0.0,
        allin_threshold: 67.0,
        add_allin: false,
        max_raises: 2,
        oop: (0..3).map(|_| street()).collect(),
        ip: (0..3).map(|_| street()).collect(),
        icm: None,
        side_gains: None,
        seven_deuce: None,
        positions: None,
    }
}

pub(crate) async fn build(state: &Arc<AppState>, board: &str) -> Arc<Mutex<Solver>> {
    let req = request(board);
    let _ = build_spot(State(state.clone()), Json(req)).await.unwrap();
    let guard = lock_unpoisoned(&state.session);
    guard.as_ref().unwrap().solver.clone()
}

pub(crate) async fn start(state: &Arc<AppState>, target: f64, rounds: u32) {
    let req = SolveRequest {
        max_iterations: rounds,
        target_exploit_pct: target,
        check_every: None,
        algorithm: None,
        trust: None,
        sweep: None,
    };
    let _ = start_solve(State(state.clone()), Json(req)).await.unwrap();
}

pub(crate) fn status(state: &Arc<AppState>) -> StatusInfo {
    lock_unpoisoned(&state.status).clone()
}

pub(crate) async fn pause() {
    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
}

pub(crate) async fn end(state: &Arc<AppState>) -> StatusInfo {
    while status(state).state == "running" {
        pause().await;
    }
    status(state)
}

/// The accuracy on show is that of the strategies the solve left.
pub(crate) fn assert_shown_is_real(solver: &Arc<Mutex<Solver>>, st: &StatusInfo) {
    let s = lock_unpoisoned(solver);
    assert_eq!(s.iteration, st.iteration);
    let real = s.exploitability() / 60.0 * 100.0;
    assert!(
        (real - st.exploit_pct).abs() < 0.02,
        "{} shown, really {real}",
        st.exploit_pct
    );
}

pub(crate) fn bets_little(solver: &Arc<Mutex<Solver>>) {
    let freqs = vec![0.9, 0.1];
    lock_unpoisoned(solver)
        .lock_node(&[], LockMode::Range { freqs }, "x".into())
        .unwrap();
}

/// A lock and STOP within the same round: the accuracy on show is that of the
/// spot with the lock.
#[tokio::test]
async fn a_lock_right_before_stop_counts() {
    let state = Arc::new(AppState::default());
    let solver = build(&state, "KsQs2d").await;
    start(&state, 0.0, 1_000_000).await;
    while status(&state).iteration < WARM_CLOCK + 10 {
        pause().await;
    }
    let (_, lock_gen) = session_solver(&state).unwrap();
    let stop = lock_unpoisoned(&state.session)
        .as_ref()
        .unwrap()
        .stop
        .clone();
    bets_little(&solver);
    lock_gen.fetch_add(1, Ordering::Relaxed);
    stop.store(true, Ordering::Relaxed);
    let st = end(&state).await;
    assert!(st.gpu && st.state == "stopped", "{}", st.gpu_note);
    assert_shown_is_real(&solver, &st);
}

/// A lock set in the last round: the solve does not end without it.
#[tokio::test]
async fn a_lock_in_the_last_round_counts() {
    let state = Arc::new(AppState::default());
    let solver = build(&state, "KsQs2d").await;
    let rounds = WARM_CLOCK + 10;
    let req = SolveRequest {
        max_iterations: rounds,
        target_exploit_pct: 0.0,
        check_every: Some(rounds),
        algorithm: None,
        trust: None,
        sweep: None,
    };
    let _ = start_solve(State(state.clone()), Json(req)).await.unwrap();
    let (_, lock_gen) = session_solver(&state).unwrap();
    // The only check, after the last round, waits for the solver, which is held
    // here from the first rounds on. A solve that has run for a second is also
    // copied now and then: that is let by with the status held, without which
    // the loop does not get past the round it is in.
    let (mut held, mut seen, mut looks) = (None, 0, 0);
    loop {
        let st = lock_unpoisoned(&state.status);
        if st.iteration + 1 >= rounds {
            break;
        }
        looks = if st.iteration == seen { looks + 1 } else { 0 };
        seen = st.iteration;
        if seen > 0 && (held.is_none() || looks == 50) {
            drop(held.take());
            std::thread::sleep(std::time::Duration::from_millis(5));
            held = Some(lock_unpoisoned(&solver));
            looks = 0;
        }
        drop(st);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let mut s = held.expect("held before the last round");
    std::thread::sleep(std::time::Duration::from_millis(20));
    let freqs = vec![0.9, 0.1];
    s.lock_node(&[], LockMode::Range { freqs }, "x".into())
        .unwrap();
    lock_gen.fetch_add(1, Ordering::Relaxed);
    drop(s);
    let st = end(&state).await;
    assert!(st.gpu && st.state == "done", "{}", st.gpu_note);
    assert_shown_is_real(&solver, &st);
}

/// A solve comes back from the card in full numbers. Where the card has less room
/// the next time, it needs them in 16 bits again: only those can go there in
/// smaller numbers.
#[cfg(feature = "card")]
#[tokio::test]
async fn a_solve_comes_back_in_full_numbers() {
    let state = Arc::new(AppState::default());
    let solver = build(&state, "KsQs2d").await;
    start(&state, 0.0, WARM_CLOCK + 10).await;
    let st = end(&state).await;
    assert!(st.gpu, "{}", st.gpu_note);
    assert_shown_is_real(&solver, &st);
    let mut s = lock_unpoisoned(&solver);
    assert_eq!(s.storage, Storage::F32);
    s.lock_profile(1, &station(), Some(1)).unwrap();
    let whole = s.spot.vram_estimate_bytes();
    let small = solver::gpu::estimate_locked_bytes(&s.spot, true, Storage::Compressed, None);
    for (budget, needed) in [(2 * whole, false), (small + 50_000_000, true), (1, false)] {
        let built = solver::gpu::GpuSolver::new_auto(&s, budget);
        assert_eq!(needs_16_bits(&s, &built, budget), needed, "{budget}");
    }
}

fn station() -> solver::query::PostflopStats {
    solver::query::PostflopStats {
        contextual_betting: None,
        cbet: [40.0; 3],
        fold_to_bet: [15.0; 3],
        fold_to_pot: None,
        raise_bet: 2.0,
        donk: 10.0,
        bet_size: "min".into(),
        lead: None,
        stab: None,
        bet_pct: None,
    }
}

/// How far the first decision's play is from "every action as often", which is
/// what a solve shows that has learned nothing.
fn learned(solver: &Arc<Mutex<Solver>>) -> f32 {
    let mut s = lock_unpoisoned(solver);
    s.ensure_symmetric();
    let view = s.node_view(&[]).unwrap();
    let hands = &view.players[view.player.unwrap() as usize].hands;
    let plays = hands.iter().filter_map(|h| h.strategy.as_ref());
    plays
        .flat_map(|play| play.iter().map(|x| (x - 1.0 / play.len() as f32).abs()))
        .fold(0.0, f32::max)
}

/// `change` and STOP come within the same round of a solve that goes on from an
/// earlier one (a player model needs one), with the last player a calling
/// station if `station_first`. The solve keeps what it has learned.
async fn stop_right_after(
    station_first: bool,
    change: impl Fn(&mut Solver),
) -> (Arc<Mutex<Solver>>, StatusInfo) {
    let state = Arc::new(AppState::default());
    let solver = build(&state, "KsQs2d").await;
    let earlier = WARM_CLOCK + 10;
    start(&state, 0.0, earlier).await;
    end(&state).await;
    if station_first {
        let mut s = lock_unpoisoned(&solver);
        s.lock_profile(1, &station(), Some(1)).unwrap();
    }
    start(&state, 0.0, 1_000_000).await;
    // (the count goes on from the earlier solve, or a lock sent it back)
    while status(&state).iteration < earlier + 10 {
        pause().await;
    }
    let (_, lock_gen) = session_solver(&state).unwrap();
    let stop = lock_unpoisoned(&state.session)
        .as_ref()
        .unwrap()
        .stop
        .clone();
    {
        let mut s = lock_unpoisoned(&solver);
        change(&mut s);
        lock_gen.fetch_add(1, Ordering::Relaxed);
        stop.store(true, Ordering::Relaxed);
    }
    let st = end(&state).await;
    assert_eq!(st.state, "stopped", "{}", st.gpu_note);
    let far = learned(&solver);
    assert!(far > 0.3, "the first decision is played at random ({far})");
    assert!(lock_unpoisoned(&solver).iteration > 0);
    (solver, st)
}

#[tokio::test]
async fn a_player_model_right_before_stop_keeps_the_solve() {
    let (solver, st) = stop_right_after(false, |s| {
        s.lock_profile(1, &station(), Some(1)).unwrap();
    })
    .await;
    assert!(st.gpu, "{}", st.gpu_note);
    assert_shown_is_real(&solver, &st);
}

/// (A Mac's GPU leaves such a solve to the processor.)
#[cfg(feature = "card")]
#[tokio::test]
async fn a_trust_level_right_before_stop_keeps_the_solve() {
    let (solver, st) = stop_right_after(true, |s| s.set_trust(Some(0.5)).unwrap()).await;
    assert!(st.gpu, "{}", st.gpu_note);
    assert_shown_is_real(&solver, &st);
}

/// (A card measures the accuracy before the fit becomes a lock; a Mac's GPU
/// leaves the solve to the processor.)
#[tokio::test]
async fn a_least_ev_loss_lock_right_before_stop_keeps_the_solve() {
    let _ = stop_right_after(false, |s| {
        s.add_fit(&[], &[0.6, 0.4], "fit".into()).unwrap();
    })
    .await;
}

/// `change` comes into a solve that the card has room for only a part at a time,
/// and STOP two accuracy checks later. With a lock the tree would fit whole, in
/// the smallest numbers.
#[cfg(feature = "card")]
async fn changed_in_parts(change: impl Fn(&mut Solver)) -> (Arc<Mutex<Solver>>, StatusInfo) {
    let state = Arc::new(AppState::default());
    let mut req = request("KsQs2d7h");
    req.effective_stack = 600.0;
    for street in req.oop.iter_mut().chain(&mut req.ip) {
        street.bet = "33,75".into();
    }
    let _ = build_spot(State(state.clone()), Json(req)).await.unwrap();
    let (solver, lock_gen) = session_solver(&state).unwrap();
    let room_mb = {
        let mut s = lock_unpoisoned(&solver);
        s.keep_in(Storage::Compressed);
        let whole = solver::gpu::estimate_locked_bytes(&s.spot, true, s.storage, None);
        let mb = whole / 1_000_000 + 1;
        let gpu = solver::gpu::GpuSolver::new_auto(&s, mb * 1_000_000).unwrap();
        assert!(!gpu.groups().is_empty(), "{}", gpu.describe());
        mb
    };
    std::env::set_var("SOLVER_GPU_MEM_MB", room_mb.to_string());
    start(&state, 0.0, 1_000_000).await;
    while status(&state).iteration < WARM_CLOCK + 10 {
        pause().await;
    }
    std::env::remove_var("SOLVER_GPU_MEM_MB");
    let since = {
        let mut s = lock_unpoisoned(&solver);
        change(&mut s);
        lock_gen.fetch_add(1, Ordering::Relaxed);
        std::time::Instant::now()
    };
    let checks = |st: StatusInfo| st.history.iter().filter(|h| h.at > since).count();
    while checks(status(&state)) < 2 {
        pause().await;
    }
    let stop = lock_unpoisoned(&state.session)
        .as_ref()
        .unwrap()
        .stop
        .clone();
    stop.store(true, Ordering::Relaxed);
    (solver, end(&state).await)
}

/// A part at a time the card takes no locks. For one that comes while it solves
/// it goes on with the tree whole.
#[cfg(feature = "card")]
#[tokio::test]
async fn a_solve_in_parts_goes_on_whole_for_a_lock() {
    let (solver, st) = changed_in_parts(|s| {
        let freqs = vec![0.9, 0.05, 0.05];
        s.lock_node(&[], LockMode::Range { freqs }, "x".into())
            .unwrap();
    })
    .await;
    assert!(st.gpu && st.state == "stopped", "{}", st.gpu_note);
    assert_shown_is_real(&solver, &st);
}

/// "Trust the read" takes more memory than a lock: the processor goes on.
#[cfg(feature = "card")]
#[tokio::test]
async fn a_solve_in_parts_leaves_the_card_where_it_does_not_fit_whole() {
    let (solver, st) = changed_in_parts(|s| {
        s.lock_profile(1, &station(), Some(1)).unwrap();
        s.set_trust(Some(0.5)).unwrap();
    })
    .await;
    assert!(!st.gpu && st.gpu_note.contains("whole"), "{}", st.gpu_note);
    assert_shown_is_real(&solver, &st);
}
