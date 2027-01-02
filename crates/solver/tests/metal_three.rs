//! The three-player Metal solver against the CPU engine. Needs an Apple
//! silicon Mac:
//!   cargo test --release -p solver --features metal --test metal_three
//!
//! Spots and tolerances are those of the CUDA tests (`multiway/gpu.rs`).

#![cfg(all(feature = "metal", target_os = "macos"))]

use std::sync::{
    atomic::{AtomicIsize, Ordering},
    Arc,
};

use solver::{
    icm::{bounty::Bounties, postflop::PostflopIcm},
    metal::three::{estimate, MwMetalSolver},
    multiway::{query::node_view, MwProgress, MwSolver, MwSpot, MwSpotConfig, MwTreeConfig, NP},
    store::Store,
    tree::{parse_sizes, KIND_ACTION, KIND_CHANCE, SENTINEL},
    warm::WARM_CLOCK,
    Algorithm, LockMode, PathStep, Storage,
};

const POT: f64 = 30.0;
const RANGES: [&str; NP] = [
    "AA,KK,QQ,JJ,TT,99,AK,AQ,KQ,QJ,JT,T9s,98s,87s,A5s",
    "QQ-77,AQ,AJ,KQ,KJs,QJs,JTs,T9s,98s,A4s,A3s",
    "AA-88,AK,AQ,AJs,KQs,KJs,QJs,JTs,65s,54s",
];
/// For flops, which have some two thousand times the boards of a river.
const FEW: [&str; NP] = ["AA,KQs,99,JTs", "KK,AKs,77,T9s", "QQ,99,44,AQs"];

fn config(board: &str, stacks: [f64; NP], bets: &str, raises: &str) -> MwSpotConfig {
    let sizes = |s: &str| parse_sizes(s).unwrap();
    let mut tree = MwTreeConfig::uniform(POT, stacks[0], &sizes(bets), &sizes(raises));
    tree.stacks = stacks;
    let ranges = if board.len() == 6 { FEW } else { RANGES };
    MwSpotConfig {
        board: board.into(),
        ranges: ranges.map(String::from),
        tree,
        seats: None,
    }
}

/// Stacks that differ, where the rules for all-ins count: the first player's
/// bet of 90 is most of what they can win, so it is all-in for 120, and over a
/// bet of 30 the second one's 36 is no raise that the first may raise again.
fn short_all_ins(board: &str) -> MwSpotConfig {
    let mut config = config(board, [300.0, 36.0, 120.0], "100 300", "60");
    config.tree.max_raises = 3;
    config
}

fn raked(mut config: MwSpotConfig) -> MwSpotConfig {
    config.tree.rake_pct = 0.05;
    config.tree.rake_cap = 3.0;
    config
}

/// The same with a side game: another amount for each player, and to one of them
/// it is nothing who of the others wins.
fn with_side_game(mut config: MwSpotConfig) -> MwSpotConfig {
    config.tree.side_gains = Some(vec![
        vec![18.0, -12.0, -6.0],
        vec![-3.0, 3.0, 0.0],
        vec![-15.0, -12.0, 27.0],
    ]);
    config
}

/// The same for tournament prizes, five players left, with a bounty on each of
/// the three in a progressive knockout.
fn for_prizes(mut config: MwSpotConfig, bounties: Option<[f64; NP]>) -> MwSpotConfig {
    config.tree.icm = Some(PostflopIcm {
        payouts: vec![40.0, 25.0, 15.0, 10.0, 10.0],
        behind: None,
        before_hand: None,
        others: vec![30.0, 50.0],
        field_groups: vec![],
        bounties: bounties.map(|seats| Bounties {
            start: 0.0,
            seats: seats.to_vec(),
            elsewhere: 21.0,
            paid: 0.5,
        }),
    });
    config
}

fn spot(config: MwSpotConfig) -> Arc<MwSpot> {
    Arc::new(MwSpot::new(config).unwrap())
}

fn solver(spot: &Arc<MwSpot>, iso: bool, algo: Algorithm) -> MwSolver {
    let mut s = MwSolver::new(spot.clone(), Storage::F32);
    s.use_isomorphism = iso;
    s.algo = algo;
    s
}

fn act(index: usize) -> PathStep {
    PathStep::Action { index }
}

