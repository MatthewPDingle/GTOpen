//! A three-player solve says the same however it is read. A report walks one
//! card for all that differ from it only by their suits, and Browse one way for
//! every player and for both ways to play. The numbers must be those of each
//! card, and of each question, on its own: to the last digit.
//!
//! (`report_plain.rs` holds the reports against a plain read-out.)

use std::sync::Arc;

use serde_json::json;
use solver::{
    cards::{card_from_str, card_to_string, suit},
    multiway::{
        eval::compatible_mass,
        query::{exploit_view, node_view, walk},
        MwSolver, MwSpot, MwSpotConfig, NP,
    },
    report::LineSummary,
    store::Store,
    tree::{parse_sizes, KIND_ACTION, KIND_CHANCE, SENTINEL},
    LockMode, PathStep, Storage,
};
use Storage::{Compressed, F32};

/// A small game after a few rounds. `sizes`: what the first player can bet on
/// each street, all in after one or two bets; `stakes`: what it is played for.
/// The chips are many: a report's four decimals then show an EV's last digits.
fn solved(board: &str, sizes: [&str; 3], stakes: &str, storage: Storage) -> MwSolver {
    let street = |bets: &str| json!({"bet": parse_sizes(bets).unwrap(), "raise": [], "donk": []});
    let (bets, none) = (sizes.map(street), [""; 3].map(street));
    let mut tree = json!({
        "starting_pot": 9e4, "stacks": [9e4, 7e4, 9e4], "sizing": [bets, none, none],
    });
    let more = match stakes {
        "chips" => json!({}),
        "rake" => json!({"rake_pct": 0.05, "rake_cap": 1.5e4}),
        "prizes" => json!({"icm": {"payouts": [5e4, 3e4, 2e4], "others": [3e5]}}),
        _ => json!({"side_gains": [[8e4, -4e4, -4e4], [-2e4, 3e4, -1e4], [-3e4, -3e4, 6e4]]}),
    };
    let more = more.as_object().unwrap().clone();
    tree.as_object_mut().unwrap().extend(more);
    let config: MwSpotConfig = serde_json::from_value(json!({
        "board": board,
        "ranges": ["AA,77,A5s,QJs,65s:0.5", "KK,AQs,A5s:0.3,JTs,98s", "QQ,22,KJs,JTs:0.6,A7s"],
        "tree": tree,
    }))
    .unwrap();
    let mut s = MwSolver::new(Arc::new(MwSpot::new(config).unwrap()), storage);
    rounds(&mut s, 5);
    s
}

fn rounds(s: &mut MwSolver, n: u32) {
    (0..n).for_each(|_| s.iterate());
    s.ensure_symmetric();
}

/// The solve's report. `once`: with one card for its twins.
fn report(s: &mut MwSolver, once: bool) -> Vec<(String, String)> {
    s.use_isomorphism = once;
    let text = |line: &LineSummary| serde_json::to_string(line).unwrap();
    let lines = s.report_lines();
    lines
        .iter()
        .map(|(key, line)| (key.clone(), text(line)))
        .collect()
}

fn same_report(game: &str, mut s: MwSolver) {
    let [once, each] = [true, false].map(|once| report(&mut s, once));
    assert_eq!(once.len(), each.len(), "{game}");
    for (once, each) in once.iter().zip(&each) {
        assert_eq!(once, each, "{game}");
    }
}

fn act(index: usize) -> PathStep {
    PathStep::Action { index }
}

fn card(card: &str) -> PathStep {
    PathStep::Card { card: card.into() }
}

fn lock(s: &mut MwSolver, path: &[PathStep], freqs: [f32; 2]) {
    let freqs = freqs.to_vec();
    s.lock_node(path, LockMode::Range { freqs }, "lock".into())
        .unwrap();
}

