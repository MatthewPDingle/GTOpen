//! The seven-deuce prize of a pot between two players after the flop
//! (`TreeConfig.seven_deuce`).
use std::{collections::HashMap, sync::Arc};

use solver::{
    cfr::Solver,
    game::{Dealt, Spot, SpotConfig},
    seven_deuce::SevenDeucePrize,
    tree::{
        parse_sizes, StreetSizing, TreeConfig, KIND_ACTION, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN,
    },
    PathStep, Storage,
};

const PRIZE: SevenDeucePrize = SevenDeucePrize {
    gain: 25.0,
    pay: 5.0,
    suited: true,
};

/// Every hand of 7-2 in both ranges, and hands that share its cards.
const OOP: &str = "AA,QQ,99,77,22,AK,KQ,QJs,T8s,76s,A7s,A2s,72o,72s:0.5";
const IP: &str = "AK,KJ,QQ,TT,A9s,98s,55,87s,A7o,K2s,72o:0.7,72s";

fn spot(board: &str, ranges: [&str; 2], rake: f64, prize: Option<SevenDeucePrize>) -> SpotConfig {
    let street = StreetSizing {
        bet: parse_sizes("75").unwrap(),
        raise: parse_sizes("a").unwrap(),
        donk: vec![],
    };
    SpotConfig {
        board: board.into(),
        range_oop: ranges[0].into(),
        range_ip: ranges[1].into(),
        tree: TreeConfig {
            starting_pot: 10.0,
            effective_stack: 40.0,
            rake_pct: rake,
            rake_cap: 1.0,
            oop: [street.clone(), street.clone(), street.clone()],
            ip: [street.clone(), street.clone(), street],
            seven_deuce: prize,
            ..TreeConfig::default()
        },
    }
}

fn solved(c: SpotConfig, rounds: u32) -> Solver {
    let mut s = Solver::new(Arc::new(Spot::new(c).unwrap()));
    for _ in 0..rounds {
        s.iterate();
    }
    s.ensure_symmetric();
    s
}

fn evs(s: &Solver) -> [f64; 2] {
    let w = &s.spot.weights;
    [0, 1].map(|p: usize| {
        let v = s.traverse_avg(0, p, &w[1 - p], Dealt::default());
        let sum: f64 = (w[p].iter().zip(&v))
            .map(|(&w, &v)| w as f64 * v as f64)
            .sum();
        sum / s.pair_weight_sum()
    })
}

