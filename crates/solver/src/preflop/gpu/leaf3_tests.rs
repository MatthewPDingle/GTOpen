//! The three-player leaf net's correction on the GPU must price as
//! leaf3_correction() does on the CPU: as uploaded when the engine is built,
//! after the host refreshes and re-uploads it, on every plan, with blockers
//! and beside the heads-up net's own correction.
//!
//! These need a card:
//! `cargo test --release --features gpu -p solver --lib leaf3_tests -- --test-threads=1`
//! (`--features rocm` for an AMD card).
//! Two do not, and hold the others up: `the_test_nets_move_the_values` and
//! `the_net_and_the_rate_move_the_values_of_a_tournament_game`.
//! A refresh on the card is held to the host's in
//! `a_refresh_on_the_card_matches_the_host_refresh`.
use super::*;
use crate::{
    preflop::{
        equity::EquityTable,
        leaf3::{constant_net3, OUTPUTS3},
        leafnet::constant_net,
        three_way::tests::small,
        PreflopConfig,
    },
    side_game::SideGame,
};

fn table() -> Arc<EquityTable> {
    static T: std::sync::OnceLock<Arc<EquityTable>> = std::sync::OnceLock::new();
    T.get_or_init(|| Arc::new(EquityTable::build(300))).clone()
}

/// Different per class and per seat, and not zero over the three seats, so a
/// swapped seat or class or a missing terminal shows.
fn pattern(scale: f32, tilt: f32) -> Vec<f32> {
    (0..OUTPUTS3)
        .map(|k| {
            let side = [1.0, -2.0, 0.5][k / NUM_CLASSES];
            scale * (((k * 7) % 11) as f32 - 5.0) / 5.0 + side * tilt
        })
        .collect()
}

/// Equal stacks (no side pots), limps and an all-in, so three-player flops
/// come up limped, single-raised and re-raised. `exact`: the 3-way table
/// prices the check-down (the normal plans); without it the coupled kernels do
/// (the only way large-game mode prices them).
fn game(n: usize, blockers: bool, exact: bool) -> PreflopSolver {
    game_with(n, blockers, exact, None)
}

fn game_with(n: usize, blockers: bool, exact: bool, side_game: Option<SideGame>) -> PreflopSolver {
    let mut posts = vec![0.0; n];
    posts[n - 2] = 0.5;
    posts[n - 1] = 1.0;
    let mut cfg: PreflopConfig = serde_json::from_value(serde_json::json!({
        "positions": (0..n).map(|p| format!("P{p}")).collect::<Vec<_>>(), "stack": 30.0,
        "posts": posts, "limp": true, "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3,
        "add_allin": true, "rake_pct": 5.0, "rake_cap": 2.0, "realization": "leafnet",
        "card_removal": blockers,
    }))
    .unwrap();
    cfg.side_game = side_game;
    let mut s = PreflopSolver::new(cfg, table()).unwrap();
    if exact {
        s.set_three_way_table(small()).unwrap();
    }
    with_nets(s)
}

/// The three-player net and the heads-up net, both corrections on at once.
/// They stay as they are until a test refreshes them.
fn with_nets(mut s: PreflopSolver) -> PreflopSolver {
    let heads_up: Vec<f32> = (0..2 * NUM_CLASSES)
        .map(|k| 0.03 * (((k * 5) % 7) as f32 - 3.0) / 3.0)
        .collect();
    s.install_leaf_net(Arc::new(constant_net(&heads_up)))
        .unwrap();
    s.set_leaf_schedule(u32::MAX, Some(1.0));
    s.install_leaf3_net(Arc::new(constant_net3(&pattern(0.04, 0.01))))
        .unwrap();
    s.leaf_refresh_every(u32::MAX);
    s
}

/// The processor and the device agree to this on every gap and value (bb per hand).
const TOL: f64 = 5e-3;
/// What a net must move a gap or a value by for a comparison to mean
/// something: a correction the device dropped or put on the wrong seat would
/// be this far out, many times TOL.
const SEEN: f64 = 10.0 * TOL;

/// The two nets of the evaluation test, as pattern()'s (scale, tilt): inside
/// the clamp of 100% of the pot, and large enough to be SEEN in every game of
/// GAMES (`the_test_nets_move_the_values`, which needs no card).
const FIRST: (f32, f32) = (0.3, 0.3);
const SECOND: (f32, f32) = (-0.2, -0.35);

