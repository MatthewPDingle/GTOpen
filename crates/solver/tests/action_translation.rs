//! Action translation on solved trees: what a bet the tree does not have is
//! answered with, what the answers are worth, and how much a best reply wins
//! off them, against rounding to the nearest size. `--nocapture` prints the
//! numbers.

use std::sync::{atomic::AtomicBool, Arc};

use solver::{
    action_translation::{PotBefore, TranslatedReply},
    game::Dealt,
    icm::postflop::PostflopIcm,
    query::{ActionView, HandView, NodeView, PlayerView},
    reasons::PLAYED,
    seven_deuce::SevenDeucePrize,
    tree::{parse_sizes, Action, StreetSizing, TreeConfig, KIND_ACTION, KIND_CHANCE, SENTINEL},
    PathStep, RunOptions, Solver, Spot, SpotConfig, Storage,
};

/// What the pot pays.
#[derive(Clone, Copy, Debug)]
enum Money {
    Chips,
    /// 5% of the pot, `cap` chips at most (0: no cap).
    Raked {
        cap: f64,
    },
    /// The prizes of a tournament with two more players in it.
    Prizes,
    /// Additive side game (e.g. Stand-Up / Squid, 20 bb swing).
    SideGame,
    /// Seven-deuce bounty (10 bb when winning with 72).
    SevenDeuce,
}

/// A spot whose bettor has the menu under test. They act first, or last after a
/// check; with `raising` they raise a bet of a third of the pot instead.
#[derive(Clone, Copy)]
struct Game {
    board: &'static str,
    ranges: [&'static str; 2],
    stack: f64,
    bettor: usize,
    raising: bool,
    /// What the other player may raise a bet to. With nothing here they never
    /// bet either.
    raise: &'static str,
    /// Bets on the river of a turn spot.
    river: &'static str,
    money: Money,
}

const POT: f64 = 20.0;
/// Where a solve stops, % of the pot.
const SOLVED: f64 = 0.005;

const WIDE: [&str; 2] = [
    "22+,A2s+,K5s+,Q8s+,J8s+,T8s+,97s+,87s,76s,65s,54s,A8o+,KTo+,QTo+,JTo",
    "22+,A2s+,K2s+,Q6s+,J7s+,T7s+,96s+,86s+,75s+,65s,54s,A2o+,K9o+,Q9o+,J9o+,T9o",
];
const TIGHT: [&str; 2] = [
    "77+,A9s+,A5s,A4s,KTs+,QTs+,JTs,T9s,98s,AJo+,KQo",
    "55+,A2s+,K9s+,Q9s+,J9s+,T8s+,97s+,87s,76s,ATo+,KJo+",
];
/// Dry, wet, paired, with a flush, with a straight, and low.
const RIVERS: [(&str, [&str; 2]); 6] = [
    ("Kh9s4c7d2h", WIDE),
    ("Qs8h3d5cJc", TIGHT),
    ("TdTc6h3sAd", WIDE),
    ("Ah8h5c2dJh", WIDE),
    ("9c8d6s5hKd", TIGHT),
    ("7h5d3c2sQh", WIDE),
];

const RIVER: Game = Game {
    board: RIVERS[0].0,
    ranges: WIDE,
    stack: 180.0,
    bettor: 0,
    raising: false,
    raise: "75",
    river: "",
    money: Money::Chips,
};

fn step(index: usize) -> PathStep {
    PathStep::Action { index }
}

fn then(line: &[PathStep], index: usize) -> Vec<PathStep> {
    let mut line = line.to_vec();
    line.push(step(index));
    line
}

impl Game {
    /// The river of `RIVERS`, or another board with its ranges.
    fn on(self, (board, ranges): (&'static str, [&'static str; 2]), bettor: usize) -> Game {
        Game {
            board,
            ranges,
            bettor,
            ..self
        }
    }

    /// The steps to the bettor's decision.
    fn line(&self) -> Vec<PathStep> {
        match (self.bettor, self.raising) {
            (0, false) => vec![],
            (_, false) => vec![step(0)],
            (0, true) => vec![step(0), step(1)],
            (_, true) => vec![step(1)],
        }
    }

    fn build(&self, menu: &str) -> Solver {
        let sizing = |bet: &str, raise: &str| StreetSizing {
            bet: parse_sizes(bet).unwrap(),
            raise: parse_sizes(raise).unwrap(),
            donk: vec![],
        };
        let street = self.board.len() / 2 - 3;
        let mut sizes: [[StreetSizing; 3]; 2] = Default::default();
        let (bettor, other) = (self.bettor, 1 - self.bettor);
        if self.raising {
            sizes[bettor][street] = sizing("", menu);
            sizes[other][street] = sizing("33", self.raise);
        } else {
            sizes[bettor][street] = sizing(menu, self.raise);
            // who acts last may bet after a check too
            let passive = bettor == 1 || self.raise.is_empty();
            let bets = if passive { "" } else { "75" };
            sizes[other][street] = sizing(bets, self.raise);
        }
        if street == 1 {
            for player in &mut sizes {
                player[2] = sizing(self.river, "");
            }
        }
        let [oop, ip] = sizes;
        let (rake_pct, rake_cap) = match self.money {
            Money::Raked { cap } => (0.05, cap),
            _ => (0.0, 0.0),
        };
        let icm = matches!(self.money, Money::Prizes).then(|| PostflopIcm {
            payouts: vec![50.0, 30.0, 20.0],
            behind: None,
            others: vec![120.0, 250.0],
            field_groups: vec![],
            bounties: None,
        });
        let side_gains = matches!(self.money, Money::SideGame)
            .then(|| vec![vec![10.0, -10.0], vec![-10.0, 10.0]]);
        let seven_deuce = matches!(self.money, Money::SevenDeuce).then(|| SevenDeucePrize {
            gain: 10.0,
            pay: 10.0,
            suited: false,
        });
        let spot = Spot::new(SpotConfig {
            board: self.board.into(),
            range_oop: self.ranges[0].into(),
            range_ip: self.ranges[1].into(),
            tree: TreeConfig {
                starting_pot: POT,
                effective_stack: self.stack,
                rake_pct,
                rake_cap,
                icm,
                side_gains,
                seven_deuce,
                oop,
                ip,
                max_raises: 1,
                ..Default::default()
            },
        });
        Solver::new(Arc::new(spot.unwrap()))
    }

