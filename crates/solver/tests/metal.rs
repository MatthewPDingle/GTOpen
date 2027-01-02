//! The Metal solver against the CPU engine. Needs an Apple silicon Mac:
//!   cargo test --release -p solver --features metal --test metal
//!
//! The tolerances are those of the CUDA tests (`tests/gpu.rs`).

#![cfg(all(feature = "metal", target_os = "macos"))]

use std::{cmp::Ordering, sync::Arc};

use solver::{
    cards::card_to_string,
    evaluator::evaluate7,
    game::HandInfo,
    metal::MetalSolver,
    seven_deuce::SevenDeucePrize,
    store::Store,
    tree::{parse_sizes, StreetSizing, TreeConfig, KIND_ACTION, KIND_TERM_FOLD},
    Algorithm, LockMode, NodeView, PathStep, Solver, Spot, SpotConfig, Storage,
};

const OOP: &str = "TT,99,88,77,AKs,AQs,AJs,JTs,T9s,87s,AKo,KQo";
const IP: &str = "QQ,JJ,TT,AKs,KQs,QJs,T9s,98s,AQo";

fn sizing(bet: &str, raise: &str) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    }
}

fn config(board: &str, oop: &str, ip: &str, stack: f64) -> SpotConfig {
    let each = || [sizing("50", "60"), sizing("50", ""), sizing("50", "")];
    SpotConfig {
        board: board.to_string(),
        range_oop: oop.to_string(),
        range_ip: ip.to_string(),
        tree: TreeConfig {
            starting_pot: 60.0,
            effective_stack: stack,
            oop: each(),
            ip: each(),
            ..Default::default()
        },
    }
}

fn solver(config: SpotConfig) -> Solver {
    Solver::new(Arc::new(Spot::new(config).unwrap()))
}

fn hand_index(spot: &Spot, p: usize, combo: &str) -> usize {
    let c = solver::cards::parse_cards(combo).unwrap();
    spot.hands[p]
        .iter()
        .position(|h| (h.c1 == c[0] && h.c2 == c[1]) || (h.c1 == c[1] && h.c2 == c[0]))
        .unwrap()
}

/// `rounds` on the GPU, the result in `host`, and the GPU's own measure of it
/// (% of the pot), which must be the CPU's.
fn play(host: &mut Solver, rounds: u32) -> f64 {
    let mut gpu = MetalSolver::new(host).unwrap();
    for _ in 0..rounds {
        gpu.iterate().unwrap();
    }
    let pot = host.spot.tree.config.starting_pot;
    let own = gpu.exploitability(host).unwrap() / pot * 100.0;
    gpu.sync_to_cpu(host).unwrap();
    let cpu = host.exploitability() / pot * 100.0;
    assert!((own - cpu).abs() < 0.02, "GPU measures {own}%, CPU {cpu}%");
    own
}

/// A range's EV and how often it takes each action at a node.
fn range(v: &NodeView, p: usize) -> (f64, Vec<f64>) {
    let (mut ev, mut mass) = (0.0, 0.0);
    let mut freq = vec![0.0; v.actions.len()];
    for h in &v.players[p].hands {
        let w = h.reach as f64 * h.valid as f64;
        ev += h.ev.unwrap_or(0.0) as f64 * w;
        mass += w;
        for (f, s) in freq.iter_mut().zip(h.strategy.iter().flatten()) {
            *f += *s as f64 * w;
        }
    }
    (ev / mass, freq.iter().map(|f| f / mass).collect())
}

/// The same game, the same rounds, on both engines: accuracy, root EVs and
/// root play. Returns both gaps.
fn compare(name: &str, cfg: SpotConfig, iso: bool, algo: Algorithm, rounds: u32) -> [f64; 2] {
    let spot = Arc::new(Spot::new(cfg).unwrap());
    let make = || {
        let mut s = Solver::new(spot.clone());
        s.use_isomorphism = iso;
        s.algo = algo;
        s
    };
    compare_solvers(name, make, rounds)
}

