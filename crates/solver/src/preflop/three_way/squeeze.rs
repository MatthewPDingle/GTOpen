//! The exact table in few directions: how the short form that prices a solve is made.
//!
//! As a function of one hand, with the two others given, the table's numbers are close to a sum of
//! few patterns, and so are they as a function of an opponent's hand. The patterns are the largest
//! directions of the table's rows along each side (a truncated higher-order singular value
//! decomposition). What a hand's row counts goes by how often ranges in pots of three hold it
//! ([`USED`]): what is left out is then small where it counts, for three tight ranges too.
use std::array::from_fn;

use rayon::prelude::*;

use super::{
    pairs,
    table::{pair, ExactTable, WHOLE},
    DIRECTIONS, MAGIC, N,
};

/// How often the ranges of a pot of three hold each class, in 10,000ths: of all such pots in six
/// games of 3 to 8 players with 20 to 200 bb (2026-12-28), each pot alike, with something for
/// every hand. A row is a class's first rank from the deuce on, suited below the diagonal.
#[rustfmt::skip]
const USED: [u16; N] = [
    37, 23, 22, 23, 22, 22, 22, 22, 22, 22, 23, 30, 27,
    9, 46, 24, 23, 24, 22, 23, 23, 25, 23, 24, 30, 37,
    10, 17, 36, 27, 23, 22, 22, 22, 22, 22, 23, 26, 30,
    11, 15, 27, 96, 27, 23, 24, 22, 23, 23, 25, 31, 30,
    9, 12, 11, 23, 114, 32, 29, 23, 23, 23, 25, 27, 30,
    9, 14, 9, 13, 27, 99, 25, 23, 23, 23, 25, 29, 30,
    9, 10, 10, 13, 15, 20, 177, 24, 24, 26, 26, 30, 34,
    9, 10, 9, 9, 12, 12, 31, 299, 28, 27, 26, 33, 48,
    9, 11, 9, 9, 10, 12, 31, 30, 411, 42, 40, 46, 97,
    9, 9, 10, 11, 14, 13, 28, 29, 56, 662, 50, 76, 143,
    10, 11, 9, 11, 13, 12, 18, 28, 53, 62, 717, 194, 276,
    13, 18, 14, 21, 20, 17, 26, 37, 52, 107, 218, 624, 694,
    17, 34, 40, 42, 30, 34, 58, 59, 105, 104, 284, 337, 682,
];

/// The directions of a symmetric matrix by row, from the one with the largest value on (Jacobi).
fn directions(mut m: Vec<[f64; N]>) -> Vec<[f64; N]> {
    let mut turned: Vec<[f64; N]> = (0..N).map(|i| from_fn(|k| (i == k) as u8 as f64)).collect();
    loop {
        let (mut off, mut all) = (0.0, 0.0);
        for (i, row) in m.iter().enumerate() {
            all += row[i] * row[i];
            off += row[..i].iter().map(|x| x * x).sum::<f64>();
        }
        if off <= 1e-26 * all {
            break;
        }
        for p in 0..N {
            for q in p + 1..N {
                if m[p][q] == 0.0 {
                    continue;
                }
                let ratio = (m[q][q] - m[p][p]) / (2.0 * m[p][q]);
                let tan = ratio.signum() / (ratio.abs() + (ratio * ratio + 1.0).sqrt());
                let cos = 1.0 / (tan * tan + 1.0).sqrt();
                let sin = tan * cos;
                for row in m.iter_mut() {
                    (row[p], row[q]) = (cos * row[p] - sin * row[q], sin * row[p] + cos * row[q]);
                }
                for rows in [&mut m, &mut turned] {
                    let (before, after) = rows.split_at_mut(q);
                    for (x, y) in before[p].iter_mut().zip(&mut after[0]) {
                        (*x, *y) = (cos * *x - sin * *y, sin * *x + cos * *y);
                    }
                }
            }
        }
    }
    let mut order: Vec<usize> = (0..N).collect();
    order.sort_by(|&i, &k| m[k][k].total_cmp(&m[i][i]));
    order
        .into_iter()
        .map(|i| {
            // a direction and its opposite are the same: the largest number is positive
            let row = turned[i];
            let largest = row
                .iter()
                .fold(0.0f64, |x, &y| if y.abs() > x.abs() { y } else { x });
            row.map(|x| x * largest.signum())
        })
        .collect()
}

/// Sums of the products of every two rows.
fn products(rows: &[Vec<f64>]) -> Vec<[f64; N]> {
    let product = |x: &[f64], y: &[f64]| x.iter().zip(y).map(|(x, y)| x * y).sum();
    rows.par_iter()
        .map(|x| from_fn(|k| product(x, &rows[k])))
        .collect()
}

/// The short form as it is stored: [`MAGIC`], then the numbers of [`super::ThreeWay`] in the order
/// of its fields.
pub fn squeeze(table: &ExactTable) -> Vec<u8> {
    let root: [f64; N] = USED.map(|used| (used as f64 / 1e4).sqrt());
    let part = |h: usize, a: usize, b: usize| {
        table.rows[pair(a, b)][h] as f64 / WHOLE * root[h] * root[a] * root[b]
    };
    // the table by hero, and by one opponent
    let all = |of: &(dyn Fn(usize, usize, usize) -> f64 + Sync)| -> Vec<Vec<f64>> {
        let row = |x| (0..N * N).map(|k| of(x, k / N, k % N)).collect();
        (0..N).into_par_iter().map(row).collect()
    };
    let by_hero = all(&|h, a, b| part(h, a, b));
    let hero = directions(products(&by_hero));
    let others = directions(products(&all(&|a, h, b| part(h, a, b))));
    let (hero, others) = (&hero[..DIRECTIONS], &others[..DIRECTIONS]);

    // for each class of hero's, by the opponents' directions
    let seen: Vec<Vec<f64>> = by_hero
        .par_iter()
        .map(|part| {
            let half: Vec<[f64; N]> = others
                .iter()
                .map(|to| from_fn(|b| (0..N).map(|a| to[a] * part[a * N + b]).sum()))
                .collect();
            let seen = |(r, s): (usize, usize)| {
                let sum: f64 = half[r].iter().zip(&others[s]).map(|(x, y)| x * y).sum();
                // the same direction counts once for both opponents, two of them for either way
                if r == s {
                    0.5 * sum
                } else {
                    sum
                }
            };
            pairs().map(seen).collect()
        })
        .collect();
    let others = (0..N).flat_map(|a| others.iter().map(move |to| to[a] / root[a]));
    let core = (0..pairs().count()).flat_map(|at| {
        let seen = &seen;
        hero.iter()
            .map(move |to| (0..N).map(|h| to[h] * seen[h][at]).sum::<f64>())
    });
    let to_hero = hero
        .iter()
        .flat_map(|to| (0..N).map(move |h| to[h] / root[h]));
    let numbers = others.chain(core).chain(to_hero);
    MAGIC
        .iter()
        .copied()
        .chain(numbers.flat_map(|x| (x as f32).to_le_bytes()))
        .collect()
}
