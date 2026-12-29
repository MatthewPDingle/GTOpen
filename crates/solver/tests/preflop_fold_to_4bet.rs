//! An opening range and a 3-betting range have different denominators.
//! Exercise real actions in the tree, including HERO's unforced decisions.
use solver::preflop::{
    equity::{class_index, EquityTable, NUM_CLASSES},
    HudStats, PreflopConfig, PreflopSolver, SeatProfile,
};
use std::sync::{Arc, OnceLock};

fn game() -> PreflopSolver {
    static EQ: OnceLock<Arc<EquityTable>> = OnceLock::new();
    let eq = EQ.get_or_init(|| {
        Arc::new(EquityTable::load_or_build_exact(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../cache/preflop_eq169_exact.bin"
        )))
    });
    let cfg: PreflopConfig = serde_json::from_str(
        r#"{"positions":["SB","BB"],"stack":100,"posts":[0.5,1],"limp":false,
            "open_raises":[2.5],"raise_mults":[3.0],"fourbet_mults":[2.4],
            "max_raises":4,"add_allin":false,"realization":"raw"}"#,
    )
    .unwrap();
    let mut s = PreflopSolver::new(cfg, eq.clone()).unwrap();
    s.iterate();
    s
}

/// The profile with one answer to every size, as those saved before 1.121.0 have:
/// its numbers then come out exactly. How they move with the size is tested in
/// `preflop_price.rs`.
fn alike(mut profile: SeatProfile) -> SeatProfile {
    let response = profile.response.as_mut().unwrap();
    response.usual_prices.clear();
    profile
}

fn legacy_stats() -> HudStats {
    serde_json::from_str(
        r#"{"vpip":42,"pfr":38,"threebet":12,"fold_to_3bet":35,"squeeze":10,
           "fourbet":10,"cont_vs_raise":45,"cont_squeeze":30,"flatten":0.2,"raise_size":"min"}"#,
    )
    .unwrap()
}

#[test]
fn legacy_shared_range_matches_v199_bit_for_bit() {
    let mut s = game();
    let stats = legacy_stats();
    assert_eq!(stats.fold_to_4bet, None);
    let profiles = (0..2)
        .map(|seat| {
            let (p, implied) = s.generate_profile(seat, &stats, "legacy").unwrap();
            let saved = serde_json::to_value(alike(p)).unwrap();
            let response = &saved["response"];
            assert!(response.get("usual_prices").is_none());
            assert!(response["source_stats"].get("fold_to_4bet").is_none());
            assert!(response.get("vs_4bet").is_none());
            assert_eq!(implied.cont_vs_4bet, None);
            Some(serde_json::from_value::<SeatProfile>(saved).unwrap())
        })
        .collect();
    s.set_table(vec![false; 2], profiles).unwrap();
    // FNV-1a of all per-hand, per-action f32 bytes at each decision, recorded
    // independently on master 579e687ec with the fixture above.
    for (path, expected) in [
        (&[][..], 0xa344748060422ff2),
        (&[1], 0x100084db653d9c2f),
        (&[1, 2], 0x1d37c7d828bd3d14),
        (&[1, 2, 2], 0xb72c2f4486602b1b),
        (&[1, 2, 2, 2], 0x3f144b7a8e8a7e29),
    ] {
        let sigma = s.average_strategy(s.walk(path).unwrap().0);
        let hash = sigma
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .fold(0xcbf29ce484222325u64, |h, byte| {
                (h ^ byte as u64).wrapping_mul(0x100000001b3)
            });
        assert_eq!(hash, expected, "legacy strategy changed at {path:?}");
    }
    // A legacy user may have painted this chart since generating it. A
    // missing or null override must reuse the chart, including those edits.
    let mut saved = serde_json::to_value(&s.seat_profiles).unwrap();
    saved[1]["response"]["source_stats"]["fold_to_4bet"] = serde_json::Value::Null;
    saved[1]["buckets"][4]["call"] = serde_json::json!(vec![0.25; NUM_CLASSES]);
    saved[1]["buckets"][4]["raise"] = serde_json::json!(vec![0.0; NUM_CLASSES]);
    s.set_table(vec![false; 2], serde_json::from_value(saved).unwrap())
        .unwrap();
    assert!((freq(&s, &[1, 2, 2], "fold") - 0.75).abs() < 1e-6);
}

