//! Preflop Lab solves on an Apple silicon GPU through the server: which go
//! there, what they report and leave, and a GPU that fails on the way.
use super::*;
use solver::preflop::{equity::EquityTable, PreflopSolver};

/// The solve, by its status, whose GPU fails after a round.
static BREAKS: Mutex<Option<(Arc<Mutex<PreflopStatus>>, u32)>> = Mutex::new(None);

/// The solve that finds the GPU's memory taken.
static FULL: Mutex<Option<Arc<Mutex<PreflopStatus>>>> = Mutex::new(None);

pub(crate) fn full(status: &Mutex<PreflopStatus>) -> bool {
    let full = lock_unpoisoned(&FULL);
    full.as_ref().is_some_and(|s| std::ptr::eq(&**s, status))
}

pub(crate) fn breaks(status: &Mutex<PreflopStatus>, round: u32) -> bool {
    let breaks = lock_unpoisoned(&BREAKS);
    (breaks.as_ref()).is_some_and(|(s, at)| std::ptr::eq(&**s, status) && *at == round)
}

/// A new game with the Lab's own settings for three seats, and whatever
/// `changes` says.
fn build(changes: serde_json::Value) -> Arc<AppState> {
    static EQ: std::sync::OnceLock<Arc<EquityTable>> = std::sync::OnceLock::new();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../cache/preflop_eq169_exact.bin"
    );
    let eq = EQ.get_or_init(|| Arc::new(EquityTable::load_or_build_exact(path)));
    let mut config = serde_json::json!({
        "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 40.0, "limp": true,
        "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3, "allin_threshold": 0.3,
        "add_allin": true, "rake_pct": 5.0, "rake_cap": 3.0, "realization": "leafnet",
        "leaf_net": "v4", "leaf_net_3p": "v1", "card_removal": true, "folded_cards": true
    });
    for (key, value) in changes.as_object().unwrap() {
        config[key] = value.clone();
    }
    let s = PreflopSolver::new(serde_json::from_value(config).unwrap(), eq.clone()).unwrap();
    assert!(s.realization_note.is_empty(), "{}", s.realization_note);
    let status = PreflopStatus {
        state: "idle".into(),
        size: Some(PfSize::of(&s)),
        ..Default::default()
    };
    let state = Arc::new(AppState::default());
    *lock_unpoisoned(&state.preflop) = Some(PreflopSession {
        solver: Arc::new(Mutex::new(s)),
        stop: Arc::new(AtomicBool::new(false)),
        abandon: Arc::new(AtomicBool::new(false)),
        status: Arc::new(Mutex::new(status)),
        worker: None,
    });
    state
}

async fn start(state: &Arc<AppState>, request: serde_json::Value) {
    let request = serde_json::from_value(request).unwrap();
    let _ = pf_solve(State(state.clone()), Json(request)).await.unwrap();
}

async fn status(state: &Arc<AppState>) -> PreflopStatus {
    pf_status(State(state.clone())).await.0
}

