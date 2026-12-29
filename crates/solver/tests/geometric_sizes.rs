//! The geometric size "e": the same share of the pot on every street that is
//! left, so that a bet and one call on each of them put the last chip in.

use std::sync::Arc;

use solver::{
    multiway::{
        self,
        tree::{MwTree, MwTreeBuilder},
        MwSolver, MwSpot, MwSpotConfig, MwTreeConfig,
    },
    multiway4::{self, Mw4Solver, Mw4Spot, Mw4SpotConfig, Mw4TreeConfig},
    parse_sizes,
    tree::{Action, Tree, TreeBuilder, KIND_CHANCE},
    BetSize, Solver, Spot, SpotConfig, Storage, StreetSizing, TreeConfig,
};

const CARDS: [&str; 3] = ["2c3c4c", "2c3c4c5c", "2c3c4c5c6h"];
const HANDS: [&str; 4] = ["AsAh", "KsKh", "QsQh", "JsJh"];

/// A spot of two, three or four players, the same way for all of them.
#[derive(Clone)]
struct Game {
    pot: f64,
    /// Behind at the start, in the order the players act. Two players have
    /// the smaller of the two.
    stacks: Vec<f64>,
    /// 0 for a flop, 1 for a turn, 2 for a river.
    street: usize,
    bet: [&'static str; 3],
    raise: [&'static str; 3],
    /// This many players have the sizes, the first ones to act. The others
    /// only check, call and fold, which keeps the trees small.
    sized: usize,
    threshold: f64,
    rake_pct: f64,
    add_allin: bool,
}

fn game(pot: f64, stacks: &[f64], street: usize, bet: [&'static str; 3]) -> Game {
    Game {
        pot,
        stacks: stacks.to_vec(),
        street,
        bet,
        raise: [""; 3],
        sized: 1,
        threshold: 0.85,
        rake_pct: 0.0,
        add_allin: false,
    }
}

impl Game {
    fn sizing(&self, player: usize) -> [StreetSizing; 3] {
        std::array::from_fn(|st| {
            if player >= self.sized {
                return StreetSizing::default();
            }
            StreetSizing {
                bet: parse_sizes(self.bet[st]).unwrap(),
                raise: parse_sizes(self.raise[st]).unwrap(),
                donk: vec![],
            }
        })
    }

    fn two(&self) -> TreeConfig {
        TreeConfig {
            starting_pot: self.pot,
            effective_stack: self.stacks[0].min(self.stacks[1]),
            rake_pct: self.rake_pct,
            oop: self.sizing(0),
            ip: self.sizing(1),
            allin_threshold: self.threshold,
            add_allin: self.add_allin,
            max_raises: 2,
            ..Default::default()
        }
    }

    fn three(&self) -> MwTreeConfig {
        MwTreeConfig {
            stacks: self.stacks[..].try_into().unwrap(),
            rake_pct: self.rake_pct,
            sizing: std::array::from_fn(|p| self.sizing(p)),
            allin_threshold: self.threshold,
            add_allin: self.add_allin,
            ..MwTreeConfig::uniform(self.pot, 1.0, &[], &[])
        }
    }

    fn four(&self) -> Mw4TreeConfig {
        Mw4TreeConfig {
            stacks: self.stacks[..].try_into().unwrap(),
            rake_pct: self.rake_pct,
            sizing: std::array::from_fn(|p| self.sizing(p)),
            allin_threshold: self.threshold,
            add_allin: self.add_allin,
            ..Mw4TreeConfig::uniform(self.pot, 1.0, &[], &[])
        }
    }

    fn build(&self) -> Lines {
        let cards: Vec<u8> = (0..3 + self.street as u8).collect();
        match self.stacks.len() {
            2 => Lines::Two(
                TreeBuilder::build(&self.two(), &cards, [1; 2])
                    .unwrap()
                    .into(),
            ),
            3 => {
                let mask = (1 << cards.len()) - 1;
                let street = self.street as u8;
                Lines::Three(
                    MwTreeBuilder::build(&self.three(), mask, street, [1; 3], None)
                        .unwrap()
                        .into(),
                )
            }
            _ => {
                let config = Mw4SpotConfig::new(CARDS[self.street], HANDS, self.four());
                Lines::Four(Mw4Spot::new(config).unwrap().into())
            }
        }
    }
}

enum Lines {
    Two(Box<Tree>),
    Three(Box<MwTree>),
    Four(Box<Mw4Spot>),
}

impl Lines {
    /// What the next player can do after a line of action numbers. Cards are
    /// dealt as they come.
    fn after(&self, line: &[usize]) -> Vec<Action> {
        // one card is as good as another: they change nothing about the chips
        let dealt = |children: &[u32], at: u32| {
            let slots = &children[at as usize..at as usize + 52];
            *slots.iter().find(|&&c| c != u32::MAX).unwrap() as usize
        };
        match self {
            Lines::Two(t) => {
                let deal = |mut at: usize| {
                    while t.nodes[at].kind == KIND_CHANCE {
                        at = dealt(&t.children, t.nodes[at].children_start);
                    }
                    &t.nodes[at]
                };
                let node = line.iter().fold(deal(0), |n, &k| {
                    deal(t.children[n.children_start as usize + k] as usize)
                });
                let first = node.actions_start as usize;
                t.actions[first..first + node.num_children as usize].to_vec()
            }
            Lines::Three(t) => {
                let deal = |mut at: usize| {
                    while t.nodes[at].kind == multiway::tree::KIND_CHANCE {
                        at = dealt(&t.children, t.nodes[at].children_start);
                    }
                    &t.nodes[at]
                };
                let node = line
                    .iter()
                    .fold(deal(0), |n, &k| deal(t.child(n, k) as usize));
                t.node_actions(node).to_vec()
            }
            Lines::Four(spot) => {
                let nodes = &spot.tree().nodes;
                let deal = |mut at: usize| {
                    while let multiway4::tree::Kind::Chance(next) = nodes[at].kind {
                        at = next;
                    }
                    &nodes[at]
                };
                let node = line.iter().fold(deal(0), |n, &k| deal(n.actions[k].1));
                node.actions.iter().map(|a| a.0).collect()
            }
        }
    }

    /// The bets or raises among them: what the player's chips on this street
    /// go to.
    fn sizes(&self, line: &[usize]) -> Vec<f64> {
        let chips = |a: Action| match a {
            Action::Bet(x) | Action::Raise(x) => Some(x),
            _ => None,
        };
        self.after(line).into_iter().filter_map(chips).collect()
    }

    /// The only one.
    fn size(&self, line: &[usize]) -> f64 {
        let sizes = self.sizes(line);
        assert_eq!(sizes.len(), 1, "after {line:?}: {sizes:?}");
        sizes[0]
    }
}

#[track_caller]
fn near(a: f64, b: f64) {
    assert!((a - b).abs() <= 1e-9 * b.abs(), "{a} is not {b}");
}

/// The share of the pot that `streets` bets of it, each called once, turn
/// into `left` chips.
fn share(streets: i32, pot: f64, left: f64) -> f64 {
    ((1.0 + 2.0 * left / pot).powf(1.0 / f64::from(streets)) - 1.0) / 2.0
}

#[test]
fn the_text_of_a_geometric_size() {
    let one = |s: &str| parse_sizes(s).map(|v| v[0]);
    assert_eq!(one("e"), Ok(BetSize::Geometric(0, None)));
    assert_eq!(one("2E"), Ok(BetSize::Geometric(2, None)));
    assert_eq!(one("3e200"), Ok(BetSize::Geometric(3, Some(200.0))));
    assert_eq!(one("e87.5"), Ok(BetSize::Geometric(0, Some(87.5))));
    assert_eq!(parse_sizes("33, e a;2.5x").unwrap().len(), 4);
    for bad in [
        "4e", "0e", "10e", "2.5e", "-1e", "xe", "ee", "e0", "e-20", "e+20", "enan", "einf", "e1e2",
        "2e1e2", "1e+21", "e.", "e1.2.3", "e150%", "one",
    ] {
        let said = parse_sizes(bad).expect_err(bad);
        assert!(said.contains(&format!("{bad:?}")), "{said}");
        assert!(said.contains("'e150' (at most 150% of the pot)"), "{said}");
    }
    // these have the letter too
    assert_eq!(one("2.5x"), Ok(BetSize::PrevMult(2.5)));
    assert!(parse_sizes("ex").is_err());
}

/// The rule of the size, with two, three and four players, from every street
/// and from a pot far bigger than the stacks to one of a thousandth of them.
/// The all-in threshold is off and does not help. In the last pair of numbers,
/// chips of a big tournament, the plain formula misses the stack by a tiny
/// part of a chip.
#[test]
fn a_bet_and_a_call_on_every_street_put_the_last_chip_in() {
    for players in 2..=4 {
        for street in 0..3 {
            for (pot, stack) in [
                (100.0, 1300.0),
                (5.5, 97.5),
                (100.0, 7.0),
                (1.0, 4000.0),
                (18_126_709.0, 27_596_089.4),
            ] {
                let spot = Game {
                    threshold: 1.0,
                    ..game(pot, &vec![stack; players], street, ["e"; 3])
                };
                let shove = Game {
                    bet: ["e", "e", "a"],
                    ..spot.clone()
                };
                let (e, shove) = (spot.build(), shove.build());
                let (mut line, mut pot, mut left) = (vec![], pot, stack);
                let same = e.size(&[]) / pot;
                near(same, share(3 - street as i32, pot, stack));
                for st in street..3 {
                    let bet = e.size(&line);
                    near(bet / pot, same);
                    pot += 2.0 * bet;
                    left -= bet;
                    if st == 2 {
                        // the last one is the all-in itself, not a bet beside it
                        assert_eq!(e.after(&line), shove.after(&line));
                        assert!(left.abs() < 1e-9 * stack, "{left} of {stack} is left");
                    }
                    // the second player calls, and the others are gone after
                    // the first bet
                    line.extend([1, 1]);
                    if st == street {
                        line.extend(vec![0; players - 2]);
                    }
                }
            }
        }
    }
}

/// The example of the docs. Three pot-size bets are 100, 300 and 900.
#[test]
fn a_pot_of_100_with_1300_behind_takes_three_pot_size_bets() {
    let e = game(100.0, &[1300.0; 2], 0, ["e"; 3]).build();
    near(e.size(&[]), 100.0);
    near(e.size(&[1, 1]), 300.0);
    near(e.size(&[1, 1, 1, 1]), 900.0);
    // nobody bet the flop: two streets are left for the same chips
    near(e.size(&[0, 0]), 100.0 * share(2, 100.0, 1300.0));
    near(e.size(&[0, 0, 0, 0]), 1300.0);
}

/// After another size than its own the share is worked out from what is there.
#[test]
fn it_goes_on_from_any_bet_before_it() {
    for players in 2..=4 {
        let spot = game(100.0, &vec![1300.0; players], 0, ["25", "e", "e"]);
        let e = spot.build();
        let mut line = [vec![1, 1], vec![0; players - 2]].concat();
        let turn = e.size(&line);
        near(turn, 150.0 * share(2, 150.0, 1275.0));
        line.extend([1, 1]);
        near(e.size(&line), 1275.0 - turn);
    }
}

#[test]
fn a_number_of_streets_and_the_most_it_may_be() {
    for players in 2..=4 {
        let all = vec![1300.0; players];
        let turn = [vec![1, 1], vec![0; players - 2]].concat();
        let river = [turn.clone(), vec![1, 1]].concat();
        let two = 100.0 * share(2, 100.0, 1300.0);
        // all-in by the turn
        let e = game(100.0, &all, 0, ["2e", "1e", "a"]).build();
        near(e.size(&[]), two);
        near(e.size(&turn), 1300.0 - two);
        // the number is taken as it is: on the river it is no all-in, but the
        // bet with one more street to come
        let e = game(100.0, &all, 2, ["", "", "2e"]).build();
        near(e.size(&[]), two);
        // never more than 80% of the pot, a street at a time
        let e = game(100.0, &all, 0, ["e80"; 3]).build();
        near(e.size(&[]), 80.0);
        near(e.size(&turn), 0.8 * 260.0);
        near(e.size(&river), 0.8 * 676.0);
        // the limit of a raise is counted like "50" itself: a bet of 50 and a
        // call make 200, and it goes half of that higher
        let raise = Game {
            raise: ["e50", "", ""],
            sized: 2,
            ..game(100.0, &all, 0, ["50", "", ""])
        };
        near(raise.build().size(&[1]), 50.0 + 0.5 * 200.0);
        // a limit is no way around the all-in threshold: 150 of 170 is all-in
        let river = |bet| game(100.0, &vec![170.0; players], 2, ["", "", bet]).build();
        near(river("e150").size(&[]), 170.0);
        near(river("e140").size(&[]), 140.0);
        // and where the geometric bet is smaller, that one
        let e = game(100.0, &all, 0, ["e200", "3e200", "e200"]).build();
        near(e.size(&[]), 100.0);
        near(e.size(&turn), 300.0 * share(3, 300.0, 1200.0));
    }
}

/// A raise is counted like a percentage: from the pot once the bet is called.
/// A call of it leaves the same share for the streets that come.
#[test]
fn a_raise_takes_the_same_share_after_the_call() {
    for players in 2..=4 {
        let rest = vec![0; players - 2];
        let spot = Game {
            raise: ["e", "", "e"],
            sized: 2,
            ..game(100.0, &vec![1300.0; players], 0, ["50", "e", "e"])
        };
        let e = spot.build();
        // a bet of 50 and a call make 200, with 1,250 behind
        let same = share(3, 200.0, 1250.0);
        let raise = e.size(&[1]);
        near(raise, 50.0 + 200.0 * same);
        // the bettor calls and checks to the raiser, who bets the turn
        let mut line = [vec![1, 2], rest.clone(), vec![1, 0]].concat();
        let pot = 100.0 + 2.0 * raise;
        let turn = e.size(&line);
        near(turn, pot * same);
        line.extend([1, 1, 0]);
        near(e.size(&line), 1300.0 - raise - turn);

        // raised again: from the new pot, on the first of two streets
        let spot = Game {
            raise: ["", "e", ""],
            sized: 2,
            ..game(100.0, &vec![1300.0; players], 1, ["", "50", "e"])
        };
        let e = spot.build();
        let first = 50.0 + 200.0 * share(2, 200.0, 1250.0);
        near(e.size(&[1]), first);
        let pot = 100.0 + 2.0 * first;
        let line = [vec![1, 2], rest.clone()].concat();
        let second = first + pot * share(2, pot, 1300.0 - first);
        near(e.size(&line), second);

        // on the river a raise is all-in, the same as "a"
        let river = |raise| {
            let spot = Game {
                raise: ["", "", raise],
                sized: 2,
                ..game(3e7 + 0.3, &vec![1.1e8 + 0.7; players], 2, ["", "", "33"])
            };
            spot.build().after(&[1])
        };
        assert_eq!(river("e"), river("a"));
    }
}

/// Little is left behind: a raise is still a legal one.
#[test]
fn a_raise_is_never_less_than_the_bet_it_raises() {
    for players in 2..=4 {
        let spot = Game {
            raise: ["e"; 3],
            sized: 2,
            threshold: 1.0,
            ..game(10.0, &vec![100.0; players], 0, ["400"; 3])
        };
        // 40 into 10. After a call 90 is in and 60 behind, and a geometric
        // raise would add 90 * 0.163 = 14.7
        assert!(90.0 * share(3, 90.0, 60.0) < 15.0);
        near(spot.build().size(&[1]), 80.0);
    }
}

#[test]
fn the_rake_and_the_all_in_threshold_leave_it_alone() {
    for players in 2..=4 {
        let spot = game(100.0, &vec![130.0; players], 1, ["", "e", "e"]);
        let raked = Game {
            rake_pct: 0.05,
            ..spot.clone()
        };
        // a bet with a street to come is under half of the stack
        let eager = Game {
            threshold: 0.5,
            ..spot.clone()
        };
        let river = [vec![1, 1], vec![0; players - 2]].concat();
        let sizes = |g: &Game| {
            let e = g.build();
            [e.size(&[]), e.size(&river)]
        };
        let plain = sizes(&spot);
        near(plain[0], 100.0 * share(2, 100.0, 130.0));
        assert_eq!(sizes(&raked), plain);
        assert_eq!(sizes(&eager), plain);
    }
}

/// The river has one all-in, however many of its sizes come to that.
#[test]
fn it_is_offered_once_beside_an_all_in() {
    for players in 2..=4 {
        let spot = Game {
            add_allin: true,
            ..game(5.5, &vec![97.5; players], 1, ["", "e 2e a", "1e e a 2000"])
        };
        let e = spot.build();
        assert_eq!(e.sizes(&[]).len(), 2, "the bet for two streets, all-in");
        let river = [vec![1, 1], vec![0; players - 2]].concat();
        near(e.size(&river), 97.5 - e.sizes(&[])[0]);
    }
}

/// Two players: a size for leading into the one who bet the street before.
#[test]
fn a_donk_bet_can_be_geometric() {
    let mut config = Game {
        sized: 2,
        ..game(100.0, &[1300.0; 2], 0, ["50", "33", "33"])
    }
    .two();
    config.oop[1].donk = parse_sizes("e").unwrap();
    let tree = Lines::Two(
        TreeBuilder::build(&config, &[0, 1, 2], [1; 2])
            .unwrap()
            .into(),
    );
    // check, bet 50, call: 200 in the pot and 1,250 behind
    near(tree.size(&[0, 1, 1]), 200.0 * share(2, 200.0, 1250.0));
}

/// Three and four players: the pot grows with every call, so the share for
/// the streets that are left gets smaller. The river is all-in all the same.
#[test]
fn more_than_one_caller_leaves_a_smaller_bet() {
    for players in 3..=4 {
        let e = game(90.0, &vec![1170.0; players], 0, ["e"; 3]).build();
        near(e.size(&[]), 90.0);
        let called = vec![1; players];
        let pot = 90.0 * (1.0 + players as f64);
        let turn = e.size(&called);
        near(turn, pot * share(2, pot, 1080.0));
        assert!(turn / pot < 1.0);
        let river = [called.clone(), called].concat();
        near(e.size(&river), 1080.0 - turn);
    }
}

/// With different stacks it counts the chips that can really go in: the
/// player's own, or what the deepest opponent can still call.
#[test]
fn a_deep_stack_counts_what_the_others_can_call() {
    let bet = |left: f64| 90.0 * share(2, 90.0, left);
    for stacks in [
        &[1000.0, 100.0, 500.0][..],
        &[1000.0, 100.0, 500.0, 300.0][..],
    ] {
        let spot = Game {
            sized: stacks.len(),
            ..game(90.0, stacks, 1, ["", "e", "e"])
        };
        let e = spot.build();
        near(e.size(&[]), bet(500.0));
        near(e.size(&[0]), bet(100.0));
        near(e.size(&[0, 0]), bet(500.0));
        if stacks.len() == 4 {
            near(e.size(&[0, 0, 0]), bet(300.0));
        }
        // more than the short stack has: it calls all-in, the third one calls
        // too, and on the river the first bets what the third has left
        assert!(bet(500.0) > 100.0);
        let river = [vec![1, 1, 1], vec![0; stacks.len() - 3]].concat();
        near(e.size(&river), 500.0 - bet(500.0));
    }
}

/// `parse_sizes` makes no such size, but a file can hold any number.
#[test]
fn a_geometric_size_that_makes_no_sense_is_refused() {
    let builds = |size: BetSize, raise: bool| {
        let put = |s: &mut StreetSizing| match raise {
            false => s.bet = vec![size],
            true => s.raise = vec![size],
        };
        let mut two = game(10.0, &[50.0; 2], 2, ["50"; 3]).two();
        put(&mut two.ip[2]);
        let mut three = game(10.0, &[50.0; 3], 2, ["50"; 3]).three();
        put(&mut three.sizing[1][2]);
        let mut four = game(10.0, &[50.0; 4], 2, ["50"; 3]).four();
        put(&mut four.sizing[1][2]);
        [
            TreeBuilder::build(&two, &[0, 1, 2, 3, 4], [1; 2]).is_ok(),
            MwTreeBuilder::build(&three, 0b11111, 2, [1; 3], None).is_ok(),
            Mw4Spot::new(Mw4SpotConfig::new(CARDS[2], HANDS, four)).is_ok(),
        ]
    };
    for raise in [false, true] {
        assert_eq!(builds(BetSize::Geometric(3, Some(50.0)), raise), [true; 3]);
        for bad in [
            BetSize::Geometric(4, None),
            BetSize::Geometric(0, Some(0.0)),
            BetSize::Geometric(2, Some(-50.0)),
            BetSize::Geometric(0, Some(f64::NAN)),
            BetSize::Geometric(0, Some(f64::INFINITY)),
        ] {
            assert_eq!(builds(bad, raise), [false; 3], "{bad:?}");
        }
    }
}

/// A save is opened with the sizes it was made with and the same tree, a small
/// one (what SAVE writes) and a full one. The words in the file are fixed:
/// another GTOpen has to read them.
#[test]
fn a_save_keeps_it() {
    let text = serde_json::to_string(&parse_sizes("e 2e87.5").unwrap()).unwrap();
    assert_eq!(text, r#"[{"Geometric":[0,null]},{"Geometric":[2,87.5]}]"#);

    let spot = |players: usize| Game {
        raise: ["", "", "3e250"],
        sized: 2,
        ..game(5.3, &vec![97.1; players], 1, ["", "e 2e87.5", "e120"])
    };

    let config = SpotConfig {
        board: CARDS[1].into(),
        range_oop: HANDS[0].into(),
        range_ip: HANDS[1].into(),
        tree: spot(2).two(),
    };
    let mut two = Solver::new(Arc::new(Spot::new(config).unwrap()));
    two.iterate();
    let path = std::env::temp_dir().join(format!("gtopen-geometric-{}.gto", std::process::id()));
    let file = path.to_str().unwrap();
    for small in [true, false] {
        match small {
            true => two.save_small(file, None).unwrap(),
            false => two.save(file).unwrap(),
        }
        let back = Solver::load(file);
        std::fs::remove_file(file).unwrap();
        let back = back.unwrap();
        assert_eq!(
            back.spot.config.tree.oop[1].bet,
            two.spot.config.tree.oop[1].bet
        );
        assert_eq!(back.spot.tree.actions, two.spot.tree.actions);
    }

    let config = MwSpotConfig {
        board: CARDS[1].into(),
        ranges: [HANDS[0].into(), HANDS[1].into(), HANDS[2].into()],
        tree: spot(3).three(),
        seats: None,
    };
    let mut three = MwSolver::new(Arc::new(MwSpot::new(config).unwrap()), Storage::F32);
    three.iterate();
    three.ensure_symmetric();
    for small in [true, false] {
        let mut file = Vec::new();
        match small {
            true => multiway::save::save_small(&three, None, &mut file).unwrap(),
            false => multiway::save::save(&three, None, &mut file).unwrap(),
        }
        let (back, _) = multiway::save::load(&file[..], Storage::F32).unwrap();
        assert_eq!(
            back.spot.config.tree.sizing[0][2].bet,
            [BetSize::Geometric(0, Some(120.0))]
        );
        assert_eq!(back.spot.tree.actions, three.spot.tree.actions);
    }

    let config = Mw4SpotConfig::new(CARDS[1], HANDS, spot(4).four());
    let mut four = Mw4Solver::new(Arc::new(Mw4Spot::new(config).unwrap()), Storage::F32);
    assert!(four.iterate());
    let mut file = Vec::new();
    four.save(&mut file).unwrap();
    let back = Mw4Solver::load(&file[..], usize::MAX, u64::MAX).unwrap();
    let acts = |s: &Mw4Solver| -> Vec<Action> {
        let nodes = s.spot().tree().nodes.iter();
        nodes.flat_map(|n| n.actions.iter().map(|a| a.0)).collect()
    };
    assert_eq!(acts(&back), acts(&four));
}
