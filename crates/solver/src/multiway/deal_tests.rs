//! Practice hands of three-player solves (`deal.rs`).

use std::{collections::HashMap, sync::Arc};

use super::{
    deal::{MwDealt, MwStand},
    query::{exploit_view, node_view, walk},
    tree::KIND_ACTION,
    MwSolver, MwSpot, MwSpotConfig, MwTreeConfig,
};
use crate::{
    cards::{card_mask, combo_to_string, parse_cards, Card},
    datagen::Rng,
    query::{HandEdit, LockMode, PathStep, PostflopStats},
    reasons::PLAYED,
    store::Storage,
    tree::parse_sizes,
};

const POT: f64 = 30.0;

fn act(index: usize) -> PathStep {
    PathStep::Action { index }
}

fn two(text: &str) -> (Card, Card) {
    let c = parse_cards(text).unwrap();
    (c[0].max(c[1]), c[0].min(c[1]))
}

fn solver(board: &str, ranges: [&str; 3], stacks: [f64; 3], rounds: u32) -> MwSolver {
    let mut tree = MwTreeConfig::uniform(
        POT,
        60.0,
        &parse_sizes("60").unwrap(),
        &parse_sizes("a").unwrap(),
    );
    tree.stacks = stacks;
    let spot = MwSpot::new(MwSpotConfig {
        board: board.into(),
        ranges: ranges.map(String::from),
        tree,
        seats: None,
    });
    let mut s = MwSolver::new(Arc::new(spot.unwrap()), Storage::Compressed);
    (0..rounds).for_each(|_| s.iterate());
    s.ensure_symmetric();
    s
}

const RANGES: [&str; 3] = [
    "AA,KK,99,AK,KQ,QJ:0.5,JT,T8s",
    "QQ-88,AK,KQ:0.4,KJs,QJs,JTs",
    "KK,TT-77,AK,AQ:0.7,KTs,QTs,65s",
];

fn river() -> MwSolver {
    solver("Ks9d4c7h2s", RANGES, [60.0; 3], 200)
}

/// Two suits of the board mirror each other, so some turns and rivers are
/// copies of others.
fn turn() -> MwSolver {
    let ranges = ["AA,KK,AK,QJs,T8s", "QQ-99,AK,KQs,JTs", "KK,TT-77,AQs,65s"];
    solver("Ks9d4cKh", ranges, [25.0, 40.0, 40.0], 30)
}

/// No card is out twice, and every step the dealt seats made is one their
/// range makes and their cards can make.
fn check_deal(s: &MwSolver, d: &MwDealt, from: u8) {
    let (idx, _, dealt) = walk(s, &d.path).unwrap();
    let node = &s.spot.tree.nodes[idx as usize];
    assert_eq!((node.kind, node.player as usize), (KIND_ACTION, d.hero));
    assert!(node.street >= from);
    let mut seen = s.spot.board_mask;
    let cards = dealt.as_slice().iter().copied();
    for c in cards.chain(d.cards.iter().flat_map(|c| [c.0, c.1])) {
        assert_eq!(seen & card_mask(c), 0, "a card was dealt twice");
        seen |= card_mask(c);
    }
    for (n, step) in d.path.iter().enumerate() {
        let PathStep::Action { index } = step else {
            continue;
        };
        let (idx, reach, _) = walk(s, &d.path[..n]).unwrap();
        let p = s.spot.tree.nodes[idx as usize].player as usize;
        let (sigma, nh) = (s.average_strategy(idx), reach[p].len());
        let took: f32 = (0..nh).map(|i| reach[p][i] * sigma[index * nh + i]).sum();
        let all: f32 = reach[p].iter().sum();
        assert!(took >= PLAYED * all * 0.999);
    }
}

