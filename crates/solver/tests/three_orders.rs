use solver::preflop::{
    equity::{class_label, EquityTable},
    PreflopConfig, PreflopSolver,
};
use std::sync::Arc;
fn config(line: usize) -> PreflopConfig {
    let row: serde_json::Value = serde_json::from_str(
        include_str!("../../../docs/three-orders/cases.jsonl")
            .lines()
            .nth(line)
            .unwrap(),
    )
    .unwrap();
    serde_json::from_value(row["config"].clone()).unwrap()
}
fn table() -> Arc<EquityTable> {
    Arc::new(EquityTable::load_or_build_exact(
        solver::files::shipped("cache/preflop_eq169_exact.bin")
            .to_str()
            .unwrap(),
    ))
}
fn hand(h: &str) -> usize {
    (0..169).find(|&x| class_label(x) == h).unwrap()
}
fn only(h: &str) -> Vec<f32> {
    let mut v = vec![0.; 338];
    v[..169].fill(1.);
    v[hand(h)] = 0.;
    v[169 + hand(h)] = 1.;
    v
}

#[test]
fn no_silent_fallback() {
    let eq = table();
    let message = |cfg: PreflopConfig| {
        PreflopSolver::new_order3(cfg, eq.clone(), b"")
            .err()
            .unwrap()
    };
    assert!(message(config(0)).contains("GTO3ORD1"));
    for field in 0..5 {
        let mut c = config(0);
        match field {
            0 => c.icm = None,
            1 => c.open_raises.push(2.),
            2 => c.folded_cards = false,
            3 => c.icm.as_mut().unwrap().field.push(5.),
            _ => c.max_raises = 2,
        }
        assert!(message(c).contains("three_orders_v1"));
    }
}

// External table required. Expected prize deltas use all 13 finish orders,
// specified pot amounts and rational ICM over every remaining finish order.
#[test]
#[ignore = "install the three-seat data first"]
fn ordered_showdowns() -> Result<(), String> {
    let eq = table();
    let mut data = std::fs::read(solver::files::shipped("cache/preflop_order3.bin")).unwrap();
    data[104] ^= 1;
    assert!(PreflopSolver::new_order3(config(0), eq.clone(), &data).is_err());
    data[104] ^= 1;
    for (line, want) in [
        [-26.1742953714, 29.2899220358, -6.1184553836],
        [3.1353941454, 33.0120449077, -5.6461891116],
    ]
    .into_iter()
    .enumerate()
    {
        let mut s = PreflopSolver::new_order3(config(line), eq.clone(), &data)?;
        assert_eq!(s.multiway_equity_model(), "three_orders_v1");
        assert!(s.set_multiway_equity_model("coupled_deck_v1").is_err());
        let scale = s.icm_summary().unwrap().bb_per_prize;
        for ((first, second, hero), expected) in [
            ("AA", "AA", "KK"),
            ("AKs", "AKs", "AKs"),
            ("AJs", "KQs", "T9o"),
        ]
        .into_iter()
        .zip(want)
        {
            s.lock_point_strategy(&[], only(first))?;
            s.lock_point_strategy(&[1], only(second))?;
            let v = s.node_evs(&[1, 1])?.actions;
            let h = hand(hero);
            let delta = (f64::from(v[169 + h].unwrap()) - f64::from(v[h].unwrap())) / scale;
            assert!(
                (delta - expected).abs() < 0.00005,
                "{line} {hero} {delta} {expected}"
            );
            if first == "AA" {
                assert_eq!(v[hand("AKo")], None);
                assert_eq!(v[169 + hand("AA")], None);
            }
        }
    }
    Ok(())
}
