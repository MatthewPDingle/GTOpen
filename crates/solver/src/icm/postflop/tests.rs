//! Postflop ICM: winner-take-all is chip EV, and a bubble river jam spot
//! solves to tighter calls than chip EV.
use std::sync::Arc;

use super::*;
use crate::{
    cfr::Solver,
    game::{Spot, SpotConfig},
    query::PathStep,
    tree::{BetSize, StreetSizing, TreeConfig, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN},
};

fn sizing(bet: &[f64], raise: &[f64]) -> [StreetSizing; 3] {
    let s = StreetSizing {
        bet: bet.iter().map(|&p| BetSize::PotPct(p)).collect(),
        raise: raise.iter().map(|&p| BetSize::PotPct(p)).collect(),
        donk: vec![],
    };
    [s.clone(), s.clone(), s]
}

fn satellite(other: f64) -> PostflopIcm {
    PostflopIcm {
        before_hand: None,
        payouts: vec![50.0, 50.0],
        behind: None,
        others: vec![other],
        field_groups: vec![],
        bounties: None,
    }
}

/// Two equal tickets. IP gets one by finishing first or by finishing
/// second behind either rival. Work in bb equivalents from the outset.
fn ticket(ip: f64, oop: f64, other: f64) -> f64 {
    0.5 * (ip + oop * ip / (ip + other) + other * ip / (ip + oop))
}

/// Whoever folded and everyone elsewhere with a stack of their own: the pricer
/// then runs a race, which pays what the finishing orders pay.
#[test]
fn many_stacks_are_priced_as_a_race() {
    let mut seed = 0x5eed_u64;
    let mut dice = |most: f64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 11) as f64 / (1u64 << 53) as f64 * most
    };
    for (seats, elsewhere, paid) in [(2, 13, 6), (2, 16, 18), (3, 14, 9), (4, 12, 16)] {
        let icm = PostflopIcm {
            before_hand: None,
            payouts: (1..=paid).map(|place| 100.0 / place as f64).collect(),
            behind: None,
            others: (0..elsewhere).map(|_| 0.5 + dice(60.0)).collect(),
            field_groups: vec![],
            bounties: None,
        };
        let reference: Vec<f64> = (0..seats).map(|_| 1.0 + dice(40.0)).collect();
        assert!(many_orders(seats, &icm.groups(), &icm.payouts));
        let pricer = IcmPricer::new(&icm, reference.clone());
        let prize =
            |stacks: &[f64]| icm_after_hand(&reference, stacks, &icm.groups(), &icm.payouts).0;
        let start = prize(&reference);
        for round in 0..24 {
            // one wins from the others, every third time all they have
            let mut after = reference.clone();
            for loser in 1..seats {
                let part = if round % 3 == 0 { 1.0 } else { dice(1.0) };
                let lost = after[loser] * part;
                after[loser] -= lost;
                after[0] += lost;
            }
            let want = prize(&after);
            for (p, got) in pricer.value(&after, |_| 0).iter().enumerate() {
                let want = (want[p] - start[p]) * pricer.scale;
                assert!(
                    (got - want).abs() < 1e-8,
                    "{seats} {elsewhere}: {got} {want}"
                );
            }
        }
    }
}

#[test]
fn before_hand_stacks_must_fit_the_multiway_spot() {
    let old = serde_json::json!({ "payouts": [100.0, 60.0, 20.0] });
    let mut icm: PostflopIcm = serde_json::from_value(old.clone()).unwrap();
    let stacks = [8.5, 8.0, 18.0];
    assert!(icm.validate_multiway(&stacks, 7.0, 0.0).is_ok());
    assert_eq!(serde_json::to_value(&icm).unwrap(), old);
    for invalid in [
        vec![10.5, 11.0],
        vec![10.5, f64::NAN, 20.0],
        vec![10.5, 0.0, 20.0],
        vec![8.0, 11.0, 20.0],
        vec![10.5, 11.0, 20.001],
    ] {
        icm.before_hand = Some(invalid);
        assert!(icm.validate_multiway(&stacks, 7.0, 0.0).is_err());
    }
    icm.before_hand = Some(vec![10.5, 11.0, 20.0]);
    // The pot can include chips from players who folded preflop.
    assert!(icm.validate_multiway(&stacks, 7.5, 0.0).is_ok());
}

#[test]
fn browse_icm_fold_is_zero_and_calls_gain_the_change_in_prizes() {
    let act = |index| PathStep::Action { index };
    for (stack, other, bet, path, put) in [
        (20.0, 30.0, 15.0, vec![act(1)], 5.0),
        (5.0, 40.0, 5.0, vec![act(1)], 5.0),
        // Check, bet 10, jam to 20: IP has already put another 10 in.
        (20.0, 30.0, 20.0, vec![act(0), act(1), act(2)], 15.0),
    ] {
        let tree = TreeConfig {
            starting_pot: 10.0,
            effective_stack: stack,
            oop: sizing(&[150.0], &[]),
            ip: sizing(&[100.0], &[]),
            add_allin: true,
            icm: Some(satellite(other)),
            ..TreeConfig::default()
        };
        // A set wins, queens lose, aces chop. An impossible combo stays
        // unpriced. Fractional reach exercises the CFV normalization.
        let s = Solver::new(spot("2c3d7h8sKh", "AsAd:0.37", "KsKd,QhQc,AcAh,AsQs", tree));
        let v = s.node_view(&path).unwrap();
        let ex = s.exploit_view(&path, 1).unwrap();
        assert_eq!(v.player, Some(1));
        assert_eq!(v.put, [bet + 5.0, put]);
        assert_eq!((&*v.actions[0].kind, &*v.actions[1].kind), ("fold", "call"));
        let start = stack + 5.0;
        let fold = ticket(start - put, start + put, other);
        let mut priced = 0;
        for (h, br) in v.players[1].hands.iter().zip(&ex.hands) {
            let evs = h.evs.as_ref().unwrap();
            if h.valid == 0.0 {
                assert!(h.ev.is_none() && br.cur_ev.is_none() && br.br_ev.is_none());
                assert!(evs
                    .iter()
                    .chain(br.evs.as_ref().unwrap())
                    .all(Option::is_none));
                continue;
            }
            priced += 1;
            let net = match crate::cards::rank(h.c1) {
                11 => bet + 5.0,
                10 => -bet - 5.0,
                12 => 0.0,
                _ => panic!("unexpected hand {}", h.combo),
            };
            let call = ticket(start + net, start - net, other) - fold;
            for prices in [evs, br.evs.as_ref().unwrap()] {
                assert_eq!(prices[0].unwrap().to_bits(), 0, "fold {}", h.combo);
                assert!(
                    (prices[1].unwrap() as f64 - call).abs() < 5e-6,
                    "{} {prices:?} vs {call}",
                    h.combo
                );
            }
            let mix: f32 = evs
                .iter()
                .zip(h.strategy.as_ref().unwrap())
                .map(|(e, f)| e.unwrap() * f)
                .sum();
            assert!((h.ev.unwrap() - mix).abs() < 5e-6);
            assert!((br.cur_ev.unwrap() - mix).abs() < 5e-6);
            let best = br
                .evs
                .as_ref()
                .unwrap()
                .iter()
                .flatten()
                .copied()
                .fold(f32::NEG_INFINITY, f32::max);
            assert_eq!(br.br_ev, Some(best));
            assert!((br.gain.unwrap() - (best - mix)).abs() < 5e-6);
        }
        assert_eq!(priced, 3);
        let mut folded = path;
        folded.push(act(0));
        let end = s.node_view(&folded).unwrap();
        for h in &end.players[1].hands {
            if h.valid > 0.0 {
                assert_eq!(h.ev, Some(0.0));
            }
        }
    }
}