/// Every terminal, for both players, against each pair of hands priced on
/// its own: a 7-2 that wins alone gets the prize, whoever loses to one pays.
#[test]
fn terminals_match_a_count_of_every_pair() {
    for suited in [true, false] {
        let prize = SevenDeucePrize { suited, ..PRIZE };
        // 7-2 makes a pair, trips, a flush, a full house or nothing
        for board in ["Kh9d5c3hAs", "7h9d5c3hAs", "2h2d5c3hAs", "Kh9h5h3cAs"] {
            let s = Spot::new(spot(board, [OOP, IP], 0.05, Some(prize))).unwrap();
            let plain = Spot::new(spot(board, [OOP, IP], 0.05, None)).unwrap();
            let is = |p: usize, i: usize| {
                let h = &s.hands[p][i];
                let (a, b) = (h.c1.max(h.c2), h.c1.min(h.c2));
                a / 4 == 5 && b / 4 == 0 && (suited || a % 4 != b % 4)
            };
            let strength = [0, 1].map(|p: usize| -> HashMap<usize, u32> {
                let sorted = &s.river.get(&Dealt::default()).sorted[p];
                sorted.iter().map(|&(x, i)| (i as usize, x)).collect()
            });
            let mut seen = [0; 2];
            for (ni, node) in s.tree.nodes.iter().enumerate() {
                if ![KIND_TERM_FOLD, KIND_TERM_SHOWDOWN].contains(&node.kind) {
                    continue;
                }
                let at = ni as u32;
                for p in 0..2 {
                    // some reach for each hand, none for a few
                    let reach: Vec<f32> = (0..s.hands[1 - p].len())
                        .map(|j| ((j * 37 + ni * 11) % 10) as f32 / 10.0)
                        .collect();
                    let mut got = vec![0f32; s.hands[p].len()];
                    let mut chips = got.clone();
                    let fold = node.kind == KIND_TERM_FOLD;
                    seen[fold as usize] += 1;
                    if fold {
                        s.fold_values(at, node, p, &reach, &mut got);
                        plain.fold_values(at, node, p, &reach, &mut chips);
                    } else {
                        let d = Dealt::default();
                        s.showdown_values(at, node, &d, p, &reach, &mut got);
                        plain.showdown_values(at, node, &d, p, &reach, &mut chips);
                    }
                    for i in 0..got.len() {
                        let mut want = chips[i] as f64;
                        for (j, &r) in reach.iter().enumerate() {
                            if s.hands[p][i].mask & s.hands[1 - p][j].mask != 0 {
                                continue;
                            }
                            let (mine, theirs) = (strength[p][&i], strength[1 - p][&j]);
                            let winner = match fold {
                                true => Some(1 - node.player as usize),
                                false if mine > theirs => Some(p),
                                false if mine < theirs => Some(1 - p),
                                false => None,
                            };
                            if winner == Some(p) && is(p, i) {
                                want += r as f64 * prize.gain;
                            } else if winner == Some(1 - p) && is(1 - p, j) {
                                want -= r as f64 * prize.pay;
                            }
                        }
                        assert!(
                            (got[i] as f64 - want).abs() < 1e-4 * (1.0 + want.abs()),
                            "{board}, node {ni}, player {p}, hand {i}: {} and {want}",
                            got[i]
                        );
                    }
                }
            }
            assert!(seen[0] > 5 && seen[1] > 5, "{seen:?}");
        }
    }
}

/// With a prize to win, 7-2 stops giving up; the players who folded before
/// the flop bring money in, the two on the flop only pass it on.
#[test]
fn seven_deuce_plays_for_its_prize_and_the_money_adds_up() {
    let board = "Kh9d5c3h";
    let at = |gain: f64, pay: f64| SevenDeucePrize {
        gain,
        pay,
        suited: true,
    };
    let plain = solved(spot(board, [OOP, IP], 0.0, None), 400);
    let alone = solved(spot(board, [OOP, IP], 0.0, Some(at(5.0, 5.0))), 400);
    let table = solved(spot(board, [OOP, IP], 0.0, Some(at(25.0, 5.0))), 400);
    for s in [&plain, &alone, &table] {
        let gap = s.exploitability();
        assert!(gap > -1e-4 && gap < 0.1, "{gap} bb");
    }
    let sum = |s: &Solver| evs(s).iter().sum::<f64>();
    assert!(sum(&plain).abs() < 1e-3 && sum(&alone).abs() < 1e-3);
    // 20 bb come from the others each time a 7-2 wins
    let wins = sum(&table) / 20.0;
    assert!((0.02..0.2).contains(&wins), "{wins}");

    // what 7-2 makes of the pot when only the first player can hold it
    let one = |prize| {
        let ranges = [OOP, "AK,KJ,QQ,TT,A9s,98s,55,87s,A7o,K2s"];
        solved(spot(board, ranges, 0.0, prize), 400)
    };
    let worth = |prize: Option<SevenDeucePrize>| {
        let s = one(prize);
        let v = s.node_view(&[]).unwrap();
        let hands = v.players[0].hands.iter();
        let (mut sum, mut n) = (0.0, 0.0);
        for h in hands.filter(|h| h.c1.max(h.c2) / 4 == 5 && h.c1.min(h.c2) / 4 == 0) {
            sum += h.ev.unwrap() as f64;
            n += 1.0;
        }
        sum / n
    };
    let (a, b, c) = (
        worth(None),
        worth(Some(at(5.0, 5.0))),
        worth(Some(at(25.0, 5.0))),
    );
    eprintln!("7-2 makes {a:.2}, {b:.2} and {c:.2} bb");
    assert!(b > a + 0.1 && c > b + 1.5, "{a}, {b} and {c} bb");

    // rake is taken from the chips alone
    let raked = solved(spot(board, [OOP, IP], 0.5, Some(at(5.0, 5.0))), 60);
    assert!((sum(&raked) + 1.0).abs() < 2e-3, "{}", sum(&raked));
}

