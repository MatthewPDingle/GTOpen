//! The "why does this hand bet" split: its parts must add back up to the
//! solved EV gap, whatever the board's suit symmetry, and name only the
//! reasons the spot can have.

use std::{collections::BTreeMap, sync::Arc};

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
    solve_sized(board, iters, "50")
}

/// `ip_turn_bets`: the turn bet sizes of the player in position.
fn solve_sized(board: &str, iters: usize, ip_turn_bets: &str) -> Solver {
    solve_config(config_sized(board, ip_turn_bets), iters)
}

fn config_sized(board: &str, ip_turn_bets: &str) -> SpotConfig {
    SpotConfig {
        board: board.to_string(),
        range_oop: "QQ-66,AQs-A9s,KQs,KJs,QJs,JTs,T9s,98s,AQo,KQo".to_string(),
        range_ip: "AA-TT,AKs-ATs,KQs,KJs,QJs,JTs,76s,AKo,AQo".to_string(),
        tree: TreeConfig {
            starting_pot: 20.0,
            effective_stack: 90.0,
            rake_pct: 0.05,
            rake_cap: 2.0,
            oop: [sizing("", ""), sizing("66", "60"), sizing("66", "60")],
            ip: [
                sizing("", ""),
                sizing(ip_turn_bets, "60"),
                sizing("66", "60"),
            ],
            ..Default::default()
        },
    }
}

fn solve_config(config: SpotConfig, iters: usize) -> Solver {
    let mut s = Solver::new(Arc::new(Spot::new(config).unwrap()));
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
    check_two_add_up(s, path, None, None)
}

