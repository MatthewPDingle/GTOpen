//! The shipped three-player leaf net (cache/leaf_net_3p_v1.bin) in a game
//! that names it, as a new Preflop Lab game does.
//!
//! cargo test --release -p solver --test preflop_three_player_net

use std::sync::{Arc, OnceLock};

use solver::preflop::{
    equity::EquityTable,
    leaf3::{LeafNet3, SHIPPED_NETS_3P},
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

/// Button, small blind and big blind, 100 bb deep: the smallest game with a
/// flop three players see (GitHub issue 244).
fn three_seats(net: Option<&str>) -> PreflopConfig {
    let mut game = serde_json::json!({"positions": ["BTN", "SB", "BB"], "stack": 100.0,
        "posts": [0, 0.5, 1.0], "limp": false, "open_raises": [2.5], "raise_mults": [3.0],
        "raise_mults_oop": [4.0], "fourbet_mults": [2.3], "caller_extra": 1.0, "max_raises": 4,
        "add_allin": true, "allin_threshold": 0.3, "rake_pct": 4.5, "rake_cap": 8.0,
        "no_flop_no_drop": true, "realization": "leafnet", "leaf_net": "v4", "card_removal": true});
    if let Some(name) = net {
        game["leaf_net_3p"] = name.into();
    }
    serde_json::from_value(game).unwrap()
}

#[test]
fn every_shipped_net_loads() {
    for net in &SHIPPED_NETS_3P {
        let loaded = LeafNet3::load_shipped(net.name).unwrap();
        assert_eq!(loaded.header["players"], 3, "{}", net.name);
        assert!(loaded.header["trained"].is_string(), "{}", net.name);
    }
    assert!(LeafNet3::load_shipped("v0").is_err());
}

/// What the net is for. Priced as a check-down, the big blind calls a button
/// open and a small blind call with two hands in three, because a check-down
/// hands every hand its full showdown share; solved three-player flops say
/// the seats out of position get less. With the net the big blind folds most
/// of those hands, and far fewer hands see a flop three ways.
#[test]
fn the_big_blind_stops_overcalling_with_the_net() {
    let solve = |net: Option<&str>| {
        let mut s = PreflopSolver::new(three_seats(net), eq()).unwrap();
        assert_eq!(s.leaf3_terminals().is_some(), net.is_some());
        for _ in 0..300 {
            s.iterate();
        }
        s.leaf_settle(false);
        s.leaf3_settle(false);
        let shape = s.shape();
        let row = shape
            .rows
            .iter()
            .find(|r| r.spot == "facing an open and a caller" && r.seat == "BB")
            .expect("the big blind faces an open and a caller")
            .clone();
        (row, shape.flops[2], s.gaps_and_evs())
    };
    let (plain, plain_three_way, _) = solve(None);
    let (with, with_three_way, (gaps, evs)) = solve(Some("v1"));
    assert!(plain.call > 0.5, "check-down: BB calls {:.3}", plain.call);
    assert!(with.call < 0.35, "with the net: BB calls {:.3}", with.call);
    assert!(with.fold > plain.fold + 0.25);
    assert!(
        with_three_way < 0.5 * plain_three_way,
        "three-way flops {plain_three_way:.4} to {with_three_way:.4}"
    );
    // a solve like any other: values add up to the rake paid, nobody can gain much
    assert!(gaps.iter().chain(&evs).all(|v| v.is_finite()));
    assert!(evs.iter().sum::<f64>() <= 1e-6);
    assert!(gaps.iter().sum::<f64>() < 0.05, "{gaps:?}");
}