fn compare_solvers(name: &str, make: impl Fn() -> Solver, rounds: u32) -> [f64; 2] {
    let (mut cpu, mut host) = (make(), make());
    let (iso, algo) = (cpu.use_isomorphism, cpu.algo);
    let pot = cpu.spot.tree.config.starting_pot;
    for _ in 0..rounds {
        cpu.iterate();
    }
    let e_cpu = cpu.exploitability() / pot * 100.0;
    let e_gpu = play(&mut host, rounds);
    assert_eq!(host.iteration, rounds);
    cpu.ensure_symmetric();
    host.ensure_symmetric();
    let (a, b) = (cpu.node_view(&[]).unwrap(), host.node_view(&[]).unwrap());
    let mut ev = 0f64;
    for p in 0..2 {
        ev = ev.max((range(&a, p).0 - range(&b, p).0).abs() / pot * 100.0);
    }
    let play = (range(&a, 0).1.iter().zip(range(&b, 0).1))
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f64::max);
    println!(
        "{name} (suits folded: {iso}, {algo:?}, {rounds} rounds): gap cpu {e_cpu:.4}% metal \
         {e_gpu:.4}%, root EV apart {ev:.4}% of the pot, root play apart {:.3} points",
        play * 100.0
    );
    assert!(e_gpu < e_cpu + 0.1, "{name}: Metal {e_gpu}%, CPU {e_cpu}%");
    // two answers can differ by what each leaves on the table
    assert!(ev < 0.05 + e_cpu + e_gpu, "{name}: EVs {ev}% apart");
    [e_cpu, e_gpu]
}

#[test]
fn river_turn_and_flop_match_the_cpu() {
    use Algorithm::{CfrPlus, Dcfr};
    for iso in [false, true] {
        let river = config("KsQs2d7h4c", OOP, IP, 200.0);
        let [_, e] = compare("river", river, iso, Dcfr, 400);
        assert!(e < 0.1);
        let turn = config("KsQs2d7h", OOP, IP, 200.0);
        let [_, e] = compare("turn", turn.clone(), iso, Dcfr, 300);
        assert!(e < 0.3);
        compare("turn", turn, iso, CfrPlus, 300);
        let flop = config("KsQs2d", OOP, IP, 200.0);
        let [_, e] = compare("flop", flop, iso, Dcfr, 200);
        assert!(e < 0.6);
    }
}

/// `rounds` on each engine: every regret and every sum is the CPU's.
fn same_rounds(name: &str, make: impl Fn() -> Solver, rounds: u32) {
    let values = |s: &Store| match s {
        Store::F32(b) => b.as_slice().to_vec(),
        _ => unreachable!(),
    };
    let (mut cpu, mut host) = (make(), make());
    for _ in 0..rounds {
        cpu.iterate();
    }
    play(&mut host, rounds);
    for p in 0..2 {
        for (a, b, what) in [
            (&cpu.regrets[p], &host.regrets[p], "regret"),
            (&cpu.strat[p], &host.strat[p], "sum"),
        ] {
            let (a, b) = (values(a), values(b));
            let top = a.iter().fold(0f32, |m, v| m.max(v.abs()));
            let off = (a.iter().zip(&b)).fold(0f32, |m, (x, y)| m.max((x - y).abs()));
            assert!(off <= 1e-6 * top, "{name} {what}: {off} of {top}");
        }
    }
}

/// The first rounds: every regret and every sum is the CPU's. Later ones
/// part. A hand with nothing to choose between has regrets of exactly zero in
/// the CPU's 64-bit sums and up to 0.00003 chips in the GPU's 32-bit ones, so
/// one plays evenly there and the other does not. On this flop that is about 1
/// decision in 14,000 or fewer after the first round, enough for the second.
#[test]
fn first_rounds_are_the_cpus() {
    for (board, rounds) in [("KsQs2d7h4c", 2), ("KsQs2d7h", 2), ("KsQs2d", 1)] {
        let spot = solver(config(board, OOP, IP, 200.0)).spot;
        let make = || {
            let mut s = Solver::new(spot.clone());
            s.use_isomorphism = false;
            s
        };
        same_rounds(board, make, rounds);
    }
}

#[test]
fn rake_uneven_ranges_and_runouts_match_the_cpu() {
    let mut raked = config("KsQs2d7h", OOP, IP, 200.0);
    raked.tree.rake_pct = 0.05;
    raked.tree.rake_cap = 3.0;
    compare("raked turn", raked.clone(), true, Algorithm::Dcfr, 300);
    raked.board = "KsQs2d".into();
    compare("raked flop", raked, false, Algorithm::Dcfr, 150);

    let wide = "22+,A2s+,K2s+,Q2s+,J2s+,T2s+,92s+,82s+,72s+,62s+,52s+,42s+,32s,\
                A2o+,K2o+,Q2o+,J2o+,T2o+,92o+,82o+,72o+,62o+,52o+,42o+,32o";
    for (oop, ip) in [("AsAh", wide), (wide, "QdQh,JJ"), (wide, wide)] {
        let river = config("KsQs2d7h4c", oop, ip, 120.0);
        compare("uneven river", river, true, Algorithm::Dcfr, 300);
    }
    let turn = config("KsQs2d7h", "AA", wide, 120.0);
    compare("uneven turn", turn, true, Algorithm::Dcfr, 200);

    // a jam on the flop or the turn leaves two or one cards to come
    for board in ["KsQs2d", "KsQs2d7h", "7c7d7h"] {
        let mut cfg = config(board, OOP, IP, 50.0);
        cfg.tree.add_allin = true;
        compare("all-in runouts", cfg.clone(), true, Algorithm::Dcfr, 200);
        compare("all-in runouts", cfg, false, Algorithm::Dcfr, 200);
    }
}

