//! What the leaf nets say on the GPU, against what the CPU's solver makes of
//! the same strategies. Needs a Mac with Apple silicon:
//!
//!     cargo test --release -p solver --features metal --lib nets_tests
use std::sync::{Arc, OnceLock};

use serde_json::{json, Value};

use super::{nets::Sizes, *};
use crate::preflop::{
    equity::EquityTable, leaf_icm::random_net, leafnet::LeafNet, BucketPolicy, SeatProfile,
    NUM_BUCKETS,
};

fn table() -> Arc<EquityTable> {
    static TABLE: OnceLock<Arc<EquityTable>> = OnceLock::new();
    TABLE
        .get_or_init(|| Arc::new(EquityTable::build(300)))
        .clone()
}

/// `n` seats with the Lab's nets, 30 bb, and whatever `changes` says. The nets
/// are due every five rounds.
fn game(n: usize, changes: Value) -> PreflopSolver {
    let mut posts = vec![0.0; n];
    posts[n - 2..].copy_from_slice(&[0.5, 1.0]);
    let mut config = json!({
        "positions": (0..n).map(|i| format!("P{i}")).collect::<Vec<_>>(), "posts": posts,
        "stack": 30.0, "limp": true, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3,
        "add_allin": true, "rake_pct": 5.0, "rake_cap": 2.0, "realization": "leafnet",
        "leaf_net": "v4", "leaf_net_3p": "v1",
    });
    for (key, value) in changes.as_object().unwrap() {
        config[key] = value.clone();
    }
    let mut s = PreflopSolver::new(serde_json::from_value(config).unwrap(), table()).unwrap();
    assert!(s.realization_note.is_empty(), "{}", s.realization_note);
    every(&mut s, 5, Some(1.0));
    s
}

fn every(s: &mut PreflopSolver, rounds: u32, weight: Option<f32>) {
    s.set_leaf_schedule(rounds, weight);
    s.leaf_refresh_every(rounds);
}

fn worst(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).fold(0.0, |worst: f32, (x, y)| {
        // (max() would pass over a NaN)
        assert!(x.is_finite() && y.is_finite());
        worst.max((x - y).abs())
    })
}

/// How near the two come, in pots: a net's sums are thousands of `f32`, added
/// up in another order. The three-player net also hears ranges in thousandths,
/// and a number that falls to the other side of such a step moves its answer.
const NEAR: f32 = 2e-4;

/// How far the corrections of `s` are from those of its `twin`, for two players
/// and for three. All else the solvers keep about the nets must be the same.
fn apart(s: &PreflopSolver, twin: &PreflopSolver) -> [f32; 2] {
    let known = |s: &PreflopSolver| {
        let (two, three) = (s.leaf.as_ref().unwrap(), s.leaf3.as_ref());
        let two = (
            two.refreshes,
            two.fresh_at,
            two.version,
            two.aside.is_some(),
        );
        (two, three.map(|st| (st.refreshes, st.fresh_at, st.version)))
    };
    assert_eq!(known(s), known(twin));
    let (a, b) = (s.leaf.as_ref().unwrap(), twin.leaf.as_ref().unwrap());
    let two = worst(&a.corr, &b.corr).max(worst(&a.latest, &b.latest));
    let three = s.leaf3.as_ref().zip(twin.leaf3.as_ref());
    [two, three.map_or(0.0, |(a, b)| worst(&a.corr, &b.corr))]
}

