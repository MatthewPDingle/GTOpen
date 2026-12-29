//! Real card only. Run serially. Time the entire menu (build, upload,
//! rounds, checks, download, CPU readout) from the same parent ranges.
use std::time::Instant;

use super::*;
use crate::resize::{build, menus_of, run, Decision, Request, ResizeState};
use solver::{
    cfr::Algorithm,
    multiway::{
        gpu::{MwGpuOptions, MwGpuSolver, SmallNumbers},
        resize::MwResized,
        MwSolver, MwSpot, MwSpotConfig,
    },
    parse_sizes,
    query::PostflopStats,
    LockMode, PathStep, Solver, Spot, SpotConfig, Storage,
};

fn act(index: usize) -> PathStep {
    PathStep::Action { index }
}

fn hu(board: &str, path: &[PathStep], model: bool) -> Decision {
    let mut c: SpotConfig =
        serde_json::from_str(include_str!("../../../../../bench_spot.json")).unwrap();
    c.board = board.into();
    c.tree.effective_stack = 240.;
    let flop = board.len() == 6;
    if flop {
        c.tree.max_raises = 0;
        c.tree.add_allin = false;
    } else {
        for sizes in [&mut c.tree.oop, &mut c.tree.ip] {
            sizes[2].bet = parse_sizes("33 75 125").unwrap();
            sizes[2].raise = parse_sizes("50 a").unwrap();
        }
    }
    let mut s = Solver::with_storage(Arc::new(Spot::new(c).unwrap()), Storage::Compressed);
    for _ in 0..3 {
        s.iterate();
    }
    if model {
        let read: PostflopStats = serde_json::from_str(
            r#"{"cbet":[70,54,49],"fold_to_bet":[57,51,48],"raise_bet":11,"donk":15}"#,
        )
        .unwrap();
        s.lock_node(&[act(0), act(1)], LockMode::Freeze, "kept".into())
            .unwrap();
        s.lock_profile(0, &read, Some(1)).unwrap();
        s.set_trust(Some(0.7)).unwrap();
        s.iterate();
    }
    s.ensure_symmetric();
    Decision::Two(Arc::new(s.branch_at(path).unwrap()))
}

fn three(path: &[PathStep]) -> Decision {
    three_with(path, &[])
}

/// The same with a model on each of `seats`.
fn three_with(path: &[PathStep], seats: &[usize]) -> Decision {
    let mut c: MwSpotConfig =
        serde_json::from_str(include_str!("../../../../../bench/multiway/turn_srp.json")).unwrap();
    c.tree.stacks = [360., 220., 300.];
    c.tree.max_raises = 1;
    let mut s = MwSolver::new(Arc::new(MwSpot::new(c).unwrap()), Storage::Compressed);
    for _ in 0..3 {
        s.iterate();
    }
    for &p in seats {
        let read: PostflopStats = serde_json::from_str(
            r#"{"cbet":[70,54,49],"fold_to_bet":[57,51,48],"raise_bet":11,"donk":15}"#,
        )
        .unwrap();
        s.lock_profile(p, &read, Some(2)).unwrap();
        s.iterate();
    }
    s.ensure_symmetric();
    Decision::Three(Arc::new(s.branch_at(path).unwrap()))
}

/// The last player's bet after two checks from players with a model.
fn three_models(storage: Storage) -> MwResized {
    let Decision::Three(b) = three_with(&[act(0), act(0)], &[0, 1]) else {
        unreachable!()
    };
    let sizes = parse_sizes("33 75 100").unwrap();
    b.solver(b.spot(Some(&sizes), None).unwrap(), storage)
}

fn make(b: &Decision, menu: &str) -> Game {
    let tree = build(b, Some(&parse_sizes(menu).unwrap()), 4000.).unwrap();
    (tree.start)()
}

fn info(game: &Game) -> (u64, u32) {
    match game {
        Game::Two(r) => (
            r.solver.spot.tree.data_size.iter().sum(),
            r.solver.iteration,
        ),
        Game::Three(r) => (
            r.solver.spot.tree.data_size.iter().sum(),
            r.solver.iteration,
        ),
    }
}

#[derive(Debug)]
struct ResultRow {
    secs: f64,
    ev: f64,
    gap: f64,
    shares: Vec<f64>,
}