    fn solve_to(&self, menu: &str, target: f64) -> Solver {
        let mut solver = self.build(menu);
        let options = RunOptions {
            max_iterations: 8000,
            target_exploit_pct: target,
            check_every: 50,
        };
        let end = solver.run(&options, &AtomicBool::new(false), |_| {});
        assert!(end.exploit_pct_pot <= target, "{menu}: {end:?}");
        solver.ensure_symmetric();
        solver
    }

    fn solve(&self, menu: &str) -> Solver {
        self.solve_to(menu, SOLVED)
    }
}

/// The place of a bet or raise to `to` among a decision's actions.
fn bet_at(solver: &Solver, line: &[PathStep], to: f64) -> usize {
    let actions = solver.node_view(line).unwrap().actions;
    let is = |a: &ActionView| matches!(a.kind.as_str(), "bet" | "raise");
    let found = actions
        .iter()
        .position(|a| is(a) && (a.amount - to).abs() < 1e-6);
    found.unwrap_or_else(|| panic!("no bet of {to} in {actions:?}"))
}

/// One player's play at a decision, an action's hands one after the other.
fn play(hands: &[HandView]) -> Vec<f32> {
    let mixes: Vec<&Vec<f32>> = hands.iter().map(|h| h.strategy.as_ref().unwrap()).collect();
    (0..mixes[0].len())
        .flat_map(|a| mixes.iter().map(move |m| m[a]))
        .collect()
}

/// What a player's range wins, in pairs of hands: reach x valid x EV.
fn range_ev(hands: &[HandView]) -> (f64, f64) {
    hands.iter().fold((0.0, 0.0), |(ev, pairs), h| {
        let w = h.reach as f64 * h.valid as f64;
        (ev + w * h.ev.unwrap_or(0.0) as f64, pairs + w)
    })
}

fn assert_near(what: &str, got: f64, want: f64, off: f64) {
    assert!((got - want).abs() <= off, "{what}: {got} is not {want}");
}

// ------------------------------------------------------------- the answer --

#[test]
fn a_size_of_the_tree_gives_the_trees_own_answer() {
    for bettor in [0, 1] {
        let game = RIVER.on(RIVERS[0], bettor);
        let solver = game.solve("33 100");
        for share in [0.33, 1.0] {
            let to = share * POT;
            let index = bet_at(&solver, &game.line(), to);
            let reply = solver.translated_node_view(&game.line(), to).unwrap();
            let own = solver.node_view(&then(&game.line(), index)).unwrap();
            let bet = &reply.bet;
            assert_eq!((bet.translation.a, bet.translation.p_a), (index, 1.0));
            assert_eq!((bet.translation.b, bet.nearest), (index, index));
            assert_eq!(reply.freqs, reply.nearest_freqs);
            assert_eq!(
                (reply.board, reply.street, reply.pot),
                (own.board, 2, own.pot)
            );
            for (got, want) in reply.actions.iter().zip(&own.actions) {
                assert_eq!((&got.kind, &got.label), (&want.kind, &want.label));
                assert_near("amount", got.amount, want.amount, 1e-9);
            }
            for (player, (got, want)) in reply.players.iter().zip(&own.players).enumerate() {
                for (got, want) in got.hands.iter().zip(&want.hands) {
                    assert_eq!(got.combo, want.combo);
                    assert_eq!((got.reach, got.valid), (want.reach, want.valid));
                    assert_eq!((got.eq, &got.strategy), (want.eq, &want.strategy));
                    let near = |a: Option<f32>, b: Option<f32>| match (a, b) {
                        (Some(a), Some(b)) => assert_near("EV", a as f64, b as f64, 2e-4),
                        (a, b) => assert_eq!(a, b),
                    };
                    near(got.ev, want.ev);
                    assert_eq!(got.evs.is_some(), player != bettor);
                    let evs = got.evs.iter().flatten().zip(want.evs.iter().flatten());
                    evs.for_each(|(a, b)| near(*a, *b));
                }
            }
        }
    }
}

