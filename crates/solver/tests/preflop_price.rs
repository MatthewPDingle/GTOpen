//! A player model's answers to a raise move with what the raise costs.

use std::sync::{Arc, OnceLock};

use solver::preflop::{
    equity::{EquityTable, NUM_CLASSES},
    HudStats, PreflopConfig, PreflopSolver, SeatProfile,
};

fn table() -> Arc<EquityTable> {
    static T: OnceLock<Arc<EquityTable>> = OnceLock::new();
    T.get_or_init(|| Arc::new(EquityTable::build(4000))).clone()
}

/// BTN, SB and BB with 100 bb, three sizes to every re-raise.
fn game(extra: serde_json::Value) -> PreflopSolver {
    let mut cfg = serde_json::json!({
        "positions": ["BTN", "SB", "BB"], "stack": 100.0, "posts": [0.0, 0.5, 1.0],
        "ante": 0.0, "limp": true, "open_raises": [3.0], "raise_mults": [2.0, 3.0, 4.5],
        "fourbet_mults": [2.0, 2.5], "max_raises": 3, "add_allin": false,
        "rake_pct": 0.0, "rake_cap": 0.0, "no_flop_no_drop": true, "realization": "raw",
        "call_only_seats": []
    });
    for (k, v) in extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    let cfg: PreflopConfig = serde_json::from_value(cfg).unwrap();
    PreflopSolver::new(cfg, table()).unwrap()
}

fn stats() -> HudStats {
    serde_json::from_value(serde_json::json!({
        "vpip": 40.0, "pfr": 25.0, "threebet": 8.0, "fold_to_3bet": 50.0, "squeeze": 6.0,
        "fourbet": 10.0, "flatten": 0.3, "raise_size": "max", "cont_vs_raise": 40.0,
        "cont_vs_raise_limped": 60.0, "open_limp": 20.0
    }))
    .unwrap()
}

fn put_on(s: &mut PreflopSolver, seat: usize, profile: SeatProfile) {
    let mut seats = vec![None; s.n];
    seats[seat] = Some(profile);
    s.set_table(vec![false; s.n], seats).unwrap();
}

/// The path of a line: "fold", "call", or the TO amount of a raise.
fn path(s: &PreflopSolver, line: &[&str]) -> Vec<usize> {
    let mut node = 0;
    line.iter()
        .map(|want| {
            let acts = &s.nodes[node].actions;
            let a = acts
                .iter()
                .position(|a| match want.parse::<f64>() {
                    Ok(to) => a.kind == "raise" && (a.to - to).abs() < 1e-6,
                    Err(_) => a.kind == *want,
                })
                .unwrap_or_else(|| {
                    let labels: Vec<_> = acts.iter().map(|a| a.label.as_str()).collect();
                    panic!("no {want} among {labels:?}")
                });
            node = s.child(node, a);
            a
        })
        .collect()
}

/// How the hands a seat has at the end of a line split into folds and raises.
fn answer(s: &PreflopSolver, line: &[&str]) -> (f64, f64) {
    let (node, reaches) = s.walk(&path(s, line)).unwrap();
    let nd = &s.nodes[node];
    let sigma = s.average_strategy(node);
    let mine = &reaches[nd.actor as usize];
    let total: f64 = mine.iter().map(|&w| w as f64).sum();
    let share = |kinds: &[&str]| -> f64 {
        nd.actions
            .iter()
            .enumerate()
            .filter(|(_, a)| kinds.contains(&a.kind.as_str()))
            .map(|(a, _)| -> f64 {
                (0..NUM_CLASSES)
                    .map(|h| mine[h] as f64 * sigma[a * NUM_CLASSES + h] as f64)
                    .sum()
            })
            .sum::<f64>()
            / total
    };
    (share(&["fold"]), share(&["raise", "jam"]))
}

fn price(s: &PreflopSolver, line: &[&str]) -> f64 {
    let (node, _) = s.walk(&path(s, line)).unwrap();
    s.nodes[node].price as f64
}

/// The rule itself: the log odds of a fold move by the pace times the price.
fn at(number: f64, by: f64) -> f64 {
    let z = (number / (1.0 - number)).ln() + by;
    1.0 / (1.0 + (-z).exp())
}

const RERAISE: (f64, f64) = (0.315, 15.0);
const LIMPED: (f64, f64) = (0.325, 17.0);