#[test]
fn deals_stop_at_the_users_turn_with_no_card_twice() {
    let s = turn();
    let mut rng = Rng::new(7);
    for hero in 0..3 {
        for from in 1..3u8 {
            for _ in 0..40 {
                let d = s.deal_hand(hero, from, &mut rng).unwrap();
                assert_eq!(d.hero, hero);
                check_deal(&s, &d, from);
            }
        }
    }
}

/// The largest gap, in standard errors, between how often things came up and
/// how often they should; things due under 25 times are counted together.
fn off_by(seen: &HashMap<usize, f64>, want: &HashMap<usize, f64>, n: f64) -> f64 {
    assert!(seen.keys().all(|k| want.contains_key(k)));
    let total: f64 = want.values().sum();
    let (mut worst, mut rare) = (0f64, (0f64, 0f64));
    let mut gap = |got: f64, p: f64| worst = worst.max((got - n * p).abs() / (n * p).sqrt());
    for (k, w) in want {
        let (got, p) = (seen.get(k).copied().unwrap_or(0.0), w / total);
        if n * p < 25.0 {
            rare = (rare.0 + got, rare.1 + p);
        } else {
            gap(got, p);
        }
    }
    if n * rare.1 >= 25.0 {
        gap(rare.0, rare.1);
    }
    worst
}

/// Ranges that take a lot of cards from each other, at uneven weights.
fn crowded() -> MwSolver {
    let ranges = ["AA,KK:0.5,AK", "AA:0.3,AK,AQs", "KK,AK:0.6,QQ"];
    solver("9d8c4h2s2d", ranges, [60.0; 3], 100)
}

/// Deals come up as often as the product of the three `reach`es says: each
/// player's hands, counted over all triples that share no card.
fn check_often(s: &MwSolver, reach: &[Vec<f32>; 3], n: usize, mut deal: impl FnMut() -> MwDealt) {
    let hands = &s.spot.hands;
    let mut want: [HashMap<usize, f64>; 3] = Default::default();
    for (i, a) in hands[0].iter().enumerate() {
        for (j, b) in hands[1].iter().enumerate() {
            for (k, c) in hands[2].iter().enumerate() {
                if a.mask & b.mask == 0 && (a.mask | b.mask) & c.mask == 0 {
                    let w = reach[0][i] as f64 * reach[1][j] as f64 * reach[2][k] as f64;
                    if w == 0.0 {
                        continue;
                    }
                    for (p, i) in [i, j, k].into_iter().enumerate() {
                        *want[p].entry(i).or_default() += w;
                    }
                }
            }
        }
    }
    let mut seen: [HashMap<usize, f64>; 3] = Default::default();
    for _ in 0..n {
        let d = deal();
        for p in 0..3 {
            let is = |h: &crate::game::HandInfo| (h.c1, h.c2) == d.cards[p];
            let i = hands[p].iter().position(is).unwrap();
            *seen[p].entry(i).or_default() += 1.0;
        }
    }
    for p in 0..3 {
        let worst = off_by(&seen[p], &want[p], n as f64);
        assert!(worst < 4.5, "player {p}: {worst} standard errors");
    }
}

#[test]
fn hands_come_as_often_as_the_ranges_and_the_other_hands_let_them() {
    let s = crowded();
    let mut rng = Rng::new(17);
    // the first player acts at once, so none of these deals is thrown away
    check_often(&s, &s.spot.weights, 40_000, || {
        let d = s.deal_hand(0, 0, &mut rng).unwrap();
        assert!(d.path.is_empty());
        d
    });
}

