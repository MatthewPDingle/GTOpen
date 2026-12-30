//! Small saves (`Solver::save_small`): what each hand does, packed. A loaded
//! one must answer what the solve answered, and go on from there.

use std::{path::PathBuf, sync::Arc};

use solver::{
    game::Dealt,
    tree::{parse_sizes, StreetSizing, TreeConfig, KIND_ACTION},
    Algorithm, LockMode, PathStep, Solver, Spot, SpotConfig, Storage,
};

fn sizing(bet: &str, raise: &str) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    }
}

fn config(board: &str) -> SpotConfig {
    let sizes = || [sizing("50", ""), sizing("50", "60"), sizing("50 a", "60")];
    SpotConfig {
        board: board.to_string(),
        range_oop: "TT,99,88,77,AKs,AQs,AJs:0.5,JTs,T9s,87s,AKo,KQo".to_string(),
        range_ip: "QQ:0.3,JJ,TT,AKs,KQs,QJs,T9s,98s,AQo".to_string(),
        tree: TreeConfig {
            starting_pot: 60.0,
            effective_stack: 200.0,
            oop: sizes(),
            ip: sizes(),
            ..Default::default()
        },
    }
}

/// Unique per test, so the parallel test threads cannot collide.
fn path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("gto_save_small_{}_{tag}.gto", std::process::id()))
}

fn solved(board: &str, rounds: u32, storage: Storage) -> Solver {
    let mut s = Solver::with_storage(Arc::new(Spot::new(config(board)).unwrap()), storage);
    for _ in 0..rounds {
        s.iterate();
    }
    s
}

/// Save `s` in the small kind and open it again.
fn through_file(s: &Solver, tag: &str, storage: Storage) -> Solver {
    let path = path(tag);
    s.save_small(path.to_str().unwrap(), Some(0.25)).unwrap();
    let back = Solver::load_with_storage(path.to_str().unwrap(), storage).unwrap();
    std::fs::remove_file(path).unwrap();
    back
}

fn pct(s: &Solver) -> f64 {
    s.exploitability() / s.spot.tree.config.starting_pot * 100.0
}

/// The largest difference of two solves' shares over every decision, and the
/// mean one. Branches left out by suit symmetry are filled in first.
fn apart(a: &mut Solver, b: &mut Solver) -> (f32, f64) {
    a.ensure_symmetric();
    b.ensure_symmetric();
    let (mut most, mut sum, mut n) = (0f32, 0f64, 0u32);
    for (i, node) in a.spot.tree.nodes.iter().enumerate() {
        if node.kind != KIND_ACTION {
            continue;
        }
        let (x, y) = (
            a.average_strategy(i as u32, node),
            b.average_strategy(i as u32, node),
        );
        for (x, y) in x.iter().zip(&y) {
            most = most.max((x - y).abs());
            sum += (x - y).abs() as f64;
            n += 1;
        }
    }
    (most, sum / n as f64)
}

#[test]
fn a_loaded_solve_plays_what_was_saved() {
    // a river, a turn, and flops with a suit swap, two, and none
    for (board, rounds) in [
        ("KsQs2d7h7c", 200),
        ("KsQs2d7h", 100),
        ("KsQs2d", 40),
        ("KsQh2d", 40),
        ("Ks7s2s", 40),
    ] {
        for storage in [Storage::Compressed, Storage::F32] {
            let mut s = solved(board, rounds, storage);
            let before = pct(&s);
            let mut t = through_file(&s, &format!("{board}{storage:?}"), storage);
            assert_eq!((t.iteration, t.algo), (rounds, Algorithm::Dcfr));
            let after = pct(&t);
            assert!(
                (after - before).abs() < 0.02,
                "{board} {storage:?}: {before}% of the pot became {after}%"
            );
            let (most, mean) = apart(&mut s, &mut t);
            // the most is a hand that hardly gets there, in steps of 1/60
            assert!(
                most < 0.02 && mean < 1e-3,
                "{board} {storage:?}: off by {most} at most, {mean} on average"
            );
            // PRACTICE deals hands there as on the solve
            assert!(s.can_deal_at(&[]).unwrap() && t.can_deal_at(&[]).unwrap());
        }
    }
}