/// Every kind of bet: tiny, between two sizes, all-in, over the largest size, a
/// raise, with and without cards to come. Each hand's answers add up to 1, its
/// EV is its answers' EVs by how often it gives them, and both players
/// together have the real pot.
#[test]
fn answers_add_up_to_one_and_both_players_to_the_pot() {
    let turn = Game {
        board: "Ks9s4h7h",
        ranges: TIGHT,
        stack: 90.0,
        river: "75",
        ..RIVER
    };
    let raising = Game {
        raising: true,
        stack: 380.0,
        ..RIVER
    };
    let short = Game {
        stack: 50.0,
        ..RIVER
    };
    let games: [(Game, &str, &[f64]); 4] = [
        (RIVER, "33 100", &[0.5, 2.0, 10.0, 13.0, 19.9, 35.0, 180.0]),
        (raising, "50 150", &[21.0, 38.0, 50.0, 390.0]),
        (short, "50 a", &[1.0, 20.0, 45.0, 50.0, 70.0]),
        (turn, "33 100", &[1.0, 13.0, 60.0, 90.0]),
    ];
    for (game, menu, amounts) in games {
        for bettor in [0, 1] {
            let game = Game { bettor, ..game };
            let solver = game.solve_to(menu, if game.board.len() == 8 { 0.3 } else { 0.02 });
            for &to in amounts {
                let at = format!("{} {menu} player {bettor} to {to}", game.board);
                let reply = solver.translated_node_view(&game.line(), to).unwrap();
                let t = &reply.bet.translation;
                assert_near(&at, t.p_a + t.p_b, 1.0, 1e-12);
                for freqs in [&reply.freqs, &reply.nearest_freqs] {
                    assert_near(&at, freqs.iter().sum(), 1.0, 1e-6);
                }
                let kinds: Vec<&str> = reply.actions.iter().map(|a| a.kind.as_str()).collect();
                assert_eq!(kinds[..2], ["fold", "call"], "{at}");
                assert!(kinds[2..].iter().all(|k| *k == "raise"), "{at}: {kinds:?}");
                let amounts: Vec<f64> = reply.actions[1..].iter().map(|a| a.amount).collect();
                assert!(amounts.windows(2).all(|w| w[0] < w[1]), "{at}: {amounts:?}");
                assert_near(&at, amounts[0], reply.bet.amount, 0.0);

                assert_eq!(reply.player as usize, 1 - bettor);
                for h in &reply.players[1 - bettor].hands {
                    let (mix, evs) = (h.strategy.as_ref().unwrap(), h.evs.as_ref().unwrap());
                    let all: f64 = mix.iter().map(|&x| x as f64).sum();
                    assert_near(&at, all, 1.0, 1e-6);
                    assert!(mix.iter().all(|x| (0.0..=1.0).contains(x)), "{at}: {mix:?}");
                    let Some(ev) = h.ev else {
                        assert!(evs.iter().all(Option::is_none), "{at}");
                        continue;
                    };
                    assert_near(&at, evs[0].unwrap() as f64, 0.0, 1e-5);
                    let by_mix = mix.iter().zip(evs).map(|(m, v)| m * v.unwrap());
                    assert_near(&at, by_mix.sum::<f32>() as f64, ev as f64, 1e-3);
                }
                let [(first, pairs), (last, same)] = [0, 1].map(|p| {
                    let (ev, pairs) = range_ev(&reply.players[p].hands);
                    (ev / pairs, pairs)
                });
                assert_near(&at, pairs / same, 1.0, 1e-5);
                assert_near(&at, first + last, reply.pot, 1e-4 * reply.pot);
            }
        }
    }
}

/// On the river a fold and a call are worth what they are at the real price: a
/// tree that has the bet, with the same range making it and the same answers,
/// gives the same EVs. For a tiny bet, between two sizes and over the largest,
/// whatever the rake or additive side game (`side_gains`, `seven_deuce`). With
/// tournament ICM payouts it is close up to the largest size.
#[test]
fn a_call_that_ends_the_hand_is_paid_at_the_real_price() {
    for money in [
        Money::Chips,
        Money::Raked { cap: 0.0 },
        Money::Raked { cap: 2.0 },
        Money::Prizes,
        Money::SideGame,
        Money::SevenDeuce,
    ] {
        for bettor in [0, 1] {
            let game = Game {
                raise: "",
                bettor,
                money,
                // Include 72o in both ranges so seven-deuce actually fires
                ranges: if matches!(money, Money::SevenDeuce) {
                    ["AA,72o,66", "JJ,72o,99"]
                } else {
                    RIVER.ranges
                },
                ..RIVER
            };
            let solver = game.solve_to("33 100", 0.1);
            for share in [15.0, 50.0, 65.0, 90.0, 150.0, 400.0] {
                let off = match money {
                    Money::Prizes if share > 100.0 => continue,
                    Money::Prizes => 0.1,
                    _ => 1e-3,
                };
                let to = share / 100.0 * POT;
                let reply = solver.translated_node_view(&game.line(), to).unwrap();
                let mut real = game.build(&format!("33 100 {share}"));
                let index = bet_at(&real, &game.line(), to);
                // the hands that make this bet: so many of each, the rest check
                let bets = &reply.players[bettor].hands;
                let most = bets.iter().fold(0f32, |m, h| m.max(h.reach / h.weight));
                let n = bets.len();
                let actions = real.node_view(&game.line()).unwrap().actions.len();
                let mut makes = vec![0f32; actions * n];
                for (i, h) in bets.iter().enumerate() {
                    makes[index * n + i] = h.reach / h.weight / most;
                    makes[i] = 1.0 - makes[index * n + i];
                }
                let line = then(&game.line(), index);
                let nodes = [&game.line(), &line].map(|l| real.walk_path(l).unwrap().node_idx);
                real.locks.insert(nodes[0], makes);
                real.locks
                    .insert(nodes[1], play(&reply.players[1 - bettor].hands));

                let want = real.node_view(&line).unwrap();
                for (got, want) in reply.players.iter().zip(&want.players) {
                    for (got, want) in got.hands.iter().zip(&want.hands) {
                        let evs = got.evs.iter().flatten().zip(want.evs.iter().flatten());
                        for (a, b) in evs.chain([(&got.ev, &want.ev)]) {
                            let what = format!("{money:?}, {} at {share}%", got.combo);
                            assert_near(&what, a.unwrap() as f64, b.unwrap() as f64, off);
                        }
                    }
                }
            }
        }
    }
}

