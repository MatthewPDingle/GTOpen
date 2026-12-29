//! Other bet sizes while one or two of the three players have a model: each
//! model is put on the new menu's own play, from where its player stands on the
//! line, and whoever is free answers.
use super::{act, card, config, game};
use solver::{
    cards::{card_to_string, combo_index, permute_card},
    cfr::Algorithm,
    multiway::{
        query::walk,
        resize::{MwBranch, MwResized},
        save,
        tree::*,
        MwSolver, MwSpotConfig,
    },
    parse_sizes,
    query::{LockMode, PathStep, PostflopPotType, PostflopStats},
    store::Store,
    tree::SENTINEL,
    Storage,
};
use std::{collections::HashMap, sync::Arc};

const RIVER: &str = "Ks8s4s2c7d";

type Model = (usize, PostflopStats, Option<usize>);

fn stats(text: &str) -> PostflopStats {
    serde_json::from_str(text).unwrap()
}

/// Folds three times out of four and hardly ever bets.
fn nit() -> PostflopStats {
    stats(r#"{"cbet":[40,35,30],"fold_to_bet":[70,72,74],"raise_bet":9,"donk":12}"#)
}

/// Calls nearly everything and stabs at what is checked to them.
fn station() -> PostflopStats {
    stats(
        r#"{"cbet":[45,41,33],"fold_to_bet":[18,16,14],"raise_bet":10,"donk":14,
            "lead":13,"stab":46}"#,
    )
}

/// In between, with a usual bet and a read on how much the price matters.
fn regular() -> PostflopStats {
    stats(
        r#"{"cbet":[80,62,47],"fold_to_bet":[55,51,48],"fold_to_pot":63,"raise_bet":16,
            "donk":17,"stab":29,"bet_pct":50}"#,
    )
}

/// With a count of the bets made without the initiative, by spot.
fn counted() -> PostflopStats {
    stats(
        r#"{"cbet":[80,62,47],"fold_to_bet":[55,51,48],"raise_bet":16,"donk":17,
            "contextual_betting":{"version":1,"source":"fixture","cells":[
                {"street":1,"kind":"stab","pot_type":"single_raised","opportunities":900,"bets":300},
                {"street":2,"kind":"lead","pot_type":"single_raised","opportunities":800,"bets":200},
                {"street":2,"kind":"probe","pot_type":"single_raised","opportunities":700,"bets":350}
            ]}}"#,
    )
}

/// `config` with 100 behind everybody.
fn even(board: &str) -> MwSpotConfig {
    let mut c = config(board);
    c.tree.stacks = [100.0; NP];
    c
}

fn rounds(s: &mut MwSolver, n: usize) {
    for _ in 0..n {
        s.iterate();
    }
}

/// `s` solved, with a model put on each of `models` (the player, their stats,
/// who bet last before the flop) and answered by the others.
fn answered(mut s: MwSolver, models: &[Model]) -> MwSolver {
    rounds(&mut s, 60);
    for (p, read, raiser) in models {
        assert!(s.lock_profile(*p, read, *raiser).unwrap().locked > 0);
    }
    s.restart_after_locks(s.iteration);
    rounds(&mut s, 40);
    s
}

fn branch(s: &MwSolver, path: &[PathStep]) -> Arc<MwBranch> {
    Arc::new(s.branch_at(path).unwrap())
}

/// The decision with `menu`, or with its own sizes, after `n` rounds in which
/// nobody plays as a model.
fn learned(b: &Arc<MwBranch>, menu: Option<&str>, n: usize) -> MwResized {
    let sizes = menu.map(|text| parse_sizes(text).unwrap());
    let mut r = b.solver(b.spot(sizes.as_deref(), None).unwrap(), Storage::F32);
    rounds(&mut r.solver, n);
    r
}

/// The same with the models of `s` on, for the others to answer.
fn read(s: &MwSolver, path: &[PathStep], menu: &str) -> MwResized {
    let mut r = learned(&branch(s, path), Some(menu), 30);
    assert!(r.preparing_model());
    assert!(r.apply_model().unwrap());
    assert!(!r.preparing_model());
    r
}

fn at(s: &MwSolver, path: &[PathStep]) -> u32 {
    walk(s, &s.canonical_path(path)).unwrap().0
}

