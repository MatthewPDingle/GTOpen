//! Differential correctness test against an independent finite-game oracle.
//!
//! The poker solver and its best-response traversal share tree and terminal
//! evaluation code.  This test deliberately does not use either to establish
//! the expected answer.  It writes down the complete normal-form payoff matrix
//! for a two-hand river game, solves the matrix game's primal/dual LP by
//! exhaustive support enumeration, and compares the resulting behavior,
//! per-hand EVs, game value, and exploitability with the CFR implementation.

use solver::tree::{parse_sizes, StreetSizing, TreeConfig};
use solver::{Algorithm, PathStep, Solver, Spot, SpotConfig};
use std::sync::Arc;

#[cfg(feature = "card")]
use solver::gpu::GpuSolver;

const STARTING_POT: f64 = 100.0;
const INITIAL_PUT: f64 = STARTING_POT / 2.0;

// A pure OOP plan chooses check (false) or bet (true) independently with
// [nuts, air].  IP has one bluff-catcher and chooses fold (false) or call
// (true) after a bet.
const OOP_PLANS: [[bool; 2]; 4] = [[false, false], [false, true], [true, false], [true, true]];
const IP_PLANS: [bool; 2] = [false, true];

#[derive(Debug)]
struct OracleSolution {
    oop_mix: [f64; 4],
    ip_mix: [f64; 2],
    oop_actions: [[f64; 2]; 2], // hand -> [check, bet]
    ip_actions: [f64; 2],       // [fold, call]
    value: f64,                 // OOP net value, before returning its initial put
    oop_action_evs: [[f64; 2]; 2],
    hand_evs: [f64; 2],      // pot-share EVs for [nuts, air]
    ip_action_evs: [f64; 2], // response-node [fold, call] EVs
    ip_ev: f64,              // pot-share EV
}

#[derive(Debug)]
struct ObservedProfile {
    oop_actions: [[f64; 2]; 2],
    ip_actions: [f64; 2],
    oop_action_evs: [[f64; 2]; 2],
    hand_evs: [f64; 2],
    ip_action_evs: [f64; 2],
    ip_ev: f64,
    exploitability: f64,
}

#[derive(Debug)]
struct ProfileEvs {
    oop_actions: [[f64; 2]; 2],
    oop_hands: [f64; 2],
    ip_actions: [f64; 2],
    ip_root: f64,
}

fn sizing(bet: &str) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: vec![],
        donk: vec![],
    }
}

fn oracle_spot() -> Spot {
    Spot::new(SpotConfig {
        board: "QcJc9c3d2d".to_string(),
        range_oop: "AcKc,8h7h".to_string(), // nuts, air
        range_ip: "QdQh".to_string(),       // bluff-catcher
        tree: TreeConfig {
            starting_pot: STARTING_POT,
            effective_stack: 100.0,
            oop: [sizing(""), sizing(""), sizing("100")],
            ip: [sizing(""), sizing(""), sizing("")],
            ..Default::default()
        },
    })
    .unwrap()
}

/// OOP's net terminal utility, written independently from the solver tree.
/// Both players have 50 chips already in the starting pot.  A pot-sized bet
/// therefore produces +/-50 on a fold and +/-150 at a called showdown.
fn terminal_utility(hand: usize, bet: bool, call: bool) -> f64 {
    if !bet {
        if hand == 0 {
            INITIAL_PUT
        } else {
            -INITIAL_PUT
        }
    } else if !call {
        INITIAL_PUT
    } else if hand == 0 {
        INITIAL_PUT + STARTING_POT
    } else {
        -(INITIAL_PUT + STARTING_POT)
    }
}

fn payoff_matrix() -> [[f64; 2]; 4] {
    let mut matrix = [[0.0; 2]; 4];
    for (r, plan) in OOP_PLANS.iter().enumerate() {
        for (c, &call) in IP_PLANS.iter().enumerate() {
            // The two OOP hands are equiprobable and all combos are compatible.
            matrix[r][c] =
                (terminal_utility(0, plan[0], call) + terminal_utility(1, plan[1], call)) / 2.0;
        }
    }
    matrix
}

