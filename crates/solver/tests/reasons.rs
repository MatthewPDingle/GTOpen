//! The "why does this hand bet" split: its parts must add back up to the
//! solved EV gap, whatever the board's suit symmetry, and name only the
//! reasons the spot can have.

use std::sync::Arc;

use solver::{
    query::PathStep,
    reasons::PARTS,
    tree::{parse_sizes, StreetSizing, TreeConfig},
    Solver, Spot, SpotConfig,
};

fn sizing(bet: &str, raise: &str) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    }
}

fn solve(board: &str, iters: usize) -> Solver {
    let spot = Spot::new(SpotConfig {
        board: board.to_string(),
        range_oop: "QQ-66,AQs-A9s,KQs,KJs,QJs,JTs,T9s,98s,AQo,KQo".to_string(),
        range_ip: "AA-TT,AKs-ATs,KQs,KJs,QJs,JTs,76s,AKo,AQo".to_string(),
        tree: TreeConfig {
            starting_pot: 20.0,
            effective_stack: 90.0,
            rake_pct: 0.05,
            rake_cap: 2.0,
            oop: [sizing("", ""), sizing("66", "60"), sizing("66", "60")],
            ip: [sizing("", ""), sizing("50", "60"), sizing("66", "60")],
            ..Default::default()
        },
    })
    .unwrap();
    let mut s = Solver::new(Arc::new(spot));
    for _ in 0..iters {
        s.iterate();
    }
    s.ensure_symmetric();
    s
}

fn act(index: usize) -> PathStep {
    PathStep::Action { index }
}

/// One group per opponent hand: its pocket-pair-or-not, enough to exercise `who`.
fn groups(s: &Solver, opponent: usize) -> Vec<u16> {
    s.spot.hands[opponent]
        .iter()
        .map(|h| u16::from(h.c1 / 4 == h.c2 / 4))
        .collect()
}

/// Parts sum to the gain, and the gain is the EV gap Browse shows.
fn check_adds_up(s: &Solver, path: &[PathStep]) -> solver::reasons::ReasonsView {
    let node = s.node_view(path).unwrap();
    let p = node.player.unwrap() as usize;
    let view = s.bet_reasons(path, None, None, &groups(s, 1 - p)).unwrap();
    assert_eq!(view.parts, PARTS.to_vec());
    assert_eq!(view.player as usize, p);
    let mut seen = 0;
    for (h, n) in view.hands.iter().zip(&node.players[p].hands) {
        assert_eq!(h.combo, n.combo);
        let (Some(gain), Some(parts)) = (h.gain, h.parts) else {
            continue;
        };
        seen += 1;
        let sum: f32 = parts.iter().sum();
        assert!(
            (sum - gain).abs() < 2e-3,
            "{}: parts {sum} vs gain {gain}",
            h.combo
        );
        let evs = n.evs.as_ref().unwrap();
        let gap = evs[view.target].unwrap() - evs[view.base].unwrap();
        assert!(
            (gap - gain).abs() < 5e-3,
            "{}: EV gap {gap} vs gain {gain}",
            h.combo
        );
        // every part is made of the groups listed for it
        for (k, who) in h.who.iter().enumerate() {
            let w: f32 = who.iter().map(|x| x.1).sum();
            assert!(
                (w - parts[k]).abs() < 2e-2,
                "{} {}: who {w} vs {}",
                h.combo,
                PARTS[k],
                parts[k]
            );
        }
        // gains are gains and costs are costs
        assert!(
            parts[..4].iter().all(|&x| x >= -1e-6),
            "{}: {parts:?}",
            h.combo
        );
        assert!(
            parts[4..].iter().all(|&x| x <= 1e-6),
            "{}: {parts:?}",
            h.combo
        );
    }
    assert!(seen > 20);
    view
}