/// What the lock on the decision after `path` says.
fn told(s: &MwSolver, path: &[PathStep]) -> Option<String> {
    s.lock_labels.get(&at(s, path)).cloned()
}

/// Why the decision after `path` cannot be compared.
fn refused(s: &MwSolver, path: &[PathStep]) -> String {
    s.branch_at(path).err().unwrap()
}

/// A decision of a branch, and the same one in the whole tree.
struct Twin {
    whole: u32,
    here: u32,
    /// Where the whole tree keeps each hand that gets to the branch.
    hands: Vec<usize>,
}

/// Every decision of `r`, the branch of `s` after `to`. (Cards that only differ
/// in suit are solved, and locked, once.)
fn twins(s: &MwSolver, r: &MwSolver, to: &[PathStep]) -> Vec<Twin> {
    let kept: [HashMap<usize, usize>; NP] = std::array::from_fn(|p| {
        let hands = s.spot.hands[p].iter().enumerate();
        hands.map(|(i, h)| (combo_index(h.c1, h.c2), i)).collect()
    });
    let mut found = vec![];
    let mut todo = vec![(0, vec![])];
    while let Some((here, path)) = todo.pop() {
        let (canon, suits) = s.canonical_path_with_perm(&[to, &path].concat());
        let whole = walk(s, &canon).unwrap().0;
        let x = &s.spot.tree.nodes[whole as usize];
        let y = &r.spot.tree.nodes[here as usize];
        assert_eq!((x.kind, x.player), (y.kind, y.player), "{to:?} {path:?}");
        for k in 0..y.num_children as usize {
            let step = match y.kind {
                KIND_ACTION => act(k),
                _ => card(&card_to_string(k as u8)),
            };
            let (child, then) = (r.spot.tree.child(y, k), [&path[..], &[step]].concat());
            if child != SENTINEL && r.canonical_path(&then) == then {
                todo.push((child, then));
            }
        }
        if y.kind == KIND_ACTION {
            let p = y.player as usize;
            let there = |c| permute_card(c, &suits);
            let hands = r.spot.hands[p].iter();
            let hands = hands.map(|h| kept[p][&combo_index(there(h.c1), there(h.c2))]);
            let hands = hands.collect();
            found.push(Twin { whole, here, hands });
        }
    }
    found
}

/// Give the branch `r` the play of the whole tree `s`, hand by hand.
fn hand_over(s: &MwSolver, r: &mut MwSolver, twins: &[Twin]) {
    for t in twins {
        let x = &s.spot.tree.nodes[t.whole as usize];
        let y = &r.spot.tree.nodes[t.here as usize];
        let p = y.player as usize;
        let (Store::F32(from), Store::F32(to)) = (&s.strat[p], &mut r.strat[p]) else {
            panic!("rounded play");
        };
        let from = &from.as_slice()[x.data_offset as usize..];
        let to = &mut to.as_mut_slice()[y.data_offset as usize..];
        for a in 0..y.num_children as usize {
            for (h, &i) in t.hands.iter().enumerate() {
                to[a * t.hands.len() + h] = from[a * s.spot.hands[p].len() + i];
            }
        }
    }
}

/// Holds every lock of the branch `r` against the one of the whole tree `s`.
/// Returns how many there are and the largest difference in what a hand plays.
fn same_locks(s: &MwSolver, r: &MwSolver, twins: &[Twin]) -> (usize, f32) {
    let (mut locks, mut most) = (0, 0f32);
    for t in twins {
        let label = s.lock_labels.get(&t.whole);
        assert_eq!(label, r.lock_labels.get(&t.here), "node {}", t.whole);
        if label.is_none() {
            continue;
        }
        let (whole, here) = (&s.locks[&t.whole], &r.locks[&t.here]);
        let hands = whole.len() * t.hands.len() / here.len();
        for (row, was) in here.chunks(t.hands.len()).zip(whole.chunks(hands)) {
            let off = row.iter().zip(&t.hands).map(|(x, &i)| (x - was[i]).abs());
            most = off.fold(most, f32::max);
        }
        locks += 1;
    }
    (locks, most)
}