#[test]
fn a_small_save_is_small() {
    let mut s = solved("KsQs2d", 40, Storage::Compressed);
    let (small, full) = (path("size_small"), path("size_full"));
    s.save_small(small.to_str().unwrap(), None).unwrap();
    s.save(full.to_str().unwrap()).unwrap();
    let len = |p: &PathBuf| std::fs::metadata(p).unwrap().len();
    let times = len(&full) as f64 / len(&small) as f64;
    std::fs::remove_file(small).unwrap();
    std::fs::remove_file(full).unwrap();
    assert!(times > 20.0, "only {times:.1} times smaller");
}

/// Opening and saving again changes nothing, so a solve does not wear out.
#[test]
fn saving_what_was_loaded_gives_the_same_file() {
    let both = [Storage::Compressed, Storage::F32];
    for storage in both {
        let s = solved("KsQs2d7h", 60, storage);
        let (a, b) = (path("again_a"), path("again_b"));
        let (a, b) = (a.to_str().unwrap(), b.to_str().unwrap());
        s.save_small(a, Some(0.4)).unwrap();
        for opened in both {
            let t = Solver::load_with_storage(a, opened).unwrap();
            t.save_small(b, Some(0.4)).unwrap();
            assert!(
                std::fs::read(a).unwrap() == std::fs::read(b).unwrap(),
                "solved in {storage:?}, opened in {opened:?}"
            );
        }
        std::fs::remove_file(a).unwrap();
        std::fs::remove_file(b).unwrap();
    }
}

/// A player model multiplies the shares it finds, so it can bring a hand to
/// fold that folds once in 10,000 times and not one that never does. Those come
/// to no step of 1/960. Without their traces (`pack.rs`) the model missed its
/// percentages by 2 and 12 points more here, and 3% of the pot was lost.
#[test]
fn a_player_model_finds_in_a_small_save_what_it_finds_in_the_solve() {
    // folds to nearly everything
    let stats = serde_json::from_str(
        r#"{"cbet":[60,55,50],"fold_to_bet":[70,70,75],"raise_bet":0,"donk":30}"#,
    )
    .unwrap();
    // the most it misses a percentage by, and the most to be won against it in
    // percent of the pot
    let model = |s: &mut Solver| {
        let rows = s.lock_profile(1, &stats, None).unwrap().rows;
        let miss = rows.iter().map(|r| (r.achieved - r.target).abs());
        let [mine, model] = &s.spot.weights;
        let best = s.traverse_br(0, 0, model, Dealt::default());
        let best = best.iter().zip(mine).map(|(v, w)| (v * w) as f64);
        let pot = s.spot.tree.config.starting_pot * s.pair_weight_sum();
        let best = best.sum::<f64>() / pot * 100.0;
        (miss.fold(0f32, f32::max), best)
    };
    for board in ["KsQs2d7h", "Td9s6s4h"] {
        let mut s = solved(board, 100, Storage::Compressed);
        let opened = [Storage::Compressed, Storage::F32]
            .map(|storage| through_file(&s, &format!("model{board}{storage:?}"), storage));
        let (miss, best) = model(&mut s);
        for mut t in opened {
            let (missed, found) = model(&mut t);
            assert!(
                (missed - miss).abs() < 0.5 && (found - best).abs() < 0.25,
                "{board}: {miss} points off and {best}% of the pot, opened {missed} and {found}"
            );
        }
    }
}

/// How much longer it takes than going on without the file. One board says
/// little about it: DCFR takes from 0.9 to 1.4 times as long.
#[test]
fn solving_goes_on_from_a_small_save() {
    for (algo, boards) in [
        (Algorithm::Dcfr, &["KsQs2d7h", "8h7h3d2s", "Td9s6s4h"][..]),
        (Algorithm::CfrPlus, &["KsQs2d7h"]),
        (Algorithm::PcfrPlus, &["KsQs2d7h"]),
    ] {
        let to = |s: &mut Solver, goal: f64| {
            let start = s.iteration;
            while pct(s) > goal && s.iteration < start + 2000 {
                for _ in 0..5 {
                    s.iterate();
                }
            }
            s.iteration - start
        };
        let (mut whole, mut small) = (0, 0);
        for board in boards {
            let mut s = Solver::with_storage(
                Arc::new(Spot::new(config(board)).unwrap()),
                Storage::Compressed,
            );
            s.algo = algo;
            let first = to(&mut s, 0.3);
            let mut t = through_file(&s, &format!("on{algo:?}{board}"), Storage::Compressed);
            assert_eq!(t.algo, algo);
            let (a, b) = (to(&mut s, 0.1), to(&mut t, 0.1));
            println!("{algo:?} {board}: {first} rounds to 0.3%, then {a}, from the small save {b}");
            (whole, small) = (whole + a, small + b);
        }
        assert!(
            small as f64 <= whole as f64 * 1.35 + 10.0,
            "{algo:?}: {whole} rounds from 0.3 to 0.1%, from the small saves {small}"
        );
    }
}