/// (seats, blockers, exact 3-way table) of the evaluation test.
const GAMES: [(usize, bool, bool); 4] = [
    (3, false, false),
    (3, true, true),
    (4, false, true),
    (4, true, false),
];

fn set_net(s: &mut PreflopSolver, (scale, tilt): (f32, f32)) {
    s.leaf3.as_mut().unwrap().net = Arc::new(constant_net3(&pattern(scale, tilt)));
}

/// The largest difference over every seat's gap and value.
fn largest(a: &(Vec<f64>, Vec<f64>), b: &(Vec<f64>, Vec<f64>)) -> f64 {
    a.0.iter()
        .chain(&a.1)
        .zip(b.0.iter().chain(&b.1))
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f64::max)
}

fn close(a: &(Vec<f64>, Vec<f64>), b: &(Vec<f64>, Vec<f64>)) -> bool {
    largest(a, b) < TOL
}

/// How far the net moves gaps and values at the strategies `s` holds.
fn moved_by_the_net(s: &mut PreflopSolver) -> f64 {
    let with = s.gaps_and_evs();
    let saved = s.leaf3.take();
    let plain = s.gaps_and_evs();
    s.leaf3 = saved;
    largest(&with, &plain)
}

/// The evaluation test's game after its first rounds, with the first net read.
fn evaluation_start(n: usize, blockers: bool, exact: bool) -> (PreflopSolver, usize) {
    let mut s = game(n, blockers, exact);
    set_net(&mut s, FIRST);
    for _ in 0..20 {
        s.iterate();
    }
    s.refresh_leaf_values().unwrap();
    let priced = s.refresh_leaf3_values().unwrap().priced;
    (s, priced)
}

fn engine(s: &PreflopSolver, plan: &str) -> PreflopGpu {
    match plan {
        // the plan the server picks (shared evaluation where it fits)
        "server" => {
            PreflopGpu::new_throughput(s, 2000)
                .expect("test requires CUDA")
                .0
        }
        "normal" => PreflopGpu::new(s, 2000).expect("test requires CUDA"),
        _ => PreflopGpu::new_large_pinned(s, 4000, Some(4), None).expect("test requires CUDA"),
    }
}

#[test]
fn three_player_corrections_match_the_cpu() {
    for (n, blockers, exact) in GAMES {
        for plan in ["server", "normal", "large"] {
            if plan == "large" && exact {
                continue; // large-game mode does not take the 3-way table
            }
            let at = format!("{n} seats, blockers {blockers}, 3-way table {exact}, {plan} plan");
            let (mut s, priced) = evaluation_start(n, blockers, exact);
            assert!(priced > 0, "{at}: no three-player flop is reached");
            let mut g = engine(&s, plan);
            assert!(g.has_leaf3(), "{at}");
            assert_eq!(g.large_game().is_some(), plan == "large", "{at}");
            let (cpu, gpu) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
            assert!(
                close(&cpu, &gpu),
                "{at}, uploaded at build: cpu {cpu:?} gpu {gpu:?}"
            );
            // the corrections move the values (so the comparison means something)
            let moved = moved_by_the_net(&mut s);
            assert!(moved > SEEN, "{at}: the net moves values by only {moved}");

            // learn on the device (captured sweeps), refresh on the host, re-upload
            for _ in 0..10 {
                g.iterate(&mut s).unwrap();
            }
            g.sync_to_cpu(&mut s).unwrap();
            let old = s.gaps_and_evs();
            set_net(&mut s, SECOND);
            s.refresh_leaf3_values().unwrap();
            g.upload_leaf3_corr(&s).unwrap();
            let (cpu2, gpu2) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
            assert!(
                close(&cpu2, &gpu2),
                "{at}, re-uploaded: cpu {cpu2:?} gpu {gpu2:?}"
            );
            let moved = largest(&cpu2, &old);
            assert!(
                moved > SEEN,
                "{at}: the new net moves values by only {moved}"
            );
            // and the device keeps agreeing after learning against the new values
            for _ in 0..3 {
                g.iterate(&mut s).unwrap();
            }
            g.sync_to_cpu(&mut s).unwrap();
            let (cpu3, gpu3) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
            assert!(
                close(&cpu3, &gpu3),
                "{at}, after learning: cpu {cpu3:?} gpu {gpu3:?}"
            );
        }
    }
}