/// Solve the zero-sum matrix-game LP without using any solver implementation
/// code.  With two minimizing-player columns, an LP vertex has at most two
/// rows in support.  Enumerating those supports and enforcing the primal and
/// dual inequalities is therefore exhaustive for this game.
fn solve_matrix_lp(matrix: &[[f64; 2]; 4]) -> ([f64; 4], [f64; 2], f64) {
    const EPS: f64 = 1e-9;

    // Pure saddle points, included to keep the oracle complete for this shape.
    for r in 0..4 {
        for c in 0..2 {
            let v = matrix[r][c];
            let row_min = matrix[r][0].min(matrix[r][1]);
            let col_max = (0..4)
                .map(|i| matrix[i][c])
                .fold(f64::NEG_INFINITY, f64::max);
            if (v - row_min).abs() < EPS && (v - col_max).abs() < EPS {
                let mut x = [0.0; 4];
                let mut y = [0.0; 2];
                x[r] = 1.0;
                y[c] = 1.0;
                return (x, y, v);
            }
        }
    }

    for r0 in 0..4 {
        for r1 in (r0 + 1)..4 {
            // OOP mix p makes IP indifferent between its two columns.
            let denom_p = matrix[r0][0] - matrix[r1][0] - matrix[r0][1] + matrix[r1][1];
            if denom_p.abs() < EPS {
                continue;
            }
            let p = (matrix[r1][1] - matrix[r1][0]) / denom_p;

            // IP mix q makes the two supported OOP rows indifferent.
            let denom_q = matrix[r0][0] - matrix[r0][1] - matrix[r1][0] + matrix[r1][1];
            let q = (matrix[r1][1] - matrix[r0][1]) / denom_q;
            if !(-EPS..=1.0 + EPS).contains(&p) || !(-EPS..=1.0 + EPS).contains(&q) {
                continue;
            }

            let p = p.clamp(0.0, 1.0);
            let q = q.clamp(0.0, 1.0);
            let value = q * matrix[r0][0] + (1.0 - q) * matrix[r0][1];
            let row_payoff = |r: usize| q * matrix[r][0] + (1.0 - q) * matrix[r][1];
            let col_payoff = |c: usize| p * matrix[r0][c] + (1.0 - p) * matrix[r1][c];

            // Primal: no omitted row exceeds value. Dual: neither column
            // drives the supported mix below value.
            if (0..4).any(|r| row_payoff(r) > value + EPS)
                || (0..2).any(|c| col_payoff(c) < value - EPS)
            {
                continue;
            }

            let mut x = [0.0; 4];
            x[r0] = p;
            x[r1] = 1.0 - p;
            return (x, [q, 1.0 - q], value);
        }
    }
    panic!("matrix oracle found no primal/dual equilibrium");
}

fn behavior_from_mix(oop_mix: &[f64; 4], ip_mix: &[f64; 2]) -> ([[f64; 2]; 2], [f64; 2]) {
    let mut oop = [[0.0; 2]; 2];
    for hand in 0..2 {
        let bet: f64 = (0..4)
            .filter(|&r| OOP_PLANS[r][hand])
            .map(|r| oop_mix[r])
            .sum();
        oop[hand] = [1.0 - bet, bet];
    }
    (oop, *ip_mix)
}

fn oop_mix_from_behavior(actions: &[[f64; 2]; 2]) -> [f64; 4] {
    let mut mix = [0.0; 4];
    for (r, plan) in OOP_PLANS.iter().enumerate() {
        mix[r] = (0..2)
            .map(|hand| actions[hand][usize::from(plan[hand])])
            .product();
    }
    mix
}

fn matrix_value(matrix: &[[f64; 2]; 4], x: &[f64; 4], y: &[f64; 2]) -> f64 {
    (0..4)
        .map(|r| x[r] * (0..2).map(|c| matrix[r][c] * y[c]).sum::<f64>())
        .sum()
}