/// Going on from an accurate solve must not undo it. With one regret size for
/// all hands that play alike, as the fork's files have, the first of these got
/// 1.3 times worse on the way, and other turns up to 5 times.
#[test]
fn going_on_from_an_accurate_save_does_not_make_it_worse() {
    for board in ["KsQs2d7h", "8h7h3d2s", "Td9s6s4h"] {
        let mut s = solved(board, 0, Storage::Compressed);
        while pct(&s) > 0.05 {
            for _ in 0..10 {
                s.iterate();
            }
        }
        let mut t = through_file(&s, &format!("accurate{board}"), Storage::Compressed);
        let start = pct(&t);
        let mut worst = start;
        for _ in 0..20 {
            for _ in 0..5 {
                t.iterate();
            }
            worst = worst.max(pct(&t));
        }
        println!(
            "{board}: {} rounds, {start}% of the pot, {worst}% at worst",
            s.iteration
        );
        assert!(
            worst < start * 1.2 && pct(&t) < start,
            "{board}: {start}% of the pot became {worst}% on the way"
        );
    }
}

#[test]
fn a_solve_that_never_ran_can_be_saved() {
    let mut s = solved("KsQs2d7h", 0, Storage::Compressed);
    let mut t = through_file(&s, "zero", Storage::Compressed);
    assert_eq!(t.iteration, 0);
    // (a third of a hand's play is written as a third of its weight)
    assert!(apart(&mut s, &mut t).0 < 1e-6);
    for _ in 0..40 {
        s.iterate();
        t.iterate();
    }
    let (s, t) = (pct(&s), pct(&t));
    assert!((s - t).abs() < 1e-5, "{s} from nothing, {t} from the file");
}

/// A player whose play is a model's, not the solver's.
fn against_a_model(s: &mut Solver) {
    let stats = serde_json::from_str(
        r#"{"cbet":[80,60,40],"fold_to_bet":[65,60,55],"raise_bet":8,"donk":10}"#,
    )
    .unwrap();
    s.lock_profile(1, &stats, Some(1)).unwrap();
}

/// Against a player model a solve begins again at round 0, but plays as before
/// until the first round is over. Stopped before that, it is saved as it plays.
#[test]
fn a_solve_stopped_before_its_first_round_keeps_its_play() {
    let mut s = solved("KsQs2d7h", 120, Storage::Compressed);
    against_a_model(&mut s);
    s.restart_after_locks(s.iteration);
    assert_eq!(s.iteration, 0);
    let mut t = through_file(&s, "restarted", Storage::Compressed);
    let (most, _) = apart(&mut s, &mut t);
    assert!(most < 0.02, "off by {most}");
}

/// Locks are kept to the last digit, and so is the play under them: taking
/// a lock off shows what was solved.
#[test]
fn locks_names_and_labels_ride_along() {
    let mut s = solved("KsQs2d7h", 60, Storage::Compressed);
    s.positions = Some(["BB".into(), "BTN".into()]);
    let act = |index| PathStep::Action { index };
    // the first player always bets; the second folds a third to it
    let lock = |freqs: &[f32]| LockMode::Range {
        freqs: freqs.to_vec(),
    };
    s.lock_node(&[], lock(&[0.0, 1.0]), "OOP bets".into())
        .unwrap();
    s.lock_node(&[act(1)], lock(&[1.0, 2.0, 0.0]), "IP to the bet".into())
        .unwrap();
    let mut t = through_file(&s, "locks", Storage::Compressed);
    assert_eq!(t.locks, s.locks);
    assert_eq!(t.lock_labels, s.lock_labels);
    assert_eq!(t.positions, s.positions);
    assert!(t.locks_moved(), "the next solve still restarts for them");
    let (most, _) = apart(&mut s, &mut t);
    assert!(most < 0.02, "off by {most}");
    s.locks.clear();
    t.locks.clear();
    let (most, _) = apart(&mut s, &mut t);
    assert!(most < 0.02, "under the locks: off by {most}");
}

