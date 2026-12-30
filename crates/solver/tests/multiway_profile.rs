//! Player models in three-player pots: one or two of the players are locked to
//! HUD stats, the others answer. The heads-up suite is `postflop_profile.rs`.

use std::{io::Cursor, sync::Arc};

use solver::{
    cfr::Algorithm,
    multiway::{
        query::{node_view, walk},
        save,
        tree::KIND_ACTION,
        MwSolver, MwSpot, MwSpotConfig, MwTreeConfig, NP,
    },
    query::{
        BettingKind, ContextualBetCell, ContextualBetting, PathStep, PostflopPotType,
        PostflopStats, ProfileLockSummary,
    },
    store::Storage,
    tree::{parse_sizes, Action, StreetSizing, TreeConfig, SENTINEL},
    LockMode, Solver, Spot, SpotConfig,
};

const RANGES: [&str; NP] = [
    "AA,KK,QQ,99,77,AQs,KQs,QJs,T9s,87s,AQo,A5s",
    "KK,JJ,TT,88,AKs,AQs,KQs,JTs,98s,KJs,AKo",
    "AA,QQ,JJ,99,66,AJs,KQs,QTs,JTs,76s,AQo",
];
const RIVER: &str = "Qs7h2d5c9h";
const TURN: &str = "Qs7h2d5c";
/// Clubs and diamonds are alike here.
const TURN_ALIKE: &str = "Qs7s2h5s";

/// Bets and raises for one street, in percent of the pot.
type Menu = (&'static str, &'static str);
const NONE: Menu = ("", "");

fn sizing((bet, raise): Menu) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    }
}

/// A pot of 10 with the menus of the flop, the turn and the river.
fn config(board: &str, stacks: [f64; NP], menus: [Menu; 3]) -> MwSpotConfig {
    let mut tree = MwTreeConfig::uniform(10.0, stacks[0], &[], &[]);
    tree.stacks = stacks;
    tree.sizing = std::array::from_fn(|_| menus.map(sizing));
    MwSpotConfig {
        board: board.into(),
        ranges: RANGES.map(String::from),
        tree,
        seats: None,
    }
}

/// In 16 bits a number, as Browse solves where memory is short.
fn solve(config: MwSpotConfig, rounds: usize) -> MwSolver {
    solve_in(Storage::Compressed, config, rounds)
}

/// `Storage::F32` still tells how rarely a hand plays what it gave up on, so
/// a model can move every hand and meets any percentage.
fn solve_in(storage: Storage, config: MwSpotConfig, rounds: usize) -> MwSolver {
    let mut s = MwSolver::new(Arc::new(MwSpot::new(config).unwrap()), storage);
    play(&mut s, rounds);
    s
}

fn play(s: &mut MwSolver, rounds: usize) {
    for _ in 0..rounds {
        s.iterate();
    }
}

fn river_config() -> MwSpotConfig {
    config(RIVER, [40.0; NP], [NONE, NONE, ("50", "100")])
}

fn river(rounds: usize) -> MwSolver {
    solve(river_config(), rounds)
}

fn stats() -> PostflopStats {
    PostflopStats {
        contextual_betting: None,
        cbet: [80.0, 60.0, 40.0],
        fold_to_bet: [65.0, 60.0, 55.0],
        fold_to_pot: None,
        raise_bet: 8.0,
        donk: 10.0,
        bet_size: "min".into(),
        lead: None,
        stab: None,
        bet_pct: None,
    }
}

/// Folds three times out of four and hardly ever bets.
fn nit() -> PostflopStats {
    PostflopStats {
        cbet: [30.0, 25.0, 20.0],
        fold_to_bet: [75.0; 3],
        raise_bet: 3.0,
        donk: 5.0,
        ..stats()
    }
}

/// Calls nearly everything and stabs at what is checked to them.
fn station() -> PostflopStats {
    PostflopStats {
        cbet: [40.0, 35.0, 30.0],
        fold_to_bet: [15.0, 18.0, 20.0],
        raise_bet: 4.0,
        lead: Some(8.0),
        stab: Some(45.0),
        ..stats()
    }
}

/// Actions of a line by their number: 0 checks or folds, 1 calls or bets.
fn line(acts: &[usize]) -> Vec<PathStep> {
    let step = |&index: &usize| PathStep::Action { index };
    acts.iter().map(step).collect()
}

/// A line of the first street, a card, and a line of the next.
fn over(first: &[usize], card: &str, then: &[usize]) -> Vec<PathStep> {
    let card = PathStep::Card { card: card.into() };
    [line(first), vec![card], line(then)].concat()
}

/// How often the player to act after `path` takes each action, over the hands
/// that get there.
fn shares(s: &MwSolver, path: &[PathStep]) -> Vec<(Action, f64)> {
    let (idx, reach, _) = walk(s, &s.canonical_path(path)).unwrap();
    let node = &s.spot.tree.nodes[idx as usize];
    let (reach, sigma) = (&reach[node.player as usize], s.average_strategy(idx));
    let all: f64 = reach.iter().map(|&w| w as f64).sum();
    let share = |row: &[f32]| {
        let taken = reach.iter().zip(row).map(|(&w, &x)| w as f64 * x as f64);
        taken.sum::<f64>() / all
    };
    let rows = sigma.chunks_exact(reach.len()).map(share);
    let acts = s.spot.tree.node_actions(node);
    acts.iter().copied().zip(rows).collect()
}

fn folds(s: &MwSolver, path: &[PathStep]) -> f64 {
    let fold = |(act, _): &&(Action, f64)| matches!(act, Action::Fold);
    shares(s, path).iter().find(fold).expect("a bet to face").1
}

fn bets(s: &MwSolver, path: &[PathStep]) -> f64 {
    let bet = |(act, _): &&(Action, f64)| act.is_aggressive();
    shares(s, path).iter().filter(bet).map(|x| x.1).sum()
}

/// What the model that holds the decision after `path` was told there.
fn told(s: &MwSolver, path: &[PathStep]) -> String {
    let (idx, _, _) = walk(s, &s.canonical_path(path)).unwrap();
    let label = s.lock_labels.get(&idx);
    label.unwrap_or_else(|| panic!("free: {path:?}")).clone()
}

/// The way to every decision of `player` on a board with no card to come.
fn decisions(s: &MwSolver, player: usize) -> Vec<Vec<PathStep>> {
    let (mut found, mut open) = (Vec::new(), vec![Vec::new()]);
    while let Some(acts) = open.pop() {
        let at = walk(s, &line(&acts)).unwrap().0;
        let node = &s.spot.tree.nodes[at as usize];
        if node.kind != KIND_ACTION {
            continue;
        }
        if node.player as usize == player {
            found.push(line(&acts));
        }
        open.extend((0..node.num_children as usize).map(|a| [&acts[..], &[a]].concat()));
    }
    found
}