/// Match Solver::exploitability's zero-sum convention: average the two
/// players' best-response values.  The current profile value cancels.
fn matrix_exploitability(
    matrix: &[[f64; 2]; 4],
    oop_actions: &[[f64; 2]; 2],
    ip_actions: &[f64; 2],
) -> f64 {
    let x = oop_mix_from_behavior(oop_actions);
    let oop_br = (0..4)
        .map(|r| (0..2).map(|c| matrix[r][c] * ip_actions[c]).sum::<f64>())
        .fold(f64::NEG_INFINITY, f64::max);
    let ip_br = -(0..2)
        .map(|c| (0..4).map(|r| x[r] * matrix[r][c]).sum::<f64>())
        .fold(f64::INFINITY, f64::min);
    (oop_br + ip_br) / 2.0
}

fn profile_evs(
    matrix: &[[f64; 2]; 4],
    oop_actions: &[[f64; 2]; 2],
    ip_actions: &[f64; 2],
) -> ProfileEvs {
    let mut oop_action_evs = [[0.0; 2]; 2];
    let mut oop_hands = [0.0; 2];
    for hand in 0..2 {
        for bet in 0..2 {
            let net = (0..2)
                .map(|call| ip_actions[call] * terminal_utility(hand, bet == 1, call == 1))
                .sum::<f64>();
            oop_action_evs[hand][bet] = net + INITIAL_PUT;
            oop_hands[hand] += oop_actions[hand][bet] * oop_action_evs[hand][bet];
        }
    }

    // At the response node the bluff-catcher conditions on OOP having bet.
    let bet_mass = (oop_actions[0][1] + oop_actions[1][1]) / 2.0;
    assert!(bet_mass > 0.0, "oracle profile must reach the bet response");
    let mut ip_response_evs = [0.0; 2];
    for (call, response_ev) in ip_response_evs.iter_mut().enumerate() {
        let ip_net = (0..2)
            .map(|hand| {
                let conditional = oop_actions[hand][1] / 2.0 / bet_mass;
                conditional * -terminal_utility(hand, true, call == 1)
            })
            .sum::<f64>();
        *response_ev = ip_net + INITIAL_PUT;
    }

    let x = oop_mix_from_behavior(oop_actions);
    let value = matrix_value(matrix, &x, ip_actions);
    ProfileEvs {
        oop_actions: oop_action_evs,
        oop_hands,
        ip_actions: ip_response_evs,
        ip_root: INITIAL_PUT - value,
    }
}

fn oracle_solution() -> OracleSolution {
    let matrix = payoff_matrix();
    let (oop_mix, ip_mix, value) = solve_matrix_lp(&matrix);
    let (oop_actions, ip_actions) = behavior_from_mix(&oop_mix, &ip_mix);

    let evs = profile_evs(&matrix, &oop_actions, &ip_actions);

    let profile_value = matrix_value(&matrix, &oop_mix, &ip_mix);
    assert!((profile_value - value).abs() < 1e-9);
    assert!(matrix_exploitability(&matrix, &oop_actions, &ip_actions) < 1e-9);

    OracleSolution {
        oop_mix,
        ip_mix,
        oop_actions,
        ip_actions,
        value,
        oop_action_evs: evs.oop_actions,
        hand_evs: evs.oop_hands,
        ip_action_evs: evs.ip_actions,
        ip_ev: evs.ip_root,
    }
}

fn hand_index(spot: &Spot, combo: &str, player: usize) -> usize {
    let cards = solver::cards::parse_cards(combo).unwrap();
    spot.hands[player]
        .iter()
        .position(|h| {
            (h.c1 == cards[0] && h.c2 == cards[1]) || (h.c1 == cards[1] && h.c2 == cards[0])
        })
        .unwrap()
}

