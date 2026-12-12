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

/// What each of the player's hands earns by taking action `a` at `path`: with
/// its best reply after it when the line is solved, else with its average
/// play (the number Browse shows).
fn action_evs(s: &Solver, path: &[PathStep], a: usize, solved: bool) -> Vec<Option<f32>> {
    let node = s.node_view(path).unwrap();
    let p = node.player.unwrap() as usize;
    if !solved {
        return node.players[p]
            .hands
            .iter()
            .map(|h| h.evs.as_ref().and_then(|e| e[a]))
            .collect();
    }
    let walk = s.walk_path(path).unwrap();
    let n = &s.spot.tree.nodes[walk.node_idx as usize];
    let child = s.spot.tree.children[n.children_start as usize + a];
    let cfv = s.traverse_br(child, p, &walk.reach[1 - p], walk.dealt);
    node.players[p]
        .hands
        .iter()
        .zip(cfv)
        .map(|(h, c)| (h.valid > 1e-9).then(|| c / h.valid + n.put[p] as f32))
        .collect()
}

/// Parts sum to the gain, and the gain is the gap between the two actions'
/// EVs: each with the hand's best reply after it where the line is solved.
fn check_adds_up(s: &Solver, path: &[PathStep]) -> solver::reasons::ReasonsView {
    let node = s.node_view(path).unwrap();
    let p = node.player.unwrap() as usize;
    let view = s.bet_reasons(path, None, None, &groups(s, 1 - p)).unwrap();
    assert_eq!(view.parts, PARTS.to_vec());
    assert_eq!(view.player as usize, p);
    assert_eq!(view.base_solved, view.base_share >= solver::reasons::PLAYED);
    assert_eq!(
        view.target_solved,
        view.target_share >= solver::reasons::PLAYED
    );
    let ev_base = action_evs(s, path, view.base, view.base_solved);
    let ev_target = action_evs(s, path, view.target, view.target_solved);
    let mut seen = 0;
    for (i, (h, n)) in view.hands.iter().zip(&node.players[p].hands).enumerate() {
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
        let gap = ev_target[i].unwrap() - ev_base[i].unwrap();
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
fn a_river_bet_into_a_player_still_to_act_can_be_a_block() {
    let s = solve("Ks8s4d2c", 60);
    // check, check on the turn; river 3h; OOP bets or checks, and after a
    // check IP may bet: a better hand that calls OOP's bet can cost it less
    // than the bet it would have had to call after checking
    let path = [act(0), act(0), PathStep::Card { card: "3h".into() }];
    let view = check_adds_up(&s, &path);
    assert!(view.river && view.player == 0);
    let name = |n: &str| PARTS.iter().position(|&p| p == n).unwrap();
    let total = |k: usize| -> f32 {
        view.hands
            .iter()
            .filter_map(|h| h.parts.map(|p| p[k] * h.reach))
            .sum()
    };
    // that gain has its own part, apart from the folds a bluff wins
    assert!(total(name("draw")) > 1e-3, "{}", total(name("draw")));
    assert!(total(name("bluff")) > 1e-3);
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

#[test]
fn a_hand_is_valued_by_its_best_reply_where_the_line_is_solved() {
    let s = solve("Ks8s4d2c", 60);
    // OOP checks, IP: check or bet, both played by the range
    let path = [act(0)];
    let view = check_adds_up(&s, &path);
    assert!(view.base_solved && view.target_solved);
    assert!(view.base_share > 0.05 && view.target_share > 0.05);
    assert!((view.base_share + view.target_share - 1.0).abs() < 1e-3);
    // the best reply after an action is never worth less than the solved
    // play after it, so no hand's EV of an action falls
    let node = s.node_view(&path).unwrap();
    for a in [view.base, view.target] {
        let best = action_evs(&s, &path, a, true);
        let solved = action_evs(&s, &path, a, false);
        for ((b, v), h) in best.iter().zip(&solved).zip(&node.players[1].hands) {
            if let (Some(b), Some(v)) = (b, v) {
                assert!(b + 1e-3 >= *v, "{}: {b} vs {v}", h.combo);
            }
        }
    }
}

#[test]
fn a_line_the_range_hardly_plays_keeps_its_average_play_and_says_so() {
    use solver::query::{HandEdit, LockMode};
    let mut s = solve("Ks8s4d2c", 60);
    let path = [act(0)];
    // every hand of IP bets 99% of the time: the check is hardly played
    let edits = s.spot.hands[1]
        .iter()
        .map(|h| HandEdit {
            combo: solver::combo_to_string(h.c1, h.c2),
            freqs: vec![0.01, 0.99],
        })
        .collect();
    s.lock_node(&path, LockMode::Hands { edits }, "range bet".into())
        .unwrap();
    s.ensure_symmetric();
    // check_adds_up compares the check side with Browse's own (average) EV
    let view = check_adds_up(&s, &path);
    assert!(!view.base_solved, "check share {}", view.base_share);
    assert!(view.target_solved);
    assert!((view.base_share - 0.01).abs() < 1e-3);
}

/// The same range bet, read the right way: on a private copy in which every
/// hand checks a tenth of the time, solved on, and shown with the solve's own
/// frequencies. The solve itself is left exactly as it was.
#[test]
fn a_private_copy_learns_the_hardly_played_line_and_leaves_the_solve_alone() {
    use solver::query::{HandEdit, LockMode};
    use solver::reasons::{PLAYED, TRY_SHARE};
    let mut s = solve("Ks8s4d2c", 60);
    let path = [act(0)];
    let edits = s.spot.hands[1]
        .iter()
        .map(|h| HandEdit {
            combo: solver::combo_to_string(h.c1, h.c2),
            freqs: vec![0.01, 0.99],
        })
        .collect();
    s.lock_node(&path, LockMode::Hands { edits }, "range bet".into())
        .unwrap();
    s.ensure_symmetric();
    let plan = s.reasons_plan(&path, None, None).unwrap();
    assert_eq!(plan.unsolved(), vec![plan.base]);
    // nothing before the decision is rare; after IP's check everything is
    assert_eq!(s.rare_step(&path).unwrap(), None);
    let after = [act(0), act(0)];
    let rare = s.rare_step(&after).unwrap().expect("IP's check is rare");
    assert_eq!(
        (rare.player, rare.street, rare.action.as_str()),
        (1, 1, "Check")
    );
    assert!((rare.share - 0.01).abs() < 1e-3 && rare.share < PLAYED);

    let before = s.node_view(&path).unwrap();
    let (iteration, locks) = (s.iteration, s.locks.len());
    let mut copy = s.fork().unwrap();
    copy.play_sometimes(&path, &plan.unsolved()).unwrap();
    for _ in 0..60 {
        copy.iterate();
    }
    copy.ensure_symmetric();
    // the solve is as it was
    assert_eq!((s.iteration, s.locks.len()), (iteration, locks));
    let now = s.node_view(&path).unwrap();
    for (a, b) in before.players[1].hands.iter().zip(&now.players[1].hands) {
        assert_eq!(a.strategy, b.strategy, "{}", a.combo);
        assert_eq!(a.evs, b.evs, "{}", a.combo);
    }
    // on the copy the check is played, so the split is the solved one
    let mut view = check_adds_up(&copy, &path);
    assert!(view.base_solved && view.target_solved && !view.aside);
    let played = TRY_SHARE + (1.0 - TRY_SHARE) * 0.01;
    assert!(
        (view.base_share - played).abs() < 1e-3,
        "{}",
        view.base_share
    );
    // the bet line is the same game on the copy: every hand still bets all
    // but its tenth, so it is shown with the solve's own frequencies
    view.show_as(&plan);
    assert!(view.aside);
    assert!((view.base_share - 0.01).abs() < 1e-3 && (view.target_share - 0.99).abs() < 1e-3);
    assert_eq!(view.iteration, s.iteration);
    for h in view.hands.iter().filter(|h| h.reach > 1e-6) {
        assert!(
            (h.freq - 0.99).abs() < 1e-4 && (h.base_freq - 0.01).abs() < 1e-4,
            "{}",
            h.combo
        );
    }
    // the play on the way to the decision is held as it was solved
    let root = copy.walk_path(&[]).unwrap().node_idx;
    assert!(copy.locks.contains_key(&root) && !s.locks.contains_key(&root));
    let (was, is) = (s.node_view(&[]).unwrap(), copy.node_view(&[]).unwrap());
    for (a, b) in was.players[0].hands.iter().zip(&is.players[0].hands) {
        let (Some(a), Some(b)) = (&a.strategy, &b.strategy) else {
            continue;
        };
        assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6));
    }
    // a second action can be asked for at once, and a wrong one is refused
    assert!(s.fork().unwrap().play_sometimes(&path, &[0, 1]).is_ok());
    assert!(s.fork().unwrap().play_sometimes(&path, &[2]).is_err());
    assert!(s.fork().unwrap().play_sometimes(&path, &[]).is_err());
}