fn row(summary: &ProfileLockSummary, label: &str) -> (f32, f32) {
    let row = summary.rows.iter().find(|r| r.label == label);
    let row = row.unwrap_or_else(|| panic!("no row {label}: {:?}", summary.rows));
    (row.target, row.achieved)
}

/// The locks of one player's model, in the order of the tree.
fn model(s: &MwSolver, player: usize) -> Vec<(u32, Vec<f32>, String)> {
    let mut out: Vec<_> = (s.locks.iter())
        .filter(|(idx, _)| s.spot.tree.nodes[**idx as usize].player as usize == player)
        .map(|(idx, sigma)| (*idx, sigma.clone(), s.lock_labels[idx].clone()))
        .filter(|(_, _, label)| label.starts_with("profile:"))
        .collect();
    out.sort_by_key(|lock| lock.0);
    out
}

#[test]
fn a_model_hits_its_targets_on_every_street() {
    // a flop with bets on all three streets; three suits are alike on it
    let menus = [("50", ""), ("50", ""), ("50", "")];
    let mut flop = solve(config("Qs7s2s", [20.0; NP], menus), 6);
    let summary = flop.lock_profile(1, &stats(), Some(1)).unwrap();
    println!("flop, {} locks: {:#?}", summary.locked, summary.rows);
    for street in ["flop", "turn", "river"] {
        for what in ["bet (initiative)", "fold vs bet"] {
            let (target, achieved) = row(&summary, &format!("{street} {what}"));
            assert!((target - achieved).abs() < 1.0, "{street} {what}");
        }
    }
    // a c-bet of 80%, and folds of 65% to a bet of 40% are 70% to one of half
    // the pot with two players left, 81% with three
    assert!((bets(&flop, &line(&[0])) - 0.80).abs() < 0.005);
    assert!((folds(&flop, &line(&[1])) - 0.807).abs() < 0.005);
    assert!((folds(&flop, &line(&[0, 0, 1, 0])) - 0.699).abs() < 0.005);

    // a turn solved until most hands play one way
    let menus = [NONE, ("50", "100"), ("50", "")];
    let mut turn = solve_in(Storage::F32, config(TURN, [40.0; NP], menus), 150);
    let solved = shares(&turn, &line(&[0]));
    let before = turn.average_strategy(walk(&turn, &line(&[0])).unwrap().0);
    let summary = turn.lock_profile(1, &stats(), Some(1)).unwrap();
    println!("turn, {} locks: {:#?}", summary.locked, summary.rows);
    println!("solved {solved:?}, model {:?}", shares(&turn, &line(&[0])));
    assert_eq!(summary.rows.len(), 7, "all there is after a flop");
    for r in &summary.rows {
        assert!((r.target - r.achieved).abs() < 1.0, "{r:?}");
    }
    // who bets still follows the solve: a hand it bets more never bets less
    let after = turn.average_strategy(walk(&turn, &line(&[0])).unwrap().0);
    let nh = turn.spot.hands[1].len();
    let mut hands: Vec<(f32, f32)> = (0..nh).map(|h| (before[nh + h], after[nh + h])).collect();
    hands.sort_by(|a, b| a.0.total_cmp(&b.0));
    for pair in hands.windows(2) {
        assert!(pair[1].1 >= pair[0].1 - 1e-5, "{pair:?}");
    }
}

#[test]
fn two_players_have_a_model_each() {
    let menus = [NONE, ("50", ""), ("50", "")];
    let mut s = solve_in(Storage::F32, config(TURN, [40.0; NP], menus), 60);
    // the user's own lock: the answerer in the middle bets half the time
    let mine = line(&[0]);
    let freqs = vec![0.5, 0.5];
    s.lock_node(&mine, LockMode::Range { freqs }, "my read".into())
        .unwrap();
    let own = walk(&s, &mine).unwrap().0;
    let own_lock = s.locks[&own].clone();

    let first = s.lock_profile(0, &nit(), Some(2)).unwrap();
    let nit_locks = model(&s, 0);
    let second = s.lock_profile(2, &station(), Some(2)).unwrap();
    println!("nit {:#?}\nstation {:#?}", first.rows, second.rows);
    for r in first.rows.iter().chain(&second.rows) {
        assert!((r.target - r.achieved).abs() < 1.0, "{r:?}");
    }
    assert_eq!(s.profile_lock_counts(), [first.locked, 0, second.locked]);
    assert!(first.locked > 500 && second.locked > 500);
    assert_eq!(model(&s, 0), nit_locks, "the first model is as it was");

    // both play their own way: against a bet of half the pot, all three in
    let first_folds = folds(&s, &line(&[0, 0, 1]));
    let second_folds = folds(&s, &line(&[1, 1]));
    println!("nit folds {first_folds:.3}, station {second_folds:.3}");
    assert!(first_folds > 0.85 && second_folds < 0.35);

    // the order they were put on in does not matter
    let station_locks = model(&s, 2);
    assert_eq!(s.clear_profile_locks(), first.locked + second.locked);
    s.lock_profile(2, &station(), Some(2)).unwrap();
    s.lock_profile(0, &nit(), Some(2)).unwrap();
    assert!(model(&s, 0) == nit_locks && model(&s, 2) == station_locks);

    // another model for one player replaces theirs alone
    s.lock_profile(0, &station(), Some(2)).unwrap();
    assert!(model(&s, 0) != nit_locks && model(&s, 2) == station_locks);
    assert_eq!(s.clear_profile_locks_for(0), Ok(first.locked));
    assert_eq!(s.profile_lock_counts(), [0, 0, second.locked]);
    assert!(model(&s, 2) == station_locks);
    assert_eq!(s.clear_profile_locks_for(0), Ok(0));

    // all of them go, and the user's own lock is as it was all along
    assert_eq!(s.clear_profile_locks(), second.locked);
    assert_eq!(s.list_locks(), ["my read"]);
    assert_eq!(s.locks[&own], own_lock);
}

#[test]
fn a_lock_of_the_user_wins() {
    let mut s = river(200);
    // the player in the middle never bets, and calls a bet every time
    let (root, facing) = (line(&[0]), line(&[1]));
    for (path, freqs, name) in [
        (&root, vec![1.0, 0.0], "never bets"),
        (&facing, vec![0.0, 1.0, 0.0], "always calls"),
    ] {
        s.lock_node(path, LockMode::Range { freqs }, name.into())
            .unwrap();
    }
    let mine = s.locks.clone();
    let summary = s.lock_profile(1, &stats(), Some(1)).unwrap();
    for (idx, sigma) in &mine {
        assert_eq!(&s.locks[idx], sigma);
    }
    assert!(bets(&s, &root) < 1e-6 && folds(&s, &facing) < 1e-6);
    // the way to later decisions goes through them: nobody raises a bet that
    // is never made, so the model has nothing to say there
    let raised = walk(&s, &line(&[0, 1, 0, 2])).unwrap().0;
    assert_eq!(s.spot.tree.nodes[raised as usize].player, 1);
    assert!(!s.locks.contains_key(&raised));

    // the list shows the two manual locks (profile locks are counted, not listed)
    let all = s.locks_view();
    let view = s.locks_view_by_seat();
    assert_eq!(view.profile, [0, summary.locked, 0]);
    assert_eq!(all.profile, [0, summary.locked]);
    assert_eq!(all.locks.len(), 2);
    let text = |v: Vec<solver::LockView>| serde_json::to_string(&v).unwrap();
    assert_eq!(text(view.locks), text(all.locks));

    assert_eq!(s.clear_profile_locks(), summary.locked);
    assert_eq!(s.locks, mine);
    assert_eq!(s.list_locks(), ["always calls", "never bets"]);
}

