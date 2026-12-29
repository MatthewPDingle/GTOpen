//! River games whose answers are known without a solver.
//!
//! `river_oracle.rs` checks one two-hand game against a matrix LP. These games
//! add whole ranges with card removal, a polarized player in either seat, two
//! bet sizes, a board where every hand ties, and an ordinary wide-range spot
//! with raises.
//!
//! The wide spot has no closed form, so a referee replays the solved strategy
//! combo against combo. It ranks the hands and counts the chips itself and
//! takes only the tree's shape and the strategies from the solver, then
//! compares its own EVs and exploitability with the ones the solver reports.

use solver::cards::parse_cards;
use solver::query::NodeView;
use solver::tree::{parse_sizes, StreetSizing, TreeConfig};
use solver::{Algorithm, PathStep, RunOptions, Solver, Spot, SpotConfig, Storage};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

#[cfg(feature = "card")]
use solver::gpu::GpuSolver;

/// The polarized games trade small mistakes back and forth for a while; an
/// iteration of one takes microseconds.
const MAX_ITERATIONS: u32 = 20_000;
const CHECK_EVERY: u32 = 10;
/// Where a solve stops, and what it has to reach, in % of the pot.
const TARGET_PCT: f64 = 0.001;
const REQUIRED_PCT: f64 = 0.01;

#[derive(Clone, Copy, Debug)]
enum Backend {
    Cpu(Storage),
    #[cfg(feature = "card")]
    Gpu,
}

fn river(bet: &str, raise: &str) -> [StreetSizing; 3] {
    let last = StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    };
    [Default::default(), Default::default(), last]
}

fn solve(config: SpotConfig, algo: Algorithm, backend: Backend) -> (Solver, f64) {
    let pot = config.tree.starting_pot;
    let spot = Arc::new(Spot::new(config).unwrap());
    let (solver, exploitability) = match backend {
        Backend::Cpu(storage) => {
            let mut solver = Solver::with_storage(spot, storage);
            solver.algo = algo;
            let options = RunOptions {
                max_iterations: MAX_ITERATIONS,
                target_exploit_pct: TARGET_PCT,
                check_every: CHECK_EVERY,
            };
            let end = solver.run(&options, &AtomicBool::new(false), |_| {});
            (solver, end.exploit_chips)
        }
        #[cfg(feature = "card")]
        Backend::Gpu => {
            let mut host = Solver::new(spot);
            host.algo = algo;
            let mut gpu = GpuSolver::new(&host).unwrap();
            let mut exploitability = f64::INFINITY;
            while gpu.iteration < MAX_ITERATIONS && exploitability > pot * TARGET_PCT / 100.0 {
                for _ in 0..CHECK_EVERY {
                    gpu.iterate().unwrap();
                }
                exploitability = gpu.exploitability(&host).unwrap();
            }
            gpu.sync_to_cpu(&mut host).unwrap();
            (host, exploitability)
        }
    };
    let pct = exploitability / pot * 100.0;
    assert!(
        pct < REQUIRED_PCT,
        "{algo:?} {backend:?}: still {pct:.5}% of the pot exploitable"
    );
    (solver, exploitability)
}

fn assert_close(label: &str, got: f64, want: f64, tolerance: f64) {
    assert!(
        (got - want).abs() <= tolerance,
        "{label}: got {got:.6}, want {want:.6}, tolerance {tolerance}"
    );
}

fn action(view: &NodeView, kind: &str) -> usize {
    view.actions.iter().position(|a| a.kind == kind).unwrap()
}

fn after(solver: &Solver, line: &[&str]) -> NodeView {
    let mut path = vec![];
    for kind in line {
        let index = action(&solver.node_view(&path).unwrap(), kind);
        path.push(PathStep::Action { index });
    }
    solver.node_view(&path).unwrap()
}

// ---- Polarized range against a bluff catcher ----