fn measure(b: &Decision, menu: &str, card: bool, auto: bool) -> ResultRow {
    let (player, pot, model) = b.about();
    let stop = Arc::new(AtomicBool::new(false));
    let checked = std::cell::Cell::new(f64::INFINITY);
    let solve = Run {
        pot,
        spare_mb: 4000.,
        wanted: true,
        going: &|| true,
        stop: &stop,
        watch: &|pct| checked.set(pct),
    };
    let start = Instant::now();
    let mut g = make(b, menu);
    let pass = |g: &mut Game| {
        checked.set(f64::INFINITY);
        if auto {
            assert_eq!(
                solve.menu(g).unwrap(),
                Some(card),
                "wrong device or a fallback"
            );
        } else if card {
            assert!(solve.card(g).unwrap());
        } else {
            assert!(solve.cpu(g).unwrap());
        }
        assert!(
            checked.get() <= TARGET,
            "did not converge: {}%",
            checked.get()
        );
    };
    pass(&mut g);
    if model {
        assert!(g.apply_model().unwrap());
        pass(&mut g);
    }
    let (ev, gap) = g.value(player as usize).unwrap();
    let shares = g.bets().unwrap().freqs;
    let (entries, rounds) = info(&g);
    let secs = start.elapsed().as_secs_f64();
    let result = ResultRow {
        secs,
        ev,
        gap,
        shares,
    };
    println!("card={card} auto={auto} entries={entries} rounds={rounds} menu={menu} pot={pot} {result:?}");
    assert!(rounds > 0 && result.ev.is_finite() && result.gap.is_finite());
    assert!(result.shares.iter().all(|f| f.is_finite()));
    result
}

fn compare(b: &Decision, cpu: &ResultRow, gpu: &ResultRow) {
    let (_, pot, model) = b.about();
    assert_eq!(cpu.shares.len(), gpu.shares.len());
    let off = (cpu.ev - gpu.ev).abs() / pot;
    let share = cpu
        .shares
        .iter()
        .zip(&gpu.shares)
        .map(|(a, b)| (a - b).abs())
        .fold(0., f64::max);
    println!(
        "EV difference {:.6}% pot, largest bet share difference {:.4} pp",
        off * 100.,
        share * 100.
    );
    // Under partial trust, `Worth.gap` reports convergence of the trust game
    // rather than the structural hedge cost, so both devices must meet TARGET.
    assert!(
        cpu.gap.max(gpu.gap) / pot * 100. < TARGET + 0.01,
        "gap exceeded TARGET (model={model}): cpu={} gpu={} pot={pot}",
        cpu.gap,
        gpu.gap
    );
    assert!(off < 2. * TARGET / 100., "{cpu:?} vs {gpu:?}");
    // The card and processor can break near-indifferences differently.
    assert!(share < 0.06, "{cpu:?} vs {gpu:?}");
}

#[test]
#[ignore = "real CUDA card, serial"]
fn middle_of_a_street_and_player_model() {
    for (b, menu) in [
        (hu("Ks7h2d5c", &[act(1)], false), "2.5x"),
        (hu("Ks7h2d5c", &[act(0)], true), "50 75 100"),
        (three(&[act(1), act(0)]), "2.5x"),
        (three_with(&[act(0), act(0)], &[1]), "33 75"),
        (three_with(&[act(0), act(0)], &[0, 1]), "33 75"),
    ] {
        let cpu = measure(&b, menu, false, false);
        let gpu = measure(&b, menu, true, false);
        compare(&b, &cpu, &gpu);
    }
}

#[test]
#[ignore = "real CUDA card, serial"]
fn stop_leaves_no_partial_readback() {
    for (b, menu) in [
        (hu("Ks7h2d5c", &[act(0)], false), "25 50 75 100 125"),
        (three(&[act(0), act(0)]), "33 75 100"),
    ] {
        let mut game = make(&b, menu);
        assert!(worthwhile(&game));
        let stop = Arc::new(AtomicBool::new(false));
        let watch = |_: f64| stop.store(true, Ordering::Relaxed);
        let run = Run {
            pot: b.about().1,
            spare_mb: 4000.,
            wanted: true,
            going: &|| true,
            stop: &stop,
            watch: &watch,
        };
        assert!(!run.card(&mut game).unwrap());
        assert!(stop.load(Ordering::Relaxed));
        assert_eq!(info(&game).1, 0);
        assert!(!crate::card::in_use());
    }
}

