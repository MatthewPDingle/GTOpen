//! Seats that may not cold call (`no_cold_call_seats`): against a raise they
//! have not acted before, they raise or fold. Where they have nothing else
//! left than a call they keep it, and so do all their later decisions.

use std::sync::{Arc, OnceLock};

use super::{
    archetypes,
    equity::{class_index, EquityTable, NUM_CLASSES},
    *,
};

pub(super) fn table() -> Arc<EquityTable> {
    static T: OnceLock<Arc<EquityTable>> = OnceLock::new();
    T.get_or_init(|| Arc::new(EquityTable::build(200))).clone()
}

/// The game of issue 558: 6-max, 100 bb, no limps, the app's usual sizes.
fn six(barred: &[usize]) -> PreflopConfig {
    serde_json::from_value(serde_json::json!({
        "positions": ["UTG", "HJ", "CO", "BTN", "SB", "BB"],
        "posts": [0.0, 0.0, 0.0, 0.0, 0.5, 1.0], "stack": 100.0, "limp": false,
        "open_raises": [2.5], "raise_mults": [3.0], "raise_mults_oop": [3.5],
        "fourbet_mults": [3.0], "fourbet_mults_oop": [3.5], "caller_extra": 1.0,
        "max_raises": 4, "add_allin": true, "allin_threshold": 0.33,
        "realization": "static", "no_cold_call_seats": barred
    }))
    .unwrap()
}

/// Four players with limps and short stacks behind, few enough to solve.
fn four(barred: &[usize]) -> PreflopConfig {
    serde_json::from_value(serde_json::json!({
        "positions": ["CO", "BTN", "SB", "BB"], "posts": [0.0, 0.0, 0.5, 1.0],
        "stack": 30.0, "limp": true, "open_raises": [2.5], "raise_mults": [3.0],
        "max_raises": 3, "add_allin": true, "realization": "static",
        "no_cold_call_seats": barred
    }))
    .unwrap()
}

pub(super) fn game(cfg: PreflopConfig) -> PreflopSolver {
    PreflopSolver::new(cfg, table()).unwrap()
}

pub(super) fn walk(s: &PreflopSolver, path: &[&str]) -> usize {
    path.iter().fold(0, |node, kind| {
        let a = s.nodes[node].actions.iter().position(|a| a.kind == *kind);
        s.child(node, a.unwrap_or_else(|| panic!("no {kind} on {path:?}")))
    })
}

/// The kinds of action at the end of a line.
pub(super) fn menu(s: &PreflopSolver, path: &[&str]) -> Vec<String> {
    let mut kinds: Vec<_> = (s.nodes[walk(s, path)].actions.iter())
        .map(|a| a.kind.clone())
        .collect();
    kinds.dedup();
    kinds
}

#[test]
fn barred_seats_raise_or_fold_against_a_raise_before_they_acted() {
    let s = game(six(&[1, 2, 4]));
    // facing the open: HJ, CO and SB may not call, BTN and BB may
    assert_eq!(menu(&s, &["raise"]), ["fold", "raise", "jam"]);
    assert_eq!(menu(&s, &["raise", "fold"]), ["fold", "raise", "jam"]);
    let called = &["raise", "fold", "fold"];
    assert_eq!(menu(&s, called), ["fold", "call", "raise", "jam"]);
    // a caller in between changes nothing for the SB
    let small = &["raise", "fold", "fold", "call"];
    assert_eq!(menu(&s, small), ["fold", "raise", "jam"]);
    let big = &["raise", "fold", "fold", "call", "fold"];
    assert_eq!(menu(&s, big), ["fold", "call", "raise", "jam"]);
    // cold against a 3-bet
    assert_eq!(menu(&s, &["raise", "raise"]), ["fold", "raise", "jam"]);
    // having raised, a barred seat may call the next raise
    let opened = &["fold", "raise", "fold", "raise", "fold", "fold"];
    assert_eq!(menu(&s, opened), ["fold", "call", "raise", "jam"]);
    let three_bet = &["raise", "raise", "fold", "fold", "fold", "fold", "raise"];
    assert!(menu(&s, three_bet).contains(&"call".into()));
}

