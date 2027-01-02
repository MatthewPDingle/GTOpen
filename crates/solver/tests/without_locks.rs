//! The play without locks beside a solve that has some
//! (`solver::without_locks`): it must stay what Browse showed before the
//! first lock, for two, three and four players, and through a save.

use std::sync::Arc;

use serde_json::Value;
use solver::{
    multiway::{self, MwSolver, MwSpot, MwSpotConfig},
    multiway4::{Mw4Solver, Mw4Spot, Mw4SpotConfig, Mw4TreeConfig},
    parse_sizes,
    tree::{StreetSizing, TreeConfig},
    without_locks::KeepsPlay,
    LockMode, PathStep, Solver, Spot, SpotConfig, Storage,
};

fn a(index: usize) -> PathStep {
    PathStep::Action { index }
}

fn card(card: &str) -> PathStep {
    PathStep::Card { card: card.into() }
}

fn range(freqs: &[f32]) -> LockMode {
    LockMode::Range {
        freqs: freqs.to_vec(),
    }
}

/// The most that the hands of two views differ in what `of` says of them.
fn apart(a: &Value, b: &Value, of: &str) -> f64 {
    let all = |view: &Value| -> Vec<f64> {
        let players = view["players"].as_array().unwrap().iter();
        let hands = players.flat_map(|p| p["hands"].as_array().unwrap());
        let said = hands.flat_map(|h| match &h[of] {
            Value::Array(shares) => shares.clone(),
            one => vec![one.clone()],
        });
        said.map(|x| x.as_f64().unwrap_or(-1.0)).collect()
    };
    let (a, b) = (all(a), all(b));
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(&b)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f64::max)
}

/// The same play: shares and EVs (chips) as close as 16 bits keep them, or as
/// a small save does.
fn same_play(kept: &[Value], before: &[Value], saved: bool) {
    let (share, chips) = if saved { (0.02, 1.0) } else { (1e-4, 0.05) };
    for (i, (kept, before)) in kept.iter().zip(before).enumerate() {
        assert_eq!(
            (&kept["locked"], &kept["actions"]),
            (&before["locked"], &before["actions"])
        );
        for (of, most) in [("strategy", share), ("reach", share), ("ev", chips)] {
            let apart = apart(kept, before, of);
            assert!(apart < most, "view {i}: {of} is {apart} apart");
        }
    }
}

fn two_players(storage: Storage) -> Solver {
    let sizes = || {
        [50, 50, 75].map(|pct| StreetSizing {
            bet: parse_sizes(&pct.to_string()).unwrap(),
            raise: vec![],
            donk: vec![],
        })
    };
    let config = SpotConfig {
        // three suits are alike: of three such river cards one is solved
        board: "KsQs7s2s".to_string(),
        range_oop: "TT,99,88,AKs,AQs,JTs,T9s,KQo".to_string(),
        range_ip: "JJ,TT,AKs,KQs,QJs,98s,AQo".to_string(),
        tree: TreeConfig {
            starting_pot: 60.0,
            effective_stack: 100.0,
            oop: sizes(),
            ip: sizes(),
            ..Default::default()
        },
    };
    Solver::with_storage(Arc::new(Spot::new(config).unwrap()), storage)
}

fn rounds(s: &mut Solver, n: u32) {
    (0..n).for_each(|_| s.iterate());
    s.ensure_symmetric();
}

/// Some decisions of the two-player game, and one below a lock of its own.
fn lines() -> Vec<Vec<PathStep>> {
    let river = |c| vec![a(0), a(0), card(c)];
    let below = |c| [river(c), vec![a(1)]].concat();
    vec![
        vec![],
        vec![a(0)],
        vec![a(1)],
        river("3h"),
        river("3c"),
        below("3h"),
        below("3c"),
    ]
}

fn views(s: &mut Solver) -> Vec<Value> {
    s.ensure_symmetric();
    let views = lines().into_iter().map(|line| s.node_view(&line).unwrap());
    views.map(|v| serde_json::to_value(v).unwrap()).collect()
}