/// Between two sizes the raises are those of a tree that has the bet, whatever
/// the menu asks for: shares of the pot, multiples, mixed rules that cross in
/// rank order, min-raise clamping transitions, and threshold snaps to all-in.
#[test]
fn raises_are_the_ones_a_tree_with_the_bet_offers() {
    for (menu, raise, stack, shares) in [
        ("33 100", "75", 180.0, &[45.0, 65.0, 85.0][..]),
        ("33 100", "3x", 180.0, &[45.0, 65.0, 85.0][..]),
        ("33 100", "50 120", 400.0, &[45.0, 65.0, 85.0][..]),
        ("33 100", "2.5x a", 180.0, &[45.0, 65.0, 85.0][..]),
        ("33 100", "10 20", 180.0, &[45.0, 65.0, 85.0][..]),
        ("33 100", "50 100 a", 75.0, &[45.0, 65.0, 85.0][..]),
        ("33 100", "60", 62.0, &[45.0, 65.0, 85.0][..]),
        // piecewise-linear min-raise transition and dedupe transition (H2)
        ("33 100", "25 50", 180.0, &[50.0, 75.0][..]),
        ("33 100", "25 30", 180.0, &[50.0, 80.0][..]),
        // mixed PrevMult + PotPct crossing rank order between side 0 and side 1 (H2)
        ("25 150", "2.5x 50", 400.0, &[75.0, 100.0][..]),
    ] {
        let game = Game {
            raise,
            stack,
            ..RIVER
        };
        // the amounts alone: nothing has to be solved
        let tree = game.build(menu);
        for &share in shares {
            let to = share / 100.0 * POT;
            let real = game.build(&format!("{menu} {share}"));
            let index = bet_at(&real, &game.line(), to);
            let want = real.node_view(&then(&game.line(), index)).unwrap().actions;
            let got = tree.translated_node_view(&game.line(), to).unwrap().actions;
            let what = format!("{menu} / {raise} against {share}%: {got:?}, not {want:?}");
            assert_eq!(got.len(), want.len(), "{what}");
            for (a, b) in got.iter().zip(&want) {
                assert_eq!((&a.kind, &a.label), (&b.kind, &b.label), "{what}");
                assert!((a.amount - b.amount).abs() < 1e-6, "{what}");
            }
        }
    }
}

/// Regression checks for audit findings H1 and H2:
/// - F32 DCFR decay dust on an unplayed size must not be amplified to full
///   range weight (must match U16 storage).
/// - When multiple raises snap to all-in on a larger real bet (`add_allin = false`),
///   `jam` prices behind the largest raise, not the smallest.
#[test]
fn unplayed_f32_size_is_skipped_and_multi_raise_jam_uses_largest() {
    // 1. H1: F32 vs U16 range parity when one bet size is effectively unplayed
    let spot_cfg = SpotConfig {
        board: "KcQd8h5s2c".into(),
        range_oop: "AA,66".into(),
        range_ip: "JJ".into(),
        tree: TreeConfig {
            starting_pot: POT,
            effective_stack: 180.0,
            oop: [
                StreetSizing::default(),
                StreetSizing::default(),
                StreetSizing {
                    bet: parse_sizes("33 100").unwrap(),
                    raise: vec![],
                    donk: vec![],
                },
            ],
            ip: Default::default(),
            max_raises: 1,
            ..Default::default()
        },
    };
    let spot = Arc::new(Spot::new(spot_cfg).unwrap());
    let mut f32_solver = Solver::with_storage(spot.clone(), Storage::F32);
    let mut u16_solver = Solver::with_storage(spot, Storage::Compressed);
    // Lock 33% bet to tiny 1e-9 decay dust on AA only while 100% bet is played heavily
    let nh = f32_solver.spot.hands[0].len();
    let mut lock = vec![0f32; 3 * nh];
    for i in 0..nh {
        let is_aa = solver::cards::combo_to_string(
            f32_solver.spot.hands[0][i].c1,
            f32_solver.spot.hands[0][i].c2,
        )
        .starts_with('A');
        if is_aa {
            // Only AA has 1e-9 dust on 33% (index 1); 66 has 0
            lock[i] = 0.0;
            lock[nh + i] = 1e-9;
            lock[2 * nh + i] = 1.0 - 1e-9;
        } else {
            lock[i] = 0.5;
            lock[nh + i] = 0.0;
            lock[2 * nh + i] = 0.5;
        }
    }
    f32_solver.locks.insert(0, lock.clone());
    u16_solver.locks.insert(0, lock);
    for s in [&mut f32_solver, &mut u16_solver] {
        let opts = RunOptions {
            max_iterations: 200,
            target_exploit_pct: 0.01,
            check_every: 50,
        };
        s.run(&opts, &AtomicBool::new(false), |_| {});
        s.ensure_symmetric();
    }
    let rf = f32_solver.translated_node_view(&[], 13.0).unwrap();
    let ru = u16_solver.translated_node_view(&[], 13.0).unwrap();
    // Both must exclude the unplayed 33% dust: AA/66 reach ratio stays 2:1 (from 100% bet)
    for (hf, hu) in rf.players[0].hands.iter().zip(&ru.players[0].hands) {
        assert_near(&hf.combo, hf.reach as f64, hu.reach as f64, 1e-4);
    }
    let aa_r = rf.players[0]
        .hands
        .iter()
        .find(|h| h.combo.starts_with('A'))
        .unwrap()
        .reach as f64;
    let six_r = rf.players[0]
        .hands
        .iter()
        .find(|h| h.combo.starts_with('6'))
        .unwrap()
        .reach as f64;
    assert_near("AA:66 ratio excludes 33% dust", aa_r / six_r, 2.0, 1e-4);

    // 2. H2: Multiple raises snapping into jam (add_allin = false, threshold = 0.85)
    let spot2 = Spot::new(SpotConfig {
        board: "Kh9s4c7d2h".into(),
        range_oop: "AA,KK".into(),
        range_ip: "JJ,65s".into(),
        tree: TreeConfig {
            starting_pot: POT,
            effective_stack: 100.0,
            add_allin: false,
            allin_threshold: 0.85,
            oop: [
                StreetSizing::default(),
                StreetSizing::default(),
                StreetSizing {
                    bet: parse_sizes("33 a").unwrap(),
                    raise: vec![],
                    donk: vec![],
                },
            ],
            ip: [
                StreetSizing::default(),
                StreetSizing::default(),
                StreetSizing {
                    bet: vec![],
                    raise: parse_sizes("50 120").unwrap(),
                    donk: vec![],
                },
            ],
            max_raises: 1,
            ..Default::default()
        },
    })
    .unwrap();
    let mut s2 = Solver::new(Arc::new(spot2));
    // Lock OOP to bet 33% (never all-in) so side 0 alone supplies the bettor range,
    // and lock OOP to always CALL IP's 50% raise (idx 2) and always FOLD to IP's 120% raise (idx 3)
    let nh_oop = s2.spot.hands[0].len();
    let mut bet33_only = vec![0f32; 3 * nh_oop];
    bet33_only[..nh_oop].fill(0.5);
    bet33_only[nh_oop..2 * nh_oop].fill(0.5);
    s2.locks.insert(0, bet33_only);
    let n_50 = s2.walk_path(&[step(1), step(2)]).unwrap().node_idx;
    let n_120 = s2.walk_path(&[step(1), step(3)]).unwrap().node_idx;
    let mut always_call = vec![0f32; 2 * nh_oop];
    always_call[nh_oop..].fill(1.0);
    let mut always_fold = vec![0f32; 2 * nh_oop];
    always_fold[..nh_oop].fill(1.0);
    s2.locks.insert(n_50, always_call);
    s2.locks.insert(n_120, always_fold);
    let opts = RunOptions {
        max_iterations: 200,
        target_exploit_pct: 0.05,
        check_every: 50,
    };
    s2.run(&opts, &AtomicBool::new(false), |_| {});
    s2.ensure_symmetric();
    let r2 = s2.translated_node_view(&[], 40.0).unwrap();
    // Against Bet 40 into 20 (stack 100), both 50% (90) and 120% (160) snap to jam 100
    assert_eq!(r2.actions.len(), 3);
    assert_eq!(r2.actions[2].kind, "raise");
    assert_near("jam amount", r2.actions[2].amount, 100.0, 1e-6);
    // Because jam prices behind the largest raise (idx 3 = 120%, where OOP always folds),
    // IP's pure bluff 65s wins the full table pot (60.0) on jam rather than losing to AA/KK
    let bluff = r2.players[1]
        .hands
        .iter()
        .find(|h| h.combo.starts_with('6'))
        .unwrap();
    let jam_ev = bluff.evs.as_ref().unwrap()[2].unwrap() as f64;
    assert_near("jam EV uses 120% raise not 50%", jam_ev, r2.pot, 1e-3);
    let (ev0, p0) = range_ev(&r2.players[0].hands);
    let (ev1, p1) = range_ev(&r2.players[1].hands);
    assert_near("pot sum", ev0 / p0 + ev1 / p1, r2.pot, 1e-3 * r2.pot);
}