fn observe(solver: &Solver, exploitability: f64) -> ObservedProfile {
    let root = solver.node_view(&[]).unwrap();
    let check = root.actions.iter().position(|a| a.kind == "check").unwrap();
    let bet = root.actions.iter().position(|a| a.kind == "bet").unwrap();
    assert_eq!(
        root.actions.len(),
        2,
        "oracle game must remain check/bet only"
    );

    let nuts = hand_index(&solver.spot, "AcKc", 0);
    let air = hand_index(&solver.spot, "8h7h", 0);
    let qq = hand_index(&solver.spot, "QdQh", 1);
    let oop_actions = [nuts, air].map(|h| {
        let strategy = root.players[0].hands[h].strategy.as_ref().unwrap();
        [strategy[check] as f64, strategy[bet] as f64]
    });
    let oop_action_evs = [nuts, air].map(|h| {
        let evs = root.players[0].hands[h].evs.as_ref().unwrap();
        [evs[check].unwrap() as f64, evs[bet].unwrap() as f64]
    });

    let response = solver
        .node_view(&[PathStep::Action { index: bet }])
        .unwrap();
    let fold = response
        .actions
        .iter()
        .position(|a| a.kind == "fold")
        .unwrap();
    let call = response
        .actions
        .iter()
        .position(|a| a.kind == "call")
        .unwrap();
    assert_eq!(
        response.actions.len(),
        2,
        "oracle response must remain fold/call only"
    );
    let response_hand = &response.players[1].hands[qq];
    let strategy = response_hand.strategy.as_ref().unwrap();
    let evs = response_hand.evs.as_ref().unwrap();

    ObservedProfile {
        oop_actions,
        ip_actions: [strategy[fold] as f64, strategy[call] as f64],
        oop_action_evs,
        hand_evs: [
            root.players[0].hands[nuts].ev.unwrap() as f64,
            root.players[0].hands[air].ev.unwrap() as f64,
        ],
        ip_action_evs: [evs[fold].unwrap() as f64, evs[call].unwrap() as f64],
        ip_ev: root.players[1].hands[qq].ev.unwrap() as f64,
        exploitability,
    }
}

fn assert_close(label: &str, got: f64, want: f64, tolerance: f64) {
    assert!(
        (got - want).abs() <= tolerance,
        "{label}: got {got:.8}, oracle {want:.8}, tolerance {tolerance}"
    );
}