/// Player 1 as a calling station.
fn put_model(s: &mut MwSolver) {
    let stats = json!({
        "cbet": [40.0, 40.0, 40.0], "fold_to_bet": [15.0, 15.0, 15.0], "raise_bet": 2.0,
        "donk": 10.0, "bet_size": "min",
    });
    let stats = serde_json::from_value(stats).unwrap();
    s.lock_profile(1, &stats, Some(1)).unwrap();
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow in debug")]
fn a_report_counts_one_card_for_its_twins() {
    let games = [
        ("Ah8h3h", ["75", "75", ""], "chips"),
        ("Ah8h3h", ["", "50", "50"], "rake"),
        ("Td9d4s", ["66", "66", ""], "prizes"),
        ("Kh7h2d", ["50", "", "75"], "rake"),
        ("QsQh5c", ["75", "75", ""], "a side game"),
        ("8s8h2h", ["", "75", "75"], "prizes"),
        ("7s7h7d", ["75", "75", ""], "chips"),
        ("Ks7h2d", ["75", "75", ""], "chips"),
        ("Kh7h2hTh", ["", "50 a", "75"], "a side game"),
        ("Kh7h2dTd", ["", "75", "75"], "prizes"),
        ("Kh7h2dTd3s", ["", "", "75"], "rake"),
    ];
    for (k, (board, sizes, stakes)) in games.into_iter().enumerate() {
        let storage = [F32, Compressed][k % 2];
        same_report(board, solved(board, sizes, stakes, storage));
    }
}

/// Where hands that turn into one another are not played alike, or a lock's
/// copies are not quite the lock, no card stands for another.
#[test]
#[cfg_attr(debug_assertions, ignore = "slow in debug")]
fn a_report_tells_cards_apart_that_are_not_the_same() {
    type Change = fn(&mut MwSolver);
    let changes: [(&str, Change); 6] = [
        ("a flop nobody checks", |s| lock(s, &[], [0.0, 1.0])),
        ("a turn nobody bets", |s| {
            let nodes: Vec<usize> = (0..4).flat_map(|suit| after_turns(s, suit)).collect();
            forget(s, &nodes, 1);
        }),
        ("a lock on the flop", |s| lock(s, &[], [0.37, 0.63])),
        ("locks on turns", |s| {
            for turn in ["9c", "3h", "Td"] {
                lock(s, &[act(0), act(0), act(0), card(turn)], [0.29, 0.71]);
            }
        }),
        ("a player model", put_model),
        // what a solve on a graphics card does in the last digits, only more
        ("hands not played like their mirror images", |s| {
            let hands = s.spot.hands[0].len();
            match &mut s.strat[0] {
                Store::F32(kept) => kept.as_mut_slice()[..hands / 2].fill(0.0),
                Store::U16 { q, .. } => q.as_mut_slice()[..hands / 2].fill(0),
                _ => unreachable!(),
            }
        }),
    ];
    for (k, (what, change)) in changes.into_iter().enumerate() {
        let storage = [F32, Compressed][k % 2];
        let mut s = solved("Kh7h2d", ["75", "75", ""], "chips", storage);
        change(&mut s);
        s.mark_sym_dirty();
        s.ensure_symmetric();
        same_report(what, s);
    }
}

/// The nodes after every turn card of `suit`.
fn after_turns(s: &MwSolver, of: u8) -> Vec<usize> {
    let tree = &s.spot.tree;
    let (mut nodes, mut after) = (vec![(0u32, false)], Vec::new());
    while let Some((n, is)) = nodes.pop() {
        let node = &tree.nodes[n as usize];
        let next = &tree.children[node.children_start as usize..];
        if node.kind == KIND_ACTION {
            after.extend(is.then_some(n as usize));
            nodes.extend(next[..node.num_children as usize].iter().map(|&n| (n, is)));
        } else if node.kind == KIND_CHANCE {
            let cards = (0..52).zip(next).filter(|(_, &n)| n != SENTINEL);
            nodes.extend(cards.map(|(c, &n)| (n, is || (node.street == 1 && suit(c) == of))));
        }
    }
    after
}

/// Keeps nothing of action `a` at the `nodes`.
fn forget(s: &mut MwSolver, nodes: &[usize], a: usize) {
    let spot = s.spot.clone();
    for node in nodes.iter().map(|&n| &spot.tree.nodes[n]) {
        let hands = spot.hands[node.player as usize].len();
        let from = node.data_offset as usize + a * hands;
        let row = from..from + hands;
        match &mut s.strat[node.player as usize] {
            _ if a >= node.num_children as usize => (),
            Store::F32(kept) => kept.as_mut_slice()[row].fill(0.0),
            Store::U16 { q, .. } => q.as_mut_slice()[row].fill(0),
            _ => unreachable!(),
        }
    }
}

/// A report never looks at a twin: what is kept there may be anything.
#[test]
#[cfg_attr(debug_assertions, ignore = "slow in debug")]
fn a_report_does_not_walk_the_twins() {
    let mut s = solved("Kh7h2d", ["75", "75", ""], "chips", Compressed);
    let want = report(&mut s, true);
    // clubs stand for spades here
    let spade = card_from_str("9s").unwrap();
    let first = s.spot.card_rep(spade, &s.spot.perms_fixing(&[])).0;
    assert_eq!(card_to_string(first), "9c");
    let twins = after_turns(&s, suit(spade));
    forget(&mut s, &twins, 0);
    assert!(report(&mut s, true) == want);
    assert!(report(&mut s, false) != want);
}

/// Points of a game, `most` of them: every action, and of a street's cards the
/// first and the last that stand for themselves.
fn points(s: &MwSolver, most: usize) -> Vec<Vec<PathStep>> {
    let spot = &s.spot;
    let mut found = vec![(0u32, Vec::new(), Vec::new())];
    for k in 0..most {
        let Some((n, path, dealt)) = found.get(k).cloned() else {
            break;
        };
        let node = &spot.tree.nodes[n as usize];
        let then = |step: PathStep| [&path[..], &[step]].concat();
        if node.kind == KIND_ACTION {
            for a in 0..node.num_children as usize {
                found.push((spot.tree.child(node, a), then(act(a)), dealt.clone()));
            }
        } else if node.kind == KIND_CHANCE {
            let swaps = spot.perms_fixing(&dealt);
            let next = |c: u8| spot.tree.children[node.children_start as usize + c as usize];
            let cards: Vec<u8> = (0..52)
                .filter(|&c| next(c) != SENTINEL && !dealt.contains(&c))
                .filter(|&c| spot.card_rep(c, &swaps).0 == c)
                .collect();
            for c in [cards[0], *cards.last().unwrap()] {
                let path = then(card(&card_to_string(c)));
                found.push((next(c), path, [&dealt[..], &[c]].concat()));
            }
        }
    }
    found.truncate(most);
    found.into_iter().map(|(_, path, _)| path).collect()
}

/// Browse's EVs at a point of a game for chips, against a walk for each player
/// and each way to play (`MwSolver::node_values`).
fn same_browse(game: &str, s: &MwSolver, path: &[PathStep]) {
    let (idx, reach, dealt) = walk(s, path).unwrap();
    let (tree, node) = (&s.spot.tree, &s.spot.tree.nodes[idx as usize]);
    let reach = reach.each_ref().map(|r| &r[..]);
    let here = node_view(s, path).unwrap();
    for p in 0..NP {
        let hands = &s.spot.hands[p];
        let mut mass = vec![0f32; hands.len()];
        compatible_mass(&s.spot, p, reach, &mut mass);
        for (mass, hand) in mass.iter_mut().zip(hands) {
            if dealt.as_slice().iter().any(|c| hand.mask & (1 << c) != 0) {
                *mass = 0.0;
            }
        }
        // counted from giving up the pot, which costs what is in it
        let evs = |idx: u32, best: bool| -> Vec<Option<u32>> {
            let values = s.node_values(idx, p, reach, dealt, best);
            let ev = |(&v, &m): (&f32, &f32)| {
                let ev = v as f64 / m as f64 + node.put[p] as f64;
                (m > 0.0).then_some((ev as f32).to_bits())
            };
            values.iter().zip(&mass).map(ev).collect()
        };
        let bits = |x: Option<f32>| x.map(f32::to_bits);
        let at = format!("{game}, {path:?}, player {p}");

        let best = exploit_view(s, path, p).unwrap().hands;
        let br: Vec<_> = best.iter().map(|h| bits(h.br_ev)).collect();
        let cur: Vec<_> = best.iter().map(|h| bits(h.cur_ev)).collect();
        assert_eq!(br, evs(idx, true), "{at}");
        assert_eq!(cur, evs(idx, false), "{at}");

        let hands = &here.players[p].hands;
        if node.kind == KIND_ACTION && node.player as usize == p {
            for a in 0..node.num_children as usize {
                let next = tree.child(node, a);
                let of = |evs: &Option<Vec<Option<f32>>>| bits(evs.as_ref().unwrap()[a]);
                let best: Vec<_> = best.iter().map(|h| of(&h.evs)).collect();
                let solved: Vec<_> = hands.iter().map(|h| of(&h.evs)).collect();
                assert_eq!(best, evs(next, true), "{at}, action {a}");
                assert_eq!(solved, evs(next, false), "{at}, action {a}");
            }
        } else if here.live[p] {
            let ev: Vec<_> = hands.iter().map(|h| bits(h.ev)).collect();
            assert_eq!(ev, evs(idx, false), "{at}");
        }
    }
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow in debug")]
fn browse_shows_what_a_walk_for_each_question_gives() {
    let river = solved("Kh7h2dTd3s", ["", "", "50 a"], "rake", F32);
    let mut locked = solved("Kh7h2dTd", ["", "75", "75"], "chips", Compressed);
    let river_bet = [act(0), act(0), act(0), card("9c")];
    lock(&mut locked, &river_bet, [0.29, 0.71]);
    rounds(&mut locked, 2);
    let mut model = solved("Kh7h2hTh", ["", "50", "a"], "rake", F32);
    put_model(&mut model);
    model.ensure_symmetric();
    let flop = solved("Kh7h2d", ["75", "75", ""], "chips", Compressed);
    for (game, s, most) in [
        ("a river", river, 60),
        ("a lock on a turn", locked, 60),
        ("a player model", model, 60),
        ("a flop", flop, 20),
    ] {
        for path in points(&s, most) {
            same_browse(game, &s, &path);
        }
    }
}

/// Fast smoke test kept enabled in debug builds so standard `cargo test`
/// exercises both suit-orbit report folding and 1-pass Browse/exploit queries.
#[test]
fn turn_report_and_browse_match_plain_in_debug() {
    let turn = solved("Kh7h2dTd", ["", "75", "75"], "rake", F32);
    for path in [
        &[][..],
        &[act(0), act(0), act(0), card("9c")],
        &[act(0), act(0), act(0), card("9s")],
    ] {
        same_browse("turn smoke", &turn, path);
    }
    same_report("turn smoke", turn);

    let river = solved("Kh7h2dTd3s", ["", "", "50 a"], "chips", Compressed);
    same_browse("river smoke", &river, &[]);
    same_report("river smoke", river);
}
