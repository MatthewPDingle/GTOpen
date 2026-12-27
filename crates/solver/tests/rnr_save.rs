//! A saved trust game must continue exactly as if it had stayed open.
use std::{fs, sync::Arc};

use serde_json::{json, Value};
use solver::{
    preflop::{archetypes, equity::EquityTable, PreflopSolver},
    Algorithm, Solver, Spot, Storage,
};

struct Save(String);

impl Save {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("gtopen-rnr-{}-{name}", std::process::id()));
        Self(path.to_str().unwrap().into())
    }

    fn bytes(&self) -> Vec<u8> {
        fs::read(&self.0).unwrap()
    }
}

impl Drop for Save {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn river(storage: Storage, villain: usize) -> Solver {
    locked(storage, villain, river_config())
}

fn river_config() -> Value {
    json!({
        "board": "Ks7h2d3c4s", "range_oop": "QQ,JJ,TT,99,AhKh,87s,A5s",
        "range_ip": "AA,KK,AQs,JTs,T9s,65s",
        "tree": {"starting_pot": 60.0, "effective_stack": 300.0,
            "oop": [{},{},{"bet":[{"PotPct":75.0}], "raise":[{"PotPct":100.0}]}],
            "ip": [{},{},{"bet":[{"PotPct":75.0}], "raise":[{"PotPct":100.0}]}]}
    })
}

fn locked(storage: Storage, villain: usize, config: Value) -> Solver {
    let cfg = serde_json::from_value(config).unwrap();
    let mut s = Solver::with_storage(Arc::new(Spot::new(cfg).unwrap()), storage);
    for _ in 0..15 {
        s.iterate();
    }
    let stats = serde_json::from_value(json!({
        "cbet":[80,70,70], "fold_to_bet":[70,70,70], "raise_bet":5, "donk":5, "bet_size":"min"
    }))
    .unwrap();
    assert!(
        s.lock_profile(villain, &stats, Some(villain))
            .unwrap()
            .locked
            > 0
    );
    s
}

fn table() -> PreflopSolver {
    profiled_table(table_config())
}

fn table_config() -> Value {
    json!({
        "positions":["BTN","SB","BB"], "posts":[0,0.5,1.0], "stack":20.0,
        "open_raises":[2.5], "raise_mults":[3.0], "max_raises":2, "add_allin":true,
        "limp":false, "realization":"raw"
    })
}

fn profiled_table(config: Value) -> PreflopSolver {
    let cfg = serde_json::from_value(config).unwrap();
    let eq = EquityTable::load_or_build_exact(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../cache/preflop_eq169_exact.bin"
    ));
    let mut s = PreflopSolver::new(cfg, Arc::new(eq)).unwrap();
    for _ in 0..5 {
        s.iterate();
    }
    let mut profiles = vec![None; 3];
    for (seat, name) in [(0, "Maniac"), (2, "Calling station")] {
        let stats = archetypes()
            .into_iter()
            .find(|(n, _)| *n == name)
            .unwrap()
            .1;
        profiles[seat] = Some(s.generate_profile(seat, &stats, name).unwrap().0);
    }
    s.set_table(vec![false; 3], profiles).unwrap();
    for _ in 0..5 {
        s.iterate();
    }
    s.set_hero(Some(1)).unwrap();
    s
}

fn parts(bytes: &[u8]) -> (&[u8], Value, &[u8]) {
    let mut parts = bytes.splitn(3, |&b| b == b'\n');
    let magic = parts.next().unwrap();
    let header = serde_json::from_slice(parts.next().unwrap()).unwrap();
    (magic, header, parts.next().unwrap())
}