/// Aces and sixes against jacks on K Q 8 5 2: the aces always win, the sixes
/// never do, and there are six of each. The polarized player may bet `bet`
/// once and the other player can only call or fold. In equilibrium the aces
/// always bet, the sixes bet bet/(pot+bet) of the time, which leaves the jacks
/// indifferent, and the jacks call pot/(pot+bet), which leaves the sixes
/// indifferent.
fn polarized(polar: usize, bet: f64, algo: Algorithm, backend: Backend) {
    const POT: f64 = 10.0;
    const FREQ: f64 = 0.01;
    const EV: f64 = 0.005 * POT;

    let ranges = ["AA,66", "JJ"];
    let size = (bet / POT * 100.0).to_string();
    let bettor = river(&size, "");
    let (oop, ip) = match polar {
        0 => (bettor, Default::default()),
        _ => (Default::default(), bettor),
    };
    let (solver, _) = solve(
        SpotConfig {
            board: "KcQd8h5s2c".to_string(),
            range_oop: ranges[polar].to_string(),
            range_ip: ranges[1 - polar].to_string(),
            tree: TreeConfig {
                starting_pot: POT,
                effective_stack: bet,
                oop,
                ip,
                allin_threshold: 1.0,
                ..Default::default()
            },
        },
        algo,
        backend,
    );

    let name = format!("{algo:?} {backend:?} polar={polar} bet={bet}");
    let bluffs = bet / (POT + bet);
    let calls = POT / (POT + bet);
    let to_polar: &[&str] = if polar == 0 { &[] } else { &["check"] };
    let to_catcher = [to_polar, &["bet"]].concat();

    let view = after(&solver, to_polar);
    let (check, bets) = (action(&view, "check"), action(&view, "bet"));
    assert_eq!(view.actions.len(), 2);
    assert_eq!(view.players[polar].hands.len(), 12);
    for hand in &view.players[polar].hands {
        let aces = hand.combo.starts_with('A');
        // The six combos of a pair may bluff at different rates: only their
        // average is fixed, and it is checked below.
        let evs = hand.evs.as_ref().unwrap();
        let (want_check, want_bet) = if aces {
            let freq = hand.strategy.as_ref().unwrap()[bets] as f64;
            assert_close(&format!("{name} {} bets", hand.combo), freq, 1.0, FREQ);
            (POT, POT + calls * bet)
        } else {
            (0.0, 0.0)
        };
        for (what, index, want) in [("check", check, want_check), ("bet", bets, want_bet)] {
            let got = evs[index].unwrap() as f64;
            assert_close(&format!("{name} {} EV {what}", hand.combo), got, want, EV);
        }
    }
    let mean = |view: &NodeView, player: usize, rank: char, index: usize| {
        let of_rank = view.players[player].hands.iter();
        let freqs: Vec<f64> = of_rank
            .filter(|h| h.combo.starts_with(rank))
            .map(|h| h.strategy.as_ref().unwrap()[index] as f64)
            .collect();
        assert_eq!(freqs.len(), 6);
        freqs.iter().sum::<f64>() / 6.0
    };
    let got = mean(&view, polar, '6', bets);
    assert_close(&format!("{name} bluffs"), got, bluffs, FREQ);

    let view = after(&solver, &to_catcher);
    assert_eq!(view.actions.len(), 2);
    let got = mean(&view, 1 - polar, 'J', action(&view, "call"));
    assert_close(&format!("{name} calls"), got, calls, FREQ);
    for hand in &view.players[1 - polar].hands {
        for ev in hand.evs.as_ref().unwrap() {
            let got = ev.unwrap() as f64;
            assert_close(
                &format!("{name} {} call or fold EV", hand.combo),
                got,
                0.0,
                EV,
            );
        }
    }

    // The jacks win the pot when the sixes give up, and nothing otherwise.
    for hand in &after(&solver, &[]).players[1 - polar].hands {
        let got = hand.ev.unwrap() as f64;
        let want = POT * (1.0 - bluffs) / 2.0;
        assert_close(&format!("{name} {} EV", hand.combo), got, want, EV);
    }
}

fn polarized_games(algo: Algorithm, backend: Backend) {
    for polar in [0, 1] {
        for bet in [5.0, 10.0] {
            polarized(polar, bet, algo, backend);
        }
    }
}

// ---- The referee ----

struct Combo {
    cards: [u8; 2],
    weight: f64,
    /// Category, then the ranks that break ties, highest first.
    rank: [u8; 6],
}

enum Line {
    Fold { winner: usize, lost: f64 },
    Showdown { each: f64 },
    Decision(Box<Decision>),
}