/// Run this one again with SOLVER_GPU=0 and with SOLVER_GPU_MEM_MB=1.
/// Check the completed rows, including a model's second pass, rather than
/// just the heuristic that says the card should be tried.
#[test]
#[ignore = "real card, serial, or test CPU fallback"]
fn device_of_finished_rows() {
    let expect_gpu = crate::gpu_enabled() && crate::gpu_manual_mb() != Some(1);
    for (branch, menu) in [
        (hu("Ks7h2d", &[act(0)], true), "25 33"),
        (three(&[act(0), act(0)]), "33 75 100"),
        (three_with(&[act(0), act(0)], &[0, 1]), "33 75 100"),
    ] {
        let state = ResizeState::default();
        let stop = Arc::new(AtomicBool::new(false));
        let menus = menus_of(&[menu.into()]).unwrap();
        let first = build(&branch, Some(&menus[0].1), 4000.).unwrap();
        let request = Request {
            state: &state,
            id: 1,
            wanted: true,
            going: &|| true,
            stop: &stop,
        };
        state.newest.store(1, Ordering::SeqCst);
        state.job.lock().unwrap().status.id = 1;
        run(&request, &branch, &menus, 0., first).unwrap();
        let job = state.job.lock().unwrap();
        assert_eq!(job.status.rows.len(), 1);
        let row = &job.status.rows[0];
        println!(
            "{} gpu={} EV={} gap={} {:?}",
            row.menu, row.gpu, row.ev, row.gap, row.bets.freqs
        );
        let compact_model = branch.about().2
            && crate::batch_storage_policy() == crate::StoragePolicy::Fixed(Storage::Compressed);
        assert_eq!(row.gpu, expect_gpu && !compact_model);
        assert!(row.ev.is_finite() && row.gap.is_finite());
        let g = job.kept[0].as_deref().unwrap();
        assert!(worthwhile(g));
        assert_eq!(job.status.answering, branch.about().2);
        match g {
            Game::Two(r) => {
                assert_eq!(r.solver.trust(), Some(0.7));
                let idx = r.solver.walk_path(&[act(2)]).unwrap().node_idx;
                assert_eq!(r.solver.lock_labels[&idx], "kept");
                assert!(r.view(&[act(1)]).unwrap().locked);
            }
            Game::Three(r) => {
                let held = r.solver.profile_lock_counts().map(|n| n > 0);
                let on = branch.about().2;
                assert_eq!(held, [on, on, false]);
                assert_eq!(r.view(&[act(1)]).unwrap().locked, on);
            }
        }
        assert!(!crate::card::in_use());
    }
}

#[test]
#[ignore = "real CUDA card, serial timing"]
fn resize_timing() {
    let stats = |t: &[f64]| {
        let sum = t.iter().sum::<f64>();
        let mean = sum / t.len() as f64;
        let lo = t.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = t.iter().copied().fold(0., f64::max);
        let sd = (t.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / t.len() as f64).sqrt();
        (mean, lo, hi, sd, sum)
    };
    for (name, b, menu) in [
        ("hu-flop-ip", hu("Ks7h2d", &[act(0)], false), "50"),
        (
            "hu-turn-ip",
            hu("Ks7h2d5c", &[act(0)], false),
            "25 50 75 100 125",
        ),
        (
            "hu-turn-model",
            hu("Ks7h2d5c", &[act(0)], true),
            "50 75 100",
        ),
        ("mw-turn-btn", three(&[act(0), act(0)]), "33 75 100"),
        ("mw-turn-one", three(&[act(0), act(0)]), "75"),
        ("hu-turn-raise", hu("Ks7h2d5c", &[act(1)], false), "2.5x"),
        ("mw-turn-raise", three(&[act(1), act(0)]), "2.5x"),
    ] {
        let g = make(&b, menu);
        let auto = worthwhile(&g);
        println!("{name} entries={} auto_gpu={auto}", info(&g).0);
        drop(g);
        let (mut cpu, mut gpu) = (Vec::new(), Vec::new());
        // Alternate first device. Force the card only for the small controls.
        for i in 0..6 {
            let time = |card| measure(&b, menu, card, card && auto);
            let (a, both) = if i % 2 == 0 {
                (time(false), time(true))
            } else {
                let on_card = time(true);
                (time(false), on_card)
            };
            compare(&b, &a, &both);
            cpu.push(a.secs);
            gpu.push(both.secs);
        }
        let (c, g) = (stats(&cpu), stats(&gpu));
        println!(
            "{name} n={} seconds (mean, min, max, sd, sum): CPU {c:?}, GPU {g:?}, ratio {:.3}x",
            cpu.len(),
            c.0 / g.0
        );
    }
}

#[test]
fn a_compressed_model_uses_the_same_baseline_on_both_builds() {
    let Decision::Two(b) = hu("Ks7h2d5c", &[act(0)], true) else {
        unreachable!()
    };
    let spot = b
        .spot(Some(&parse_sizes("50 75 100").unwrap()), None)
        .unwrap();
    let mut game = Game::Two(Box::new(b.solver(spot, Storage::Compressed)));
    assert!(!worthwhile(&game));
    let Game::Two(r) = &mut game else {
        unreachable!()
    };
    r.solver.iterate();
    assert!(r.apply_model().unwrap());
    assert!(worthwhile(&game));

    // the same with three players, two of them with a model
    let mut game = Game::Three(Box::new(three_models(Storage::Compressed)));
    assert!(!worthwhile(&game));
    let Game::Three(r) = &mut game else {
        unreachable!()
    };
    r.solver.iterate();
    assert!(r.apply_model().unwrap());
    assert!(worthwhile(&game));
    let full = Game::Three(Box::new(three_models(Storage::F32)));
    assert!(worthwhile(&full), "in full numbers the card can learn it");
}

