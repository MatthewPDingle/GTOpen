//! Bit-level regressions for the CPU Preflop Lab equity paths. The scalar
//! oracle follows a3978fd60, independently of the solver's packed tables.
use std::sync::Arc;

use solver::preflop::{
    equity::{class_prob, EquityTable, EXACT_PATH, NUM_CLASSES as H},
    multiway::{CoupledDeck, MODEL, QUAD_T, QUAD_W, SAMPLES},
    PreflopConfig, PreflopSolver,
};

/// The original f32 integral, retaining the order of the weighted products.
fn share(cdf: &[[f32; H + 1]], lo: usize, hi: usize) -> f32 {
    let (points, weights): (&[f64], &[f64]) = match cdf.len() {
        0 => return 1.0,
        1 => (&[0.5], &[1.0]),
        2 => {
            let (a, b) = (&cdf[0], &cdf[1]);
            return 0.25 * (a[lo] + a[hi]) * (b[lo] + b[hi])
                + (1.0 / 12.0) * (a[hi] - a[lo]) * (b[hi] - b[lo]);
        }
        3 => (&[0.211324865405187, 0.788675134594813], &[0.5, 0.5]),
        4 | 5 => (
            &[0.112701665379258, 0.5, 0.887298334620742],
            &[0.277777777777778, 0.444444444444444, 0.277777777777778],
        ),
        6 | 7 => (
            &[
                0.069431844202974,
                0.330009478207572,
                0.669990521792428,
                0.930568155797026,
            ],
            &[
                0.173927422568727,
                0.326072577431273,
                0.326072577431273,
                0.173927422568727,
            ],
        ),
        8 => (&QUAD_T, &QUAD_W),
        _ => unreachable!(),
    };
    let mut value = 0.0;
    for (&t, &weight) in points.iter().zip(weights) {
        let mut product = weight as f32;
        for row in cdf {
            product *= row[lo] + t as f32 * (row[hi] - row[lo]);
        }
        value += product;
    }
    value
}

/// Scan one particle at a time using the public order and tie boundaries.
/// Only the eight-way sum is rounded to f32 before accumulating in f64.
fn reference(deck: &CoupledDeck, opponents: &[Vec<f32>]) -> [f64; H] {
    let mut totals = [0.0; H];
    let mut cdf = vec![[0.0; H + 1]; opponents.len()];
    for first in (0..SAMPLES).step_by(8) {
        let mut block = [[0f32; 8]; H];
        for (lane, particle) in (first..first + 8).enumerate() {
            let base = particle * H;
            let order = &deck.order[base..base + H];
            for (row, dist) in cdf.iter_mut().zip(opponents) {
                for (i, &h) in order.iter().enumerate() {
                    row[i + 1] = row[i] + dist[h as usize];
                }
            }
            let mut i = 0;
            while i < H {
                let h = order[i] as usize;
                let lo = deck.lower[base + h] as usize;
                let hi = deck.upper[base + h] as usize;
                assert!(lo == i && i < hi);
                let value = share(&cdf, lo, hi);
                for &hand in &order[lo..hi] {
                    block[hand as usize][lane] = value;
                }
                i = hi;
            }
        }
        for (total, [a, b, c, d, e, f, g, h]) in totals.iter_mut().zip(block) {
            *total += (((a + b) + (c + d)) + ((e + f) + (g + h))) as f64;
        }
    }
    totals.map(|x| x / SAMPLES as f64)
}

fn check(deck: &CoupledDeck, ranges: &[Vec<f32>], label: &str) {
    let expected = reference(deck, ranges);
    let actual = deck.equities(ranges);
    for h in 0..H {
        assert_eq!(
            actual[h].to_bits(),
            expected[h].to_bits(),
            "{label}, {} opponents, hand {h}",
            ranges.len()
        );
    }
}

fn range(q: usize, stride: usize) -> Vec<f32> {
    let mut row = vec![0.0; H];
    for i in (0..H).step_by(stride) {
        let w = ((i * 73 + q * 101) % 163 + 1) as f32;
        row[(i + 29 * q) % H] = w * w;
    }
    let total: f32 = row.iter().sum();
    row.iter_mut().for_each(|x| *x /= total);
    row
}