/// The play in `s` without its locks is `before`, and its own is left alone.
fn holds(s: &mut Solver, before: &[Value], saved: bool) {
    let own = views(s);
    let kept = s.without_locks(views).expect("the play is kept");
    same_play(&kept, before, saved);
    assert_eq!(views(s), own);
}

#[test]
fn the_play_without_locks_stays_what_it_was() {
    for storage in [Storage::F32, Storage::Compressed] {
        let mut s = two_players(storage);
        assert!(s.keep_play(None, |_| true) && s.kept().is_none());
        rounds(&mut s, 60);
        let before = views(&mut s);

        // on one of the river cards that are alike, read before the next solve
        // starts: the others hold the lock too from then on
        s.lock_node(
            &[a(0), a(0), card("3h")],
            range(&[0.2, 0.8]),
            "river".into(),
        )
        .unwrap();
        views(&mut s);
        assert!(!s.keep_play(None, |_| false) && s.kept().is_none());
        let mut bytes = 0;
        assert!(s.keep_play(Some(0.3), |n| {
            bytes = n;
            true
        }));
        assert!(bytes > 0 && bytes <= s.arena_bytes() * 51 / 100);
        s.restart_after_locks(s.iteration);
        rounds(&mut s, 30);
        holds(&mut s, &before, false);

        // a second lock changes nothing in it
        s.lock_node(&[a(0)], range(&[0.9, 0.1]), "turn".into())
            .unwrap();
        assert!(s.keep_play(Some(0.1), |_| panic!("it is there")));
        s.restart_after_locks(s.iteration);
        rounds(&mut s, 30);
        holds(&mut s, &before, false);
        assert_eq!(s.kept().unwrap().pct, Some(0.3));

        // a solve without locks needs no other play beside it
        s.clear_all_locks();
        holds(&mut s, &before, false);
        assert!(s.keep_play(None, |_| true) && s.kept().is_none());
    }
}

#[test]
fn a_read_that_panics_leaves_the_solve_as_it_was() {
    let mut s = two_players(Storage::F32);
    rounds(&mut s, 10);
    s.lock_node(&[], range(&[0.5, 0.5]), "root".into()).unwrap();
    s.keep_play(None, |_| true);
    rounds(&mut s, 5);
    let own = views(&mut s);
    let read = std::panic::AssertUnwindSafe(|| s.without_locks(|_| panic!("as meant")));
    assert!(std::panic::catch_unwind(read).is_err());
    assert_eq!(views(&mut s), own);
    assert!(s.kept().is_some());
}

/// Save `s` and open it again.
fn through_file(s: &Solver, tag: &str, room: bool) -> Solver {
    let name = format!("gto_without_locks_{}_{tag}.gto", std::process::id());
    let path = std::env::temp_dir().join(name);
    s.save_small(path.to_str().unwrap(), None).unwrap();
    let back = Solver::load_with_room(path.to_str().unwrap(), Storage::F32, |_| room).unwrap();
    std::fs::remove_file(path).unwrap();
    back
}

#[test]
fn a_save_holds_both_plays() {
    let mut s = two_players(Storage::F32);
    rounds(&mut s, 60);
    let before = views(&mut s);
    s.lock_node(
        &[a(0), a(0), card("3h")],
        range(&[0.2, 0.8]),
        "river".into(),
    )
    .unwrap();

    // saved between the lock and the next solve: that one still keeps it
    let mut early = through_file(&s, "early", true);
    assert!(early.keep_play(None, |_| true));
    rounds(&mut early, 5);
    holds(&mut early, &before, true);

    s.keep_play(Some(0.3), |_| true);
    rounds(&mut s, 30);
    let mut late = through_file(&s, "late", true);
    holds(&mut late, &before, true);
    assert_eq!(late.kept().unwrap().pct, Some(0.3));
    // what it says now is no longer a play without locks
    assert!(!late.answers_without_locks());
    assert!(through_file(&s, "full", false).kept().is_none());
}