/// Without the suit shortcut every branch has a life of its own, so every
/// branch is written.
#[test]
fn a_solve_without_suit_symmetry_keeps_every_branch() {
    let mut s = Solver::with_storage(
        Arc::new(Spot::new(config("KsQs2d7h")).unwrap()),
        Storage::Compressed,
    );
    s.use_isomorphism = false;
    for _ in 0..40 {
        s.iterate();
    }
    let mut t = through_file(&s, "every", Storage::Compressed);
    assert!(!t.use_isomorphism);
    let (most, mean) = apart(&mut s, &mut t);
    assert!(most < 0.02 && mean < 1e-3, "off by {most}, {mean}");
}

#[test]
fn a_damaged_or_foreign_file_is_refused() {
    let s = solved("KsQs2d7h", 20, Storage::Compressed);
    let path = path("damaged");
    let path = path.to_str().unwrap();
    s.save_small(path, None).unwrap();
    let whole = std::fs::read(path).unwrap();
    let start = whole.iter().enumerate().filter(|b| *b.1 == b'\n').nth(1);
    let start = start.unwrap().0 + 1; // behind the header line
    let open = |bytes: &[u8]| {
        std::fs::write(path, bytes).unwrap();
        Solver::load_with_storage(path, Storage::Compressed).map(drop)
    };
    open(&whole).unwrap();
    // what the app asks before it drops the open solve
    let tree = &s.spot.tree;
    let [a, b] = tree.data_size;
    let shape = Some([tree.nodes.len() as u64, a, b]);
    let check = |mut rest: &[u8]| solver::save::check_small(&s.spot, shape, false, &mut rest);
    check(&whole[start..]).unwrap();

    // one bit anywhere in the packed play
    for at in (start..whole.len()).step_by(whole.len() / 40) {
        let mut bad = whole.clone();
        bad[at] ^= 16;
        assert!(open(&bad).is_err(), "a flipped bit at {at} went unnoticed");
        assert!(check(&bad[start..]).is_err());
    }
    // cut short, also right at the end, and a byte too many
    for cut in [start, start + 5, whole.len() / 2, whole.len() - 1] {
        assert!(open(&whole[..cut]).is_err(), "cut at {cut}");
        assert!(check(&whole[start..cut]).is_err());
    }
    let more = [&whole[..], b"!"].concat();
    assert!(open(&more).is_err() && check(&more[start..]).is_err());
    // a tree of another size: the play would land on the wrong decisions
    let text = String::from_utf8_lossy(&whole[..start])
        .replace("\"effective_stack\":200.0", "\"effective_stack\":90.0");
    let mut other = text.into_bytes();
    other.extend_from_slice(&whole[start..]);
    let err = open(&other).unwrap_err();
    assert!(err.contains("does not fit its tree"), "{err}");
    std::fs::remove_file(path).unwrap();
}

/// The file of `a_file_of_the_first_version_opens`.
const FIRST: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/small_save_v2.bin"
);
/// The same solve as the fork gag0712/GTOpen wrote it, which had small saves
/// first and without traces.
const FORK: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/small_save_v1.bin"
);

/// Everything behind the magic and the header line.
fn packed(file: &[u8]) -> &[u8] {
    let ends = file.iter().enumerate().filter(|b| *b.1 == b'\n');
    &file[ends.map(|b| b.0).nth(1).unwrap() + 1..]
}