#[test]
fn a_prize_nobody_can_win_changes_nothing() {
    let ranges = ["AA,QQ,AK,76s,A2s", "KK,JJ,AQ,87s,72s"];
    let offsuit = SevenDeucePrize {
        suited: false,
        ..PRIZE
    };
    let a = solved(spot("Kh9d5c3h", ranges, 0.0, None), 40);
    let b = solved(spot("Kh9d5c3h", ranges, 0.0, Some(offsuit)), 40);
    assert!(!b.spot.prize.as_ref().unwrap().in_play());
    for (i, node) in a.spot.tree.nodes.iter().enumerate() {
        if node.kind == KIND_ACTION {
            let at = i as u32;
            assert_eq!(a.average_strategy(at, node), b.average_strategy(at, node));
        }
    }
    assert_eq!(evs(&a), evs(&b));
}

/// One card of each group alike by suit gives what every card gives.
#[test]
fn suits_that_are_alike_are_solved_once() {
    let ranges = ["AA,99,AK,76s,72o", "KK,JJ,AQ,72"];
    let mut c = spot("9h9d5c", ranges, 0.0, Some(PRIZE));
    c.tree.effective_stack = 8.0;
    let of = |iso: bool| {
        let mut s = Solver::new(Arc::new(Spot::new(c.clone()).unwrap()));
        s.use_isomorphism = iso;
        for _ in 0..60 {
            s.iterate();
        }
        s.ensure_symmetric();
        (evs(&s), s.exploitability())
    };
    let ((a, ga), (b, gb)) = (of(true), of(false));
    assert!((ga - gb).abs() < 1e-3, "{ga} and {gb}");
    for p in 0..2 {
        assert!((a[p] - b[p]).abs() < 1e-3, "{a:?} and {b:?}");
    }
}