fn card(card: &str) -> PathStep {
    PathStep::Card { card: card.into() }
}

fn cpu_rounds(s: &mut MwSolver, rounds: u32) {
    (0..rounds).for_each(|_| s.iterate());
}

/// `rounds` on the GPU, the result in `host`, and the GPU's own measure of it,
/// which must be the CPU's.
fn play(host: &mut MwSolver, rounds: u32) -> MwProgress {
    let mut gpu = MwMetalSolver::new(host).unwrap();
    (0..rounds).for_each(|_| gpu.iterate().unwrap());
    let own = gpu.progress(0.0).unwrap();
    gpu.sync_to_cpu(host).unwrap();
    assert_eq!(host.iteration, own.iteration);
    let cpu = host.progress(0.0);
    let most = 2e-4 * host.spot.tree.config.starting_pot;
    for (what, a, b) in [("EV", own.evs, cpu.evs), ("gap", own.gaps, cpu.gaps)] {
        for p in 0..NP {
            let off = (a[p] - b[p]).abs();
            assert!(off < most, "{what} of {p}: Metal {} CPU {}", a[p], b[p]);
        }
    }
    own
}

/// The same rounds on both engines come equally far. (They part where regrets
/// are exactly zero, as the CPU's do from its own when suits are folded or the
/// numbers kept in 16 bits, so there is no more to compare than that.)
fn as_far(name: &str, mut cpu: MwSolver, mut host: MwSolver, rounds: u32) -> f64 {
    cpu_rounds(&mut cpu, rounds);
    let e_cpu = cpu.progress(0.0).exploit_pct_pot;
    let e_gpu = play(&mut host, rounds).exploit_pct_pot;
    println!("{name}, {rounds} rounds: gap cpu {e_cpu:.4}% metal {e_gpu:.4}%");
    let most = 0.3 * e_cpu + 0.05;
    assert!(
        (e_gpu - e_cpu).abs() < most,
        "{name}: Metal {e_gpu}%, CPU {e_cpu}%"
    );
    e_gpu
}

fn compare(name: &str, config: MwSpotConfig, iso: bool, algo: Algorithm, rounds: u32) -> f64 {
    let spot = spot(config);
    let name = format!("{name} (suits folded: {iso}, {algo:?})");
    let (cpu, host) = (solver(&spot, iso, algo), solver(&spot, iso, algo));
    as_far(&name, cpu, host, rounds)
}

fn values(s: &Store) -> &[f32] {
    match s {
        Store::F32(b) => b.as_slice(),
        _ => unreachable!(),
    }
}

/// The cards dealt on the way to each node, a bit each.
fn dealt(spot: &MwSpot) -> Vec<u64> {
    let tree = &spot.tree;
    let mut cards = vec![0; tree.nodes.len()];
    let mut open = vec![0u32];
    while let Some(n) = open.pop() {
        let node = &tree.nodes[n as usize];
        let kids = match node.kind {
            KIND_ACTION => node.num_children as usize,
            KIND_CHANCE => 52,
            _ => 0,
        };
        let from = node.children_start as usize;
        for (slot, &kid) in tree.children[from..from + kids].iter().enumerate() {
            if kid != SENTINEL {
                let card = u64::from(node.kind == KIND_CHANCE) << slot;
                cards[kid as usize] = cards[n as usize] | card;
                open.push(kid);
            }
        }
    }
    cards
}

/// The largest difference between two solvers' regrets or sums, by the largest
/// of them all. (A hand that holds a dealt card is not there to play, and what
/// it learns means nothing.)
fn apart(a: &MwSolver, b: &MwSolver) -> f32 {
    let spot = &*a.spot;
    let dealt = dealt(spot);
    let nodes = || spot.tree.nodes.iter().zip(&dealt);
    let mut worst = 0f32;
    for p in 0..NP {
        let hands = &spot.hands[p];
        for (a, b) in [(&a.regrets[p], &b.regrets[p]), (&a.strat[p], &b.strat[p])] {
            let (a, b) = (values(a), values(b));
            let (mut top, mut off) = (1e-9f32, 0f32);
            for (node, dealt) in nodes().filter(|(n, _)| n.kind == KIND_ACTION) {
                if node.player as usize != p {
                    continue;
                }
                for i in 0..node.num_children as usize * hands.len() {
                    if hands[i % hands.len()].mask & dealt == 0 {
                        let at = node.data_offset as usize + i;
                        top = top.max(a[at].abs());
                        off = off.max((a[at] - b[at]).abs());
                    }
                }
            }
            worst = worst.max(off / top);
        }
    }
    worst
}