/// Suit swaps, with those that move board cards: every branch walked on its
/// own gives the gap the GPU reports, and mirror cards are played alike.
#[test]
fn suit_swaps_fill_the_twin_branches() {
    for (board, swaps, mirrors) in [
        ("KsQs2d", 2, vec!["4c", "4h"]),
        ("7c7dAh", 2, vec!["4c", "4d"]),
        ("7c7d7h", 6, vec!["4c", "4d", "4h"]),
        ("7c7dAhAs", 4, vec!["4c", "4d"]),
    ] {
        let mut cfg = config(board, OOP, IP, 90.0);
        cfg.tree.max_raises = 1;
        let mut host = solver(cfg);
        assert_eq!(host.spot.suit_perms.len(), swaps, "{board}");
        let gap = play(&mut host, 150);
        assert!(gap < 1.0, "{board}: {gap}%");
        host.ensure_symmetric();
        host.use_isomorphism = false;
        let alone = host.exploitability() / 60.0 * 100.0;
        assert!((gap - alone).abs() < 0.02, "{board}: {gap}% and {alone}%");
        let checks = |card: &str| {
            let path = [
                PathStep::Action { index: 0 },
                PathStep::Action { index: 0 },
                PathStep::Card { card: card.into() },
            ];
            range(&host.node_view(&path).unwrap(), 0).1[0]
        };
        let first = checks(mirrors[0]);
        for c in &mirrors[1..] {
            assert!((checks(c) - first).abs() < 1e-4, "{board} {c}");
        }
    }
}

#[test]
fn clairvoyance_game_has_its_closed_form() {
    let mut cfg = config("QcJc9c3d2d", "AcKc,8h7h", "QdQh", 100.0);
    cfg.tree.starting_pot = 100.0;
    cfg.tree.oop = [sizing("", ""), sizing("", ""), sizing("100", "")];
    cfg.tree.ip = [sizing("", ""), sizing("", ""), sizing("", "")];
    let mut host = solver(cfg);
    assert!(play(&mut host, 3000) < 0.1);
    let root = &host.spot.tree.nodes[0];
    let nh = host.spot.hands[0].len();
    let sigma = host.average_strategy(0, root);
    assert!(sigma[nh + hand_index(&host.spot, 0, "AcKc")] > 0.97);
    assert!((sigma[nh + hand_index(&host.spot, 0, "8h7h")] - 0.5).abs() < 0.05);
    let bet = host.spot.tree.children[root.children_start as usize + 1];
    let sigma = host.average_strategy(bet, &host.spot.tree.nodes[bet as usize]);
    let call = sigma[host.spot.hands[1].len() + hand_index(&host.spot, 1, "QdQh")];
    assert!((call - 0.5).abs() < 0.07, "calls {call}");
}

/// Payouts and bounties: each player has terminal values of his own.
#[test]
fn icm_matches_the_cpu() {
    let bounties = solver::icm::bounty::Bounties {
        start: 0.0,
        seats: vec![15.0, 6.0],
        elsewhere: 12.0,
        paid: 0.5,
    };
    for bounties in [None, Some(bounties)] {
        let mut cfg = config("Th9h2c", OOP, IP, 20.0);
        cfg.tree.starting_pot = 6.0;
        cfg.tree.add_allin = true;
        cfg.tree.icm = Some(solver::icm::postflop::PostflopIcm {
            before_hand: None,
            payouts: vec![50.0, 30.0, 20.0],
            behind: Some(vec![20.0, 31.0]),
            others: vec![12.0, 25.0],
            field_groups: vec![],
            bounties,
        });
        let [_, e] = compare("ICM flop", cfg, false, Algorithm::Dcfr, 300);
        assert!(e < 1.0);
    }
}