#[test]
fn saves_and_what_is_refused() {
    let mut s = solved(spot("Kh9d5c3h", [OOP, IP], 0.05, Some(PRIZE)), 20);
    let path = std::env::temp_dir().join(format!("gtopen-72-{}.gto", std::process::id()));
    let name = path.to_str().unwrap();
    s.save(name).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"GTOSOLVE6\n"));
    assert!(solver::save::known_magic(&bytes[..10]));
    let mut back = Solver::load_with_storage(name, Storage::F32).unwrap();
    s.save_small(name, None).unwrap();
    assert!(std::fs::read(&path).unwrap().starts_with(b"GTOSOLVEX\n"));
    let small = Solver::load(name).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(small.spot.config.tree.seven_deuce, Some(PRIZE));
    let (was, now) = (evs(&s), evs(&small));
    assert!(
        (0..2).all(|p| (now[p] - was[p]).abs() < 5e-3),
        "{now:?} vs {was:?}"
    );
    assert_eq!(back.spot.config.tree.seven_deuce, Some(PRIZE));
    s.iterate();
    back.iterate();
    s.ensure_symmetric();
    back.ensure_symmetric();
    assert_eq!(evs(&s), evs(&back));

    // the usual rule is left out, and a spot without the prize has no key
    let json = |c: SpotConfig| serde_json::to_string(&c).unwrap();
    let text = json(spot("Kh9d5c3h", [OOP, IP], 0.0, Some(PRIZE)));
    assert!(
        text.contains(r#""seven_deuce":{"gain":25.0,"pay":5.0}"#),
        "{text}"
    );
    assert!(!json(spot("Kh9d5c3h", [OOP, IP], 0.0, None)).contains("seven_deuce"));
    assert!(serde_json::from_str::<SevenDeucePrize>(r#"{"gain":5,"pay":5,"each":1}"#).is_err());

    let refused = |c: SpotConfig| Spot::new(c).err().unwrap();
    for (gain, pay) in [
        (0.0, 0.0),
        (-5.0, 0.0),
        (f64::NAN, 1.0),
        (5.0, 6.0),
        (5.0, -1.0),
        (5.0, f64::NAN),
    ] {
        let prize = SevenDeucePrize {
            gain,
            pay,
            suited: true,
        };
        let e = refused(spot("Kh9d5c3h", [OOP, IP], 0.0, Some(prize)));
        assert!(e.contains("seven-deuce"), "{e}");
    }
    let mut both = spot("Kh9d5c3h", [OOP, IP], 0.0, Some(PRIZE));
    both.tree.icm = serde_json::from_str(r#"{"payouts":[50,30,20],"others":[20]}"#).unwrap();
    assert!(refused(both).contains("ICM"));

    // another prize is another game: no solve starts from the other's answer
    let from = s.warm_source();
    let other = SevenDeucePrize { gain: 5.0, ..PRIZE };
    let next = |prize| {
        let c = spot("Kh9d5c3h", [OOP, IP], 0.05, prize);
        Solver::new(Arc::new(Spot::new(c).unwrap())).can_warm_start(&from)
    };
    assert!(next(Some(PRIZE)).is_ok());
    assert!(next(Some(other)).unwrap_err().contains("side games"));
    assert!(next(None).is_err());
}

/// Range EV of what a view shows for one player.
fn shown(hands: &[solver::query::HandView]) -> f64 {
    let (mut sum, mut n) = (0.0, 0.0);
    for h in hands.iter().filter(|h| h.reach > 0.0 && h.valid > 0.0) {
        let m = h.reach as f64 * h.valid as f64;
        sum += m * h.ev.unwrap() as f64;
        n += m;
    }
    sum / n
}

/// How often the other player holds 7-2 beside a hand of player `p`.
fn against_it(s: &Solver, reach: [&[f32]; 2], p: usize) -> f64 {
    let (mut held, mut n) = (0.0, 0.0);
    for (i, a) in s.spot.hands[p].iter().enumerate() {
        for (j, b) in s.spot.hands[1 - p].iter().enumerate() {
            if a.mask & b.mask == 0 {
                let w = reach[p][i] as f64 * reach[1 - p][j] as f64;
                n += w;
                if b.c1.max(b.c2) / 4 == 5 && b.c1.min(b.c2) / 4 == 0 {
                    held += w;
                }
            }
        }
    }
    held / n
}

/// The numbers Browse shows count from giving up, which pays every 7-2 of the
/// other player: the two ranges' EVs add up to the pot, what the folded
/// players bring in, and that.
#[test]
fn a_decision_shows_values_with_the_prize_in_them() {
    let s = solved(spot("Kh9d5c3hAs", [OOP, IP], 0.0, Some(PRIZE)), 200);
    let v = s.node_view(&[PathStep::Action { index: 0 }]).unwrap();
    let reach = [0, 1].map(|p: usize| -> Vec<f32> {
        let hands = v.players[p].hands.iter();
        hands.map(|h| h.reach).collect()
    });
    let reach = [&reach[0][..], &reach[1][..]];
    let total: f64 = (0..2)
        .map(|p| shown(&v.players[p].hands) - PRIZE.pay * against_it(&s, reach, p))
        .sum();
    // the pot, and what the folded players add when a 7-2 wins it
    assert!(total > 10.0 && total < 14.0, "{total}");
}

/// A fold hands the pot over, and the prize with it when the other player
/// holds 7-2. That is what every EV is counted from, so a fold reads 0.
#[test]
fn a_fold_reads_zero() {
    fn walk(s: &Solver, path: &mut Vec<PathStep>, folds: &mut usize) {
        let v = s.node_view(path).unwrap();
        if v.node_type != "action" {
            return;
        }
        let p = v.player.unwrap() as usize;
        if v.actions[0].kind == "fold" {
            let best = s.exploit_view(path, p).unwrap();
            for (h, b) in v.players[p].hands.iter().zip(&best.hands) {
                let evs = [&h.evs, &b.evs].map(|e| e.as_ref().unwrap()[0]);
                if h.valid > 0.0 {
                    assert_eq!(evs, [Some(0.0); 2], "{} after {path:?}", h.combo);
                    *folds += 1;
                }
            }
        }
        for index in 0..v.actions.len() {
            path.push(PathStep::Action { index });
            walk(s, path, folds);
            path.pop();
        }
    }
    let even = SevenDeucePrize { gain: 5.0, ..PRIZE };
    for (prize, pot) in [(PRIZE, 10.0), (even, 10.0), (PRIZE, 7.3)] {
        let mut c = spot("Kh9d5c3hAs", [OOP, IP], 0.05, Some(prize));
        c.tree.starting_pot = pot;
        let s = solved(c, 40);
        let mut folds = 0;
        walk(&s, &mut Vec::new(), &mut folds);
        assert!(folds > 200, "{folds}");
    }
}

/// Nobody can bet and QQ beats all of the other range: 6 JJ and 12 offsuit
/// 7-2. It wins the pot of 10, and is spared the 5 bb a 7-2 would get.
#[test]
fn every_view_counts_from_the_same_loss() {
    let quiet = |board: &str| {
        let mut c = spot(board, ["QQ", "JJ,72o"], 0.0, Some(PRIZE));
        for street in c.tree.oop.iter_mut().chain(&mut c.tree.ip) {
            street.bet.clear();
        }
        c
    };
    let s = solved(quiet("Kh9d5c3hAs"), 1);
    let want = [10.0 + 5.0 * 12.0 / 18.0, 0.0];
    let v = s.node_view(&[]).unwrap();
    let line = &s.report_lines()[""];
    for p in 0..2 {
        let best = s.exploit_view(&[], p).unwrap().avg_br_ev.unwrap() as f64;
        for got in [shown(&v.players[p].hands), best, line.players[p].ev as f64] {
            assert!((got - want[p]).abs() < 1e-4, "player {p}: {got}");
        }
        assert!(line.players[p].eq.is_some() && line.players[p].eqr.is_none());
    }
    assert!(s.realization_observations().is_err());

    // the river cards, each beside the same view opened on that card
    let s = solved(quiet("Kh9d5c3h"), 1);
    let mut path = vec![PathStep::Action { index: 0 }; 2];
    for row in s.runouts(&path).unwrap().rows {
        path.push(PathStep::Card {
            card: row.card.clone(),
        });
        let v = s.node_view(&path).unwrap();
        for p in 0..2 {
            let (got, want) = (row.ev[p].unwrap() as f64, shown(&v.players[p].hands));
            assert!((got - want).abs() < 1e-4, "{}: {got} and {want}", row.card);
        }
        path.pop();
    }
}

/// The trust readout is in Browse's units, and names no worst case: what one
/// player makes is not what the other leaves of the pot.
#[test]
fn trust_reads_in_the_same_units() {
    let mut s = solved(spot("Kh9d5c3hAs", [OOP, IP], 0.0, Some(PRIZE)), 60);
    let folder = solver::query::PostflopStats {
        contextual_betting: None,
        cbet: [60.0, 55.0, 50.0],
        fold_to_bet: [70.0, 70.0, 75.0],
        fold_to_pot: None,
        raise_bet: 0.0,
        donk: 30.0,
        bet_size: "min".into(),
        lead: None,
        stab: None,
        bet_pct: None,
    };
    s.lock_profile(1, &folder, None).unwrap();
    s.set_trust(Some(1.0)).unwrap();
    for _ in 0..40 {
        s.iterate();
    }
    let r = s.trust_readout().unwrap();
    let browse = shown(&s.node_view(&[]).unwrap().players[0].hands);
    assert!((r.hero_ev_vs_read - browse).abs() < 1e-3, "{r:?}, {browse}");
    assert_eq!(r.hero_worst_case_ev, None);
}