/// What the test above leans on, held without a card: in each of its games
/// both nets move a gap or a value by far more than the tolerance it compares
/// to. The rounds here are the processor's; the device's leave the same
/// strategies (`learning_with_the_three_player_net_mirrors_the_cpu`).
#[test]
fn the_test_nets_move_the_values() {
    for (n, blockers, exact) in GAMES {
        let at = format!("{n} seats, blockers {blockers}, 3-way table {exact}");
        let (mut s, priced) = evaluation_start(n, blockers, exact);
        assert!(priced > 0, "{at}: no three-player flop is reached");
        let first = moved_by_the_net(&mut s);
        for _ in 0..10 {
            s.iterate();
        }
        let old = s.gaps_and_evs();
        set_net(&mut s, SECOND);
        s.refresh_leaf3_values().unwrap();
        let second = largest(&s.gaps_and_evs(), &old);
        println!("{at}: {priced} flops priced, first net moves {first:.4}, second {second:.4}");
        // twice what the card test asks, so a little drift on the device cannot fail it
        assert!(
            first > 2.0 * SEEN,
            "{at}: the first net moves values by only {first}"
        );
        assert!(
            second > 2.0 * SEEN,
            "{at}: the second net moves values by only {second}"
        );
    }
}

/// Learning uses the corrections too (the first test only compares
/// evaluations of one state): five rounds on the CPU and on the device from
/// the same start leave the same regrets, to float noise, on every plan; and
/// regrets learned without the net are far from both.
#[test]
fn learning_with_the_three_player_net_mirrors_the_cpu() {
    let worst = |a: &PreflopSolver, b: &PreflopSolver| -> f32 {
        let (x, y) = (a.arena_snapshot().0, b.arena_snapshot().0);
        x.iter()
            .zip(y.iter())
            .map(|(x, y)| (x - y).abs())
            .fold(0f32, f32::max)
    };
    for (exact, plan) in [
        (false, "normal"),
        (true, "normal"),
        (true, "server"),
        (false, "large"),
    ] {
        // corrections from the first round on: the net read at the starting strategies
        let start = || {
            let mut s = game(3, false, exact);
            s.refresh_leaf_values().unwrap();
            s.refresh_leaf3_values().unwrap();
            s
        };
        let (mut cpu, mut host, mut plain) = (start(), start(), start());
        plain.leaf3 = None;
        let mut g = engine(&host, plan);
        for _ in 0..5 {
            cpu.iterate();
            plain.iterate();
            g.iterate(&mut host).unwrap();
        }
        g.sync_to_cpu(&mut host).unwrap();
        let (noise, effect) = (worst(&cpu, &host), worst(&cpu, &plain));
        assert!(
            noise < 1e-3,
            "3-way table {exact}, {plan} plan: regrets differ by {noise}"
        );
        assert!(
            effect > 50.0 * noise.max(1e-4),
            "3-way table {exact}, {plan} plan: the net moves regrets by only {effect}"
        );
    }
}

/// A game with a side game reads the three-player net through its own prices:
/// a pot is worth something else to every seat, and the net's share of the
/// pot is taken of the pot before rake.
#[test]
fn a_side_game_reads_the_net_as_the_cpu_does() {
    let squid = SideGame::Squid {
        amount: 3.0,
        held: vec![0, 2, 0, 0],
        raised_from: 0,
        raised_amount: 0.0,
        pots_left: None,
    };
    let sevens = SideGame::SevenDeuce {
        amount: 5.0,
        suited: true,
        everyone: true,
    };
    for (blockers, exact, side) in [
        (true, false, &squid),
        (false, true, &squid),
        (true, false, &sevens),
        (false, true, &sevens),
    ] {
        let at = format!("blockers {blockers}, 3-way table {exact}, {side:?}");
        let mut s = game_with(4, blockers, exact, Some(side.clone()));
        set_net(&mut s, FIRST);
        for _ in 0..20 {
            s.iterate();
        }
        s.refresh_leaf_values().unwrap();
        assert!(s.refresh_leaf3_values().unwrap().priced > 0, "{at}");
        let mut g = engine(&s, "server");
        let priced = g.icm.is_some() || g.seven_deuce.is_some();
        assert!(g.has_leaf3() && priced, "{at}");
        let (cpu, gpu) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
        assert!(close(&cpu, &gpu), "{at}: cpu {cpu:?} gpu {gpu:?}");
        let moved = moved_by_the_net(&mut s);
        assert!(moved > SEEN, "{at}: the net moves values by only {moved}");
        for _ in 0..10 {
            g.iterate(&mut s).unwrap();
        }
        g.sync_to_cpu(&mut s).unwrap();
        let (cpu, gpu) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
        assert!(
            close(&cpu, &gpu),
            "{at}, after learning: cpu {cpu:?} gpu {gpu:?}"
        );
    }
}