/// A lock below a decision of the model lists how often the hands that get
/// there play it, so the list has to know the model on the way.
#[test]
fn the_list_weighs_a_lock_by_the_model_above_it() {
    let mut s = solve(config(TURN, [40.0; NP], [NONE, ("50", ""), ("50", "")]), 40);
    let below = over(&[1, 1, 1], "3c", &[0]);
    s.lock_node(&below, LockMode::Freeze, "river".into())
        .unwrap();
    let alone = s.locks_view_by_seat().locks[0].freqs.clone();
    s.lock_profile(1, &nit(), Some(0)).unwrap();
    let locks = s.locks.clone();
    let view = s.locks_view_by_seat();
    assert_eq!(s.locks, locks, "looking changes nothing");
    let full = s.locks_view().locks;
    let full = full.iter().find(|l| l.label == "river").unwrap();
    assert_eq!(view.locks.len(), 1);
    assert_eq!(view.locks[0].freqs, full.freqs);
    assert_ne!(view.locks[0].freqs, alone, "the model brings other hands");
}

#[test]
fn putting_a_model_on_again_changes_nothing() {
    let mut s = solve(
        config(TURN, [40.0; NP], [NONE, ("50", "100"), ("50", "")]),
        40,
    );
    s.lock_profile(2, &station(), Some(0)).unwrap();
    let first = s.lock_profile(0, &stats(), Some(0)).unwrap();
    let (locks, labels) = (s.locks.clone(), s.lock_labels.clone());
    let again = s.lock_profile(0, &stats(), Some(0)).unwrap();
    assert!(s.locks == locks && s.lock_labels == labels);
    let text = |x: &ProfileLockSummary| serde_json::to_string(x).unwrap();
    assert_eq!(text(&first), text(&again));

    // nor after the others answered it: it starts from the solve before the
    // locks, and what is solved stays valid
    assert!(s.locks_moved() && s.restart_after_locks(s.iteration));
    play(&mut s, 20);
    let solved_on = s
        .record_lock_edit(|s| Ok((s.lock_profile(0, &stats(), Some(0))?, "again".into())))
        .unwrap();
    assert!(s.locks == locks && s.lock_labels == labels);
    assert!(!s.locks_moved() && s.lock_history().undo.is_empty());
    for (a, b) in first.rows.iter().zip(&solved_on.rows) {
        assert_eq!(a.label, b.label);
        assert!((a.target - b.target).abs() < 0.01 && (a.achieved - b.achieved).abs() < 0.01);
    }

    // but a slightly different one is another model
    assert!((bets(&s, &[]) - 0.600).abs() < 0.0005);
    let other = PostflopStats {
        cbet: [80.0, 60.2, 40.0],
        ..stats()
    };
    s.lock_profile(0, &other, Some(0)).unwrap();
    assert!(s.locks_moved() && (bets(&s, &[]) - 0.602).abs() < 0.0005);
}

#[test]
fn a_model_that_cannot_be_put_on_changes_nothing() {
    let mut fresh = river(0);
    let err = fresh.lock_profile(1, &stats(), None).unwrap_err();
    assert!(err.contains("solve the spot first"), "{err}");
    assert!(fresh.locks.is_empty() && !fresh.locks_moved());

    let mut s = river(20);
    s.lock_profile(1, &nit(), Some(0)).unwrap();
    let (locks, labels) = (s.locks.clone(), s.lock_labels.clone());
    let bad = PostflopStats {
        lead: Some(101.0),
        ..stats()
    };
    for (villain, stats, aggressor) in [
        (3, &stats(), None),
        (1, &stats(), Some(3)),
        (usize::MAX, &stats(), None),
        (1, &bad, Some(0)),
    ] {
        assert!(s.lock_profile(villain, stats, aggressor).is_err());
    }
    assert!(s.clear_profile_locks_for(3).is_err());
    assert!(s.locks == locks && s.lock_labels == labels);
}

/// The point of a model: the others make more against a player who folds too
/// much than against one who defends.
#[test]
fn the_others_gain_from_a_player_who_folds_too_much() {
    let mut s = solve_in(Storage::F32, river_config(), 600);
    let (base, gaps) = s.exploitability();
    println!("solve: EVs {base:.3?}, gaps {gaps:.4?}");
    // the last player faces half the pot: from the first, alone and with a
    // call in front, and from the middle one
    let facing = [line(&[1, 0]), line(&[1, 1]), line(&[0, 1])];
    let seen = |s: &MwSolver| facing.each_ref().map(|path| folds(s, path));
    println!("the last player folds {:.3?}", seen(&s));

    // the last player alone, then the last two
    let mut evs = Vec::new();
    for villains in [vec![2], vec![1, 2]] {
        for &p in &villains {
            let out = s.lock_profile(p, &nit(), Some(1)).unwrap();
            for r in &out.rows {
                println!(
                    "P{} {}: {:.1} of {:.1}",
                    p + 1,
                    r.label,
                    r.achieved,
                    r.target
                );
                assert!((r.target - r.achieved).abs() < 1.0, "{r:?}");
            }
        }
        let (_, before) = s.exploitability();
        assert!(s.restart_after_locks(s.iteration));
        play(&mut s, 600);
        let (ev, gaps) = s.exploitability();
        println!("{villains:?}: EVs {ev:.3?}, gaps {before:.3?} before, {gaps:.4?} after");
        assert!(before[0] > gaps[0] + 0.05, "there was an answer to find");
        assert!(gaps[0] < 0.01, "and the first player found it");
        // what the model was told is what it still does
        for (share, told) in seen(&s).into_iter().zip([0.75, 0.8936, 0.8936]) {
            assert!((share - told).abs() < 0.001, "{share}");
        }
        evs.push(ev[0]);
    }
    assert!(evs[0] > base[0] + 0.1, "{base:?} {evs:?}");
    assert!(evs[1] > evs[0] + 0.1, "{base:?} {evs:?}");
}