/// A branch that plays like the whole tree gets the locks of the whole tree, from
/// any decision on. What a model makes of the play goes by the way there: who has
/// the initiative, what the bet counts as for this player and their stack,
/// whether it raises a bet of their own, which hands are left. (After so few
/// rounds every hand still does everything now and then: all ways are open, and
/// no hand is so rare that a branch leaves it out.)
#[test]
fn a_model_reads_every_decision_as_in_the_whole_tree() {
    let (mut branches, mut locks, mut most) = (0, 0, 0f32);
    let mut situations = std::collections::HashSet::new();
    for (board, stacks, raiser, last, n) in [
        ("Ks8s4s2c", [60.0, 60.0, 60.0], None, regular(), 3),
        ("Ks8s4s2c", [100.0, 22.0, 80.0], Some(0), regular(), 3),
        ("Ks8s4s2c", [100.0, 22.0, 80.0], Some(2), counted(), 1),
        ("Ks8s4d2c", [9.0, 100.0, 40.0], Some(1), regular(), 3),
        ("Ks8s4d2c", [9.0, 100.0, 40.0], Some(2), counted(), 1),
        ("Ks8s4s", [12.0, 15.0, 15.0], Some(1), regular(), 3),
        // hearts and diamonds are alike once the turn is Td, and not before (as
        // long as no hand plays the flop differently)
        ("Th8s4s", [12.0, 15.0, 15.0], Some(0), regular(), 1),
    ] {
        let mut c = config(board);
        c.tree.stacks = stacks;
        let mut s = game(c);
        rounds(&mut s, n);
        let pot = Some(PostflopPotType::SingleRaised);
        for (p, read) in [nit(), station(), last].iter().enumerate() {
            s.lock_profile_context(p, read, raiser, pot).unwrap();
        }
        s.accept_locks();
        let mut todo: Vec<Vec<PathStep>> = vec![vec![]];
        while let Some(path) = todo.pop() {
            let node = &s.spot.tree.nodes[at(&s, &path) as usize];
            let mut then = |step| todo.push([&path[..], &[step]].concat());
            let dealt = |step: &PathStep| matches!(step, PathStep::Card { .. });
            match node.kind {
                KIND_ACTION => (0..node.num_children as usize).for_each(|a| then(act(a))),
                KIND_CHANCE if path.iter().any(dealt) => then(card("Kc")),
                KIND_CHANCE => ["Th", "Td"]
                    .into_iter()
                    .filter(|c| !board.contains(c))
                    .for_each(|c| then(card(c))),
                _ => {}
            }
            if node.kind != KIND_ACTION {
                continue;
            }
            let b = branch(&s, &path);
            let mut r = learned(&b, None, 1);
            let twins = twins(&s, &r.solver, &path);
            hand_over(&s, &mut r.solver, &twins);
            assert!(b.has_model() && r.apply_model().unwrap(), "{path:?}");
            let (held, off) = same_locks(&s, &r.solver, &twins);
            assert!(off < 1e-4, "{path:?}: {off}");
            assert_eq!(held, r.solver.locks.len(), "{path:?}");
            // who acts here has a model, and so has everybody behind
            assert!(told(&r.solver, &[]).is_some(), "{path:?}");
            branches += 1;
            locks += held;
            most = most.max(off);
            situations.extend(r.solver.lock_labels.into_values());
        }
    }
    println!("{branches} branches, {locks} locks, off by {most:e}");
    println!("{} different situations", situations.len());
    assert!(branches > 300 && locks > 10_000 && situations.len() > 100);
}

