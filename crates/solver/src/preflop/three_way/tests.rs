use std::{array::from_fn, sync::OnceLock};

use rayon::prelude::*;

use super::{
    squeeze::squeeze,
    table::{combos, pair, triples, ExactTable, EXACT_PATH, WHOLE},
    *,
};
use crate::{
    evaluator::evaluate7,
    preflop::equity::{class_combos, class_label, class_prob},
};

/// The exact table that lies in the repository.
fn exact() -> &'static ExactTable {
    static T: OnceLock<ExactTable> = OnceLock::new();
    T.get_or_init(|| {
        let path = format!("{}/../../{EXACT_PATH}", env!("CARGO_MANIFEST_DIR"));
        ExactTable::from_file(&std::fs::read(path).unwrap()).unwrap()
    })
}

fn class(label: &str) -> usize {
    (0..N).find(|&c| class_label(c) == label).unwrap()
}

/// A range of one class.
fn only(class: usize) -> [f32; N] {
    from_fn(|c| if c == class { 1.0 } else { 0.0 })
}

/// How likely the three hands can be dealt together, by hero's class.
fn chances_of(a: &[f32; N], b: &[f32; N]) -> [f32; N] {
    chances(&Cards::new(a), &Cards::new(b))
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn of_one(range: [f32; N]) -> [f32; N] {
    let all: f32 = range.iter().sum();
    range.map(|x| x / all)
}

/// Ranges as a solve has them: some classes often, some hardly, many never.
fn some_ranges() -> Vec<[f32; N]> {
    let mut rng = Rng(7);
    (0..12)
        .map(|k| {
            of_one(from_fn(|_| match rng.below(4) {
                0 => rng.below(1000) as f32 / 1000.0,
                1 if k % 3 > 0 => rng.below(1000) as f32 * 1e-9,
                _ if k % 3 > 1 => 0.3,
                _ => 0.0,
            }))
        })
        .collect()
}

/// The classes a range can hold, each as often as it has hands.
fn range(holds: impl Fn(u8, u8, bool) -> bool) -> [f32; N] {
    use crate::preflop::equity::class_parts;
    of_one(from_fn(|c| {
        let (hi, lo, suited) = class_parts(c);
        if holds(hi, lo, suited) {
            class_combos(c)
        } else {
            0.0
        }
    }))
}

/// Ranges that meet in pots of three, from the tightest on.
fn usual_ranges() -> Vec<(&'static str, [f32; N])> {
    let (ten, jack, queen, king, ace) = (8, 9, 10, 11, 12);
    vec![
        ("AA KK", range(|hi, lo, _| hi == lo && hi >= king)),
        (
            "QQ+ AK",
            range(|hi, lo, _| (hi == lo && hi >= queen) || (hi, lo) == (ace, king)),
        ),
        (
            "TT+ AQ+ KQs A5s",
            range(|hi, lo, suited| {
                (hi == lo && hi >= ten)
                    || (hi == ace && lo >= queen)
                    || (suited && ((hi, lo) == (king, queen) || (hi, lo) == (ace, 3)))
            }),
        ),
        (
            "a call: 22 to JJ, suited broadways and connectors",
            range(|hi, lo, suited| {
                (hi == lo && hi <= jack) || (suited && (lo >= ten || (hi == lo + 1 && lo >= 3)))
            }),
        ),
        (
            "an open on the button",
            range(|hi, lo, suited| {
                hi == lo || suited && hi >= 6 || hi == ace || lo >= 7 || hi >= ten && lo >= 6
            }),
        ),
        ("any two", from_fn(class_prob)),
    ]
}

#[test]
fn chances_count_the_deals_of_three_hands() {
    let (aa, kk, qq, aks) = (class("AA"), class("KK"), class("QQ"), class("AKs"));
    let chance = |hero, a, b| chances_of(&only(a), &only(b))[hero];
    assert_eq!(chance(aa, aa, aa), 0.0);
    assert!((chance(aa, kk, qq) - 1.0).abs() < 1e-6);
    // Each AA combo leaves exactly one disjoint AA combo; KK is unaffected.
    assert!((chance(aa, aa, kk) - 1.0 / 6.0).abs() < 1e-6);
    // Three AKs need three different suits: 4 x 3 x 2 of 64.
    assert!((chance(aks, aks, aks) - 24.0 / 64.0).abs() < 1e-6);

    let combos = combos();
    let counted = |hero: usize, a: usize, b: usize| {
        let all = [hero, a, b].map(|c| combos[c].len() as f64);
        count::deals([hero, a, b], &combos) as f64 / all.iter().product::<f64>()
    };
    for (k, [a, b, _]) in triples().step_by(3109).enumerate() {
        let got = chances_of(&only(a), &only(b));
        for hero in (k % 5..N).step_by(5) {
            let want = counted(hero, a, b);
            assert!(
                (got[hero] as f64 - want).abs() < 1e-6,
                "{hero} {a} {b}: {want}"
            );
        }
    }
    // and for whole ranges
    let ranges = some_ranges();
    for (a, b) in ranges.iter().zip(ranges.iter().skip(1)) {
        let got = chances_of(a, b);
        for hero in (0..N).step_by(23) {
            let held = |(c, x): (usize, &f32)| (*x > 0.0).then_some((c, *x as f64));
            let want: f64 = a
                .iter()
                .enumerate()
                .filter_map(held)
                .flat_map(|(i, x)| {
                    let other = b.iter().enumerate().filter_map(held);
                    other.map(move |(j, y)| x * y * counted(hero, i, j))
                })
                .sum();
            assert!((got[hero] as f64 - want).abs() < 1e-6, "{hero}: {want}");
        }
    }
}

#[test]
fn the_exact_table_splits_each_pot() {
    let t = exact();
    let chance = |hero, a, b| chances_of(&only(a), &only(b))[hero] as f64;
    let share = |hero, a, b| t.shares(&only(a), &only(b))[hero];
    for [x, y, z] in triples().step_by(9973) {
        let w = chance(x, y, z);
        assert!((w - chance(y, z, x)).abs() < 1e-6);
        if w == 0.0 {
            assert_eq!(share(x, y, z), 1.0 / 3.0);
            continue;
        }
        assert_eq!(share(x, y, z), share(x, z, y));
        let total = share(x, y, z) + share(y, x, z) + share(z, x, y);
        // three numbers are rounded to 65535ths of what can be dealt
        assert!(
            (total - 1.0).abs() < 1.6 / WHOLE / w + 1e-5,
            "{x} {y} {z}: {total}"
        );
    }
    let (aa, kk, qq) = (class("AA"), class("KK"), class("QQ"));
    assert!((share(aa, kk, qq) - 0.669793).abs() < 2e-5);
    // Against {AA, KK} half and half, AA only ever meets the KK half
    // alongside another AA one time in six: the weights must say so.
    let mix: [f32; N] = from_fn(|c| if c == aa || c == kk { 0.5 } else { 0.0 });
    let got = t.shares(&mix, &only(qq))[aa];
    let want = (share(aa, aa, qq) / 6.0 + share(aa, kk, qq)) / (1.0 / 6.0 + 1.0);
    assert!((got - want).abs() < 1e-5);
}

/// The exact table against every deal of a few class triples on every board,
/// dealt out: suited hands, pairs, two seats and three with one class.
#[test]
fn the_exact_table_is_what_every_deal_and_board_come_to() {
    let combos = combos();
    for labels in [
        ["AKs", "QQ", "76s"],
        ["T9s", "T9s", "T8s"],
        ["AA", "KK", "KK"],
        ["54s", "54s", "54s"],
    ] {
        let t = labels.map(class);
        // hero's hands are all alike up to the names of the suits
        let first = combos[t[0]][0];
        let deals: Vec<[u64; 3]> = combos[t[1]]
            .iter()
            .flat_map(|&y| combos[t[2]].iter().map(move |&z| [first, y, z]))
            .filter(|[x, y, z]| x & y == 0 && (x | y) & z == 0)
            .collect();
        let sixths: [u64; 3] = deals
            .par_iter()
            .map(|deal| {
                let used = deal[0] | deal[1] | deal[2];
                let deck: Vec<u8> = (0..52).filter(|c| used >> c & 1 == 0).collect();
                let hands = deal.map(cards);
                let mut won = [0; 3];
                for e in 4..46 {
                    for d in 3..e {
                        for c in 2..d {
                            for b in 1..c {
                                for a in 0..b {
                                    let [a, b, c, d, e] = [a, b, c, d, e].map(|k| deck[k]);
                                    let made =
                                        hands.map(|[x, y]| evaluate7(&[a, b, c, d, e, x, y]));
                                    let best = made[0].max(made[1]).max(made[2]);
                                    let winners = made.iter().filter(|&&m| m == best).count();
                                    for (won, m) in won.iter_mut().zip(made) {
                                        *won += if m == best { 6 / winners as u64 } else { 0 };
                                    }
                                }
                            }
                        }
                    }
                }
                won
            })
            .reduce(|| [0; 3], |a, b| from_fn(|seat| a[seat] + b[seat]));
        assert_eq!(
            sixths.iter().sum::<u64>(),
            6 * count::RUNOUTS * deals.len() as u64
        );
        let whole = 6 * count::RUNOUTS * (combos[t[1]].len() * combos[t[2]].len()) as u64;
        for seat in 0..3 {
            // seats with one class win as much as each other
            let same: Vec<usize> = (0..3).filter(|&other| t[other] == t[seat]).collect();
            let won: u64 = same.iter().map(|&other| sixths[other]).sum();
            let want = won as f64 / same.len() as f64 / whole as f64 * WHOLE;
            let row = &exact().rows[pair(t[(seat + 1) % 3], t[(seat + 2) % 3])];
            assert_eq!(
                row[t[seat]],
                want.round() as u16,
                "{labels:?} seat {seat}: {want}"
            );
        }
    }
}

fn cards(mask: u64) -> [u8; 2] {
    let a = mask.trailing_zeros() as u8;
    [a, (mask & !(1u64 << a)).trailing_zeros() as u8]
}

/// What each seat wins in so many random deals of three classes on random
/// boards, and how many of the classes' deals there are.
fn drawn(t: [usize; 3], combos: &[Vec<u64>], times: u32) -> ([f64; 3], usize) {
    let [x, y, z] = t.map(|class| &combos[class]);
    let mut deals = Vec::new();
    for &cx in x {
        for &cy in y.iter().filter(|&cy| cx & cy == 0) {
            let taken = cx | cy;
            deals.extend(
                z.iter()
                    .filter(|&cz| taken & cz == 0)
                    .map(|&cz| [cx, cy, cz]),
            );
        }
    }
    let mut won = [0.0; 3];
    if deals.is_empty() {
        return (won, 0);
    }
    let mut rng = Rng(((t[0] * N + t[1]) * N + t[2]) as u64 ^ 0x3a7_5eed);
    for _ in 0..times {
        let deal = deals[rng.below(deals.len())];
        let used = deal[0] | deal[1] | deal[2];
        let mut deck: Vec<u8> = (0..52).filter(|c| used >> c & 1 == 0).collect();
        for k in 0..5 {
            let r = k + rng.below(deck.len() - k);
            deck.swap(k, r);
        }
        let made = deal.map(|hand| {
            let [a, b] = cards(hand);
            evaluate7(&[deck[0], deck[1], deck[2], deck[3], deck[4], a, b])
        });
        let best = *made.iter().max().unwrap();
        let winners = made.iter().filter(|&&m| m == best).count() as f64;
        for seat in (0..3).filter(|&seat| made[seat] == best) {
            won[seat] += 1.0 / winners;
        }
    }
    (won, deals.len())
}

/// All of it against random deals: no triple off by more than chance.
#[test]
fn the_exact_table_agrees_with_random_deals() {
    const TIMES: u32 = 48;
    let combos = combos();
    let all: Vec<[usize; 3]> = triples().collect();
    let squares: Vec<f64> = all
        .par_iter()
        .flat_map_iter(|&t| {
            let (won, deals) = drawn(t, &combos, TIMES);
            let ways: usize = t.iter().map(|&class| combos[class].len()).product();
            let whole = WHOLE * deals as f64 / ways as f64;
            (0..3).filter(move |_| deals > 0).map(move |seat| {
                let same: Vec<usize> = (0..3).filter(|&other| t[other] == t[seat]).collect();
                let got = same.iter().map(|&other| won[other]).sum::<f64>()
                    / (same.len() as f64 * TIMES as f64);
                let row = &exact().rows[pair(t[(seat + 1) % 3], t[(seat + 2) % 3])];
                let want = row[t[seat]] as f64 / whole;
                // the odds of winning a whole pot; split pots vary less
                let chance = (want * (1.0 - want)).max(1e-3) / TIMES as f64;
                let off = (got - want).powi(2) / chance;
                assert!(off < 60.0, "{t:?} seat {seat}: {want} and {got} drawn");
                off
            })
        })
        .collect();
    let mean = squares.iter().sum::<f64>() / squares.len() as f64;
    assert!((0.85..1.0).contains(&mean), "{mean}");
}

/// Minutes: the stored table is what [`count`] counts, to the last byte.
/// (`build_three_way_table -- --count` does the same and writes the file.)
#[test]
#[ignore]
fn the_exact_table_is_what_is_counted() {
    assert!(exact().file() == ExactTable::counted().file());
}

#[test]
fn a_stored_table_is_read_back() {
    let bytes = exact().file();
    assert!(ExactTable::from_file(&bytes).unwrap().rows == exact().rows);
    assert!(ExactTable::from_file(&bytes[..bytes.len() - 6]).is_none());
    assert!(ExactTable::from_file(&[b"GTO3WAY1", &bytes[8..]].concat()).is_none());
    assert!(ExactTable::from_file(b"GTO").is_none());
}

/// The numbers a solve prices with are what the exact table comes to.
#[test]
fn the_short_form_is_made_from_the_exact_table() {
    assert!(squeeze(exact()) == SHORT);
    assert!(blocked::cut(exact()) == blocked::FILE);
}

/// The short form against the exact table: in the ranges that meet in pots of
/// three, in ranges made of noise, and against each other.
#[test]
fn the_short_form_prices_as_the_exact_table_does() {
    let usual = usual_ranges();
    for (k, (name, a)) in usual.iter().enumerate() {
        for (other, b) in &usual[k..] {
            let (want, got) = (exact().shares(a, b), ThreeWay::shared().shares(a, b));
            let off = |c: usize| (got[c] - want[c]).abs();
            for (hero, h) in &usual {
                let mean: f64 = (0..N).map(|c| h[c] as f64 * off(c)).sum();
                let most = (0..N).filter(|&c| h[c] > 0.0).map(off).fold(0.0, f64::max);
                // (the most where two of the seats hold nothing but aces and kings)
                assert!(
                    mean < 0.0025 && most < 0.016,
                    "{hero} against {name} and {other}: {mean:.5}, {most:.4} at most"
                );
            }
        }
    }
    let noise = some_ranges();
    for (a, b) in noise.iter().zip(noise.iter().skip(1)) {
        let (want, got) = (exact().shares(a, b), ThreeWay::shared().shares(a, b));
        for c in 0..N {
            assert!(
                (got[c] - want[c]).abs() < 0.01,
                "{c}: {} {}",
                got[c],
                want[c]
            );
        }
    }
}

/// Both opponents hold almost nothing but one pair, and hero's hands with a
/// card of its rank are hardly possible: those too are priced right.
#[test]
fn hands_that_are_hardly_possible_are_priced_right() {
    // for every two classes, how likely each of hero's can be dealt beside them
    let likely: Vec<[f32; N]> = (0..N)
        .into_par_iter()
        .flat_map_iter(|i| (i..N).map(move |j| chances_of(&only(i), &only(j))))
        .collect();
    let want = |a: &[f32; N], b: &[f32; N]| {
        let mut sums = [[0.0; 2]; N];
        for (i, x) in a.iter().enumerate().filter(|(_, x)| **x > 0.0) {
            for (j, y) in b.iter().enumerate().filter(|(_, y)| **y > 0.0) {
                let often = *x as f64 * *y as f64;
                let (won, chances) = (&exact().rows[pair(i, j)], &likely[pair(i, j)]);
                for (h, sum) in sums.iter_mut().enumerate() {
                    sum[0] += often * won[h] as f64 / WHOLE;
                    sum[1] += often * chances[h] as f64;
                }
            }
        }
        sums.map(|[won, chance]| won / chance)
    };
    let usual = usual_ranges();
    let mostly = |pair: usize, all_but: f32, others: &[f32; N]| -> [f32; N] {
        from_fn(|c| all_but * others[c] + if c == pair { 1.0 - all_but } else { 0.0 })
    };
    let mut ranges = Vec::new();
    for rank in 0..blocked::RANKS {
        let own = blocked::pair_of(rank);
        for (k, all_but) in [0.4, 0.1, 1e-2, 1e-3, 1e-4, 1e-5].into_iter().enumerate() {
            // two of a pair with other hands beside it, and one of them with the next pair
            let (x, y) = (&usual[(rank + k) % 6].1, &usual[(rank + 2 * k + 1) % 6].1);
            let next = mostly(blocked::pair_of((rank + 1 + k) % blocked::RANKS), 0.5, x);
            let a = mostly(own, all_but, x);
            ranges.push((a, mostly(own, all_but, y)));
            ranges.push((a, mostly(own, all_but, &next)));
            ranges.push((a, next));
        }
    }
    ranges.par_iter().for_each(|(a, b)| {
        let (want, got) = (want(a, b), ThreeWay::shared().shares(a, b));
        for hand in (0..N).filter(|&hand| want[hand].is_finite()) {
            let mostly = [a, b].map(|range| {
                let most = (0..N).max_by(|&i, &j| range[i].total_cmp(&range[j]));
                format!("{} {}", range[most.unwrap()], class_label(most.unwrap()))
            });
            assert!(
                (got[hand] - want[hand]).abs() < 0.022,
                "{} against {mostly:?}: {}, not {}",
                class_label(hand),
                got[hand],
                want[hand]
            );
        }
    });
}

/// What the three seats get of a pot is the pot.
#[test]
fn three_seats_share_the_whole_pot() {
    let usual = usual_ranges();
    for (_, a) in &usual {
        for (_, b) in &usual {
            for (_, c) in &usual {
                // each seat's part of the deals that three ranges can have
                let of = |h: &[f32; N], x: &[f32; N], y: &[f32; N]| {
                    let (shares, chances) = (ThreeWay::shared().shares(x, y), chances_of(x, y));
                    let sum = |k: usize| h[k] as f64 * chances[k] as f64;
                    let won: f64 = (0..N).map(|k| sum(k) * shares[k]).sum();
                    (won, (0..N).map(sum).sum::<f64>())
                };
                let (won, all) = of(a, b, c);
                let total = (won + of(b, a, c).0 + of(c, a, b).0) / all;
                assert!((total - 1.0).abs() < 0.005, "{total}");
            }
        }
    }
}

#[test]
fn hands_that_cannot_be_dealt_get_an_even_third() {
    let aa = class("AA");
    let t = ThreeWay::shared();
    assert_eq!(t.shares(&only(aa), &only(aa))[aa], 1.0 / 3.0);
    // the opponents are not told apart
    let ranges = some_ranges();
    assert_eq!(
        t.shares(&ranges[0], &ranges[1]),
        t.shares(&ranges[1], &ranges[0])
    );
    assert!(Short::from_file(&SHORT[..SHORT.len() - 4]).is_none());
    assert!(Short::from_file(b"GTO").is_none());
    let deals = blocked::FILE;
    assert!(Blocked::new(&deals[..deals.len() - 2], &t.short).is_none());
    assert!(Blocked::new(b"GTO", &t.short).is_none());
}

mod solver {
    use std::sync::Arc;

    use super::super::{ThreeWay, MODEL};
    use crate::preflop::{
        equity::{EquityTable, NUM_CLASSES},
        reach_mass, PreflopConfig, PreflopSolver, KIND_POT_SHARE,
    };

    fn table() -> Arc<EquityTable> {
        static T: std::sync::OnceLock<Arc<EquityTable>> = std::sync::OnceLock::new();
        T.get_or_init(|| Arc::new(EquityTable::build(200))).clone()
    }

    fn game(positions: &[&str]) -> PreflopSolver {
        let n = positions.len();
        let mut posts = vec![0.0; n];
        posts[n - 2] = 0.5;
        posts[n - 1] = 1.0;
        let cfg: PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions": positions, "posts": posts, "stack": 10.0, "limp": true,
            "open_raises": [2.5], "raise_mults": [], "max_raises": 1, "add_allin": true,
            "rake_pct": 5.0, "rake_cap": 1.0, "realization": "raw"
        }))
        .unwrap();
        PreflopSolver::new(cfg, table()).unwrap()
    }

    fn reaches(n: usize) -> Vec<Vec<f32>> {
        (0..n)
            .map(|q| {
                (0..NUM_CLASSES)
                    .map(|h| ((h * 7 + q * 13) % 11) as f32 / 40.0)
                    .collect()
            })
            .collect()
    }

    #[test]
    fn three_seat_pots_use_the_table_and_bigger_pots_stay_coupled() {
        let mut s = game(&["CO", "BTN", "SB", "BB"]);
        let coupled = game(&["CO", "BTN", "SB", "BB"]);
        s.set_multiway_equity_model(MODEL).unwrap();
        assert_eq!(s.multiway_equity_model(), MODEL);
        let r = reaches(4);
        let mut checked = [false; 2];
        for (t, nd) in s.nodes.iter().enumerate() {
            if nd.kind != KIND_POT_SHARE || nd.live.count_ones() < 3 || !nd.side_pots.is_empty() {
                continue;
            }
            for p in (0..4).filter(|&p| nd.live & (1 << p) != 0) {
                let mut got = vec![0f32; NUM_CLASSES];
                s.terminal_value(t, p, &r, &mut got);
                let mut want = vec![0f32; NUM_CLASSES];
                if nd.live.count_ones() == 3 {
                    let opp: Vec<Vec<f32>> = (0..4)
                        .filter(|&q| q != p && nd.live & (1 << q) != 0)
                        .map(|q| {
                            let m = reach_mass(&r[q]);
                            r[q].iter().map(|x| x / m).collect()
                        })
                        .collect();
                    let shares = ThreeWay::shared().shares(&opp[0], &opp[1]);
                    let prob: f64 = (0..4)
                        .filter(|&q| q != p)
                        .map(|q| reach_mass(&r[q]) as f64)
                        .product();
                    let pot = nd.pot - s.rake_of(nd.pot);
                    for h in 0..NUM_CLASSES {
                        want[h] = (prob * (pot * shares[h] - nd.invested[p])) as f32;
                    }
                    checked[0] = true;
                } else {
                    coupled.terminal_value(t, p, &r, &mut want);
                    checked[1] = true;
                }
                assert_eq!(got, want, "terminal {t} seat {p}");
            }
        }
        assert_eq!(checked, [true, true]);
    }

    #[test]
    fn the_model_is_recorded_and_fixed_once_solving() {
        let mut s = game(&["BTN", "SB", "BB"]);
        s.set_multiway_equity_model(MODEL).unwrap();
        s.iterate();
        assert!(s.set_multiway_equity_model("coupled_deck_v1").is_err());
        let path =
            std::env::temp_dir().join(format!("gtopen-3way-save-{}.gtop", std::process::id()));
        s.save_game(path.to_str().unwrap()).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).ok();
        let header = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]).to_string();
        assert!(header.contains("\"multiway_equity_model\":\"three_way_table_v1\""));
    }
}