struct Decision {
    player: usize,
    view: NodeView,
    /// The solver's EVs count from this node on: chips already in come back.
    put: f64,
    next: Vec<Line>,
}

struct Referee {
    hands: [Vec<Combo>; 2],
    root: Line,
    pot: f64,
}

/// Rank of the best five of seven cards, flushes left out: the boards here
/// cannot make one (`Referee::new` checks).
fn rank_of(cards: &[u8]) -> [u8; 6] {
    let mut best = [0; 6];
    for a in 0..7 {
        for b in a + 1..7 {
            let five = (0..7).filter(|&i| i != a && i != b).map(|i| cards[i] / 4);
            let mut count = [0u8; 13];
            five.for_each(|r| count[r as usize] += 1);
            // (how many, rank), the largest group first
            let mut groups: Vec<(u8, u8)> = (0..13u8)
                .filter(|&r| count[r as usize] > 0)
                .map(|r| (count[r as usize], r))
                .collect();
            groups.sort_by(|x, y| y.cmp(x));
            let wheel = groups.iter().map(|g| g.1).eq([12, 3, 2, 1, 0]);
            let straight = groups.len() == 5 && (groups[0].1 - groups[4].1 == 4 || wheel);
            if wheel {
                groups = vec![(1, 3)];
            }
            let category = match (groups[0].0, groups.get(1).map_or(0, |g| g.0)) {
                (4, _) => 6,
                (3, 2) => 5,
                _ if straight => 4,
                (3, _) => 3,
                (2, 2) => 2,
                (2, _) => 1,
                _ => 0,
            };
            let mut rank = [category, 0, 0, 0, 0, 0];
            for (slot, group) in rank[1..].iter_mut().zip(&groups) {
                *slot = group.1;
            }
            best = best.max(rank);
        }
    }
    best
}

impl Referee {
    fn new(solver: &Solver) -> Referee {
        let config = &solver.spot.tree.config;
        let root = solver.node_view(&[]).unwrap();
        let board = parse_cards(&root.board.concat()).unwrap();
        assert_eq!(board.len(), 5);
        for suit in 0..4 {
            assert!(board.iter().filter(|&&c| c % 4 == suit).count() < 3);
        }
        let hands = [0, 1].map(|p| {
            let read = |h: &solver::query::HandView| {
                let cards = parse_cards(&h.combo).unwrap();
                Combo {
                    cards: [cards[0], cards[1]],
                    weight: h.weight as f64,
                    rank: rank_of(&[&board[..], &cards[..]].concat()),
                }
            };
            root.players[p].hands.iter().map(read).collect()
        });
        let half = config.starting_pot / 2.0;
        Referee {
            hands,
            root: Self::line(solver, &mut vec![], [half; 2], half),
            pot: config.starting_pot,
        }
    }

    /// Everything below `path`. `put` is what each player has in, `half` their
    /// part of the starting pot.
    fn line(solver: &Solver, path: &mut Vec<PathStep>, put: [f64; 2], half: f64) -> Line {
        let view = solver.node_view(path).unwrap();
        // The out-of-position player starts and the players take turns.
        let player = path.len() % 2;
        assert_eq!(view.player, Some(player as u8));
        let next = (0..view.actions.len())
            .map(|index| {
                let mut put = put;
                let choice = &view.actions[index];
                let ends = match choice.kind.as_str() {
                    "fold" => {
                        let (winner, lost) = (1 - player, put[player]);
                        return Line::Fold { winner, lost };
                    }
                    "call" => {
                        put[player] = put[1 - player];
                        true
                    }
                    "check" => player == 1,
                    "bet" | "raise" => {
                        put[player] = half + choice.amount;
                        false
                    }
                    other => panic!("unexpected action {other}"),
                };
                if ends {
                    return Line::Showdown { each: put[0] };
                }
                path.push(PathStep::Action { index });
                let below = Self::line(solver, path, put, half);
                path.pop();
                below
            })
            .collect();
        Line::Decision(Box::new(Decision {
            player,
            view,
            put: put[player],
            next,
        }))
    }