/// A side game that is worth more to one player than to the other, on top of
/// raked chips.
#[test]
fn a_side_game_matches_the_cpu() {
    let mut cfg = config("Th9h2c", OOP, IP, 20.0);
    cfg.tree.starting_pot = 6.0;
    cfg.tree.add_allin = true;
    (cfg.tree.rake_pct, cfg.tree.rake_cap) = (0.05, 1.0);
    cfg.tree.side_gains = Some(vec![vec![4.0, -1.0], vec![-2.0, 0.5]]);
    let [_, e] = compare("side game, flop", cfg, false, Algorithm::Dcfr, 300);
    assert!(e < 1.0);
}

/// Ranges with 7-2 in them, and with hands that share its cards.
const SEVENS: [&str; 2] = [
    "TT,99,77,22,AKs,JTs,A7s,K2s,72o:0.6,72s",
    "QQ,JJ,88,AKs,T9s,76s,A2o,72o,72s:0.5",
];

/// A pot of 60 with the seven-deuce prize: `gain` for who wins it with 7-2, and
/// what the other player pays of that.
fn sevens(board: &str, ranges: [&str; 2], gain: f64, pay: f64, suited: bool) -> SpotConfig {
    let mut cfg = config(board, ranges[0], ranges[1], 200.0);
    cfg.tree.seven_deuce = Some(SevenDeucePrize { gain, pay, suited });
    cfg
}

fn is_seven_deuce(a: u8, b: u8) -> bool {
    a.max(b) / 4 == 5 && a.min(b) / 4 == 0
}

/// The seven-deuce prize goes with the winner's cards. The first round is the
/// CPU's, whoever holds 7-2 and whether it wins, ties or meets a better one.
/// The second is not where 7-2 only meets 7-2: many of these hands have nothing
/// to choose between (`first_rounds_are_the_cpus`).
#[test]
fn seven_deuce_first_round_is_the_cpus() {
    let [oop, ip] = SEVENS;
    let none = "QQ,JJ,88,AKs,T9s,76s,A2o";
    for (board, ranges, gain, pay, suited) in [
        ("KsQs2d7h4c", SEVENS, 150.0, 30.0, true),
        ("KsQs9s5h4c", ["72"; 2], 150.0, 30.0, true),
        ("KsQs2d7h", [oop, none], 90.0, 0.0, true),
        ("KsQs5d7h", [none, ip], 30.0, 30.0, true),
        ("KsQs5s", SEVENS, 30.0, 30.0, false),
        ("7c7d7h", SEVENS, 150.0, 30.0, true),
    ] {
        let spot = solver(sevens(board, ranges, gain, pay, suited)).spot;
        for (iso, locked) in [(false, false), (true, false), (true, true)] {
            let make = || {
                let mut s = Solver::new(spot.clone());
                s.use_isomorphism = iso;
                if locked {
                    let freqs = vec![0.3, 0.7];
                    s.lock_node(&[], LockMode::Range { freqs }, "bets".into())
                        .unwrap();
                }
                s
            };
            let name = format!("{board}, suits folded: {iso}, locked: {locked}");
            same_rounds(&name, make, 1);
        }
    }
}

/// Whole solves with the prize, and what it changes: 7-2 bets.
#[test]
fn seven_deuce_matches_the_cpu() {
    let river = sevens("KsQs2d7h4c", SEVENS, 150.0, 30.0, true);
    let turn = sevens("KsQs5d8h", SEVENS, 150.0, 30.0, true);
    for iso in [false, true] {
        compare("7-2, river", river.clone(), iso, Algorithm::Dcfr, 400);
        compare("7-2, turn", turn.clone(), iso, Algorithm::Dcfr, 300);
    }
    let mut flop = sevens("KsQs2d", SEVENS, 30.0, 30.0, false);
    flop.tree.effective_stack = 90.0;
    (flop.tree.rake_pct, flop.tree.rake_cap) = (0.05, 3.0);
    let [_, e] = compare("offsuit 7-2, raked flop", flop, true, Algorithm::Dcfr, 200);
    assert!(e < 0.6);

    let spot = solver(turn.clone()).spot;
    let locked = || {
        let mut s = Solver::new(spot.clone());
        let freqs = vec![0.3, 0.7];
        s.lock_node(&[], LockMode::Range { freqs }, "bets".into())
            .unwrap();
        s
    };
    compare_solvers("7-2, locked turn", locked, 300);

    // what the first player's 7-2 makes of the pot, and how often it bets
    let of_seven_deuce = |cfg: SpotConfig| {
        let mut s = solver(cfg);
        play(&mut s, 300);
        let mut v = s.node_view(&[]).unwrap();
        v.players[0].hands.retain(|h| is_seven_deuce(h.c1, h.c2));
        let (ev, plays) = range(&v, 0);
        (ev, plays[1])
    };
    let with = of_seven_deuce(turn.clone());
    let mut without = turn;
    without.tree.seven_deuce = None;
    let without = of_seven_deuce(without);
    println!(
        "7-2 makes {:.1} and bets {:.2}, without the prize {:.1} and {:.2}",
        with.0, with.1, without.0, without.1
    );
    assert!(with.0 > without.0 + 15.0 && with.1 > without.1 + 0.5);
}