// For these two fixtures the first four blocks are the main postflop
// arenas, or the preflop table plus its two hero backup blocks. Both are
// followed by the free regrets and strategy sums.
fn check_corruption(file: &Save, load: impl Fn() -> Result<(), String>, changes: &[(&str, Value)]) {
    let good = file.bytes();
    let (magic, header, payload) = parts(&good);
    let write = |magic: &[u8], header: &Value, payload: &[u8]| {
        let json = serde_json::to_vec(header).unwrap();
        fs::write(&file.0, [magic, b"\n", &json, b"\n", payload].concat()).unwrap();
    };
    // Prove the re-encoded baseline succeeds, so a broken test serializer
    // cannot make every rejection pass.
    write(magic, &header, payload);
    load().unwrap();
    // A JSON Value silently drops the first of two identical keys.
    // Write the conflicting field directly into an otherwise valid file.
    let json = serde_json::to_string(&header).unwrap();
    let duplicate = json.replacen(r#""trust":"#, r#""trust":1.75,"trust":"#, 1);
    assert_ne!(duplicate, json);
    fs::write(
        &file.0,
        [magic, b"\n", duplicate.as_bytes(), b"\n", payload].concat(),
    )
    .unwrap();
    assert!(load().is_err(), "ambiguous trust level");
    let mut legacy = magic.to_vec();
    *legacy.last_mut().unwrap() = b'2';
    write(&legacy, &header, payload);
    assert!(load().is_err(), "RNR under a plain magic");
    let mut missing = header.clone();
    missing.as_object_mut().unwrap().remove("rnr");
    write(magic, &missing, payload);
    assert!(load().is_err(), "missing read settings");
    for (field, invalid) in [
        ("/rnr/trust", json!(-0.1)),
        ("/rnr/trust", json!(1.1)),
        ("/rnr/trust", json!(1e100)),
        ("/rnr/trust", json!(null)),
    ]
    .iter()
    .chain(changes)
    {
        let mut bad = header.clone();
        *bad.pointer_mut(field).unwrap() = invalid.clone();
        write(magic, &bad, payload);
        assert!(load().is_err(), "accepted {field} = {invalid}");
    }

    let mut offset = 0;
    for block in 0..6 {
        let len = u64::from_le_bytes(payload[offset..offset + 8].try_into().unwrap()) as usize;
        if block >= 4 {
            assert_ne!(len, 0);
            let mut bad = payload.to_vec();
            bad[offset..offset + 8].copy_from_slice(&u64::MAX.to_le_bytes());
            write(magic, &header, &bad);
            assert!(load().is_err(), "wrong block {block} length");
            write(magic, &header, &payload[..offset]);
            assert!(load().is_err(), "missing block {block}");
            for value in [f32::NAN, if block == 5 { -1.0 } else { f32::INFINITY }] {
                let mut bad = payload.to_vec();
                bad[offset + 8..offset + 12].copy_from_slice(&value.to_ne_bytes());
                write(magic, &header, &bad);
                assert!(load().is_err(), "accepted {value} in block {block}");
            }
        }
        offset += 8 + len * 4;
    }
    assert_eq!(offset, payload.len());
    write(magic, &header, &payload[..offset - 1]);
    assert!(load().is_err(), "truncated last block");
    write(magic, &header, &[payload, &[0]].concat());
    assert!(load().is_err(), "trailing data");
}

#[test]
fn corrupt_postflop_rnr() {
    let file = Save::new("corrupt.gto");
    let mut s = river(Storage::F32, 1);
    s.set_trust(Some(0.5)).unwrap();
    s.iterate();
    s.save(&file.0).unwrap();
    let label = parts(&file.bytes()).1["lock_labels"][0].clone();
    check_corruption(
        &file,
        || Solver::load(&file.0).map(drop),
        &[
            ("/rnr/villain", json!(2)),
            ("/rnr/villain", json!(0)),
            ("/rnr/trust", json!(1.0)),
            ("/lock_labels", json!([])),
            ("/lock_labels", json!([label, label])),
            ("/locks", json!([])),
        ],
    );
}

#[test]
fn corrupt_preflop_rnr() {
    let file = Save::new("corrupt.gtop");
    let mut s = table();
    s.set_trust(Some(0.5)).unwrap();
    s.iterate();
    s.save_game(&file.0).unwrap();
    check_corruption(
        &file,
        || PreflopSolver::load_game(&file.0, s.eq.clone()).map(drop),
        &[
            ("/hero", json!(null)),
            ("/hero", json!(3)),
            ("/seat_frozen/0", json!(false)),
            ("/rnr/seats", json!([])),
            ("/rnr/seats", json!([2, 0])),
            ("/rnr/seats", json!([0, 0])),
            ("/rnr/seats", json!([0, 3])),
            ("/seat_profiles/2", json!(null)),
            ("/hero_backup/0", json!(2)),
        ],
    );
}

#[test]
fn save_before_the_first_trust_iteration() {
    let file = Save::new("first.gtop");
    let mut a = table();
    a.set_trust(Some(0.5)).unwrap();
    a.save_game(&file.0).unwrap();
    let mut b = PreflopSolver::load_game(&file.0, a.eq.clone()).unwrap();
    assert_eq!(b.iteration, 0);
    a.iterate();
    b.iterate();
    a.save_game(&file.0).unwrap();
    let expected = file.bytes();
    b.save_game(&file.0).unwrap();
    assert_same_payload(&expected, &file.bytes());

    let file = Save::new("first.gto");
    let mut a = river(Storage::F32, 0);
    a.algo = Algorithm::PcfrPlus;
    a.set_trust(Some(0.5)).unwrap();
    let bytes_before = a.arena_bytes();
    assert!(!a.has_preds());
    a.save(&file.0).unwrap();
    // Saving before the first PCFR+ RNR round must not allocate prediction or
    // free arenas on `a`, keeping the server's PCFR+ RAM gate intact.
    assert!(!a.has_preds());
    assert_eq!(a.arena_bytes(), bytes_before);
    let mut b = Solver::load(&file.0).unwrap();
    assert_eq!(b.iteration, 0);
    a.iterate();
    b.iterate();
    a.save(&file.0).unwrap();
    let expected = file.bytes();
    b.save(&file.0).unwrap();
    assert_same_payload(&expected, &file.bytes());
}

#[test]
fn preflop_load_cap_includes_free_seats() {
    // Isolate the RAM limit from other tests in this process.
    if let Ok(path) = std::env::var("RNR_TEST_SAVE") {
        let eq = Arc::new(EquityTable::load_or_build_exact(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../cache/preflop_eq169_exact.bin"
        )));
        let plain = std::env::var("RNR_TEST_PLAIN").unwrap();
        PreflopSolver::load_game(&plain, eq.clone()).unwrap();
        let result = PreflopSolver::load_game(&path, eq);
        assert!(matches!(result, Err(e) if e.contains("PREFLOP_MAX_ARENA_MB")));
        return;
    }
    let plain = Save::new("cap-plain.gtop");
    let rnr = Save::new("cap-trust.gtop");
    let mut s = table();
    s.save_game(&plain.0).unwrap();
    let plain_mb = s.arena_mb();
    s.set_trust(Some(0.5)).unwrap();
    s.iterate();
    assert!(s.arena_mb() > plain_mb);
    s.save_game(&rnr.0).unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "preflop_load_cap_includes_free_seats"])
        .env("RNR_TEST_PLAIN", &plain.0)
        .env("RNR_TEST_SAVE", &rnr.0)
        .env("PREFLOP_MAX_NODES", "100000")
        .env(
            "PREFLOP_MAX_ARENA_MB",
            (s.arena_mb() - 0.000001).to_string(),
        )
        .status()
        .unwrap();
    assert!(result.success());
}