/// A whole game that has the new sizes in its own menu, and the same sizes in the
/// place of another menu: everybody plays the same to the last bit, be it the
/// models, the answer to them or the user's own lock. (Who acts first bets from
/// the river's menu at the first decision only.)
#[test]
fn from_the_first_decision_it_is_the_whole_solve_to_the_last_bit() {
    for algo in [Algorithm::Dcfr, Algorithm::PcfrPlus] {
        for models in [
            vec![(1, station(), Some(0))],
            vec![(0, nit(), Some(2)), (2, regular(), Some(2))],
        ] {
            let solved = |menu: &str, half_pot: usize| {
                let mut c = config(RIVER);
                c.tree.sizing[0][2].bet = parse_sizes(menu).unwrap();
                let mut s = game(c);
                s.algo = algo;
                // how BTN answers a bet of half the pot and a call
                let mode = LockMode::Range {
                    freqs: vec![0.5, 0.25, 0.25],
                };
                s.lock_node(&[act(half_pot), act(1)], mode, "mine".into())
                    .unwrap();
                answered(s, &models)
            };
            let (old, new) = (solved("50", 1), solved("25 50 125", 2));
            let mut r = learned(&branch(&old, &[]), Some("25 50 125"), 60);
            assert!(r.apply_model().unwrap());
            rounds(&mut r.solver, 40);
            assert_eq!(told(&new, &[act(2), act(1)]).unwrap(), "mine");
            assert!(new.locks.len() > 20, "{}", new.locks.len());
            assert_eq!(new.lock_labels, r.solver.lock_labels);
            assert!(new.locks == r.solver.locks);
            let nodes = &new.spot.tree.nodes;
            assert_eq!(nodes.len(), r.solver.spot.tree.nodes.len());
            for i in (0..nodes.len()).filter(|&i| nodes[i].kind == KIND_ACTION) {
                let play = |s: &MwSolver| s.average_strategy(i as u32);
                assert!(play(&new) == play(&r.solver), "node {i}");
            }
            assert_eq!(new.iteration, r.solver.iteration);
            assert_eq!(new.exploitability(), r.solver.exploitability());
        }
    }
}

/// SB folds too much and BTN calls too much. BB, who is free, first plays as if
/// they did not, and then answers both.
#[test]
fn the_free_player_answers_two_models_at_once() {
    let models = [(0, nit(), Some(0)), (2, station(), Some(0))];
    let s = answered(game(even(RIVER)), &models);
    let was = (s.locks.clone(), s.lock_labels.clone(), s.iteration);
    for (path, menu) in [(vec![act(0)], "33 100"), (vec![act(1)], "2.5x 4x")] {
        let b = branch(&s, &path);
        assert_eq!((b.has_model(), b.player), (true, 1));
        // a model has no better play to go over to: the gap is BB's alone
        let value = |p, best| b.value(&s, p, best).unwrap();
        for p in [0, 2] {
            assert!((value(p, true) - value(p, false)).abs() < 1e-5);
        }
        let gap = b.worth(|p, best| Ok(value(p, best))).unwrap().gap;
        assert!((gap * 3.0 - (value(1, true) - value(1, false))).abs() < 1e-5);
        let mut r = learned(&b, Some(menu), 300);
        let fair = r.worth().unwrap();
        assert!(r.apply_model().unwrap());
        let [sb, bb, btn] = r.solver.profile_lock_counts();
        assert!(sb > 0 && bb == 0 && btn > 0, "{sb} {bb} {btn}");
        // room for the locks was kept
        let locks = r.solver.locks.clone();
        let held = locks.values().map(|l| l.len() as u64 * 4).sum::<u64>();
        let bytes = b.solve_bytes(&r.solver.spot, Storage::F32);
        assert!(bytes >= r.solver.arena_bytes() + held);
        assert!(bytes <= r.solver.arena_bytes() * 3 / 2);

        let before = r.worth().unwrap();
        rounds(&mut r.solver, 300);
        let after = r.worth().unwrap();
        println!("{menu}: {fair:?}\n  on: {before:?}\n  answered: {after:?}");
        assert!(r.solver.locks == locks, "the models play on as they are");
        assert!(after.ev[1] > before.ev[1] + 0.2);
        assert!(after.gap < before.gap / 5.0 && after.gap < 0.002 * b.pot);
        assert!((after.gap - r.solver.progress(0.0).exploit_chips).abs() < 1e-4);
    }
    assert!(was == (s.locks.clone(), s.lock_labels.clone(), s.iteration));
}

/// With a model on all three nobody is left to answer: there is no better play
/// to find from the moment they are on.
#[test]
fn three_models_leave_nobody_to_answer() {
    let models = [(0, nit(), None), (1, regular(), None), (2, station(), None)];
    let s = answered(game(even(RIVER)), &models);
    let mut r = read(&s, &[act(0)], "33 100");
    assert!(r.solver.profile_lock_counts().iter().all(|&n| n > 0));
    let on = r.worth().unwrap();
    assert!(on.gap < 1e-5, "{on:?}");
    rounds(&mut r.solver, 5);
    let after = r.worth().unwrap();
    assert!((0..NP).all(|p| (on.ev[p] - after.ev[p]).abs() < 1e-5));
}