#[test]
fn a_drill_deals_the_hands_that_get_to_its_decision() {
    let s = crowded();
    let mut rng = Rng::new(23);
    // the root, after a check, a bet, a bet that was called and one that was
    // folded to: those of them the solve gets to
    let lines = [
        vec![],
        vec![act(0)],
        vec![act(1)],
        vec![act(1), act(0)],
        vec![act(1), act(1)],
        vec![act(0), act(1), act(0)],
        vec![act(0), act(0), act(1), act(0)],
    ];
    let mut dealt = 0;
    for line in &lines {
        if !s.can_deal_at(line).unwrap() {
            assert!(s.deal_at(line, &mut rng).is_err());
            continue;
        }
        let (_, reach, _) = walk(&s, line).unwrap();
        check_often(&s, &reach, 15_000, || s.deal_at(line, &mut rng).unwrap());
        dealt += 1;
    }
    assert!(dealt >= 3, "{dealt}");

    // with cards still to come and suit twins: on the line, no card twice,
    // and it plays on from there
    let s = turn();
    for n in 0..12 {
        let line = s.deal_hand(n % 3, 1 + n as u8 % 2, &mut rng).unwrap().path;
        assert!(s.can_deal_at(&line).unwrap());
        for _ in 0..20 {
            let d = s.deal_at(&line, &mut rng).unwrap();
            assert_eq!((d.hero, d.path.len()), (n % 3, line.len()));
            check_deal(&s, &d, 1);
            let (_, reach, _) = walk(&s, &line).unwrap();
            for (p, cards) in d.cards.iter().enumerate() {
                let is = |h: &crate::game::HandInfo| (h.c1, h.c2) == *cards;
                let i = s.spot.hands[p].iter().position(is).unwrap();
                assert!(reach[p][i] > 0.0, "a hand that never gets there");
            }
            let mut on = d.path.clone();
            on.push(act(0));
            s.play_on(&mut on, &d.cards, d.hero, 0, &mut rng).unwrap();
        }
    }
}

#[test]
fn a_drill_needs_a_decision_the_solve_gets_to() {
    let mut rng = Rng::new(5);
    let mut s = river();
    // a bet and two folds: nobody acts
    let over = [act(1), act(0), act(0)];
    assert!(!s.can_deal_at(&over).unwrap());
    assert!(s.deal_at(&over, &mut rng).is_err());
    assert!(s.can_deal_at(&[act(9)]).is_err());
    // a bet the range is held to never making, and one it is held to
    for (freqs, drills) in [([1.0, 0.0], false), ([0.0, 1.0], true)] {
        let mode = LockMode::Range {
            freqs: freqs.to_vec(),
        };
        s.lock_node(&[], mode, String::new()).unwrap();
        s.iterate();
        s.ensure_symmetric();
        assert_eq!(s.can_deal_at(&[act(1)]).unwrap(), drills);
        assert_eq!(s.deal_at(&[act(1)], &mut rng).is_ok(), drills);
        assert_eq!(s.can_deal_at(&[act(0)]).unwrap(), !drills);
    }
    // not solved yet
    let s = solver("Ks9d4c7h2s", RANGES, [60.0; 3], 0);
    assert!(!s.can_deal_at(&[]).unwrap());
}

