//! The shipped payout net (cache/leaf_net_icm_v1.bin) in a tournament game
//! that names it, as a new Preflop Lab game does.
//!
//! cargo test --release -p solver --test preflop_payout_net -- --nocapture

use std::sync::{Arc, OnceLock};

use solver::preflop::{
    equity::EquityTable,
    leaf_icm::{PayoutNet, SHIPPED_NETS_ICM},
    PreflopConfig, PreflopSolver,
};

fn eq() -> Arc<EquityTable> {
    static TABLE: OnceLock<Arc<EquityTable>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../cache/preflop_eq169.bin");
            let b = std::fs::read(p).unwrap();
            Arc::new(EquityTable::load_or_build(
                p,
                u32::from_le_bytes(b[..4].try_into().unwrap()),
            ))
        })
        .clone()
}

/// The last three of a progressive knockout, 20 bb deep on average.
fn final_three(net: Option<&str>, bounties: bool) -> PreflopConfig {
    let mut game = serde_json::json!({"positions": ["BTN", "SB", "BB"], "stack": 26.0,
        "stacks": [20.0, 14.0, 26.0], "posts": [0, 0.5, 1.0], "ante": 0.125, "limp": true,
        "open_raises": [2.0], "raise_mults": [3.0], "max_raises": 4, "add_allin": true,
        "allin_threshold": 0.3, "rake_pct": 0.0, "rake_cap": 0.0, "realization": "leafnet",
        "leaf_net": "v4", "card_removal": true, "icm": {"payouts": [50, 30, 20]}});
    if bounties {
        game["icm"]["bounties"] = serde_json::json!({"seats": [12.0, 5.0, 8.0], "paid": 0.5});
    }
    if let Some(name) = net {
        game["leaf_net_icm"] = name.into();
    }
    serde_json::from_value(game).unwrap()
}

#[test]
fn every_shipped_net_loads() {
    for net in &SHIPPED_NETS_ICM {
        PayoutNet::load_shipped(net.name).unwrap();
    }
    assert!(PayoutNet::load_shipped("v0").is_err());
}

#[test]
fn a_game_needs_payouts_and_learned_values_to_name_it() {
    let refused = |change: fn(&mut PreflopConfig)| {
        let mut cfg = final_three(Some("v1"), true);
        change(&mut cfg);
        PreflopSolver::new(cfg, eq()).err().expect("refused")
    };
    assert!(refused(|c| c.icm = None).contains("leaf_net_icm"));
    assert!(refused(|c| {
        c.realization = "balanced".into();
        c.leaf_net = None;
    })
    .contains("leaf_net_icm"));
    assert!(refused(|c| c.leaf_net_icm = Some("v0".into())).contains("v0"));
    assert!(refused(|c| c.icm.as_mut().unwrap().stack_off = 0.0).contains("stack_off"));
    assert!(refused(|c| c.icm.as_mut().unwrap().stack_off = 1.0).contains("leaf_net_icm"));
}

/// A game keeps its net through a save, and one that names none keeps the
/// values it was solved with.
#[test]
fn a_solve_survives_a_save_with_and_without_the_net() {
    let path = std::env::temp_dir().join(format!("gtopen-payout-net-{}.gtop", std::process::id()));
    let path = path.to_str().unwrap();
    let mut ends = Vec::new();
    for (net, bounties, magic) in [
        (Some("v1"), true, b"GTOPREFLOPE\n"),
        (Some("v1"), false, b"GTOPREFLOPE\n"),
        (None, true, b"GTOPREFLOPD\n"),
    ] {
        let mut s = PreflopSolver::new(final_three(net, bounties), eq()).unwrap();
        for _ in 0..120 {
            s.iterate();
        }
        s.leaf_settle(false);
        let (gaps, evs) = s.gaps_and_evs();
        println!("{net:?}, bounties {bounties}: gaps {gaps:.4?}, values {evs:.4?}");
        assert!(gaps.iter().chain(&evs).all(|v| v.is_finite()));
        assert!(gaps.iter().sum::<f64>() < 0.3, "{gaps:?}");

        s.save_game(path).unwrap();
        assert!(std::fs::read(path).unwrap().starts_with(magic), "{net:?}");
        let back = PreflopSolver::load_game(path, eq()).unwrap();
        assert_eq!(back.cfg.leaf_net_icm.as_deref(), net);
        let (gaps_back, evs_back) = back.gaps_and_evs();
        for (a, b) in gaps
            .iter()
            .chain(&evs)
            .zip(gaps_back.iter().chain(&evs_back))
        {
            assert!((a - b).abs() < 1e-6, "{net:?}: {a} saved, {b} loaded");
        }
        ends.push(evs);
    }
    std::fs::remove_file(path).unwrap();
    assert_ne!(ends[0], ends[2], "the net changed nothing");
}