/// A solve whose nets the GPU asks, and a twin that is given its strategies and
/// asks its own: at refreshes, for a check and at the end.
fn same_answers(name: &str, build: impl Fn() -> PreflopSolver) {
    let (mut s, mut twin) = (build(), build());
    let mut gpu = MetalPreflop::new(&s).unwrap();
    assert!(gpu.runs_the_nets(&s));
    let mut most = [0f32; 2];
    let mut same = |s: &PreflopSolver, twin: &PreflopSolver, when: &str| {
        let off = apart(s, twin);
        assert!(off.iter().all(|&x| x < NEAR), "{name}, {when}: {off:?}");
        most = [most[0].max(off[0]), most[1].max(off[1])];
    };
    for _ in 0..12 {
        assert!(gpu.iterate(&mut s, None).unwrap());
        if s.leaf_refresh_due(s.iteration) {
            gpu.sync_to_cpu(&mut twin).unwrap();
            twin.iteration = s.iteration;
            twin.refresh_leaf_values().unwrap();
            twin.refresh_leaf3_values();
            same(&s, &twin, "a refresh");
        }
    }
    // some rounds after the last refresh
    gpu.sync_to_cpu(&mut s).unwrap();
    gpu.sync_to_cpu(&mut twin).unwrap();
    twin.iteration = s.iteration;
    for when in ["a check", "a check after a round that was cut short"] {
        gpu.leaf_measure_begin(&mut s).unwrap();
        twin.leaf_measure_begin();
        same(&s, &twin, when);
        same_values(&mut gpu, &twin);
        s.leaf_measure_end();
        twin.leaf_measure_end();
        gpu.upload_leaf_corr(&s).unwrap();
        same(&s, &twin, "after a check");
        same_values(&mut gpu, &twin);
        s.leaf_mark_moved();
        twin.leaf_mark_moved();
    }
    // a refresh ends the check that is under way
    gpu.leaf_measure_begin(&mut s).unwrap();
    twin.leaf_measure_begin();
    (s.iteration, twin.iteration) = (20, 20);
    assert!(!gpu.refresh_leaves(&mut s, 20).unwrap());
    twin.refresh_leaf_values().unwrap();
    twin.refresh_leaf3_values();
    same(&s, &twin, "a refresh during a check");
    gpu.leaf_settle(&mut s);
    twin.leaf_settle(false);
    same(&s, &twin, "the end");
    // and the solve goes on from there
    gpu.upload_leaf_corr(&s).unwrap();
    same_values(&mut gpu, &twin);

    let largest = |corr: &[f32]| corr.iter().fold(0f32, |most, x| most.max(x.abs()));
    let two = largest(&twin.leaf.as_ref().unwrap().corr);
    let three = twin.leaf3.as_ref().map(|leaf| largest(&leaf.corr));
    println!(
        "{name}: {:.1e} and {:.1e} apart, the largest are {two:.2} and {three:.2?}",
        most[0], most[1]
    );
    assert!(two > 0.05 && three.is_none_or(|three| three > 0.05));
}

/// The check on the GPU against the CPU's of the same strategies.
fn same_values(gpu: &mut MetalPreflop, s: &PreflopSolver) {
    let ((g0, e0), (g1, e1)) = (s.gaps_and_evs(), gpu.gaps_and_evs().unwrap());
    let pairs = g0.iter().zip(&g1).chain(e0.iter().zip(&e1));
    let off = pairs.fold(0f64, |most, (a, b)| most.max((a - b).abs()));
    assert!(off < 1e-3, "{g0:?} {e0:?} on the CPU, {g1:?} {e1:?}");
}

#[test]
fn cash_games_with_every_net() {
    let alone = json!({"leaf_net": "v1", "leaf_net_3p": null});
    same_answers("two seats, v1", || game(2, alone.clone()));
    for net in ["v1", "v2", "v3", "v4"] {
        for blockers in [false, true] {
            let name = format!("{net}, blockers {blockers}");
            let changes = json!({"leaf_net": net, "card_removal": blockers});
            same_answers(&name, || game(3, changes.clone()));
        }
    }
    let free = json!({"rake_pct": 0.0, "leaf_net_3p": null, "stack": 100.0});
    same_answers("no rake, no three-player net", || game(3, free.clone()));
}

#[test]
fn different_stacks_and_more_flops_than_a_batch() {
    let stacks = json!({"stacks": [40.0, 8.0, 20.0, 40.0], "stack": 40.0, "card_removal": true});
    same_answers("four stacks", || game(4, stacks.clone()));
    let build = || game(4, json!({"card_removal": true}));
    let s = build();
    let nets = Nets::of(&s).unwrap();
    let counts = nets.lay_out(&s, &Plan::new(&s).unwrap()).asked.counts;
    assert!(counts.iter().all(|&n| n > 256), "{counts:?}");
    same_answers("one stack", build);
}

/// With the shipped payout net and one of another size.
#[test]
fn tournaments() {
    let changes = json!({"rake_pct": 0.0, "bb_ante": 1.0, "stacks": [30.0, 12.0, 25.0],
        "leaf_net_icm": "v1", "icm": {"payouts": [50.0, 30.0, 20.0], "field": [25.0, 25.0],
            "bounties": {"seats": [10.0, 5.0, 20.0], "elsewhere": 5.0, "paid": 0.5}}});
    for blockers in [false, true] {
        let mut changes = changes.clone();
        changes["card_removal"] = json!(blockers);
        let build = || game(3, changes.clone());
        same_answers(&format!("payouts, blockers {blockers}"), build);
        let small = Arc::new(random_net(3, 11));
        same_answers(&format!("a small net, blockers {blockers}"), || {
            let mut s = build();
            s.install_payout_net(small.clone()).unwrap();
            s
        });
    }
}

#[test]
fn a_blend_of_refreshes() {
    for weight in [Some(0.3), None] {
        same_answers(&format!("weight {weight:?}"), || {
            let mut s = game(3, json!({"card_removal": true}));
            every(&mut s, 5, weight);
            s
        });
    }
}