/// A tiny bet is answered with the bets after a check and the raises of the
/// smallest size. Those come off two menus: each keeps its share of the pot.
#[test]
fn against_a_tiny_bet_every_raise_keeps_its_size() {
    for (raise, shares) in [
        ("75", vec![0.75]),
        ("50", vec![0.5, 0.75]),
        ("50 120", vec![0.5, 0.75, 1.2]),
        // to 19.8 against 6.6, in a pot of 33.2 after the call
        ("3x", vec![13.2 / 33.2, 0.75]),
    ] {
        let game = Game { raise, ..RIVER };
        let tree = game.build("33 100");
        let reply = tree.translated_node_view(&[], 2.0).unwrap();
        let raises: Vec<f64> = reply.actions[2..].iter().map(|a| a.amount).collect();
        assert_eq!(raises.len(), shares.len(), "{raise}: {raises:?}");
        for (to, share) in raises.iter().zip(shares) {
            // 24 in the pot after the call of 2
            assert_near(raise, *to, 2.0 + share * 24.0, 1e-9);
        }
    }
}

/// More than the stack is all-in. Where the tree has the all-in it is read as
/// that. Where it has nothing near nobody can raise it, and what raises the
/// tree's largest bet calls.
#[test]
fn an_all_in_is_the_trees_own_or_over_its_menu() {
    let short = Game {
        stack: 50.0,
        ..RIVER
    };
    let tree = short.build("50 a");
    for to in [50.0, 70.0] {
        let bet = tree.translated_action(&[], to).unwrap();
        assert_eq!((bet.amount, bet.nearest), (50.0, 2));
        assert_eq!((bet.translation.a, bet.translation.p_a), (2, 1.0));
    }

    let solver = RIVER.solve_to("33 100", 0.02);
    let largest = solver.node_view(&[step(2)]).unwrap();
    for to in [180.0, 5000.0] {
        let reply = solver.translated_node_view(&[], to).unwrap();
        let kinds: Vec<&str> = reply.actions.iter().map(|a| a.kind.as_str()).collect();
        assert_eq!(kinds, ["fold", "call"]);
        assert_eq!((reply.bet.amount, reply.actions[1].amount), (180.0, 180.0));
        // nine pots, read as one
        assert_eq!((reply.bet.size, reply.bet.sizes), (9.0, [1.0, 1.0]));
        for (mixed, near) in reply.freqs.iter().zip(&reply.nearest_freqs) {
            assert_near("the size itself", *mixed, *near, 1e-6);
        }
        for (h, own) in reply.players[1].hands.iter().zip(&largest.players[1].hands) {
            let (mix, own) = (h.strategy.as_ref().unwrap(), own.strategy.as_ref().unwrap());
            assert_near(&h.combo, mix[1] as f64, 1.0 - own[0] as f64, 1e-6);
        }
    }
}