#[test]
fn the_parts_add_up_to_the_ev_gap_on_a_board_with_no_symmetry() {
    let s = solve("Ks8s4d2c", 60);
    assert_eq!(s.spot.suit_perms.len(), 1);
    // OOP checks, IP decides: check or bet
    let view = check_adds_up(&s, &[act(0)]);
    assert!(view.actions[view.base].starts_with("Check"));
    assert!(view.actions[view.target].starts_with("Bet"));
    // one piece per opponent combo that gets here
    let reaching = s.walk_path(&[act(0)]).unwrap().reach[0]
        .iter()
        .filter(|&&r| r > 1e-9)
        .count();
    assert_eq!(view.pieces, reaching);
    // OOP's own first decision too
    check_adds_up(&s, &[]);
}

#[test]
fn a_board_with_a_suit_symmetry_gives_the_same_gains_in_fewer_pieces() {
    let mut s = solve("Ks8s4s2d", 60);
    assert!(
        s.spot.suit_perms.len() > 1,
        "hearts and clubs should be interchangeable"
    );
    let path = [act(0)];
    let fast = check_adds_up(&s, &path);
    // combo by combo, every chance branch walked on its own
    s.use_isomorphism = false;
    let slow = s.bet_reasons(&path, None, None, &groups(&s, 0)).unwrap();
    assert!(
        fast.pieces < slow.pieces,
        "{} vs {}",
        fast.pieces,
        slow.pieces
    );
    for (a, b) in fast.hands.iter().zip(&slow.hands) {
        match (a.gain, b.gain) {
            (Some(x), Some(y)) => assert!((x - y).abs() < 2e-3, "{}: {x} vs {y}", a.combo),
            (None, None) => {}
            _ => panic!("{}: one run has a gain, the other none", a.combo),
        }
    }
    // the split is the same story either way: the totals per part stay close
    for k in 0..PARTS.len() {
        let tot = |v: &solver::reasons::ReasonsView| -> f32 {
            v.hands
                .iter()
                .filter_map(|h| h.parts.map(|p| p[k] * h.reach))
                .sum()
        };
        let (x, y) = (tot(&fast), tot(&slow));
        assert!(
            (x - y).abs() < 0.05 * (1.0 + y.abs()),
            "{}: {x} vs {y}",
            PARTS[k]
        );
    }
}

#[test]
fn a_river_bet_that_closes_the_action_is_only_value_and_bluff() {
    let s = solve("Ks8s4d2c", 60);
    // check, check on the turn; river 3h; OOP checks; IP bets or checks back
    let path = [act(0), act(0), PathStep::Card { card: "3h".into() }, act(0)];
    let view = check_adds_up(&s, &path);
    let total = |k: usize| -> f32 {
        view.hands
            .iter()
            .filter_map(|h| h.parts.map(|p| p[k].abs() * h.reach))
            .sum()
    };
    let name = |n: &str| PARTS.iter().position(|&p| p == n).unwrap();
    // checking back goes to showdown: a fold wins nothing a showdown would
    // not, and no card is left to draw to
    for part in ["denial", "draw", "lost", "bloat"] {
        assert!(total(name(part)) < 1e-3, "{part} {}", total(name(part)));
    }
    assert!(view.river);
    assert!(total(name("value")) > 0.1);
    assert!(total(name("bluff")) > 0.1);
}

#[test]
fn it_says_plainly_what_it_cannot_explain() {
    let s = solve("Ks8s4d2c", 5);
    let root_groups = groups(&s, 1);
    // facing an all-in there is only fold or call: find one by walking raises
    let mut path = vec![act(0), act(1)];
    loop {
        let node = s.node_view(&path).unwrap();
        if node
            .actions
            .iter()
            .all(|a| a.kind == "fold" || a.kind == "call")
        {
            break;
        }
        let raise = node
            .actions
            .iter()
            .rposition(|a| a.kind == "raise")
            .unwrap();
        path.push(act(raise));
    }
    let p = s.node_view(&path).unwrap().player.unwrap() as usize;
    let err = s
        .bet_reasons(&path, None, None, &groups(&s, 1 - p))
        .unwrap_err();
    assert!(err.contains("no bet or raise"), "{err}");
    // the action to explain must be aggressive, the one to compare with passive
    assert!(s.bet_reasons(&[], None, Some(0), &root_groups).is_err());
    assert!(s.bet_reasons(&[], Some(1), None, &root_groups).is_err());
    // one group per opponent hand
    let err = s
        .bet_reasons(&[], None, None, &root_groups[1..])
        .unwrap_err();
    assert!(err.contains("one group per opponent hand"), "{err}");
    // a chance node has no decision
    assert!(s
        .bet_reasons(&[act(0), act(0)], None, None, &root_groups)
        .is_err());
}