/// The first rounds: every regret and every sum is the CPU's. Later ones part:
/// where two actions win as much, one engine has regrets of exactly zero and
/// the other what rounding leaves, so one plays both and the other does not.
/// On a turn the first round has some such hands, enough for the second.
#[test]
fn first_rounds_are_the_cpus() {
    for (config, rounds) in [
        (config("Ks9d4c7h2s", [100.0; NP], "50 100", "100"), 2),
        (config("Ks9d4c7h2s", [20.0, 60.0, 45.0], "50 a", "a"), 2),
        (short_all_ins("Ks9d4c7h2s"), 2),
        (short_all_ins("Ks9d4c7h"), 1),
        (raked(config("Ks9d4c7h", [60.0; NP], "75", "a")), 1),
        (config("Ks9d4c7h", [25.0, 70.0, 40.0], "75", "a"), 1),
        (config("QsQd3c3h", [60.0; NP], "75", "a"), 1),
        (config("Ks9d4c", [30.0, 45.0, 60.0], "75", ""), 1),
        (prizes("Ks9d4c7h2s", [25.0, 140.0, 60.0], None), 2),
        (prizes("9h9d8c8s", [20.0, 60.0, 45.0], None), 1),
        (prizes("Ks9d4c7h", [60.0; NP], Some([12.0, 3.0, 6.0])), 1),
        (side_game("Ks9d4c7h2s", [25.0, 140.0, 60.0]), 2),
        (side_game("9h9d8c8s", [20.0, 60.0, 45.0]), 1),
    ] {
        let name = format!("{} {:?}", config.board, config.tree.stacks);
        let spot = spot(config);
        let mut cpu = solver(&spot, false, Algorithm::Dcfr);
        let mut host = solver(&spot, false, Algorithm::Dcfr);
        cpu_rounds(&mut cpu, rounds);
        play(&mut host, rounds);
        let off = apart(&cpu, &host);
        println!("{name}: {off:.1e} apart after {rounds} rounds");
        assert!(off < 1e-5, "{name}: {off}");
    }
}

#[test]
fn rounds_come_as_far_as_the_cpus() {
    use Algorithm::{CfrPlus, Dcfr};
    let river = config("Ks9d4c7h2s", [100.0; NP], "50 100", "100");
    compare("river", river.clone(), true, Dcfr, 30);
    assert!(compare("river", river, true, Dcfr, 300) < 0.1);
    let side_pots = raked(config("Ks9d4c7h", [20.0, 120.0, 60.0], "50 a", "a"));
    compare("raked side pots", side_pots.clone(), false, Dcfr, 30);
    assert!(compare("raked side pots", side_pots, true, Dcfr, 200) < 0.5);
    let short = short_all_ins("Ks9d4c7h2s");
    assert!(compare("short all-ins", short, true, Dcfr, 300) < 0.1);
    for iso in [false, true] {
        let paired = config("QsQd3c3h", [100.0; NP], "33 a", "a");
        compare("paired turn", paired, iso, Dcfr, 30);
        let flop = config("KsQs2d", [30.0, 45.0, 60.0], "75", "a");
        compare("flop", flop.clone(), iso, Dcfr, 20);
        compare("flop", flop, iso, CfrPlus, 20);
    }
    // the players have different sizes, one of them no bets at all
    let mut seats = config("Ks9d4c7h", [60.0; NP], "50", "a");
    for street in &mut seats.tree.sizing[1] {
        street.bet = parse_sizes("33 100").unwrap();
        street.raise = parse_sizes("3x").unwrap();
    }
    for street in &mut seats.tree.sizing[2] {
        street.bet = Vec::new();
    }
    assert!(seats.tree.shared_sizing().is_none());
    compare("a menu per seat", seats, true, Dcfr, 60);
}