#[test]
fn the_price_leaves_out_what_callers_added() {
    let near = |s: &PreflopSolver, line: &[&str], want: f64| {
        let got = price(s, line);
        assert!((got - want).abs() < 1e-6, "{line:?}: {got} for {want}");
    };
    let s = game(serde_json::json!({}));
    // 3 to call into 4.5
    near(&s, &["3"], 2.5 / (4.5 + 2.5));
    // the big blind sees the same price whether the small blind called or not
    near(&s, &["3", "fold"], 2.0 / (4.5 + 2.0));
    near(&s, &["3", "call"], 2.0 / (4.5 + 2.0));
    // the button's 3 against a 3-bet to 9: 6 more into 3 + 9 + 0.5
    near(&s, &["3", "fold", "9"], 6.0 / (12.5 + 6.0));
    // a call in between does not make it cheaper
    near(&s, &["3", "9", "call"], 6.0 / (13.0 + 6.0));
    // nothing to pay without a raise
    near(&s, &["call"], 0.0);
    // and nobody pays more than he has: a 20 bb button is all in for 17 more
    let s = game(serde_json::json!({"stacks": [20.0, 100.0, 100.0], "raise_mults": [10.0]}));
    near(&s, &["3", "30", "fold"], 17.0 / (3.0 + 20.0 + 1.0 + 17.0));
}

#[test]
fn more_hands_fold_to_a_bigger_3bet() {
    let mut s = game(serde_json::json!({}));
    s.iterate();
    let (profile, _) = s.generate_profile(0, &stats(), "p").unwrap();
    put_on(&mut s, 0, profile.clone());
    let (usual, pace) = RERAISE;
    let mut before = 0.0;
    for to in ["6", "9", "13.5"] {
        let line = ["3", "fold", to];
        let (folds, raises) = answer(&s, &line);
        let want = at(0.5, pace * (price(&s, &line) - usual));
        assert!((folds - want).abs() < 0.01, "to {to}: {folds} for {want}");
        assert!(folds > before + 0.05, "to {to}: {folds} after {before}");
        // the hands that raise do it against every size
        assert!((raises - 0.1).abs() < 0.005, "to {to}: raises {raises}");
        before = folds;
    }
    // a painted hand does what was painted against every size, and the others
    // make up for it: here every hand he opened that folds first calls
    let (_, reaches) = s.walk(&path(&s, &["3", "fold", "13.5"])).unwrap();
    let node = s.walk(&path(&s, &["3", "fold", "13.5"])).unwrap().0;
    let sigma = s.average_strategy(node);
    let hand = (0..NUM_CLASSES)
        .find(|&h| reaches[0][h] > 0.0 && sigma[h] > 0.99)
        .expect("a hand that opens and folds");
    let mut painted = profile.clone();
    painted.buckets[4].as_mut().unwrap().call[hand] = 1.0;
    painted.response.as_mut().unwrap().painted_hands =
        [("reraise".to_string(), vec![hand as u8])].into();
    put_on(&mut s, 0, painted.clone());
    for to in ["6", "9", "13.5"] {
        let line = ["3", "fold", to];
        let (folds, _) = answer(&s, &line);
        let want = at(0.5, pace * (price(&s, &line) - usual));
        assert!((folds - want).abs() < 0.02, "to {to}: {folds} for {want}");
        let node = s.walk(&path(&s, &line)).unwrap().0;
        assert!(s.average_strategy(node)[hand] < 1e-6, "to {to}: it folds");
    }
    painted
        .response
        .as_mut()
        .unwrap()
        .painted_hands
        .insert("reraise".into(), vec![169]);
    assert!(s
        .set_table(vec![false; 3], vec![Some(painted), None, None])
        .is_err());
    // a model from before the prices answers every size alike
    let mut old = profile;
    old.response.as_mut().unwrap().usual_prices.clear();
    let text = serde_json::to_string(&old).unwrap();
    assert!(!text.contains("usual_prices"));
    put_on(&mut s, 0, serde_json::from_str(&text).unwrap());
    for to in ["6", "9", "13.5"] {
        let (folds, _) = answer(&s, &["3", "fold", to]);
        assert!((folds - 0.5).abs() < 0.01, "to {to}: {folds}");
    }
}

/// Who 3-bet has a narrower range than who opened. As big a share of it folds
/// to a 4-bet as of the opens to a 3-bet that costs the same; with the hands of
/// the opening range it was nobody.
#[test]
fn a_3bettor_folds_some_hands_to_a_4bet() {
    let mut s = game(serde_json::json!({}));
    s.iterate();
    let (profile, _) = s.generate_profile(2, &stats(), "p").unwrap();
    put_on(&mut s, 2, profile);
    let (usual, pace) = RERAISE;
    for to in ["27", "33.75"] {
        let line = ["3", "fold", "13.5", to];
        let (folds, raises) = answer(&s, &line);
        let want = at(0.5, pace * (price(&s, &line) - usual));
        assert!((folds - want).abs() < 0.02, "to {to}: {folds} for {want}");
        // (the third raise is the last this game allows)
        assert_eq!(raises, 0.0);
    }
}

