//! Large-game mode with prizes, side games, different stacks and the trust
//! dial: what it plans, and on the card the same bits as the normal plan.
use super::*;
use crate::preflop::{
    equity::EquityTable, three_way::MODEL, BucketPolicy, PreflopConfig, SeatProfile, NUM_BUCKETS,
};
use serde_json::json;

const CASES: [&str; 8] = [
    "icm",
    "pko",
    "squid",
    "seven",
    "unequal",
    "icm+unequal",
    "dial",
    "icm+unequal+dial",
];

/// Each with every pot of three and more by sample deals, and with those of
/// three by the exact table, as a new game has them.
fn cases() -> impl Iterator<Item = (&'static str, bool)> {
    (CASES.into_iter()).flat_map(|case| [(case, false), (case, true)])
}

fn game(case: &str, exact: bool) -> PreflopSolver {
    static TABLE: std::sync::OnceLock<Arc<EquityTable>> = std::sync::OnceLock::new();
    let mut cfg: PreflopConfig = serde_json::from_value(json!({
        "positions":["CO","BTN","SB","BB"],"posts":[0,0,0.5,1],"stack":30,
        "limp":true,"open_raises":[2.25],"raise_mults":[2.7],"max_raises":3,
        "add_allin":true,"card_removal":case != "squid","realization":"leafnet",
        "leaf_net":"v4","leaf_net_3p":"v1"
    }))
    .unwrap();
    if case.contains("unequal") || matches!(case, "pko" | "squid" | "seven") {
        // A short SB can leave side pots even heads up.
        let sb = if case == "icm+unequal" { 0.75 } else { 18.0 };
        cfg.stacks = Some(vec![30., 8., sb, 30.]);
    }
    if case.starts_with("icm") || case == "pko" {
        let mut prizes = json!({"payouts":[50,30,20]});
        if case == "pko" {
            prizes["bounties"] = json!({"seats":[5,2,6,8],"elsewhere":0,"paid":0.5});
        }
        cfg.icm = Some(serde_json::from_value(prizes).unwrap());
        cfg.leaf_net_icm = Some("v1".into());
    }
    cfg.side_game = match case {
        "squid" => {
            serde_json::from_value(json!({"kind":"squid","amount":2,"held":[0,2,0,1]})).unwrap()
        }
        "seven" => serde_json::from_value(json!({"kind":"seven_deuce","amount":1})).unwrap(),
        _ => None,
    };
    let eq = TABLE.get_or_init(|| Arc::new(EquityTable::build(300)));
    let mut s = PreflopSolver::new(cfg, eq.clone()).unwrap();
    if exact {
        s.set_multiway_equity_model(MODEL).unwrap();
    }
    s.set_leaf_schedule(u32::MAX, Some(0.3));
    if case.contains("dial") {
        let mut profiles = vec![None; s.n];
        for q in [1, 3] {
            let policy: BucketPolicy = serde_json::from_value(json!({
                "call":vec![0.1 * q as f32;NUM_CLASSES],"raise":vec![0.3;NUM_CLASSES],
                "jam":vec![0.1;NUM_CLASSES],"raise_size":"max"
            }))
            .unwrap();
            profiles[q] = Some(SeatProfile {
                name: format!("seat {q}"),
                buckets: vec![Some(policy); NUM_BUCKETS],
                vs_raise_bands: None,
                limp_defense: None,
                postflop: None,
                response: None,
            });
        }
        s.set_table(vec![false; s.n], profiles).unwrap();
        // Hero mode freezes the unprofiled seat at its table average.
        s.iterate();
        s.set_hero(Some(0)).unwrap();
        s.set_trust(Some(0.6)).unwrap();
        assert_eq!(s.trust_seats(), [1, 3]);
    }
    s
}