fn prizes(board: &str, stacks: [f64; NP], bounties: Option<[f64; NP]>) -> MwSpotConfig {
    for_prizes(config(board, stacks, "75", "a"), bounties)
}

fn side_game(board: &str, stacks: [f64; NP]) -> MwSpotConfig {
    with_side_game(raked(config(board, stacks, "75", "a")))
}

/// Money of a side game on top of raked chips.
#[test]
fn side_games_come_as_far_as_on_the_cpu() {
    use Algorithm::Dcfr;
    let river = side_game("Ks9d4c7h2s", [25.0, 140.0, 60.0]);
    assert!(compare("river", river, true, Dcfr, 300) < 0.2);
    for iso in [false, true] {
        let turn = side_game("9h9d8c8s", [20.0, 60.0, 45.0]);
        assert!(compare("turn", turn, iso, Dcfr, 160) < 0.5);
        let flop = side_game("KsQs2d", [30.0, 45.0, 60.0]);
        compare("flop", flop, iso, Dcfr, 20);
    }
}

/// Tournament prizes and bounties: it also counts who of the others wins.
#[test]
fn prizes_come_as_far_as_on_the_cpu() {
    use Algorithm::Dcfr;
    let bounties = Some([12.0, 3.0, 6.0]);
    let river = prizes("Ks9d4c7h2s", [25.0, 140.0, 60.0], None);
    assert!(compare("river for prizes", river, true, Dcfr, 300) < 0.2);
    for iso in [false, true] {
        let table = prizes("9h9d8c8s", [20.0, 60.0, 45.0], None);
        compare("final table", table.clone(), iso, Dcfr, 30);
        let table = for_prizes(table, bounties);
        assert!(compare("with bounties", table, iso, Dcfr, 160) < 0.5);
        let flop = prizes("KsQs2d", [30.0, 45.0, 60.0], bounties);
        compare("flop for prizes", flop, iso, Dcfr, 20);
    }
    // the first is paid everything: that is playing for chips
    let mut all = config("Ks9d4c7h", [20.0, 60.0, 45.0], "75", "a");
    all.tree.icm = Some(PostflopIcm {
        payouts: vec![1.0],
        behind: None,
        before_hand: None,
        others: vec![],
        field_groups: vec![],
        bounties: None,
    });
    compare("winner takes all", all, true, Dcfr, 60);
}

/// Ranges that are nothing alike: hands no opponent holds, a lone hand, any
/// two cards. (On a turn a player with a lone hand goes to and fro for long, and
/// the engines are not at the same place on the way.)
#[test]
fn uneven_ranges_match_the_cpu() {
    let any = "22+,A2s+,K2s+,Q2s+,J2s+,T2s+,92s+,82s+,72s+,62s+,52s+,42s+,32s,\
               A2o+,K2o+,Q2o+,J2o+,T2o+,92o+,82o+,72o+,62o+,52o+,42o+,32o";
    for ranges in [
        ["AsAh", any, "QdQh,JJ"],
        [any, "KdKh,33", "AsAc:0.4,T9s:0.7"],
        ["TT+", "22-55", any],
    ] {
        let mut river = config("KsQs2d7h4c", [50.0; NP], "75", "a");
        river.ranges = ranges.map(String::from);
        compare("uneven river", river.clone(), true, Algorithm::Dcfr, 60);
        river.board = "KsQs2d7h".into();
        let gap = play(&mut solver(&spot(river), true, Algorithm::Dcfr), 200);
        assert!(gap.exploit_pct_pot < 0.5, "{ranges:?}: {gap:?}");
    }
}