#[test]
fn every_opponent_count_matches_the_original_sweep() {
    let deck = CoupledDeck::shared();
    let mut aces = vec![0.0; H];
    aces[H - 1] = 1.0;
    for (label, ranges) in [
        ("dense", (0..8).map(|q| range(q, 1)).collect()),
        ("sparse", (0..8).map(|q| range(q, 19)).collect()),
        ("single", (0..8).map(|q| range(q, H)).collect()),
        ("same hand", vec![aces; 8]),
        ("lumpy", (0..8).map(|q| range(q, q + 1)).collect()),
        ("empty", vec![vec![0.0; H]; 8]),
    ] {
        for n in 0..=8 {
            check(&deck, &ranges[..n], label);
        }
    }
}

#[test]
fn tied_groups_and_last_vector_match_the_original_sweep() {
    let ranges: Vec<_> = (0..8).map(|q| range(q, q + 1)).collect();
    // One group, thirteen groups, and 169 groups (the last SIMD block
    // contains just one real group). Also mix all possible group counts
    // within a single deck, so consecutive particles use different tails.
    for fixed in [Some(1), Some(13), Some(H), None] {
        let mut deck = CoupledDeck::default();
        deck.lower.resize(SAMPLES * H, 0);
        deck.upper.resize(SAMPLES * H, 0);
        for p in 0..SAMPLES {
            let groups = fixed.unwrap_or(p % H + 1);
            for g in 0..groups {
                let (lo, hi) = (g * H / groups, (g + 1) * H / groups);
                for i in lo..hi {
                    let h = (i + p * 37) % H;
                    deck.order.push(h as u32);
                    deck.lower[p * H + h] = lo as u32;
                    deck.upper[p * H + h] = hi as u32;
                }
            }
        }
        for n in 0..=8 {
            check(&deck, &ranges[..n], &format!("groups={fixed:?}"));
        }
    }
}

fn raw_game(seats: usize) -> PreflopSolver {
    let config: PreflopConfig = serde_json::from_value(serde_json::json!({
        "positions": &["BTN", "SB", "BB"][3-seats..],
        "posts": &[0.0, 0.5, 1.0][3-seats..],
        "stack":4.0, "limp":false, "open_raises":[], "raise_mults":[],
        "max_raises":1, "add_allin":true, "rake_pct":5.0, "rake_cap":1.0,
        "realization":"raw"
    }))
    .unwrap();
    let path = solver::files::shipped(EXACT_PATH);
    let table = EquityTable::load_or_build_exact(path.to_str().unwrap());
    let mut game = PreflopSolver::new(config, Arc::new(table)).unwrap();
    game.prune = false;
    game
}

// Terminal reach is summed in eight chains and then the final class.
fn reach_mass(reach: &[f32]) -> f32 {
    let mut sums = [0f32; 8];
    for (i, &x) in reach[..H - 1].iter().enumerate() {
        sums[i % 8] += x;
    }
    sums.iter().sum::<f32>() + reach[H - 1]
}

#[test]
fn raw_heads_up_leaves_match_scalar_pairwise_equity() {
    // Exercise the crate-private batch through the solver. Direct checks of
    // every backend, including empty ranges, live in equity.rs.
    let mut game = raw_game(2);
    let dense = range(0, 1);
    let mut last = vec![0.0; H];
    last[H - 1] = f32::MAX;
    let mut signed = vec![f32::from_bits(1); H];
    signed[0] = -0.25;
    signed[H - 1] = 2.0;
    for frequencies in [
        dense.clone(),
        range(1, 5),
        range(1, 20),
        range(3, H),
        last,
        signed,
    ] {
        let [hero, _] = game
            .hu_leaf_values([&dense, &frequencies], 2.0, 0.0, 0.0, 0.0)
            .unwrap();
        let mut dist: Vec<_> = frequencies
            .iter()
            .enumerate()
            .map(|(h, w)| w * class_prob(h))
            .collect();
        let total: f32 = dist.iter().sum();
        dist.iter_mut().for_each(|x| *x /= total);
        let mass = reach_mass(&dist);
        dist.iter_mut().for_each(|x| *x /= mass);
        for (h, x) in hero.iter().enumerate() {
            // The terminal converts pot share to a net chip delta and back.
            let equity = game.eq.eq_vs_dist(h, &dist) as f64;
            let net = (mass as f64 * ((2.0 * equity).min(2.0) - 1.0)) as f32;
            let expected = ((net as f64 + 1.0) / 2.0) as f32;
            assert_eq!(x.to_bits(), expected.to_bits(), "hand {h}");
        }
    }
}

