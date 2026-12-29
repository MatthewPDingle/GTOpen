//! A bet and a raise menu per seat after the flop.

use std::{io::Cursor, sync::Arc};

use super::{
    query::node_view,
    save::{check, load, peek, save, save_small},
    tree::{MwTree, KIND_ACTION},
    MwSolver, MwSpot, MwSpotConfig, MwTreeConfig, NP,
};
use crate::{
    query::{LockMode, PathStep},
    store::Storage,
    tree::{parse_sizes, Action, BetSize, StreetSizing},
};

/// The same menu on every street.
fn menu(bet: &str, raise: &str) -> [StreetSizing; 3] {
    std::array::from_fn(|_| StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: Vec::new(),
    })
}

fn config(board: &str, sizing: [[StreetSizing; 3]; NP]) -> MwSpotConfig {
    let mut tree = MwTreeConfig::uniform(30.0, 60.0, &[], &[]);
    tree.sizing = sizing;
    MwSpotConfig {
        board: board.into(),
        ranges: ["AA,KQ,QJ,T8s", "QQ,99,AK,JTs", "KK,TT,AQ,65s"].map(String::from),
        tree,
        seats: None,
    }
}

fn apart() -> [[StreetSizing; 3]; NP] {
    [menu("50", ""), menu("20 100", "3x"), menu("", "60 a")]
}

fn solver(cfg: MwSpotConfig, storage: Storage, rounds: u32) -> MwSolver {
    let mut s = MwSolver::new(Arc::new(MwSpot::new(cfg).unwrap()), storage);
    (0..rounds).for_each(|_| s.iterate());
    s
}

fn bytes(s: &mut MwSolver) -> Vec<u8> {
    s.ensure_symmetric();
    let mut out = Vec::new();
    save(s, Some(1.5), &mut out).unwrap();
    out
}

fn same_play(a: &MwSolver, b: &MwSolver) {
    for (i, n) in a.spot.tree.nodes.iter().enumerate() {
        if n.kind == KIND_ACTION {
            let (x, y) = (a.average_strategy(i as u32), b.average_strategy(i as u32));
            assert!(x.iter().zip(&y).all(|(u, v)| (u - v).abs() < 1e-4));
        }
    }
}

/// What the tree offers, without the settings it was built from (a save also
/// writes down the switches for older trees).
fn text(tree: &MwTree) -> String {
    serde_json::to_string(&(&tree.nodes, &tree.children, &tree.actions)).unwrap()
}

#[test]
fn a_shared_menu_is_three_equal_ones() {
    let bets = parse_sizes("33 75").unwrap();
    let raises = parse_sizes("60 a").unwrap();
    let mut shared = config("Ks9d4c7h", Default::default());
    shared.tree = MwTreeConfig::uniform(30.0, 60.0, &bets, &raises);
    let equal = config("Ks9d4c7h", std::array::from_fn(|_| menu("33 75", "60 a")));
    let [a, b] = [shared, equal].map(|c| solver(c, Storage::F32, 6));
    assert_eq!(text(&a.spot.tree), text(&b.spot.tree));
    same_play(&a, &b);
    assert!(a.spot.config.tree.shared_sizing().is_some());
    // one size on one street of one player sets them apart
    let mut t = b.spot.config.tree.clone();
    t.sizing[2][1].raise.pop();
    assert!(t.shared_sizing().is_none());
}