#[test]
fn a_drill_on_a_suit_twin_goes_by_the_lock_on_the_other_card() {
    let mut s = turn();
    let mut rng = Rng::new(29);
    let river = |c: &str| vec![act(0), act(0), act(0), PathStep::Card { card: c.into() }];
    let bet = |c: &str| [river(c), vec![act(1)]].concat();
    // on the 8h only the hands with the ace of hearts bet, always
    let ace = |c: Card, suit: &str| c == parse_cards(suit).unwrap()[0];
    let edits: Vec<_> = s.spot.hands[0]
        .iter()
        .filter(|h| h.mask & card_mask(parse_cards("8h").unwrap()[0]) == 0)
        .map(|h| {
            let with = ace(h.c1, "Ah") || ace(h.c2, "Ah");
            HandEdit {
                combo: combo_to_string(h.c1, h.c2),
                freqs: if with { vec![0.0, 1.0] } else { vec![1.0, 0.0] },
            }
        })
        .collect();
    s.lock_node(&river("8h"), LockMode::Hands { edits }, String::new())
        .unwrap();
    s.iterate();
    s.ensure_symmetric();
    // on the 8s, its twin, those are the hands with the ace of spades
    for (card, suit) in [("8h", "Ah"), ("8s", "As")] {
        assert!(s.can_deal_at(&bet(card)).unwrap(), "{card}");
        for _ in 0..50 {
            let d = s.deal_at(&bet(card), &mut rng).unwrap();
            let (a, b) = d.cards[0];
            assert!(ace(a, suit) || ace(b, suit), "{card}");
            check_deal(&s, &d, 2);
        }
    }
    // held right at the least a line is solved for: both cards say the same
    for bets in [0.049, 0.05, 0.051] {
        let mode = LockMode::Range {
            freqs: vec![1.0 - bets, bets],
        };
        s.lock_node(&river("8s"), mode, String::new()).unwrap();
        s.iterate();
        s.ensure_symmetric();
        let says = ["8h", "8s"].map(|c| s.can_deal_at(&bet(c)).unwrap());
        assert_eq!(says[0], says[1], "{bets}");
        assert!(bets == 0.05 || says[0] == (bets > 0.05), "{bets}");
    }
}

#[test]
fn the_seats_play_their_own_cards_at_the_solves_frequencies() {
    let s = river();
    let mut rng = Rng::new(5);
    // the last player's first decision: what the two before them did, against
    // the reach of the same hands through the tree
    let n = 30_000;
    let mut seen: HashMap<usize, f64> = HashMap::new();
    let mut lines: HashMap<Vec<usize>, usize> = HashMap::new();
    for _ in 0..n {
        let d = s.deal_hand(2, 0, &mut rng).unwrap();
        let line = d.path.iter().map(|p| match p {
            PathStep::Action { index } => *index,
            _ => unreachable!("no card is left to come"),
        });
        let next = lines.len();
        let at = *lines.entry(line.collect()).or_insert(next);
        *seen.entry(at).or_default() += 1.0;
    }
    assert!(lines.len() >= 3, "{lines:?}");
    let mut want: HashMap<usize, f64> = HashMap::new();
    for (line, at) in &lines {
        let path: Vec<PathStep> = line.iter().map(|&i| act(i)).collect();
        let (_, reach, _) = walk(&s, &path).unwrap();
        let mut mass = vec![0f32; reach[2].len()];
        let rr = [&reach[0][..], &reach[1][..], &reach[2][..]];
        super::eval::compatible_mass(&s.spot, 2, rr, &mut mass);
        let m: f64 = mass
            .iter()
            .zip(&reach[2])
            .map(|(&m, &r)| (m * r) as f64)
            .sum();
        want.insert(*at, m);
    }
    let worst = off_by(&seen, &want, n as f64);
    assert!(worst < 4.5, "{worst} standard errors: {seen:?} {want:?}");
}

