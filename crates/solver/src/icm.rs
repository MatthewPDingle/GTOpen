//! Independent Chip Model (Malmuth–Harville) for tournament payoffs.
//!
//! A player's chance of finishing first is their share of the chips; given
//! the players placed above, the chance of taking the next place is their
//! share of the chips still unplaced. Expected prize is the sum over places
//! of payout times that probability.
//!
//! The exact sum over finishing orders is computed by dynamic programming
//! over who has been placed so far. Players with their own stacks (the table)
//! are tracked individually; players at other tables come in groups of equal
//! stacks, tracked only by how many of each group have been placed. Equal
//! stacks are interchangeable under Malmuth–Harville, so this is exact, and a
//! field of hundreds of equal stacks costs no more than a few dozen places.
//! Only states with fewer players placed than there are paid places matter.

pub(crate) mod ahead;
pub mod bounty;
pub mod postflop;
pub(crate) mod race;

/// Largest dynamic-programming state count priced exactly (table subsets
/// times group placements, capped at the paid places).
pub const MAX_STATES: usize = 1 << 19;

/// Players of equal stacks at other tables.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Group {
    pub stack: f64,
    pub count: usize,
}

/// Number of states [`malmuth_harville_groups`] would use, or None past
/// [`MAX_STATES`].
pub fn state_count(table: usize, groups: &[Group], payouts: usize) -> Option<usize> {
    let players = groups
        .iter()
        .try_fold(table, |acc, g| acc.checked_add(g.count))?;
    let places = payouts.min(players);
    let shift = u32::try_from(table).ok()?;
    let mut states = 1usize.checked_shl(shift).filter(|&s| s <= MAX_STATES)?;
    let max_placed = places.saturating_sub(1);
    for g in groups {
        let radix = g.count.min(max_placed).checked_add(1)?;
        states = states.checked_mul(radix)?;
        if states > MAX_STATES {
            return None;
        }
    }
    Some(states)
}

/// Whether the finishing orders are so many that [`race::Race`] prices them, far
/// quicker and right to a billionth of the first prize. Every stack of its own
/// doubles them, and costs the race one more short sum.
pub(crate) fn many_orders(table: usize, groups: &[Group], payouts: &[f64]) -> bool {
    state_count(table, groups, payouts.len()).is_none_or(|states| states > 1 << 12)
}

/// Whether a field is small enough to be priced: by its finishing orders, or as
/// a race. That adds up the places paid for every player elsewhere who can take
/// one, and past this many a game would take minutes to build.
pub fn can_price(table: usize, groups: &[Group], payouts: usize) -> bool {
    const MOST: usize = 1 << 15;
    let sums = groups.iter().try_fold(0usize, |all, g| {
        all.checked_add(g.count.min(payouts).checked_mul(payouts)?)
    });
    state_count(table, groups, payouts).is_some()
        || (table <= 10 && sums.is_some_and(|sums| sums <= MOST))
}

/// What [`malmuth_harville_groups`] gives, as races where there are [`many_orders`].
pub(crate) fn prizes_of_all(
    stacks: &[f64],
    groups: &[Group],
    payouts: &[f64],
) -> (Vec<f64>, Vec<f64>) {
    if !many_orders(stacks.len(), groups, payouts) {
        return malmuth_harville_groups(stacks, groups, payouts);
    }
    // one of the players elsewhere at a table alone, and all others elsewhere
    let alone = |i: usize| {
        let mut others = groups.to_vec();
        others[i].count -= 1;
        others.extend(stacks.iter().map(|&stack| Group { stack, count: 1 }));
        race::prizes_now(&[groups[i].stack], &others, payouts)[0]
    };
    let field = (0..groups.len())
        .map(|i| if groups[i].count > 0 { alone(i) } else { 0.0 })
        .collect();
    (race::prizes_now(stacks, groups, payouts), field)
}

