//! Answers of other programs to the same questions: postflop-solver (github.com/b-inary/postflop-solver at 9d1509f) for
//! rivers and turns, and the tables of HoldemResources for two players who push or fold. They share no code with GTOpen,
//! so a mistake in the rules, the equities, the removed cards, the rake or the order of play would show here as another
//! value. `docs/checked_against.md` says how the numbers were made and compares flops too.

use std::sync::Arc;

use solver::{
    preflop::{
        equity::{class_combos, EquityTable, NUM_CLASSES},
        PreflopConfig, PreflopSolver,
    },
    tree::{parse_sizes, StreetSizing, TreeConfig},
    Solver, Spot, SpotConfig,
};

const CALLER: &str =
    "66-22,A8s-A2s,K9s-K5s,Q9s-Q6s,J9s-J7s,T8s+,97s+,86s+,75s+,64s+,54s,AJo-A9o,KTo+,QTo+,JTo";
const RAISER: &str = "22+,A2s+,K7s+,Q8s+,J8s+,T8s+,97s+,87s,76s,65s,A8o+,KTo+,QTo+,JTo";
const THREE_BETTOR: &str = "QQ+,JJ:0.6,TT:0.4,AQs+,AJs:0.5,KQs:0.7,A5s-A3s,KJs:0.4,QJs:0.3,AKo,AQo:0.5,KQo:0.2,76s:0.3,65s:0.3";
const THREE_BET_CALLER: &str =
    "JJ-55,QQ:0.5,AQs-ATs,AKs:0.3,KTs+,QTs+,J9s+,T9s,98s,87s,76s,AQo,AJo:0.5,KQo";