#[test]
fn a_decision_says_what_the_node_and_the_best_reply_say() {
    let mut s = turn();
    // a lock below, on a branch other cards mirror
    let check = [act(0), act(0), act(0)];
    let mut mirrored = check.to_vec();
    mirrored.push(PathStep::Card { card: "8h".into() });
    let never_bets = LockMode::Range {
        freqs: vec![1.0, 0.0],
    };
    s.lock_node(&mirrored, never_bets, String::new()).unwrap();
    s.ensure_symmetric();
    let mut rng = Rng::new(3);
    let mut paths = vec![vec![], mirrored.clone()];
    mirrored[3] = PathStep::Card { card: "8s".into() };
    paths.push(mirrored);
    for hero in 0..3 {
        for from in [1, 2] {
            paths.push(s.deal_hand(hero, from, &mut rng).unwrap().path);
        }
    }
    for path in &paths {
        let (d, v) = (
            s.graded_decision(path, None).unwrap(),
            node_view(&s, path).unwrap(),
        );
        let e = exploit_view(&s, path, d.player).unwrap();
        assert_eq!(v.player, Some(d.player as u8));
        assert_eq!((d.street, d.pot, &d.board), (v.street, v.pot, &v.board));
        assert_eq!(d.actions.len(), v.actions.len());
        assert_eq!(d.history.len(), path.len() + 1);
        let evs = d.evs.as_ref().expect("a small tree is priced everywhere");
        let hands = &v.players[d.player].hands;
        let all: f64 = hands.iter().map(|h| h.reach as f64).sum();
        let mut took = vec![0f64; d.actions.len()];
        for (i, h) in hands.iter().enumerate() {
            assert_eq!(d.reach[i], h.reach);
            assert_eq!((!d.eq[i].is_nan()).then_some(d.eq[i]), h.eq);
            assert_eq!(Some(&evs[i]), e.hands[i].evs.as_ref());
            for (a, took) in took.iter_mut().enumerate() {
                let does = h.strategy.as_ref().unwrap()[a];
                assert_eq!(d.sigma[a * hands.len() + i], does);
                *took += h.reach as f64 * does as f64;
                // playing on at its best is worth at least the solve's play,
                // and the same where no play is left
                let (best, plays) = (evs[i][a], h.evs.as_ref().unwrap()[a]);
                if let (Some(best), Some(plays)) = (best, plays) {
                    assert!(best >= plays - 0.01, "{} {best} {plays}", h.combo);
                    assert!(!d.ends[a] || (best - plays).abs() < 0.01);
                }
            }
        }
        for (f, t) in d.freqs.iter().zip(&took) {
            assert!((f - t / all).abs() < 1e-6);
        }
        for (a, over) in d.ends.iter().enumerate() {
            let mut on = path.clone();
            on.push(act(a));
            let fold = d.actions[a].kind == "fold";
            assert_eq!(*over, fold || s.betting_over(&on).unwrap());
        }
    }
}

#[test]
fn locked_play_is_dealt_and_graded() {
    let mut s = river();
    let to = |f: &[f32]| LockMode::Range { freqs: f.to_vec() };
    // the first player always bets, the second always folds to it
    s.lock_node(&[], to(&[0.0, 1.0]), String::new()).unwrap();
    s.lock_node(&[act(1)], to(&[1.0, 0.0, 0.0]), String::new())
        .unwrap();
    s.ensure_symmetric();
    let mut rng = Rng::new(9);
    for _ in 0..50 {
        let d = s.deal_hand(2, 0, &mut rng).unwrap();
        assert!(matches!(
            d.path[..],
            [PathStep::Action { index: 1 }, PathStep::Action { index: 0 }]
        ));
    }
    let d = s.graded_decision(&[], None).unwrap();
    assert!((d.freqs[1] - 1.0).abs() < 1e-6);
    // and it is what a bet's fold equity counts on
    let cards = two("KdQd");
    let both = s.all_fold(&[], 1, 0, cards).unwrap().unwrap();
    let after = node_view(&s, &[act(1), act(0)]).unwrap();
    let last = &after.players[2].hands;
    let blocked = card_mask(cards.0) | card_mask(cards.1);
    // the folder's hands take cards from the last player too
    let (mut all, mut folds) = (0f64, 0f64);
    for h in last {
        let m = card_mask(h.c1) | card_mask(h.c2);
        if m & blocked != 0 {
            continue;
        }
        for (b, w) in s.spot.hands[1].iter().zip(&s.spot.weights[1]) {
            if b.mask & (m | blocked) == 0 {
                let w = *w as f64 * h.reach as f64;
                all += w;
                folds += w * h.strategy.as_ref().unwrap()[0] as f64;
            }
        }
    }
    assert!((both - folds / all).abs() < 1e-4, "{both} {}", folds / all);
    assert!(both > 0.0 && both < 1.0);
}