// Compare all the raw blocks, including the free types' regrets (not exposed
// by a strategy query) and their sums. Neither may be re-seeded on load.
fn assert_same_payload(a: &[u8], b: &[u8]) {
    let a = parts(a).2;
    let b = parts(b).2;
    assert_eq!(a.len(), b.len());
    assert_eq!(
        a.iter().zip(b).position(|(x, y)| x != y),
        None,
        "first differing byte"
    );
}

#[test]
fn postflop_rnr_save_and_resume() {
    let file = Save::new("roundtrip.gto");
    for (storage, algo, villain, trust) in [
        (Storage::F32, Algorithm::Dcfr, 1, 0.5f32),
        (Storage::Compressed, Algorithm::Dcfr, 0, 0.0),
        (Storage::F32, Algorithm::PcfrPlus, 0, 0.37123457),
        (Storage::Compressed, Algorithm::PcfrPlus, 1, 0.85),
    ] {
        let mut a = river(storage, villain);
        a.set_trust(Some(trust)).unwrap();
        a.algo = algo;
        for _ in 0..13 {
            a.iterate();
        }
        a.save(&file.0).unwrap();
        let mut b = Solver::load_with_storage(&file.0, storage).unwrap();
        assert_eq!(b.trust().map(f32::to_bits), Some(trust.to_bits()));
        assert_eq!(b.read_villain(), Some(villain));
        assert_eq!(b.arena_bytes(), a.arena_bytes());
        assert_eq!(b.algo, algo);
        for rounds in [0, 7] {
            for _ in 0..rounds {
                a.iterate();
                b.iterate();
            }
            assert_eq!(b.iteration, a.iteration);
            assert_eq!(b.exploitability().to_bits(), a.exploitability().to_bits());
            a.save(&file.0).unwrap();
            let saved = file.bytes();
            assert_eq!(parts(&saved).0, b"GTOSOLVE5");
            b.save(&file.0).unwrap();
            assert_same_payload(&saved, &file.bytes());
        }
    }
}

