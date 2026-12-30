//! Public four-seat queries on fixed games. Each pair of FNV-1a fingerprints
//! covers the complete node JSON and all four Exploit replies, respectively,
//! from 78ccd106a. Compare serialized bytes, including -0.0, not tolerances.

use solver::{
    cards::{card_to_string, parse_cards},
    icm::{bounty::Bounties, postflop::PostflopIcm},
    multiway4::{Mw4Solver, Mw4Spot, Mw4SpotConfig, Mw4TreeConfig},
    parse_sizes,
    query::HandEdit,
    Algorithm, LockMode, PathStep, Storage,
};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

fn act(index: usize) -> PathStep {
    PathStep::Action { index }
}
fn card(c: &str) -> PathStep {
    PathStep::Card { card: c.into() }
}

fn solve(cfg: Mw4SpotConfig, storage: Storage, algo: Algorithm) -> Mw4Solver {
    let mut s = Mw4Solver::new(Arc::new(Mw4Spot::new(cfg).unwrap()), storage);
    s.algo = algo;
    for _ in 0..2 {
        assert!(s.iterate());
    }
    s
}

fn snapshot(s: &Mw4Solver, path: &[PathStep]) -> [u64; 2] {
    let v = s.node_view(path).unwrap();
    let br = [0, 1, 2, 3].map(|p| s.exploit_view(path, p).unwrap());
    let reach = s.reach_at(path).unwrap();
    for (p, player) in v.players.iter().enumerate() {
        let mass = s.compatible_mass(path, p).unwrap();
        for (i, h) in player.hands.iter().enumerate() {
            assert_eq!(h.valid.to_bits(), (mass[i] as f32).to_bits());
            assert_eq!(h.reach.to_bits(), (reach[p][i] as f32).to_bits());
            assert_eq!(h.ev.is_some(), v.live[p] && mass[i] > 0.);
            assert_eq!(h.eq.is_some(), h.ev.is_some());
            if v.live[p] {
                assert_eq!(
                    h.ev.map(f32::to_bits),
                    br[p].hands[i].cur_ev.map(f32::to_bits)
                );
            }
            if v.locked && v.player == Some(p as u8) {
                assert_eq!(h.strategy, br[p].hands[i].br_strategy);
            }
        }
    }
    [
        serde_json::to_vec(&v).unwrap(),
        serde_json::to_vec(&br).unwrap(),
    ]
    .map(|bytes| {
        bytes.iter().fold(0xcbf29ce484222325u64, |acc, &b| {
            (acc ^ u64::from(b)).wrapping_mul(0x100000001b3)
        })
    })
}

fn verify(s: &Mw4Solver, path: &[PathStep], expected: [u64; 2]) {
    assert_eq!(snapshot(s, path), expected, "{path:?}");
}

#[test]
fn raked_layers_and_bounties() {
    let mut tree = Mw4TreeConfig::uniform(20.25, 12., &parse_sizes("a").unwrap(), &[]);
    tree.stacks = [3., 6., 9., 9.];
    tree.rake_pct = 0.047;
    tree.rake_cap = 1.5;
    let mut cfg = Mw4SpotConfig::new(
        "Ks9d4c2h8d",
        [
            "AsAd,7c6c:0.23,QhJh",
            "QQ,7c6c:0.7",
            "JJ,AsAd,7d6d",
            "TcTh,5s6s,7c6c",
        ],
        tree,
    );
    let cash = solve(cfg.clone(), Storage::F32, Algorithm::Dcfr);
    verify(&cash, &[], [0xb9af701b1dbbc510, 0xb94a691f64c2bddc]);
    verify(
        &cash,
        &[act(1), act(0)],
        [0x702aa7c0dae5122e, 0x8f5711710a0517d9],
    );
    verify(
        &cash,
        &[act(1), act(1), act(1), act(1)],
        [0xce7faeb543357536, 0x91c2f94b27342b1b],
    );
    cfg.tree.rake_pct = 0.;
    cfg.tree.rake_cap = 0.;
    cfg.tree.icm = Some(PostflopIcm {
        payouts: vec![100., 55., 27., 10.],
        others: vec![20.],
        behind: None,
        field_groups: vec![],
        bounties: Some(Bounties {
            start: 10.,
            seats: vec![12., 21., 7., 16.],
            paid: 0.5,
            elsewhere: 12.,
        }),
    });
    let mut s = solve(cfg, Storage::Compressed, Algorithm::PcfrPlus);
    s.lock_node(
        &[act(1)],
        LockMode::Range {
            freqs: vec![0.31, 0.69],
        },
    )
    .unwrap();
    verify(&s, &[], [0x4ab684a30b3e8724, 0x5509f5e2cfb82f2e]);
    verify(&s, &[act(1)], [0x52ae07f98b21ac5c, 0x7af5a05d668557d2]);
    verify(
        &s,
        &[act(1), act(0)],
        [0xab4b311c8eb580f1, 0x6f1b28c98df37fd6],
    );
    verify(
        &s,
        &[act(1), act(0), act(0), act(0)],
        [0xea9bcbe059a9d2e7, 0xc7177bd63f460fe4],
    );
    verify(
        &s,
        &[act(1), act(1), act(1), act(1)],
        [0x15612fd6cb6124c8, 0x3f800524e7f1dc42],
    );
}