/// A file written by the first version that had small saves (1.87.0). When
/// this fails, people's saves no longer open: give the new kind a magic of its
/// own and keep the old way of reading.
#[test]
fn a_file_of_the_first_version_opens() {
    let s = Solver::load(FIRST).unwrap();
    assert_eq!((s.iteration, s.algo), (60, Algorithm::Dcfr));
    assert_eq!(
        s.lock_labels.values().collect::<Vec<_>>(),
        ["IP to a check"]
    );
    let gap = pct(&s);
    assert!((gap - FIRST_GAP).abs() < 0.002, "{gap}% of the pot");
    // and is packed the same way again
    let path = path("first");
    s.save_small(path.to_str().unwrap(), None).unwrap();
    let again = std::fs::read(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(packed(&again) == packed(&std::fs::read(FIRST).unwrap()));
}

/// The fork's files go on opening, behind each of their four first lines, and
/// are saved again in the kind of today.
#[test]
fn a_file_of_the_fork_opens() {
    let file = std::fs::read(FORK).unwrap();
    let lines: Vec<&[u8]> = file.splitn(3, |&b| b == b'\n').collect();
    assert_eq!(lines[0], b"GTOSOLVEP");
    // two of the lines promise a trust level
    let header = [&br#"{"trust":0.5,"#[..], &lines[1][1..]].concat();
    let path = path("fork");
    let path = path.to_str().unwrap();
    for (line, trust) in [
        ("GTOSOLVEP", None),
        ("GTOSOLVET", Some(0.5)),
        ("GTOSOLVES", Some(0.5)),
        ("GTOSOLVED", None),
    ] {
        let header = if trust.is_some() { &header } else { lines[1] };
        let all = [line.as_bytes(), header, lines[2]].join(&b'\n');
        std::fs::write(path, all).unwrap();
        let mut s = Solver::load(path).unwrap();
        assert_eq!((s.iteration, s.trust()), (60, trust), "{line}");
        let gap = pct(&s);
        assert!((gap - FORK_GAP).abs() < 0.002, "{line}: {gap}% of the pot");
        s.save_small(path, None).unwrap();
        assert!(std::fs::read(path).unwrap().starts_with(b"GTOSOLVER\n"));
        let (most, _) = apart(&mut s, &mut Solver::load(path).unwrap());
        assert!(most < 1e-6, "{line}: off by {most}");
    }
    std::fs::remove_file(path).unwrap();
}

/// Their accuracy, % of the pot.
const FIRST_GAP: f64 = 0.0807;
const FORK_GAP: f64 = 0.0769;

#[test]
#[ignore = "writes the file of a_file_of_the_first_version_opens"]
fn write_the_first_file() {
    let mut c = config("KsQs2d7h");
    c.range_oop = "TT,88:0.5,AJs,T9s".into();
    c.range_ip = "QQ:0.3,JJ,KQs,98s".into();
    let sizes = || [sizing("", ""), sizing("50", ""), sizing("70", "a")];
    (c.tree.oop, c.tree.ip) = (sizes(), sizes());
    let mut s = Solver::new(Arc::new(Spot::new(c).unwrap()));
    let freqs = vec![0.4, 0.6];
    let check = [PathStep::Action { index: 0 }];
    s.lock_node(&check, LockMode::Range { freqs }, "IP to a check".into())
        .unwrap();
    for _ in 0..60 {
        s.iterate();
    }
    s.save_small(FIRST, None).unwrap();
    println!("{}% of the pot", pct(&Solver::load(FIRST).unwrap()));
}

#[test]
fn no_rivers_keeps_flop_and_turn_evs_and_solves_rivers_on_demand() {
    // Two-tone flop so suit isomorphism (c <-> h) is exercised on mirrored turns too.
    let mut c = config("As9s4d");
    c.range_oop = "AA,KK,QQ,JJ,TT,99,AKs,AQs,AJs,KQs,QJs,JTs,T9s,98s,87s,AKo,AQo".into();
    c.range_ip = "AA,KK,QQ,JJ,TT,88,77,AKs,AQs,AJs,ATs,KQs,KJs,QJs,JTs,T9s,AKo,AQo,KQo".into();
    let sizes = || [sizing("50", "a"), sizing("75", "a"), sizing("75", "a")];
    (c.tree.oop, c.tree.ip) = (sizes(), sizes());
    let mut orig = Solver::new(Arc::new(Spot::new(c).unwrap()));
    for _ in 0..80 {
        orig.iterate();
    }
    orig.ensure_symmetric();

    let p_full = path("nr_full");
    let p_small = path("nr_small");
    let p_nr = path("nr_norivers");
    let p_nr2 = path("nr_norivers_again");
    orig.save(p_full.to_str().unwrap()).unwrap();
    orig.save_small(p_small.to_str().unwrap(), None).unwrap();
    orig.save_small_no_rivers(p_nr.to_str().unwrap(), None)
        .unwrap();

    let sz_full = std::fs::metadata(&p_full).unwrap().len();
    let sz_small = std::fs::metadata(&p_small).unwrap().len();
    let sz_nr = std::fs::metadata(&p_nr).unwrap().len();
    println!(
        "no_rivers size check: full={sz_full} B, small={sz_small} B, no_rivers={sz_nr} B ({:.1}x smaller than full, {:.2}x smaller than small)",
        sz_full as f64 / sz_nr as f64,
        sz_small as f64 / sz_nr as f64,
    );
    assert!(
        sz_nr < sz_small,
        "no_rivers ({sz_nr}) should be smaller than full small save ({sz_small})"
    );

    let mut loaded = Solver::load(p_nr.to_str().unwrap()).unwrap();
    assert!(loaded.is_no_rivers());
    loaded.ensure_symmetric();

    // Check flop root, canonical turn (2c), and mirrored turn (2h) EVs & action EVs
    let check_paths: &[&[PathStep]] = &[
        &[],
        &[PathStep::Action { index: 0 }],
        &[
            PathStep::Action { index: 0 },
            PathStep::Action { index: 0 },
            PathStep::Card { card: "2c".into() },
        ],
        &[
            PathStep::Action { index: 0 },
            PathStep::Action { index: 0 },
            PathStep::Card { card: "2h".into() },
        ],
    ];
    for &p in check_paths {
        let a = orig.node_view(p).unwrap();
        let b = loaded.node_view(p).unwrap();
        let mut max_ev_diff = 0.0f32;
        for pl in 0..2 {
            for (ha, hb) in a.players[pl].hands.iter().zip(&b.players[pl].hands) {
                if let (Some(ea), Some(eb)) = (ha.ev, hb.ev) {
                    max_ev_diff = max_ev_diff.max((ea - eb).abs());
                }
                if let (Some(eva), Some(evb)) = (&ha.evs, &hb.evs) {
                    for (x, y) in eva.iter().zip(evb) {
                        if let (Some(x), Some(y)) = (x, y) {
                            max_ev_diff = max_ev_diff.max((x - y).abs());
                        }
                    }
                }
            }
        }
        assert!(
            max_ev_diff < 0.05,
            "path {p:?}: max EV diff {max_ev_diff} chips"
        );
    }

    // Re-saving a loaded no_rivers save keeps flop & turn EVs intact
    loaded
        .save_small_no_rivers(p_nr2.to_str().unwrap(), None)
        .unwrap();
    let mut loaded2 = Solver::load(p_nr2.to_str().unwrap()).unwrap();
    loaded2.ensure_symmetric();
    let r1 = orig.node_view(&[]).unwrap();
    let r2 = loaded2.node_view(&[]).unwrap();
    for pl in 0..2 {
        for (ha, hb) in r1.players[pl].hands.iter().zip(&r2.players[pl].hands) {
            if let (Some(ea), Some(eb)) = (ha.ev, hb.ev) {
                assert!((ea - eb).abs() < 0.05, "resave root EV diff");
            }
        }
    }

    // On-demand river solve when browsing into a river card (check-check -> 2c -> check-check -> 7d)
    let river_path = vec![
        PathStep::Action { index: 0 },
        PathStep::Action { index: 0 },
        PathStep::Card { card: "2c".into() },
        PathStep::Action { index: 0 },
        PathStep::Action { index: 0 },
        PathStep::Card { card: "7d".into() },
    ];
    let t0 = std::time::Instant::now();
    loaded.ensure_river_solved(&river_path).unwrap();
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!("on-demand river solve: {ms:.1} ms");
    let rv = loaded.node_view(&river_path).unwrap();
    assert_eq!(rv.street, 2);
    assert!(rv.players[0].hands.iter().any(|h| h.ev.is_some()));

    // Second call is cached (instant)
    let t1 = std::time::Instant::now();
    loaded.ensure_river_solved(&river_path).unwrap();
    assert!(t1.elapsed().as_millis() < 20);

    for p in [p_full, p_small, p_nr, p_nr2] {
        std::fs::remove_file(p).ok();
    }
}