#[test]
fn browse_icm_marginal_losing_call_stays_negative() {
    let tree = TreeConfig {
        starting_pot: 10.0,
        effective_stack: 20.0,
        add_allin: true,
        icm: Some(satellite(30.0)),
        ..TreeConfig::default()
    };
    // Facing a jam at the uniform strategy, QQ wins 18 against JJ and loses
    // 22 against AA. Adding the 5 chips made this -0.12 call look +1.20.
    let s = Solver::new(spot("2c3d7h8sKh", "AsAd:0.453,JsJd:0.547", "QhQc", tree));
    let path = [PathStep::Action { index: 1 }];
    let v = s.node_view(&path).unwrap();
    assert_eq!(v.put, [25.0, 5.0]);
    let ex = s.exploit_view(&path, 1).unwrap();
    for evs in [&v.players[1].hands[0].evs, &ex.hands[0].evs] {
        let evs = evs.as_ref().unwrap();
        assert_eq!(evs[0], Some(0.0));
        assert!((evs[1].unwrap() + 0.12).abs() < 5e-6, "{evs:?}");
    }
    let why = s.bet_reasons(&path, Some(0), Some(1), &[0, 0]).unwrap();
    assert!((why.hands[0].gain.unwrap() + 0.12).abs() < 5e-6);
}

#[test]
fn browse_icm_final_table_first_bet_and_after_investing_sixteen_and_a_half() {
    // Preflop Lab's eight-left preset, with 22.875 behind and six 25 bb stacks.
    let icm = PostflopIcm {
        payouts: vec![17.7919, 8.896, 5.9306, 4.448, 3.5584, 2.9653, 2.5417, 2.224],
        others: vec![25.0; 6],
        ..satellite(25.0)
    };
    let tree = TreeConfig {
        starting_pot: 5.5,
        effective_stack: 22.875,
        oop: sizing(&[50.0], &[]),
        ip: sizing(&[300.0], &[]),
        add_allin: true,
        icm: Some(icm),
        ..TreeConfig::default()
    };
    let s = Solver::new(spot("2c3d7h8s", "AsAd", "QhQc", tree));
    let act = |index| PathStep::Action { index };
    for (path, old) in [(vec![act(1)], 1.36), (vec![act(0), act(1), act(2)], 8.07)] {
        let v = s.node_view(&path).unwrap();
        let ex = s.exploit_view(&path, 1).unwrap();
        let idx = s.walk_path(&path).unwrap().node_idx;
        // Verify the fixture exercises the old chip offset from issue 346.
        assert!((s.given_up(idx, 1) + v.put[1] - old).abs() < 0.005);
        assert_eq!(v.players[1].hands[0].evs.as_ref().unwrap()[0], Some(0.0));
        assert_eq!(ex.hands[0].evs.as_ref().unwrap()[0], Some(0.0));
    }
}

#[test]
fn browse_icm_pko_uses_the_fold_without_a_knockout() {
    let mut icm = satellite(30.0);
    icm.behind = Some(vec![20.0, 27.0]);
    icm.bounties = Some(Bounties {
        seats: vec![30.0, 5.0],
        elsewhere: 5.0,
        paid: 0.5,
        start: 0.0,
    });
    let tree = TreeConfig {
        starting_pot: 10.0,
        effective_stack: 20.0,
        oop: sizing(&[], &[]),
        ip: sizing(&[], &[]),
        add_allin: true,
        icm: Some(icm),
        ..TreeConfig::default()
    };
    let s = Solver::new(spot("2c3d7h8sKh", "AsAd", "KsKd", tree));
    let path = [PathStep::Action { index: 1 }];
    let v = s.node_view(&path).unwrap();
    let ex = s.exploit_view(&path, 1).unwrap();
    // Folding leaves 27 of 87 chips and the whole 40 bounty pool in play.
    // Winning earns 15 now and a 57/87 share of the remaining 25.
    let prizes = (ticket(57.0, 0.0, 30.0) - ticket(27.0, 30.0, 30.0)) * 100.0;
    let call = (prizes + 15.0 * 87.0 + 25.0 * 57.0 - 40.0 * 27.0) / 140.0;
    for evs in [&v.players[1].hands[0].evs, &ex.hands[0].evs] {
        let evs = evs.as_ref().unwrap();
        assert_eq!(evs[0], Some(0.0));
        assert!((evs[1].unwrap() as f64 - call).abs() < 5e-6);
    }
    let lines = s.report_lines();
    assert!((lines["a1"].players[1].ev as f64 - 0.5 * call).abs() < 1e-4);
    assert_eq!(lines[""].players[1].eq, Some(1.0));
    // The pot of ten as it lies takes the kings to 37 chips and knocks nobody
    // out. EQR is a share of what that is worth over giving it up.
    let pot = (ticket(37.0, 20.0, 30.0) - ticket(27.0, 30.0, 30.0)) * 100.0;
    let pot = (pot + 40.0 * 37.0 - 40.0 * 27.0) / 140.0;
    let root = s.node_view(&[]).unwrap();
    assert!((root.worth.unwrap()[1] - pot).abs() < 1e-5);
    let line = &lines[""].players[1];
    assert!((line.eqr.unwrap() as f64 - line.ev as f64 / pot).abs() < 1e-3);
}