    /// Chips hand `i` of player `p` wins from here on average, times the
    /// weight of the hands it can meet. With `best`, `p` plays the best reply
    /// instead of the solved strategy.
    fn value(&self, line: &Line, p: usize, i: usize, reach: &[f64], best: bool) -> f64 {
        let mine = &self.hands[p][i];
        let against = |pay: &dyn Fn(&Combo) -> f64| -> f64 {
            let theirs = self.hands[1 - p].iter().zip(reach);
            theirs
                .filter(|(o, _)| !o.cards.iter().any(|c| mine.cards.contains(c)))
                .map(|(o, r)| r * pay(o))
                .sum()
        };
        match line {
            Line::Fold { winner, lost } => against(&|_| if *winner == p { *lost } else { -lost }),
            Line::Showdown { each } => against(&|o| match mine.rank.cmp(&o.rank) {
                std::cmp::Ordering::Greater => *each,
                std::cmp::Ordering::Equal => 0.0,
                std::cmp::Ordering::Less => -each,
            }),
            Line::Decision(d) if d.player == p => {
                let values = d.next.iter().map(|n| self.value(n, p, i, reach, best));
                if best {
                    values.fold(f64::NEG_INFINITY, f64::max)
                } else {
                    let strategy = d.view.players[p].hands[i].strategy.as_ref().unwrap();
                    values.zip(strategy).map(|(v, &s)| v * s as f64).sum()
                }
            }
            Line::Decision(d) => (0..d.next.len())
                .map(|a| self.value(&d.next[a], p, i, &self.pass(d, reach, a), best))
                .sum(),
        }
    }

    /// The acting player's reach after action `a`.
    fn pass(&self, d: &Decision, reach: &[f64], a: usize) -> Vec<f64> {
        let hands = d.view.players[d.player].hands.iter();
        hands
            .zip(reach)
            .map(|(h, r)| r * h.strategy.as_ref().unwrap()[a] as f64)
            .collect()
    }

    fn meets(&self, p: usize, i: usize, reach: &[f64]) -> f64 {
        let mine = &self.hands[p][i].cards;
        let theirs = self.hands[1 - p].iter().zip(reach);
        theirs
            .filter(|(o, _)| !o.cards.iter().any(|c| mine.contains(c)))
            .map(|(_, r)| r)
            .sum()
    }

    fn weights(&self, p: usize) -> Vec<f64> {
        self.hands[p].iter().map(|h| h.weight).collect()
    }

    /// Average of the two players' best replies, in chips.
    fn exploitability(&self) -> f64 {
        let mut total = 0.0;
        for p in [0, 1] {
            let theirs = self.weights(1 - p);
            let (mut won, mut pairs) = (0.0, 0.0);
            for (i, hand) in self.hands[p].iter().enumerate() {
                won += hand.weight * self.value(&self.root, p, i, &theirs, true);
                pairs += hand.weight * self.meets(p, i, &theirs);
            }
            total += won / pairs / 2.0;
        }
        total
    }

    /// Compare every action EV at and below `line`; returns how many.
    fn check_evs(&self, name: &str, line: &Line, reach: [Vec<f64>; 2], tolerance: f64) -> usize {
        let Line::Decision(d) = line else { return 0 };
        let p = d.player;
        let mut checked = 0;
        for (i, hand) in d.view.players[p].hands.iter().enumerate() {
            let strategy = hand.strategy.as_ref().unwrap();
            let sum: f64 = strategy.iter().map(|&s| s as f64).sum();
            assert_close(
                &format!("{name} {} strategy sum", hand.combo),
                sum,
                1.0,
                1e-4,
            );
            // Where the opponent almost never arrives, an EV is a quotient of
            // two rounding errors.
            let meets = self.meets(p, i, &reach[1 - p]);
            if meets < 1e-2 {
                continue;
            }
            for (a, next) in d.next.iter().enumerate() {
                let want = self.value(next, p, i, &reach[1 - p], false) / meets + d.put;
                let got = hand.evs.as_ref().unwrap()[a].unwrap() as f64;
                let label = format!("{name} {} {}", hand.combo, d.view.actions[a].label);
                assert_close(&label, got, want, tolerance);
                checked += 1;
            }
        }
        for (a, next) in d.next.iter().enumerate() {
            let mut reach = reach.clone();
            reach[p] = self.pass(d, &reach[p], a);
            checked += self.check_evs(name, next, reach, tolerance);
        }
        checked
    }
}