/// A seat that does not learn, one that plays by a model and two locked spots:
/// there are flops that nobody sees, some of them since the lock. A blend leaves
/// those as they were.
#[test]
fn seats_that_do_not_learn() {
    let policy = BucketPolicy {
        raise_multiples: Vec::new(),
        raise_sizes: Vec::new(),
        call: (0..NUM_CLASSES)
            .map(|h| (h % 3 == 0) as u32 as f32)
            .collect(),
        raise: vec![0.0; NUM_CLASSES],
        jam: vec![0.0; NUM_CLASSES],
        raise_size: "max".into(),
    };
    let folds = BucketPolicy {
        call: vec![0.0; NUM_CLASSES],
        ..policy.clone()
    };
    let model = SeatProfile {
        name: "a caller".into(),
        buckets: vec![Some(policy); NUM_BUCKETS],
        vs_raise_bands: None,
        postflop: None,
        limp_defense: None,
        response: None,
    };
    let build = |weight: f32| {
        let mut s = game(4, json!({"card_removal": true}));
        every(&mut s, 5, Some(weight));
        for _ in 0..6 {
            s.iterate();
        }
        s.lock_point(&[], None).unwrap();
        let models = vec![None, None, Some(model.clone()), None];
        s.set_table(vec![false, true, false, false], models)
            .unwrap();
        // (the table starts over)
        for _ in 0..6 {
            s.iterate();
        }
        s.lock_point(&[2, 0, 0], Some(folds.clone())).unwrap();
        s
    };
    let s = build(1.0);
    let mut gpu = MetalPreflop::new(&s).unwrap();
    let reached = gpu.ask_nets([true, true]).unwrap().reached;
    assert!(reached.contains(&false) && reached.contains(&true));
    for weight in [1.0, 0.3] {
        let name = format!("a caller, a frozen seat and locks, weight {weight}");
        same_answers(&name, || build(weight));
    }
}

/// Where the nets have no room or are not the solver's any more, the CPU asks
/// them, and the solve is the same.
#[test]
fn the_cpu_asks_them_where_the_gpu_cannot() {
    let build = || game(3, json!({"card_removal": true}));
    let (mut a, mut b) = (build(), build());
    let mut all = MetalPreflop::new(&a).unwrap();
    let mut few = MetalPreflop::with_budget(&b, all.bytes() - 1).unwrap();
    assert!(all.runs_the_nets(&a) && !few.runs_the_nets(&b));
    assert!(few.bytes() < all.bytes());
    for _ in 0..12 {
        all.iterate(&mut a, None).unwrap();
        few.iterate(&mut b, None).unwrap();
    }
    let off = apart(&a, &b);
    assert!(off.iter().all(|&x| x < NEAR), "{off:?}");
    all.sync_to_cpu(&mut a).unwrap();
    few.sync_to_cpu(&mut b).unwrap();
    let ((_, x), (_, y)) = (a.arena_snapshot(), b.arena_snapshot());
    assert!(worst(&x, &y) < 1e-3, "{}", worst(&x, &y));

    // another net from here on, which the GPU has never seen
    let net = LeafNet::load_named(Some("v1")).unwrap();
    a.install_leaf_net(Arc::new(net)).unwrap();
    assert!(!all.runs_the_nets(&a));
    every(&mut a, 5, Some(1.0));
    let mut round = 15;
    assert!(all.refresh_leaves(&mut a, round).unwrap());
    // no nets, no kernels for them
    let plain = game(3, json!({"realization": "raw", "leaf_net_3p": null}));
    assert!(Nets::of(&plain).is_none());
    let mut gpu = MetalPreflop::new(&plain).unwrap();
    assert!(gpu.ask_nets([true, true]).is_err());
    assert!(gpu.try_iterate(&mut round, None).unwrap());
}

/// What the page counts for them before a game is built is what they take.
#[test]
fn their_memory_is_known() {
    let payouts = json!({"rake_pct": 0.0, "leaf_net_icm": "v1", "card_removal": true,
        "icm": {"payouts": [50.0, 30.0, 20.0]}});
    for (n, changes) in [
        (2, json!({"leaf_net_3p": null})),
        (3, json!({"leaf_net": "v2"})),
        (4, payouts),
        (5, json!({"leaf_net": null, "add_allin": false})),
    ] {
        let s = game(n, changes);
        let nets = Nets::of(&s).unwrap();
        let taken = nets.lay_out(&s, &Plan::new(&s).unwrap());
        let said = Sizes::named(&s.cfg).bytes(taken.asked.counts);
        assert_eq!(said, taken.bytes());
        println!("{n} seats, {:?} flops: {said} bytes", taken.asked.counts);
    }
}