/// A call that wins a share `w` of the time, and a bluff that gets a fold as
/// often, are worth `w` times the pot less what their chips cost: they break
/// even at cost over worth. The player who faces a bet reads what it meant to
/// the one who made it. So with prizes, a bounty and a side game; where chips
/// say it all there are no prices.
#[test]
fn prices_say_what_a_call_and_a_bluff_have_to_win() {
    let act = |index| PathStep::Action { index };
    let covered = PostflopIcm {
        behind: Some(vec![10.0, 37.0]),
        bounties: Some(Bounties {
            seats: vec![30.0, 5.0],
            elsewhere: 5.0,
            paid: 0.5,
            start: 0.0,
        }),
        ..satellite(30.0)
    };
    let tree = |icm, side_gains| TreeConfig {
        starting_pot: 10.0,
        effective_stack: 10.0,
        oop: sizing(&[100.0], &[]),
        ip: sizing(&[], &[]),
        icm,
        side_gains,
        ..TreeConfig::default()
    };
    // Queens beat the jacks and lose to the aces. The jacks beat nothing.
    let solved = |tree| {
        let ranges = ("AsAd,JsJd", "QhQc,KsQs:0.8");
        let mut s = Solver::new(spot("2c3d7h8sKh", ranges.0, ranges.1, tree));
        for _ in 0..25 {
            s.iterate();
        }
        s
    };
    // what a call and a bluff need in chips: 10 of 30, and 10 of 20
    let (mut needed, mut pots, mut whole) = (Vec::new(), Vec::new(), Vec::new());
    for tree in [
        tree(Some(satellite(30.0)), None),
        tree(Some(covered), None),
        tree(None, Some(vec![vec![6.0, -2.0], vec![-4.0, 1.0]])),
    ] {
        let s = solved(tree);
        let root = s.prices(&[]).unwrap().unwrap();
        assert_eq!((root.actions.len(), root.faced), (2, None));
        // with nothing to call the pot is what EQR is a share of, and a bet
        // that is not called yet adds to that
        let worth = |path: &[PathStep]| s.node_view(path).unwrap().worth.unwrap();
        assert!((worth(&[])[0] - root.pot as f64).abs() < 1e-5);
        whole.push(worth(&[act(1)])[1]);
        assert_eq!(root.actions[0], None, "a check puts nothing in");
        let bet = root.actions[1].unwrap();
        let faced = s.prices(&[act(1)]).unwrap().unwrap();
        assert_eq!(faced.faced, Some(bet));
        assert_eq!(faced.actions[0], None, "a fold puts nothing in");
        let call = faced.actions[1].unwrap();
        let ev = |[cost, worth]: [f32; 2], w: f64| w * worth as f64 - cost as f64;
        let v = s.node_view(&[act(1)]).unwrap();
        let mut some = 0;
        for h in v.players[1].hands.iter().filter(|h| h.reach > 0.0) {
            let is = h.evs.as_ref().unwrap()[1].unwrap() as f64;
            let by = ev(call, h.eq.unwrap() as f64);
            assert!((is - by).abs() < 1e-4, "{}: {is} and {by}", h.combo);
            some += (h.eq.unwrap() > 0.0 && h.eq.unwrap() < 1.0) as usize;
        }
        assert!(some > 0, "no hand that wins and loses");
        let v = s.node_view(&[]).unwrap();
        let jacks = (v.players[0].hands.iter()).find(|h| h.eq == Some(0.0));
        let jacks = jacks.unwrap();
        let (_, shares) = s.action_shares(&[act(1)], &[jacks.c1, jacks.c2]).unwrap();
        let is = jacks.evs.as_ref().unwrap()[1].unwrap() as f64;
        let by = ev(bet, shares[0]);
        assert!((is - by).abs() < 1e-4, "{is} and {by}, folds {shares:?}");
        // the last one to act after a check has the pot for its equity
        let check = s.prices(&[act(0)]).unwrap().unwrap();
        assert_eq!(check.faced, None, "a check is no bet");
        assert!((worth(&[act(0)])[1] - check.pot as f64).abs() < 1e-5);
        for h in &s.node_view(&[act(0)]).unwrap().players[1].hands {
            let (is, eq) = (h.evs.as_ref().unwrap()[0].unwrap(), h.eq.unwrap());
            assert!((is - eq * check.pot).abs() < 1e-4, "{}: {is}", h.combo);
        }
        assert_eq!(s.prices(&[act(1), act(1)]).unwrap(), None, "nobody acts");
        needed.push([call, bet].map(|[cost, worth]| cost / worth));
        pots.push(faced.pot);
    }
    let [prizes, bounty, side] = needed[..] else {
        unreachable!()
    };
    assert!(prizes[0] > 0.36 && prizes[1] > 0.53, "{prizes:?}");
    assert!(
        bounty[0] < 0.33,
        "a bounty makes the call cheap: {bounty:?}"
    );
    // the caller wins 1 in the side game, not −2: a pot of 33, and 26 to bet for
    let sums = [10.0 / 33.0, 10.0 / 30.0];
    for (got, want) in side.iter().zip(sums) {
        assert!((got - want).abs() < 1e-6, "{side:?}");
    }
    assert_eq!(pots[2], 13.0, "the bet is not called yet");
    // two tickets: the pot with the bet in it takes the one who faces it from
    // 10 chips to 30 and the other one out. In the side game it is 20 chips, 1
    // won and 2 not paid
    let prizes = ticket(30.0, 0.0, 30.0) - ticket(10.0, 20.0, 30.0);
    assert!((whole[0] - prizes).abs() < 1e-5, "{whole:?} {prizes}");
    assert_eq!(whole[2], 23.0);

    let one = PostflopIcm {
        payouts: vec![100.0, 0.0],
        ..satellite(30.0)
    };
    for icm in [None, Some(one)] {
        let s = solved(tree(icm, None));
        assert_eq!(s.prices(&[act(1)]).unwrap(), None);
        assert_eq!(
            s.node_view(&[act(1)]).unwrap().worth,
            None,
            "the pot itself"
        );
    }
}

#[test]
fn browse_icm_check_only_runouts_reports_and_trust_use_the_same_loss() {
    use crate::rnr::{RnrCfvs, Trust};
    let tree = TreeConfig {
        starting_pot: 10.0,
        effective_stack: 20.0,
        oop: sizing(&[], &[]),
        ip: sizing(&[], &[]),
        add_allin: false,
        icm: Some(satellite(30.0)),
        ..TreeConfig::default()
    };
    let s = Solver::new(spot("AhKhQhJh", "AsAd", "KsKd", tree));
    let mut path = vec![PathStep::Action { index: 0 }; 2];
    let chance = s.node_view(&path).unwrap();
    let lines = s.report_lines();
    let root = s.node_view(&[]).unwrap();
    let runouts = s.runouts(&path).unwrap();
    // Both players play the board. A check-through returns the root stacks.
    let royal = runouts.rows.iter().find(|r| r.card == "Th").unwrap();
    // The split is worth the difference between staying at 25 and
    // giving up the pot to finish with 20, even without a single fold node.
    let saved = (ticket(25.0, 25.0, 30.0) - ticket(20.0, 30.0, 30.0)) as f32;
    assert_eq!(royal.ev, [Some(saved); 2]);
    path.push(PathStep::Card {
        card: royal.card.clone(),
    });
    let river = s.node_view(&path).unwrap();
    for p in 0..2 {
        assert_eq!(river.players[p].hands[0].ev, Some(saved));
        assert_eq!(s.exploit_view(&path, p).unwrap().avg_cur_ev, Some(saved));
        let ev = root.players[p].hands[0].ev.unwrap();
        assert_eq!(chance.players[p].hands[0].ev, Some(ev));
        for key in ["", "a0,a0"] {
            assert!((lines[key].players[p].ev - ev).abs() < 1e-4);
        }
        // the pot of ten takes the winner from 20 to 30 and the other to 20
        let worth = ticket(30.0, 20.0, 30.0) - ticket(20.0, 30.0, 30.0);
        assert!((root.worth.unwrap()[p] - worth).abs() < 1e-5);
        let line = &lines[""].players[p];
        let share = ev as f64 / (worth * line.eq.unwrap() as f64);
        assert!((line.eqr.unwrap() as f64 - share).abs() < 1e-3);
        assert!(lines["a0,a0"].players[p].eqr.is_none(), "no equity there");
    }

    assert!(s.realization_observations().is_err());

    // The trust dial takes root CFVs from either the CPU or GPU.
    let c = RnrCfvs {
        br_villain: vec![1.0],
        ev_hero: vec![-2.0],
        ev_hero_vs_read: vec![3.0],
        ..Default::default()
    };
    let r = s
        .readout_from(
            &Trust {
                trust: 0.5,
                villain: 0,
            },
            &c,
            0.0,
        )
        .unwrap();
    assert_eq!(r.hero_ev_vs_read, 3.0 + saved as f64);
    assert_eq!(r.hero_ev_vs_mixture, -2.0 + saved as f64);
    assert_eq!(r.villain_best_response_ev, 1.0 + saved as f64);
    assert_eq!(r.hero_worst_case_ev, None);
}