#[test]
fn what_is_no_bet_on_the_tree_is_refused() {
    let tree = RIVER.build("33 100");
    // the last is a bet, but one too small to tell from a check
    for to in [f64::NAN, f64::INFINITY, -5.0, 0.0, 1e-9] {
        assert!(tree.translated_action(&[], to).is_err(), "{to}");
        assert!(tree.translated_node_view(&[], to).is_err(), "{to}");
    }
    let least = tree.translated_node_view(&[], 1e-6).unwrap();
    assert!(least.bet.translation.p_a > 0.999 && least.bet.translation.p_b > 0.0);
    // the hand is over there, or nobody can raise any more
    for line in [vec![step(0), step(0)], vec![step(1), step(2)]] {
        assert!(tree.translated_node_view(&line, 100.0).is_err(), "{line:?}");
    }
    assert!(tree.pot_before(&[step(0), step(0)]).is_err());
}

/// On a board where two suits stand for each other, a river card and its twin
/// give the same answers with the suits changed over.
#[test]
fn a_twin_card_gives_the_twin_answer() {
    let game = Game {
        board: "Ks9s4h7h",
        ranges: TIGHT,
        stack: 90.0,
        river: "33 100",
        ..RIVER
    };
    let solver = game.solve_to("50", 0.3);
    assert!(solver.spot.suit_perms.len() > 1, "clubs and diamonds");
    let turned = |combo: &str| -> String {
        let suit = |c| match c {
            'c' => 'd',
            'd' => 'c',
            other => other,
        };
        combo.chars().map(suit).collect()
    };
    let same = |a: &str, b: &str| a == b || a[..2] == b[2..] && a[2..] == b[..2];
    let reply = |card: &str| -> TranslatedReply {
        let card = PathStep::Card { card: card.into() };
        let line = [step(0), step(0), card];
        solver.translated_node_view(&line, 0.65 * POT).unwrap()
    };
    let (club, diamond) = (reply("2c"), reply("2d"));
    assert_eq!((club.board.len(), club.street), (5, 2));
    assert_eq!(club.bet.translation, diamond.bet.translation);
    for p in 0..2 {
        for h in &club.players[p].hands {
            let twin = turned(&h.combo);
            let hands = &diamond.players[p].hands;
            let twin = hands.iter().find(|t| same(&t.combo, &twin)).unwrap();
            let near = |a: Option<f32>, b: Option<f32>| {
                assert_eq!(a.is_some(), b.is_some(), "{}", h.combo);
                let (a, b) = (a.unwrap_or(0.0) as f64, b.unwrap_or(0.0) as f64);
                assert_near(&h.combo, a, b, 1e-3);
            };
            near(Some(h.reach), Some(twin.reach));
            near(h.eq, twin.eq);
            near(h.ev, twin.ev);
            let mixes = h.strategy.iter().flatten();
            let mixes = mixes.zip(twin.strategy.iter().flatten());
            mixes.for_each(|(a, b)| near(Some(*a), Some(*b)));
            let evs = h.evs.iter().flatten().zip(twin.evs.iter().flatten());
            evs.for_each(|(a, b)| near(*a, *b));
        }
    }
}

/// After a translated street the tree's pot is not the table's: the size
/// carries over, not the chips.
#[test]
fn a_size_carries_over_to_the_trees_own_pot() {
    let raising = Game {
        raising: true,
        stack: 380.0,
        ..RIVER
    };
    let tree = raising.build("50 150");
    let line = raising.line();
    let own = tree.pot_before(&line).unwrap();
    assert_near("pot", own.pot, 26.6, 1e-12);
    assert_near("facing", own.facing, 6.6, 1e-12);
    // a raise of the pot at a table with other chips, and here
    let table = PotBefore {
        pot: 75.0,
        mine: 0.0,
        facing: 25.0,
    };
    assert_near("size", table.size(125.0), 1.0, 1e-12);
    let to = own.amount(table.size(125.0));
    assert_near("to", to, 6.6 + 33.2, 1e-12);
    let bet = tree.translated_action(&line, to).unwrap();
    assert_near("size", bet.size, 1.0, 1e-12);
    assert_eq!((bet.player, bet.sizes), (0, [0.5, 1.5]));
}

// -------------------------------------------------- what a best reply wins --

/// What player `p` wins with a best reply to the other's play, in chips of the
/// pot.
fn best_reply(solver: &Solver, p: usize) -> f64 {
    let weights = &solver.spot.weights;
    let values = solver.traverse_br(0, p, &weights[1 - p], Dealt::default());
    let sum: f64 = weights[p]
        .iter()
        .zip(&values)
        .map(|(&w, &v)| w as f64 * v as f64)
        .sum();
    sum / solver.pair_weight_sum() + POT / 2.0
}

/// Locks everything `q` plays in `from` into `to`, a tree with one bet more.
fn copy_play(from: &Solver, to: &mut Solver, q: usize, i: u32, j: u32) {
    let (small, big) = (from.spot.clone(), to.spot.clone());
    let (small, big) = (&small.tree, &big.tree);
    let (n, m) = (&small.nodes[i as usize], &big.nodes[j as usize]);
    let child = |tree: &solver::tree::Tree, start: u32, k: usize| tree.children[start as usize + k];
    assert_eq!((n.kind, n.player), (m.kind, m.player));
    match n.kind {
        KIND_CHANCE => {
            for card in 0..52 {
                let next = child(small, n.children_start, card);
                if next != SENTINEL {
                    copy_play(from, to, q, next, child(big, m.children_start, card));
                }
            }
        }
        KIND_ACTION => {
            if n.player as usize == q {
                assert_eq!(n.num_children, m.num_children);
                to.locks.insert(j, from.average_strategy(i, n));
            }
            let theirs = &big.actions[m.actions_start as usize..][..m.num_children as usize];
            for a in 0..n.num_children as usize {
                let action = small.actions[n.actions_start as usize + a];
                let same = |b: &Action| match (action, *b) {
                    (Action::Bet(x), Action::Bet(y)) | (Action::Raise(x), Action::Raise(y)) => {
                        (x - y).abs() < 1e-6
                    }
                    (x, y) => x == y,
                };
                let b = theirs.iter().position(same).unwrap();
                let next = child(big, m.children_start, b);
                copy_play(from, to, q, child(small, n.children_start, a), next);
            }
        }
        _ => {}
    }
}