#[test]
fn reached_ranges_match_the_original_sweep() {
    let mut game = raw_game(3);
    assert_eq!(game.multiway_equity_model(), MODEL);
    let deck = CoupledDeck::shared();
    let all_in = game
        .nodes
        .iter()
        .position(|node| node.actions.is_empty() && node.live == 7)
        .unwrap();
    let path = game.path_to_node(all_in).unwrap();
    for round in 1..=16 {
        game.iterate();
        if matches!(round, 2 | 8 | 16) {
            let (_, mut ranges) = game.walk(&path).unwrap();
            for r in &mut ranges {
                let mass = reach_mass(r);
                r.iter_mut().for_each(|x| *x /= mass);
            }
            for hero in 0..3 {
                let opponents: Vec<_> = ranges
                    .iter()
                    .enumerate()
                    .filter(|(seat, _)| *seat != hero)
                    .map(|(_, row)| row.clone())
                    .collect();
                check(&deck, &opponents, &format!("round {round}, hero {hero}"));
            }
        }
    }
}

// The original deck generator casts a u64 to usize before each shuffle
// index. Its saved 64-bit solve applies to all 64-bit targets.
#[cfg(target_pointer_width = "64")]
#[test]
fn three_player_strategies_and_evs_match_the_original_solve() {
    let mut game = raw_game(3);
    game.iterate();
    game.iterate();
    // Lossless a3978fd60 fixture. Each mask is one decision, one bit
    // per hand. A set bit means action zero was favoured on round two.
    // The small probability differs by one bit for suited hands.
    let masks: [[u64; 3]; 6] = [
        [0x0670_fb87_ec3f_a3fe, 0x0000_0000_0801_c00e, 0],
        [0, 0, 0],
        [0x0010_0081_ec0f_a0fe, 0x0000_0000_0000_0002, 0],
        [0x3ef1_fb9f_ecff_a7fe, 0x00e0_1f00_f827_c7be, 0],
        [0x0e30_f887_ec3f_a3fe, 0x0000_0000_3801_c006, 0],
        [0x7e33_f99f_e4ff_affe, 0x00e0_0f00_2821_cf9e, 0x10],
    ];
    let decisions = game
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| !node.actions.is_empty());
    assert_eq!(decisions.clone().count(), masks.len());
    for ((node, _), mask) in decisions.zip(masks) {
        let strategy = game.average_strategy(node);
        assert_eq!(strategy.len(), 2 * H);
        for h in 0..H {
            let high = 0x3f66_6667;
            let low = 0x3dcc_cccd + u32::from(h / 13 > h % 13);
            let expected = if mask[h / 64] >> (h % 64) & 1 != 0 {
                [high, low]
            } else {
                [low, high]
            };
            assert_eq!(
                [strategy[h].to_bits(), strategy[H + h].to_bits()],
                expected,
                "node {node}, hand {h}"
            );
        }
    }
    assert_eq!(
        game.evs().into_iter().map(f64::to_bits).collect::<Vec<_>>(),
        [
            0x3fbd_1888_e80b_6a23,
            0xbfc0_b732_4467_8d8e,
            0xbfd5_e62a_33c4_2602
        ]
    );
    for _ in 2..16 {
        game.iterate();
    }
    let (gaps, evs) = game.gaps_and_evs();
    assert_eq!(
        evs.into_iter().map(f64::to_bits).collect::<Vec<_>>(),
        [
            0x3fcd_7285_d585_ac3e,
            0xbfbd_d2b4_27b3_73da,
            0xbfd6_6048_1712_fa76
        ]
    );
    assert_eq!(
        gaps.into_iter().map(f64::to_bits).collect::<Vec<_>>(),
        [
            0x3f42_50b8_0867_6b6f,
            0x3f40_d3e6_1911_6fd0,
            0x3f3d_ee39_0d32_cca0
        ]
    );
}
