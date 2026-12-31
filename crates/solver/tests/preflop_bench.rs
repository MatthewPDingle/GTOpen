//! Manual benchmark for regret-based pruning (not part of the suite):
//! cargo test --release --test preflop_bench -- --ignored --nocapture

use std::{sync::Arc, time::Instant};

use solver::preflop::{equity::EquityTable, PreflopConfig, PreflopSolver};

#[test]
#[ignore]
fn bench_pruning_six_max() {
    let eq = Arc::new(EquityTable::load_or_build("cache/preflop_eq169.bin", 20000));
    let cfg = PreflopConfig {
        bb_ante: 0.0,
        splash: 0.0,
        side_game: None,
        leaf_net: None,
        leaf_net_3p: None,
        leaf_net_icm: None,
        card_removal: false,
        folded_cards: false,
        limper_extra: 0.0,
        caller_extra: 0.0,
        raise_mults_oop: None,
        fourbet_mults_oop: None,
        utg_straddle: false,
        straddle: None,
        positions: vec![
            "UTG".into(),
            "HJ".into(),
            "CO".into(),
            "BTN".into(),
            "SB".into(),
            "BB".into(),
        ],
        stack: 100.0,
        stacks: None,
        posts: vec![0.0, 0.0, 0.0, 0.0, 0.5, 1.0],
        ante: 0.0,
        limp: true,
        open_raises: vec![2.5, 4.0],
        raise_mults: vec![3.0],
        max_raises: 3,
        add_allin: false,
        allin_threshold: 0.85,
        rake_pct: 5.0,
        rake_cap: 3.0,
        no_flop_no_drop: true,
        rake_threebet: false,
        realization: "static".into(),
        call_only_seats: vec![],
        no_cold_call_seats: vec![],
        no_limp_seats: vec![],
        open_raises_by_seat: None,
        fourbet_mults: None,
        fourbet_mults_by_seat: None,
        raise_mults_by_seat: None,
        icm: None,
    };
    for prune in [false, true] {
        let mut s = PreflopSolver::new(cfg.clone(), eq.clone()).unwrap();
        s.prune = prune;
        // warm both runs identically past the pruning warmup
        let warm: u32 = std::env::var("BENCH_WARM")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(40);
        for _ in 0..warm {
            s.iterate();
        }
        let t0 = Instant::now();
        for _ in 0..60 {
            s.iterate();
        }
        let dt = t0.elapsed().as_secs_f64();
        let gaps = s.br_gaps();
        println!(
            "prune={prune}: {:.2} it/s ({:.2}s / 60 iters) · gap_total {:.4}",
            60.0 / dt,
            dt,
            gaps.iter().sum::<f64>()
        );
    }
}