/// The same for any two actions of the decision.
fn check_two_add_up(
    s: &Solver,
    path: &[PathStep],
    base: Option<usize>,
    target: Option<usize>,
) -> solver::reasons::ReasonsView {
    let node = s.node_view(path).unwrap();
    let p = node.player.unwrap() as usize;
    let view = s
        .bet_reasons(path, base, target, &groups(s, 1 - p))
        .unwrap();
    assert_eq!(view.parts, PARTS.to_vec());
    assert_eq!(view.player as usize, p);
    // a fold has no line after it, so it always counts as solved
    let folds = node.actions[view.base].kind == "fold";
    assert_eq!(
        view.base_solved,
        folds || view.base_share >= solver::reasons::PLAYED
    );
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
        // gains are gains and costs are costs (the ninth part, a call's
        // split pot, is a gain)
        assert!(
            parts[..4].iter().chain(&parts[8..]).all(|&x| x >= -1e-6),
            "{}: {parts:?}",
            h.combo
        );
        assert!(
            parts[4..8].iter().all(|&x| x <= 1e-6),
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

/// The seven-deuce prize goes with the two hands, and the split counts it
/// for each of them: betting against checking, and calling against folding,
/// where a fold to a 7-2 pays as well.
#[test]
fn the_parts_add_up_with_a_seven_deuce_prize() {
    let mut c = config_sized("Ks9d4c2h", "50");
    c.range_oop += ",72o,72s,77";
    c.range_ip += ",72o,A2s";
    c.tree.seven_deuce = Some(solver::seven_deuce::SevenDeucePrize {
        gain: 25.0,
        pay: 5.0,
        suited: true,
    });
    let s = solve_config(c, 200);
    check_adds_up(&s, &[]);
    check_the_ends(&s, &[], None, None);
    check_against_the_plain_way(&s, &[]);
    let bet = s.node_view(&[]).unwrap().actions.len() - 1;
    check_two_add_up(&s, &[act(bet)], Some(0), Some(1));
    check_adds_up(&s, &[act(0)]);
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
    for part in ["denial", "draw", "lost", "later", "block"] {
        assert!(total(name(part)) < 1e-3, "{part} {}", total(name(part)));
    }
    // a bigger pot costs only against the same hand: the split pot pays
    // more rake than the one checked back
    for h in &view.hands {
        for &(g, x) in &h.who[name("bloat")] {
            assert_eq!(g, solver::reasons::SAME_HAND, "{} bloat {x}", h.combo);
        }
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
    // that gain has its own part, apart from the folds a bluff wins, and
    // nothing is left to draw to
    assert!(total(name("block")) > 1e-3, "{}", total(name("block")));
    assert!(total(name("bluff")) > 1e-3);
    assert!(total(name("draw")) < 1e-3, "{}", total(name("draw")));
}

/// A hand that bets the river, is raised by a better hand and folds has
/// folded nobody out. It can still gain on the check (its bet cost less than
/// the bet it would have called after checking), and that is a block's
/// cheaper price, not a bluff. The user, 2026-12-21, of top pair that bet half
/// pot and read "Bluff: folds out straights, sets and better top pair": "I
/// don't believe for a second".
#[test]
fn folding_to_a_better_hands_river_raise_is_a_block_and_no_bluff() {
    // one raise a street: a raise cannot be raised back, so a bluff here
    // only ever wins when the other hand FOLDS to the bet
    let spot = Spot::new(SpotConfig {
        board: "Ks8s4d2c".to_string(),
        range_oop: "QQ-66,AQs-A9s,KQs,KJs,QJs,JTs,T9s,98s,AQo,KQo".to_string(),
        range_ip: "AA-TT,AKs-ATs,KQs,KJs,QJs,JTs,76s,AKo,AQo".to_string(),
        tree: TreeConfig {
            starting_pot: 20.0,
            effective_stack: 90.0,
            oop: [sizing("", ""), sizing("66", "60"), sizing("33", "60")],
            ip: [sizing("", ""), sizing("50", "60"), sizing("75", "60")],
            max_raises: 1,
            ..Default::default()
        },
    })
    .unwrap();
    let mut s = Solver::new(Arc::new(spot));
    for _ in 0..80 {
        s.iterate();
    }
    s.ensure_symmetric();
    // check, check on the turn; river 3h; OOP bets a third or checks
    let path = [act(0), act(0), PathStep::Card { card: "3h".into() }];
    let mut bet = path.to_vec();
    bet.push(act(1));
    let reply = s.node_view(&bet).unwrap();
    assert_eq!(reply.player, Some(1));
    let fold = reply.actions.iter().position(|a| a.kind == "fold").unwrap();
    let raise = reply
        .actions
        .iter()
        .position(|a| a.kind == "raise")
        .unwrap();
    // two kinds of hand for `who`: 1 hardly ever folds to the bet (what
    // is left of the first rounds, in a short solve), 0 folds more
    let never: Vec<u16> = reply.players[1]
        .hands
        .iter()
        .map(|h| u16::from(h.strategy.as_ref().is_some_and(|st| st[fold] < 2e-3)))
        .collect();
    // some of them raise, or there is nothing to tell apart
    assert!(reply.players[1].hands.iter().zip(&never).any(|(h, &n)| {
        n == 1 && h.reach > 0.01 && h.strategy.as_ref().is_some_and(|st| st[raise] > 0.5)
    }));
    let view = s.bet_reasons(&path, None, Some(1), &never).unwrap();
    assert!(view.river && view.player == 0);
    let name = |n: &str| PARTS.iter().position(|&p| p == n).unwrap();
    let from_never = |h: &solver::reasons::ReasonsHand, part: usize| -> f32 {
        h.who[part]
            .iter()
            .filter(|&&(g, _)| g == 1)
            .map(|&(_, x)| x)
            .sum()
    };
    let mut blocks = 0.0;
    for h in &view.hands {
        // a hand that hardly ever folds was not folded out (counted as
        // folds, the raises of these hands came to 0.7 bb for T9s)
        let bluff = from_never(h, name("bluff"));
        assert!(
            bluff < 0.01,
            "{}: bluff {bluff} from hands that hardly ever fold",
            h.combo
        );
        blocks += from_never(h, name("block")) * h.reach;
    }
    // what the bet saves against them is there, under its own name
    assert!(blocks > 0.01, "{blocks}");
    check_against_the_plain_way(&s, &path);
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
    // the action to explain must be the louder of the two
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
fn a_call_is_explained_against_the_fold() {
    let s = solve("Ks8s4d2c", 60);
    // OOP checks, IP bets, OOP: fold, call or raise
    let path = [act(0), act(1)];
    let node = s.node_view(&path).unwrap();
    assert_eq!(node.actions[0].kind, "fold");
    assert_eq!(node.actions[1].kind, "call");
    let view = check_two_add_up(&s, &path, Some(0), Some(1));
    // the call ends the betting: no reply to split by, only what the other
    // player holds, in six of the parts
    assert!(view.closes && view.replies.is_empty());
    let name = |n: &str| PARTS.iter().position(|&x| x == n).unwrap();
    let allowed = [
        name("value"),
        name("draw"),
        name("pays"),
        name("bloat"),
        name("split"),
        name("later"),
    ];
    let mut sums = [0f64; PARTS.len()];
    for h in &view.hands {
        let Some(parts) = h.parts else { continue };
        for (k, x) in parts.iter().enumerate() {
            assert!(
                allowed.contains(&k) || x.abs() < 1e-6,
                "{} {}: {x}",
                h.combo,
                PARTS[k]
            );
            sums[k] += x.abs() as f64;
        }
    }
    // a range that calls beats some hands that bet and loses to others
    assert!(sums[name("value")] > 1.0 && sums[name("pays")] > 1.0);
    // a raise against the fold is split by the replies, as any raise is
    let raise = node.actions.iter().position(|a| a.kind == "raise").unwrap();
    let view = check_two_add_up(&s, &path, Some(0), Some(raise));
    assert!(!view.closes && !view.replies.is_empty());
    // the same numbers the plain way
    assert!(check_two_against_the_plain_way(&s, &path, Some(0), Some(1)) > 20);
    assert!(check_two_against_the_plain_way(&s, &path, Some(0), Some(raise)) > 20);
}

/// The same hand in other suits is neither a better nor a weaker hand of its
/// kind: AK is not "behind better ace high" against another AK. Such hands
/// are their own group in `who`, and a call's gain against them is the split
/// pot, not "catches up".
#[test]
fn the_same_hand_is_neither_ahead_nor_behind() {
    use solver::reasons::SAME_HAND;
    // a turn with at most two cards of a suit: no offsuit hand or pair can
    // make a flush, so the same ranks always tie
    let s = solve("Ks8s4d2c", 60);
    let path = [act(0), act(1)];
    let node = s.node_view(&path).unwrap();
    let p = node.player.unwrap() as usize;
    let name = |n: &str| PARTS.iter().position(|&x| x == n).unwrap();
    // every hand of the other player under its two ranks, suited hands
    // apart (they can hold a flush draw the offsuit ones cannot)
    let class = |c1: u8, c2: u8| {
        let (hi, lo) = (c1.max(c2) / 4, c1.min(c2) / 4);
        if c1 % 4 == c2 % 4 {
            lo as u16 * 13 + hi as u16
        } else {
            hi as u16 * 13 + lo as u16
        }
    };
    let groups: Vec<u16> = s.spot.hands[1 - p]
        .iter()
        .map(|h| class(h.c1, h.c2))
        .collect();
    let raise = node.actions.iter().position(|a| a.kind == "raise").unwrap();
    let (mut chopped, mut named) = (0, 0);
    for (target, closes) in [(1, true), (raise, false)] {
        let view = s
            .bet_reasons(
                &path,
                Some(if closes { 0 } else { 1 }),
                Some(target),
                &groups,
            )
            .unwrap();
        assert_eq!(view.closes, closes);
        for h in &view.hands {
            let Some(parts) = h.parts else { continue };
            // a call's split pot, or the pot a bet takes, is all the same hand's
            let split: f32 = h.who[name("split")]
                .iter()
                .inspect(|e| assert_eq!(e.0, SAME_HAND, "{}", h.combo))
                .map(|e| e.1)
                .sum();
            assert!((split - parts[name("split")]).abs() < 2e-2, "{}", h.combo);
            chopped += usize::from(parts[name("split")] > 0.01);
            for (k, who) in h.who.iter().enumerate() {
                for &(g, x) in who {
                    if g == SAME_HAND {
                        named += 1;
                        // never a hand it catches up with or is ahead of,
                        // and never a better hand that called a bet
                        let wrong = if closes {
                            ["value", "draw", "bloat"]
                        } else {
                            ["pays", "bluff", "value"]
                        };
                        assert!(!wrong.contains(&PARTS[k]), "{} {}: {x}", h.combo, PARTS[k]);
                    } else if h.c1 % 4 != h.c2 % 4 {
                        // an offsuit hand or a pair never meets its own two
                        // ranks as another kind of hand
                        assert_ne!(g, class(h.c1, h.c2), "{} {}: {x}", h.combo, PARTS[k]);
                    }
                }
            }
        }
    }
    assert!(chopped > 5 && named > 20, "{chopped} {named}");
}

/// A report saved before a call's split pot was a part keeps eight sums per
/// kind of hand: it still loads, with nothing in the ninth.
#[test]
fn a_summary_saved_with_eight_parts_still_loads() {
    let saved = r#"{"target":1,"base":0,"pieces":40,"groups":[{"g":18,"reach":2.5,"betting":1.0,
        "all":[1,2,3,4,-5,-6,-7,-8],"bet":[0.5,1,1.5,2,-2.5,-3,-3.5,-4],"who":[[[9,0.5]],[],[],[],[],[],[],[]]}]}"#;
    let sum: solver::reasons::WhySummary = serde_json::from_str(saved).unwrap();
    let g = &sum.groups[0];
    assert_eq!(g.all.len(), PARTS.len());
    assert_eq!(g.all[..8], [1.0, 2.0, 3.0, 4.0, -5.0, -6.0, -7.0, -8.0]);
    assert!(g.how.is_empty());
    assert_eq!((g.all[8], g.bet[8], g.bet[7]), (0.0, 0.0, -4.0));
    // and what is saved now loads as it was
    let again: solver::reasons::WhySummary =
        serde_json::from_str(&serde_json::to_string(&sum).unwrap()).unwrap();
    assert_eq!(again.groups[0].bet, g.bet);
}

#[test]
fn a_fold_is_never_the_unsolved_line() {
    let mut s = solve("Ks8s4d2c", 60);
    let path = [act(0), act(1)];
    let node = s.node_view(&path).unwrap();
    let na = node.actions.len();
    // the range never folds here
    let edits = s.spot.hands[0]
        .iter()
        .map(|h| {
            let mut freqs = vec![0.0; na];
            freqs[1] = 1.0;
            solver::query::HandEdit {
                combo: solver::combo_to_string(h.c1, h.c2),
                freqs,
            }
        })
        .collect();
    s.lock_node(
        &path,
        solver::query::LockMode::Hands { edits },
        "never folds".into(),
    )
    .unwrap();
    s.ensure_symmetric();
    let plan = s.reasons_plan(&path, Some(0), Some(1)).unwrap();
    assert!(plan.base_share < solver::reasons::PLAYED);
    assert!(plan.base_solved && plan.unsolved().is_empty());
    check_two_add_up(&s, &path, Some(0), Some(1));
}

#[test]
fn a_bigger_bet_is_explained_against_a_smaller_one() {
    let s = solve_sized("Ks8s4d2c", 60, "33,100");
    // OOP checks, IP: check, bet small or bet big
    let path = [act(0)];
    let node = s.node_view(&path).unwrap();
    assert_eq!(node.actions[1].kind, "bet");
    assert_eq!(node.actions[2].kind, "bet");
    let view = check_two_add_up(&s, &path, Some(1), Some(2));
    assert!(!view.closes);
    assert!(check_two_against_the_plain_way(&s, &path, Some(1), Some(2)) > 20);
    // the quieter action cannot be the one explained
    for (base, target) in [(2, 1), (1, 0), (1, 1)] {
        let err = s
            .reasons_plan(&path, Some(base), Some(target))
            .err()
            .unwrap();
        assert!(err.contains("louder"), "{err}");
    }
    let facing = [act(0), act(1)];
    let err = s.reasons_plan(&facing, Some(1), Some(0)).err().unwrap();
    assert!(err.contains("louder"), "{err}");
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

/// A spot with betting on every street of the board it is given, small
/// enough to solve from the flop in a test.
fn solve_all_streets(board: &str, iters: usize) -> Solver {
    let spot = Spot::new(SpotConfig {
        board: board.to_string(),
        range_oop: "QQ-99,AQs,ATs,KQs,JTs,98s,AQo".to_string(),
        range_ip: "AA-JJ,AKs,AJs,KQs,QJs,76s,AKo".to_string(),
        tree: TreeConfig {
            starting_pot: 20.0,
            effective_stack: 90.0,
            rake_pct: 0.05,
            rake_cap: 2.0,
            oop: [sizing("", "60"), sizing("66", ""), sizing("66", "")],
            ip: [sizing("50", ""), sizing("66", ""), sizing("66", "")],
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

/// The opponent's hands that get to `path`, each with its suit twins: the
/// pieces the split is made of.
fn pieces(s: &Solver, o: usize, reach_o: &[f32], dealt: solver::game::Dealt) -> Vec<Vec<usize>> {
    let perms = if s.use_isomorphism {
        s.spot.perms_fixing(&dealt)
    } else {
        vec![0]
    };
    let mut seen = vec![false; reach_o.len()];
    let mut out = Vec::new();
    for j in 0..reach_o.len() {
        if seen[j] || reach_o[j] <= 1e-9 {
            continue;
        }
        let mut members = Vec::new();
        for &k in &perms {
            let m = s.spot.hand_perm[o][k][j] as usize;
            if !seen[m] {
                seen[m] = true;
                members.push(m);
            }
        }
        out.push(members);
    }
    out
}

/// A unit of the split: a reply, who is ahead on the board as it lies (1 the
/// hand, -1 the holding, 0 neither) and the holding's group.
type Unit = (usize, i32, u16);

/// The split worked out the plain way, straight from its definition: one EV
/// traversal per piece of the other player's range, for all of the player's
/// hands at once. Per hand: the gain, and what every unit brings. `view`
/// only says which two actions are compared and whether their lines count as
/// solved.
fn split_piece_by_piece(
    s: &Solver,
    path: &[PathStep],
    view: &solver::reasons::ReasonsView,
    groups: &[u16],
) -> Vec<Option<(f64, BTreeMap<Unit, f64>)>> {
    use solver::tree::Action;
    let spot = &*s.spot;
    let walk = s.walk_path(path).unwrap();
    let node = &spot.tree.nodes[walk.node_idx as usize];
    let (p, o) = (node.player as usize, 1 - node.player as usize);
    let (nh, nh_o) = (spot.hands[p].len(), spot.hands[o].len());
    let child = |a: usize| spot.tree.children[node.children_start as usize + a];
    let (base_child, target_child) = (child(view.base), child(view.target));
    let tnode = &spot.tree.nodes[target_child as usize];
    // a call that ends the betting: one stand-in reply every hand takes
    let (replies, reply_children, sigma_o): (Vec<Action>, Vec<u32>, Vec<f32>) = if view.closes {
        (vec![Action::Check], vec![target_child], vec![1.0; nh_o])
    } else {
        let nr = tnode.num_children as usize;
        (
            spot.tree.actions[tnode.actions_start as usize..tnode.actions_start as usize + nr]
                .to_vec(),
            (0..nr)
                .map(|k| spot.tree.children[tnode.children_start as usize + k])
                .collect(),
            s.average_strategy(target_child, tnode),
        )
    };
    let nr = replies.len();
    let reach_o = &walk.reach[o];
    let mut roots = Vec::new();
    let folds = spot.tree.actions[node.actions_start as usize + view.base] == Action::Fold;
    if view.base_solved && !folds {
        roots.push(base_child);
    }
    if view.target_solved {
        roots.push(target_child);
    }
    let reaches: Vec<&[f32]> = roots.iter().map(|_| &reach_o[..]).collect();
    let policy = s.best_reply_policy(&roots, p, &reaches, walk.dealt);
    // how strong a hand is on the board as it lies at the decision
    let mut board = spot.board.clone();
    board.extend(&walk.dealt.cards[..walk.dealt.len as usize]);
    let strong = |h: &solver::game::HandInfo| {
        let clear = !board.contains(&h.c1) && !board.contains(&h.c2);
        clear.then(|| solver::evaluator::evaluate7(&[&board[..], &[h.c1, h.c2]].concat()))
    };
    let mut units = vec![BTreeMap::<Unit, f64>::new(); nh];
    let mut gain = vec![0f64; nh];
    for members in pieces(s, o, reach_o, walk.dealt) {
        let mut r = vec![0f32; nh_o];
        for &j in &members {
            r[j] = reach_o[j];
        }
        let eq = s.equity(p, &r, walk.dealt);
        let base = s.traverse_reply(base_child, p, &r, walk.dealt, &policy);
        let j0 = members[0];
        for k in 0..nr {
            let mut rk = vec![0f32; nh_o];
            for &j in &members {
                rk[j] = reach_o[j] * sigma_o[k * nh_o + j];
            }
            let after = s.traverse_reply(reply_children[k], p, &rk, walk.dealt, &policy);
            for i in 0..nh {
                if eq[i].is_nan() {
                    continue;
                }
                let g = after[i] as f64 - sigma_o[k * nh_o + j0] as f64 * base[i] as f64;
                gain[i] += g;
                let side = strong(&spot.hands[p][i]).cmp(&strong(&spot.hands[o][j0])) as i32;
                let group = if side == 0 {
                    solver::reasons::SAME_HAND
                } else {
                    groups[j0]
                };
                *units[i].entry((k, side, group)).or_default() += g;
            }
        }
    }
    let hands = &s.node_view(path).unwrap().players[p].hands;
    units
        .into_iter()
        .enumerate()
        .map(|(i, mut units)| {
            let v = hands[i].valid as f64;
            units.values_mut().for_each(|x| *x /= v);
            (v > 1e-9 && strong(&spot.hands[p][i]).is_some()).then(|| (gain[i] / v, units))
        })
        .collect()
}

/// `bet_reasons` gives what the plain way gives: every gain, and every unit
/// whole in the one part its reply, its side and its sign allow, so every
/// part and every "who" of every hand. Returns how many hands were compared.
fn check_against_the_plain_way(s: &Solver, path: &[PathStep]) -> usize {
    check_two_against_the_plain_way(s, path, None, None)
}

/// The same for any two actions of the decision.
fn check_two_against_the_plain_way(
    s: &Solver,
    path: &[PathStep],
    base: Option<usize>,
    target: Option<usize>,
) -> usize {
    let p = s.node_view(path).unwrap().player.unwrap() as usize;
    let groups = s.story_groups(1 - p);
    let view = s.bet_reasons(path, base, target, &groups).unwrap();
    let plan = s.reasons_plan(path, base, target).unwrap();
    let kinds = plan.reply_kinds();
    let plain = split_piece_by_piece(s, path, &view, &groups);
    let mut seen = 0;
    for (i, (h, plain)) in view.hands.iter().zip(&plain).enumerate() {
        let (Some(gain), Some(parts), Some((plain_gain, plain_units))) = (h.gain, h.parts, plain)
        else {
            assert!(h.gain.is_none() && plain.is_none(), "{}", h.combo);
            continue;
        };
        seen += 1;
        assert!(
            (gain as f64 - plain_gain).abs() < 1e-3,
            "{}: gain {gain} vs {plain_gain}",
            h.combo
        );
        // the part each unit went to, and what it brought, from the holdings
        let (_, against) = s.reasons_one(&plan, i, &groups).unwrap();
        let mut units: BTreeMap<Unit, (u8, f64)> = BTreeMap::new();
        for a in &against {
            let (side, group) = match (a.level, a.ahead) {
                (true, _) => (0, solver::reasons::SAME_HAND),
                (_, true) => (1, groups[a.hand as usize]),
                _ => (-1, groups[a.hand as usize]),
            };
            for r in &a.replies {
                let u = units
                    .entry((r.reply as usize, side, group))
                    .or_insert((r.part, 0.0));
                assert_eq!(u.0, r.part, "{}: a unit in two parts", h.combo);
                u.1 += r.amount as f64;
            }
        }
        let mut sums = vec![BTreeMap::<u16, f64>::new(); PARTS.len()];
        let mut raises = vec![0.0; PARTS.len()];
        for (&(k, side, group), &x) in plain_units {
            let (part, brings) = units.get(&(k, side, group)).copied().unwrap_or((0, 0.0));
            assert!(
                (brings - x).abs() < 1e-3,
                "{}: {} of {side} {group}: {brings} vs {x}",
                h.combo,
                kinds[k]
            );
            if x.abs() < 1e-3 {
                continue;
            }
            let named = PARTS[part as usize];
            let may: &[&str] = match (kinds[k], x > 0.0, side) {
                ("fold", true, 1) => &["denial"],
                ("fold", true, 0) => &["split"],
                ("fold", true, _) => &["bluff"],
                ("fold", false, _) => &["lost"],
                (_, true, 1) => &["value"],
                (_, true, 0) if view.closes => &["split", "later"],
                (_, true, _) if view.closes => &["draw", "later"],
                (_, true, _) => &["draw", "later", "block"],
                ("raise", false, _) => &["raised"],
                (_, false, 0) if view.closes => &["pays"],
                (_, false, -1) => &["pays"],
                (_, false, _) => &["bloat"],
            };
            assert!(may.contains(&named), "{}: {named} {x}", h.combo);
            *sums[part as usize].entry(group).or_default() += x;
            if kinds[k] == "raise" {
                raises[part as usize] += x;
            }
        }
        for k in 0..PARTS.len() {
            let sum: f64 = sums[k].values().sum();
            assert!(
                (parts[k] as f64 - sum).abs() < 1e-2,
                "{} {}: {} vs {sum}",
                h.combo,
                PARTS[k],
                parts[k],
            );
            let ends: f64 = h.how[k].iter().take(5).map(|&x| x as f64).sum();
            let raised = h.how[k].get(5).map_or(0.0, |&x| x as f64);
            assert!(
                (raised - raises[k]).abs() < 1e-2,
                "{} {}: raises bring {raised} vs {}",
                h.combo,
                PARTS[k],
                raises[k],
            );
            assert!(
                (parts[k] as f64 - ends).abs() < 1e-3,
                "{} {}: {} by ending {ends}",
                h.combo,
                PARTS[k],
                parts[k],
            );
            for (g, &x) in &sums[k] {
                let listed = h.who[k].iter().find(|e| e.0 == *g).map_or(0.0, |e| e.1);
                assert!(
                    (listed as f64 - x).abs() < 5e-3,
                    "{} {} group {g}: {listed} vs {x}",
                    h.combo,
                    PARTS[k]
                );
            }
        }
    }
    seen
}

#[test]
fn the_split_is_the_one_made_piece_by_piece() {
    // a turn with no suit symmetry: after a check, at the root, facing a bet
    let s = solve("Ks8s4d2c", 60);
    assert!(check_against_the_plain_way(&s, &[act(0)]) > 20);
    assert!(check_against_the_plain_way(&s, &[]) > 20);
    assert!(check_against_the_plain_way(&s, &[act(0), act(1)]) > 20);
    // a river
    let river = [act(0), act(0), PathStep::Card { card: "3h".into() }];
    assert!(check_against_the_plain_way(&s, &river) > 20);
    // two suits that can be swapped
    let mut s = solve("Ks8s4s2d", 60);
    assert!(s.spot.suit_perms.len() > 1);
    assert!(check_against_the_plain_way(&s, &[act(0)]) > 20);
    // and every card branch walked on its own
    s.use_isomorphism = false;
    assert!(check_against_the_plain_way(&s, &[act(0)]) > 20);
    // a line the range hardly plays: no best reply there, average play
    let mut s = solve("Ks8s4d2c", 60);
    let edits = s.spot.hands[1]
        .iter()
        .map(|h| solver::query::HandEdit {
            combo: solver::combo_to_string(h.c1, h.c2),
            freqs: vec![0.01, 0.99],
        })
        .collect();
    s.lock_node(
        &[act(0)],
        solver::query::LockMode::Hands { edits },
        "range bet".into(),
    )
    .unwrap();
    s.ensure_symmetric();
    assert!(check_against_the_plain_way(&s, &[act(0)]) > 20);
}

#[test]
fn the_split_from_the_flop_is_the_one_made_piece_by_piece() {
    // three suits that can be swapped, then two, then none as cards come
    let s = solve_all_streets("Ks8s4s", 40);
    assert!(s.spot.suit_perms.len() > 2, "{}", s.spot.suit_perms.len());
    assert!(check_against_the_plain_way(&s, &[act(0)]) > 20);
    // on a turn that leaves two suits alike, and on its river
    let turn = [act(0), act(0), PathStep::Card { card: "2d".into() }];
    assert!(check_against_the_plain_way(&s, &turn) > 20);
    // a flop with no symmetry at all
    let s = solve_all_streets("Ks8h4d", 40);
    assert!(check_against_the_plain_way(&s, &[act(0)]) > 20);
}

/// `traverse_reply_against` is `traverse_reply` turned round: a hand's row,
/// summed over a piece, is what the hand earns against that piece.
#[test]
fn one_walk_for_a_few_hands_is_the_walk_per_piece_turned_round() {
    use solver::best_response::ReplyPolicy;
    for board in ["Ks8s4s", "Ks8s4d"] {
        let s = solve_all_streets(board, 30);
        let spot = &*s.spot;
        let walk = s.walk_path(&[act(0)]).unwrap();
        let node = &spot.tree.nodes[walk.node_idx as usize];
        let (p, o) = (node.player as usize, 1 - node.player as usize);
        let nh_o = spot.hands[o].len();
        let reach_o = &walk.reach[o];
        let hands: Vec<u32> = (0..spot.hands[p].len() as u32).collect();
        for a in 0..node.num_children as usize {
            let child = spot.tree.children[node.children_start as usize + a];
            // with a best reply written down, and with none: average play
            let best = s.best_reply_policy(&[child], p, &[&reach_o[..]], walk.dealt);
            assert!(!best.is_empty());
            for policy in [&best, &ReplyPolicy::default()] {
                // all hands in one walk, and in walks of five
                let rows = s.traverse_reply_against(child, p, &hands, reach_o, walk.dealt, policy);
                let fives: Vec<f64> = hands
                    .chunks(5)
                    .flat_map(|h| {
                        s.traverse_reply_against(child, p, h, reach_o, walk.dealt, policy)
                    })
                    .collect();
                let mut seen = 0;
                for members in pieces(&s, o, reach_o, walk.dealt) {
                    let mut r = vec![0f32; nh_o];
                    for &j in &members {
                        r[j] = reach_o[j];
                    }
                    let plain = s.traverse_reply(child, p, &r, walk.dealt, policy);
                    for (i, &v) in plain.iter().enumerate() {
                        let sum = |rows: &[f64]| -> f32 {
                            members.iter().map(|&j| rows[i * nh_o + j]).sum::<f64>() as f32
                        };
                        let scale = 1e-4 * (1.0 + v.abs());
                        assert!(
                            (sum(&rows) - v).abs() < scale,
                            "{board} {i}: {} vs {v}",
                            sum(&rows)
                        );
                        assert!(
                            (sum(&fives) - v).abs() < scale,
                            "{board} {i}: {} vs {v}",
                            sum(&fives)
                        );
                        seen += usize::from(v != 0.0);
                    }
                }
                assert!(seen > 500, "{seen}");
            }
        }
    }
}

/// `reasons_one` for every hand at `path`: the hand's own numbers are the
/// ones the steps give it, and its holdings add back up to them.
fn check_one_hand_at_a_time(
    s: &Solver,
    path: &[PathStep],
    base: Option<usize>,
    target: Option<usize>,
) -> usize {
    let node = s.node_view(path).unwrap();
    let p = node.player.unwrap() as usize;
    let groups = groups(s, 1 - p);
    let view = s.bet_reasons(path, base, target, &groups).unwrap();
    let plan = s.reasons_plan(path, base, target).unwrap();
    let opp = &s.spot.hands[1 - p];
    let mut seen = 0;
    for (i, h) in view.hands.iter().enumerate() {
        let (one, against) = s.reasons_one(&plan, i, &groups).unwrap();
        assert_eq!(one.combo, h.combo);
        assert_eq!(one.gain, h.gain, "{}", h.combo);
        assert_eq!(one.parts, h.parts, "{}", h.combo);
        assert_eq!(one.who, h.who, "{}", h.combo);
        assert_eq!(one.how, h.how, "{}", h.combo);
        let Some(parts) = h.parts else {
            assert!(against.is_empty(), "{}", h.combo);
            continue;
        };
        seen += 1;
        // the holdings are the opponent's range as it meets the hand
        let all: f64 = against.iter().map(|a| a.share as f64).sum();
        assert!((all - 1.0).abs() < 1e-3, "{}: shares {all}", h.combo);
        let mut sums = [0f64; PARTS.len()];
        let mut hands = std::collections::HashSet::new();
        for a in &against {
            assert!(hands.insert(a.hand), "{}: a holding twice", h.combo);
            let o = &opp[a.hand as usize];
            assert!(
                ![o.c1, o.c2].contains(&h.c1) && ![o.c1, o.c2].contains(&h.c2),
                "{}: a holding that shares a card",
                h.combo
            );
            assert!(a.share > 0.0);
            for r in &a.replies {
                let (part, amount, often) = (r.part, r.amount, r.often);
                sums[part as usize] += amount as f64;
                assert!((0.0..=1.0 + 1e-6).contains(&often));
                // a gain while ahead is never a bluff, a cost while behind never bloat
                let name = PARTS[part as usize];
                match name {
                    // (the same hand's call is told apart by being level)
                    "split" => assert!(a.level, "{} {name}", h.combo),
                    "bloat" | "pays" if a.level => {}
                    "value" | "denial" | "bloat" => assert!(a.ahead, "{} {name}", h.combo),
                    "pays" => assert!(!a.ahead, "{} {name}", h.combo),
                    "bluff" | "draw" | "later" | "block" => assert!(!a.ahead, "{} {name}", h.combo),
                    _ => {}
                }
            }
        }
        for k in 0..PARTS.len() {
            assert!(
                (sums[k] - parts[k] as f64).abs() < 2e-3,
                "{} {}: holdings {} vs {}",
                h.combo,
                PARTS[k],
                sums[k],
                parts[k]
            );
        }
    }
    seen
}

#[test]
fn one_hand_at_a_time_gives_the_same_split_and_says_which_holdings_it_comes_from() {
    // a turn with no suit symmetry: a bet against a check, a raise against a
    // call, a call against a fold (no reply to split by)
    let s = solve("Ks8s4d2c", 60);
    assert!(check_one_hand_at_a_time(&s, &[act(0)], None, None) > 20);
    assert!(check_one_hand_at_a_time(&s, &[act(0), act(1)], None, None) > 20);
    assert!(check_one_hand_at_a_time(&s, &[act(0), act(1)], Some(0), Some(1)) > 20);
    // a river
    let river = [act(0), act(0), PathStep::Card { card: "3h".into() }];
    assert!(check_one_hand_at_a_time(&s, &river, None, None) > 20);
    // two suits that can be swapped: a piece is several holdings
    let s = solve("Ks8s4s2d", 60);
    assert!(s.spot.suit_perms.len() > 1);
    assert!(check_one_hand_at_a_time(&s, &[act(0)], None, None) > 20);
    // a hand the range does not have
    let plan = s.reasons_plan(&[act(0)], None, None).unwrap();
    let groups = groups(&s, 1 - plan.player);
    assert!(s.reasons_one(&plan, plan.len(), &groups).is_err());
}

/// How the pot ends against each holding (`Against::base`, `after`) is the
/// same split told another way: the amounts add back up to what the holding
/// brings, nothing is won by losing, and a hand that cannot win a showdown
/// against a holding is never said to win one.
fn check_the_ends(s: &Solver, path: &[PathStep], base: Option<usize>, target: Option<usize>) {
    use solver::best_response::{Ends, END_FOLDS, END_LOSES, END_SPLITS, END_TAKES, END_WINS};
    let plan = s.reasons_plan(path, base, target).unwrap();
    let groups = groups(s, 1 - plan.player);
    let worth = |e: &Ends| -> f64 { e.iter().map(|x| x[1]).sum() };
    let often = |e: &Ends| -> f64 { e.iter().map(|x| x[0]).sum() };
    let (mut seen, mut drawing_dead) = (0, 0);
    for i in 0..plan.len() {
        let (one, against) = s.reasons_one(&plan, i, &groups).unwrap();
        let Some(gain) = one.gain else { continue };
        let mut sum = 0.0;
        let mut pieces = std::collections::HashSet::new();
        // what each kind on each side does, for `kinds`
        let mut does = BTreeMap::<(u16, i8), [f64; 3]>::new();
        for a in against.iter().filter(|a| pieces.insert(a.piece)) {
            let kind = match (a.level, a.ahead) {
                (true, _) => (solver::reasons::SAME_HAND, 0),
                (_, true) => (groups[a.hand as usize], 1),
                _ => (groups[a.hand as usize], -1),
            };
            for (after, reply) in a.after.iter().zip(plan.reply_kinds()) {
                let k = match reply {
                    _ if plan.closes => 1,
                    "fold" => 0,
                    "call" => 1,
                    _ => 2,
                };
                does.entry(kind).or_default()[k] += often(after);
            }
            let gap = a.after.iter().map(&worth).sum::<f64>() - worth(&a.base);
            sum += gap;
            // both lines meet the holding equally often
            let (x, y) = (a.after.iter().map(&often).sum::<f64>(), often(&a.base));
            assert!((x - y).abs() < 1e-4, "{}: {x} vs {y}", one.combo);
            for e in a.after.iter().chain([&a.base]) {
                assert!(e.iter().all(|x| x[0] >= -1e-9));
                assert!(e[END_WINS][1] >= -1e-9 && e[END_TAKES][1] >= -1e-9);
                assert!(e[END_FOLDS][1] <= 1e-9 && e[END_LOSES][1] <= 1e-9);
                if a.wins == 0.0 {
                    assert!(e[END_WINS][0] < 1e-9, "{}: wins with no outs", one.combo);
                }
                if a.ties == 0.0 {
                    assert!(e[END_SPLITS][0] < 1e-9, "{}: splits", one.combo);
                }
            }
            drawing_dead += usize::from(a.wins == 0.0);
        }
        assert!(
            (sum - gain as f64).abs() < 2e-3,
            "{}: {sum} vs {gain}",
            one.combo
        );
        for (kind, x) in &does {
            let told = one.kinds.iter().find(|k| (k.0, k.1) == *kind);
            for k in 0..3 {
                let y = told.map_or(0.0, |t| t.2[k] as f64);
                assert!((x[k] - y).abs() < 1e-3, "{}: {kind:?} {x:?}", one.combo);
            }
        }
        let all: f64 = one.kinds.iter().flat_map(|k| k.2).map(|x| x as f64).sum();
        assert!((all - 1.0).abs() < 0.02, "{}: {all}", one.combo);
        for how in one.how.iter().filter(|h| !h.is_empty()) {
            assert!(how[7] >= 0.0 && how[7] <= how[6] + 1e-4, "{how:?}");
        }
        seen += 1;
    }
    assert!(seen > 20);
    // a river has hands that cannot win against every range
    assert!(!plan.river || drawing_dead > 0);
}

#[test]
fn how_the_pot_ends_adds_up_and_never_says_what_the_cards_rule_out() {
    let s = solve("Ks8s4d2c", 60);
    check_the_ends(&s, &[act(0)], None, None);
    check_the_ends(&s, &[act(0), act(1)], None, None);
    check_the_ends(&s, &[act(0), act(1)], Some(0), Some(1));
    check_the_ends(
        &s,
        &[act(0), act(0), PathStep::Card { card: "3h".into() }],
        None,
        None,
    );
    // twins in one piece
    let s = solve("Ks8s4s2d", 60);
    check_the_ends(&s, &[act(0)], None, None);
}

/// A combo that shares a card with the dealt turn or river card is dead:
/// `reasons_one` must not panic and both `reasons_one` and `bet_reasons` must
/// emit `gain: None, parts: None` with no `Against` entries.
#[test]
fn reasons_one_on_dead_turn_combo_returns_none_without_panicking() {
    let s = solve_all_streets("Ks8s4d", 20);
    let card9c = solver::cards::card_from_str("9c").unwrap();
    let card9h = solver::cards::card_from_str("9h").unwrap();
    // canonical turn 9c and isomorphic non-canonical turn 9h
    for (card_name, dead_card, live_card) in [("9c", card9c, card9h), ("9h", card9h, card9c)] {
        let turn = [
            act(0),
            act(0),
            PathStep::Card {
                card: card_name.into(),
            },
        ];
        let plan = s.reasons_plan(&turn, None, None).unwrap();
        assert_eq!(plan.player, 0);
        let g = groups(&s, 1);
        let dead = s.spot.hands[0]
            .iter()
            .position(|h| h.c1 == dead_card || h.c2 == dead_card)
            .expect("range_oop contains 99/98s");
        let (one, against) = s.reasons_one(&plan, dead, &g).unwrap();
        assert!(one.gain.is_none() && one.parts.is_none(), "{}", one.combo);
        assert!(against.is_empty(), "{}", one.combo);
        let live = s.spot.hands[0]
            .iter()
            .position(|h| {
                (h.c1 == live_card || h.c2 == live_card) && h.c1 != dead_card && h.c2 != dead_card
            })
            .expect("other 9x combo is live");
        let (live_one, live_against) = s.reasons_one(&plan, live, &g).unwrap();
        assert!(
            live_one.gain.is_some() && !live_against.is_empty(),
            "{}",
            live_one.combo
        );
        // every hand (dead and live) agrees between bet_reasons and reasons_one
        assert!(check_one_hand_at_a_time(&s, &turn, None, None) > 20);
    }
}

/// `reasons_plan` canonicalizes card steps before walking so locks on a
/// non-canonical turn/river branch take effect, while mapping groups, hands,
/// and `Against` indices back to the browsed branch (including 3-cycles).
#[test]
fn canonical_reasons_plan_respects_locks_on_non_canonical_turn() {
    use solver::query::{HandEdit, LockMode};
    let mut s = solve_all_streets("Ks8s4d", 30);
    assert_eq!(s.spot.suit_perms.len(), 2, "c and h are interchangeable");
    let turn_c = [act(0), act(0), PathStep::Card { card: "9c".into() }];
    let turn_h = [act(0), act(0), PathStep::Card { card: "9h".into() }];

    // Lock OOP's turn decision on non-canonical 9h with distinct per-combo
    // frequencies for AhQh vs AcQc, and lock IP's reply to fold 100%.
    s.lock_node(
        &turn_h,
        LockMode::Hands {
            edits: vec![
                HandEdit {
                    combo: "AhQh".into(),
                    freqs: vec![0.05, 0.95],
                },
                HandEdit {
                    combo: "AcQc".into(),
                    freqs: vec![0.85, 0.15],
                },
            ],
        },
        "turn bet lock".into(),
    )
    .unwrap();
    let reply_h = [act(0), act(0), PathStep::Card { card: "9h".into() }, act(1)];
    let na = s.node_view(&reply_h).unwrap().actions.len();
    let mut all_fold = vec![0.0; na];
    all_fold[0] = 1.0;
    s.lock_node(
        &reply_h,
        LockMode::Range { freqs: all_fold },
        "ip folds all".into(),
    )
    .unwrap();
    // Intentionally query BEFORE ensure_symmetric(): canonicalization must
    // still see the locks on 9h's canonical representative 9c.
    let mut groups_h = vec![0u16; s.spot.hands[1].len()];
    let mut groups_c = vec![0u16; s.spot.hands[1].len()];
    let has_suit = |c1: u8, c2: u8, suit: u8| c1 % 4 == suit && c2 % 4 == suit;
    for (j, h) in s.spot.hands[1].iter().enumerate() {
        // label hands suited in the turn's suit as 1, the swapped suit as 2
        groups_h[j] = if has_suit(h.c1, h.c2, 2) {
            1
        } else if has_suit(h.c1, h.c2, 0) {
            2
        } else {
            0
        };
        groups_c[j] = if has_suit(h.c1, h.c2, 0) {
            1
        } else if has_suit(h.c1, h.c2, 2) {
            2
        } else {
            0
        };
    }

    let view_h = s.bet_reasons(&turn_h, None, None, &groups_h).unwrap();
    let view_c = s.bet_reasons(&turn_c, None, None, &groups_c).unwrap();
    fn by<'a>(
        v: &'a solver::reasons::ReasonsView,
        combo: &str,
    ) -> &'a solver::reasons::ReasonsHand {
        v.hands.iter().find(|h| h.combo == combo).unwrap()
    }
    let ahqh_h = by(&view_h, "AhQh");
    let acqc_h = by(&view_h, "AcQc");
    let acqc_c = by(&view_c, "AcQc");
    assert!((ahqh_h.freq - 0.95).abs() < 1e-4, "{}", ahqh_h.freq);
    assert!((acqc_h.freq - 0.15).abs() < 1e-4, "{}", acqc_h.freq);
    assert!(
        (ahqh_h.gain.unwrap() - acqc_c.gain.unwrap()).abs() < 1e-5,
        "{:?} vs {:?}",
        ahqh_h.gain,
        acqc_c.gain
    );
    let parts_h = ahqh_h.parts.unwrap();
    let parts_c = acqc_c.parts.unwrap();
    for (k, (a, b)) in parts_h.iter().zip(parts_c).enumerate() {
        assert!((a - b).abs() < 1e-5, "part {k}");
    }
    // IP is locked to fold 100%, so call/raise parts must all be zero
    let idx = |name: &str| PARTS.iter().position(|&p| p == name).unwrap();
    for p in ["value", "draw", "later", "block", "pays", "bloat", "raised"] {
        assert!(parts_h[idx(p)].abs() < 1e-5, "{p}: {}", parts_h[idx(p)]);
    }
    // `who` matches across suit-swapped groups
    for (k, (wh, wc)) in ahqh_h.who.iter().zip(&acqc_c.who).enumerate() {
        assert_eq!(wh.len(), wc.len(), "who {k}");
        for (a, b) in wh.iter().zip(wc) {
            assert_eq!(a.0, b.0);
            assert!((a.1 - b.1).abs() < 1e-4);
        }
    }

    // `reasons_one` maps hand index and `Against` holdings back to 9h
    let plan_h = s.reasons_plan(&turn_h, None, None).unwrap();
    let idx_ahqh = view_h.hands.iter().position(|h| h.combo == "AhQh").unwrap();
    let (one_h, against_h) = s.reasons_one(&plan_h, idx_ahqh, &groups_h).unwrap();
    assert_eq!(one_h.combo, "AhQh");
    assert!((one_h.gain.unwrap() - ahqh_h.gain.unwrap()).abs() < 1e-5);
    assert!(!against_h.is_empty());
    let turn_h_card = solver::cards::card_from_str("9h").unwrap();
    for a in &against_h {
        let opp = &s.spot.hands[1][a.hand as usize];
        assert!(
            ![opp.c1, opp.c2].contains(&one_h.c1)
                && ![opp.c1, opp.c2].contains(&one_h.c2)
                && ![opp.c1, opp.c2].contains(&turn_h_card),
            "holding {} conflicts with AhQh or 9h",
            solver::combo_to_string(opp.c1, opp.c2)
        );
    }

    // Non-involutive 3-cycle permutation on a monochrome flop (turn 9d, river 2h -> 9c, 2d)
    let s3 = solve_all_streets("Ks8s4s", 15);
    let river = [
        act(0),
        act(0),
        PathStep::Card { card: "9d".into() },
        act(0),
        act(0),
        PathStep::Card { card: "2h".into() },
    ];
    let (river_c, perm) = s3.canonical_path_with_perm(&river);
    let sq: [u8; 4] = [0, 1, 2, 3].map(|x| perm[perm[x] as usize]);
    assert_ne!(sq, [0, 1, 2, 3], "expected a 3-cycle perm, got {perm:?}");

    // Suit-sensitive opponent groups: turn suit -> 1, river suit -> 2, third off-board suit -> 3.
    // Swapping perm and inv_perm in permute_groups would scramble these three groups.
    let suit_groups = |turn_s: u8, river_s: u8, third_s: u8| -> Vec<u16> {
        s3.spot.hands[1]
            .iter()
            .map(|h| {
                let (s1, s2) = (h.c1 % 4, h.c2 % 4);
                if s1 != s2 {
                    0
                } else if s1 == turn_s {
                    1
                } else if s1 == river_s {
                    2
                } else if s1 == third_s {
                    3
                } else {
                    0
                }
            })
            .collect()
    };
    let g_b = suit_groups(1, 2, 0);
    let g_c = suit_groups(0, 1, 2);
    let v_b = s3.bet_reasons(&river, None, None, &g_b).unwrap();
    let v_c = s3.bet_reasons(&river_c, None, None, &g_c).unwrap();
    // Under perm (d->c, h->d, c->h): AdQd on (9d,2h) == AcQc on (9c,2d),
    // and AhQh on (9d,2h) == AdQd on (9c,2d).
    for (b_combo, c_combo) in [("AdQd", "AcQc"), ("AhQh", "AdQd")] {
        let hb = by(&v_b, b_combo);
        let hc = by(&v_c, c_combo);
        assert!(
            (hb.gain.unwrap() - hc.gain.unwrap()).abs() < 1e-5,
            "{b_combo} vs {c_combo}"
        );
        for (k, (wb, wc)) in hb.who.iter().zip(&hc.who).enumerate() {
            assert_eq!(wb.len(), wc.len(), "{b_combo} who {k}");
            for (a, b) in wb.iter().zip(wc) {
                assert_eq!(a.0, b.0, "{b_combo} who {k}");
                assert!((a.1 - b.1).abs() < 1e-4, "{b_combo} who {k}");
            }
        }
    }
    // Dead 9d combo returns None without panicking, and live AdQd Against holdings
    // never contain 9d, 2h, Ad, or Qd.
    let plan_b = s3.reasons_plan(&river, None, None).unwrap();
    let card9d = solver::cards::card_from_str("9d").unwrap();
    let card2h = solver::cards::card_from_str("2h").unwrap();
    let dead_9d = s3.spot.hands[0]
        .iter()
        .position(|h| h.c1 == card9d || h.c2 == card9d)
        .expect("range_oop contains 99/98s");
    assert!(v_b.hands[dead_9d].gain.is_none() && v_b.hands[dead_9d].parts.is_none());
    let (one_dead, against_dead) = s3.reasons_one(&plan_b, dead_9d, &g_b).unwrap();
    assert!(one_dead.gain.is_none() && against_dead.is_empty());

    let idx_adqd = v_b.hands.iter().position(|h| h.combo == "AdQd").unwrap();
    let (one_adqd, against_adqd) = s3.reasons_one(&plan_b, idx_adqd, &g_b).unwrap();
    assert!(!against_adqd.is_empty());
    for a in &against_adqd {
        let opp = &s3.spot.hands[1][a.hand as usize];
        assert!(
            ![opp.c1, opp.c2].contains(&one_adqd.c1)
                && ![opp.c1, opp.c2].contains(&one_adqd.c2)
                && ![opp.c1, opp.c2].contains(&card9d)
                && ![opp.c1, opp.c2].contains(&card2h),
            "holding {} conflicts with AdQd or 9d/2h",
            solver::combo_to_string(opp.c1, opp.c2)
        );
    }
    assert!(check_one_hand_at_a_time(&s3, &river, None, None) > 20);
}

/// `play_sometimes` halves non-locked action shares, which drops an originally
/// solved `[PLAYED, 2 * PLAYED)` action below `PLAYED`. `mark_solved` restores
/// its solved status and best-reply root.
#[test]
fn mark_solved_preserves_solved_actions_halved_by_play_sometimes() {
    use solver::query::{HandEdit, LockMode};
    let mut s = solve_sized("Ks8s4d2c", 40, "33,100");
    let path = [act(0)];
    // Check = 1% (unsolved), Bet 33% = 91% (solved), Bet 100% = 8% (solved)
    let edits = s.spot.hands[1]
        .iter()
        .map(|h| HandEdit {
            combo: solver::combo_to_string(h.c1, h.c2),
            freqs: vec![0.01, 0.91, 0.08],
        })
        .collect();
    s.lock_node(&path, LockMode::Hands { edits }, "three-way".into())
        .unwrap();
    for _ in 0..20 {
        s.iterate();
    }
    s.ensure_symmetric();

    let orig = s.reasons_plan(&path, Some(0), Some(2)).unwrap();
    assert!(!orig.base_solved && orig.target_solved);
    assert_eq!(orig.unsolved(), vec![0]);

    let mut copy = s.fork().unwrap();
    copy.play_sometimes(&path, &orig.unsolved()).unwrap();
    for _ in 0..40 {
        copy.iterate();
    }
    copy.ensure_symmetric();

    let mut side = copy.reasons_plan(&path, Some(0), Some(2)).unwrap();
    // On the copy, Bet 100% was halved from 8% to ~4% < PLAYED
    assert!(side.base_solved);
    assert!(!side.target_solved, "target share {}", side.target_share);

    side.mark_solved(true, true);
    assert!(side.base_solved && side.target_solved && side.unsolved().is_empty());

    let g = groups(&copy, 0);
    let mut acc = copy.reasons_acc(&side, &g).unwrap();
    copy.reasons_step(&side, 0..side.len(), &g, &mut acc);
    let view = copy.reasons_finish(&side, &acc);
    assert!(view.base_solved && view.target_solved);

    let exploit = copy.exploit_view(&path, 1).unwrap();
    let mut checked = 0;
    for (h, e) in view.hands.iter().zip(&exploit.hands) {
        let Some(gain) = h.gain else { continue };
        let evs = e.evs.as_ref().unwrap();
        let gap = evs[2].unwrap() - evs[0].unwrap();
        assert!((gain - gap).abs() < 5e-3, "{}: {gain} vs {gap}", h.combo);
        checked += 1;
    }
    assert!(checked > 20);

    // Calling mark_solved(false, true) when base is fold keeps base_solved true
    let facing = [act(0), act(1)];
    let mut fold_plan = s.reasons_plan(&facing, Some(0), Some(1)).unwrap();
    fold_plan.mark_solved(false, true);
    assert!(fold_plan.base_solved && fold_plan.target_solved);
}