#[test]
fn limpers_fold_more_to_a_big_raise() {
    let mut s = game(serde_json::json!({"open_raises": [2.5, 4.0, 7.0]}));
    s.iterate();
    let (profile, _) = s.generate_profile(0, &stats(), "p").unwrap();
    put_on(&mut s, 0, profile);
    let (usual, pace) = LIMPED;
    let mut before = 0.0;
    for to in ["2.5", "4", "7"] {
        let line = ["call", "fold", to];
        let (folds, _) = answer(&s, &line);
        let want = at(0.4, pace * (price(&s, &line) - usual));
        assert!((folds - want).abs() < 0.01, "to {to}: {folds} for {want}");
        assert!(folds > before + 0.05, "to {to}: {folds} after {before}");
        before = folds;
    }
}

/// Blind defence without a rate for big raises: more hands go on from the big
/// blind, who has a better price, than from the small blind.
#[test]
fn one_number_for_all_raises_moves_with_the_seat_and_the_size() {
    let mut s = game(serde_json::json!({"open_raises": [2.0, 3.0, 5.0]}));
    s.iterate();
    let folds = |seat: usize, line: &[&str], st: &HudStats| {
        let mut s = game(serde_json::json!({"open_raises": [2.0, 3.0, 5.0]}));
        s.iterate();
        let (p, _) = s.generate_profile(seat, st, "p").unwrap();
        put_on(&mut s, seat, p);
        answer(&s, line).0
    };
    let one = stats();
    let (bb, sb) = (folds(2, &["3", "fold"], &one), folds(1, &["3"], &one));
    assert!(bb < sb - 0.03, "BB {bb}, SB {sb}");
    let (small, big) = (folds(1, &["2"], &one), folds(1, &["5"], &one));
    assert!(small < sb && sb < big, "{small} {sb} {big}");
    // rates given size by size are left as they are
    let mut banded = stats();
    banded.cont_vs_raise_bands = Some(vec![(3.0, 45.0), (999.0, 20.0)]);
    for (line, want) in [(["2"], 0.55), (["3"], 0.55), (["5"], 0.8)] {
        let got = folds(1, &line, &banded);
        assert!((got - want).abs() < 0.01, "{line:?}: {got}");
    }
}

/// What it is for: against a player who answers every size alike the small
/// 3-bet buys the same folds for less, and HERO plays no other.
#[test]
fn hero_does_not_live_on_the_smallest_3bet() {
    let share_of_small = |with_prices: bool| {
        let mut s = game(serde_json::json!({}));
        s.iterate();
        let (mut p, _) = s.generate_profile(0, &stats(), "p").unwrap();
        if !with_prices {
            p.response.as_mut().unwrap().usual_prices.clear();
        }
        put_on(&mut s, 0, p);
        (0..150).for_each(|_| s.iterate());
        s.set_hero(Some(2)).unwrap();
        (0..300).for_each(|_| s.iterate());
        let (node, reaches) = s.walk(&path(&s, &["3", "fold"])).unwrap();
        let nd = &s.nodes[node];
        let sigma = s.average_strategy(node);
        let by_size: Vec<f64> = nd
            .actions
            .iter()
            .enumerate()
            .filter(|(_, a)| a.kind == "raise")
            .map(|(a, _)| {
                (0..NUM_CLASSES)
                    .map(|h| reaches[2][h] as f64 * sigma[a * NUM_CLASSES + h] as f64)
                    .sum()
            })
            .collect();
        println!("prices {with_prices}: {by_size:?}");
        by_size[0] / by_size.iter().sum::<f64>()
    };
    let (alike, moves) = (share_of_small(false), share_of_small(true));
    assert!(alike > 0.8, "{alike}");
    assert!(moves < 0.5, "{moves} after {alike}");
}

#[test]
fn a_saved_game_keeps_the_prices() {
    let mut s = game(serde_json::json!({}));
    s.iterate();
    let (profile, _) = s.generate_profile(0, &stats(), "p").unwrap();
    put_on(&mut s, 0, profile);
    s.iterate();
    let file = std::env::temp_dir().join(format!("gtopen-prices-{}.gtop", std::process::id()));
    let file = file.to_str().unwrap();
    s.save_game(file).unwrap();
    let back = PreflopSolver::load_game(file, table()).unwrap();
    std::fs::remove_file(file).ok();
    for to in ["6", "13.5"] {
        let line = ["3", "fold", to];
        assert_eq!(answer(&s, &line), answer(&back, &line));
    }
    // a price that is none is refused
    let mut bad = s.seat_profiles[0].clone().unwrap();
    bad.response.as_mut().unwrap().usual_prices =
        std::collections::BTreeMap::from([("reraise".to_string(), 0.7)]).into();
    assert!(s
        .set_table(vec![false; 3], vec![Some(bad), None, None])
        .is_err());
}