/// Suit swaps: every branch walked on its own gives the gap the GPU reports,
/// and mirror cards are played alike.
#[test]
fn suit_swaps_fill_the_twin_branches() {
    for (board, swaps, mirrors) in [
        ("AhKhQh2h", 6, ["4c", "4d"]),
        ("QsQd3c3h", 4, ["4c", "4h"]),
        ("KsQs2d", 2, ["4c", "4h"]),
        ("7c7d7h", 6, ["4c", "4h"]),
    ] {
        let mut host = solver(
            &spot(config(board, [30.0; NP], "75", "")),
            true,
            Algorithm::Dcfr,
        );
        assert_eq!(host.spot.suit_perms.len(), swaps, "{board}");
        let gaps = play(&mut host, 60).gaps;
        host.ensure_symmetric();
        host.use_isomorphism = false;
        let alone = host.progress(0.0).gaps;
        for p in 0..NP {
            let off = (gaps[p] - alone[p]).abs();
            assert!(off < 2e-4 * POT, "{board}: {gaps:?} and {alone:?}");
        }
        let checks = |fell: &str| {
            let view = node_view(&host, &[act(0), act(0), act(0), card(fell)]).unwrap();
            let who = view.player.unwrap() as usize;
            let hands = view.players[who].hands.iter();
            let (mut all, mut check) = (0.0, 0.0);
            for h in hands {
                all += h.reach as f64;
                check += h.reach as f64 * h.strategy.as_ref().unwrap()[0] as f64;
            }
            check / all
        };
        let [a, b] = mirrors.map(checks);
        assert!((a - b).abs() < 1e-4, "{board}: {a} and {b}");
    }
}

/// The app keeps its solves in 16-bit numbers on the host.
#[test]
fn compressed_host_store() {
    let spot = spot(config("Ks9d4c7h", [60.0; NP], "75", "a"));
    let mut host = MwSolver::new(spot, Storage::Compressed);
    let first = play(&mut host, 40).exploit_pct_pot;
    // (and is read from there again)
    let then = play(&mut host, 120).exploit_pct_pot;
    assert_eq!(host.iteration, 160);
    assert!(then < 0.5 * first, "{first}% and then {then}%");
}

/// Nothing is random, and a solve goes on from the host's copy exactly where
/// it was, whatever was measured on the way.
#[test]
fn rounds_repeat_and_resume_exactly() {
    let chips = config("KsQs2d7h", [20.0, 60.0, 45.0], "75", "a");
    repeat_and_resume(chips.clone());
    repeat_and_resume(for_prizes(chips, None));
}

fn repeat_and_resume(config: MwSpotConfig) {
    let spot = spot(config);
    let bits = |s: &MwSolver| -> Vec<u32> {
        let all = s.regrets.iter().chain(&s.strat);
        all.flat_map(|s| values(s).iter().map(|v| v.to_bits()))
            .collect()
    };
    let make = || solver(&spot, true, Algorithm::Dcfr);
    let (mut whole, mut parts) = (make(), make());
    play(&mut whole, 60);
    play(&mut parts, 25);
    play(&mut parts, 35);
    assert_eq!(parts.iteration, 60);
    assert!(bits(&whole) == bits(&parts));
    let mut measured = MwMetalSolver::new(&make()).unwrap();
    for round in 0..60 {
        measured.iterate().unwrap();
        if round % 7 == 0 {
            measured.progress(0.0).unwrap();
        }
    }
    let mut host = make();
    measured.sync_to_cpu(&mut host).unwrap();
    assert!(bits(&whole) == bits(&host));
}

/// Locked decisions: played as they are, not learned at, and a best response
/// is bound by them too. A solve that goes on for them starts with the old
/// answer behind it, on both engines alike.
#[test]
fn models_resume_on_metal() {
    let spot = spot(config("Ks9d4c7h", [60.0; NP], "75", "a"));
    let mut s = solver(&spot, true, Algorithm::Dcfr);
    cpu_rounds(&mut s, WARM_CLOCK + 10);
    let stats = serde_json::from_value(serde_json::json!({
        "cbet":[80,60,40], "fold_to_bet":[65,60,55], "raise_bet":8, "donk":10, "bet_size":"min"
    }))
    .unwrap();
    for p in [0, 2] {
        assert!(s.lock_profile(p, &stats, Some(2)).unwrap().locked > 0);
    }
    let mut bytes = Vec::new();
    solver::multiway::save::save_small(&s, None, &mut bytes).unwrap();
    let load = || {
        let (mut opened, _) =
            solver::multiway::save::load(std::io::Cursor::new(&bytes), Storage::F32).unwrap();
        assert_eq!(opened.lock_labels, s.lock_labels);
        opened.restart_after_locks(opened.iteration);
        opened
    };
    as_far("two player models", load(), load(), 60);
}

