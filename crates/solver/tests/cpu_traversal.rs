//! Heads-up CPU traversal and deal layout invariants.
use solver::{
    store::Store,
    tree::{Action, TreeBuilder, KIND_ACTION, KIND_CHANCE, KIND_TERM_SHOWDOWN, NO_DATA, SENTINEL},
    BetSize, Solver, Spot, SpotConfig, Storage, TreeConfig,
};
use std::sync::Arc;

#[test]
fn checked_down_flop_keeps_both_saved_layouts() {
    // Even the unused river equal to the turn has a slot in existing saves.
    const DEALS: usize = 1 + 49 + 49 * 49;
    for legacy in [false, true] {
        let c = TreeConfig {
            single_action_rows: Some(legacy),
            ..Default::default()
        };
        let count = if legacy { DEALS * 3 } else { DEALS + 2 };
        let build = |cap| TreeBuilder::build_with_limit(&c, &[0, 1, 2], [7, 11], Some(cap));
        assert!(build(count / 2).is_err());
        let tree = build(count).unwrap();
        assert_eq!(tree.nodes.len(), count);
        assert_eq!(tree.nodes.capacity(), count);
        assert_eq!(tree.children.capacity(), tree.children.len());
        assert_eq!(tree.actions.capacity(), tree.actions.len());
        assert_eq!(
            tree.actions,
            vec![Action::Check; if legacy { 6 } else { 2 }]
        );
        let mut rows = [0, 0];
        for (i, n) in tree.nodes.iter().enumerate() {
            let start = n.children_start as usize;
            match n.kind {
                KIND_ACTION => {
                    let p = n.player as usize;
                    assert_eq!(n.num_children, 1);
                    assert_eq!(tree.children[start], i as u32 + 1);
                    assert_eq!(tree.actions[n.actions_start as usize], Action::Check);
                    assert_eq!(n.actions_start, 2 * n.street as u32 + p as u32);
                    if legacy {
                        assert_eq!(n.data_offset, rows[p]);
                        rows[p] += [7, 11][p];
                    } else {
                        assert_eq!(n.data_offset, NO_DATA);
                    }
                }
                KIND_CHANCE => {
                    let stride = if n.street == 1 { 50 } else { 1 } * if legacy { 3 } else { 1 };
                    let cards = &tree.children[start..][..52];
                    assert_eq!(cards[..3], [SENTINEL; 3]);
                    for (j, &child) in cards[3..].iter().enumerate() {
                        assert_eq!(child as usize, i + 1 + j * stride);
                    }
                }
                KIND_TERM_SHOWDOWN => assert_eq!(n.street, 2),
                _ => panic!("unexpected node"),
            }
        }
        assert_eq!(rows, tree.data_size);
    }
}

#[test]
fn edited_turn_shares_actions_but_never_learning_rows() {
    let mut c: SpotConfig = serde_json::from_str(include_str!("../../../bench_spot.json")).unwrap();
    c.tree.add_lines = vec![vec![27.0], vec![0.0, 0.0, 19.0]];
    c.tree.remove_lines = vec![vec![45.0]];
    let tree = TreeBuilder::build(&c.tree, &[0, 1, 2, 3], [7, 11]).unwrap();
    assert!(tree.idle_removals.is_empty());
    assert_eq!(tree.actions[..2], [Action::Check, Action::Bet(27.0)]);
    let mut rows = [0, 0];
    let mut forced = 0;
    for n in &tree.nodes {
        match n.kind {
            KIND_CHANCE => {
                let cards = &tree.children[n.children_start as usize..][4..52];
                let first = &tree.nodes[cards[0] as usize];
                for &card in cards {
                    assert_eq!(tree.nodes[card as usize].actions_start, first.actions_start);
                }
            }
            KIND_ACTION if n.num_children == 1 => {
                assert_eq!(n.data_offset, NO_DATA);
                forced += 1;
            }
            KIND_ACTION => {
                let p = n.player as usize;
                assert_eq!(n.data_offset, rows[p]);
                rows[p] += n.num_children as u64 * [7, 11][p];
            }
            _ => (),
        }
    }
    assert!(forced > 0);
    assert_eq!(rows, tree.data_size);
}