/// The status once `done` says so.
async fn when(state: &Arc<AppState>, done: impl Fn(&PreflopStatus) -> bool) -> PreflopStatus {
    loop {
        let st = status(state).await;
        if done(&st) {
            return st;
        }
        assert_eq!(st.state, "running", "{} {}", st.error, st.gpu_note);
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
}

async fn end(state: &Arc<AppState>) -> PreflopStatus {
    when(state, |st| st.state != "running").await
}

fn far(a: &[f64], b: &[f64]) -> f64 {
    assert_eq!(a.len(), b.len());
    let apart = a.iter().zip(b).map(|(a, b)| (a - b).abs());
    apart.fold(0.0, f64::max)
}

/// The solve left what the CPU's own nets say of its strategies.
fn assert_priced_by_the_nets(s: &mut PreflopSolver) {
    let corrections = |s: &PreflopSolver| s.leaf_terminals().map(|(.., corr)| corr.to_vec());
    let left = corrections(s);
    s.leaf_settle(true);
    let pairs = left.into_iter().zip(corrections(s));
    for (left, own) in pairs.flat_map(|(left, own)| left.into_iter().zip(own)) {
        assert!((left - own).abs() < 2e-4, "{left}, the CPU says {own}");
    }
}

/// The numbers on show are those of the strategies the solve left, by the CPU.
fn assert_shown_is_real(state: &Arc<AppState>, st: &PreflopStatus) {
    let (solver, ..) = pf_session(state).unwrap();
    let mut s = lock_unpoisoned(&solver);
    let rounds = (st.iteration, st.published_iteration, st.accuracy_iteration);
    assert_eq!(rounds, (s.iteration, s.iteration, Some(s.iteration)));
    let (gaps, evs) = pf_measured_gaps(&mut s);
    assert_priced_by_the_nets(&mut s);
    assert!(far(&gaps, &st.gaps) < 1e-4, "{gaps:?}, shown {:?}", st.gaps);
    assert!(far(&evs, &st.evs) < 1e-4, "{evs:?}, shown {:?}", st.evs);
}

#[tokio::test]
async fn a_game_solves_on_the_gpu_and_goes_on_after_stop() {
    let state = build(serde_json::json!({}));
    let plan = status(&state).await.plan.unwrap();
    assert_eq!((plan.engine, plan.card), ("gpu", "fits"), "{}", plan.reason);
    start(&state, serde_json::json!({"target_gap": 0.02})).await;
    let st = end(&state).await;
    assert!(st.gpu && st.gpu_note.is_empty(), "{}", st.gpu_note);
    assert_eq!((&*st.state, &*st.stop_reason), ("done", "target_reached"));
    assert!(st.gap_total < 0.02);
    assert_shown_is_real(&state, &st);

    // no check comes by itself: STOP asks for the only one
    let first = st.iteration;
    let endless =
        serde_json::json!({"target_gap": 0.0, "check_every": 1_000_000, "iterations": 1_000_000});
    start(&state, endless).await;
    when(&state, |st| st.iteration > first + 70).await;
    let _ = pf_stop(State(state.clone()), Query(PfExpected { expected: None })).await;
    let st = end(&state).await;
    assert!(st.gpu && st.gpu_note.is_empty(), "{}", st.gpu_note);
    assert_eq!((&*st.state, &*st.stop_reason), ("stopped", "stopped"));
    assert!(st.iteration > first + 70);
    assert_shown_is_real(&state, &st);
}

/// A lock that changes the game: what was learned goes on counting, but for less,
/// so that the new answer need not outweigh all of it. One that changes nothing
/// leaves the solve as it is.
#[tokio::test]
async fn a_lock_starts_the_averages_again() {
    let state = build(serde_json::json!({}));
    start(&state, serde_json::json!({"target_gap": 0.02})).await;
    let before = end(&state).await.iteration;
    let (solver, ..) = pf_session(&state).unwrap();
    let lock = |policy| {
        let mut s = lock_unpoisoned(&solver);
        s.lock_point(&[], policy).unwrap();
        assert!(s.locks_moved());
    };
    let some = |share: f32| vec![share; 169];
    let wild = solver::preflop::BucketPolicy {
        raise_multiples: Vec::new(),
        raise_sizes: Vec::new(),
        call: some(0.0),
        raise: some(0.5),
        jam: some(0.0),
        raise_size: "max".into(),
    };
    // the button's first decision, as it was solved and then half of all hands
    for (policy, target, from) in [
        (None, 0.05, before),
        (Some(wild), 0.0, solver::warm::WARM_CLOCK),
    ] {
        lock(policy);
        start(
            &state,
            serde_json::json!({"target_gap": target, "iterations": 30}),
        )
        .await;
        let st = end(&state).await;
        assert!(st.gpu && st.gpu_note.is_empty(), "{}", st.gpu_note);
        assert_eq!((&*st.state, st.iteration), ("done", from + 30));
        assert!(!lock_unpoisoned(&solver).locks_moved());
        assert_shown_is_real(&state, &st);
    }
    start(&state, serde_json::json!({"target_gap": 0.02})).await;
    let st = end(&state).await;
    assert!(st.gpu && st.stop_reason == "target_reached");
    assert_shown_is_real(&state, &st);
}

/// A postflop solve that is still stopping has the memory the GPU needs: the
/// solve waits for it and says so. A game for the CPU does not.
#[tokio::test]
async fn a_solve_waits_for_one_that_is_stopping() {
    let small = build(serde_json::json!({"limp": false, "open_raises": [], "max_raises": 1}));
    let state = build(serde_json::json!({}));
    let stopped = Arc::new(AtomicBool::new(false));
    let postflop = card::take(&stopped, || {});
    stopped.store(true, Ordering::Relaxed);
    start(&small, serde_json::json!({"target_gap": 0.02})).await;
    assert_eq!(end(&small).await.state, "done");
    start(&state, serde_json::json!({"target_gap": 0.1})).await;
    let st = when(&state, |st| st.phase == "waiting").await;
    assert_eq!((st.iteration, st.gpu), (0, false));
    drop(postflop);
    let st = end(&state).await;
    assert!(st.gpu && st.gpu_note.is_empty(), "{}", st.gpu_note);
}

/// Whoever browses a running solve sees it move, asked for or not.
#[tokio::test]
async fn a_running_solve_can_be_browsed() {
    for changes in [
        serde_json::json!({"realization": "raw", "leaf_net_3p": null}),
        serde_json::json!({}),
    ] {
        browsed(build(changes)).await;
    }
}

async fn browsed(state: Arc<AppState>) {
    let endless = serde_json::json!({"target_gap": 0.0, "check_every": 1_000_000,
        "iterations": 1_000_000, "early_preview": true});
    start(&state, endless).await;
    let early = when(&state, |st| st.published_iteration >= 2).await;
    let later = when(&state, |st| {
        st.published_iteration > early.published_iteration
    })
    .await;
    assert!(later.gpu && later.accuracy_iteration.is_none());
    let (solver, ..) = pf_session(&state).unwrap();
    assert!(lock_unpoisoned(&solver).iteration >= later.published_iteration);
    // the nets have priced it, for whoever looks as well
    when(&state, |st| st.iteration >= 60).await;
    {
        let s = lock_unpoisoned(&solver);
        let nets = s
            .leaf_terminals()
            .map(|(.., corr)| corr.iter().any(|c| *c != 0.0));
        assert!(nets != Some(false) && nets.is_some() == (s.leaf_refreshes() > 0));
    }
    // the session goes away: no last check
    lock_unpoisoned(&state.preflop).as_ref().unwrap().halt();
    let st = end(&state).await;
    assert_eq!((&*st.state, st.accuracy_iteration), ("stopped", None));
    let mut s = lock_unpoisoned(&solver);
    assert_eq!(s.iteration, st.iteration);
    assert_priced_by_the_nets(&mut s);
}

/// HERO against two players who are what their models say half of the time.
fn set_the_dial(s: &mut PreflopSolver) {
    let stats = solver::preflop::archetypes()[0].1.clone();
    let model = |seat| s.generate_profile(seat, &stats, "x").unwrap().0;
    let models = vec![None, Some(model(1)), Some(model(2))];
    s.set_table(vec![false; 3], models).unwrap();
    s.set_hero(Some(0)).unwrap();
    s.set_trust(Some(0.5)).unwrap();
}

/// Where the GPU runs the leaf nets they run every few rounds. Under the dial
/// the CPU does, and less often.
#[tokio::test]
async fn the_nets_run_as_often_as_it_pays() {
    let state = build(serde_json::json!({}));
    let (solver, ..) = pf_session(&state).unwrap();
    for every in [REFRESH_EVERY, solver::preflop::REFRESH_EVERY_APART] {
        let before = lock_unpoisoned(&solver).leaf_refreshes();
        let rounds = serde_json::json!({"target_gap": 0.0, "iterations": 100});
        start(&state, rounds).await;
        let st = end(&state).await;
        assert!(st.gpu && st.iteration == 100, "{}", st.gpu_note);
        let mut s = lock_unpoisoned(&solver);
        assert_eq!(s.leaf_refreshes() - before, 100 / every);
        set_the_dial(&mut s);
    }
}

#[tokio::test]
async fn the_trust_dial_is_read_on_the_gpu() {
    // (a net prices the finished game a little differently than the solve did)
    let state = build(serde_json::json!({"realization": "raw", "leaf_net_3p": null}));
    start(&state, serde_json::json!({"target_gap": 0.1})).await;
    end(&state).await;
    let (solver, ..) = pf_session(&state).unwrap();
    set_the_dial(&mut lock_unpoisoned(&solver));
    start(
        &state,
        serde_json::json!({"target_gap": 0.0, "iterations": 60}),
    )
    .await;
    let st = end(&state).await;
    assert!(st.gpu && st.gpu_note.is_empty(), "{}", st.gpu_note);
    assert_shown_is_real(&state, &st);
    let of = |r: &solver::preflop::rnr::PfTrustReadout| {
        [
            r.hero_ev_vs_read,
            r.hero_ev_vs_mixture,
            r.hero_ev_vs_adapting,
        ]
    };
    let shown = of(st.trust_readout.as_ref().unwrap());
    let s = lock_unpoisoned(&solver);
    let real = of(&s.trust_readout().unwrap());
    assert!(far(&shown, &real) < 1e-4, "{real:?}, shown {shown:?}");
    // saved as it ended there, it says and plays the same once it is opened
    let file = std::env::temp_dir().join(format!("gtopen-dial-{}.gtop", std::process::id()));
    let path = file.to_str().unwrap();
    s.save_measured(path, st.measured()).unwrap();
    let (back, found) = PreflopSolver::load_measured(path, s.eq.clone()).unwrap();
    std::fs::remove_file(&file).unwrap();
    assert_eq!((back.trust(), back.iteration), (Some(0.5), st.iteration));
    let found = found.unwrap();
    assert!(far(&found.gaps, &st.gaps) < 1e-12);
    assert_eq!(of(&back.trust_readout().unwrap()), real);
}

/// Too small to gain: solved on the CPU, and the page can say so beforehand.
#[tokio::test]
async fn a_small_game_solves_on_the_cpu() {
    let state = build(serde_json::json!({"limp": false, "open_raises": [], "max_raises": 1}));
    let plan = status(&state).await.plan.unwrap();
    assert_eq!((plan.engine, plan.card), ("cpu", "unused"));
    assert!(plan.reason.contains("a game this small"), "{}", plan.reason);
    start(
        &state,
        serde_json::json!({"target_gap": 0.0, "iterations": 10}),
    )
    .await;
    let st = end(&state).await;
    assert_eq!((&*st.state, st.iteration), ("done", 10), "{}", st.error);
    assert!(!st.gpu && st.gpu_note.is_empty(), "{}", st.gpu_note);
    assert_shown_is_real(&state, &st);
}

/// More choices at a decision than the kernels have room for: the CPU's, said
/// before the game is built, after it and again by the solve.
#[tokio::test]
async fn a_game_with_too_many_choices_solves_on_the_cpu() {
    let opens: Vec<f64> = (0..40).map(|i| 2.0 + 0.25 * i as f64).collect();
    let state = build(serde_json::json!({"open_raises": opens, "max_raises": 1,
        "realization": "raw", "leaf_net_3p": null}));
    let plan = status(&state).await.plan.unwrap();
    assert_eq!((plan.engine, plan.card), ("cpu", "unused"));
    assert_eq!(plan.reason, "a decision has more than 32 choices");
    let cfg = lock_unpoisoned(&pf_session(&state).unwrap().0).cfg.clone();
    let est = solver::preflop::estimate_tree(&cfg).unwrap();
    let before = PfSize::before(&cfg, &est).plan();
    assert_eq!((before.card, before.reason), (plan.card, plan.reason));
    start(
        &state,
        serde_json::json!({"target_gap": 0.0, "iterations": 10}),
    )
    .await;
    let st = end(&state).await;
    assert_eq!((&*st.state, st.iteration), ("done", 10), "{}", st.error);
    assert!(!st.gpu);
    let said = "Solving on the CPU: a decision has more than 32 choices.";
    assert_eq!(st.gpu_note, said);
    assert_shown_is_real(&state, &st);
}

/// A game the GPU has no room for when the solve starts: the CPU takes it, and
/// says why.
#[tokio::test]
async fn a_game_that_does_not_fit_solves_on_the_cpu() {
    let state = build(serde_json::json!({"realization": "raw", "leaf_net_3p": null}));
    *lock_unpoisoned(&FULL) = Some(pf_session(&state).unwrap().2);
    start(
        &state,
        serde_json::json!({"target_gap": 0.0, "iterations": 10}),
    )
    .await;
    let st = end(&state).await;
    assert_eq!((&*st.state, st.iteration), ("done", 10), "{}", st.error);
    assert!(!st.gpu);
    assert!(
        st.gpu_note
            .starts_with("Solving on the CPU: the game needs"),
        "{}",
        st.gpu_note
    );
    assert_shown_is_real(&state, &st);
}

/// The CPU goes on from the last strategies it was given, and says so. The
/// second game has asked its nets by then.
#[tokio::test]
async fn a_gpu_that_fails_leaves_the_rest_to_the_cpu() {
    let raw = serde_json::json!({"realization": "raw", "leaf_net_3p": null});
    for (changes, fails) in [(raw, 40), (serde_json::json!({}), 70)] {
        let state = build(changes);
        *lock_unpoisoned(&BREAKS) = Some((pf_session(&state).unwrap().2, fails));
        let request = serde_json::json!({"target_gap": 0.0, "iterations": 100, "check_every": 30});
        start(&state, request).await;
        let st = end(&state).await;
        assert!(!st.gpu);
        let from = st.gpu_note.split_once("from round ").expect(&st.gpu_note).1;
        let from: u32 = from.split(' ').next().unwrap().parse().unwrap();
        assert!((fails - 10..fails).contains(&from), "{}", st.gpu_note);
        // as many rounds as were asked for, and no more
        assert_eq!((&*st.stop_reason, st.iteration), ("iteration_limit", 100));
        assert_shown_is_real(&state, &st);
    }
}

/// One memory for both engines: the page's figure for the RAM has it all.
#[test]
fn the_plan_counts_one_memory() {
    let config: solver::preflop::PreflopConfig = serde_json::from_value(serde_json::json!({
        "positions": ["UTG", "HJ", "CO", "BTN", "SB", "BB"], "stack": 100.0, "limp": true,
        "posts": [0.0, 0.0, 0.0, 0.0, 0.5, 1.0], "open_raises": [2.5], "raise_mults": [3.0],
        "max_raises": 3, "realization": "raw"
    }))
    .unwrap();
    let est = solver::preflop::estimate_tree(&config).unwrap();
    let size = PfSize::before(&config, &est);
    let need = size.gpu_tree_mb;
    assert!(need > size.arena_mb && size.gpu_policy_mb == 0.0);
    let plan = size.plan();
    assert_eq!(
        (plan.engine, plan.gpu_need_mb),
        ("gpu", need),
        "{}",
        plan.reason
    );
    let tree = size.nodes as f64 * PF_TREE_BYTES_PER_NODE / 1e6;
    assert!((plan.ram_mb - (size.arena_mb + tree + need)).abs() < 1e-6);
    assert!(plan.shared && plan.gpu_free_mb <= plan.gpu_total_mb);
    // a game too big for the memory is the CPU's
    let huge = PfSize {
        gpu_tree_mb: 1e6,
        ..size
    };
    let plan = huge.plan();
    assert_eq!((plan.engine, plan.card), ("cpu", "too_big"));
    assert!((plan.ram_mb - (size.arena_mb + tree)).abs() < 1e-6);
}

/// Tables that are in memory already are not counted once more, though no round
/// is behind them: the GPU's solver has read them once, or they got the memory
/// of the game before.
#[test]
fn tables_in_memory_leave_the_gpu_its_room() {
    let state = build(serde_json::json!({}));
    let (solver, ..) = pf_session(&state).unwrap();
    let s = lock_unpoisoned(&solver);
    drop(solver::metal::preflop::MetalPreflop::new(&s).unwrap());
    assert_eq!(s.iteration, 0);
    let size = PfSize::of(&s);
    assert!(
        size.arena_mb > 0.1 && size.copy_mb == 0.0,
        "{} of {} MB",
        size.copy_mb,
        size.arena_mb
    );
}