/// Expected prize of each table player and of each player in each group.
/// Every stack must be > 0; `payouts[k]` is the prize for place k+1, places
/// beyond the number of players are ignored and missing places pay 0.
pub fn malmuth_harville_groups(
    stacks: &[f64],
    groups: &[Group],
    payouts: &[f64],
) -> (Vec<f64>, Vec<f64>) {
    let n = stacks.len();
    let mut table = vec![0.0; n];
    let mut field = vec![0.0; groups.len()];
    let active_idx: Vec<usize> = groups
        .iter()
        .enumerate()
        .filter_map(|(i, g)| (g.count > 0).then_some(i))
        .collect();
    let active_groups: Vec<Group> = active_idx.iter().map(|&i| groups[i]).collect();
    let players = active_groups
        .iter()
        .try_fold(n, |acc, g| acc.checked_add(g.count))
        .expect("ICM player count overflow");
    let total: f64 = stacks.iter().sum::<f64>()
        + active_groups
            .iter()
            .map(|g| g.stack * g.count as f64)
            .sum::<f64>();
    if players == 0 || total <= 0.0 || !total.is_finite() {
        return (table, field);
    }
    let mut pay: Vec<f64> = payouts.iter().copied().take(players).collect();
    while pay.last() == Some(&0.0) {
        pay.pop();
    }
    if pay.is_empty() {
        return (table, field);
    }
    // When every player still in finishes in the money, everyone is guaranteed
    // the bottom prize; subtracting it shrinks the DP by at least one place.
    let floor = if pay.len() == players && pay[players - 1] > 0.0 {
        let f = pay[players - 1];
        for p in &mut pay {
            *p -= f;
        }
        while pay.last() == Some(&0.0) {
            pay.pop();
        }
        f
    } else {
        0.0
    };
    let mut active_field = vec![0.0; active_groups.len()];
    let places = pay.len();
    if places > 0 {
        let states = state_count(n, &active_groups, places).expect("ICM state space too large");
        let ng = active_groups.len();
        let radix: Vec<usize> = active_groups
            .iter()
            .map(|g| g.count.min(places - 1) + 1)
            .collect();
        let full = 1usize << n;
        let mut mult = vec![full; ng];
        for g in 1..ng {
            mult[g] = mult[g - 1] * radix[g - 1];
        }
        let mut sum = vec![0.0f64; full];
        for mask in 1..full {
            let low = mask.trailing_zeros() as usize;
            sum[mask] = sum[mask & (mask - 1)] + stacks[low];
        }
        // f[state]: probability that exactly this placement fills the top places.
        let mut f = vec![0.0f64; states];
        f[0] = 1.0;
        let mut placed_of = vec![0usize; ng];
        let mut group_base = 0usize;
        loop {
            let mut group_placed = 0usize;
            let mut group_rest = 0.0f64;
            for (g, &c) in active_groups.iter().zip(&placed_of) {
                group_placed += c;
                group_rest += (g.count - c) as f64 * g.stack;
            }
            if group_placed < places {
                for mask in 0..full {
                    let idx = group_base | mask;
                    let pm = f[idx];
                    if pm == 0.0 {
                        continue;
                    }
                    let placed = group_placed + mask.count_ones() as usize;
                    if placed >= places {
                        continue;
                    }
                    // Sum unplaced chips directly so extreme stack ratios never
                    // suffer catastrophic cancellation.
                    let rest = sum[(full - 1) ^ mask] + group_rest;
                    if rest <= 0.0 {
                        continue;
                    }
                    let prize = pay[placed];
                    let more = placed + 1 < places;
                    for i in 0..n {
                        if mask & (1 << i) != 0 {
                            continue;
                        }
                        let p = pm * stacks[i] / rest;
                        table[i] += p * prize;
                        if more {
                            f[idx | (1 << i)] += p;
                        }
                    }
                    for g in 0..ng {
                        let left = active_groups[g].count - placed_of[g];
                        if left == 0 {
                            continue;
                        }
                        let p = pm * left as f64 * active_groups[g].stack / rest;
                        active_field[g] += p * prize;
                        if more {
                            f[idx + mult[g]] += p;
                        }
                    }
                }
            }
            let mut carry = true;
            for (p, &r) in placed_of.iter_mut().zip(&radix) {
                *p += 1;
                if *p < r {
                    carry = false;
                    break;
                }
                *p = 0;
            }
            if carry {
                break;
            }
            group_base += full;
        }
        for (e, g) in active_field.iter_mut().zip(&active_groups) {
            *e /= g.count as f64;
        }
    }
    if floor > 0.0 {
        for e in &mut table {
            *e += floor;
        }
        for e in &mut active_field {
            *e += floor;
        }
    }
    for (&orig_i, &e) in active_idx.iter().zip(&active_field) {
        field[orig_i] = e;
    }
    (table, field)
}