#[test]
fn a_barred_seat_keeps_its_only_way_to_stay_in() {
    let s = game(four(&[0, 1, 2, 3]));
    // a limp is not a cold call, and a limper may call the raise that follows
    assert_eq!(menu(&s, &[]), ["fold", "call", "raise", "jam"]);
    assert_eq!(menu(&s, &["call"]), ["fold", "call", "raise", "jam"]);
    let limper = &["call", "raise", "fold", "fold"];
    assert!(menu(&s, limper).contains(&"call".into()));
    assert!(!menu(&s, &["call", "raise"]).contains(&"call".into()));
    // against an all-in there is nothing to raise with
    assert_eq!(menu(&s, &["jam"]), ["fold", "call"]);
    // the last raise that may be made
    let mut capped = four(&[0, 1, 2, 3]);
    capped.max_raises = 1;
    assert_eq!(menu(&game(capped), &["raise"]), ["fold", "call"]);

    // A short player's all-in could still be raised, but it is a call for the
    // seats behind it. The CO's 8 bb are in: BTN calls or raises all-in.
    let mut short = four(&[1, 2, 3]);
    short.stacks = Some(vec![8.0, 30.0, 30.0, 30.0]);
    let s = game(short);
    let btn = menu(&s, &["jam"]);
    assert!(btn.contains(&"call".into()), "{btn:?}");
    assert!(btn.len() > 2, "the BTN can raise it: {btn:?}");
    // and not once somebody raised over it
    let over = s.nodes[walk(&s, &["jam"])].actions.iter();
    for kind in over.map(|a| a.kind.as_str()).filter(|k| *k == "raise") {
        assert!(!menu(&s, &["jam", kind]).contains(&"call".into()));
    }
}

/// Everywhere in the tree: a barred seat lacks the call exactly where it is
/// cold, faces a raise by a player with chips left, and can raise.
#[test]
fn only_cold_calls_are_gone_and_the_size_estimate_agrees() {
    for cfg in [six(&[1, 2, 4]), four(&[2]), four(&[0, 1, 2, 3])] {
        let s = game(cfg.clone());
        let estimate = estimate_tree(&cfg).unwrap();
        assert_eq!(estimate.nodes as usize, s.nodes.len());
        let n = cfg.positions.len();
        // (node, seats that acted, raiser with chips left)
        let mut stack = vec![(0usize, vec![false; n], None::<bool>)];
        let (mut barred, mut kept) = (0, 0);
        while let Some((i, acted, raise)) = stack.pop() {
            let nd = &s.nodes[i];
            if nd.kind != 0 {
                continue;
            }
            let me = nd.actor as usize;
            let has = |kind: &str| nd.actions.iter().any(|a| a.kind == kind);
            let gone = cfg.no_cold_call_seats.contains(&me)
                && !acted[me]
                && raise == Some(true)
                && (has("raise") || has("jam"));
            assert_eq!(
                gone,
                !has("call") && !has("check") && raise.is_some(),
                "node {i}"
            );
            assert!(nd.actions.len() >= 2);
            barred += gone as usize;
            kept += (!gone && raise.is_some()) as usize;
            for (a, action) in nd.actions.iter().enumerate() {
                let mut acted = acted.clone();
                acted[me] = true;
                let raise = match action.kind.as_str() {
                    "raise" => Some(true),
                    "jam" => Some(false),
                    _ => raise,
                };
                stack.push((s.child(i, a), acted, raise));
            }
        }
        assert!(barred > 0 && kept > 0);
    }
    // the example of the issue is a fifth of the whole game
    assert_eq!(game(six(&[1, 2, 4])).nodes.len(), 3_105);
    assert_eq!(game(six(&[])).nodes.len(), 15_887);
}

#[test]
fn a_seat_that_is_not_at_the_table_is_refused() {
    let err = PreflopSolver::new(six(&[6]), table()).err().unwrap();
    assert!(err.contains("no_cold_call_seats index 6"), "{err}");
    assert!(estimate_tree(&six(&[6])).is_err());
}