#[test]
fn locks_hold() {
    let spots = [
        config("Ks9d4c7h", [60.0; NP], "75", "a"),
        config("QsQd3c3h", [20.0, 60.0, 45.0], "75", "a"),
        config("KsQs2d", [30.0; NP], "75", ""),
    ];
    for config in spots {
        let name = format!("locked {}", config.board);
        let spot = spot(config);
        let make = || {
            let mut s = solver(&spot, true, Algorithm::Dcfr);
            cpu_rounds(&mut s, WARM_CLOCK + 10);
            // the first player mostly bets, and the third folds to it
            for (path, freqs) in [(vec![], [0.3, 0.7]), (vec![act(1), act(1)], [1.0, 0.0])] {
                let mut freqs = freqs.to_vec();
                freqs.resize(node_view(&s, &path).unwrap().actions.len(), 0.0);
                s.lock_node(&path, LockMode::Range { freqs }, "lock".into())
                    .unwrap();
            }
            assert!(s.locks_moved());
            s.restart_after_locks(s.iteration);
            assert_eq!(s.iteration, WARM_CLOCK);
            s
        };
        let mut played = make();
        as_far(&name, make(), make(), 60);
        play(&mut played, 60);
        let folds = node_view(&played, &[act(1), act(1)]).unwrap();
        let who = folds.player.unwrap() as usize;
        let hands = folds.players[who].hands.iter();
        for h in hands.filter(|h| h.reach > 0.0) {
            assert!(h.strategy.as_ref().unwrap()[0] > 0.9999, "{name}");
        }
        assert!(folds.locked);
    }

    // rounds of a solver whose locks have changed are rounds with them
    let mut s = solver(
        &spot(config("Ks9d4c7h2s", [60.0; NP], "75", "a")),
        true,
        Algorithm::Dcfr,
    );
    let mut freqs = vec![0.0; node_view(&s, &[]).unwrap().actions.len()];
    freqs[0] = 1.0;
    s.lock_node(&[], LockMode::Range { freqs }, "checks".into())
        .unwrap();
    play(&mut s, 5);
    assert!(!s.locks_moved());
}

/// Solving on from a decision after a fold: the player who is gone still holds
/// cards, decides nothing and has lost what they put in.
#[test]
fn a_branch_after_a_fold_matches_the_cpu() {
    let mut whole = solver(
        &spot(config("Ks9d4c7h", [40.0, 60.0, 50.0], "75", "a")),
        true,
        Algorithm::Dcfr,
    );
    cpu_rounds(&mut whole, 20);
    for (gone, path) in [(1, vec![act(1), act(0)]), (0, vec![act(0), act(1), act(0)])] {
        let branch = Arc::new(whole.branch_at(&path).unwrap());
        let make = || {
            let spot = branch.spot(None, None).unwrap();
            branch.solver(spot, Storage::F32).solver
        };
        let host = make();
        let live = host.spot.tree.nodes[0].live;
        assert_eq!(live.count_ones(), 2, "{gone} has folded: {live:b}");
        as_far("after a fold", make(), host, 60);
        let mut host = make();
        let p = play(&mut host, 60);
        let out = (0..NP).find(|p| live & (1 << p) == 0).unwrap();
        assert!(
            (p.evs[out] + 10.0).abs() < 1e-4 && p.gaps[out] == 0.0,
            "{p:?}"
        );
    }
}

/// Every decision's learned numbers.
fn learned(s: &MwSolver) -> Vec<[&[f32]; 2]> {
    let nodes = s.spot.tree.nodes.iter().filter(|n| n.kind == KIND_ACTION);
    nodes
        .map(|n| {
            let p = n.player as usize;
            let from = n.data_offset as usize;
            let to = from + n.num_children as usize * s.spot.hands[p].len();
            [&s.regrets[p], &s.strat[p]].map(|s| &values(s)[from..to])
        })
        .collect()
}