#[test]
fn three_players() {
    let street = serde_json::json!({"bet": [{"PotPct": 75.0}], "raise": [], "donk": []});
    let config: MwSpotConfig = serde_json::from_value(serde_json::json!({
        "board": "Ks9s4d7h",
        "ranges": ["TT,99,AKs,87s", "JJ,KQs,T9s,AKo", "QQ,KJs,98s,AQs"],
        "tree": {
            "starting_pot": 30.0,
            "stacks": [60.0, 60.0, 60.0],
            "sizing": vec![vec![street; 3]; 3],
        },
    }))
    .unwrap();
    let mut s = MwSolver::new(Arc::new(MwSpot::new(config).unwrap()), Storage::F32);
    let lines = [
        vec![],
        vec![a(0)],
        vec![a(0), a(1)],
        vec![a(0), a(0), a(0), card("2c")],
    ];
    let views = |s: &mut MwSolver| -> Vec<Value> {
        s.ensure_symmetric();
        let view = |line: &Vec<PathStep>| multiway::query::node_view(s, line).unwrap();
        let views = lines.iter().map(view);
        views.map(|v| serde_json::to_value(v).unwrap()).collect()
    };
    (0..40).for_each(|_| s.iterate());
    let before = views(&mut s);
    s.lock_node(&[a(0)], range(&[0.1, 0.9]), "one".into())
        .unwrap();
    assert!(s.keep_play(Some(0.5), |_| true));
    s.restart_after_locks(s.iteration);
    (0..20).for_each(|_| s.iterate());
    let own = views(&mut s);
    assert!(apart(&own[0], &before[0], "strategy") > 0.05);

    let mut file = Vec::new();
    multiway::save::save_small(&s, None, &mut file).unwrap();
    multiway::save::check(std::io::Cursor::new(&file), None).unwrap();
    let (mut loaded, _) = multiway::save::load(&file[..], Storage::F32).unwrap();
    assert!(!loaded.answers_without_locks());
    for (s, saved) in [(&mut s, false), (&mut loaded, true)] {
        let kept = s.without_locks(views).expect("the play is kept");
        same_play(&kept, &before, saved);
    }
    assert_eq!(views(&mut s), own);
}

#[test]
fn four_players() {
    let sizes = parse_sizes("50").unwrap();
    let mut config = Mw4SpotConfig::new(
        "KsQs2d7h",
        ["AA,AKs", "KK,JJ", "QQ,AJs", "TT,KJs"],
        Mw4TreeConfig::uniform(20.0, 32.0, &sizes, &[]),
    );
    config.tree.max_raises = 1;
    let spot = Arc::new(Mw4Spot::new(config).unwrap());
    let mut s = Mw4Solver::new(spot, Storage::F32);
    let lines = [
        vec![],
        vec![a(0)],
        vec![a(1)],
        vec![a(0), a(0), a(0), a(0), card("3c")],
    ];
    let views = |s: &mut Mw4Solver| -> Vec<Value> {
        let views = lines.iter().map(|line| s.node_view(line).unwrap());
        views.map(|v| serde_json::to_value(v).unwrap()).collect()
    };
    (0..6).for_each(|_| assert!(s.iterate()));
    let before = views(&mut s);
    s.lock_node(&[a(0)], range(&[0.1, 0.9])).unwrap();
    assert!(s.keep_play(Some(0.5), |_| true));
    (0..4).for_each(|_| assert!(s.iterate()));
    let own = views(&mut s);

    let mut file = Vec::new();
    s.save(&mut file).unwrap();
    let mut loaded = Mw4Solver::load(&file[..], 1 << 24, u64::MAX).unwrap();
    let full = Mw4Solver::load(&file[..], 1 << 24, s.arena_bytes()).unwrap();
    assert!(full.kept().is_none() && !full.answers_without_locks());
    for s in [&mut s, &mut loaded] {
        let kept = s.without_locks(views).expect("the play is kept");
        same_play(&kept, &before, false);
        assert_eq!(views(s), own);
    }
}