/// Nothing is random with the prize either, and one that nobody can win leaves
/// a solve as it was.
#[test]
fn seven_deuce_repeats_and_leaves_other_spots_alone() {
    let solve = |ranges: [&str; 2], prize: bool| {
        let mut cfg = sevens("KsQs2d7h", ranges, 150.0, 30.0, true);
        if !prize {
            cfg.tree.seven_deuce = None;
        }
        let mut s = solver(cfg);
        play(&mut s, 60);
        (bits(&s), MetalSolver::new(&s).unwrap().bytes())
    };
    let with = solve(SEVENS, true);
    assert!(with == solve(SEVENS, true));
    assert!(with.0 != solve(SEVENS, false).0);
    assert!(solve([OOP, IP], true) == solve([OOP, IP], false));
}

/// What each hand of player `p` has from node `at` on, with its best play or its
/// average one, against `reach`, the other player's hands there. Every pair of
/// hands is priced on its own.
fn counted(s: &Solver, at: u32, p: usize, best: bool, reach: &[f64]) -> Vec<f64> {
    let (spot, node) = (&*s.spot, &s.spot.tree.nodes[at as usize]);
    let (mine, theirs) = (&spot.hands[p], &spot.hands[1 - p]);
    let acts = node.player as usize == p;
    if node.kind == KIND_ACTION {
        let play = s.average_strategy(at, node);
        let first = node.children_start as usize;
        let children = &spot.tree.children[first..][..node.num_children as usize];
        let mut out = vec![if acts && best { f64::MIN } else { 0.0 }; mine.len()];
        for (&child, play) in children
            .iter()
            .zip(play.chunks(play.len() / children.len()))
        {
            let reach: Vec<f64> = match acts {
                true => reach.to_vec(),
                false => reach.iter().zip(play).map(|(r, &s)| r * s as f64).collect(),
            };
            for (i, v) in counted(s, child, p, best, &reach).into_iter().enumerate() {
                out[i] = match (acts, best) {
                    (false, _) => out[i] + v,
                    (true, true) => out[i].max(v),
                    (true, false) => out[i] + v * play[i] as f64,
                };
            }
        }
        return out;
    }
    let prize = spot.config.tree.seven_deuce.unwrap();
    let wins_it =
        |h: &HandInfo| is_seven_deuce(h.c1, h.c2) && (prize.suited || h.c1 % 4 != h.c2 % 4);
    let strength = |h: &HandInfo| evaluate7(&[&spot.board[..], &[h.c1, h.c2]].concat());
    let (win, lose, tie) = spot.showdown_payoffs(at, node, p);
    let fold = (node.kind == KIND_TERM_FOLD).then(|| spot.fold_payoff(at, node, p));
    let pays = |a: &HandInfo, b: &HandInfo| {
        let better = match fold {
            Some(_) if acts => Ordering::Less,
            Some(_) => Ordering::Greater,
            None => strength(a).cmp(&strength(b)),
        };
        let (chips, more) = match better {
            Ordering::Greater => (win, if wins_it(a) { prize.gain } else { 0.0 }),
            Ordering::Less => (lose, if wins_it(b) { -prize.pay } else { 0.0 }),
            Ordering::Equal => (tie, 0.0),
        };
        fold.unwrap_or(chips) as f64 + more
    };
    let against = |a: &HandInfo| {
        let others = theirs
            .iter()
            .zip(reach)
            .filter(|(b, _)| a.mask & b.mask == 0);
        others.map(|(b, r)| r * pays(a, b)).sum()
    };
    mine.iter().map(against).collect()
}