/// As on the CPU: a round that is given up leaves each decision as it was or
/// as the whole round leaves it, and is not counted.
#[test]
fn a_round_given_up_teaches_nothing_wrong() {
    let mut big = config("Ks9d4c", [60.0; NP], "66", "a");
    big.ranges = RANGES.map(String::from);
    let spot = spot(big);
    let host = || solver(&spot, true, Algorithm::Dcfr);
    let five = || {
        let mut g = MwMetalSolver::new(&host()).unwrap();
        (0..5).for_each(|_| g.iterate().unwrap());
        g
    };
    let read = |g: &mut MwMetalSolver| {
        let mut s = host();
        g.sync_to_cpu(&mut s).unwrap();
        s
    };
    let before = read(&mut five());
    let asked = AtomicIsize::new(0);
    let count = || asked.fetch_add(1, Ordering::Relaxed) < 0;
    let mut g = five();
    assert!(g.iterate_until(&count).unwrap());
    assert_eq!(g.iteration, 6);
    let (after, asked) = (read(&mut g), asked.into_inner());
    assert!(asked > 10, "{asked}");
    let same = |a: &[&[f32]; 2], b: &[&[f32]; 2]| a == b;
    for part in [1, 40, 95] {
        let mut g = five();
        let left = AtomicIsize::new(asked * part / 100);
        let quit = || left.fetch_sub(1, Ordering::Relaxed) <= 0;
        assert!(!g.iterate_until(&quit).unwrap(), "{part}%");
        assert_eq!(g.iteration, 5, "the round does not count");
        let now = read(&mut g);
        let mut moved = 0;
        let nodes = learned(&now).into_iter();
        for ((now, old), new) in nodes.zip(learned(&before)).zip(learned(&after)) {
            assert!(same(&now, &old) || same(&now, &new), "{part}%");
            moved += !same(&now, &old) as usize;
        }
        assert!(moved > 0 || part == 1, "{part}%");
        // and the solve goes on from there
        if part == 40 {
            (0..40).for_each(|_| g.iterate().unwrap());
            let e = g.progress(0.0).unwrap().exploit_pct_pot;
            assert!(e < 2.0, "{e}% after {} rounds", g.iteration);
        }
    }
    // a check that is given up leaves the solve as it was
    let mut g = five();
    assert!(g.progress_until(0.0, &|| true).unwrap().is_none());
    g.iterate().unwrap();
    assert!(learned(&read(&mut g)) == learned(&after));
}

/// The memory told beforehand is what a solve takes.
#[test]
fn memory_is_told_beforehand() {
    for config in [
        config("Ks9d4c7h", [60.0; NP], "50 100", "a"),
        config("QsQd3c3h", [20.0, 120.0, 60.0], "75", "a"),
        config("KsQs2d", [30.0; NP], "75", ""),
        prizes("QsQd3c3h", [20.0, 120.0, 60.0], None),
    ] {
        let name = config.board.clone();
        let spot = spot(config);
        let told = estimate(&spot) as f64;
        let host = solver(&spot, true, Algorithm::Dcfr);
        let takes = MwMetalSolver::new(&host).unwrap().bytes() as f64;
        assert!((told / takes - 1.0).abs() < 0.05, "{name}: {told} {takes}");
        assert!(MwMetalSolver::with_budget(&host, takes as u64).is_ok());
        let refused = MwMetalSolver::with_budget(&host, takes as u64 - 1);
        assert!(refused.err().unwrap().contains("MB of GPU memory"));
    }
}

/// What the kernels do not know is refused, never solved as something else.
#[test]
fn refuses_what_it_does_not_cover() {
    let turn = config("Ks9d4c7h", [60.0; NP], "75", "a");
    let mut s = solver(&spot(turn.clone()), true, Algorithm::Dcfr);
    assert!(MwMetalSolver::unsupported(&s).is_none());
    s.algo = Algorithm::PcfrPlus;
    assert!(MwMetalSolver::unsupported(&s).is_some());
    assert!(MwMetalSolver::new(&s).is_err());

    // three times any two cards, where a flush makes many strengths
    let any = "22+,A2s+,K2s+,Q2s+,J2s+,T2s+,92s+,82s+,72s+,62s+,52s+,42s+,32s,\
               A2o+,K2o+,Q2o+,J2o+,T2o+,92o+,82o+,72o+,62o+,52o+,42o+,32o";
    let mut wide = config("Ks9s4s7h", [60.0; NP], "75", "");
    wide.ranges = [any; NP].map(String::from);
    let s = solver(&spot(wide), true, Algorithm::Dcfr);
    let why = MwMetalSolver::new(&s).err().unwrap();
    assert!(why.contains("wide"), "{why}");
}