/// The point of it all: with strong hands after two checks, the last player earns
/// a lot more with a big bet than with a small one from players who call too
/// much, and no more from players who fold too much.
#[test]
fn a_bigger_bet_pays_against_who_calls_and_not_against_who_folds() {
    let checked = [act(0), act(0)];
    let earned = |read: PostflopStats| {
        let mut c = even(RIVER);
        c.ranges = [
            "KQs,KJs,QQ,JJ,TT,A8s",
            "AKs,KTs,QQ,JJ,99,98s",
            "KK,88,44,77,AsQs,AsJs,JsTs",
        ]
        .map(String::from);
        let models = [0, 1].map(|p| (p, read.clone(), Some(2)));
        let s = answered(game(c), &models);
        ["33", "125"].map(|menu| {
            let mut r = learned(&branch(&s, &checked), Some(menu), 200);
            assert!(r.apply_model().unwrap());
            rounds(&mut r.solver, 200);
            let w = r.worth().unwrap();
            assert!(w.gap < 0.05, "{w:?}");
            w.ev[2]
        })
    };
    let (calls, folds) = (earned(station()), earned(nit()));
    println!("33% and 125%: {calls:?} from who calls, {folds:?} from who folds");
    assert!(calls[1] > calls[0] + 5.0);
    assert!(calls[1] > folds[1] + 5.0);
    assert!((folds[1] - folds[0]).abs() < 0.1, "within the two gaps");
}

/// The two lines of text in front of a save, and what comes after them.
fn parts(file: &[u8]) -> (Vec<u8>, serde_json::Value, Vec<u8>) {
    let mut parts = file.splitn(3, |&b| b == b'\n').map(<[u8]>::to_vec);
    let mut next = || parts.next().unwrap();
    let (magic, header, rest) = (next(), next(), next());
    (magic, serde_json::from_slice(&header).unwrap(), rest)
}

fn file((magic, header, rest): (Vec<u8>, serde_json::Value, Vec<u8>)) -> Vec<u8> {
    let header = header.to_string().into_bytes();
    [magic, b"\n".to_vec(), header, b"\n".to_vec(), rest].concat()
}

fn open(file: &[u8]) -> Result<MwSolver, String> {
    save::load(file, Storage::F32).map(|(s, _)| s)
}