#[test]
fn compressed_turn_matches_an_independent_uninterrupted_run() {
    // Both unseen suits share river branches. Saving materializes them,
    // so the control never calls save() until both runs are finished.
    let run = |n| {
        let mut s = locked(
            Storage::Compressed,
            1,
            json!({
                "board": "Kh9h5d2d", "range_oop": "AA,KK,KQs,QJs,A9s",
                "range_ip": "QQ,JJ,TT,AKs,JTs,65s",
                "tree": {"starting_pot": 60.0, "effective_stack": 120.0,
                    "oop": [{},{"bet":[{"PotPct":75.0}]},{"bet":[{"PotPct":75.0}]}],
                    "ip": [{},{"bet":[{"PotPct":75.0}]},{"bet":[{"PotPct":75.0}]}]}
            }),
        );
        s.algo = Algorithm::CfrPlus;
        s.set_trust(Some(0.5)).unwrap();
        for _ in 0..n {
            s.iterate();
        }
        s
    };
    let file = Save::new("turn.gto");
    let mut control = run(10);
    run(7).save(&file.0).unwrap();
    let mut resumed = Solver::load_with_storage(&file.0, Storage::Compressed).unwrap();
    for _ in 0..3 {
        resumed.iterate();
    }
    assert_eq!(resumed.iteration, control.iteration);
    assert_eq!(
        resumed.exploitability().to_bits(),
        control.exploitability().to_bits()
    );
    control.save(&file.0).unwrap();
    let expected = file.bytes();
    resumed.save(&file.0).unwrap();
    assert_same_payload(&expected, &file.bytes());
}

#[test]
fn preflop_rnr_save_and_resume() {
    let file = Save::new("roundtrip.gtop");
    for trust in [0.5f32, 0.0, 1.0, 0.37123457] {
        let mut a = table();
        a.prune = false;
        a.set_trust(Some(trust)).unwrap();
        for _ in 0..11 {
            a.iterate();
        }
        a.save_game(&file.0).unwrap();
        let mut b = PreflopSolver::load_game(&file.0, a.eq.clone()).unwrap();
        assert_eq!(b.trust().map(f32::to_bits), Some(trust.to_bits()));
        assert_eq!(b.hero, Some(1));
        assert_eq!(b.trust_seats(), [0, 2]);
        assert_eq!(b.prune, a.prune);
        for rounds in [0, 7] {
            for _ in 0..rounds {
                a.iterate();
                b.iterate();
            }
            assert_eq!(b.iteration, a.iteration);
            let values = |s: &PreflopSolver| {
                let (gaps, evs) = s.gaps_and_evs();
                let r = s.trust_readout().unwrap();
                gaps.into_iter()
                    .chain(evs)
                    .chain([
                        r.hero_ev_vs_read,
                        r.hero_ev_vs_mixture,
                        r.hero_ev_vs_adapting,
                    ])
                    .map(f64::to_bits)
                    .collect::<Vec<_>>()
            };
            assert_eq!(values(&a), values(&b));
            a.save_game(&file.0).unwrap();
            let saved = file.bytes();
            assert_eq!(parts(&saved).0, b"GTOPREFLOPG");
            b.save_game(&file.0).unwrap();
            assert_same_payload(&saved, &file.bytes());
        }
        // The extra blocks follow the hero backup, which still restores the table.
        a.set_hero(None).unwrap();
        b.set_hero(None).unwrap();
        assert_eq!(b.iteration, 5);
        assert_eq!(a.arena_snapshot(), b.arena_snapshot());
    }
}