#[test]
fn actual_suits_and_local_locks() {
    let mut tree = Mw4TreeConfig::uniform(20., 10., &[], &[]);
    tree.sizing[0][2].bet = parse_sizes("a").unwrap();
    let mut s = solve(
        Mw4SpotConfig::new("Ks9s4s2s", ["AA,76s", "QQ,JTs", "JJ,87s", "TT,65s"], tree),
        Storage::Compressed,
        Algorithm::Dcfr,
    );
    let chance = vec![act(0); 4];
    let mut twin = chance.clone();
    twin.push(card("6h"));
    let mut other = chance.clone();
    other.push(card("6d"));
    verify(&s, &chance, [0xc830ec420f5bb87e, 0x3981824f4ea65d12]);
    verify(&s, &twin, [0xd70b394abd6720fd, 0x87f427766fa2420]);
    let untouched = snapshot(&s, &other);
    let edit = HandEdit {
        combo: "7c6c".into(),
        freqs: vec![0., 1.],
    };
    s.lock_node(&twin, LockMode::Hands { edits: vec![edit] })
        .unwrap();
    assert!(s.lock_at(&other).unwrap().is_none());
    assert_eq!(snapshot(&s, &other), untouched);
    verify(&s, &twin, [0xfd4424281eb3a6b0, 0x50675e2fd94523e5]);
    verify(&s, &chance, [0x52c269b19352c16f, 0xbed7cb7ba82580b1]);

    let reach = s.reach_at(&twin).unwrap();
    let mix = s.lock_at(&twin).unwrap().unwrap().to_vec();
    assert!(s.unlock_node(&twin).unwrap());
    assert!(!s.unlock_node(&twin).unwrap());
    assert!(s.lock_at(&twin).unwrap().is_none());
    s.lock_node(&twin, LockMode::Freeze).unwrap();
    let frozen = s.lock_at(&twin).unwrap().unwrap();
    assert_ne!(frozen, mix);
    assert_eq!(s.reach_at(&twin).unwrap(), reach);
    snapshot(&s, &twin);

    let mut invalid = chance;
    invalid.push(card("Ks"));
    let error = s.reach_at(&invalid).unwrap_err();
    assert_eq!(s.lock_at(&invalid).unwrap_err(), error);
    assert_eq!(s.unlock_node(&invalid).unwrap_err(), error);
    assert_eq!(s.node_view_until(&invalid, &|| true).unwrap_err(), error);
    assert!(s.exploit_view(&twin, 4).is_err());
}