/// A hand the solve plays one way every time keeps doing so, as heads-up. In
/// 16 bits a well solved river has many of those, and the model misses its
/// percentage. The summary says so, and says what is played.
#[test]
fn hands_that_play_one_way_keep_doing_so() {
    let mut s = river(600);
    let lines = decisions(&s, 2);
    let plays = |s: &MwSolver| -> Vec<Vec<f32>> {
        let play = |path: &Vec<PathStep>| s.average_strategy(walk(s, path).unwrap().0);
        lines.iter().map(play).collect()
    };
    let solved = plays(&s);
    let out = s.lock_profile(2, &nit(), Some(1)).unwrap();
    let mut always = 0;
    for (was, is) in solved.concat().iter().zip(&plays(&s).concat()) {
        if *was == 1.0 {
            assert!(*is > 0.9999, "{is}");
            always += 1;
        }
    }
    let (mut arrive, mut fold) = (0.0, 0.0);
    for path in &lines {
        let here: f32 = walk(&s, path).unwrap().1[2].iter().sum();
        let faces = |acts: &[(Action, f64)]| matches!(acts[0].0, Action::Fold);
        if here > 0.0 && faces(&shares(&s, path)) {
            arrive += here as f64;
            fold += here as f64 * folds(&s, path);
        }
    }
    let (target, achieved) = row(&out, "river fold vs bet");
    println!("{always} hands stay, folds {achieved:.1} of {target:.1}");
    assert!((achieved as f64 - fold / arrive * 100.0).abs() < 0.01);
    assert!(always > 0);
}

/// A solve goes over to full numbers with what it has learned, and from there
/// on learns how rare a rare action is, so that a model meets its percentage.
#[test]
fn a_solve_goes_on_in_full_numbers() {
    for algo in [Algorithm::Dcfr, Algorithm::PcfrPlus] {
        let mut s = MwSolver::new(
            Arc::new(MwSpot::new(river_config()).unwrap()),
            Storage::Compressed,
        );
        s.algo = algo;
        play(&mut s, 20);
        let held = |s: &MwSolver| -> Vec<Vec<f32>> {
            let mut all = Vec::new();
            for (i, n) in s.spot.tree.nodes.iter().enumerate() {
                if n.kind != KIND_ACTION {
                    continue;
                }
                let p = n.player as usize;
                let stores = [&s.regrets[p], &s.strat[p]];
                for store in stores.into_iter().chain(s.preds.as_ref().map(|x| &x[p])) {
                    let mut block = vec![0.0; n.num_children as usize * s.spot.hands[p].len()];
                    // SAFETY: nobody solves meanwhile.
                    unsafe { store.read_f32(i as u32, n.data_offset, block.len(), &mut block) };
                    all.push(block);
                }
            }
            all
        };
        let (before, small) = (held(&s), s.arena_bytes());
        s.keep_in(Storage::F32);
        assert!(before == held(&s), "{algo:?}");
        let arenas = if s.preds.is_some() { 3 } else { 2 };
        let full = s.spot.arena_bytes(Storage::F32) / 2 * arenas;
        assert_eq!((s.storage, s.arena_bytes()), (Storage::F32, full));
        // and back, as for a card with less room than the last time
        s.keep_in(Storage::Compressed);
        assert!(before == held(&s), "{algo:?}");
        assert_eq!((s.storage, s.arena_bytes()), (Storage::Compressed, small));
        s.keep_in(Storage::F32);

        play(&mut s, 580);
        let out = s.lock_profile(2, &nit(), Some(1)).unwrap();
        let (target, achieved) = row(&out, "river fold vs bet");
        assert!(
            (target - achieved).abs() < 1.0,
            "{algo:?}: {achieved} of {target}"
        );
    }
}

/// Runouts that are the same but for the names of the suits read the same,
/// and the locks stand where the solver, the card and a save look for them.
#[test]
fn a_model_plays_mirrored_runouts_alike() {
    let spot = || config(TURN_ALIKE, [40.0; NP], [NONE, ("50", ""), ("50", "")]);
    let mut s = solve(spot(), 40);
    assert_eq!(s.spot.suit_perms.len(), 2);
    s.lock_profile(1, &stats(), Some(1)).unwrap();
    let locks: Vec<(u32, Vec<f32>)> = s.locks.clone().into_iter().collect();
    save::validate_locks(&s.spot, &locks, true).unwrap();
    s.ensure_symmetric();

    for then in [vec![0], vec![1]] {
        let [clubs, diamonds] = ["3c", "3d"].map(|card| over(&[0, 0, 0], card, &then));
        let views = [&clubs, &diamonds].map(|path| node_view(&s, path).unwrap());
        assert!(views.iter().all(|v| v.locked && v.player == Some(1)));
        let swap = |combo: &str| -> String {
            let other = |c: char| match c {
                'c' => 'd',
                'd' => 'c',
                c => c,
            };
            combo.chars().map(other).collect()
        };
        let cards = |combo: &str| {
            let mut two = [combo[..2].to_string(), combo[2..].to_string()];
            two.sort();
            two
        };
        for hand in &views[0].players[1].hands {
            let twin = cards(&swap(&hand.combo));
            let twin = (views[1].players[1].hands.iter())
                .find(|h| cards(&h.combo) == twin)
                .unwrap();
            assert_eq!(hand.strategy, twin.strategy, "{}", hand.combo);
        }
        // the branch that is not solved holds a copy (in 16 bits)
        let twin = walk(&s, &diamonds).unwrap().0;
        let solved = walk(&s, &clubs).unwrap().0;
        assert!(s.locks.contains_key(&solved) && !s.locks.contains_key(&twin));
        let d_to_c = (s.spot.suit_perms.iter())
            .position(|p| *p != [0, 1, 2, 3])
            .unwrap();
        let (lock, copy) = (&s.locks[&solved], s.average_strategy(twin));
        let nh = s.spot.hands[1].len();
        for (i, &x) in copy.iter().enumerate() {
            let hand = s.spot.hand_perm[1][d_to_c][i % nh] as usize;
            let want = lock[i / nh * nh + hand];
            assert!((x - want).abs() < 1e-4, "{x} and {want}");
        }
    }

    // with every branch solved on its own the model says the same (in 16 bits
    // the two solves round at random, each its own way)
    let mut half = solve_in(Storage::F32, spot(), 40);
    let mut whole = solve_in(Storage::F32, spot(), 0);
    whole.use_isomorphism = false;
    play(&mut whole, 40);
    let summary = half.lock_profile(1, &stats(), Some(1)).unwrap();
    let every = whole.lock_profile(1, &stats(), Some(1)).unwrap();
    let decisions = (whole.spot.tree.nodes.iter())
        .filter(|n| n.kind == KIND_ACTION && n.player == 1)
        .count();
    println!("{} locks, {} of {decisions}", summary.locked, every.locked);
    assert_eq!(every.locked, decisions, "not one is left out");
    assert!(summary.locked < decisions * 3 / 4);
    for (a, b) in summary.rows.iter().zip(&every.rows) {
        assert_eq!(a.label, b.label);
        assert!((a.target - b.target).abs() < 0.1, "{a:?} {b:?}");
        assert!((a.achieved - b.achieved).abs() < 0.1, "{a:?} {b:?}");
    }
}