/// (blockers, the rate of three-player flops, net) of the tournament games.
const PRIZES: [(bool, Option<f64>, (f32, f32)); 3] = [
    (true, Some(0.1), FIRST),
    (false, Some(0.1), SECOND),
    (true, None, SECOND),
];

/// A tournament game with short stacks while everybody still plays most
/// hands, so that three-player flops are common, with the net read.
fn prize_game(blockers: bool, three: Option<f64>, net: (f32, f32)) -> (PreflopSolver, String) {
    let mut cfg = game(4, blockers, false).cfg.clone();
    (cfg.stack, cfg.add_allin, cfg.rake_pct, cfg.rake_cap) = (12.0, false, 0.0, 0.0);
    cfg.icm = serde_json::from_value(serde_json::json!({
        "payouts": [50.0, 30.0, 20.0], "field": [40.0], "stack_off_3p": three,
    }))
    .unwrap();
    let mut s = with_nets(PreflopSolver::new(cfg, table()).unwrap());
    set_net(&mut s, net);
    for _ in 0..3 {
        s.iterate();
    }
    s.refresh_leaf_values().unwrap();
    let at = format!("blockers {blockers}, rate {three:?}");
    assert!(s.refresh_leaf3_values().unwrap().priced > 0, "{at}");
    (s, at)
}

/// Payouts swap the money a terminal pays before the correction is added, so
/// the device has to scale it by the swapped amount, as the processor does,
/// and to weigh the all-in of a three-player flop with the rate of its own.
#[test]
fn a_tournament_game_reads_the_net_and_the_rate_as_the_cpu_does() {
    for (blockers, three, net) in PRIZES {
        for plan in ["server", "normal"] {
            let (mut s, at) = prize_game(blockers, three, net);
            let at = format!("{at}, {plan} plan");
            let mut g = engine(&s, plan);
            assert!(g.has_leaf3() && g.icm.is_some(), "{at}");
            assert_eq!(g.static_cdf.is_some(), plan == "server", "{at}");
            let (cpu, gpu) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
            assert!(close(&cpu, &gpu), "{at}: cpu {cpu:?} gpu {gpu:?}");
            for _ in 0..10 {
                g.iterate(&mut s).unwrap();
            }
            g.sync_to_cpu(&mut s).unwrap();
            let (cpu, gpu) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
            assert!(
                close(&cpu, &gpu),
                "{at}, after learning: cpu {cpu:?} gpu {gpu:?}"
            );
        }
    }
}

/// What the test above leans on, held without a card: in its games the net
/// and the rate each move a gap or a value by over five times the tolerance.
#[test]
fn the_net_and_the_rate_move_the_values_of_a_tournament_game() {
    for (blockers, three, net) in PRIZES {
        let (mut s, at) = prize_game(blockers, three, net);
        let by_net = moved_by_the_net(&mut s);
        let with = s.gaps_and_evs();
        let mut icm = s.cfg.icm.clone().unwrap();
        icm.stack_off_3p = None;
        s.icm = Some(Arc::new(crate::preflop::icm::IcmTables::build(&s, &icm)));
        let by_rate = largest(&with, &s.gaps_and_evs());
        println!("{at}: the net moves {by_net:.4}, the rate {by_rate:.4}");
        assert!(by_net > SEEN, "{at}: the net moves values by only {by_net}");
        assert_eq!(by_rate > 5.0 * TOL, three.is_some(), "{at}: {by_rate}");
    }
}

/// Without the switch the engine holds nothing of this and prices as before.
#[test]
fn a_game_without_the_net_has_no_three_player_tables() {
    let mut s = game(3, false, false);
    s.leaf3 = None;
    for _ in 0..10 {
        s.iterate();
    }
    let mut g = engine(&s, "normal");
    assert!(!g.has_leaf3());
    g.upload_leaf3_corr(&s).unwrap();
    let (cpu, gpu) = (s.gaps_and_evs(), g.gaps_and_evs().unwrap());
    assert!(close(&cpu, &gpu), "cpu {cpu:?} gpu {gpu:?}");
}