#[test]
fn browse_runouts_after_bet_call_use_the_new_put_for_each_seat() {
    // Bet five and call. Both players have now put ten in, including
    // their shares of the starting pot. The royal returns both to 25.
    let saved = (ticket(25.0, 25.0, 30.0) - ticket(15.0, 35.0, 30.0)) as f32;
    for (icm, side_gains, expected) in [
        (Some(satellite(30.0)), None, [saved; 2]),
        (
            None,
            Some(vec![vec![3.0, -3.0], vec![-7.0, 7.0]]),
            [17.0, 13.0],
        ),
    ] {
        let mut tree = TreeConfig {
            starting_pot: 10.0,
            effective_stack: 20.0,
            oop: sizing(&[], &[]),
            ip: sizing(&[], &[]),
            add_allin: false,
            icm,
            side_gains,
            ..TreeConfig::default()
        };
        tree.oop[1].bet = vec![BetSize::PotPct(50.0)];
        let s = Solver::new(spot("AhKhQhJh", "AsAd", "KsKd", tree));
        let path = [PathStep::Action { index: 1 }, PathStep::Action { index: 1 }];
        let chance = s.node_view(&path).unwrap();
        assert_eq!(chance.put, [10.0; 2]);
        let runouts = s.runouts(&path).unwrap();
        let royal = runouts.rows.iter().find(|r| r.card == "Th").unwrap();
        assert_eq!(royal.ev, expected.map(Some));
        let lines = s.report_lines();
        for p in 0..2 {
            let ev = chance.players[p].hands[0].ev.unwrap();
            assert!((lines["a1,a1"].players[p].ev - ev).abs() < 1e-4);
            assert!((s.exploit_view(&path, p).unwrap().avg_cur_ev.unwrap() - ev).abs() < 1e-5);
        }
    }
}

#[test]
fn browse_side_game_fold_is_zero_and_only_the_chips_are_raked() {
    for rake in [0.0, 0.05] {
        for side in [false, true] {
            let tree = TreeConfig {
                starting_pot: 10.0,
                effective_stack: 5.0,
                oop: sizing(&[], &[]),
                ip: sizing(&[], &[]),
                add_allin: true,
                rake_pct: rake,
                rake_cap: 2.0,
                side_gains: side.then(|| vec![vec![3.0, -3.0], vec![-3.0, 3.0]]),
                ..TreeConfig::default()
            };
            let s = Solver::new(spot("2c3d7h8sKh", "AsAd", "KsKd", tree));
            let path = [PathStep::Action { index: 1 }];
            let v = s.node_view(&path).unwrap();
            let ex = s.exploit_view(&path, 1).unwrap();
            let prize = if side { 3.0 } else { 0.0 };
            // Winning collects the side prize and avoids paying it.
            let want = vec![Some(0.0), Some(15.0 - (20.0 * rake) as f32 + 2.0 * prize)];
            assert_eq!(v.players[1].hands[0].evs.as_ref().unwrap(), &want);
            assert_eq!(ex.hands[0].evs.as_ref().unwrap(), &want);
            let lines = s.report_lines();
            assert_eq!(lines[""].players[1].eq, Some(1.0));
            // (the rake comes off the EV, not off what it is a share of)
            let worth = 10.0 + 2.0 * prize;
            let root = s.node_view(&[]).unwrap();
            assert_eq!(root.worth, side.then_some([worth as f64; 2]));
            let line = &lines[""].players[1];
            assert!((line.eqr.unwrap() - line.ev / worth).abs() < 1e-4);
            assert_eq!(s.realization_observations().is_err(), side);
            assert_eq!(lines["a1"].players[1].ev, want[1].unwrap() * 0.5);
            let why = s.bet_reasons(&path, Some(0), Some(1), &[0]).unwrap();
            assert_eq!(why.hands[0].gain, want[1]);
        }
    }
}

#[test]
fn browse_winner_take_all_matches_chip_ev_and_eqr() {
    let solve = |icm| {
        let tree = TreeConfig {
            starting_pot: 10.0,
            effective_stack: 20.0,
            add_allin: true,
            icm,
            ..TreeConfig::default()
        };
        let mut s = Solver::new(spot("2c3d7h8s", "AsAd,JsJd:0.61", "KsKd,QhQc", tree));
        for _ in 0..8 {
            s.iterate();
        }
        s
    };
    let chips = solve(None);
    let wta = solve(Some(PostflopIcm {
        payouts: vec![100.0, 0.0],
        ..satellite(30.0)
    }));
    let close = |x: Option<f32>, y: Option<f32>| {
        assert!(
            x == y || x.zip(y).is_some_and(|(a, b)| (a - b).abs() < 1e-5),
            "{x:?} vs {y:?}"
        );
    };
    let act = |index| PathStep::Action { index };
    for path in [vec![], vec![act(1)], vec![act(0), act(0)]] {
        let [a, b] = [&chips, &wta].map(|s| s.node_view(&path).unwrap());
        for p in 0..2 {
            for (x, y) in a.players[p].hands.iter().zip(&b.players[p].hands) {
                close(x.ev, y.ev);
                assert_eq!(x.strategy, y.strategy);
                for (&u, &v) in x.evs.iter().flatten().zip(y.evs.iter().flatten()) {
                    close(u, v);
                }
            }
            let [x, y] = [&chips, &wta].map(|s| s.exploit_view(&path, p).unwrap());
            close(x.avg_br_ev, y.avg_br_ev);
            close(x.avg_cur_ev, y.avg_cur_ev);
        }
    }
    let [a, b] = [&chips, &wta].map(|s| s.realization_observations().unwrap());
    assert!(!a.is_empty() && a.len() == b.len());
    for (x, y) in a.iter().zip(&b) {
        assert_eq!((x.player, x.class), (y.player, y.class));
        assert!((x.r_obs - y.r_obs).abs() < 1e-5);
    }
    let [a, b] = [&chips, &wta].map(|s| s.report_lines());
    assert!(a[""].players.iter().all(|p| p.eqr.is_some()));
    for (k, line) in a {
        for (x, y) in line.players.iter().zip(&b[&k].players) {
            assert!((x.ev - y.ev).abs() < 2e-4);
            assert_eq!(x.eqr, y.eqr);
        }
    }
}