/// Three streets of cards leave a line no less likely to be locked: the odds
/// of a runout do not count against how often the player gets there.
#[test]
fn rare_rivers_are_locked_too() {
    let menus = [("50", "100"), ("50", ""), ("50", "")];
    let mut s = solve(config("Qs7s2s", [300.0; NP], menus), 4);
    let tight = PostflopStats {
        fold_to_bet: [75.0; 3],
        raise_bet: 2.0,
        ..stats()
    };
    s.lock_profile(0, &tight, Some(2)).unwrap();
    // check-raise the flop (2% do), call a bet on the turn, face one more
    let flop = over(&[0, 0, 1, 2, 0, 1], "3c", &[0, 1, 1]);
    let river = [flop, over(&[], "4d", &[0, 1])].concat();
    let label = told(&s, &river);
    assert!(label.starts_with("profile: P1 river fold"), "{label}");
}

/// Everything here reads the same for two players and for three when the
/// third only checks and has folded before there is a bet to answer: the
/// numbers of a profile mean one thing.
#[test]
fn sizes_and_rates_are_read_as_heads_up() {
    let boards = [(2, RIVER), (1, TURN), (0, "Qs7h2d")];
    let profiles = [
        stats(),
        station(),
        PostflopStats {
            fold_to_pot: Some(80.0),
            bet_pct: Some(75.0),
            ..nit()
        },
        PostflopStats {
            fold_to_bet: [100.0, 0.0, 45.0],
            raise_bet: 30.0,
            bet_size: "max".into(),
            ..stats()
        },
    ];
    let mut compared = 0;
    for (street, board) in boards {
        let mut menus = [NONE; 3];
        menus[street] = ("20,75,150,a", "60,a");
        let three = config(board, [60.0; NP], menus);
        let rows = menus.map(sizing);
        let two = SpotConfig {
            board: board.into(),
            range_oop: RANGES[1].into(),
            range_ip: RANGES[2].into(),
            tree: TreeConfig {
                starting_pot: 10.0,
                effective_stack: 60.0,
                oop: rows.clone(),
                ip: rows,
                allin_threshold: three.tree.allin_threshold,
                max_raises: three.tree.max_raises,
                ..Default::default()
            },
        };
        let mut two = Solver::new(Arc::new(Spot::new(two).unwrap()));
        two.iterate();
        let mut three = solve(three, 1);

        for profile in &profiles {
            // the last and the first to act, against the one in the middle or
            // whoever bets into them
            for (in_two, in_three) in [(1, 2), (0, 0)] {
                for initiative in [None, Some(false), Some(true)] {
                    let other = [1, 0][in_two];
                    let who = |mine: bool| if mine { in_two } else { other };
                    let seat = |p: usize| if p == in_two { in_three } else { 1 };
                    let pf = initiative.map(who);
                    two.lock_profile(in_two, profile, pf).unwrap();
                    let pf = pf.map(seat);
                    three.lock_profile(in_three, profile, pf).unwrap();
                    let name = format!(" P{}", in_three + 1);
                    for (hu, mw) in same_lines(in_two) {
                        // (free in both: a size the model never bets)
                        let want = two.lock_labels.get(&down(&two.spot.tree, &hu));
                        let at = walk(&three, &line(&mw)).unwrap().0;
                        let got = three.lock_labels.get(&at);
                        let got = got.map(|label| label.replacen(&name, "", 1));
                        assert_eq!(got.as_ref(), want, "{hu:?} {mw:?}");
                        compared += want.is_some() as usize;
                    }
                }
            }
        }
    }
    println!("{compared} decisions alike");
    assert!(compared > 400);
}

/// Lines with a decision of the modeled player at the end, for two players
/// and for three.
fn same_lines(villain: usize) -> Vec<(Vec<usize>, Vec<usize>)> {
    let mut out = Vec::new();
    for size in 1..=4 {
        out.push(match villain {
            // the other bets
            1 => (vec![size], vec![size, 0]),
            _ => (vec![0, size], vec![0, size, 0]),
        });
    }
    for (size, raise) in [(1, 2), (1, 3), (2, 2), (3, 2)] {
        out.push(match villain {
            // the player bets and is raised
            1 => (vec![0, size, raise], vec![0, 0, size, 0, raise]),
            _ => (vec![size, raise], vec![size, raise, 0]),
        });
    }
    out.push(match villain {
        1 => (vec![0], vec![0, 0]),
        _ => (vec![], vec![]),
    });
    out
}

fn down(tree: &solver::tree::Tree, acts: &[usize]) -> u32 {
    acts.iter().fold(0, |at, a| {
        tree.children[tree.nodes[at as usize].children_start as usize + a]
    })
}

/// Who leads and who stabs with three in the pot: what matters is whether the
/// player who bet last has checked, wherever they sit.
#[test]
fn leading_and_stabbing_follow_the_last_to_bet() {
    let menus = [NONE, ("50", ""), ("50", "")];
    let mut s = solve(config(TURN, [40.0; NP], menus), 1);
    let mut check = |villain, aggressor, cases: &[(Vec<PathStep>, &str)]| {
        s.lock_profile(villain, &station(), aggressor).unwrap();
        for (path, want) in cases {
            let want = format!("profile: P{} {want}", villain + 1);
            assert_eq!(told(&s, path), want, "{path:?}");
        }
    };
    // the raiser sits last: both others lead into them
    check(
        0,
        Some(2),
        &[
            (line(&[]), "turn lead 8%"),
            // they checked the turn back
            (over(&[0, 0, 0], "3c", &[]), "river stab 45%"),
            // they bet it, one folded and one called
            (over(&[0, 0, 1, 1, 0], "3c", &[]), "river lead 8%"),
            // the middle player took over the betting
            (over(&[0, 1, 1, 1], "3c", &[]), "river lead 8%"),
            // the player bet and was called
            (over(&[1, 1, 1], "3c", &[]), "river c-bet 30%"),
        ],
    );
    check(
        1,
        Some(2),
        &[
            (line(&[0]), "turn lead 8%"),
            (over(&[0, 0, 0], "3c", &[0]), "river stab 45%"),
            (over(&[0, 0, 1, 0, 1], "3c", &[]), "river lead 8%"),
            // the first bet the turn and checks the river
            (over(&[1, 1, 1], "3c", &[0]), "river stab 45%"),
        ],
    );
    // the raiser sits first: they have checked by then
    check(1, Some(0), &[(line(&[0]), "turn stab 45%")]);
    check(2, Some(0), &[(line(&[0, 0]), "turn stab 45%")]);
    // the raiser sits in the middle
    check(0, Some(1), &[(line(&[]), "turn lead 8%")]);
    check(2, Some(1), &[(line(&[0, 0]), "turn stab 45%")]);
    check(
        1,
        Some(1),
        &[
            (line(&[0]), "turn c-bet 35%"),
            // a check does not give the initiative away
            (over(&[0, 0, 0], "3c", &[0]), "river c-bet 30%"),
        ],
    );
    // nobody raised
    check(0, None, &[(line(&[]), "turn stab 45%")]);
}

