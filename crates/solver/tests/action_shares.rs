//! `Solver::action_shares`: how the player to act splits their range between
//! the actions, by reach, as a player holding given cards meets it. My Hands
//! reads from it how often a bluff of the user's gets a fold.

use std::sync::Arc;

use solver::{
    Solver, Spot, SpotConfig,
    cards::parse_cards,
    query::PathStep,
    tree::{StreetSizing, TreeConfig, parse_sizes},
};

fn sizing(bet: &str) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: vec![],
        donk: vec![],
    }
}

/// River: the first player checks or bets pot, the other folds or calls.
fn river() -> Solver {
    let spot = Spot::new(SpotConfig {
        board: "QcJc9c3d2d".to_string(),
        range_oop: "AcKc,8h7h,AsAh,KsKh".to_string(),
        range_ip: "QdQh,KdKh,AdAh,JdJh,TsTh".to_string(),
        tree: TreeConfig {
            starting_pot: 100.0,
            effective_stack: 100.0,
            oop: [sizing(""), sizing(""), sizing("100")],
            ip: [sizing(""), sizing(""), sizing("")],
            ..Default::default()
        },
    })
    .unwrap();
    let mut s = Solver::new(Arc::new(spot));
    for _ in 0..60 {
        s.iterate();
    }
    s
}

/// The same shares worked out from `node_view`: the acting player's hands by
/// reach, without the ones that hold a dead card.
fn by_hand(s: &Solver, path: &[PathStep], dead: &[u8]) -> Vec<f64> {
    let view = s.node_view(path).unwrap();
    let actor = view.player.unwrap() as usize;
    let na = view.actions.len();
    let (mut sums, mut all) = (vec![0f64; na], 0f64);
    for h in &view.players[actor].hands {
        if dead.contains(&h.c1) || dead.contains(&h.c2) {
            continue;
        }
        let r = h.reach as f64;
        all += r;
        for (a, x) in h.strategy.as_ref().unwrap().iter().enumerate() {
            sums[a] += r * *x as f64;
        }
    }
    sums.iter().map(|x| x / all).collect()
}

#[test]
fn the_shares_are_the_range_by_reach_without_the_blocked_hands() {
    let s = river();
    let bet = s
        .node_view(&[])
        .unwrap()
        .actions
        .iter()
        .position(|a| a.kind == "bet")
        .unwrap();
    let reply = vec![PathStep::Action { index: bet }];

    // nobody's cards known: the whole range
    let (actions, all) = s.action_shares(&reply, &[]).unwrap();
    assert_eq!(
        actions.iter().map(|a| a.kind.as_str()).collect::<Vec<_>>(),
        ["fold", "call"]
    );
    assert!((all.iter().sum::<f64>() - 1.0).abs() < 1e-6, "{all:?}");
    for (got, want) in all.iter().zip(by_hand(&s, &reply, &[])) {
        assert!((got - want).abs() < 1e-6, "{got} vs {want}");
    }

    // the bettor holds the aces of spades and hearts: the other player's
    // aces cannot be out there, and they are the hand that never folds
    let dead = parse_cards("AsAh").unwrap();
    let (_, held) = s.action_shares(&reply, &dead).unwrap();
    for (got, want) in held.iter().zip(by_hand(&s, &reply, &dead)) {
        assert!((got - want).abs() < 1e-6, "{got} vs {want}");
    }
    assert!((held.iter().sum::<f64>() - 1.0).abs() < 1e-6, "{held:?}");
    assert!(
        (held[0] - all[0]).abs() > 1e-4,
        "holding two aces changes how often the bet gets a fold: {held:?} vs {all:?}"
    );

    // the first player's own decision reads the same way
    let (root, shares) = s.action_shares(&[], &[]).unwrap();
    assert_eq!(root.len(), shares.len());
    for (got, want) in shares.iter().zip(by_hand(&s, &[], &[])) {
        assert!((got - want).abs() < 1e-6, "{got} vs {want}");
    }
}

#[test]
fn where_nobody_acts_there_is_nothing() {
    let s = river();
    // check, check: the hand is over
    let done = vec![PathStep::Action { index: 0 }, PathStep::Action { index: 0 }];
    let (actions, shares) = s.action_shares(&done, &[]).unwrap();
    assert!(actions.is_empty() && shares.is_empty());
    // and every hand blocked leaves no range to speak of
    let all = parse_cards("QdQhKdKhAdAhJdJhTsTh").unwrap();
    let bet = vec![PathStep::Action { index: 1 }];
    let (actions, shares) = s.action_shares(&bet, &all).unwrap();
    assert!(actions.is_empty() && shares.is_empty());
}