#[test]
fn browse_readouts_leave_regrets_strategy_exploitability_and_least_loss_fit_unchanged() {
    use crate::{query::LockMode, store::Store};
    let tree = TreeConfig {
        starting_pot: 10.0,
        effective_stack: 20.0,
        add_allin: true,
        icm: Some(satellite(30.0)),
        ..TreeConfig::default()
    };
    let mut s = Solver::new(spot("2c3d7h8sKh", "AA,JJ,T9s", "KK,QQ,AcAh", tree));
    for _ in 0..12 {
        s.iterate();
    }
    let mut control = s.fork().unwrap();
    let path = [PathStep::Action { index: 1 }];
    s.node_view(&path).unwrap();
    s.exploit_view(&path, 1).unwrap();
    s.report_lines();
    assert_eq!(
        s.exploitability().to_bits(),
        control.exploitability().to_bits()
    );
    for x in [&mut s, &mut control] {
        x.lock_node(
            &path,
            LockMode::Fit {
                freqs: vec![0.4, 0.6],
            },
            "fit".into(),
        )
        .unwrap();
    }
    let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    let idx = s.walk_path(&path).unwrap().node_idx;
    assert_eq!(bits(&s.locks[&idx]), bits(&control.locks[&idx]));
    let data = |s: &Solver| {
        s.regrets
            .iter()
            .chain(&s.strat)
            .map(|a| match a {
                Store::F32(v) => bits(v.as_slice()),
                _ => unreachable!(),
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(data(&s), data(&control));
}

fn spot(board: &str, oop: &str, ip: &str, tree: TreeConfig) -> Arc<Spot> {
    Arc::new(
        Spot::new(SpotConfig {
            board: board.into(),
            range_oop: oop.into(),
            range_ip: ip.into(),
            tree,
        })
        .unwrap(),
    )
}

#[test]
fn winner_take_all_pays_chips() {
    let tree = TreeConfig {
        starting_pot: 12.0,
        effective_stack: 30.0,
        oop: sizing(&[50.0], &[100.0]),
        ip: sizing(&[33.0, 75.0], &[100.0]),
        add_allin: true,
        max_raises: 2,
        icm: Some(PostflopIcm {
            before_hand: None,
            payouts: vec![100.0],
            behind: Some(vec![30.0, 47.5]),
            others: vec![20.0, 15.0],
            field_groups: vec![FieldGroup {
                stack: 25.0,
                count: 4,
            }],
            bounties: None,
        }),
        ..TreeConfig::default()
    };
    let s = spot("Ks7d2c4h", "AA,KQ,76s", "QQ,AK,98s", tree);
    let icm = s.icm.as_ref().unwrap();
    let (mut folds, mut shows) = (0, 0);
    for (ni, node) in s.tree.nodes.iter().enumerate() {
        let close = |a: f32, b: f64| {
            assert!(
                (a as f64 - b).abs() < 1e-4,
                "node {ni}: icm {a} vs chips {b}"
            )
        };
        match node.kind {
            KIND_TERM_FOLD => {
                folds += 1;
                for p in 0..2 {
                    let chips = if node.player as usize == p {
                        node.t_lose
                    } else {
                        node.t_win
                    };
                    close(s.fold_payoff(ni as u32, node, p), chips);
                }
            }
            KIND_TERM_SHOWDOWN => {
                shows += 1;
                for p in 0..2 {
                    let (w, l, t) = s.showdown_payoffs(ni as u32, node, p);
                    close(w, node.t_win);
                    close(l, node.t_lose);
                    close(t, node.t_tie);
                }
            }
            _ => {}
        }
    }
    assert!(folds > 3 && shows > 3, "{folds} folds, {shows} showdowns");
    // Bigger stacks hold more of a winner-take-all prize.
    assert!(icm.start_equity[1] > icm.start_equity[0]);
}

#[test]
fn bad_icm_configs_are_rejected() {
    let base = PostflopIcm {
        before_hand: None,
        payouts: vec![50.0, 30.0, 20.0],
        behind: None,
        others: vec![10.0],
        field_groups: vec![],
        bounties: None,
    };
    assert!(base.validate(2, 20.0, 0.0).is_ok());
    assert!(base.validate(2, 20.0, 0.05).is_err());
    let short = PostflopIcm {
        behind: Some(vec![20.0, 15.0]),
        ..base.clone()
    };
    assert!(short.validate(2, 20.0, 0.0).is_err());
    let negative = PostflopIcm {
        payouts: vec![50.0, -1.0],
        ..base.clone()
    };
    assert!(negative.validate(2, 20.0, 0.0).is_err());
    let empty = PostflopIcm {
        others: vec![0.0],
        ..base.clone()
    };
    assert!(empty.validate(2, 20.0, 0.0).is_err());
    // Shorter behind stack strictly above effective leaves chips behind on all-in.
    let too_deep = PostflopIcm {
        behind: Some(vec![25.0, 40.0]),
        ..base.clone()
    };
    assert!(too_deep.validate(2, 20.0, 0.0).is_err());
    // Six places are rounding, not chips left behind; more than that is not.
    let rounded = PostflopIcm {
        behind: Some(vec![20.0 + 5e-7, 40.0]),
        ..base.clone()
    };
    assert!(rounded.validate(2, 20.0, 0.0).is_ok());
    let crumbs = PostflopIcm {
        behind: Some(vec![20.001, 40.0]),
        ..base.clone()
    };
    assert!(crumbs.validate(2, 20.0, 0.0).is_err());
    let matched = PostflopIcm {
        behind: Some(vec![20.0, 40.0]),
        ..base.clone()
    };
    assert!(matched.validate(2, 20.0, 0.0).is_ok());
    // Overflowing sums and group counts must be rejected cleanly.
    let huge_payouts = PostflopIcm {
        payouts: vec![1e308, 1e308],
        ..base.clone()
    };
    assert!(huge_payouts.validate(2, 20.0, 0.0).is_err());
    let huge_chips = PostflopIcm {
        others: vec![1e308, 1e308],
        ..base.clone()
    };
    assert!(huge_chips.validate(2, 20.0, 0.0).is_err());
    let huge_prize_plus_bounty = PostflopIcm {
        payouts: vec![1e308],
        bounties: Some(Bounties {
            start: 0.0,
            seats: vec![1e308, 0.0],
            elsewhere: 0.0,
            paid: 0.5,
        }),
        ..base.clone()
    };
    assert!(huge_prize_plus_bounty.validate(2, 20.0, 0.0).is_err());
    let huge_count = PostflopIcm {
        field_groups: vec![FieldGroup {
            stack: 10.0,
            count: usize::MAX,
        }],
        ..base.clone()
    };
    assert!(huge_count.validate(2, 20.0, 0.0).is_err());
    let overflow_merge = PostflopIcm {
        field_groups: vec![
            FieldGroup {
                stack: 10.0,
                count: usize::MAX,
            },
            FieldGroup {
                stack: 10.0,
                count: 1,
            },
        ],
        ..base
    };
    assert!(overflow_merge.validate(2, 20.0, 0.0).is_err());
}

/// IP's chance of calling OOP's river jam with its range, and the solve's
/// exploitability.
fn jam_call_rate(icm: Option<PostflopIcm>) -> (f64, f64) {
    let tree = TreeConfig {
        starting_pot: 10.0,
        effective_stack: 20.0,
        oop: sizing(&[], &[]),
        ip: sizing(&[], &[]),
        add_allin: true,
        icm,
        ..TreeConfig::default()
    };
    let s = spot(
        "AsKd7c4h2s",
        "AA,KK,77,QJs,JTs,T9s,98s,65s",
        "AQ,AJ,AT,KQ",
        tree,
    );
    let mut solver = Solver::new(s.clone());
    for _ in 0..1500 {
        solver.iterate();
    }
    let expl = solver.exploitability();
    // Root: OOP checks or jams; IP then calls or folds the jam.
    let tree = &s.tree;
    let root = &tree.nodes[0];
    let jam = (0..root.num_children as usize)
        .find(|&a| {
            matches!(
                tree.actions[root.actions_start as usize + a],
                crate::tree::Action::Bet(_)
            )
        })
        .unwrap();
    let facing = &tree.nodes[tree.children[root.children_start as usize + jam] as usize];
    let call = (0..facing.num_children as usize)
        .find(|&a| {
            matches!(
                tree.actions[facing.actions_start as usize + a],
                crate::tree::Action::Call(_)
            )
        })
        .unwrap();
    let nh = s.hands[1].len();
    let mut sigma = vec![0f32; facing.num_children as usize * nh];
    solver.solved_strategy_into(facing, &mut sigma);
    let (mut called, mut mass) = (0f64, 0f64);
    for (i, h) in s.hands[1].iter().enumerate() {
        called += h.weight as f64 * sigma[call * nh + i] as f64;
        mass += h.weight as f64;
    }
    (called / mass, expl)
}

#[test]
fn bubble_calls_tighter_than_chips() {
    let (chips, chip_expl) = jam_call_rate(None);
    // Three left, two paid, the third player covers neither: losing the
    // all-in busts on the bubble.
    let bubble = PostflopIcm {
        before_hand: None,
        payouts: vec![50.0, 50.0],
        behind: None,
        others: vec![30.0],
        field_groups: vec![],
        bounties: None,
    };
    let (icm, icm_expl) = jam_call_rate(Some(bubble));
    eprintln!("call rate vs river jam: chips {chips:.3} (expl {chip_expl:.4}), bubble {icm:.3} (expl {icm_expl:.4})");
    assert!(
        icm_expl.is_finite() && icm_expl < 0.05,
        "bubble exploitability {icm_expl}"
    );
    assert!(
        icm < chips - 0.05,
        "bubble call rate {icm} vs chips {chips}"
    );
}

#[test]
fn icm_saves_round_trip_under_their_own_magic() {
    let tree = TreeConfig {
        starting_pot: 10.0,
        effective_stack: 20.0,
        oop: sizing(&[], &[]),
        ip: sizing(&[], &[]),
        add_allin: true,
        icm: Some(PostflopIcm {
            before_hand: None,
            payouts: vec![50.0, 50.0],
            behind: Some(vec![20.0, 26.0]),
            others: vec![30.0],
            field_groups: vec![],
            bounties: None,
        }),
        ..TreeConfig::default()
    };
    let s = spot("AsKd7c4h2s", "AA,KK,QJs", "AQ,KQ", tree);
    let mut solver = Solver::new(s.clone());
    for _ in 0..20 {
        solver.iterate();
    }
    let dir = std::env::temp_dir().join(format!("gtopen-icm-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("icm.gto");
    let path = path.to_str().unwrap();
    solver.save(path).unwrap();
    assert!(std::fs::read(path).unwrap().starts_with(b"GTOSOLVE3\n"));
    let back = Solver::load(path).unwrap();
    assert_eq!(back.spot.config.tree.icm, s.config.tree.icm);
    assert!((back.exploitability() - solver.exploitability()).abs() < 1e-9);
    std::fs::remove_dir_all(&dir).ok();
}

/// A river jam between the short stack and the player who covers it, every
/// payoff counted by hand: the prizes, the bounty taken, what goes on the
/// winner's own head and a split pot, which knocks nobody out.
#[test]
fn a_bounty_goes_to_whoever_wins_the_stack() {
    let (pot, short, deep, field) = (10.0, 20.0, 32.0, 28.0);
    let payouts = vec![50.0, 30.0, 20.0];
    let bounties = Bounties {
        start: 0.0,
        seats: vec![12.0, 6.0],
        elsewhere: 4.0,
        paid: 0.5,
    };
    let s = spot(
        "AsKd7c4h2s",
        "AA,KK,QJs",
        "AQ,KQ",
        TreeConfig {
            starting_pot: pot,
            effective_stack: short,
            oop: sizing(&[50.0], &[]),
            ip: sizing(&[], &[]),
            add_allin: true,
            icm: Some(PostflopIcm {
                before_hand: None,
                payouts: payouts.clone(),
                behind: Some(vec![short, deep]),
                others: vec![field],
                field_groups: vec![],
                bounties: Some(bounties),
            }),
            ..TreeConfig::default()
        },
    );
    let icm = s.icm.as_ref().unwrap();
    let (chips, pool) = (pot + short + deep + field, 22.0);
    let scale = chips / (100.0 + pool);
    assert!((icm.scale - scale).abs() < 1e-12);
    let root = [short + pot / 2.0, deep + pot / 2.0];
    let prize = |stacks: [f64; 2], p: usize| {
        icm_after_hand(
            &root,
            &stacks,
            &[Group {
                stack: field,
                count: 1,
            }],
            &payouts,
        )
        .0[p]
    };
    let worth = |stacks: [f64; 2], cash: [f64; 2], p: usize| {
        let left = pool - cash[0] - cash[1];
        prize(stacks, p) + cash[p] + left * stacks[p] / chips
    };
    let change = |stacks, cash, p| (worth(stacks, cash, p) - worth(root, [0.0; 2], p)) * scale;
    let (mut jams, mut small, mut folds) = (0, 0, 0);
    for (ni, node) in s.tree.nodes.iter().enumerate() {
        let put = node.put;
        let won = |w: usize| {
            let mut x = [root[0] - put[0], root[1] - put[1]];
            x[w] += put[0] + put[1];
            x
        };
        let near = |a: f32, b: f64| assert!((a as f64 - b).abs() < 1e-5, "node {ni}: {a} vs {b}");
        match node.kind {
            KIND_TERM_SHOWDOWN => {
                let all_in = put[0] > root[0] - 1e-9;
                // OOP is the short stack: only its bounty can be taken
                let oop_out = if all_in { [0.0, 6.0] } else { [0.0; 2] };
                for p in 0..2 {
                    let (w, l, t) = s.showdown_payoffs(ni as u32, node, p);
                    let of = |winner: usize| {
                        change(won(winner), if winner == 1 { oop_out } else { [0.0; 2] }, p)
                    };
                    near(w, of(p));
                    near(l, of(1 - p));
                    near(t, 0.0);
                }
                if all_in {
                    jams += 1
                } else {
                    small += 1
                }
            }
            KIND_TERM_FOLD => {
                folds += 1;
                for p in 0..2 {
                    let w = 1 - node.player as usize;
                    near(
                        s.fold_payoff(ni as u32, node, p),
                        change(won(w), [0.0; 2], p),
                    );
                }
            }
            _ => {}
        }
    }
    assert!(jams > 0 && small > 0 && folds > 0, "{jams} {small} {folds}");
}

/// A player who covers a river jam needs less equity to call it when the
/// jammer has a bounty, and the game still solves. (How often they call
/// barely moves: that is set by what the jammer's bluffs risk.)
#[test]
fn a_bounty_lowers_the_price_of_calling_a_jam() {
    let icm = |bounties: Option<Bounties>| PostflopIcm {
        before_hand: None,
        payouts: vec![50.0, 30.0, 20.0],
        behind: Some(vec![20.0, 32.0]),
        others: vec![28.0],
        field_groups: vec![],
        bounties,
    };
    let bounties = Bounties {
        start: 0.0,
        seats: vec![30.0, 10.0],
        elsewhere: 10.0,
        paid: 0.5,
    };
    // the caller has 32 behind of a pot of 10, and the jam is for 20
    let price = |icm: &PostflopIcm| {
        let p = IcmPricer::new(icm, vec![25.0, 37.0]);
        let ip = |oop: f64, ip: f64| p.value_heads_up([oop, ip])[1];
        let (fold, win, lose) = (ip(30.0, 32.0), ip(0.0, 62.0), ip(50.0, 12.0));
        (fold - lose) / (win - lose)
    };
    let (without, with) = (price(&icm(None)), price(&icm(Some(bounties.clone()))));
    eprintln!("equity needed to call: payouts {without:.3}, with bounties {with:.3}");
    assert!(with < without - 0.05, "{with} vs {without}");
    let (called, expl) = jam_call_rate(Some(icm(Some(bounties))));
    assert!(expl.is_finite() && expl < 0.05, "exploitability {expl}");
    assert!(called > 0.0 && called < 1.0, "{called}");
}

#[test]
fn flop_prices_are_chips_for_one_prize_and_show_the_bounty() {
    let mut icm = PostflopIcm {
        before_hand: None,
        payouts: vec![100.0],
        behind: Some(vec![17.5, 24.0]),
        others: vec![20.0, 38.5],
        field_groups: vec![],
        bounties: None,
    };
    let (pot, stack) = (5.0, 17.5);
    for p in icm.flop_prices(pot, stack) {
        let want = [2.5, -2.5, 20.0, -20.0, 2.5 + 0.999 * 17.5];
        for (got, want) in p.iter().zip(want) {
            assert!((got - want).abs() < 1e-9, "{got} for {want}");
        }
    }
    // the short player can be knocked out, the deep one keeps 6.5 bb
    let heads = [10.0, 30.0];
    icm.payouts = vec![50.0, 30.0, 20.0];
    icm.bounties = Some(Bounties {
        start: 0.0,
        seats: heads.to_vec(),
        elsewhere: 60.0,
        paid: 1.0,
    });
    let chips = 17.5 + 24.0 + 5.0 + 20.0 + 38.5;
    let scale = chips / (100.0 + 100.0);
    let [short, deep] = icm.flop_prices(pot, stack);
    let jump = |p: [f64; 5]| (p[2] - p[4]) / scale;
    assert!(jump(short).abs() < 0.5, "nobody is out: {}", jump(short));
    let less_shared = heads[0] * (24.0 + 2.5 + 20.0) / chips;
    assert!(
        (jump(deep) - (heads[0] - less_shared)).abs() < 0.5,
        "the bounty, less its share by chips: {}",
        jump(deep)
    );
}

#[test]
fn hu_pko_fold_never_pays_bounty_for_micro_stack() {
    let (pot, short, deep, field) = (10.0, 0.005, 10_000.0, 500.0);
    let payouts = vec![50.0, 30.0, 20.0];
    let bounties = Bounties {
        start: 0.0,
        seats: vec![30.0, 10.0],
        elsewhere: 10.0,
        paid: 1.0,
    };
    let s = spot(
        "AsKd7c4h2s",
        "AA,KK,QJs",
        "AQ,KQ",
        TreeConfig {
            starting_pot: pot,
            effective_stack: short,
            oop: sizing(&[], &[]),
            ip: sizing(&[], &[]),
            add_allin: true,
            icm: Some(PostflopIcm {
                before_hand: None,
                payouts: payouts.clone(),
                behind: Some(vec![short, deep]),
                others: vec![field],
                field_groups: vec![],
                bounties: Some(bounties),
            }),
            ..TreeConfig::default()
        },
    );
    let root = [short + pot / 2.0, deep + pot / 2.0];
    let chips = pot + short + deep + field;
    let pool = 50.0;
    let scale = chips / (100.0 + pool);
    let group = [Group {
        stack: field,
        count: 1,
    }];
    let start = malmuth_harville_groups(&root, &group, &payouts).0;
    let start_worth = |p: usize| start[p] + pool * root[p] / chips;
    let (mut oop_folds, mut folds, mut allins) = (0, 0, 0);
    for (ni, node) in s.tree.nodes.iter().enumerate() {
        let put = node.put;
        let won = |w: usize| {
            let mut x = [root[0] - put[0], root[1] - put[1]];
            x[w] += put[0] + put[1];
            x
        };
        match node.kind {
            KIND_TERM_FOLD => {
                folds += 1;
                if node.player == 0 {
                    oop_folds += 1;
                }
                let w = 1 - node.player as usize;
                let stacks = won(w);
                let eq = icm_after_hand(&root, &stacks, &group, &payouts).0;
                for p in 0..2 {
                    // A fold never awards a bounty; the full pool is shared by chips.
                    let want = (eq[p] + pool * stacks[p] / chips - start_worth(p)) * scale;
                    let got = s.fold_payoff(ni as u32, node, p) as f64;
                    assert!(
                        (got - want).abs() < 1e-2,
                        "fold node {ni} p{p}: got {got} want {want}"
                    );
                }
            }
            KIND_TERM_SHOWDOWN if put[0] > root[0] - 1e-9 => {
                allins += 1;
                let stacks = won(1);
                let eq = icm_after_hand(&root, &stacks, &group, &payouts).0;
                let left = pool - 30.0;
                let want_ip = (eq[1] + 30.0 + left * stacks[1] / chips - start_worth(1)) * scale;
                let (win_ip, _, _) = s.showdown_payoffs(ni as u32, node, 1);
                assert!(
                    (win_ip as f64 - want_ip).abs() < 1e-2,
                    "all-in node {ni} IP win: got {win_ip} want {want_ip}"
                );
            }
            _ => {}
        }
    }
    assert!(
        oop_folds > 0 && folds > 0 && allins > 0,
        "{oop_folds} oop folds, {folds} folds, {allins} allins"
    );
}

#[test]
fn flop_prices_shallow_pko_behind_preserves_bounty_jump() {
    let (pot, deep_behind, short_behind, field) = (20.0, 60.0, 0.05, 40.0);
    let icm = PostflopIcm {
        before_hand: None,
        payouts: vec![50.0, 30.0, 20.0],
        behind: Some(vec![deep_behind, short_behind]),
        others: vec![field],
        field_groups: vec![],
        bounties: Some(Bounties {
            start: 0.0,
            seats: vec![10.0, 10.0],
            elsewhere: 10.0,
            paid: 0.5,
        }),
    };
    let chips = pot + deep_behind + short_behind + field;
    let scale = chips / (100.0 + 30.0);
    let [deep, short] = icm.flop_prices(pot, short_behind);
    assert!(
        deep[2] > deep[4],
        "expected positive bounty jump: win_all {} vs before {}",
        deep[2],
        deep[4]
    );
    let jump_deep = (deep[2] - deep[4]) / scale;
    let expected_jump = 5.0 * (1.0 - (deep_behind + pot + short_behind) / chips);
    assert!(
        (jump_deep - expected_jump).abs() < 0.05,
        "deep bounty jump {jump_deep} vs expected {expected_jump}"
    );
    let jump_short = (short[2] - short[4]) / scale;
    assert!(
        jump_short.abs() < 0.05,
        "short player cannot bust deep stack: {jump_short}"
    );
}

#[test]
fn repeating_decimal_stack_busts_and_pays_bounty() {
    // 5000 chips at 150/300 blinds after a 2 bb open: 14.666666666666668 bb.
    let (pot, short, deep, field) = (6.5, 5000.0 / 300.0 - 2.0, 30.0, 20.0);
    let payouts = vec![50.0, 30.0, 20.0];
    let bounties = Bounties {
        start: 0.0,
        seats: vec![12.0, 6.0],
        elsewhere: 4.0,
        paid: 0.5,
    };
    let s = spot(
        "AsKd7c4h2s",
        "AA,KK,QJs",
        "AQ,KQ",
        TreeConfig {
            starting_pot: pot,
            effective_stack: short,
            oop: sizing(&[], &[]),
            ip: sizing(&[], &[]),
            add_allin: true,
            icm: Some(PostflopIcm {
                before_hand: None,
                payouts: payouts.clone(),
                behind: Some(vec![short, deep]),
                others: vec![field],
                field_groups: vec![],
                bounties: Some(bounties),
            }),
            ..TreeConfig::default()
        },
    );
    let root = [short + pot / 2.0, deep + pot / 2.0];
    let chips = pot + short + deep + field;
    let pool = 22.0;
    let scale = chips / (100.0 + pool);
    let group = [Group {
        stack: field,
        count: 1,
    }];
    let start = malmuth_harville_groups(&root, &group, &payouts).0;
    let start_worth_ip = start[1] + pool * root[1] / chips;
    let (ni, node) = s
        .tree
        .nodes
        .iter()
        .enumerate()
        .find(|(_, n)| n.kind == KIND_TERM_SHOWDOWN && n.put[0] > root[0] - 1e-9)
        .expect("all-in showdown node");
    let after = [0.0, deep + pot + short];
    let eq = icm_after_hand(&root, &after, &group, &payouts).0;
    let want_with = (eq[1] + 6.0 + (pool - 6.0) * after[1] / chips - start_worth_ip) * scale;
    let want_without = (eq[1] + pool * after[1] / chips - start_worth_ip) * scale;
    let (win_ip, _, _) = s.showdown_payoffs(ni as u32, node, 1);
    assert!(
        (win_ip as f64 - want_with).abs() < 1e-4,
        "repeating-decimal all-in IP win: got {win_ip} want {want_with}"
    );
    assert!(
        (win_ip as f64 - want_without).abs() > 0.5,
        "bounty must not be dropped: {win_ip} vs no-bounty {want_without}"
    );
}

#[test]
fn lenient_load_accepts_pre_fix_mismatched_behind_while_strict_rejects() {
    let cfg = SpotConfig {
        board: "AsKd7c4h2s".into(),
        range_oop: "AA,KK".into(),
        range_ip: "AQ,KQ".into(),
        tree: TreeConfig {
            starting_pot: 10.0,
            effective_stack: 20.0,
            oop: sizing(&[], &[]),
            ip: sizing(&[], &[]),
            add_allin: true,
            icm: Some(PostflopIcm {
                before_hand: None,
                payouts: vec![50.0, 30.0, 20.0],
                behind: Some(vec![25.0, 40.0]),
                others: vec![15.0],
                field_groups: vec![],
                bounties: None,
            }),
            ..TreeConfig::default()
        },
    };
    assert!(Spot::new(cfg.clone()).is_err());
    assert!(Spot::new_lenient_with_limit(cfg, None).is_ok());
}

/// The page used to round `behind` to six places. A save written then, and a
/// spot it filled in, must price an all-in as the exact stacks do.
#[test]
fn a_stack_rounded_to_six_places_still_pays_the_bounty() {
    for short in [14.0 + 2.0 / 3.0, 14.0 + 1.0 / 3.0] {
        let spot_of = |behind: f64| SpotConfig {
            board: "AsKd7c4h2s".into(),
            range_oop: "AA,KK".into(),
            range_ip: "AQ,KQ".into(),
            tree: TreeConfig {
                starting_pot: 6.5,
                effective_stack: short,
                oop: sizing(&[], &[]),
                ip: sizing(&[], &[]),
                add_allin: true,
                icm: Some(PostflopIcm {
                    before_hand: None,
                    payouts: vec![50.0, 30.0, 20.0],
                    behind: Some(vec![behind, 30.0]),
                    others: vec![20.0],
                    field_groups: vec![],
                    bounties: Some(Bounties {
                        start: 0.0,
                        seats: vec![12.0, 6.0],
                        elsewhere: 4.0,
                        paid: 0.5,
                    }),
                }),
                ..TreeConfig::default()
            },
        };
        let rounded = (short * 1e6).round() / 1e6;
        assert_ne!(rounded, short);
        let exact = Spot::new(spot_of(short)).unwrap();
        for other in [
            Spot::new_lenient_with_limit(spot_of(rounded), None).unwrap(),
            Spot::new(spot_of(rounded)).unwrap(),
        ] {
            let (a, b) = (exact.icm.as_ref().unwrap(), other.icm.as_ref().unwrap());
            assert_eq!(a.win, b.win);
            assert_eq!(a.lose, b.lose);
        }
    }
}