/// Two of the three check a street through as well as all three do.
#[test]
fn a_street_checked_through_by_two_of_three() {
    let menus = [("50", ""), NONE, ("50", "")];
    let mut s = solve(config("Qs7s2s", [40.0; NP], menus), 1);
    s.lock_profile(0, &station(), Some(2)).unwrap();
    // the last player bets the flop, the first calls, the middle one folds
    let turn = over(&[0, 0, 1, 1, 0], "3c", &[]);
    assert_eq!(
        told(&s, &turn),
        "profile: P1 turn lead 0%",
        "no sizes there"
    );
    let river = [turn, over(&[0, 0], "4c", &[])].concat();
    assert_eq!(told(&s, &river), "profile: P1 river stab 45%");
}

/// Situations that three players bring with them, by hand from the rules of
/// docs/bet_sizes.md: 60% to a bet of 55% on the turn, log odds with ln size,
/// and a bet 2.5 times as big while all three are in.
#[test]
fn raises_and_all_ins_with_three_in_the_pot() {
    let spot = |stacks| solve(config(TURN, stacks, [NONE, ("50", "100"), NONE]), 1);
    let fold = |s: &mut MwSolver, villain: usize, acts: &[usize]| -> String {
        s.lock_profile(villain, &stats(), None).unwrap();
        let label = told(s, &line(acts));
        let fold = label.split("fold ").nth(1).unwrap();
        fold.split('%').next().unwrap().to_string()
    };
    let mut even = spot([100.0; NP]);
    // 5 into 10, alone and with a call in front: the same bet
    assert_eq!(fold(&mut even, 1, &[1]), "77");
    assert_eq!(fold(&mut even, 2, &[1, 1]), "77");
    // and once the other one has folded
    assert_eq!(fold(&mut even, 2, &[1, 0]), "58");
    // raised to 25: 25 into 15 for who has not bet, 27% of that for who has
    assert_eq!(fold(&mut even, 2, &[1, 2]), "92");
    assert_eq!(fold(&mut even, 0, &[1, 2, 0]), "55");
    // a caller has not bet either: 30 into 20
    assert_eq!(fold(&mut even, 2, &[0, 1, 1, 2, 0]), "80");

    // the first player has 4 left and bets them into 10
    let mut short = spot([4.0, 100.0, 100.0]);
    // a call can cost more while someone behind has chips
    assert_eq!(fold(&mut short, 1, &[1]), "73");
    assert_eq!(fold(&mut short, 2, &[1, 1]), "73");
    // and cannot once the only other one is all-in
    assert_eq!(fold(&mut short, 2, &[1, 0]), "35");

    // the last player has 4 left: of a bet of 5 that is what counts
    let mut short = spot([100.0, 100.0, 4.0]);
    assert_eq!(fold(&mut short, 2, &[1, 0]), "35");
    assert_eq!(fold(&mut short, 2, &[1, 1]), "58");
    // for the others the bet is 5 as ever
    assert_eq!(fold(&mut short, 1, &[1]), "77");
}

/// The player who bet last is all-in: the other two play on, and nobody holds
/// the initiative.
#[test]
fn nobody_leads_into_a_player_who_is_all_in() {
    let menus = [NONE, ("50", ""), ("50", "")];
    // the middle player bets, the last and the first call
    let river = over(&[0, 1, 1, 1], "3c", &[]);
    for (stack, want) in [(40.0, "river lead 8%"), (4.0, "river stab 45%")] {
        let mut s = solve(config(TURN, [40.0, stack, 40.0], menus), 1);
        s.lock_profile(0, &station(), Some(1)).unwrap();
        assert_eq!(told(&s, &river), format!("profile: P1 {want}"));
    }
}

/// Evidence by situation: a donk is a bet into the raiser from any seat in
/// front of them, and what no evidence is about stays as solved.
#[test]
fn contextual_evidence_with_three_in_the_pot() {
    let mut s = solve(config("Qs7h2d", [20.0; NP], [("50", ""), NONE, NONE]), 6);
    let mut profile = PostflopStats {
        donk: 99.0, // must never stand in for missing evidence
        ..stats()
    };
    let cell = |kind| ContextualBetCell {
        street: 0,
        kind,
        pot_type: PostflopPotType::SingleRaised,
        opportunities: 1000,
        bets: 100,
    };
    profile.contextual_betting = Some(ContextualBetting {
        version: 1,
        source: "fixture".into(),
        cells: vec![cell(BettingKind::Donk)],
    });
    let pot = Some(PostflopPotType::SingleRaised);
    let solved: Vec<f64> = [vec![], vec![0], vec![0, 0]]
        .iter()
        .map(|path| bets(&s, &line(path)))
        .collect();

    // the first player, before the raiser in the middle or behind both
    for raiser in [1, 2] {
        let out = s.lock_profile_context(0, &profile, Some(raiser), pot);
        let seen = out.unwrap().root_evidence.unwrap();
        assert_eq!((&*seen.kind, seen.opportunities), ("donk", 1000));
        assert!((seen.target - seen.achieved).abs() < 0.01, "{seen:?}");
        let now = bets(&s, &[]);
        assert!((now * 100.0 - seen.achieved as f64).abs() < 0.01);
        assert!((now - 0.1).abs() < (solved[0] - 0.1).abs(), "nearer to 10%");
    }
    // the one in the middle donks too with the raiser behind
    let out = s.lock_profile_context(1, &profile, Some(2), pot).unwrap();
    assert!(out.root_evidence.is_none(), "the root is not theirs");
    assert!(told(&s, &line(&[0])).starts_with("profile: P2 flop donk "));
    assert!(bets(&s, &line(&[0])) != solved[1]);
    // after a check of the raiser it is a stab, which nothing is known about
    s.lock_profile_context(2, &profile, Some(0), pot).unwrap();
    assert!(told(&s, &line(&[0, 0])).starts_with("profile: P3 flop stab "));
    assert!((bets(&s, &line(&[0, 0])) - solved[2]).abs() < 1e-6);
    // nor without the kind of pot
    let out = s.lock_profile(0, &profile, Some(2)).unwrap();
    assert_eq!(out.root_evidence.unwrap().opportunities, 0);
    assert!((bets(&s, &[]) - solved[0]).abs() < 1e-6);
}

/// The largest difference between two locks of the same decision, over the hands
/// that get there.
fn apart(s: &MwSolver, t: &MwSolver) -> f64 {
    let mut most = 0f64;
    let mut open = vec![(0u32, s.spot.weights.clone())];
    while let Some((idx, reach)) = open.pop() {
        let node = &s.spot.tree.nodes[idx as usize];
        if node.kind != KIND_ACTION {
            for card in 0..node.num_children as usize {
                let child = s.spot.tree.child(node, card);
                if child != SENTINEL {
                    let mut reach = reach.clone();
                    for (reach, hands) in reach.iter_mut().zip(&s.spot.hands) {
                        for (w, hand) in reach.iter_mut().zip(hands) {
                            *w *= (hand.mask >> card & 1 == 0) as u8 as f32;
                        }
                    }
                    open.push((child, reach));
                }
            }
            continue;
        }
        let p = node.player as usize;
        let (nh, sigma) = (reach[p].len(), s.average_strategy(idx));
        let pair = s.locks.get(&idx).zip(t.locks.get(&idx));
        for a in 0..node.num_children as usize {
            let mut reach = reach.clone();
            for h in 0..nh {
                if let (Some((was, is)), true) = (pair, reach[p][h] > 0.01) {
                    most = most.max((was[a * nh + h] - is[a * nh + h]).abs() as f64);
                }
                reach[p][h] *= sigma[a * nh + h];
            }
            open.push((s.spot.tree.child(node, a), reach));
        }
    }
    most
}