#[test]
fn cpu_showdown_tables_are_lazy_and_skip_checked_down_turns() {
    let mut c: SpotConfig = serde_json::from_str(include_str!("../../../bench_spot.json")).unwrap();
    c.board = "Ks7h2dQh".into();
    let spot = Arc::new(Spot::new(c.clone()).unwrap());
    let initial = spot.river.sweep_bytes();
    Solver::new(spot.clone()).iterate();
    assert!(spot.river.sweep_bytes() > initial);
    assert!(spot.river.sweep_bytes() as u64 * 16 <= spot.arena_bytes_for(Storage::Compressed));
    c.tree.oop[2] = Default::default();
    c.tree.ip[2] = Default::default();
    let spot = Arc::new(Spot::new(c).unwrap());
    Solver::new(spot.clone()).iterate();
    assert_eq!(spot.river.sweep_bytes(), 0);
}

fn turn() -> Arc<Spot> {
    let mut tree = TreeConfig::default();
    tree.oop[1].bet = vec![BetSize::PotPct(40.0), BetSize::AllIn];
    tree.ip[1].bet = vec![BetSize::PotPct(80.0)];
    tree.ip[2].bet = vec![BetSize::PotPct(50.0)];
    Arc::new(
        Spot::new(SpotConfig {
            board: "KhKs9d3d".into(),
            range_oop: "99+,AKs,87s,A5s:0.65".into(),
            range_ip: "JJ+,KQs,98s,ATo".into(),
            tree,
        })
        .unwrap(),
    )
}

#[test]
fn split_turn_matches_serial_in_every_hand_including_forced_checks() {
    let spot = turn();
    // Keep this control above the cutoff for a purely local traversal.
    assert!(spot.tree.data_size.iter().sum::<u64>() > 8192);
    let serial = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let workers = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap();
    for storage in [Storage::F32, Storage::Compressed] {
        let mut a = Solver::with_storage(spot.clone(), storage);
        let mut b = a.fork().unwrap();
        let run = |s: &mut Solver| {
            for _ in 0..10 {
                s.iterate();
            }
            s.ensure_symmetric();
            s.exploitability().to_bits()
        };
        assert_eq!(
            serial.install(|| run(&mut a)),
            workers.install(|| run(&mut b))
        );
        for (i, n) in spot.tree.nodes.iter().enumerate() {
            if n.kind == KIND_ACTION {
                assert_eq!(
                    a.average_strategy(i as u32, n),
                    b.average_strategy(i as u32, n)
                );
            }
        }
        same_stores(&a.regrets, &b.regrets);
        same_stores(&a.strat, &b.strat);
    }
}

fn same_stores(a: &[Store], b: &[Store]) {
    let same_bits = |x: &[f32], y: &[f32]| {
        assert_eq!(x.len(), y.len());
        for (u, v) in x.iter().zip(y) {
            assert_eq!(u.to_bits(), v.to_bits());
        }
    };
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(b) {
        match (x, y) {
            (Store::F32(x), Store::F32(y)) => same_bits(x.as_slice(), y.as_slice()),
            (Store::I16 { q: x, scale: sx }, Store::I16 { q: y, scale: sy }) => {
                assert_eq!(x.as_slice(), y.as_slice());
                same_bits(sx.as_slice(), sy.as_slice());
            }
            (Store::U16 { q: x, scale: sx }, Store::U16 { q: y, scale: sy }) => {
                assert_eq!(x.as_slice(), y.as_slice());
                same_bits(sx.as_slice(), sy.as_slice());
            }
            _ => panic!("store kinds differ"),
        }
    }
}