/// A refresh on the card gives the host's refresh at the same average
/// strategies, on every plan, with the shipped net, whose output follows the
/// ranges; and a settled solve is left with the net's word on its last
/// strategies on both sides. An engine without the net says so and leaves the
/// host to refresh after a download.
#[test]
fn a_refresh_on_the_card_matches_the_host_refresh() {
    let shipped = crate::preflop::leaf3::LeafNet3::load_shipped("v1").unwrap();
    for (n, blockers, plan) in [
        (3, false, "normal"),
        (3, true, "server"),
        (4, true, "normal"),
        (4, false, "large"),
    ] {
        let at = format!("{n} seats, blockers {blockers}, {plan} plan");
        let mut s = game(n, blockers, false);
        s.leaf3.as_mut().unwrap().net = shipped.clone();
        for _ in 0..20 {
            s.iterate();
        }
        s.refresh_leaf3_values().unwrap();
        let mut g = engine(&s, plan);
        for _ in 0..30 {
            g.iterate(&mut s).unwrap(); // moves the host's count, not its arenas
        }
        let round = s.iteration;
        assert_eq!(g.large_game().is_some(), plan == "large", "{at}");
        assert!(g.can_refresh_leaf3_gpu(&s) && g.runs_the_nets(&s), "{at}");
        let before = s.leaf3.as_ref().unwrap().corr.clone();
        assert!(g.refresh_leaf3_on_gpu(&mut s, round).unwrap(), "{at}");
        // the host's copy is one refresh behind until a snapshot is published
        assert!(s.leaf3.as_ref().unwrap().corr == before, "{at}");
        g.upload_leaf3_corr(&s).unwrap(); // and does not overwrite the card's
        g.sync_leaf_corr_to_cpu(&mut s).unwrap();
        let st = s.leaf3.as_ref().unwrap();
        assert_eq!(st.fresh_at, Some(round), "{at}");
        let on_card = st.corr.clone();
        let evaluated = g.gaps_and_evs().unwrap();
        // the host's way: download the solve, walk it, run the net
        let differ = |a: &[f32], b: &[f32]| -> f32 {
            a.iter()
                .zip(b)
                .map(|(a, b)| (a - b).abs())
                .fold(0f32, f32::max)
        };
        g.sync_to_cpu(&mut s).unwrap();
        s.refresh_leaf3_values().unwrap();
        let on_host = &s.leaf3.as_ref().unwrap().corr;
        let worst = differ(&on_card, on_host);
        println!("{at}: corrections differ by {worst:e}");
        assert!(worst < 1e-4, "{at}: corrections differ by {worst}");
        let spread = on_host.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(spread > 0.01, "{at}: the net says nothing ({spread})");
        let host = s.gaps_and_evs();
        assert!(
            close(&host, &evaluated),
            "{at}: cpu {host:?} gpu {evaluated:?}"
        );
        // ended off the schedule: settled on the card, nothing left for the host
        g.upload_leaf3_corr(&s).unwrap();
        for _ in 0..3 {
            g.iterate(&mut s).unwrap();
        }
        g.sync_to_cpu(&mut s).unwrap();
        g.leaf_settle_on_gpu(&mut s, round + 3).unwrap();
        let st = s.leaf3.as_ref().unwrap();
        assert_eq!(st.fresh_at, Some(round + 3), "{at}");
        let (settled, refreshes) = (st.corr.clone(), st.refreshes);
        assert!(differ(&settled, &on_card) > 0.0, "{at}: nothing moved");
        s.leaf3_settle(false);
        assert_eq!(s.leaf3.as_ref().unwrap().refreshes, refreshes, "{at}");
        s.leaf3_settle(true);
        let worst = differ(&settled, &s.leaf3.as_ref().unwrap().corr);
        assert!(worst < 1e-4, "{at}: settled corrections differ by {worst}");
        // no net on the card: the host refreshes
        g.leaf3.as_mut().unwrap().drop_net();
        assert!(!g.refresh_leaf3_on_gpu(&mut s, round + 3).unwrap(), "{at}");
    }
}