/// Both kinds of save keep the stats of each model. One from before that has the
/// locks alone: it opens as ever and says what is missing.
#[test]
fn a_save_keeps_the_stats_and_an_old_one_says_it_has_none() {
    let mut s = game(even(RIVER));
    let mode = LockMode::Range {
        freqs: vec![0.25, 0.5, 0.25],
    };
    s.lock_node(&[act(1)], mode, "mine".into()).unwrap();
    let write = |s: &MwSolver, small: bool| {
        let mut file = Vec::new();
        match small {
            true => save::save_small(s, None, &mut file).unwrap(),
            false => save::save(s, None, &mut file).unwrap(),
        }
        file
    };
    rounds(&mut s, 5);
    for small in [true, false] {
        let (_, header, _) = parts(&write(&s, small));
        assert!(header.get("reads").is_none(), "nobody has a model");
    }
    let s = answered(s, &[(1, regular(), Some(2)), (2, station(), None)]);
    let after = [
        (vec![], "50 125"),
        (vec![act(0)], "25 75"),
        (vec![act(1), act(0)], "3x"),
    ];
    for small in [true, false] {
        let saved = write(&s, small);
        let opened = open(&saved).unwrap();
        for (path, menu) in &after {
            let [was, is] = [&s, &opened].map(|s| read(s, path, menu).solver);
            assert_eq!(was.lock_labels, is.lock_labels, "{small} {path:?}");
            assert_eq!(was.profile_lock_counts(), is.profile_lock_counts());
        }
        let (magic, header, rest) = parts(&saved);
        // saved again it is the same (a full save rounds the shares of its
        // locks to a sum of 1 when it opens)
        let again = write(&opened, small);
        assert!(again == saved || !small, "saving again changed it");
        let (_, again, _) = parts(&again);
        for (what, was) in header.as_object().unwrap() {
            assert!(&again[what] == was || what == "locks", "{what}");
        }
        let reads = &header["reads"];
        assert!(reads[0].is_null() && reads[2]["aggressor"].is_null());
        assert_eq!(reads[1]["aggressor"], 2);
        assert_eq!(reads[1]["stats"]["bet_pct"], 50.0);

        let mut old = header.clone();
        old.as_object_mut().unwrap().remove("reads").unwrap();
        let old = file((magic.clone(), old, rest.clone()));
        let mut opened = open(&old).unwrap();
        assert_eq!(opened.lock_labels, s.lock_labels);
        for (path, _) in &after[..2] {
            let e = refused(&opened, path);
            assert!(e.contains("Apply the player model again"), "{e}");
            assert!(e.contains("model locks for BB"), "{e}");
        }
        // (BB has folded: only BTN's stats are missed)
        let e = refused(&opened, &after[2].0);
        assert!(e.contains("model locks for BTN"), "{e}");
        // it is saved again as it was, without stats that nobody knows
        assert!(parts(&write(&opened, small)).1.get("reads").is_none());
        // what it says to do helps
        opened.lock_profile(1, &regular(), Some(2)).unwrap();
        opened.lock_profile(2, &station(), None).unwrap();
        opened.iterate();
        let was = read(&s, &[], "50 125").solver;
        let is = read(&opened, &[], "50 125").solver;
        assert_eq!(was.lock_labels, is.lock_labels);

        // stats that cannot be are no stats
        let mut bad = header.clone();
        bad["reads"][1]["aggressor"] = 3.into();
        let e = open(&file((magic.clone(), bad, rest.clone())));
        assert!(e.err().unwrap().contains("aggressor"));
        let mut bad = header;
        bad["reads"][2]["stats"]["raise_bet"] = 400.into();
        assert!(open(&file((magic, bad, rest))).is_err());
    }
}

/// A file of version 1.104.0, with a model on the first player.
#[test]
fn a_save_from_before_this_says_what_to_do() {
    let old = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/small_save_three_v3.bin"
    ))
    .unwrap();
    let mut s = open(&old).unwrap();
    assert!(s.profile_lock_counts()[0] > 0);
    let e = refused(&s, &[]);
    assert!(e.contains("Apply the player model again"), "{e}");
    assert!(e.contains("P1"), "{e}");
    s.clear_profile_locks();
    s.iterate();
    assert!(!s.branch_at(&[]).unwrap().has_model());
}