/// Random rivers against a count that knows nothing of either engine.
#[test]
fn seven_deuce_on_random_rivers_is_a_count_of_every_pair() {
    let mut dice = 72u64;
    let mut below = |n: usize| {
        dice = (dice.wrapping_mul(6364136223846793005)).wrapping_add(1442695040888963407);
        (dice >> 33) as usize % n
    };
    for game in 0..24 {
        let mut deck: Vec<String> = (0..52).map(card_to_string).collect();
        match game % 3 {
            // flushes, or full houses and quads
            0 => deck.retain(|c| c.ends_with(['s', 'h'])),
            1 => deck.retain(|c| c.starts_with(['7', '2', '5', 'K'])),
            _ => {}
        }
        let board: String = (0..5).map(|_| deck.remove(below(deck.len()))).collect();
        let ranges = [(); 2].map(|_| {
            let mut hands = ["72o", "72s", "72o:0.3,72s:0.8", "72"][below(4)].to_string();
            for more in ["22,77:0.4", "AA,KK", "A7s,K2s:0.7", "76o,85s", "T9s,A2o"] {
                if below(2) == 0 {
                    hands += &format!(",{more}");
                }
            }
            hands
        });
        let gain = [5.0, 40.0, 300.0][below(3)];
        let pay = gain * [0.0, 0.2, 1.0][below(3)];
        let mut cfg = sevens(&board, [&ranges[0], &ranges[1]], gain, pay, below(2) == 0);
        if below(2) == 0 {
            (cfg.tree.rake_pct, cfg.tree.rake_cap) = (0.05, 3.0);
        }
        let mut s = solver(cfg);
        let mut gpu = MetalSolver::new(&s).unwrap();
        for _ in 0..1 + below(12) {
            gpu.iterate().unwrap();
        }
        let own = gpu.exploitability(&s).unwrap();
        gpu.sync_to_cpu(&mut s).unwrap();
        let mut gap = 0.0;
        for p in 0..2 {
            let reach: Vec<f64> = s.spot.weights[1 - p].iter().map(|&w| w as f64).collect();
            let [best, average] = [true, false].map(|best| counted(&s, 0, p, best, &reach));
            for (i, &w) in s.spot.weights[p].iter().enumerate() {
                gap += w as f64 * (best[i] - average[i]) / 2.0 / s.pair_weight_sum();
            }
        }
        println!("{game}: {board}, {ranges:?}, {gain} and {pay}: {own:.6} and {gap:.6}");
        assert!((own - gap).abs() < 1e-6 * (60.0 + gain), "{own} and {gap}");
    }
}

/// The app keeps its solves in 16-bit numbers on the host.
#[test]
fn compressed_host_store() {
    let spot = solver(config("Th9h2c", OOP, IP, 200.0)).spot;
    let mut host = Solver::with_storage(spot, Storage::Compressed);
    let gap = play(&mut host, 200);
    assert!(gap < 0.7, "{gap}%");
}

/// A decision with one action stores nothing, and a street on which nobody can
/// bet is not built. Both play as they did when they were stored.
#[test]
fn a_decision_with_one_action_needs_no_storage() {
    let usual = config("Th9h2c", OOP, IP, 200.0);
    let mut first = usual.clone();
    first.tree.oop[0].bet = vec![];
    let mut later = usual;
    for side in [&mut later.tree.oop, &mut later.tree.ip] {
        side[1] = sizing("", "");
        side[2] = sizing("", "");
    }
    for (name, cfg) in [
        ("first check forced", first),
        ("turn, river checked", later),
    ] {
        compare(name, cfg.clone(), true, Algorithm::Dcfr, 100);
        let gap = |rows: bool, lock: bool| {
            let mut cfg = cfg.clone();
            cfg.tree.single_action_rows = Some(rows);
            let mut host = solver(cfg);
            if lock {
                host.lock_node(&[], LockMode::Freeze, "root".into())
                    .unwrap();
            }
            play(&mut host, 60);
            play(&mut host, 40)
        };
        for lock in [false, true] {
            let (without, with) = (gap(false, lock), gap(true, lock));
            assert!((without - with).abs() < 1e-3, "{name}: {without}%, {with}%");
        }
    }
}

fn bits(s: &Solver) -> Vec<u32> {
    (s.regrets.iter().chain(&s.strat))
        .flat_map(|s| match s {
            Store::F32(b) => b.as_slice().iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            _ => unreachable!(),
        })
        .collect()
}

/// Nothing is random, and a solve goes on from the host's copy exactly where
/// it was; a warm start is taken over with its clock.
#[test]
fn rounds_repeat_and_resume_exactly() {
    let spot = solver(config("KsQs2d7h", OOP, IP, 200.0)).spot;
    let mut whole = Solver::new(spot.clone());
    play(&mut whole, 60);
    let mut parts = Solver::new(spot.clone());
    play(&mut parts, 25);
    play(&mut parts, 35);
    assert_eq!(parts.iteration, 60);
    assert!(bits(&whole) == bits(&parts));

    let mut warm = Solver::new(spot);
    warm.warm_start(&whole.warm_source(), solver::warm::WARM_CLOCK)
        .unwrap();
    let gpu = MetalSolver::new(&warm).unwrap();
    assert_eq!(gpu.iteration, solver::warm::WARM_CLOCK);
    drop(gpu);
    let mut cold = Solver::new(warm.spot.clone());
    assert!(play(&mut warm, 40) < play(&mut cold, 40));
}