struct Case {
    board: &'static str,
    ranges: [&'static str; 2],
    pot: f64,
    stack: f64,
    /// Bets and raises on the turn and on the river, the same for both players.
    turn: [&'static str; 2],
    river: [&'static str; 2],
    rake: (f64, f64),
    /// What the other program says each player gets, in chips.
    ev: [f64; 2],
    /// ... and how often each action is taken at the start.
    plays: &'static [f64],
}

const CASES: [Case; 5] = [
    Case {
        board: "Ts7h2c5dKs",
        ranges: [CALLER, RAISER],
        pot: 2000.0,
        stack: 6000.0,
        turn: ["", ""],
        river: ["50 100 a", "2.5x a"],
        rake: (0.0, 0.0),
        ev: [782.808, 1217.193],
        plays: &[0.8216, 0.1784, 0.0, 0.0],
    },
    Case {
        board: "QhJh4c4s9d",
        ranges: [THREE_BETTOR, THREE_BET_CALLER],
        pot: 4000.0,
        stack: 7000.0,
        turn: ["", ""],
        river: ["33 75 a", "50 a"],
        rake: (0.0, 0.0),
        ev: [2214.131, 1785.869],
        plays: &[0.2904, 0.1093, 0.2313, 0.3690],
    },
    Case {
        board: "Td9d6hQc",
        ranges: [CALLER, RAISER],
        pot: 2000.0,
        stack: 9000.0,
        turn: ["60 120", "2.5x"],
        river: ["50 100", "2.5x"],
        rake: (0.0, 0.0),
        ev: [829.783, 1170.217],
        plays: &[0.8587, 0.0, 0.1413],
    },
    Case {
        board: "Td9d6hQc",
        ranges: [CALLER, RAISER],
        pot: 2000.0,
        stack: 9000.0,
        turn: ["60 120", "2.5x"],
        river: ["50 100", "2.5x"],
        rake: (0.05, 300.0),
        ev: [757.263, 1081.030],
        plays: &[0.8537, 0.0, 0.1463],
    },
    Case {
        board: "As8s3s8d",
        ranges: [THREE_BETTOR, THREE_BET_CALLER],
        pot: 2200.0,
        stack: 8900.0,
        turn: ["33 75", "60"],
        river: ["33 75 a", "60 a"],
        rake: (0.0, 0.0),
        ev: [1414.569, 785.431],
        plays: &[0.8554, 0.1220, 0.0226],
    },
];

#[test]
fn another_solver_gets_the_same_values() {
    for case in &CASES {
        let sizes = |[bet, raise]: [&str; 2]| StreetSizing {
            bet: parse_sizes(bet).unwrap(),
            raise: parse_sizes(raise).unwrap(),
            donk: vec![],
        };
        let streets = [sizes(["", ""]), sizes(case.turn), sizes(case.river)];
        let spot = Spot::new(SpotConfig {
            board: case.board.to_string(),
            range_oop: case.ranges[0].to_string(),
            range_ip: case.ranges[1].to_string(),
            tree: TreeConfig {
                starting_pot: case.pot,
                effective_stack: case.stack,
                rake_pct: case.rake.0,
                rake_cap: case.rake.1,
                oop: streets.clone(),
                ip: streets,
                allin_threshold: 1.0,
                max_raises: 20,
                ..Default::default()
            },
        })
        .unwrap();
        let mut solver = Solver::new(Arc::new(spot));
        let mut rounds = 0;
        let gap = loop {
            for _ in 0..25 {
                solver.iterate();
            }
            rounds += 25;
            let gap = 100.0 * solver.exploitability() / case.pot;
            if gap < 0.05 {
                break gap;
            }
            assert!(
                rounds < 5000,
                "{}: {gap}% after {rounds} rounds",
                case.board
            );
        };

        let view = solver.node_view(&[]).unwrap();
        for (p, name) in ["out of position", "in position"].iter().enumerate() {
            let hands = &view.players[p].hands;
            let mass = |h: &solver::query::HandView| h.reach as f64 * h.valid as f64;
            let all: f64 = hands.iter().map(mass).sum();
            let ev = hands
                .iter()
                .map(|h| mass(h) * h.ev.unwrap_or(0.0) as f64)
                .sum::<f64>()
                / all;
            let off = 100.0 * (ev - case.ev[p]) / case.pot;
            println!("{} {name}: {ev:.3}, theirs {:.3}, {off:+.4}% of the pot apart, {gap:.4}% from perfect", case.board, case.ev[p]);
            assert!(
                off.abs() < 0.03,
                "{} {name}: {ev} instead of {}",
                case.board,
                case.ev[p]
            );
            // how often: two perfect plays may differ, but not by much on spots like these
            if p == 0 {
                for (k, &theirs) in case.plays.iter().enumerate() {
                    let plays = hands
                        .iter()
                        .map(|h| mass(h) * h.strategy.as_ref().unwrap()[k] as f64)
                        .sum::<f64>()
                        / all;
                    assert!(
                        (plays - theirs).abs() < 0.02,
                        "{} action {k}: {plays} instead of {theirs}",
                        case.board
                    );
                }
            }
        }
    }
}

/// How many of all hands the small blind pushes and the big blind calls, in percent, by the stack in big blinds.
/// From holdemresources.net/hune, "Raw Data" of 2012: blinds of half and one, no ante.
const PUSH_OR_FOLD: [(f64, f64, f64); 6] = [
    (3.0, 77.96, 92.27),
    (5.0, 71.49, 62.07),
    (7.0, 66.31, 48.61),
    (10.0, 58.29, 37.38),
    (15.0, 45.66, 28.55),
    (20.0, 40.20, 21.72),
];

#[test]
fn push_or_fold_has_the_published_answer() {
    let equities = Arc::new(EquityTable::load_or_build_exact(
        "../../cache/preflop_eq169_exact.bin",
    ));
    for (stack, pushed, called) in PUSH_OR_FOLD {
        let game: PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions": ["SB", "BB"], "posts": [0.5, 1.0], "stack": stack, "limp": false, "open_raises": [], "raise_mults": [],
            "max_raises": 1, "add_allin": true, "realization": "raw", "card_removal": true
        }))
        .unwrap();
        let mut solver = PreflopSolver::new(game, equities.clone()).unwrap();
        for _ in 0..400 {
            solver.iterate();
        }
        // fold is the first action of both, the all-in the second
        for (name, path, theirs) in [("pushed", &[][..], pushed), ("called", &[1][..], called)] {
            let strategy = solver.node_view(path).unwrap().strategy.unwrap();
            assert_eq!(strategy.len(), 2 * NUM_CLASSES);
            let ours = (0..NUM_CLASSES)
                .map(|h| (class_combos(h) * strategy[NUM_CLASSES + h]) as f64)
                .sum::<f64>()
                / 13.26;
            println!("{stack} bb {name}: {ours:.2}%, theirs {theirs:.2}%");
            assert!(
                (ours - theirs).abs() < 0.2,
                "{stack} bb {name}: {ours}% instead of {theirs}%"
            );
        }
    }
}