/// Undo and redo change the locks alone, and so does taking a model off. The
/// stats that new sizes are read with are always those behind the locks.
#[test]
fn the_stats_follow_undo_redo_and_taking_models_off() {
    let mut s = game(even(RIVER));
    rounds(&mut s, 40);
    let put = |s: &mut MwSolver, p: usize, read: PostflopStats| {
        s.record_lock_edit(|s| {
            s.lock_profile(p, &read, Some(0))?;
            Ok(((), "a model".into()))
        })
        .unwrap()
    };
    // what BB, and BTN after a fold, are told about a bet that the solve does
    // not have
    let seen = |s: &mut MwSolver| {
        s.iterate();
        let b = branch(s, &[]);
        let mut r = learned(&b, Some("125"), 10);
        assert_eq!(b.has_model(), s.profile_lock_counts() != [0; NP]);
        assert_eq!(r.preparing_model(), b.has_model());
        assert_eq!(r.apply_model().unwrap(), b.has_model());
        [vec![act(1)], vec![act(1), act(0)]].map(|path| told(&r.solver, &path))
    };
    let free = seen(&mut s);
    assert_eq!(free, [None, None]);
    put(&mut s, 1, nit());
    let first = seen(&mut s);
    put(&mut s, 1, station());
    let second = seen(&mut s);
    put(&mut s, 2, nit());
    let both = seen(&mut s);
    println!("{first:?}\n{second:?}\n{both:?}");
    assert!(first[0].is_some() && first[1].is_none());
    assert!(second[0].is_some() && second[0] != first[0] && second[1].is_none());
    assert!(both[0] == second[0] && both[1].is_some());
    // solved on the card and taken back from there it is still the same
    let mut there = MwSolver::new(s.spot.clone(), Storage::F32);
    (there.locks, there.lock_labels) = (s.locks.clone(), s.lock_labels.clone());
    rounds(&mut there, 5);
    s.adopt_from_gpu(there).unwrap();
    assert_eq!(seen(&mut s), both);

    for want in [&second, &first, &free] {
        s.undo_lock_edit().unwrap().unwrap();
        assert_eq!(&seen(&mut s), want);
    }
    for want in [&first, &second, &both] {
        s.redo_lock_edit().unwrap().unwrap();
        assert_eq!(&seen(&mut s), want);
    }
    // a model that is put on again counts once, and one that cannot be put on
    // leaves the one that is on
    put(&mut s, 1, station());
    let wrong = PostflopStats {
        raise_bet: 400.0,
        ..nit()
    };
    assert!(s.lock_profile(1, &wrong, None).is_err());
    assert!(s.lock_profile(1, &nit(), Some(3)).is_err());
    assert_eq!(seen(&mut s), both);

    // off one player, off both, all locks off; and back
    let only = [None, both[1].clone()];
    for (off, want) in [
        (
            (|s| s.clear_profile_locks_for(1)) as fn(&mut MwSolver) -> _,
            &only,
        ),
        (|s| Ok(s.clear_profile_locks()), &free),
        (|s| Ok(s.clear_all_locks()), &free),
    ] {
        s.record_lock_edit(|s| Ok((off(s)?, "off".into()))).unwrap();
        assert_eq!(&seen(&mut s), want);
        s.undo_lock_edit().unwrap().unwrap();
        assert_eq!(seen(&mut s), both);
    }
    s.clear_locks();
    assert_eq!(seen(&mut s), free);
    // a new solve of this session knows the model that is put on it now
    put(&mut s, 2, station());
    let other = seen(&mut s);
    assert!(other[0].is_none() && other[1].is_some() && other[1] != both[1]);
}

/// Two models that differ in their usual bet alone play a tree with one size
/// alike. A menu with two tells them apart, and undo brings the right one back.
#[test]
fn undo_tells_models_apart_that_play_the_solve_alike() {
    let mut s = game(even(RIVER));
    rounds(&mut s, 40);
    let [small, big] = [33.0, 125.0].map(|pct| PostflopStats {
        bet_pct: Some(pct),
        ..regular()
    });
    let put = |s: &mut MwSolver, read: &PostflopStats, name: &str| {
        let edit = |s: &mut MwSolver| Ok((s.lock_profile(1, read, Some(1))?, name.into()));
        s.record_lock_edit(edit).unwrap();
    };
    // the size BB bets after a check
    let bets = |s: &mut MwSolver| {
        s.iterate();
        let r = read(s, &[act(0)], "33 125");
        let shares = r.plays().unwrap().1;
        assert!(shares[1].min(shares[2]) < 1e-6, "{shares:?}");
        [33, 125][usize::from(shares[2] > shares[1])]
    };
    put(&mut s, &small, "small");
    let locks = s.locks.clone();
    assert_eq!(bets(&mut s), 33);
    put(&mut s, &big, "big");
    assert!(s.locks == locks, "the solve has one size: nothing moved");
    assert_eq!(bets(&mut s), 125);
    assert_eq!(s.undo_lock_edit().unwrap().unwrap(), "big");
    assert_eq!(bets(&mut s), 33);
    assert_eq!(s.redo_lock_edit().unwrap().unwrap(), "big");
    assert_eq!(bets(&mut s), 125);
}