/// What a best reply wins over the value of the game, % of the pot, when a bet
/// the other player's tree does not have is on the table too, and that player
/// answers it as to the nearest size, as to the one size it is read as most,
/// and by both weights.
struct Leaks {
    nearest: f64,
    likelier: f64,
    mixed: f64,
    /// How far a call's EV is from its EV in the solved game with the bet, % of
    /// the pot on average over the range: rounded, and by both weights. Nothing
    /// where that solve hardly bets the size, and any range could be there.
    call_off: Option<[f64; 2]>,
}

/// `solver` has the menu, and the table a bet of `share` as well. The other
/// player keeps to the tree everywhere else. Both games are solved to `SOLVED`,
/// so the numbers are good to about that.
fn leaks(game: &Game, solver: &Solver, menu: &str, share: f64) -> Leaks {
    let (p, q) = (game.bettor, 1 - game.bettor);
    let line = game.line();
    let real = game.solve(&format!("{menu} {share}"));
    let to = solver.pot_before(&line).unwrap().amount(share / 100.0);
    let at_bet = then(&line, bet_at(&real, &line, to));
    let reply = solver.translated_node_view(&line, to).unwrap();
    let offered = real.node_view(&at_bet).unwrap().actions;
    assert_eq!(reply.actions.len(), offered.len());
    for (a, b) in reply.actions.iter().zip(&offered) {
        assert!(a.kind == b.kind && (a.amount - b.amount).abs() < 1e-6);
    }
    // the game's value to the bettor, between what the two best replies leave
    let value = (best_reply(&real, p) + POT - best_reply(&real, q)) / 2.0;
    let mut table = Solver::new(real.spot.clone());
    copy_play(solver, &mut table, q, 0, 0);
    let answer = real.walk_path(&at_bet).unwrap().node_idx;
    let mut won = |mix: Vec<f32>| {
        table.locks.insert(answer, mix);
        (best_reply(&table, p) - value) / POT * 100.0
    };
    // the answer to one size of the tree, in the table's answers: under the
    // smallest size a check is among them, and has no fold
    let as_to = |index: usize| -> Vec<f32> {
        let view: NodeView = solver.node_view(&then(&line, index)).unwrap();
        let hands = &view.players[q].hands;
        let n = hands.len();
        match view.player {
            None => (0..reply.actions.len() * n)
                .map(|i| f32::from(i / n == 1))
                .collect(),
            Some(_) if view.actions[0].kind == "check" => [vec![0.0; n], play(hands)].concat(),
            Some(_) => {
                let mut mix = play(hands);
                // against an all-in there is no raise
                mix.resize(reply.actions.len() * n, 0.0);
                mix
            }
        }
    };
    let truth = real.node_view(&at_bet).unwrap();
    let rounded = solver.node_view(&then(&line, reply.bet.nearest)).unwrap();
    let call_off = |players: &[PlayerView; 2]| -> f64 {
        let hands = players[q].hands.iter().zip(&truth.players[q].hands);
        let (off, all) = hands.fold((0.0, 0.0), |(off, all), (h, real)| {
            let [ev, want] = [h, real].map(|h| h.evs.as_ref().unwrap()[1].unwrap_or(0.0));
            (off + real.reach * (ev - want).abs(), all + real.reach)
        });
        (off / all) as f64 / POT * 100.0
    };
    let played = real.translated_action(&line, to).unwrap().freqs[0] >= PLAYED as f64;
    Leaks {
        call_off: played.then(|| [&rounded.players, &reply.players].map(call_off)),
        nearest: won(as_to(reply.bet.nearest)),
        likelier: won(as_to(reply.bet.translation.likelier())),
        mixed: won(play(&reply.players[q].hands)),
    }
}

/// Arithmetic means and the worst of a group of spots.
#[derive(Default)]
struct Group {
    n: usize,
    sum: [f64; 3],
    worst: [f64; 3],
    /// Where a best reply wins less off the mapping than off rounding.
    lower: usize,
    /// The sums of `Leaks::call_off`, and of how many.
    off: [f64; 2],
    priced: usize,
}

impl Group {
    fn add(&mut self, l: &Leaks) {
        self.n += 1;
        self.lower += usize::from(l.mixed < l.nearest);
        // where the two are level, by no more than the solves are off by
        assert!(l.mixed < l.nearest + SOLVED, "{} {}", l.mixed, l.nearest);
        for (i, x) in [l.nearest, l.likelier, l.mixed].into_iter().enumerate() {
            self.sum[i] += x;
            self.worst[i] = self.worst[i].max(x);
        }
        if let Some(off) = l.call_off {
            self.priced += 1;
            self.off = [0, 1].map(|i| self.off[i] + off[i]);
        }
    }

    /// The mean errors of a call's EV, rounded and by both weights.
    fn call_off(&self) -> [f64; 2] {
        self.off.map(|x| x / self.priced as f64)
    }

    fn mean(&self) -> [f64; 3] {
        self.sum.map(|x| x / self.n as f64)
    }