/// Expected prize of each player under Malmuth–Harville, every player
/// tracked individually (see [`malmuth_harville_groups`]).
pub fn malmuth_harville(stacks: &[f64], payouts: &[f64]) -> Vec<f64> {
    malmuth_harville_groups(stacks, &[], payouts).0
}

/// Expected prize of each table player after a hand, and of each player in
/// each field group (whose stacks the hand doesn't change). `before` and
/// `after` are the table players' chips before and after the hand (all
/// `before` > 0). Players who still have chips share the top places;
/// players who busted in this hand finish below them, a larger starting
/// stack finishing higher, with equal starting stacks splitting the places
/// they cover.
pub fn icm_after_hand(
    before: &[f64],
    after: &[f64],
    groups: &[Group],
    payouts: &[f64],
) -> (Vec<f64>, Vec<f64>) {
    let n = before.len();
    assert_eq!(after.len(), n);
    let alive: Vec<usize> = (0..n).filter(|&i| after[i] > 1e-9).collect();
    let mut out = vec![0.0; n];
    let alive_stacks: Vec<f64> = alive.iter().map(|&i| after[i]).collect();
    let (table, field) = malmuth_harville_groups(&alive_stacks, groups, payouts);
    for (k, v) in table.into_iter().enumerate() {
        out[alive[k]] = v;
    }
    let mut busted: Vec<usize> = (0..n).filter(|&i| after[i] <= 1e-9).collect();
    busted.sort_by(|&a, &b| before[b].partial_cmp(&before[a]).unwrap());
    let pay = |place: usize| payouts.get(place).copied().unwrap_or(0.0);
    let mut place = alive.len() + groups.iter().map(|g| g.count).sum::<usize>();
    let mut i = 0;
    while i < busted.len() {
        let mut j = i + 1;
        while j < busted.len() && (before[busted[j]] - before[busted[i]]).abs() <= 1e-9 {
            j += 1;
        }
        let share = (place..place + (j - i)).map(pay).sum::<f64>() / (j - i) as f64;
        for &b in &busted[i..j] {
            out[b] = share;
        }
        place += j - i;
        i = j;
    }
    (out, field)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Brute force over every finishing order.
    fn brute(stacks: &[f64], payouts: &[f64]) -> Vec<f64> {
        fn rec(
            stacks: &[f64],
            payouts: &[f64],
            left: &mut Vec<usize>,
            prob: f64,
            place: usize,
            out: &mut [f64],
        ) {
            if left.is_empty() {
                return;
            }
            let rest: f64 = left.iter().map(|&i| stacks[i]).sum();
            for k in 0..left.len() {
                let i = left[k];
                let p = prob * stacks[i] / rest;
                out[i] += p * payouts.get(place).copied().unwrap_or(0.0);
                left.remove(k);
                rec(stacks, payouts, left, p, place + 1, out);
                left.insert(k, i);
            }
        }
        let mut out = vec![0.0; stacks.len()];
        rec(
            stacks,
            payouts,
            &mut (0..stacks.len()).collect(),
            1.0,
            0,
            &mut out,
        );
        out
    }

    #[test]
    fn matches_brute_force() {
        let cases: Vec<(Vec<f64>, Vec<f64>)> = vec![
            (vec![5000.0, 3000.0, 2000.0], vec![50.0, 30.0, 20.0]),
            (vec![10.0, 20.0, 30.0, 40.0, 5.0], vec![40.0, 25.0, 15.0]),
            (
                vec![12.0, 12.0, 30.0, 7.5, 18.0, 25.0],
                vec![30.0, 20.0, 14.0, 10.0, 0.0, 0.0],
            ),
            (vec![1.0, 2.0], vec![100.0]),
        ];
        for (stacks, payouts) in cases {
            let a = malmuth_harville(&stacks, &payouts);
            let b = brute(&stacks, &payouts);
            for (x, y) in a.iter().zip(&b) {
                assert!(
                    (x - y).abs() < 1e-9,
                    "{stacks:?} {payouts:?}: {a:?} vs {b:?}"
                );
            }
            let paid: f64 = payouts.iter().take(stacks.len()).sum();
            assert!((a.iter().sum::<f64>() - paid).abs() < 1e-9);
        }
    }

    #[test]
    fn known_three_player_value() {
        // 50% / 30% / 20% stacks, 50 / 30 / 20 payouts (hand-checked orders).
        let v = malmuth_harville(&[50.0, 30.0, 20.0], &[50.0, 30.0, 20.0]);
        assert!((v[0] - 38.392857).abs() < 1e-5, "{v:?}");
        assert!((v[1] - 32.75).abs() < 1e-9, "{v:?}");
        assert!((v[2] - 28.857143).abs() < 1e-5, "{v:?}");
    }

    #[test]
    fn winner_take_all_is_linear() {
        let stacks = [3.0, 9.0, 4.5, 13.5];
        let v = malmuth_harville(&stacks, &[1.0]);
        for (x, s) in v.iter().zip(stacks) {
            assert!((x - s / 30.0).abs() < 1e-12);
        }
    }

    #[test]
    fn busted_players_finish_by_starting_stack() {
        // Two players bust in the same hand: the larger starting stack takes
        // the higher place; equal starting stacks split.
        let payouts = [50.0, 30.0, 20.0];
        let v = icm_after_hand(&[10.0, 20.0, 30.0], &[60.0, 0.0, 0.0], &[], &payouts).0;
        assert_eq!(v, vec![50.0, 20.0, 30.0]);
        let v = icm_after_hand(&[30.0, 15.0, 15.0], &[60.0, 0.0, 0.0], &[], &payouts).0;
        assert_eq!(v, vec![50.0, 25.0, 25.0]);
        let v = icm_after_hand(&[30.0, 15.0, 15.0], &[30.0, 30.0, 0.0], &[], &payouts).0;
        assert_eq!(v[2], 20.0);
        assert!((v[0] - 40.0).abs() < 1e-12 && (v[1] - 40.0).abs() < 1e-12);
    }

    #[test]
    fn groups_match_individual_players() {
        // Equal stacks are interchangeable: a group must price exactly like
        // listing its players one by one.
        let table = [12.0, 30.0, 7.5];
        let payouts = [40.0, 25.0, 15.0, 10.0, 6.0, 4.0];
        let groups = [
            Group {
                stack: 20.0,
                count: 4,
            },
            Group {
                stack: 9.0,
                count: 3,
            },
        ];
        let (t, f) = malmuth_harville_groups(&table, &groups, &payouts);
        let mut all = table.to_vec();
        all.extend([20.0; 4]);
        all.extend([9.0; 3]);
        let v = malmuth_harville(&all, &payouts);
        for i in 0..3 {
            assert!((t[i] - v[i]).abs() < 1e-9, "{t:?} vs {v:?}");
        }
        assert!(
            (f[0] - v[3]).abs() < 1e-9 && (f[1] - v[7]).abs() < 1e-9,
            "{f:?} vs {v:?}"
        );
        let paid: f64 = payouts.iter().sum();
        assert!((t.iter().sum::<f64>() + 4.0 * f[0] + 3.0 * f[1] - paid).abs() < 1e-9);
    }

    #[test]
    fn large_field_bubble_is_fast_and_sums_to_the_prizes() {
        // 8 at the table, 144 elsewhere, 150 paid: the bubble.
        let table = [25.0, 25.0, 10.0, 40.0, 25.0, 25.0, 3.0, 25.0];
        let mut payouts: Vec<f64> = (0..150).map(|k| 1.0 / (k as f64 + 1.0).powf(0.9)).collect();
        payouts.iter_mut().for_each(|p| *p = p.max(0.02));
        let groups = [Group {
            stack: 25.0,
            count: 144,
        }];
        assert!(state_count(8, &groups, 150).is_some());
        let t0 = std::time::Instant::now();
        let (t, f) = malmuth_harville_groups(&table, &groups, &payouts);
        assert!(t0.elapsed().as_secs_f64() < 1.0);
        let paid: f64 = payouts.iter().sum();
        assert!((t.iter().sum::<f64>() + 144.0 * f[0] - paid).abs() < 1e-6 * paid);
        // ICM favours the 3bb stack: worth more than its chip share.
        let chip = 3.0 / (178.0 + 144.0 * 25.0) * paid;
        assert!(t[6] > chip, "{} vs {chip}", t[6]);
        assert_eq!(
            state_count(
                9,
                &[Group {
                    stack: 20.0,
                    count: 4000
                }],
                4000
            ),
            None
        );
    }

    #[test]
    fn extreme_stack_ratios_avoid_catastrophic_cancellation() {
        // 3p ITM: tiny stack must still receive the 3rd-place prize of 20.
        let v = malmuth_harville(&[1e8, 1e8, 1e-8], &[50.0, 30.0, 20.0]);
        assert!((v.iter().sum::<f64>() - 100.0).abs() < 1e-9, "{v:?}");
        assert!((v[2] - 20.0).abs() < 1e-9, "{v:?}");
        assert!(
            (v[0] - 40.0).abs() < 1e-6 && (v[1] - 40.0).abs() < 1e-6,
            "{v:?}"
        );

        // 4p bubble (no ITM floor subtraction): two tiny stacks must split 3rd place.
        let v = malmuth_harville(&[1e8, 1e8, 1e-8, 1e-8], &[50.0, 30.0, 20.0]);
        assert!((v.iter().sum::<f64>() - 100.0).abs() < 1e-9, "{v:?}");
        assert!(
            (v[2] - 10.0).abs() < 1e-9 && (v[3] - 10.0).abs() < 1e-9,
            "{v:?}"
        );

        // No phantom prize money when three large stacks dwarf a 1e-12 stack.
        let v = malmuth_harville(&[500.0, 500.0, 500.0, 1e-12], &[40.0, 30.0, 20.0, 10.0]);
        assert!((v.iter().sum::<f64>() - 100.0).abs() < 1e-9, "{v:?}");
        assert!((v[3] - 10.0).abs() < 1e-9, "{v:?}");

        // Same on a 5p bubble (no ITM floor subtraction).
        let v = malmuth_harville(
            &[500.0, 500.0, 500.0, 1e-12, 1e-12],
            &[40.0, 30.0, 20.0, 10.0],
        );
        assert!((v.iter().sum::<f64>() - 100.0).abs() < 1e-9, "{v:?}");
        assert!(
            (v[3] - 5.0).abs() < 1e-9 && (v[4] - 5.0).abs() < 1e-9,
            "{v:?}"
        );

        // Grouped extreme stack ratios on a bubble.
        let (t, f) = malmuth_harville_groups(
            &[1e8, 1e8],
            &[Group {
                stack: 1e-8,
                count: 2,
            }],
            &[50.0, 30.0, 20.0],
        );
        assert!((t.iter().sum::<f64>() + 2.0 * f[0] - 100.0).abs() < 1e-9);
        assert!((f[0] - 10.0).abs() < 1e-9, "{t:?} {f:?}");
    }

    #[test]
    fn zero_count_groups_preserve_output_length() {
        let groups = [
            Group {
                stack: 15.0,
                count: 0,
            },
            Group {
                stack: 20.0,
                count: 2,
            },
            Group {
                stack: 5.0,
                count: 0,
            },
        ];
        for payouts in [&[50.0, 30.0][..], &[50.0, 30.0, 20.0, 10.0][..]] {
            let (t, f) = malmuth_harville_groups(&[10.0, 30.0], &groups, payouts);
            let want = malmuth_harville(&[10.0, 30.0, 20.0, 20.0], payouts);
            assert_eq!(f.len(), groups.len());
            assert_eq!(f[0], 0.0);
            assert_eq!(f[2], 0.0);
            assert!((t[0] - want[0]).abs() < 1e-12 && (t[1] - want[1]).abs() < 1e-12);
            assert!((f[1] - want[2]).abs() < 1e-12);
        }
        let (t, f) = malmuth_harville_groups(
            &[],
            &[Group {
                stack: 10.0,
                count: 0,
            }],
            &[50.0],
        );
        assert!(t.is_empty() && f == [0.0]);
    }

    #[test]
    fn trailing_zeros_and_itm_floor_match_brute_force() {
        let cases: Vec<(Vec<f64>, Vec<f64>)> = vec![
            (vec![12.0, 30.0, 7.5, 22.0], vec![50.0, 30.0, 20.0, 10.0]),
            (vec![12.0, 30.0, 7.5], vec![25.0, 25.0, 25.0]),
            (vec![12.0, 30.0, 7.5, 22.0], vec![50.0, 20.0, 20.0, 20.0]),
            (vec![12.0, 30.0, 7.5], vec![50.0, 30.0, 20.0, 10.0, 5.0]),
            (vec![12.0, 30.0, 7.5, 22.0], vec![50.0, 30.0, 0.0, 0.0]),
            (vec![15.0], vec![100.0, 50.0]),
            (vec![12.0, 30.0], vec![0.0, 0.0]),
        ];
        for (stacks, payouts) in cases {
            let got = malmuth_harville(&stacks, &payouts);
            let want = brute(&stacks, &payouts);
            for (a, b) in got.iter().zip(&want) {
                assert!(
                    (a - b).abs() < 1e-12,
                    "{stacks:?} {payouts:?}: {got:?} vs {want:?}"
                );
            }
        }
        // Grouped ITM with floor subtraction and multi-digit mixed-radix odometer.
        let groups = [
            Group {
                stack: 20.0,
                count: 2,
            },
            Group {
                stack: 10.0,
                count: 2,
            },
        ];
        let payouts = [40.0, 25.0, 15.0, 10.0, 5.0, 5.0];
        let (t, f) = malmuth_harville_groups(&[12.0, 30.0], &groups, &payouts);
        let want = brute(&[12.0, 30.0, 20.0, 20.0, 10.0, 10.0], &payouts);
        assert!((t[0] - want[0]).abs() < 1e-12 && (t[1] - want[1]).abs() < 1e-12);
        assert!((f[0] - want[2]).abs() < 1e-12 && (f[1] - want[4]).abs() < 1e-12);
    }

    /// A stack of its own for every player elsewhere: races pay the table and the
    /// others what the finishing orders pay them, and go on where those end.
    #[test]
    fn races_pay_everyone_what_the_finishing_orders_pay() {
        let own = |n: usize| -> Vec<Group> {
            let stack = |k: usize| 6.0 + 2.9 * k as f64 + (k % 3) as f64;
            (0..n)
                .map(|k| Group {
                    stack: stack(k),
                    count: 1,
                })
                .collect()
        };
        let falling = |n: usize| (1..=n).map(|k| 100.0 / k as f64).collect::<Vec<_>>();
        let table: Vec<f64> = (0..8).map(|k| 9.0 + 4.3 * k as f64).collect();
        let mut bubble = own(4);
        bubble.push(Group {
            stack: 25.0,
            count: 60,
        });
        for (seats, groups, paid) in [(8, own(10), 9), (8, own(9), 17), (3, bubble, 63)] {
            let (table, payouts) = (&table[..seats], falling(paid));
            assert!(many_orders(seats, &groups, &payouts) && can_price(seats, &groups, paid));
            let (seats, field) = prizes_of_all(table, &groups, &payouts);
            let want = malmuth_harville_groups(table, &groups, &payouts);
            let pairs = (seats.iter().zip(&want.0)).chain(field.iter().zip(&want.1));
            for (got, want) in pairs {
                assert!((got - want).abs() < 1e-9 * payouts[0], "{got} {want}");
            }
        }
        // three tables left
        let (groups, payouts) = (own(19), falling(27));
        assert!(state_count(8, &groups, 27).is_none() && can_price(8, &groups, 27));
        let (seats, field) = prizes_of_all(&table, &groups, &payouts);
        let got: f64 = seats.iter().chain(&field).sum();
        let paid: f64 = payouts.iter().sum();
        assert!((paid - got).abs() < 1e-8 * paid, "{got} of {paid}");
        // thousands of places are still too many
        let crowd = [Group {
            stack: 20.0,
            count: 4000,
        }];
        assert!(can_price(9, &crowd, 8) && !can_price(9, &crowd, 4000));
    }

    #[test]
    fn state_count_rejects_overflow() {
        assert_eq!(
            state_count(
                2,
                &[Group {
                    stack: 10.0,
                    count: usize::MAX,
                }],
                3
            ),
            None
        );
        assert_eq!(state_count(usize::MAX, &[], 3), None);
        assert_eq!(state_count(64, &[], 3), None);
        #[cfg(target_pointer_width = "64")]
        assert_eq!(state_count(1usize << 32, &[], 3), None);
    }
}