/// The user can set one decision of a model, or free it. The rest is the same
/// model still, and the user's lock goes along with the bet it is about.
#[test]
fn a_lock_of_the_user_wins_and_the_model_stays_known() {
    let mut s = answered(game(even(RIVER)), &[(1, nit(), Some(0))]);
    let mode = LockMode::Range {
        freqs: vec![0.1, 0.8, 0.1],
    };
    s.lock_node(&[act(1)], mode, "mine".into()).unwrap();
    assert!(s.unlock_node(&[act(0)]).unwrap());
    assert!(refused(&s, &[]).contains("Solve again"));
    s.iterate();
    let mine = s.locks[&at(&s, &[act(1)])].clone();
    let e = branch(&s, &[]).takes(&parse_sizes("25").unwrap());
    assert!(e.unwrap_err().contains("missing"));

    let r = read(&s, &[], "25 50 125").solver;
    assert_eq!(told(&r, &[act(2)]).unwrap(), "mine");
    assert_eq!(r.locks[&at(&r, &[act(2)])], mine);
    let folds = |a| {
        let label = told(&r, &[act(a)]).unwrap();
        let share = label.strip_prefix("profile: BB river fold ").unwrap();
        share.split('%').next().unwrap().parse::<u32>().unwrap()
    };
    assert!(folds(1) + 5 < folds(3), "{} {}", folds(1), folds(3));
    // and saved with a lock of the user in it, the model is known as well
    let mut file = Vec::new();
    save::save_small(&s, None, &mut file).unwrap();
    let opened = open(&file).unwrap();
    let again = read(&opened, &[], "25 50 125").solver;
    assert_eq!(again.lock_labels, r.lock_labels);
}

/// Who has folded or is all-in decides nothing more. Their model is in the
/// ranges, and nobody asks for their stats.
#[test]
fn a_model_that_is_out_of_the_hand_changes_nothing() {
    // BB has 22 behind: a raise over the bet of 15 is all of it
    let (folds, shoves, calls) = ([act(1), act(0)], [act(1), act(2)], [act(1), act(1)]);
    let one = answered(game(config(RIVER)), &[(1, station(), Some(0))]);
    let two = answered(
        game(config(RIVER)),
        &[(0, nit(), Some(0)), (1, station(), Some(0))],
    );
    for path in [&folds, &shoves] {
        let b = branch(&one, path);
        assert!(!b.has_model(), "{path:?}");
        let mut r = learned(&b, Some("3x"), 20);
        assert!(!r.preparing_model() && !r.apply_model().unwrap());
        assert!(r.solver.locks.is_empty() && !r.solver.locks_moved());
        assert_eq!(r.solver.iteration, 20, "nothing to answer");
        let arenas = r.solver.arena_bytes();
        assert_eq!(b.solve_bytes(&r.solver.spot, Storage::F32), arenas);
        // the first player is still there to answer a raise
        let r = read(&two, path, "3x").solver;
        let counts = r.profile_lock_counts();
        assert!(counts[0] > 0 && counts[1..] == [0, 0], "{counts:?}");
        assert!(told(&r, &[act(2)]).unwrap().starts_with("profile: SB"));
    }
    // with 7 behind BB still has a say
    let r = read(&one, &calls, "3x").solver;
    let counts = r.profile_lock_counts();
    assert!(counts[1] > 0 && counts[0] + counts[2] == 0, "{counts:?}");

    // the same without the stats: they are missed only where they are used
    let mut file = Vec::new();
    save::save_small(&one, None, &mut file).unwrap();
    let mut saved = parts(&file);
    saved.1.as_object_mut().unwrap().remove("reads").unwrap();
    let old = open(&self::file(saved)).unwrap();
    assert!(refused(&old, &calls).contains("model locks for BB"));
    for path in [&folds, &shoves] {
        assert!(!old.branch_at(path).unwrap().has_model(), "{path:?}");
    }
}

/// The user has set all that a model could decide from here on: there is no
/// answer to learn, and the menu stays as it was solved.
#[test]
fn a_model_with_nothing_left_to_decide_gives_no_second_pass() {
    let mut c = even(RIVER);
    for street in c.tree.sizing.iter_mut().flatten() {
        street.raise.clear();
    }
    let mut s = answered(game(c), &[(1, nit(), Some(0))]);
    let checked = [act(0)];
    // BB acts after the check, and may face a bet of BTN with SB in or out
    for tail in [
        &[][..],
        &[act(0), act(1), act(0)],
        &[act(0), act(1), act(1)],
    ] {
        let path = [&checked, tail].concat();
        s.lock_node(&path, LockMode::Freeze, "mine".into()).unwrap();
    }
    s.iterate();
    assert!(s.profile_lock_counts()[1] > 0, "facing a bet of SB");
    let b = branch(&s, &checked);
    assert!(b.has_model());
    let mut r = learned(&b, None, 20);
    assert!(!r.apply_model().unwrap());
    assert_eq!((r.solver.iteration, r.solver.locks.len()), (20, 3));
    assert!(!r.solver.locks_moved());
}
