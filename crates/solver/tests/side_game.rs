//! Side games after the flop: every terminal pays what winning the pot is
//! worth in the game on top of the chips, for two players and for three.
use std::sync::Arc;

use solver::{
    cfr::Solver,
    game::{Dealt, Spot, SpotConfig},
    multiway::{
        self,
        game::{MwSpot, MwSpotConfig},
        solver::MwSolver,
        tree::MwTreeConfig,
    },
    side_game::Gains,
    store::Storage,
    tree::{BetSize, StreetSizing, TreeConfig, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN},
};

fn jam() -> [StreetSizing; 3] {
    let s = StreetSizing {
        bet: vec![BetSize::AllIn],
        raise: vec![],
        donk: vec![],
    };
    [s.clone(), s.clone(), s]
}

fn two(pot: f64, rake: (f64, f64), gains: Option<Gains>) -> SpotConfig {
    SpotConfig {
        board: "Kh9d5c2h".into(),
        range_oop: "AA,QQ,99,AK,KQ,KJs,QJs,JTs,T8s,76s,A5s".into(),
        range_ip: "AK,KJ,QQ,JJ,TT,A9s,98s,55,QJs,JTs,87s,A4s".into(),
        tree: TreeConfig {
            starting_pot: pot,
            effective_stack: 30.0,
            rake_pct: rake.0,
            rake_cap: rake.1,
            oop: jam(),
            ip: jam(),
            side_gains: gains,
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

/// The average best-response gain and both players' EVs, in bb.
fn measured(s: &Solver) -> (f64, [f64; 2]) {
    let w = &s.spot.weights;
    let ev = std::array::from_fn(|p| {
        let v = s.traverse_avg(0, p, &w[1 - p], Dealt::default());
        let sum: f64 = w[p]
            .iter()
            .zip(&v)
            .map(|(&w, &v)| w as f64 * v as f64)
            .sum();
        sum / s.pair_weight_sum()
    });
    (s.exploitability(), ev)
}

#[test]
fn a_pot_pays_its_winner_and_costs_the_other() {
    let gains = vec![vec![6.0, -2.0], vec![0.5, 1.5]];
    let chips = Spot::new(two(10.0, (0.05, 1.0), None)).unwrap();
    let side = Spot::new(two(10.0, (0.05, 1.0), Some(gains.clone()))).unwrap();
    let close = |a: f32, b: f64| assert!((a as f64 - b).abs() < 1e-5, "{a} vs {b}");
    let mut seen = [0; 2];
    for (i, (a, b)) in chips.tree.nodes.iter().zip(&side.tree.nodes).enumerate() {
        assert_eq!((a.kind, a.put), (b.kind, b.put), "the tree is the same");
        let at = i as u32;
        match a.kind {
            KIND_TERM_FOLD => {
                seen[0] += 1;
                let w = 1 - a.player as usize;
                for (p, got) in gains[w].iter().enumerate() {
                    let base = chips.fold_payoff(at, a, p) as f64;
                    close(side.fold_payoff(at, b, p), base + got);
                }
            }
            KIND_TERM_SHOWDOWN => {
                seen[1] += 1;
                for p in 0..2 {
                    let (win, lose, tie) = chips.showdown_payoffs(at, a, p);
                    let (w, l, t) = side.showdown_payoffs(at, b, p);
                    close(w, win as f64 + gains[p][p]);
                    close(l, lose as f64 + gains[1 - p][p]);
                    close(t, tie as f64);
                }
            }
            _ => {}
        }
    }
    assert!(seen[0] > 2 && seen[1] > 2, "{seen:?}");
}

/// Two players who both stand gain and lose the same: the hand is played as
/// with that much more in the pot.
#[test]
fn both_standing_is_a_bigger_pot() {
    let side = solved(
        two(
            10.0,
            (0.0, 0.0),
            Some(vec![vec![4.0, -4.0], vec![-4.0, 4.0]]),
        ),
        150,
    );
    let pot = solved(two(18.0, (0.0, 0.0), None), 150);
    assert_eq!(side.spot.tree.nodes.len(), pot.spot.tree.nodes.len());
    let ((a, xa), (b, xb)) = (measured(&side), measured(&pot));
    assert!((a - b).abs() < 1e-3 && a < 0.1, "{a} and {b} bb");
    for p in 0..2 {
        assert!((xa[p] - xb[p]).abs() < 1e-3, "{xa:?} vs {xb:?}");
    }
    let root = side.average_strategy(0, &side.spot.tree.nodes[0]);
    let other = pot.average_strategy(0, &pot.spot.tree.nodes[0]);
    for (x, y) in root.iter().zip(&other) {
        assert!((x - y).abs() < 0.01, "{x} vs {y}");
    }
}

/// Only the player in position has something to win: they get their price,
/// the money adds up to the rake, and the solve settles.
#[test]
fn one_player_plays_for_the_prize() {
    let prize = |x: f64| Some(vec![vec![0.0, 0.0], vec![0.0, x]]);
    let plain = solved(two(10.0, (0.0, 0.0), None), 300);
    let side = solved(two(10.0, (0.0, 0.0), prize(10.0)), 300);
    let (gap, ev) = measured(&side);
    let (_, base) = measured(&plain);
    assert!(gap < 0.1, "{gap} bb");
    // both together get the prize as often as IP wins, more often than with
    // nothing to win but the pot, where its share is about its equity
    let won = (ev[0] + ev[1]) / 10.0;
    let share = base[1] / 10.0 + 0.5;
    assert!(won > share && won < share + 0.2, "{won} and {share}");
    // rake is taken from the chips alone, once
    let raked = solved(
        two(
            10.0,
            (0.05, 0.4),
            Some(vec![vec![3.0, -3.0], vec![-1.0, 1.0]]),
        ),
        100,
    );
    let (_, ev) = measured(&raked);
    assert!((ev[0] + ev[1] + 0.4).abs() < 2e-3, "{ev:?}");
}

fn three(pot: f64, stacks: [f64; 3], rake: (f64, f64), gains: Option<Gains>) -> MwSpotConfig {
    let mut t = MwTreeConfig::uniform(pot, stacks[0], &[BetSize::AllIn], &[]);
    t.stacks = stacks;
    (t.rake_pct, t.rake_cap) = rake;
    t.side_gains = gains;
    MwSpotConfig {
        // no two hands of these ranges tie
        board: "Kh9d5c2h7s".into(),
        ranges: ["AA,JJ,99,65s", "AK,TT,55,A3s", "QQ,88,22,QJ"].map(String::from),
        tree: t,
        seats: None,
    }
}

fn solved3(c: MwSpotConfig, rounds: u32) -> (MwSolver, Vec<f64>, f64) {
    let mut s = MwSolver::new(Arc::new(MwSpot::new(c).unwrap()), Storage::F32);
    for _ in 0..rounds {
        s.iterate();
    }
    let gap = s.progress(0.0).exploit_pct_pot;
    let ev = s.exploitability().0.to_vec();
    (s, ev, gap)
}

#[test]
fn three_standing_is_a_bigger_pot() {
    let up = |g: f64, l: f64| -> Gains {
        (0..3)
            .map(|w| (0..3).map(|p| if p == w { g } else { -l }).collect())
            .collect()
    };
    let stacks = [30.0; 3];
    let (_, a, _) = solved3(three(9.0, stacks, (0.0, 0.0), Some(up(8.0, 4.0))), 200);
    let (_, b, gap) = solved3(three(21.0, stacks, (0.0, 0.0), None), 200);
    assert!(gap < 1.0, "{gap}% of the pot");
    // 21 bb in the pot is 4 bb for each of the three before the first bet
    for p in 0..3 {
        assert!((a[p] - b[p]).abs() < 5e-3, "{a:?} vs {b:?}");
    }
}

/// Side pots, rake, and a different prize for each: what the players win
/// and lose adds up to the rake.
#[test]
fn three_players_pay_the_rake_and_nothing_else() {
    let gains = vec![
        vec![6.0, -4.0, -2.0],
        vec![-1.0, 1.0, 0.0],
        vec![-5.0, -5.0, 10.0],
    ];
    let c = three(9.0, [12.0, 30.0, 20.0], (0.05, 0.4), Some(gains));
    let (s, ev, gap) = solved3(c.clone(), 300);
    assert!(gap < 1.5, "{gap}% of the pot");
    assert!((ev.iter().sum::<f64>() + 0.4).abs() < 2e-3, "{ev:?}");

    // a save of its own that loads back
    let mut bytes = Vec::new();
    multiway::save::save(&s, None, &mut bytes).unwrap();
    assert!(bytes.starts_with(b"GTOMW3\n"));
    let (back, _) = multiway::save::load(&bytes[..], Storage::F32).unwrap();
    assert_eq!(back.spot.config.tree.side_gains, c.tree.side_gains);
    let again = back.exploitability().0;
    for p in 0..3 {
        assert!((again[p] - ev[p]).abs() < 1e-4);
    }
    // and a small one
    let mut bytes = Vec::new();
    multiway::save::save_small(&s, None, &mut bytes).unwrap();
    assert!(bytes.starts_with(b"GTOMWT\n"));
    let (back, _) = multiway::save::load(&bytes[..], Storage::F32).unwrap();
    assert_eq!(back.spot.config.tree.side_gains, c.tree.side_gains);
    let again = back.exploitability().0;
    for p in 0..3 {
        assert!((again[p] - ev[p]).abs() < 5e-3, "{again:?} vs {ev:?}");
    }
}

#[test]
fn saves_and_what_is_refused() {
    let gains = Some(vec![vec![4.0, -4.0], vec![-1.0, 1.0]]);
    let mut s = solved(two(10.0, (0.05, 1.0), gains.clone()), 20);
    let path = std::env::temp_dir().join(format!("gtopen-side-game-{}.gto", std::process::id()));
    let name = path.to_str().unwrap();
    s.save(name).unwrap();
    assert!(std::fs::read(&path).unwrap().starts_with(b"GTOSOLVE4\n"));
    let back = Solver::load(name).unwrap();
    assert_eq!(back.spot.config.tree.side_gains, gains);
    assert_eq!(measured(&back).1, measured(&s).1);
    s.save_small(name, None).unwrap();
    assert!(std::fs::read(&path).unwrap().starts_with(b"GTOSOLVER\n"));
    let back = Solver::load(name).unwrap();
    assert_eq!(back.spot.config.tree.side_gains, gains);
    let (now, was) = (measured(&back).1, measured(&s).1);
    assert!(
        (0..2).all(|p| (now[p] - was[p]).abs() < 5e-3),
        "{now:?} vs {was:?}"
    );
    std::fs::remove_file(path).unwrap();
    // a game without one is written as it always was
    let plain = serde_json::to_string(&two(10.0, (0.0, 0.0), None)).unwrap();
    assert!(!plain.contains("side_gains"));

    let refused = |c: SpotConfig| Spot::new(c).err().unwrap();
    assert!(refused(two(10.0, (0.0, 0.0), Some(vec![vec![1.0; 3]; 3]))).contains("2 rows"));
    assert!(refused(two(10.0, (0.0, 0.0), Some(vec![vec![f64::NAN; 2]; 2]))).contains("finite"));
    let mut both = two(10.0, (0.0, 0.0), gains);
    both.tree.icm = Some(solver::icm::postflop::PostflopIcm {
        before_hand: None,
        payouts: vec![50.0, 30.0, 20.0],
        behind: None,
        others: vec![20.0],
        field_groups: vec![],
        bounties: None,
    });
    assert!(refused(both).contains("tournament payouts"));
    let bad = three(9.0, [30.0; 3], (0.0, 0.0), Some(vec![vec![1.0; 2]; 2]));
    assert!(MwSpot::new(bad).err().unwrap().contains("3 rows"));
}