/// Every bet and raise in the tree is one of the sizes of the player who
/// makes it, and every size a player has is used.
#[test]
fn each_seat_has_only_its_own_sizes() {
    let spot = MwSpot::new(config("Ks9d4c7h", apart())).unwrap();
    let tree = &spot.tree;
    let mut seen: [Vec<String>; NP] = Default::default();
    let mut stack = vec![(0u32, [10.0f64; NP])]; // what each had put in as the street began
    while let Some((i, start)) = stack.pop() {
        let n = &tree.nodes[i as usize];
        let put = n.put.map(|x| x as f64);
        for a in 0..n.num_children as usize {
            let next = tree.child(n, a);
            if next != crate::tree::SENTINEL {
                stack.push((next, if n.kind == KIND_ACTION { start } else { put }));
            }
        }
        if n.kind != KIND_ACTION {
            continue;
        }
        let me = n.player as usize;
        let bets: Vec<f64> = (0..NP).map(|p| put[p] - start[p]).collect();
        let hi = (0..NP)
            .filter(|p| n.live & (1 << p) != 0)
            .map(|p| bets[p])
            .fold(0.0, f64::max);
        let all_in = 70.0 - start[me];
        let pot: f64 = put.iter().sum();
        let near = |x: f64, y: f64| (x - y).abs() < 1e-3;
        for a in tree.node_actions(n) {
            let name = match *a {
                // a size over 85% of the stack is an all-in
                Action::Bet(to) if near(to, all_in) => "bet all-in".to_string(),
                Action::Bet(to) => format!("bet {:.0}%", to / pot * 100.0),
                Action::Raise(to) if near(to, all_in) => "raise all-in".to_string(),
                Action::Raise(to) if near(to, hi * 3.0) => "raise 3x".to_string(),
                Action::Raise(to) => {
                    let share = (to - hi) / (pot + hi - bets[me]);
                    format!("raise {:.0}%", share * 100.0)
                }
                _ => continue,
            };
            if !seen[me].contains(&name) {
                seen[me].push(name);
            }
        }
    }
    seen.iter_mut().for_each(|s| s.sort());
    let [first, second, third] = &seen;
    // (the first player's half pot is all that is left after a big turn pot)
    let without_all_in = |s: &[String]| -> Vec<String> {
        let own = s.iter().filter(|x| !x.ends_with("all-in"));
        own.cloned().collect()
    };
    assert_eq!(without_all_in(first), ["bet 50%"]);
    assert!(!first.contains(&"raise all-in".into()), "{first:?}");
    let own = without_all_in(second);
    assert_eq!(own, ["bet 100%", "bet 20%", "raise 3x"]);
    assert_eq!(without_all_in(third), ["raise 60%"]);
    assert!(!third.contains(&"bet all-in".into()), "{third:?}");
    assert!(third.contains(&"raise all-in".into()), "{third:?}");
}

#[test]
fn menus_per_seat_solve_and_survive_a_save_with_locks() {
    for storage in [Storage::F32, Storage::Compressed] {
        let mut s = solver(config("Ks9d4c7h2s", apart()), storage, 250);
        let gap = s.progress(0.0).exploit_pct_pot;
        assert!(gap < 0.5, "{gap}");
        let file = bytes(&mut s);
        assert!(file.starts_with(b"GTOMW9\n"), "older programs refuse it");
        assert!(peek(&file[..]).unwrap().locks.is_empty());
        let (t, _) = load(&file[..], storage).unwrap();
        assert_eq!(t.spot.config.tree.sizing[1][2].bet.len(), 2);
        assert_eq!(text(&t.spot.tree), text(&s.spot.tree));
        same_play(&s, &t);

        // and with a lock on the second player's own sizes
        let at = [PathStep::Action { index: 0 }];
        let freqs = vec![0.2, 0.3, 0.5];
        s.record_lock_edit(|s| {
            s.lock_node(&at, LockMode::Range { freqs }, "at".into())?;
            Ok(((), "Lock".into()))
        })
        .unwrap();
        s.restart_after_locks(s.iteration);
        (0..30).for_each(|_| s.iterate());
        let file = bytes(&mut s);
        assert!(file.starts_with(b"GTOMW9\n"));
        let (t, _) = load(&file[..], storage).unwrap();
        assert!(t.locks.keys().eq(s.locks.keys()));
        let v = node_view(&t, &at).unwrap();
        assert!(v.locked);
        assert_eq!(v.actions.len(), 3);
        same_play(&s, &t);

        // the small kind, which SAVE writes, keeps both too
        let mut small = Vec::new();
        save_small(&s, Some(1.5), &mut small).unwrap();
        assert!(small.starts_with(b"GTOMWM\n"), "older programs refuse it");
        check(Cursor::new(&small), None).unwrap();
        let (t, _) = load(&small[..], storage).unwrap();
        assert_eq!(t.spot.config.tree.sizing[1][2].bet.len(), 2);
        assert_eq!(text(&t.spot.tree), text(&s.spot.tree));
        assert_eq!(t.locks, s.locks);
        let gap = |s: &MwSolver| s.progress(0.0).exploit_pct_pot;
        assert!((gap(&s) - gap(&t)).abs() < 0.02);
    }
    // a side game stays in the header beside them
    let mut both = config("Ks9d4c7h2s", apart());
    both.tree.side_gains = Some(vec![
        vec![4.0, -2.0, -2.0],
        vec![-2.0, 4.0, -2.0],
        vec![-2.0, -2.0, 4.0],
    ]);
    let gains = both.tree.side_gains.clone();
    let mut s = solver(both, Storage::F32, 2);
    let mut small = Vec::new();
    save_small(&s, None, &mut small).unwrap();
    for (file, line) in [(bytes(&mut s), "GTOMW9\n"), (small, "GTOMWM\n")] {
        assert!(file.starts_with(line.as_bytes()));
        let (t, _) = load(&file[..], Storage::F32).unwrap();
        assert_eq!(t.spot.config.tree.side_gains, gains);
        assert!(t.spot.config.tree.shared_sizing().is_none());
    }
}

