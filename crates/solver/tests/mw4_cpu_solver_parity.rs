//! Check the actual arena encodings (including scales and predictions),
//! EVs and Browse results, both on the calling thread and in Rayon pools.
use solver::{
    cards::{card_to_string, combo_to_string},
    icm::{bounty::Bounties, postflop::PostflopIcm},
    multiway4::{Mw4Solver, Mw4Spot, Mw4SpotConfig, Mw4TreeConfig, NP},
    parse_sizes,
    query::HandEdit,
    Algorithm, LockMode, PathStep, Storage,
};
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
enum Game {
    Cash,
    Icm,
    Pko,
}

fn spot(board: &str, game: Game, raise: bool) -> Arc<Mw4Spot> {
    let mut tree = Mw4TreeConfig::uniform(
        20.,
        if raise { 32. } else { 10. },
        &parse_sizes("50").unwrap(),
        &parse_sizes(if raise { "2.5x" } else { "" }).unwrap(),
    );
    tree.max_raises = 1;
    match game {
        Game::Cash => {
            tree.rake_pct = 0.045;
            tree.rake_cap = 1.25;
        }
        Game::Icm | Game::Pko => {
            tree.stacks = [4., 7., 10., 10.];
            tree.icm = Some(PostflopIcm {
                before_hand: None,
                payouts: vec![100., 50., 25., 10.],
                others: vec![20.],
                behind: None,
                field_groups: vec![],
                bounties: matches!(game, Game::Pko).then(|| Bounties {
                    start: 10.,
                    seats: vec![10., 20., 8., 15.],
                    paid: 0.5,
                    elsewhere: 12.,
                }),
            });
        }
    }
    // Keep debug tests small without losing blockers or suit twins.
    let mut cfg = Mw4SpotConfig::new(board, ["AA,AKs:0.4", "KK", "QQ,AJs:0.2", "JJ,QJs"], tree);
    cfg.dead = (0..52)
        .map(card_to_string)
        .filter(|c| !board.contains(c) && !"AKQJ".contains(&c[..1]))
        .collect();
    let spot = Arc::new(Mw4Spot::new(cfg).unwrap());
    assert!(spot.symmetry_count() > 1);
    spot
}

fn force_bet(s: &mut Mw4Solver) {
    // Make the entire check subtree unreachable after it has learned.
    // Set even zero-weight hands explicitly, including any pure checks.
    let edits = s.spot().hands()[0]
        .iter()
        .map(|h| HandEdit {
            combo: combo_to_string(h.c1, h.c2),
            freqs: vec![0., 1.],
        })
        .collect();
    s.lock_node(&[], LockMode::Hands { edits }).unwrap();
    let n = s.spot().hands()[0].len();
    assert_eq!(s.lock_at(&[]).unwrap().unwrap()[..n], vec![0.; n]);
    s.lock_node(&[PathStep::Action { index: 0 }], LockMode::Freeze)
        .unwrap();
    assert!(!s.uses_isomorphism());
}

fn observe(s: &Mw4Solver, path: &[PathStep]) -> Vec<u8> {
    let (ev, gap) = s.exploitability();
    assert!(ev.iter().chain(&gap).all(|x| x.is_finite()));
    serde_json::to_vec(&(
        ev.map(f64::to_bits),
        gap.map(f64::to_bits),
        s.node_view(path).unwrap(),
        s.exploit_view(path, NP - 1).unwrap(),
    ))
    .unwrap()
}

fn solve(spot: Arc<Mw4Spot>, storage: Storage, algo: Algorithm, iso: bool, lock: bool) -> Vec<u8> {
    let board = spot.config().board.len() / 2;
    let mut s = Mw4Solver::new(spot, storage);
    s.algo = algo;
    s.set_use_isomorphism(iso).unwrap();
    assert!(s.iterate());
    if lock {
        force_bet(&mut s);
    }
    for _ in 0..if board == 5 { 4 } else { 1 } {
        assert!(s.iterate());
    }
    let mut path = vec![];
    if board < 5 {
        // Read a nonrepresentative river before expansion.
        for card in ["Ah", "Kh"].iter().take(5 - board) {
            path.extend((0..NP).map(|_| PathStep::Action { index: 0 }));
            path.push(PathStep::Card {
                card: (*card).into(),
            });
        }
    }
    let mut snapshot = observe(&s, &path);
    s.ensure_symmetric();
    assert!(
        snapshot == observe(&s, &path),
        "materialization changed a query"
    );
    // save writes each arena directly, without decoding or requantizing.
    s.save(&mut snapshot).unwrap();
    snapshot
}

#[test]
fn four_seats_are_bit_exact_across_pools() {
    use Algorithm::{Dcfr, PcfrPlus};
    use Game::*;
    use Storage::{Compressed, F32};
    let mut cases = vec![];
    for raise in [false, true] {
        let river = spot("2s3s4s5s7s", Cash, raise);
        for storage in [F32, Compressed] {
            for algo in [Dcfr, PcfrPlus] {
                for iso in [false, true] {
                    cases.push((river.clone(), storage, algo, iso, false));
                }
            }
        }
    }
    for game in [Icm, Pko] {
        cases.push((
            spot("2s3s4s5s7s", game, false),
            Compressed,
            PcfrPlus,
            true,
            true,
        ));
    }
    for game in [Cash, Icm, Pko] {
        let turn = spot("2s3s4s5s", game, false);
        for storage in [F32, Compressed] {
            for algo in [Dcfr, PcfrPlus] {
                cases.push((turn.clone(), storage, algo, true, true));
            }
        }
        cases.push((turn, Compressed, PcfrPlus, true, false));
    }
    let flop = spot("2s3s4s", Cash, false);
    for lock in [false, true] {
        cases.push((flop.clone(), Compressed, PcfrPlus, true, lock));
    }

    let mut expected = Vec::new();
    for threads in [0, 1, 4, 8] {
        let pool = (threads > 0).then(|| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
        });
        for (i, (spot, storage, algo, iso, lock)) in cases.iter().enumerate() {
            let run = || solve(spot.clone(), *storage, *algo, *iso, *lock);
            let got = if let Some(pool) = &pool {
                pool.install(run)
            } else {
                run()
            };
            if threads == 0 {
                expected.push(got);
            } else {
                assert!(
                    got == expected[i],
                    "case {i}, {threads} threads, {storage:?} {algo:?} iso={iso} lock={lock}"
                );
            }
        }
    }
}