#[test]
fn every_player_type_comes_with_a_fold_to_4bet() {
    let s = game();
    for a in solver::preflop::archetypes_all() {
        // Ignition's answers to a re-raise are measured hand by hand instead
        if a.name.contains("Ignition") {
            continue;
        }
        let fold = a.stats.fold_to_4bet.unwrap_or_else(|| panic!("{}", a.name));
        let (p, imp) = s.generate_profile(1, &a.stats, &a.name).unwrap();
        assert!(p.response.unwrap().vs_4bet.is_some(), "{}", a.name);
        assert!(
            (imp.cont_vs_4bet.unwrap() - (100.0 - fold)).abs() < 1e-3,
            "{}",
            a.name
        );
    }
}

#[test]
fn ace_king_stays_and_the_small_pairs_go() {
    let s = game();
    let stays = |vpip: f64, pfr: f64, threebet: f64, fold: f64| {
        let mut stats = legacy_stats();
        (stats.vpip, stats.pfr, stats.threebet) = (vpip, pfr, threebet);
        stats.cont_vs_raise = Some(20.0);
        stats.fold_to_4bet = Some(fold);
        let (p, _) = s.generate_profile(1, &stats, "BB").unwrap();
        let p = p.response.unwrap().vs_4bet.unwrap();
        move |hi: u8, lo: u8, suited: bool| {
            let h = class_index(hi, lo, suited);
            p.call[h] + p.raise[h] + p.jam[h]
        }
    };
    // Of the hands each 3-bets: a nit gives up TT before AKs, a regular the
    // middle pairs before any AK.
    let nit = stays(10.5, 7.1, 3.0, 35.0);
    let reg = stays(22.0, 18.0, 8.0, 50.0);
    for (hand, kept) in [
        (nit(12, 11, true), true),
        (nit(8, 8, false), false),
        (reg(12, 11, true), true),
        (reg(12, 11, false), true),
        (reg(5, 5, false), false),
        (reg(10, 9, true), false),
    ] {
        assert_eq!(hand > 0.99, kept, "{hand}");
        assert_eq!(hand < 0.01, !kept, "{hand}");
    }
}

fn freq(s: &PreflopSolver, path: &[usize], kind: &str) -> f64 {
    let view = s.node_view(path).unwrap();
    view.actions.iter().find(|a| a.kind == kind).unwrap().freq as f64
}

#[test]
fn separate_folds_are_conditional_on_the_actual_raises() {
    for fold in [0.0, 20.0, 75.0, 100.0] {
        let mut s = game();
        let mut stats = legacy_stats();
        stats.fold_to_4bet = Some(fold);
        let (sb, _) = s.generate_profile(0, &stats, "SB").unwrap();
        let (bb, imp) = s.generate_profile(1, &stats, "BB").unwrap();
        assert!((imp.cont_vs_4bet.unwrap() - (100.0 - fold)).abs() < 1e-4);
        s.set_table(vec![false; 2], vec![Some(alike(sb)), Some(alike(bb))])
            .unwrap();
        let opener = freq(&s, &[1, 2], "fold");
        let three_bettor = freq(&s, &[1, 2, 2], "fold");
        eprintln!("target {fold}%: SB vs 3-bet {opener:.6}, BB vs 4-bet {three_bettor:.6}");
        assert!((opener - 0.35).abs() < 1e-6);
        assert!((freq(&s, &[1], "raise") - 0.12).abs() < 1e-6);
        assert!((freq(&s, &[1, 2], "raise") - 0.10).abs() < 1e-6);
        assert!((three_bettor - fold / 100.0).abs() < 1e-6);
        for path in [&[1, 2, 2][..], &[1, 2, 2, 2]] {
            let idx = s.walk(path).unwrap().0;
            let ev = s.node_model_evidence(idx, None).unwrap();
            assert_eq!(ev.policy_key.as_deref(), Some("vs_4bet"));
        }
    }
}

fn four_handed() -> PreflopSolver {
    let hu = game();
    let mut cfg = hu.cfg;
    cfg.positions = vec!["CO".into(), "BTN".into(), "SB".into(), "BB".into()];
    cfg.posts = vec![0.0, 0.0, 0.5, 1.0];
    let mut s = PreflopSolver::new(cfg, hu.eq).unwrap();
    s.set_multiway_equity_model("legacy_product").unwrap();
    s.iterate();
    s
}

fn actions(s: &PreflopSolver, line: &str) -> Vec<usize> {
    let mut node = 0;
    line.split_whitespace()
        .map(|kind| {
            let a = s.nodes[node]
                .actions
                .iter()
                .position(|a| a.kind == kind)
                .unwrap();
            node = s.child(node, a);
            a
        })
        .collect()
}

