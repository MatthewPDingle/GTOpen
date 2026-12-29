//! A player model's answers to a raise move with what the raise costs.

use std::sync::{Arc, OnceLock};

use solver::preflop::{
    equity::{class_index, EquityTable, NUM_CLASSES},
    BucketPolicy, HudStats, PreflopConfig, PreflopSolver, SeatProfile,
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

const RERAISE: (f64, f64) = (0.32, 15.0);
const LIMPED: (f64, f64) = (0.34, 17.0);
/// What the seats add to it: a button that raised and is 3-bet, and a raise
/// that comes from the small blind or from an early seat.
const BUTTON: f64 = 0.4;
const FROM_BLIND: f64 = -0.7;
const FROM_EARLY: f64 = 0.3;

#[test]
fn the_price_leaves_out_what_others_added() {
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
    // nor does a limper: the big blind against the small blind's raise
    near(&s, &["call", "3"], 2.0 / (4.0 + 2.0));
    near(&s, &["fold", "3"], 2.0 / (4.0 + 2.0));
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
        let want = at(0.5, pace * (price(&s, &line) - usual) + BUTTON);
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
        let want = at(0.5, pace * (price(&s, &line) - usual) + BUTTON);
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

/// A chart pasted into the editor counts as painted, every hand of it, and is
/// played alike against every size. The words beside the chart say so too.
#[test]
fn the_words_beside_the_chart_say_what_folds() {
    let mut s = game(serde_json::json!({}));
    s.iterate();
    let (mut profile, _) = s.generate_profile(0, &stats(), "p").unwrap();
    profile.response.as_mut().unwrap().painted_hands =
        [("reraise".to_string(), (0..NUM_CLASSES as u8).collect())].into();
    put_on(&mut s, 0, profile);
    for to in ["6", "9", "13.5"] {
        let line = ["3", "fold", to];
        let (folds, _) = answer(&s, &line);
        assert!((folds - 0.5).abs() < 0.01, "to {to}: {folds}");
        let view = s.node_view(&path(&s, &line)).unwrap();
        let words = &view.model_evidence.unwrap().details[0];
        let want = format!("and {:.0}% of this seat's hands fold", 100.0 * folds);
        assert!(words.contains(&want), "to {to}: {want}, not {words}");
    }
}

/// Who 3-bet has a narrower range than who opened. A little less of it folds to
/// a 4-bet than of the opens to a 3-bet that costs the same; with the hands of
/// the opening range it was nobody.
#[test]
fn a_3bettor_folds_some_hands_to_a_4bet() {
    let mut s = game(serde_json::json!({}));
    s.iterate();
    let (profile, _) = s.generate_profile(2, &stats(), "p").unwrap();
    put_on(&mut s, 2, profile);
    for to in ["27", "33.75"] {
        let line = ["3", "fold", "13.5", to];
        let (folds, raises) = answer(&s, &line);
        let want = at(0.5, 19.0 * (price(&s, &line) - RERAISE.0) - 0.4);
        assert!((folds - want).abs() < 0.02, "to {to}: {folds} for {want}");
        // (the third raise is the last this game allows)
        assert_eq!(raises, 0.0);
    }
}

/// A number of his own for the 4-bet ("fold to 4-bet") is for a usual one, 2.5
/// times the 3-bet, and moves with the size like the others.
#[test]
fn the_fold_to_a_4bet_moves_with_its_size() {
    let mut s = game(serde_json::json!({"raise_mults": [3.0], "fourbet_mults": [2.0, 2.5, 2.7]}));
    s.iterate();
    let mut st = stats();
    st.fold_to_4bet = Some(45.0);
    let (moves, _) = s.generate_profile(2, &st, "p").unwrap();
    // the same player with one answer to every size
    let mut alike = moves.clone();
    alike.response.as_mut().unwrap().usual_prices.clear();
    let mut before = 0.0;
    for to in ["18", "22.5", "24.3"] {
        let line = ["3", "fold", "9", to];
        put_on(&mut s, 2, alike.clone());
        let number = answer(&s, &line).0;
        // (the number is about all his 3-bets, those from the big blind among them)
        assert!((number - 0.45).abs() < 0.08, "{number}");
        put_on(&mut s, 2, moves.clone());
        let folds = answer(&s, &line).0;
        let want = at(number, 19.0 * (price(&s, &line) - 0.29));
        assert!((folds - want).abs() < 0.01, "to {to}: {folds} for {want}");
        assert!(folds > before + 0.03, "to {to}: {folds} after {before}");
        before = folds;
    }
}

/// A number means the same with an ante in the pot: who folds 80% to a raise is
/// not another player for it.
#[test]
fn an_ante_leaves_the_numbers_alone() {
    let folds = |extra: serde_json::Value| {
        let mut s = six(extra);
        s.iterate();
        let made: Vec<_> = (3..6)
            .map(|seat| s.generate_profile(seat, &stats(), "p").unwrap().0)
            .collect();
        let mut out = vec![];
        for (seat, line) in [
            (4, vec!["fold", "fold", "fold", "2.5"]),
            (5, vec!["fold", "fold", "fold", "2.5", "fold"]),
            (3, vec!["fold", "fold", "fold", "2.5", "fold", "7.5"]),
        ] {
            put_on(&mut s, seat, made[seat - 3].clone());
            out.push(answer(&s, &line).0);
        }
        out
    };
    let none = folds(serde_json::json!({}));
    for ante in [
        serde_json::json!({"ante": 0.24}),
        serde_json::json!({"bb_ante": 1.0}),
        serde_json::json!({"splash": 5.0}),
    ] {
        let with = folds(ante.clone());
        for (a, b) in none.iter().zip(&with) {
            assert!((a - b).abs() < 0.01, "{ante}: {with:?}, without {none:?}");
        }
    }
}

/// Who called a small raise has more hands left than who called a big one, and
/// the price of the next raise says how many of those fold.
#[test]
fn a_caller_folds_some_of_the_hands_he_called_with() {
    let sizes = serde_json::json!({"open_raises": [2.0, 3.0, 5.0], "raise_mults": [3.0, 4.0]});
    for (seat, line, by) in [
        // the small blind called and the big blind 3-bets
        (1, vec!["2", "call", "6", "fold"], -0.2),
        (1, vec!["2", "call", "8", "fold"], -0.2),
        (1, vec!["3", "call", "12", "fold"], -0.2),
        (1, vec!["5", "call", "15", "fold"], -0.2),
        (1, vec!["5", "call", "20", "fold"], -0.2),
        // the button raised, called a 3-bet and is raised again
        (0, vec!["5", "call", "15", "call", "30", "fold"], 0.3),
        (0, vec!["5", "call", "20", "call", "40", "fold"], 0.3),
    ] {
        let mut s = game(sizes.clone());
        s.iterate();
        let (profile, _) = s.generate_profile(seat, &stats(), "p").unwrap();
        put_on(&mut s, seat, profile);
        let want = at(0.5, 22.0 * (price(&s, &line) - RERAISE.0) + by);
        let (folds, _) = answer(&s, &line);
        assert!((folds - want).abs() < 0.01, "{line:?}: {folds} for {want}");
    }
}

/// Where a lock says what a seat did before, its model answers with the hands
/// the lock left it, also after the lock is changed or gone.
#[test]
fn after_a_lock_the_hands_are_the_locks() {
    let mut s = game(serde_json::json!({"raise_mults": [3.0, 4.0]}));
    s.iterate();
    let (profile, _) = s.generate_profile(1, &stats(), "p").unwrap();
    put_on(&mut s, 1, profile);
    // the small blind calls the button's raise and the big blind 3-bets
    let line = ["3", "call", "12", "fold"];
    let want = at(0.5, 22.0 * (price(&s, &line) - RERAISE.0) - 0.2);
    let calls_with = |hand: &dyn Fn(usize) -> bool| BucketPolicy {
        raise_multiples: Vec::new(),
        raise_sizes: Vec::new(),
        call: (0..NUM_CLASSES).map(|h| hand(h) as u8 as f32).collect(),
        raise: vec![0.0; NUM_CLASSES],
        jam: vec![0.0; NUM_CLASSES],
        raise_size: "min".into(),
    };
    let pair = |h: usize| (0..13).any(|r| h == class_index(r, r, false));
    let near = |s: &PreflopSolver, what: &str| {
        let (folds, _) = answer(s, &line);
        assert!((folds - want).abs() < 0.01, "{what}: {folds} for {want}");
    };
    near(&s, "no lock");
    let at_the_call = path(&s, &["3"]);
    for (what, policy) in [
        ("every pair calls", calls_with(&pair)),
        ("every hand but the pairs", calls_with(&|h| !pair(h))),
    ] {
        s.lock_point(&at_the_call, Some(policy)).unwrap();
        near(&s, what);
    }
    s.unlock_point(&at_the_call).unwrap();
    near(&s, "the lock is gone");
}

/// The same lock at another decision leaves a seat other hands: what its model
/// answered while the lock was at the first is not the answer then.
#[test]
fn a_lock_moved_to_another_decision_leaves_other_hands() {
    let sizes = serde_json::json!({
        "raise_mults": [2.0], "fourbet_mults": [2.0], "max_raises": 4
    });
    let mut s = game(sizes);
    s.iterate();
    let (profile, _) = s.generate_profile(0, &stats(), "p").unwrap();
    put_on(&mut s, 0, profile);
    // the button raises, 4-bets and is raised once more
    let line = ["3", "fold", "6", "12", "24"];
    let pairs_raise = BucketPolicy {
        raise_multiples: Vec::new(),
        raise_sizes: Vec::new(),
        call: vec![0.0; NUM_CLASSES],
        raise: (0..NUM_CLASSES)
            .map(|h| (0..13).any(|r| h == class_index(r, r, false)) as u8 as f32)
            .collect(),
        jam: vec![0.0; NUM_CLASSES],
        raise_size: "min".into(),
    };
    // whatever hands a lock leaves, as many of them fold to a raise of the price
    let want = answer(&s, &line).0;
    let near = |s: &PreflopSolver, what: &str| {
        let folds = answer(s, &line).0;
        assert!((folds - want).abs() < 0.01, "{what}: {folds} for {want}");
    };
    let decisions = [path(&s, &[]), path(&s, &line[..3])];
    s.lock_point(&decisions[0], Some(pairs_raise.clone()))
        .unwrap();
    near(&s, "the raise is locked");
    s.unlock_point(&decisions[0]).unwrap();
    s.lock_point(&decisions[1], Some(pairs_raise)).unwrap();
    near(&s, "the 4-bet is locked");
    // and back again, one step at a time
    for what in ["no lock", "the raise again", "no lock again"] {
        assert!(s.step_point_locks(false));
        near(&s, what);
    }
}

/// Hands painted all-in have nothing left to decide: the raise that is 3-bet
/// was made with the others, and the share that folds is one of those.
#[test]
fn hands_that_go_all_in_are_not_3bet() {
    let mut s = game(serde_json::json!({"add_allin": true}));
    s.iterate();
    let (mut profile, _) = s.generate_profile(0, &stats(), "p").unwrap();
    let first_in = profile.buckets[0].as_mut().unwrap();
    for r in 8..13 {
        let h = class_index(r, r, false); // TT to AA
        assert!(first_in.raise[h] > 0.99);
        first_in.jam[h] = std::mem::take(&mut first_in.raise[h]);
    }
    put_on(&mut s, 0, profile);
    let line = ["3", "fold", "9"];
    let want = at(0.5, RERAISE.1 * (price(&s, &line) - RERAISE.0) + BUTTON);
    let (folds, _) = answer(&s, &line);
    assert!((folds - want).abs() < 0.01, "{folds} for {want}");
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
    // rates given size by size are for an ordinary raise of their sizes and move
    // around it in the same way: 3.6 for more than 3, and for the smallest 3, or
    // less where they end before
    let banded = |up_to: f64| {
        let mut st = stats();
        st.cont_vs_raise_bands = Some(vec![(up_to, 45.0), (999.0, 20.0)]);
        st
    };
    let s = game(serde_json::json!({"open_raises": [2.0, 3.0, 5.0]}));
    for (seat, line, up_to, number, size) in [
        (1, vec!["2"], 3.0, 0.55, 3.0),
        (1, vec!["3"], 3.0, 0.55, 3.0),
        (1, vec!["5"], 3.0, 0.8, 3.6),
        (2, vec!["2", "fold"], 3.0, 0.55, 3.0),
        (1, vec!["2"], 2.5, 0.55, 2.5),
        (1, vec!["5"], 8.0, 0.55, 3.0),
    ] {
        let got = folds(seat, &line, &banded(up_to));
        let usual = 0.5 - 0.5 / size;
        let want = at(number, 7.5 * (price(&s, &line) - usual));
        assert!(
            (got - want).abs() < 0.01,
            "{line:?}, up to {up_to}: {got} for {want}"
        );
    }
}

/// Where the big raises start says nothing about the ordinary ones: an open to
/// 2.5 is folded to as with one number for all sizes.
#[test]
fn the_first_number_by_size_is_for_an_ordinary_open() {
    let mean = |st: &HudStats| {
        let mut sum = 0.0;
        for (k, seat) in [3, 4, 5].into_iter().enumerate() {
            let mut s = six(serde_json::json!({"open_raises": [2.5, 4.0]}));
            s.iterate();
            let (p, _) = s.generate_profile(seat, st, "p").unwrap();
            put_on(&mut s, seat, p);
            let line = [&["fold", "fold", "2.5"][..], &["fold"; 2][..k]].concat();
            sum += answer(&s, &line).0 / 3.0;
        }
        sum
    };
    let one = mean(&stats());
    for from in [3.5, 5.0, 8.0, 15.0] {
        let mut st = stats();
        st.cont_vs_raise_bands = Some(vec![(from, 40.0), (999.0, 20.0)]);
        let got = mean(&st);
        assert!(
            (got - one).abs() < 0.03,
            "big from {from}: {got}, without {one}"
        );
    }
}

/// Blinds, button and four more seats, one size to everything and no limps.
fn six(extra: serde_json::Value) -> PreflopSolver {
    let mut cfg = serde_json::json!({
        "positions": ["UTG", "HJ", "CO", "BTN", "SB", "BB"],
        "posts": [0.0, 0.0, 0.0, 0.0, 0.5, 1.0], "limp": false, "open_raises": [2.5],
        "raise_mults": [3.0], "fourbet_mults": [2.2], "max_raises": 2
    });
    for (k, v) in extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    game(cfg)
}

/// The same price is not the same fold from every seat.
#[test]
fn who_raised_and_from_where_counts() {
    let fold = "fold";
    let mut s = six(serde_json::json!({}));
    s.iterate();
    let (usual, pace) = (0.38, 7.5);
    let made: Vec<_> = (0..6)
        .map(|seat| s.generate_profile(seat, &stats(), "p").unwrap().0)
        .collect();
    put_on(&mut s, 5, made[5].clone());
    let mut seen = vec![];
    for (line, by_seat) in [
        (vec![fold, fold, fold, fold, "2.5"], FROM_BLIND),
        (vec![fold, fold, fold, "2.5", fold], 0.0),
        (vec!["2.5", fold, fold, fold, fold], FROM_EARLY),
    ] {
        let want = at(0.6, pace * (price(&s, &line) - usual) + by_seat);
        let got = answer(&s, &line).0;
        assert!((got - want).abs() < 0.01, "{line:?}: {got} for {want}");
        seen.push(got);
    }
    assert!(seen[0] < seen[1] - 0.1 && seen[1] < seen[2] - 0.05);
    // the button folds more of what he opened to a 3-bet than the first seat,
    // the small blind less than the button
    let (usual, pace) = RERAISE;
    for (seat, line, by_seat) in [
        (0, vec!["2.5", fold, fold, fold, fold, "7.5"], -0.3),
        (3, vec![fold, fold, fold, "2.5", fold, "7.5"], BUTTON),
        (4, vec![fold, fold, fold, fold, "2.5", "7.5"], -0.15),
    ] {
        put_on(&mut s, seat, made[seat].clone());
        let want = at(0.5, pace * (price(&s, &line) - usual) + by_seat);
        let got = answer(&s, &line).0;
        assert!((got - want).abs() < 0.015, "{line:?}: {got} for {want}");
    }
    // over a limper more hands fold than to the same raise without one
    let mut s = six(serde_json::json!({"limp": true, "open_raises": [4.0]}));
    s.iterate();
    let (bb, _) = s.generate_profile(5, &stats(), "p").unwrap();
    put_on(&mut s, 5, bb);
    let line = ["call", fold, fold, "4", fold];
    let want = at(0.6, 7.5 * (price(&s, &line) - 0.38) + 0.3);
    let got = answer(&s, &line).0;
    assert!((got - want).abs() < 0.01, "{got} for {want}");
}

/// Heads-up a number is about the only seat there is: what the big blind folds
/// to an ordinary raise of the button is what was typed in.
#[test]
fn heads_up_the_number_is_the_big_blinds() {
    let cfg = serde_json::json!({
        "positions": ["SB", "BB"], "posts": [0.5, 1.0], "open_raises": [2.5, 4.0]
    });
    let mut s = game(cfg);
    s.iterate();
    let (sb, _) = s.generate_profile(0, &stats(), "p").unwrap();
    let (bb, _) = s.generate_profile(1, &stats(), "p").unwrap();
    put_on(&mut s, 1, bb);
    let (usual, big) = (answer(&s, &["2.5"]).0, answer(&s, &["4"]).0);
    assert!((usual - 0.6).abs() < 0.01, "{usual}");
    assert!(big > usual + 0.1, "{big} after {usual}");
    put_on(&mut s, 0, sb);
    // (this model opens to the biggest size)
    let line = ["4", "12"];
    let want = at(0.5, RERAISE.1 * (price(&s, &line) - RERAISE.0));
    let got = answer(&s, &line).0;
    assert!((got - want).abs() < 0.01, "{got} for {want}");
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