#[test]
fn a_raise_is_explained_against_the_call() {
    let s = solve("Ks8s4d2c", 60);
    // OOP checks, IP bets, OOP: fold, call or raise
    let path = [act(0), act(1)];
    let view = check_adds_up(&s, &path);
    assert!(view.actions[view.base].starts_with("Call"));
    assert!(
        view.actions[view.target].starts_with("Raise")
            || view.actions[view.target].starts_with("All-in")
    );
}

#[test]
fn a_summary_by_kind_of_hand_keeps_the_sums() {
    use solver::reasons::{story_group, why_summary, STORY};
    let s = solve("Ks8s4d2c", 60);
    let p = s.node_view(&[]).unwrap().player.unwrap() as usize;
    let view = s
        .bet_reasons(&[], None, None, &s.story_groups(1 - p))
        .unwrap();
    let own = s.story_groups(p);
    let sum = why_summary(&view, &own);
    assert_eq!((sum.target, sum.base), (view.target, view.base));
    // every hand with something to say is in exactly one group
    let reach: f64 = view
        .hands
        .iter()
        .filter(|h| h.parts.is_some() && h.reach > 1e-9)
        .map(|h| h.reach as f64)
        .sum();
    let grouped: f64 = sum.groups.iter().map(|g| g.reach as f64).sum();
    assert!((reach - grouped).abs() < 1e-2, "{reach} vs {grouped}");
    // a group's parts are the reach-weighted sums of its hands' parts
    for g in &sum.groups {
        for n in 0..PARTS.len() {
            let (mut all, mut bet) = (0f64, 0f64);
            for (i, h) in view.hands.iter().enumerate() {
                let Some(parts) = h.parts else { continue };
                if own[i] as u8 != g.g || h.reach <= 1e-9 {
                    continue;
                }
                all += h.reach as f64 * parts[n] as f64;
                bet += h.reach as f64 * h.freq as f64 * parts[n] as f64;
            }
            assert!(
                (g.all[n] as f64 - all).abs() < 2e-3,
                "{} all",
                STORY[g.g as usize]
            );
            assert!(
                (g.bet[n] as f64 - bet).abs() < 2e-3,
                "{} bet",
                STORY[g.g as usize]
            );
            // what the other player's kinds bring adds up to the part
            let from: f64 = g.who[n].iter().map(|&(_, x)| x as f64).sum();
            assert!(
                (from - bet).abs() < 0.05 * bet.abs().max(1.0),
                "{} part {n}: {from} vs {bet}",
                STORY[g.g as usize]
            );
        }
    }
    // the groups are the page's: a made hand, or a draw for a hand with nothing else
    let name = |made: &str, draw: &str| {
        let m = solver::report::MADE
            .iter()
            .position(|x| *x == made)
            .unwrap() as u8;
        let d = solver::report::DRAW
            .iter()
            .position(|x| *x == draw)
            .unwrap() as u8;
        STORY[story_group(m, d) as usize]
    };
    assert_eq!(name("top_pair", "nut_fd"), "top_pair");
    assert_eq!(name("ace_high", "nut_fd"), "fd");
    assert_eq!(name("no_made", "combo"), "combo");
    assert_eq!(name("king_high", "bdfd2"), "king_high");
    assert_eq!(name("no_made", "no_draw"), "no_made");
}