/// What each player may bet and raise on each street.
fn sizes(s: &MwSolver) -> Vec<(Vec<BetSize>, Vec<BetSize>)> {
    let streets = s.spot.config.tree.sizing.iter().flatten();
    streets.map(|x| (x.bet.clone(), x.raise.clone())).collect()
}

/// Every save there is: one menu for all or one each, small or full, with a
/// player model on or without. Each has the first line that says what is in
/// it, and opens as the solve it was written from.
#[test]
fn every_kind_of_save_opens_as_it_was_saved() {
    let stats = serde_json::json!({
        "cbet": [60, 50, 40], "fold_to_bet": [55, 50, 55], "raise_bet": 8, "donk": 10
    });
    let stats = serde_json::from_value(stats).unwrap();
    let one: [[StreetSizing; 3]; NP] = std::array::from_fn(|_| menu("50", "60 a"));
    for (sizing, own) in [(one, false), (apart(), true)] {
        for model in [false, true] {
            let spot = config("Ks9d4c7h2s", sizing.clone());
            let mut s = solver(spot, Storage::Compressed, 40);
            if model {
                // the second player, who with their own sizes has two bets
                // where the others have one or none
                let on = s.lock_profile(1, &stats, Some(2)).unwrap();
                assert!(on.locked > 0);
                (0..10).for_each(|_| s.iterate());
            }
            for small in [false, true] {
                let what = format!("own sizes {own}, model {model}, small {small}");
                let mut file = Vec::new();
                match small {
                    true => save_small(&s, Some(1.5), &mut file).unwrap(),
                    false => file = bytes(&mut s),
                }
                let line = match (own, small) {
                    (true, true) => "GTOMWM\n",
                    (true, false) => "GTOMW9\n",
                    // as before there were sizes for each player
                    (false, true) => "GTOMWT\n",
                    (false, false) if model => "GTOMW4\n",
                    (false, false) => "GTOMW1\n",
                };
                assert!(file.starts_with(line.as_bytes()), "{what}");
                check(Cursor::new(&file), None).unwrap();
                let (t, _) = load(&file[..], Storage::Compressed).unwrap();
                assert_eq!(sizes(&t), sizes(&s), "{what}");
                assert_eq!(t.spot.config.tree.shared_sizing().is_none(), own);
                assert_eq!(text(&t.spot.tree), text(&s.spot.tree), "{what}");
                assert_eq!(t.lock_labels, s.lock_labels, "{what}");
                let models = t.profile_lock_counts();
                assert_eq!(models, s.profile_lock_counts(), "{what}");
                assert_eq!(models[1] > 0, model, "{what}");
                // a small save keeps the play to about a tenth of a percent
                let most = if small { 0.02 } else { 1e-4 };
                for (i, n) in s.spot.tree.nodes.iter().enumerate() {
                    if n.kind == KIND_ACTION {
                        let (x, y) = (s.average_strategy(i as u32), t.average_strategy(i as u32));
                        let off = x.iter().zip(&y).map(|(u, v)| (u - v).abs());
                        assert!(off.fold(0.0, f32::max) < most, "{what}: decision {i}");
                    }
                }
                if small {
                    // the same file again, so a solve does not wear out
                    let mut again = Vec::new();
                    save_small(&t, Some(1.5), &mut again).unwrap();
                    assert!(file == again, "{what}: saving again changed the file");
                }
            }
        }
    }
}

/// A small save from before there were sizes for each player (1.104.0, with a
/// player model on) opens, and is written again as the file it was.
#[test]
fn a_save_from_before_is_written_as_it_was() {
    let before = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/small_save_three_v3.bin"
    );
    let file = std::fs::read(before).unwrap();
    let (s, hdr) = load(&file[..], Storage::Compressed).unwrap();
    assert!(s.spot.config.tree.shared_sizing().is_some());
    let mut again = Vec::new();
    save_small(&s, hdr.exploit_pct_pot, &mut again).unwrap();
    let parts = |f: &[u8]| -> (Vec<u8>, serde_json::Value, Vec<u8>) {
        let mut lines = f.splitn(3, |b| *b == b'\n');
        let first = lines.next().unwrap().to_vec();
        let mut header: serde_json::Value = serde_json::from_slice(lines.next().unwrap()).unwrap();
        // (read and written again, its last digit may be another)
        header.as_object_mut().unwrap().remove("exploit_pct_pot");
        (first, header, lines.next().unwrap().to_vec())
    };
    let (was, is) = (parts(&file), parts(&again));
    assert_eq!(was.0, b"GTOMWT");
    assert!(was == is, "saving again changed the file");
}