#[test]
fn what_the_user_locked_is_played_and_never_asked() {
    let mut rng = Rng::new(3);
    let halves = || LockMode::Range {
        freqs: vec![0.5, 0.5],
    };
    // the first player's first decision: they are asked about later ones
    let mut s = river();
    assert!(s.deal_hand(0, 0, &mut rng).unwrap().path.is_empty());
    assert!(s.can_deal_at(&[]).unwrap());
    s.lock_node(&[], halves(), String::new()).unwrap();
    s.ensure_symmetric();
    // behind the lock the play is the one from before it until it is solved again
    let check = [act(0)];
    assert!(!s.can_deal_at(&check).unwrap());
    let old = s.deal_at(&check, &mut rng).err().unwrap();
    assert!(old.contains("solve again"), "{old}");
    s.iterate();
    s.ensure_symmetric();
    assert!(s.can_deal_at(&check).unwrap());
    assert!(!s.can_deal_at(&[]).unwrap());
    let locked = s.deal_at(&[], &mut rng).err().unwrap();
    assert!(locked.contains("locked"), "{locked}");
    for _ in 0..30 {
        let d = s.deal_hand(0, 0, &mut rng).unwrap();
        assert!(!d.path.is_empty());
        check_deal(&s, &d, 0);
    }
    // a lock on one river goes for its suit twin too
    let mut s = turn();
    let river = |c: &str| vec![act(0), act(0), act(0), PathStep::Card { card: c.into() }];
    s.lock_node(&river("8h"), halves(), String::new()).unwrap();
    s.iterate();
    s.ensure_symmetric();
    for (card, asked) in [("8h", false), ("8s", false), ("2c", true)] {
        let mut path = river(card);
        assert_eq!(s.can_deal_at(&path).unwrap(), asked, "{card}");
        let hands = [two("AdKd"), two("JhJd"), two("TdTh")];
        let stand = s.play_on(&mut path, &hands, 0, 0, &mut rng).unwrap();
        let first = path.len() == 4 && stand == MwStand::Turn;
        assert_eq!(first, asked, "{card}");
    }
}

#[test]
fn a_seat_never_starts_a_line_its_range_hardly_takes() {
    let mut s = river();
    // one hand of the first player always bets, all their others check
    let cards = [two("AdAc"), two("QhQd"), two("TdTh")];
    let edits = s.spot.hands[0].iter().map(|h| HandEdit {
        combo: combo_to_string(h.c1, h.c2),
        freqs: match (h.c1, h.c2) == cards[0] {
            true => vec![0.0, 1.0],
            false => vec![1.0, 0.0],
        },
    });
    let edits = LockMode::Hands {
        edits: edits.collect(),
    };
    s.lock_node(&[], edits, String::new()).unwrap();
    s.ensure_symmetric();
    let bets = s.range_play(&[]).unwrap().1[1];
    assert!(bets > 0.0 && bets < PLAYED as f64, "{bets}");
    // dealt that hand, they do what the rest of the range does
    let mut rng = Rng::new(19);
    for _ in 0..2_000 {
        let mut path = Vec::new();
        s.play_on(&mut path, &cards, 2, 0, &mut rng).unwrap();
        assert!(matches!(path[0], PathStep::Action { index: 0 }));
    }
}

#[test]
fn any_seat_is_one_that_has_something_to_decide() {
    let mut s = river();
    let mut rng = Rng::new(13);
    let mut dealt = |s: &MwSolver| -> [usize; 3] {
        let mut seats = [0; 3];
        (0..60).for_each(|_| seats[s.deal_any(0, &mut rng).unwrap().hero] += 1);
        seats
    };
    assert!(dealt(&s).iter().all(|&n| n > 5));
    // every decision of the first player locked: the two others are left
    for idx in 0..s.spot.tree.nodes.len() as u32 {
        let node = &s.spot.tree.nodes[idx as usize];
        if node.kind == KIND_ACTION && node.player == 0 {
            let play = s.average_strategy(idx);
            s.put_lock(idx, play, String::new());
        }
    }
    s.ensure_symmetric();
    let [none, second, third] = dealt(&s);
    assert!(none == 0 && second > 5 && third > 5, "{second} {third}");
    // a seat that was asked for is not swapped for another
    assert!(s.deal_hand(0, 0, &mut Rng::new(1)).is_err());
}