/// A model stays on through a save, and the seat's name is in its locks.
#[test]
fn a_save_keeps_the_models() {
    let mut named = config(RIVER, [40.0; NP], [NONE, NONE, ("50", "100")]);
    named.seats = Some(["BB", "CO", "BTN"].map(String::from));
    let mut s = solve(named, 300);
    // one of the user's own, which the models leave alone
    let freqs = vec![0.25, 0.5, 0.25];
    s.lock_node(&line(&[1]), LockMode::Range { freqs }, "mine".into())
        .unwrap();
    let first = s.lock_profile(0, &nit(), Some(1)).unwrap();
    let second = s.lock_profile(2, &station(), Some(1)).unwrap();
    assert!(told(&s, &line(&[1, 0])).starts_with("profile: BTN river fold"));
    let mine = walk(&s, &line(&[1])).unwrap().0;
    for small in [false, true] {
        let mut file = Vec::new();
        match small {
            true => save::save_small(&s, None, &mut file).unwrap(),
            false => save::save(&s, None, &mut file).unwrap(),
        }
        save::check(Cursor::new(&file), None).unwrap();
        let (mut opened, _) = save::load(&file[..], Storage::Compressed).unwrap();
        assert_eq!(opened.lock_labels, s.lock_labels);
        assert_eq!(opened.locks[&mine], s.locks[&mine]);
        // the play of a model is rounded in a small file
        let most = apart(&s, &opened);
        assert!(most < if small { 0.003 } else { 1e-6 }, "{most}");
        if small {
            // and only once
            let mut again = Vec::new();
            save::save_small(&opened, None, &mut again).unwrap();
            assert!(file == again, "saving again changed the file");
            // a file that ends early or says more than it holds is refused
            assert!(save::load(&file[..file.len() - 9], Storage::Compressed).is_err());
        }
        // and it is still known whose model is whose
        assert_eq!(opened.clear_profile_locks_for(0), Ok(first.locked));
        assert_eq!(opened.profile_lock_counts(), [0, 0, second.locked]);
        // put on again, it meets the same numbers
        let again = opened.lock_profile(2, &station(), Some(1)).unwrap();
        for (was, is) in second.rows.iter().zip(&again.rows) {
            println!("small {small}: {was:?} {is:?}");
            assert!((was.achieved - is.achieved).abs() < 1.0);
        }
    }
}

/// A turn holds thousands of locks a model, and its file stays small.
#[test]
fn a_turn_with_models_makes_a_small_save() {
    let menus = [NONE, ("50", "100"), ("50", "100")];
    let mut s = solve(config(TURN, [40.0; NP], menus), 30);
    let mut free = Vec::new();
    save::save_small(&s, None, &mut free).unwrap();
    for (player, stats) in [(0, nit()), (1, stats()), (2, station())] {
        s.lock_profile(player, &stats, Some(1)).unwrap();
    }
    let mut file = Vec::new();
    save::save_small(&s, None, &mut file).unwrap();
    let locks: usize = s.locks.values().map(|lock| lock.len() * 4).sum();
    println!(
        "{} locks of {locks} bytes: {} bytes, without them {}",
        s.locks.len(),
        file.len(),
        free.len()
    );
    assert!(file.len() < free.len() + locks / 8);
    let (opened, _) = save::load(&file[..], Storage::Compressed).unwrap();
    assert_eq!(opened.lock_labels, s.lock_labels);
    let most = apart(&s, &opened);
    assert!(most < 0.02, "{most}");
}

/// The way of the app with a card: solve there, put the models on, let the card
/// answer them.
#[cfg(feature = "card")]
#[test]
#[ignore = "needs a graphics card"]
fn the_card_answers_the_models_as_the_processor_does() {
    use solver::multiway::gpu::MwGpuSolver;

    // suits that are alike, so the card leaves branches out
    let menus = [NONE, ("50", ""), ("50", "")];
    let fresh = solve(config(TURN_ALIKE, [40.0; NP], menus), 0);
    let mut card = MwGpuSolver::from_solver(&fresh).unwrap();
    for _ in 0..150 {
        card.iterate().unwrap();
    }
    let mut cpu = card.to_cpu().unwrap();
    let (base, _) = cpu.exploitability();
    // it solves in 32 bits when they fit, and those stay for the models
    assert!(cpu.storage == Storage::F32);
    for (p, profile) in [(0, nit()), (2, station())] {
        for r in cpu.lock_profile(p, &profile, Some(1)).unwrap().rows {
            println!(
                "P{} {}: {:.1} of {:.1}",
                p + 1,
                r.label,
                r.achieved,
                r.target
            );
            assert!((r.target - r.achieved).abs() < 1.0, "{r:?}");
        }
    }
    let models = [0, 2].map(|p| model(&cpu, p));
    assert!(cpu.restart_after_locks(cpu.iteration));

    let mut card = MwGpuSolver::from_solver(&cpu).unwrap();
    for _ in 0..100 {
        card.iterate().unwrap();
    }
    play(&mut cpu, 100);
    let (want, want_gaps) = cpu.exploitability();
    let (got, got_gaps) = card.exploitability().unwrap();
    println!("before {base:.4?}\ncpu {want:.4?} {want_gaps:.4?}\ngpu {got:.4?} {got_gaps:.4?}");
    for p in 0..NP {
        assert!((want[p] - got[p]).abs() < 0.02, "P{}", p + 1);
        assert!((want_gaps[p] - got_gaps[p]).abs() < 0.02, "P{}", p + 1);
    }
    let mut back = card.to_cpu().unwrap();
    assert!([0, 2].map(|p| model(&back, p)) == models);
    // The card, too, leaves the solve under a model as it was: put on once
    // more it is the same model and not a model of the model.
    back.lock_profile(0, &nit(), Some(1)).unwrap();
    let again = model(&back, 0);
    assert_eq!(again.len(), models[0].len());
    for (a, b) in again.iter().zip(&models[0]) {
        assert_eq!((a.0, &a.2), (b.0, &b.2));
        let far = a.1.iter().zip(&b.1).map(|(x, y)| (x - y).abs());
        assert!(far.fold(0.0, f32::max) < 1e-3, "{}", a.2);
    }

    // Also verify GPU Q16 (Storage::Compressed) parity with profile locks.
    let mut cpu_q = MwSolver::new(fresh.spot.clone(), Storage::Compressed);
    play(&mut cpu_q, 150);
    cpu_q.lock_profile(0, &nit(), Some(1)).unwrap();
    cpu_q.lock_profile(2, &station(), Some(1)).unwrap();
    assert!(cpu_q.restart_after_locks(cpu_q.iteration));
    let mut card_q = MwGpuSolver::from_solver(&cpu_q).unwrap();
    for _ in 0..80 {
        card_q.iterate().unwrap();
    }
    play(&mut cpu_q, 80);
    let (want_q, want_gaps_q) = cpu_q.exploitability();
    let (got_q, got_gaps_q) = card_q.exploitability().unwrap();
    for p in 0..NP {
        assert!((want_q[p] - got_q[p]).abs() < 0.05, "Q16 EV P{}", p + 1);
        assert!(
            (want_gaps_q[p] - got_gaps_q[p]).abs() < 0.05,
            "Q16 gap P{}",
            p + 1
        );
    }
}