    /// Prints the group, and asks that the mapping gives away less than a
    /// quarter of what rounding does.
    fn report(&self, name: &str) {
        let [near, likelier, mixed] = self.mean();
        let [worst_near, _, worst_mixed] = self.worst;
        let [off_near, off_mixed] = self.call_off();
        println!(
            "{name:<32} {:>3} spots | a best reply wins, mean: nearest {near:.3}%, one size \
             {likelier:.3}%, pseudo-harmonic {mixed:.3}% | worst: {worst_near:.3}%, \
             {worst_mixed:.3}% | lower in {} | EV of a call off by {off_near:.1}%, \
             {off_mixed:.1}% ({} spots)",
            self.n, self.lower, self.priced
        );
        assert!(mixed < near / 4.0 && worst_mixed < worst_near / 4.0);
    }
}

/// Every river of `RIVERS` with either player betting.
fn rivers(game: Game, menus: &[(&str, &[f64])]) -> Group {
    let mut group = Group::default();
    for river in RIVERS {
        for bettor in [0, 1] {
            let game = game.on(river, bettor);
            for (menu, shares) in menus {
                let solver = game.solve(menu);
                for &share in *shares {
                    group.add(&leaks(&game, &solver, menu, share));
                }
            }
        }
    }
    group
}

/// Aces and sixes against jacks on K Q 8 5 2: the aces always win and the sixes
/// never do. Against a pot-size bet the jacks call half the time, and a six
/// that bets two thirds of the pot into that answer wins what the jacks fold
/// too much: `(B - x) / (1 + B)` pots. The mapping leaves it nothing.
#[test]
fn against_aces_or_nothing_the_numbers_are_known() {
    let game = Game {
        board: "KcQd8h5s2c",
        ranges: ["AA,66", "JJ"],
        raise: "",
        ..RIVER
    };
    let solver = game.solve("33 100");
    for share in [67.0, 75.0, 80.0, 90.0] {
        let l = leaks(&game, &solver, "33 100", share);
        println!(
            "aces or nothing, {share}% into 33|100: nearest {:6.3}%, pseudo-harmonic {:6.3}%",
            l.nearest, l.mixed
        );
        // half of the bettor's hands are sixes
        let want = (100.0 - share) / 2.0 / 2.0;
        assert_near("rounding", l.nearest, want, 0.02);
        assert_near("the mapping", l.mixed, 0.0, 0.02);
    }
}

#[test]
fn between_two_bets_rounding_gives_more_away() {
    let shares = [40.0, 50.0, 60.0, 70.0, 80.0, 90.0];
    let group = rivers(RIVER, &[("33 100", &shares), ("25 100", &shares)]);
    group.report("river, between two bets");
    // it is the mix that helps, not a better place to round at
    let [near, likelier, _] = group.mean();
    assert!(likelier > near * 0.9);
    let [off_near, off_mixed] = group.call_off();
    assert!(off_mixed < off_near);
}

#[test]
fn under_the_smallest_bet_rounding_gives_more_away() {
    let group = rivers(RIVER, &[("33 100", &[10.0, 20.0, 30.0])]);
    group.report("river, under the smallest bet");
}

#[test]
fn up_to_an_all_in_rounding_gives_more_away() {
    let short = Game {
        stack: 50.0,
        ..RIVER
    };
    let group = rivers(short, &[("50 a", &[100.0, 150.0, 200.0])]);
    group.report("river, between a bet and all-in");
}

#[test]
fn between_two_raises_rounding_gives_more_away() {
    let raising = Game {
        raising: true,
        stack: 380.0,
        ..RIVER
    };
    let group = rivers(raising, &[("50 150", &[75.0, 100.0, 125.0])]);
    group.report("river, between two raises");
}

/// A raise smaller than the smallest raise in the tree blends Call (A = 0,
/// which continues 100%) with the smallest raise: verifies exploitability
/// honestly against nearest-raise rounding (M2).
#[test]
fn under_the_smallest_raise_exploitability() {
    let raising = Game {
        raising: true,
        stack: 380.0,
        ..RIVER
    };
    let mut group = Group::default();
    for river in RIVERS {
        for bettor in [0, 1] {
            let game = raising.on(river, bettor);
            let solver = game.solve("100");
            // 33% and 60% pot-after-call raises under a 100% smallest raise
            for share in [33.0, 60.0] {
                let l = leaks(&game, &solver, "100", share);
                group.n += 1;
                group.lower += usize::from(l.mixed < l.nearest);
                for (i, x) in [l.nearest, l.likelier, l.mixed].into_iter().enumerate() {
                    group.sum[i] += x;
                    group.worst[i] = group.worst[i].max(x);
                }
            }
        }
    }
    let [near, likelier, mixed] = group.mean();
    let [worst_near, _, worst_mixed] = group.worst;
    println!(
        "{:<32} {:>3} spots | a best reply wins, mean: nearest {near:.3}%, one size \
         {likelier:.3}%, pseudo-harmonic {mixed:.3}% | worst: {worst_near:.3}%, \
         {worst_mixed:.3}% | lower in {}",
        "river, under smallest raise", group.n, group.lower
    );
    // Call anchor over-defends slightly vs MDF, but still beats nearest rounding
    assert!(mixed < near, "mixed {mixed:.3}% vs nearest {near:.3}%");
}

/// A turn whose river is checked down: cards to come, including a two-tone
/// board with suit symmetry (`Ks9s4h7h`, `c <-> d`).
#[test]
fn on_the_turn_rounding_gives_more_away() {
    let mut group = Group::default();
    for board in ["Ks9s4h7h", "QhTh5cTd", "8s4s3d2h"] {
        for bettor in [0, 1] {
            let game = Game {
                board,
                ranges: TIGHT,
                stack: 90.0,
                bettor,
                ..RIVER
            };
            let solver = game.solve("33 100");
            for share in [40.0, 60.0, 80.0] {
                group.add(&leaks(&game, &solver, "33 100", share));
            }
        }
    }
    group.report("turn, between two bets");
}