/// The solver's EVs and exploitability against the referee's.
fn assert_replays(name: &str, solver: &Solver, exploitability: f64) {
    let referee = Referee::new(solver);
    let tolerance = 1e-4 * referee.pot;
    let reach = [referee.weights(0), referee.weights(1)];
    let checked = referee.check_evs(name, &referee.root, reach, tolerance);
    assert!(checked > 200, "{name}: only {checked} EVs compared");
    let label = format!("{name} exploitability");
    assert_close(&label, exploitability, referee.exploitability(), tolerance);
}

// ---- Ordinary bet and raise sizes ----

fn full_tree(board: &str, oop: &str, ip: &str) -> SpotConfig {
    SpotConfig {
        board: board.to_string(),
        range_oop: oop.to_string(),
        range_ip: ip.to_string(),
        tree: TreeConfig {
            starting_pot: 20.0,
            effective_stack: 60.0,
            oop: river("75,a", "60,a"),
            ip: river("75,a", "60,a"),
            allin_threshold: 0.67,
            max_raises: 2,
            ..Default::default()
        },
    }
}

/// Broadway on the board: every hand ties, so nobody can win a chip and every
/// combo owns half the pot, whatever sizes the players may bet.
fn chopped_board(algo: Algorithm, backend: Backend) {
    let pairs = "99,88,77,66,55,44,33,22";
    let (solver, exploitability) = solve(full_tree("AsKdQhJcTs", pairs, pairs), algo, backend);
    let name = format!("{algo:?} {backend:?} chopped board");
    let root = solver.node_view(&[]).unwrap();
    for hand in root.players.iter().flat_map(|p| &p.hands) {
        let label = format!("{name} {}", hand.combo);
        assert_close(&label, hand.ev.unwrap() as f64, 10.0, 0.02);
        assert_close(&label, hand.eq.unwrap() as f64, 0.5, 1e-6);
    }
    assert_replays(&name, &solver, exploitability);
}

fn wide_ranges(algo: Algorithm, backend: Backend) {
    let oop = "AA,KK,AK,KQ,K9s,77,98s,QJs,T8s,65s,A3s,33";
    let ip = "JJ,TT,AQ,K7s,KJs,T8s,65s,54s,99,A2s";
    let (solver, exploitability) = solve(full_tree("Kh7d2c9s3h", oop, ip), algo, backend);
    let name = format!("{algo:?} {backend:?} wide ranges");
    assert_replays(&name, &solver, exploitability);

    // What the two ranges own adds up to the pot.
    let root = solver.node_view(&[]).unwrap();
    let owned = root.players.iter().map(|player| {
        let (mut ev, mut weight) = (0.0, 0.0);
        for hand in &player.hands {
            let w = hand.reach as f64 * hand.valid as f64;
            ev += w * hand.ev.unwrap() as f64;
            weight += w;
        }
        ev / weight
    });
    assert_close(&format!("{name} sum"), owned.sum(), 20.0, 2e-3);
}

macro_rules! river_games {
    ($($module:ident: $algo:expr, $backend:expr;)*) => {$(
        mod $module {
            use super::*;

            #[test]
            fn polarized_range_against_bluff_catcher() {
                polarized_games($algo, $backend);
            }

            #[test]
            fn chopped_board() {
                super::chopped_board($algo, $backend);
            }

            #[test]
            fn wide_ranges() {
                super::wide_ranges($algo, $backend);
            }
        }
    )*};
}

river_games! {
    dcfr_cpu: Algorithm::Dcfr, Backend::Cpu(Storage::F32);
    dcfr_cpu_compressed: Algorithm::Dcfr, Backend::Cpu(Storage::Compressed);
    cfr_plus_cpu: Algorithm::CfrPlus, Backend::Cpu(Storage::F32);
    pcfr_plus_cpu: Algorithm::PcfrPlus, Backend::Cpu(Storage::F32);
}

#[cfg(feature = "card")]
river_games! {
    dcfr_gpu: Algorithm::Dcfr, Backend::Gpu;
    cfr_plus_gpu: Algorithm::CfrPlus, Backend::Gpu;
}