#[test]
fn prize_tables_and_free_arenas_fit_before_allocating() {
    for (case, exact) in cases() {
        let s = game(case, exact);
        let lists = Lists::build(&s).unwrap();
        assert_eq!(!lists.three.is_empty(), exact, "{case}");
        let plan = Plan::build(&s, &lists, 16).unwrap();
        let fixed = plan.fixed_bytes(&s, &lists).unwrap();
        let least = fixed + plan.least_cdf_bytes(&lists);
        assert!(
            plan.fit(&s, &lists, least - 1, None).unwrap().is_none(),
            "{case}"
        );
        let fit = plan.fit(&s, &lists, least, None).unwrap().unwrap();
        assert_eq!(fit.need_bytes, least, "{case}");
        let paid = s.pays_beyond_chips();
        assert_eq!(lists.prize_bytes > 0, paid);
        assert!(
            lists.prize_bytes >= icm::IcmGpu::bytes(&s) + seven_deuce::SevenDeuceGpu::bytes(&s)
        );
        assert_eq!(plan.sp_terms_max > 0, s.cfg.unequal_stacks(), "{case}");
        assert!(case != "icm+unequal" || lists.sp.count > lists.sp.coupled);
        for i in [0, 1] {
            let count = plan
                .chunks
                .iter()
                .map(|c| c.sp[i].1 as usize)
                .sum::<usize>();
            assert_eq!(
                count,
                [lists.sp.coupled, lists.sp.count - lists.sp.coupled][i]
            );
        }
        assert_eq!(rnr::bytes(&s) > 0, case.contains("dial"));
        assert!(fixed >= plan.tree_bytes(&s, &lists).unwrap() + rnr::bytes(&s));
        let report = large_plan_report(&s, 4000);
        assert_eq!(report["supported"], true, "{case}");
        assert!(report["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["fit"].is_object()));
        let estimate = crate::preflop::estimate_tree(&s.cfg).unwrap();
        if case == "pko" {
            let mut counts = vec![0; 1 << s.n];
            multiway_prices(&s.cfg, crate::preflop::root_state(&s.cfg, s.n), &mut counts);
            let many = |live: u32| live.count_ones() >= 3;
            for nd in (s.nodes.iter()).filter(|nd| nd.kind == KIND_POT_SHARE && many(nd.live)) {
                counts[nd.live as usize] -= 1;
            }
            assert!(counts.iter().all(|&k| k == 0));
            assert_eq!(winner_bound(&s.cfg, 0b1111), 8);
        }
        let before = large_need_of(&s.cfg, &estimate);
        // (it takes every game for a new one)
        assert!(
            before.is_finite() && (!exact || before >= large_tree_need_mb(&s)),
            "{case}"
        );
    }
    // Side games (Squid / StandUp / SeatPrize) allocate split-pot tables too;
    // verify large_need_of never underestimates large_tree_need_mb on a
    // HU-heavy 9-max Squid tree without ICM.
    let sq9: PreflopConfig = serde_json::from_value(json!({
        "positions": ["UTG","UTG1","LJ","HJ","CO","BTN","SB","BB","STR"],
        "posts": [0,0,0,0,0,0,0.5,1,2], "stack": 30,
        "limp": false, "open_raises": [4.5], "raise_mults": [2.5], "max_raises": 4,
        "add_allin": true, "card_removal": false, "realization": "raw",
        "call_only_seats": [0,1,2,3,4,5,6],
        "side_game": {"kind": "squid", "amount": 2, "held": [0,1,0,2,0,1,0,0,1]}
    }))
    .unwrap();
    let sq9_est = crate::preflop::estimate_tree(&sq9).unwrap();
    let mut sq9_solver = PreflopSolver::new(sq9, Arc::new(EquityTable::build(300))).unwrap();
    sq9_solver.set_multiway_equity_model(MODEL).unwrap();
    let before = large_need_of(&sq9_solver.cfg, &sq9_est);
    let after = large_tree_need_mb(&sq9_solver);
    assert!(
        before.is_finite() && before >= after,
        "9-max squid estimate {before} < built {after}"
    );
}

mod on_the_card {
    use super::*;

    fn bits(g: &PreflopGpu, d: &CudaSlice<f32>) -> Vec<u32> {
        g.stream
            .clone_dtoh(d)
            .unwrap()
            .into_iter()
            .map(f32::to_bits)
            .collect()
    }

    fn refresh(g: &mut PreflopGpu, s: &mut PreflopSolver, it: u32) {
        let on_card = s.rnr_active().is_none();
        assert_eq!(g.refresh_leaf_on_gpu(s, it).unwrap(), on_card);
        assert_eq!(g.refresh_leaf3_on_gpu(s, it).unwrap(), on_card);
        if !on_card {
            g.sync_to_cpu(s).unwrap();
            s.iteration = it;
            s.refresh_leaf_values().unwrap();
            s.refresh_leaf3_values().unwrap();
            g.upload_leaf_corr(s).unwrap();
            g.upload_leaf3_corr(s).unwrap();
        }
    }

    fn check(g: &mut PreflopGpu) -> Vec<u64> {
        let (gaps, mut evs) = g.gaps_and_evs().unwrap();
        evs.extend(gaps);
        if let Some(readout) = g.trust_readout() {
            let r = readout.unwrap();
            assert_eq!((r.hero, r.seats), (0, vec![1, 3]));
            evs.extend([
                r.trust,
                r.hero_ev_vs_read,
                r.hero_ev_vs_mixture,
                r.hero_ev_vs_adapting,
            ]);
        }
        assert!(evs.iter().all(|v| v.is_finite()));
        evs.into_iter().map(f64::to_bits).collect()
    }

    #[test]
    fn prizes_sides_and_dial_match_every_bit() {
        for (case, exact) in cases() {
            let mut a = game(case, exact);
            let mut b = game(case, exact);
            let mut normal = PreflopGpu::new(&a, 4000).unwrap();
            if a.cfg.icm.is_some() {
                assert!(normal.icm.as_ref().unwrap().split_count > 0);
                assert!(a.leaf_payout_net().is_some());
            }
            let mut large =
                PreflopGpu::new_large_pinned(&b, 4000, Some(16), Some(normal.layout())).unwrap();
            if let Some(icm) = &large.icm {
                let lists = Lists::build(&b).unwrap();
                let bound = large.large.as_ref().unwrap().plan.prize_bytes(&b, &lists);
                assert!(
                    icm.uploaded() <= bound,
                    "{case}: uploaded {} > bound {bound}",
                    icm.uploaded()
                );
            }
            assert_eq!(large.layout(), normal.layout());
            assert_eq!(large.rnr.is_some(), case.contains("dial"));
            assert!(large.large_game().unwrap().chunks > 1);
            if case == "pko" {
                for g in [&mut normal, &mut large] {
                    g.learn_on_samples(&a, LEARN_SAMPLES, LEARN_SEED).unwrap();
                }
            }
            let (mut i, mut j) = (a.iteration, b.iteration);
            for round in 1..=4 {
                if case == "pko" && round == 3 {
                    normal.set_rotating(false).unwrap();
                    large.set_rotating(false).unwrap();
                }
                let at = format!("{case}, exact {exact}, round {round}");
                assert!(normal.try_iterate_counter(&mut i, None).unwrap());
                assert!(large.try_iterate_counter(&mut j, None).unwrap());
                if round % 2 == 0 {
                    refresh(&mut normal, &mut a, i);
                    refresh(&mut large, &mut b, j);
                }
                assert_eq!(check(&mut large), check(&mut normal), "{at}");
                let state = |g: &PreflopGpu| {
                    [
                        bits(g, &g.d_regrets),
                        bits(g, &g.d_strat),
                        bits(g, &g.d_eval_roots),
                        bits(g, &g.d_leaf_corr),
                        bits(g, g.leaf3.as_ref().unwrap().corrections()),
                    ]
                };
                for (k, (x, y)) in state(&normal).into_iter().zip(state(&large)).enumerate() {
                    assert_eq!(x.len(), y.len());
                    let diff = x.iter().zip(&y).position(|(a, b)| a != b);
                    assert_eq!(diff, None, "{at}, buffer {k}");
                    if round >= 2 && k >= 3 {
                        assert!(x.iter().any(|&v| f32::from_bits(v) != 0.), "{at}, net {k}");
                    }
                }
            }
        }
    }

    #[test]
    fn auto_uses_parts_for_a_tight_tournament_with_reads() {
        let s = game("icm+unequal+dial", true);
        let budget = large_need_mb(&s).ceil() as u64;
        assert!(PreflopGpu::new(&s, budget).is_err());
        let (mut g, choice) = PreflopGpu::new_throughput(&s, budget).unwrap();
        assert_eq!(choice.mode, "large_game");
        assert!(g.large_game().unwrap().need_mb <= budget as f64);
        let mut iteration = s.iteration;
        assert!(g.try_iterate_counter(&mut iteration, None).unwrap());
        assert_eq!(check(&mut g).len(), 2 * s.n + 4);
    }
}