#[test]
fn trust_formats_keep_the_payout_rules() {
    // The RNR magic supersedes the older ICM and side-game versions only
    // while active. The payout rules must still be there on both reads.
    let post = Save::new("payouts.gto");
    let pre = Save::new("payouts.gtop");
    let mut tournament = river_config();
    tournament["tree"]["icm"] = json!({"payouts":[70,30], "others":[150]});
    let mut side = river_config();
    side["tree"]["side_gains"] = json!([[4, -4], [-1, 1]]);
    for (cfg, plain) in [(tournament, b"GTOSOLVE3"), (side, b"GTOSOLVE4")] {
        let mut s = locked(Storage::F32, 1, cfg);
        for (trust, magic) in [(None, plain), (Some(0.375), b"GTOSOLVE5")] {
            s.set_trust(trust).unwrap();
            s.iterate();
            s.save(&post.0).unwrap();
            assert_eq!(parts(&post.bytes()).0, magic);
            let back = Solver::load(&post.0).unwrap();
            assert_eq!(back.trust(), trust);
            assert_eq!(back.spot.config.tree.icm, s.spot.config.tree.icm);
            assert_eq!(
                back.spot.config.tree.side_gains,
                s.spot.config.tree.side_gains
            );
        }
    }

    let mut tournament = table_config();
    tournament["icm"] = json!({"payouts":[70,30]});
    let mut side = table_config();
    side["side_game"] = json!({"kind":"stand_up","amount":2,"standing":[true,true,true]});
    for (cfg, plain) in [(tournament, b"GTOPREFLOP6"), (side, b"GTOPREFLOPF")] {
        let mut s = profiled_table(cfg);
        for (trust, magic) in [(None, plain), (Some(0.375), b"GTOPREFLOPG")] {
            s.set_trust(trust).unwrap();
            s.iterate();
            s.save_game(&pre.0).unwrap();
            assert_eq!(parts(&pre.bytes()).0, magic);
            let back = PreflopSolver::load_game(&pre.0, s.eq.clone()).unwrap();
            assert_eq!(back.trust(), trust);
            assert_eq!(back.cfg.icm, s.cfg.icm);
            assert_eq!(back.cfg.side_game, s.cfg.side_game);
        }
    }
}

#[test]
fn inactive_dials_keep_the_old_formats() {
    let file = Save::new("plain.gto");
    let mut s = river(Storage::F32, 1);
    s.save(&file.0).unwrap();
    let plain = file.bytes();
    assert_eq!(parts(&plain).0, b"GTOSOLVE2");
    assert!(parts(&plain).1.get("rnr").is_none());
    s.set_trust(Some(1.0)).unwrap();
    s.save(&file.0).unwrap();
    assert!(plain == file.bytes());
    assert_eq!(Solver::load(&file.0).unwrap().trust(), None);

    let file = Save::new("plain.gtop");
    let mut s = table();
    s.save_game(&file.0).unwrap();
    let plain = file.bytes();
    assert_eq!(parts(&plain).0, b"GTOPREFLOP2");
    assert!(parts(&plain).1.get("rnr").is_none());
    let loaded = PreflopSolver::load_game(&file.0, s.eq.clone()).unwrap();
    assert_eq!(loaded.trust(), None);
    assert_eq!(loaded.hero, Some(1));
    s.set_trust(Some(0.5)).unwrap();
    s.iterate();
    s.set_hero(None).unwrap();
    s.save_game(&file.0).unwrap();
    assert_eq!(parts(&file.bytes()).0, b"GTOPREFLOP2");
}