/// Locked decisions: played as they are, not learned at, and a best response
/// is bound by them too.
#[test]
fn locks_hold() {
    let mut cfg = config("QcJc9c3d2d", "AcKc,8h7h", "QdQh", 100.0);
    cfg.tree.starting_pot = 100.0;
    cfg.tree.oop = [sizing("", ""), sizing("", ""), sizing("100", "")];
    cfg.tree.ip = [sizing("", ""), sizing("", ""), sizing("", "")];
    let mut host = solver(cfg);
    for _ in 0..200 {
        host.iterate();
    }
    let always_calls = LockMode::Range {
        freqs: vec![0.0, 1.0],
    };
    let path = [PathStep::Action { index: 1 }];
    host.lock_node(&path, always_calls, "calls".into()).unwrap();
    play(&mut host, 2000);
    let sigma = host.average_strategy(0, &host.spot.tree.nodes[0]);
    let nh = host.spot.hands[0].len();
    assert!(sigma[nh + hand_index(&host.spot, 0, "AcKc")] > 0.97);
    assert!(sigma[nh + hand_index(&host.spot, 0, "8h7h")] < 0.05);
    assert!(host.node_view(&path).unwrap().locked);

    // a lock on the flop, with suits folded, against the CPU
    let spot = solver(config("KsQs2d", OOP, IP, 90.0)).spot;
    let make = || {
        let mut s = Solver::new(spot.clone());
        for _ in 0..30 {
            s.iterate();
        }
        let freqs = vec![0.3, 0.7];
        s.lock_node(&[], LockMode::Range { freqs }, "bets".into())
            .unwrap();
        s.restart_after_locks(30);
        s
    };
    let (mut cpu, mut gpu) = (make(), make());
    for _ in 0..150 {
        cpu.iterate();
    }
    let e_gpu = play(&mut gpu, 150);
    let e_cpu = cpu.exploitability() / 60.0 * 100.0;
    println!("locked flop: gap cpu {e_cpu:.4}% metal {e_gpu:.4}%");
    assert!(e_gpu < e_cpu + 0.1);
}

/// Where every decision is locked nobody can gain anything. What rounding makes
/// of that is no number under zero: with one the server says "stopped".
#[test]
fn nothing_is_left_to_gain_where_every_decision_is_locked() {
    fn lock_all(s: &mut Solver, path: &mut Vec<PathStep>) {
        let Ok(view) = s.node_view(path) else { return };
        if view.player.is_none() {
            return;
        }
        s.lock_node(path, LockMode::Freeze, "as it is".into())
            .unwrap();
        for index in 0..view.actions.len() {
            path.push(PathStep::Action { index });
            lock_all(s, path);
            path.pop();
        }
    }
    for board in ["Ks7d2c9h3s", "QcJc9c3d2d", "8h8c3h5d6s"] {
        for rake_pct in [0.0, 0.05] {
            for (oop, ip) in [("AA,QQ,87s,AKo", "KK,JJ,T9s,AQs"), (OOP, IP)] {
                let mut cfg = config(board, oop, ip, 200.0);
                cfg.tree.rake_pct = rake_pct;
                let mut s = solver(cfg);
                for _ in 0..7 {
                    s.iterate();
                }
                lock_all(&mut s, &mut Vec::new());
                let left = MetalSolver::new(&s).unwrap().exploitability(&s).unwrap();
                assert!((0.0..1e-3).contains(&left), "{board} {oop} {ip}: {left}");
            }
        }
    }
}

fn model() -> solver::query::PostflopStats {
    serde_json::from_value(serde_json::json!({
        "cbet": [0.6, 0.5, 0.4], "fold_to_bet": [0.5, 0.4, 0.4], "raise_bet": 0.1, "donk": 0.1
    }))
    .unwrap()
}

/// A player model puts a lock on every decision of a player.
#[test]
fn player_models_hold() {
    let spot = solver(config("KsQs2d", OOP, IP, 90.0)).spot;
    let make = || {
        let mut s = Solver::new(spot.clone());
        play(&mut s, 100);
        s.ensure_symmetric();
        let done = s.lock_profile_context(1, &model(), None, None).unwrap();
        assert!(done.locked > 10);
        s.restart_after_locks(100);
        s
    };
    let (mut cpu, mut gpu) = (make(), make());
    for _ in 0..40 {
        cpu.iterate();
    }
    let e_gpu = play(&mut gpu, 40);
    let e_cpu = cpu.exploitability() / 60.0 * 100.0;
    println!("player model: gap cpu {e_cpu:.4}% metal {e_gpu:.4}%");
    assert!(e_gpu < e_cpu + 0.1);
}