/// The card goes over to 16 bits by itself when a three-player solve does not
/// fit in full numbers. The play that the models read must not.
#[test]
fn the_card_keeps_full_numbers_for_the_play_a_model_reads() {
    let mut r = three_models(Storage::F32);
    let opts = three_options(&r, Some(7));
    assert_eq!(opts.storage, Some(Storage::F32));
    assert_eq!(opts.small, SmallNumbers::Never);
    assert_eq!(opts.budget_bytes, Some(7));
    r.solver.iterate();
    let game = Game::Three(Box::new(r));
    let before = download_mb(&game);
    let Game::Three(mut r) = game else {
        unreachable!()
    };
    assert!(r.apply_model().unwrap());
    let opts = three_options(&r, None);
    assert_eq!((opts.storage, opts.budget_bytes), (None, None));
    assert_eq!(opts.small, SmallNumbers::ToFit);
    // the way back has the locks twice: in the card's solver and in its copy
    let locks: usize = r.solver.locks.values().map(Vec::len).sum();
    assert!(locks > 0);
    let after = download_mb(&Game::Three(r));
    assert!((after - before - 2.0 * locks as f64 * 4.0 / 1e6).abs() < 1e-6);
}

/// With room for 16 bits alone, the first pass is refused by the card and the
/// processor does it; the answer to the models still goes to the card.
#[test]
#[ignore = "real card, serial"]
fn a_card_without_room_for_full_numbers_leaves_the_first_pass() {
    solver::gpu::ensure_cuda().unwrap();
    let mut r = three_models(Storage::F32);
    let by_itself = |r: &MwResized, budget: u64| {
        let opts = MwGpuOptions {
            budget_bytes: Some(budget),
            ..Default::default()
        };
        MwGpuSolver::from_solver_with(&r.solver, &opts).map(|g| g.storage)
    };
    // the most memory with which it takes 16 bits
    let (mut lo, mut hi) = (0, 2_000_000_000);
    assert_eq!(by_itself(&r, hi), Ok(Storage::F32));
    while hi - lo > 1_000_000 {
        let mid = (lo + hi) / 2;
        match by_itself(&r, mid) {
            Ok(Storage::F32) => hi = mid,
            _ => lo = mid,
        }
    }
    assert_eq!(by_itself(&r, lo), Ok(Storage::Compressed), "at {lo} bytes");
    let taken = |r: &MwResized| {
        let opts = three_options(r, Some(lo));
        MwGpuSolver::from_solver_with(&r.solver, &opts).map(|g| g.storage)
    };
    let refused = taken(&r).unwrap_err();
    println!("with {lo} bytes: {refused}");
    r.solver.iterate();
    assert!(r.apply_model().unwrap());
    assert_eq!(taken(&r), Ok(Storage::Compressed));
}

#[test]
fn short_trees_rivers_and_predictive_cfr_stay_on_the_processor() {
    let river = hu("Ks7h2d5c8h", &[act(0)], false);
    assert!(!worthwhile(&make(&river, "25 75")));
    let turn = hu("Ks7h2d5c", &[act(1)], false);
    assert!(!worthwhile(&make(&turn, "2.5x")));
    let turn = hu("Ks7h2d5c", &[act(0)], false);
    assert!(worthwhile(&make(&turn, "25 50 75 100 125")));
    let turn = three(&[act(1), act(0)]);
    assert!(!worthwhile(&make(&turn, "2.5x")));
    let flop = hu("Ks7h2d", &[act(0)], false);
    let mut g = make(&flop, "50");
    assert!(worthwhile(&g));
    if let Game::Two(r) = &mut g {
        r.solver.algo = Algorithm::PcfrPlus;
    }
    assert!(!worthwhile(&g));
    let turn = three(&[act(0), act(0)]);
    let mut g = make(&turn, "33 75 100");
    assert!(worthwhile(&g));
    let stop = Arc::new(AtomicBool::new(false));
    let bg = Run {
        pot: turn.about().1,
        spare_mb: 4000.,
        wanted: false,
        going: &|| true,
        stop: &stop,
        watch: &|_| {},
    };
    assert!(
        !bg.should_use_card(&g),
        "background prefetch must stay on CPU"
    );
    if let Game::Three(r) = &mut g {
        r.solver.algo = Algorithm::PcfrPlus;
    }
    assert!(!worthwhile(&g));
}