/// A calling station on the BTN.
pub(super) fn seat_a_station(s: &mut PreflopSolver) {
    let (name, stats) = (archetypes().into_iter())
        .find(|(name, _)| *name == "Calling station")
        .unwrap();
    let profile = s.generate_profile(1, &stats, name).unwrap().0;
    s.set_table(vec![false; 4], vec![None, Some(profile), None, None])
        .unwrap();
}

/// A player model that would call folds those hands, as it does with its
/// limps in a game without them.
#[test]
fn a_player_model_folds_the_calls_it_may_not_make() {
    let model = |barred: &[usize]| {
        let mut s = game(four(barred));
        s.iterate();
        seat_a_station(&mut s);
        let node = walk(&s, &["raise"]);
        let share = |kind: &str| -> f32 {
            let sigma = s.average_strategy(node);
            (s.nodes[node].actions.iter().enumerate())
                .filter(|(_, a)| a.kind == kind)
                .map(|(a, _)| sigma[a * NUM_CLASSES..][..NUM_CLASSES].iter().sum::<f32>())
                .sum()
        };
        (share("fold"), share("call"), share("raise") + share("jam"))
    };
    let (fold, call, raise) = model(&[]);
    let (fold_barred, call_barred, raise_barred) = model(&[1]);
    assert!(call > 10.0 && call_barred == 0.0);
    assert!((raise - raise_barred).abs() < 1.0, "{raise} {raise_barred}");
    assert!((fold + call - fold_barred).abs() < 1.0);
}

#[test]
fn it_solves() {
    let mut s = game(four(&[1, 2]));
    for _ in 0..600 {
        s.iterate();
    }
    let gaps = s.gaps_and_evs().0;
    let total: f64 = gaps.iter().sum();
    assert!(total < 0.02, "{gaps:?}");
    // aces never fold where the call is gone
    let node = walk(&s, &["raise"]);
    let aces = s.average_strategy(node)[class_index(12, 12, false)];
    assert!(aces < 0.01, "AA folds {aces}");
}

#[test]
fn saves_in_its_own_format_and_loads_back() {
    let path = std::env::temp_dir().join(format!("gtopen-cold-{}.gtop", std::process::id()));
    let name = path.to_str().unwrap();
    let mut s = game(four(&[1, 2]));
    s.iterate();
    s.save_game(name).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"GTOPREFLOPH\n"), "older versions refuse");
    let mut back = PreflopSolver::load_game(name, table()).unwrap();
    assert_eq!(back.cfg.no_cold_call_seats, [1, 2]);
    s.iterate();
    back.iterate();
    assert_eq!(s.arena_snapshot(), back.arena_snapshot());
    // with a trust level the format holds that as well
    seat_a_station(&mut s);
    s.iterate();
    s.set_hero(Some(0)).unwrap();
    s.set_trust(Some(0.5)).unwrap();
    s.iterate();
    s.save_game(name).unwrap();
    assert!(std::fs::read(&path).unwrap().starts_with(b"GTOPREFLOPH\n"));
    let mut back = PreflopSolver::load_game(name, table()).unwrap();
    assert_eq!((back.trust(), back.trust_seats()), (Some(0.5), vec![1]));
    s.iterate();
    back.iterate();
    assert_eq!(s.arena_snapshot(), back.arena_snapshot());
    // the same bytes under an older format's name are refused
    let mut older = bytes;
    older[10] = b'F';
    std::fs::write(&path, older).unwrap();
    let err = PreflopSolver::load_game(name, table()).err().unwrap();
    assert!(err.contains("v17"), "{err}");

    // everyone may cold call: the file is the one it always was
    let plain = game(four(&[]));
    plain.save_game(name).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert!(!bytes.starts_with(b"GTOPREFLOPH\n"));
    assert!(!String::from_utf8_lossy(&bytes[..2000]).contains("no_cold_call"));
    std::fs::remove_file(path).unwrap();
}