#[test]
fn a_seat_that_plays_a_player_model_is_never_the_users() {
    let mut s = river();
    let mut rng = Rng::new(5);
    let station = PostflopStats {
        contextual_betting: None,
        cbet: [40.0; 3],
        fold_to_bet: [15.0; 3],
        fold_to_pot: None,
        raise_bet: 2.0,
        donk: 10.0,
        bet_size: "min".into(),
        lead: None,
        stab: None,
        bet_pct: None,
    };
    s.lock_profile(1, &station, Some(1)).unwrap();
    s.iterate();
    s.ensure_symmetric();
    assert_eq!([0, 1, 2].map(|p| s.plays_a_model(p)), [false, true, false]);
    let none = s.deal_hand(1, 0, &mut rng).err().unwrap();
    assert!(none.contains("player model"), "{none}");
    // any seat: one of the two that have an answer to learn
    let mut seats = [0; 3];
    for _ in 0..60 {
        let d = s.deal_any(0, &mut rng).unwrap();
        check_deal(&s, &d, 0);
        seats[d.hero] += 1;
    }
    assert!(seats[1] == 0 && seats[0] > 5 && seats[2] > 5, "{seats:?}");
    // a model on the two others as well: nobody is left to ask
    s.lock_profile(0, &station, Some(1)).unwrap();
    s.lock_profile(2, &station, Some(1)).unwrap();
    s.ensure_symmetric();
    let none = s.deal_any(0, &mut rng).err().unwrap();
    assert!(none.contains("every seat plays a player model"), "{none}");
}

#[test]
fn hands_play_on_to_their_end_and_pay_out_the_pot() {
    let s = turn();
    let mut rng = Rng::new(3);
    let (mut out, mut won, mut shown) = (0, 0, 0);
    for n in 0..150 {
        let hero = n % 3;
        let d = s.deal_hand(hero, 1, &mut rng).unwrap();
        let mut path = d.path.clone();
        // the user takes the first, the second or the last action each time
        let end = loop {
            let v = s.graded_decision(&path, None).unwrap();
            path.push(act((n / 3 % 3).min(v.actions.len() - 1)));
            match s.play_on(&mut path, &d.cards, hero, 0, &mut rng).unwrap() {
                MwStand::Turn => continue,
                end => break end,
            }
        };
        assert_eq!(s.path_history(&path).unwrap().len(), path.len() + 1);
        assert!(!s.betting_over(&d.path).unwrap());
        let settled = s.settle(&path, &d.cards).unwrap();
        let v = node_view(&s, &path).unwrap();
        // what is in the pot less a bet's part that nobody called
        let mut put = v.put;
        put.sort_by(f64::total_cmp);
        let pot = put[0] + 2.0 * put[1];
        match end {
            MwStand::Turn => unreachable!(),
            MwStand::Out => {
                assert!(!v.live[hero]);
                out += 1;
            }
            MwStand::Won(p) => {
                let won_by = settled.unwrap().won;
                assert!(p == hero && (won_by[p] - pot).abs() < 1e-4);
                won += 1;
            }
            MwStand::Showdown => {
                let e = settled.unwrap();
                assert!((e.won.iter().sum::<f64>() - pot).abs() < 1e-4);
                assert_eq!(e.board.len(), 5);
                assert!(s.betting_over(&path).unwrap());
                let best = e.ranks.iter().flatten().max();
                let who = (0..3).find(|&p| e.ranks[p].as_ref() == best).unwrap();
                assert!(e.won[who] > 0.0);
                assert!((0..3).all(|p| e.ranks[p].is_some() == v.live[p]));
                shown += 1;
            }
        }
    }
    assert!(out > 0 && won > 0 && shown > 0, "{out} {won} {shown}");
}