/// A short-stack villain facing a deep-stack bet + all-in raise must measure
/// the bet against the main pot they can win, never the unreachable side pot
/// between the two deep stacks.
#[test]
fn short_stack_faces_main_pot_not_deep_side_pot() {
    // Pot 10 (root_put = 3.3333), stacks [100, 100, 10].
    // P0 bets 50 (500% pot), P1 raises all-in 100 (100% pot raise / all-in):
    // P2 can only put in 10 into a 20 main pot (size = 0.50, all-in -> 0.25),
    // NOT 10 into a 60 pot (size = 0.1667, all-in -> 0.0833).
    let menus = [NONE, NONE, ("500", "a")];
    let mut s = solve(config(RIVER, [100.0, 100.0, 10.0], menus), 300);
    let nit_p = nit();
    s.lock_profile(2, &nit_p, None).unwrap();

    // P0 bets 50 (index 1), P1 raises all-in 100 (index 2): P2 faces bet + jam.
    let facing_bet_and_jam = line(&[1, 2]);
    let label = told(&s, &facing_bet_and_jam);
    // On the river (`USUAL_BET[2] = 0.50`), main-pot bet is 10 / 20 = 0.50 and
    // P2's all-in cap is 5 / 20 = 0.25, with all three in 2.8 times that
    // => fold = 80.8% (never the 58% of the side pot).
    let pct: f64 = label
        .split("fold ")
        .nth(1)
        .unwrap()
        .split('%')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        (pct - 80.8).abs() <= 0.5,
        "expected ~81% main-pot fold, got {pct}% ({label})"
    );
}

/// Invalid base stats (NaN, Inf, <0, >100) are refused before touching locks,
/// an all-in villain gets no locks on side-pot streets, library lock_history/
/// locks_view stay in sync without &mut, and label-only reapply keeps
/// `locks_moved == false`.
#[test]
fn invalid_stats_all_in_pruning_and_readonly_views() {
    let menus = [NONE, ("100 a", ""), ("50", "")];
    let mut s = solve(config(TURN, [4.0, 40.0, 40.0], menus), 150);

    // 1. NaN / Inf / out-of-range base rates are rejected without altering locks.
    let bad_cases = [
        PostflopStats {
            cbet: [f32::NAN, 50.0, 50.0],
            ..nit()
        },
        PostflopStats {
            fold_to_bet: [50.0, f32::INFINITY, 50.0],
            ..nit()
        },
        PostflopStats {
            cbet: [101.0, 50.0, 50.0],
            ..nit()
        },
        PostflopStats {
            fold_to_bet: [50.0, 50.0, -1.0],
            ..nit()
        },
        PostflopStats {
            raise_bet: -5.0,
            ..nit()
        },
        PostflopStats {
            donk: 200.0,
            ..nit()
        },
    ];
    for bad in &bad_cases {
        assert!(s.lock_profile(0, bad, Some(1)).is_err());
    }
    assert!(s.locks.is_empty());

    // 2. Apply model to P0 (short stack 4) and P2 (deep stack 40).
    let p0 = s.lock_profile(0, &nit(), Some(1)).unwrap();
    let p2 = s.lock_profile(2, &station(), Some(1)).unwrap();
    assert!(p0.locked > 0 && p2.locked > 0);
    // P0 is all-in after pushing 4 on the turn: zero locks on river after P0 jams.
    for &idx in s.locks.keys() {
        let node = &s.spot.tree.nodes[idx as usize];
        if node.player == 0 {
            assert!(
                (node.put[0] as f64) < s.spot.tree.root_put() + 4.0 - 1e-4,
                "all-in player 0 must not be locked on side-pot node {idx}"
            );
        }
    }

    // 3. Read-only MwSolver::lock_history() and locks_view_by_seat(&self) agree.
    let s_ref: &MwSolver = &s;
    let hist = s_ref.lock_history();
    assert_eq!(hist.profile_players, vec![0, 2]);
    let view = s_ref.locks_view_by_seat();
    assert_eq!(view.profile, [p0.locked, 0, p2.locked]);
    assert!(view.locks.is_empty());
    assert!(s_ref.locks_view().locks.is_empty());

    // 4. Label-only reapply keeps `locks_moved == false` AND journals cleanly
    //    through Undo/Redo without breaking `undo_lock_edit`.
    let mut flat = nit();
    flat.cbet = [40.0, 40.0, 40.0];
    flat.lead = Some(40.0);
    flat.stab = Some(40.0);
    s.record_lock_edit(|s| {
        s.lock_profile(2, &flat, Some(2))
            .map(|r| (r, "Model P2 (agg 2)".to_string()))
    })
    .unwrap();
    play(&mut s, 5);
    assert!(!s.locks_moved());
    // Changing aggressor changes labels ("c-bet 40%" -> "stab 40%") while sigma
    // stays identical; `locks_moved` must remain false AND undo must succeed.
    s.record_lock_edit(|s| {
        s.lock_profile(2, &flat, Some(1))
            .map(|r| (r, "Model P2 (agg 1)".to_string()))
    })
    .unwrap();
    assert!(
        !s.locks_moved(),
        "label-only reapply must not invalidate solved state"
    );
    let u1 = s
        .undo_lock_edit()
        .expect("undo after label-only reapply must not fail");
    assert_eq!(u1.as_deref(), Some("Model P2 (agg 1)"));
    assert!(
        !s.locks_moved(),
        "undoing a label-only reapply must not invalidate solved state"
    );
    let u2 = s
        .undo_lock_edit()
        .expect("second undo must restore prior profile state");
    assert_eq!(u2.as_deref(), Some("Model P2 (agg 2)"));
    let r1 = s.redo_lock_edit().expect("redo first edit");
    assert_eq!(r1.as_deref(), Some("Model P2 (agg 2)"));
    let r2 = s.redo_lock_edit().expect("redo label-only edit");
    assert_eq!(r2.as_deref(), Some("Model P2 (agg 1)"));
}