fn assert_matches_oracle(backend: &str, solver: &Solver, reported_exploitability: f64) {
    let matrix = payoff_matrix();
    let oracle = oracle_solution();
    let got = observe(solver, reported_exploitability);

    // Compare every behavioral action probability at both information sets.
    for hand in 0..2 {
        for action in 0..2 {
            assert_close(
                &format!("{backend} OOP hand {hand} action {action}"),
                got.oop_actions[hand][action],
                oracle.oop_actions[hand][action],
                0.06,
            );
        }
    }
    for action in 0..2 {
        assert_close(
            &format!("{backend} IP action {action}"),
            got.ip_actions[action],
            oracle.ip_actions[action],
            0.07,
        );
    }

    // Compare every action EV and per-hand query EV with the LP equilibrium.
    for hand in 0..2 {
        for action in 0..2 {
            assert_close(
                &format!("{backend} OOP hand {hand} action {action} EV"),
                got.oop_action_evs[hand][action],
                oracle.oop_action_evs[hand][action],
                3.0,
            );
        }
        assert_close(
            &format!("{backend} OOP hand {hand} EV"),
            got.hand_evs[hand],
            oracle.hand_evs[hand],
            3.0,
        );
    }
    for action in 0..2 {
        assert_close(
            &format!("{backend} IP action {action} EV"),
            got.ip_action_evs[action],
            oracle.ip_action_evs[action],
            3.0,
        );
    }
    assert_close(&format!("{backend} IP EV"), got.ip_ev, oracle.ip_ev, 3.0);
    let got_value = (got.hand_evs[0] + got.hand_evs[1]) / 2.0 - INITIAL_PUT;
    assert_close(
        &format!("{backend} game value"),
        got_value,
        oracle.value,
        2.0,
    );

    // Stronger than merely asking for near-zero exploitability: recompute the
    // finite-iteration profile's exact exploitability from the independent
    // matrix and require the solver's BR traversal to report the same number.
    let independent = matrix_exploitability(&matrix, &got.oop_actions, &got.ip_actions);
    let recomputed_evs = profile_evs(&matrix, &got.oop_actions, &got.ip_actions);
    for hand in 0..2 {
        for action in 0..2 {
            assert_close(
                &format!("{backend} independently recomputed OOP action EV"),
                got.oop_action_evs[hand][action],
                recomputed_evs.oop_actions[hand][action],
                0.03,
            );
        }
        assert_close(
            &format!("{backend} independently recomputed OOP hand EV"),
            got.hand_evs[hand],
            recomputed_evs.oop_hands[hand],
            0.03,
        );
    }
    for action in 0..2 {
        assert_close(
            &format!("{backend} independently recomputed IP action EV"),
            got.ip_action_evs[action],
            recomputed_evs.ip_actions[action],
            0.03,
        );
    }
    assert_close(
        &format!("{backend} independently recomputed IP root EV"),
        got.ip_ev,
        recomputed_evs.ip_root,
        0.03,
    );
    assert_close(
        &format!("{backend} exploitability"),
        got.exploitability,
        independent,
        0.03,
    );
    assert!(
        independent < 0.10,
        "{backend} profile is still {independent:.6} chips exploitable"
    );

    // Keep the normal-form mixes live in the assertion path so future edits
    // cannot accidentally replace the oracle with hard-coded behavior values.
    assert_close(
        "oracle primal value",
        matrix_value(&matrix, &oracle.oop_mix, &oracle.ip_mix),
        oracle.value,
        1e-9,
    );
}

const ORACLE_ITERATIONS: usize = 3000;

fn cpu_matches_oracle(algo: Algorithm) {
    let mut solver = Solver::new(Arc::new(oracle_spot()));
    solver.use_isomorphism = false;
    solver.algo = algo;
    for _ in 0..ORACLE_ITERATIONS {
        solver.iterate();
    }
    let exploitability = solver.exploitability();
    assert_matches_oracle(&format!("{} CPU", algo.name()), &solver, exploitability);
}

#[test]
fn dcfr_cpu_matches_independent_river_matrix_lp() {
    cpu_matches_oracle(Algorithm::Dcfr);
}

#[test]
fn cfr_plus_cpu_matches_independent_river_matrix_lp() {
    cpu_matches_oracle(Algorithm::CfrPlus);
}

#[test]
fn pcfr_plus_cpu_matches_independent_river_matrix_lp() {
    cpu_matches_oracle(Algorithm::PcfrPlus);
}

#[cfg(feature = "card")]
fn gpu_matches_oracle(algo: Algorithm) {
    let mut host = Solver::new(Arc::new(oracle_spot()));
    host.use_isomorphism = false;
    host.algo = algo;
    let mut gpu = GpuSolver::new(&host).unwrap();
    for _ in 0..ORACLE_ITERATIONS {
        gpu.iterate().unwrap();
    }
    let gpu_exploitability = gpu.exploitability(&host).unwrap();
    gpu.sync_to_cpu(&mut host).unwrap();

    let backend = format!("{} GPU", algo.name());
    assert_matches_oracle(&backend, &host, gpu_exploitability);
    let cpu_exploitability = host.exploitability();
    assert_close(
        &format!("{backend} vs CPU best-response traversal"),
        gpu_exploitability,
        cpu_exploitability,
        0.02,
    );
}

#[cfg(feature = "card")]
#[test]
fn dcfr_gpu_matches_independent_river_matrix_lp() {
    gpu_matches_oracle(Algorithm::Dcfr);
}

#[cfg(feature = "card")]
#[test]
fn cfr_plus_gpu_matches_independent_river_matrix_lp() {
    gpu_matches_oracle(Algorithm::CfrPlus);
}