#[test]
fn ordinary_three_bets_and_squeezes_count_in_proportion_to_their_reach() {
    let mut s = four_handed();
    let mut stats = legacy_stats();
    stats.squeeze = 4.5;
    stats.fold_to_4bet = Some(75.0);
    // Enumerate SB's opportunities independently of the generator. CO or
    // BTN can open alone. Only CO can open with a caller ahead of SB.
    let reach = |line| s.node_view(&actions(&s, line)).unwrap().branch_probability;
    let normal = (reach("raise fold") + reach("fold raise")) * stats.threebet / 100.0;
    let squeeze = reach("raise call") * stats.squeeze / 100.0;
    assert!(normal > squeeze && squeeze > 0.0);
    let (sb, _) = s.generate_profile(2, &stats, "SB").unwrap();
    s.set_table(vec![false; 4], vec![None, None, Some(alike(sb)), None])
        .unwrap();
    let fold = |line| freq(&s, &actions(&s, line), "fold");
    let f3 = fold("raise fold raise fold raise");
    let fs = fold("raise call raise fold raise fold");
    let overall = (normal * f3 + squeeze * fs) / (normal + squeeze);
    assert!(f3 > fs + 0.01, "regular {f3}, squeeze {fs}");
    assert!((overall - 0.75).abs() < 1e-6, "{overall}");
}

#[test]
fn same_seat_opens_three_bets_and_squeezes_without_changing_cold_or_called_play() {
    let mut s = four_handed();
    let mut stats = legacy_stats();
    stats.squeeze = stats.threebet;
    stats.cont_squeeze = stats.cont_vs_raise;
    stats.fold_to_4bet = Some(75.0);
    let (mut p, _) = s.generate_profile(2, &stats, "SB").unwrap();
    let mut cold = p.buckets[4].clone().unwrap();
    cold.call.fill(1.0);
    cold.raise.fill(0.0);
    p.response.as_mut().unwrap().cold_reraise = Some(cold);
    s.set_table(vec![false; 4], vec![Some(alike(p)); 4])
        .unwrap();
    let path = |line| actions(&s, line);
    for (line, fold) in [
        ("fold fold raise raise", 0.35),
        ("raise fold raise fold raise", 0.75),
        ("raise call raise fold raise fold", 0.75),
    ] {
        let path = path(line);
        assert_eq!(s.nodes[s.walk(&path).unwrap().0].actor, 2);
        assert!((freq(&s, &path, "fold") - fold).abs() < 1e-6, "{line}");
    }
    // At the same raise depth, BB has not entered and BTN has only called.
    for (line, key) in [
        ("raise raise raise", "cold_reraise"),
        ("raise call raise raise fold", "reraise"),
    ] {
        let idx = s.walk(&path(line)).unwrap().0;
        assert_eq!(
            s.node_model_evidence(idx, None)
                .unwrap()
                .policy_key
                .as_deref(),
            Some(key)
        );
        if key == "cold_reraise" {
            assert!((freq(&s, &path(line), "call") - 1.0).abs() < 1e-6);
        } else {
            let opener = s.walk(&path("fold fold raise raise")).unwrap().0;
            assert_eq!(s.average_strategy(idx), s.average_strategy(opener));
        }
    }
}

#[test]
fn saved_range_respects_adaptive_and_point_lock_precedence() {
    let mut s = game();
    let path = &[1, 2, 2];
    let mut stats = legacy_stats();
    stats.fold_to_4bet = Some(75.0);
    let mut bb = alike(s.generate_profile(1, &stats, "BB").unwrap().0);
    s.set_table(vec![false; 2], vec![None, Some(bb.clone())])
        .unwrap();
    let file = std::env::temp_dir().join(format!("gtopen_f4b_{}.gtop", std::process::id()));
    let file = file.to_str().unwrap();
    s.save_game(file).unwrap();
    let mut loaded = PreflopSolver::load_game(file, s.eq.clone()).unwrap();
    std::fs::remove_file(file).unwrap();
    assert!((freq(&loaded, path, "fold") - 0.75).abs() < 1e-6);
    let response = bb.response.as_mut().unwrap();
    response.adaptive_from = Some(0.15); // 18 bb is above the 15 bb threshold
    let mut lock = response.vs_4bet.clone().unwrap();
    lock.raise.fill(0.0);
    lock.call.fill(1.0);
    loaded
        .set_table(vec![false; 2], vec![None, Some(bb)])
        .unwrap();
    let idx = loaded.walk(path).unwrap().0;
    let sigma = loaded.average_strategy(idx);
    assert!(sigma.iter().all(|v| *v > 0.0 && *v < 1.0));
    loaded.iterate();
    loaded.lock_point(path, Some(lock)).unwrap();
    assert!((freq(&loaded, path, "call") - 1.0).abs() < 1e-6);
}