#[test]
fn two_deals_and_interruptions() {
    let mut tree = Mw4TreeConfig::uniform(20., 9., &[], &[]);
    for street in [0, 2] {
        tree.sizing[0][street].bet = parse_sizes("a").unwrap();
    }
    let mut cfg = Mw4SpotConfig::new("Ks9s4s", ["AsAd", "KcKh", "8s8d", "5s6d"], tree);
    let keep = parse_cards("Ks9s4sAsAdKcKh8s8d5s6d2c2hJsJdAcAh").unwrap();
    cfg.dead = (0..52)
        .filter(|c| !keep.contains(c))
        .map(card_to_string)
        .collect();
    let s = solve(cfg, Storage::F32, Algorithm::PcfrPlus);
    let calls = AtomicUsize::new(0);
    let quit = || calls.fetch_add(1, Ordering::Relaxed) >= 3;
    assert!(s.node_view_until(&[], &quit).unwrap().is_none());
    calls.store(0, Ordering::Relaxed);
    assert!(s.exploit_view_until(&[], 1, &quit).unwrap().is_none());
    verify(&s, &[], [0x219f6e6727c292f6, 0x32108ce4160d0c2b]);
    verify(
        &s,
        &[act(1), act(1), act(1), act(1)],
        [0x530edc6bedbc0f91, 0x6bede101d7f9002e],
    );
    let mut path = vec![act(0); 4];
    path.push(card("2h"));
    verify(&s, &path, [0x201b5963a5d613ef, 0x76c1e433ffe25212]);
    path.extend(vec![act(0); 4]);
    path.push(card("Ac"));
    verify(&s, &path, [0x533128e7fd1bf8fa, 0xe8bee5c84ee2c54d]);
}

#[test]
fn zero_frequency_action_is_still_priced_for_its_actor() {
    let cfg = Mw4SpotConfig::new(
        "2c4d7h9sJc",
        ["AhAd", "KsKh:1e-22", "QcQd:1e-22", "TcTd:1e-22"],
        Mw4TreeConfig::uniform(20., 12., &parse_sizes("a").unwrap(), &[]),
    );
    let mut s = solve(cfg, Storage::F32, Algorithm::Dcfr);
    let edit = HandEdit {
        combo: "AhAd".into(),
        freqs: vec![1., 0.],
    };
    s.lock_node(&[], LockMode::Hands { edits: vec![edit] })
        .unwrap();
    let v = s.node_view(&[]).unwrap();
    let h = &v.players[0].hands[0];
    assert_eq!(h.valid, 0.);
    assert!(h.evs.as_ref().unwrap()[1].is_some());
    let jam = s.node_view(&[act(1)]).unwrap();
    assert_eq!(jam.players[0].hands[0].reach, 0.);
    assert!(jam.players[1..].iter().all(|p| p.hands[0].ev.is_none()));
    verify(&s, &[], [0xb81262b269f0bfe3, 0xa42f8decfcc28842]);
    verify(&s, &[act(1)], [0x9b4066ac274aff22, 0x74425713399b0de7]);
}

#[test]
fn same_contenders_two_layers_and_multiway_ties() {
    // All players tie on the board. A fold before the two calls leaves
    // three contenders for two layers and three samples per hand.
    let mut tree = Mw4TreeConfig::uniform(17.25, 12.5, &parse_sizes("a").unwrap(), &[]);
    tree.rake_pct = 0.051;
    tree.rake_cap = 1.87;
    for range in ["AA,KK,87s:0.23", "22+,87s:0.23"] {
        let cfg = Mw4SpotConfig::new("AsKsQsJsTs", [range; 4], tree.clone());
        let s = Mw4Solver::new(Arc::new(Mw4Spot::new(cfg).unwrap()), Storage::F32);
        let path = [act(1), act(0), act(1), act(1)];
        assert!(s.node_view_until(&path, &|| true).unwrap().is_none());
        assert!(s.exploit_view_until(&path, 1, &|| true).unwrap().is_none());
        let view = s.node_view(&path).unwrap();
        assert_eq!(view.live, [true, false, true, true]);
        for h in &view.players[0].hands {
            assert_eq!(h.eq, Some(1. / 3.));
        }
        let expected = if view.players[0].hands.len() < 36 {
            [0xfcd6853054c0317d, 0x97bc351d21d2ea7f]
        } else {
            [0x3c7130750ffc0285, 0xb8543c18a1c76671]
        };
        verify(&s, &path, expected);
    }
}