/// What "other bet sizes" solves (`solver::resize`): a tree that begins in the
/// middle of a street, with either player to act, bets that are not even, and
/// the solve's locks behind it, with the seven-deuce prize and without.
#[test]
fn a_solve_from_a_decision_on_matches_the_cpu() {
    from_a_decision_on(config("KsQs2d", OOP, IP, 200.0));
    from_a_decision_on(sevens("KsQs2d", SEVENS, 150.0, 30.0, true));
}

fn from_a_decision_on(cfg: SpotConfig) {
    let act = |index| PathStep::Action { index };
    let mut whole = solver(cfg);
    for _ in 0..60 {
        whole.iterate();
    }
    // the first player's answer to a bet after a check
    let freqs = vec![0.5, 0.4, 0.1];
    whole
        .lock_node(
            &[act(0), act(1)],
            LockMode::Range { freqs },
            "folds half".into(),
        )
        .unwrap();
    whole.restart_after_locks(60);
    for _ in 0..60 {
        whole.iterate();
    }
    whole.ensure_symmetric();
    for (line, sizes, locks) in [
        (vec![0], None, 1),
        (vec![0], Some("50, 120"), 1),
        (vec![1], Some("90"), 0),
        (vec![1], None, 0),
        (vec![1, 2], None, 0),
        (vec![0, 1, 2], None, 0),
    ] {
        let path: Vec<PathStep> = line.iter().map(|&i| act(i)).collect();
        let branch = match whole.branch_at(&path) {
            Ok(b) => Arc::new(b),
            Err(e) => panic!("{line:?}: {e}"),
        };
        let sizes = sizes.map(|t| parse_sizes(t).unwrap());
        let make = || {
            let spot = branch.spot(sizes.as_deref(), None).unwrap();
            branch.solver(spot, Storage::Compressed)
        };
        let (mut cpu, mut gpu) = (make(), make());
        assert_eq!(cpu.solver.locks.len(), locks, "{line:?}");
        for _ in 0..200 {
            cpu.solver.iterate();
        }
        play(&mut gpu.solver, 200);
        cpu.solver.ensure_symmetric();
        gpu.solver.ensure_symmetric();
        let gaps = [&cpu, &gpu].map(|s| s.gap() / branch.pot * 100.0);
        let [a, b] = [&cpu, &gpu].map(|s| s.worth().unwrap().ev);
        let ev = (0..2).map(|p| (a[p] - b[p]).abs() / branch.pot * 100.0);
        let ev = ev.fold(0.0, f64::max);
        let [x, y] = [&cpu, &gpu].map(|s| s.plays().unwrap().1);
        println!(
            "{line:?} {sizes:?}: gaps cpu, metal {gaps:.4?}%, EVs apart {ev:.4}%, \
             play {x:.3?} {y:.3?}"
        );
        assert!(gaps[1] < gaps[0] + 0.1, "{line:?}: {gaps:?}");
        assert!(ev < 0.05 + gaps[0] + gaps[1], "{line:?}: EVs {ev}% apart");
    }
}

/// What the kernels do not know is refused, never solved as something else.
#[test]
fn refuses_what_it_does_not_cover() {
    let fresh = || solver(config("KsQs2d7h", OOP, IP, 200.0));
    assert!(MetalSolver::unsupported(&fresh()).is_none());
    let mut s = fresh();
    s.algo = Algorithm::PcfrPlus;
    assert!(MetalSolver::new(&s).is_err());

    let mut s = fresh();
    for _ in 0..20 {
        s.iterate();
    }
    s.add_fit(&[], &[0.5, 0.5], "fit".into()).unwrap();
    assert!(MetalSolver::new(&s).is_err());
    s.clear_fits();
    assert!(MetalSolver::new(&s).is_ok());
    s.lock_profile_context(1, &model(), None, None).unwrap();
    assert!(MetalSolver::new(&s).is_ok());
    s.set_trust(Some(0.5)).unwrap();
    assert!(MetalSolver::new(&s).is_err());
    // full trust is the ordinary solve against the locked player
    s.set_trust(Some(1.0)).unwrap();
    assert!(MetalSolver::new(&s).is_ok());

    let s = fresh();
    assert!(MetalSolver::with_budget(&s, 1_000_000).is_err());
}