#[test]
fn a_side_pot_goes_to_the_best_hand_that_paid_for_it() {
    // the first player is all-in for 20, the two others for 60
    let s = solver("Ks9d4c7h2s", RANGES, [20.0, 60.0, 60.0], 100);
    let mut path = Vec::new();
    // everyone takes the biggest action there is until the hand is over
    while let Ok(d) = s.graded_decision(&path, None) {
        path.push(act(d.actions.len() - 1));
    }
    assert_eq!(node_view(&s, &path).unwrap().put, [30.0, 70.0, 70.0]);
    let won = |cards: [&str; 3]| s.settle(&path, &cards.map(two)).unwrap().unwrap().won;
    // the short stack has the best hand: 3 x 30 for them, 2 x 40 on the side
    assert_eq!(won(["KcKd", "QhQd", "TcTd"]), [90.0, 80.0, 0.0]);
    assert_eq!(won(["QcJc", "QhQd", "9c9h"]), [0.0, 0.0, 170.0]);
    assert_eq!(won(["KcQc", "AhKh", "AdKd"]), [0.0, 85.0, 85.0]);
    // a player who is all-in cannot fold, so no bet over them wins at once
    let bet = [act(1)];
    let raise = node_view(&s, &bet).unwrap().actions.len() - 1;
    let wins = s.all_fold(&bet, raise, 1, two("AhKh")).unwrap();
    assert_eq!(wins, None);
}

#[test]
fn close_ones_are_close_with_and_without_prices() {
    let s = river();
    let mut rng = Rng::new(11);
    // how often there was a close one to deal, by a price and by the mix
    let mut found = [0; 2];
    for n in 0..60 {
        let hero = n % 3;
        let nh = s.spot.hands[hero].len();
        let mut d = s.deal_hand(hero, 0, &mut rng).unwrap();
        let mut at = s.graded_decision(&d.path, None).unwrap();
        for (k, found) in found.iter_mut().enumerate() {
            if k == 1 {
                at.evs = None; // as on the first street of a very big tree
            }
            let before = d.cards;
            s.deal_close(&mut d, &at, &mut rng);
            check_deal(&s, &d, 0);
            assert!((0..3).all(|p| p == hero || d.cards[p] == before[p]));
            let taken: u64 = (0..3)
                .filter(|&p| p != hero)
                .map(|p| card_mask(d.cards[p].0) | card_mask(d.cards[p].1))
                .sum();
            let acts: Vec<usize> = (0..at.actions.len())
                .filter(|&a| at.freqs[a] >= PLAYED as f64)
                .collect();
            let close = |i: usize| match &at.evs {
                Some(evs) => {
                    let mut worth: Vec<f32> = acts.iter().filter_map(|&a| evs[i][a]).collect();
                    worth.sort_by(|a, b| b.total_cmp(a));
                    worth.len() > 1 && worth[0] - worth[1] <= 0.05 * at.pot as f32
                }
                None => {
                    acts.iter()
                        .filter(|&&a| at.sigma[a * nh + i] >= 0.2)
                        .count()
                        > 1
                }
            };
            let hands = &s.spot.hands[hero];
            let any = (0..nh).any(|i| hands[i].mask & taken == 0 && at.reach[i] > 0.0 && close(i));
            if any {
                let is = |h: &crate::game::HandInfo| (h.c1, h.c2) == d.cards[hero];
                assert!(close(hands.iter().position(is).unwrap()));
                *found += 1;
            } else {
                assert_eq!(d.cards[hero], before[hero]);
            }
        }
    }
    assert!(found[0] >= 30 && found[1] >= 10, "{found:?}");
}