#[test]
fn fold_to_4bet_validation_is_transactional() {
    let mut s = game();
    let mut stats = legacy_stats();
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.01, 100.01] {
        stats.fold_to_4bet = Some(bad);
        let err = s.generate_profile(1, &stats, "bad").unwrap_err();
        assert!(err.contains("fold_to_4bet"), "{err}");
    }
    stats.fold_to_4bet = Some(75.0);
    let (mut p, _) = s.generate_profile(1, &stats, "BB").unwrap();
    let r = p.response.as_mut().unwrap();
    r.source_stats.as_mut().unwrap().fold_to_4bet = Some(-1.0);
    assert!(s
        .set_table(vec![false; 2], vec![None, Some(p.clone())])
        .unwrap_err()
        .contains("fold_to_4bet"));
    let r = p.response.as_mut().unwrap();
    r.source_stats = None;
    r.vs_4bet.as_mut().unwrap().call.pop();
    assert!(s.set_table(vec![false; 2], vec![None, Some(p)]).is_err());
    assert_eq!(s.iteration, 1);
    assert!(s.seat_profiles.iter().all(Option::is_none));
}

fn exploit(fold: f64) -> PreflopSolver {
    let mut s = game();
    let mut stats = legacy_stats();
    stats.fold_to_4bet = Some(fold);
    let (bb, _) = s.generate_profile(1, &stats, "BB").unwrap();
    s.set_table(vec![false; 2], vec![None, Some(bb)]).unwrap();
    s.set_hero(Some(0)).unwrap();
    s
}

fn hero_mix(s: &PreflopSolver) -> (f64, f32) {
    let (idx, reaches) = s.walk(&[1, 2]).unwrap();
    let suited_65 = class_index(4, 3, true);
    let open = s.average_strategy(0)[NUM_CLASSES + suited_65];
    assert!(
        open > 0.5 && reaches[0][suited_65] > 0.0,
        "65s opens {open}"
    );
    let raise = s.nodes[idx]
        .actions
        .iter()
        .position(|a| a.kind == "raise")
        .unwrap();
    (
        freq(s, &[1, 2], "raise"),
        s.average_strategy(idx)[raise * NUM_CLASSES + suited_65],
    )
}

#[test]
fn hero_four_bet_bluffs_more_against_excess_folds() {
    let solve = |fold| {
        let mut s = exploit(fold);
        for _ in 0..100 {
            s.iterate();
        }
        let (raises, bluff) = hero_mix(&s);
        eprintln!(
            "BB folds {fold}%: HERO 4-bets {raises:.6}, 65s {bluff:.6}, EV {:.6} bb",
            s.evs()[0]
        );
        (raises, bluff)
    };
    let low = solve(20.0);
    let high = solve(75.0);
    assert!(high.0 > low.0 + 0.30);
    assert!(high.1 > low.1 + 0.50);
}

#[cfg(feature = "gpu")]
#[test]
fn gpu_hero_responds_to_the_uploaded_four_bet_range() {
    use solver::preflop::gpu::PreflopGpu;
    let solve = |fold| {
        let mut cpu = exploit(fold);
        let mut gs = exploit(fold);
        let mut gpu = PreflopGpu::new(&gs, 4000).expect("gpu init");
        for _ in 0..100 {
            cpu.iterate();
            gpu.iterate(&mut gs).unwrap();
        }
        // Reading a fixed strategy after sync would exercise the CPU selector
        // twice. Check the on-device evaluation and the HERO trained by CUDA.
        let (gaps, evs) = gpu.gaps_and_evs().unwrap();
        let (cpu_gaps, cpu_evs) = cpu.gaps_and_evs();
        gpu.sync_to_cpu(&mut gs).unwrap();
        let (cpu_raises, cpu_bluff) = hero_mix(&cpu);
        let (raises, bluff) = hero_mix(&gs);
        eprintln!("BB folds {fold}%: CPU/CUDA HERO EV {:.8}/{:.8}, 4-bets {cpu_raises:.8}/{raises:.8}, 65s {cpu_bluff:.8}/{bluff:.8}", cpu_evs[0], evs[0]);
        for seat in 0..2 {
            assert!((evs[seat] - cpu_evs[seat]).abs() < 1e-4);
            assert!((gaps[seat] - cpu_gaps[seat]).abs() < 1e-4);
        }
        assert!((raises - cpu_raises).abs() < 1e-4);
        assert!((bluff - cpu_bluff).abs() < 1e-4);
        (evs[0], raises, bluff)
    };
    let low = solve(20.0);
    let high = solve(75.0);
    assert!(high.0 > low.0 + 0.10);
    assert!(high.1 > low.1 + 0.30);
    assert!(high.2 > low.2 + 0.50);
}
