//! What random_postflop.rs and random_three.rs share: boards, ranges and
//! prizes, and how what two solvers learned is compared.

#[cfg(feature = "card")]
use solver::gpu::plan::RiverMode;
use solver::{
    cards::card_to_string,
    icm::{bounty::Bounties, postflop::PostflopIcm},
    preflop::{equity::class_label, FieldGroup},
    side_game::Gains,
    store::Store,
    tree::SENTINEL,
};

use crate::dice::{self, Dice};

/// How the card solves a game, and how exactly that keeps its numbers.
pub struct Kept {
    pub plan: String,
    /// The largest step between two of them, as a share of the largest of a
    /// decision.
    pub step: f32,
    /// How many steps the regrets and the sums of a river decision have, where
    /// it keeps them as squares.
    pub squares: [Option<f32>; 2],
}

impl Kept {
    pub fn exactly(plan: impl Into<String>) -> Kept {
        Kept {
            plan: plan.into(),
            step: 0.0,
            squares: [None; 2],
        }
    }

    /// In 16 bits, with the river as `river` says.
    #[cfg(feature = "card")]
    pub fn small(river: RiverMode) -> Kept {
        let (step, squares) = match river {
            RiverMode::Exact16 => (1.0 / 32767.0, [None; 2]),
            RiverMode::I8RegretU16Strat => (0.016, [Some(127.0), None]),
            RiverMode::CompactU8Sqrt => (0.016, [Some(127.0), Some(255.0)]),
        };
        Kept {
            plan: format!("{river:?}"),
            step,
            squares,
        }
    }
}

pub fn board(d: &mut Dice, cards: usize) -> String {
    let mut deck: Vec<String> = (0..52).map(card_to_string).collect();
    // (boards of few suits and few ranks are rare otherwise)
    match d.below(5) {
        0 => deck.retain(|card| !card.ends_with(['c', 'd'])),
        1 => deck.retain(|card| card.starts_with(['7', '8', '9'])),
        _ => {}
    }
    (0..cards)
        .map(|_| deck.remove(d.below(deck.len())))
        .collect()
}

/// Up to `most` kinds of hands.
pub fn range(d: &mut Dice, most: usize) -> String {
    let weighted = d.chance(0.6);
    // (one hand by its suits leaves fewer suits alike)
    let by_suit = d.chance(0.2);
    let hands: Vec<String> = (0..1 + d.below(most))
        .map(|_| {
            let mut hands = class_label(d.below(169));
            if by_suit && d.chance(0.3) {
                let first = d.below(52);
                let other = (first + 1 + d.below(51)) % 52;
                hands = [first, other].map(|c| card_to_string(c as u8)).concat();
            }
            match weighted {
                true => format!("{hands}:{:.3}", 0.001 + 0.999 * d.share()),
                false => hands,
            }
        })
        .collect();
    hands.join(",")
}

/// Prizes, and at times bounties, for `players` in the hand.
pub fn prizes(d: &mut Dice, players: usize, behind: Option<Vec<f64>>) -> PostflopIcm {
    let payouts = d.pick(&[
        vec![50.0, 30.0, 20.0],
        vec![100.0],
        vec![6.0, 4.0, 2.0, 1.0],
        vec![40.0, 25.0, 15.0, 10.0, 10.0],
    ]);
    let field = [(40.0, 7), (15.0, 20)].map(|(stack, count)| FieldGroup { stack, count });
    PostflopIcm {
        payouts,
        behind,
        others: d.pick(&[vec![], vec![12.0], vec![12.0, 25.0, 80.0]]),
        field_groups: d.pick(&[vec![], vec![], field.to_vec()]),
        bounties: d.chance(0.4).then(|| Bounties {
            start: 0.0,
            seats: (0..players).map(|_| d.tenth(0.0, 20.0)).collect(),
            elsewhere: d.pick(&[0.0, 12.0]),
            paid: d.pick(&[0.0, 0.5, 1.0]),
        }),
        before_hand: None,
    }
}

/// What the side game of game `number` gives each of the `players` in the hand
/// when one of them wins the pot, if there is a side game: they sit at a table
/// of up to nine. One in five is any table of amounts at all.
pub fn side_gains(number: u64, players: usize) -> Option<Gains> {
    let mut d = Dice::new(!number ^ 0xf10b);
    let seats = players + d.below(10 - players);
    let game = dice::side_game(number, seats)?;
    if d.chance(0.2) {
        let mut row = || (0..players).map(|_| d.tenth(-12.0, 12.0)).collect();
        return Some((0..players).map(|_| row()).collect());
    }
    let first = d.below(seats - players + 1);
    let all = game.gains(seats)?;
    let of = |row: &Vec<f64>| row[first..][..players].to_vec();
    Some(all[first..][..players].iter().map(of).collect())
}

/// A decision: its node, where its numbers begin, how many actions it has,
/// which cards were dealt on the way and whether the last of them was the river.
pub struct Decision {
    pub node: u32,
    pub at: u64,
    pub actions: usize,
    pub dealt: u64,
    pub river: bool,
}

/// The numbers of one decision.
struct Row {
    /// Zero for a hand that holds a card dealt before: nobody has it then.
    numbers: Vec<f32>,
    /// The largest of all hands, of those too, and the card has other numbers
    /// for them than the CPU: steps are a share of it.
    largest: f32,
}

fn largest(of: &[f32]) -> f32 {
    of.iter().fold(0.0, |most, v| most.max(v.abs()))
}

/// What one player has learned in a solver, decision by decision.
pub struct Learned<'a> {
    /// The cards of each hand.
    pub hands: Vec<u64>,
    pub decisions: Vec<Decision>,
    pub regrets: &'a Store,
    pub sums: &'a Store,
}

/// The cards dealt on the way to each node of a tree. `nodes`: whether it is
/// one where a card is dealt, its first place in `children` and how many.
pub fn dealt(nodes: impl Iterator<Item = (bool, u32, u8)>, children: &[u32]) -> Vec<u64> {
    let mut out = vec![0; children.len() + 1];
    for (node, (card, first, count)) in nodes.enumerate() {
        let count = if card { 52 } else { count as usize };
        for (slot, &child) in children[first as usize..][..count].iter().enumerate() {
            if child != SENTINEL {
                out[child as usize] = out[node] | if card { 1 << slot } else { 0 };
            }
        }
    }
    out
}

impl Learned<'_> {
    fn rows<'a>(&'a self, of: &'a Store) -> impl Iterator<Item = Row> + 'a {
        self.decisions.iter().map(|d| {
            let mut numbers = vec![0f32; d.actions * self.hands.len()];
            // SAFETY: nothing else uses the solver
            unsafe { of.read_f32(d.node, d.at, numbers.len(), &mut numbers) };
            let largest = largest(&numbers);
            for (number, hand) in numbers.iter_mut().zip(self.hands.iter().cycle()) {
                if hand & d.dealt != 0 {
                    *number = 0.0;
                }
            }
            Row { numbers, largest }
        })
    }

    /// The regrets and the sums in 32 bits, out of a copy in 16. Those are too
    /// few for what a card keeps in 8 bits as `squares`: the smallest of these
    /// come out up to 2% off, and with them how a hand plays that has no others.
    pub fn in_full(&self, squares: [Option<f32>; 2]) -> [Store; 2] {
        let len = |d: &Decision| d.actions * self.hands.len();
        let end = self.decisions.iter().map(|d| d.at + len(d) as u64).max();
        [(self.regrets, squares[0]), (self.sums, squares[1])].map(|(of, steps)| {
            let full = Store::f32(end.unwrap_or(0));
            for d in &self.decisions {
                let mut numbers = vec![0f32; len(d)];
                // SAFETY: nothing else uses the solver, or this copy
                unsafe { of.read_f32(d.node, d.at, numbers.len(), &mut numbers) };
                let top = largest(&numbers);
                if let Some(steps) = steps.filter(|_| d.river && top > 0.0) {
                    for v in &mut numbers {
                        let step = ((v.abs() / top).sqrt() * steps).round() / steps;
                        *v = (step * step * top).copysign(*v);
                    }
                }
                unsafe { full.write_f32(d.node, d.at, numbers.len(), &numbers) };
            }
            full
        })
    }

    /// What each hand's regrets add up to that speak for an action.
    fn for_an_action(&self, regrets: &[f32]) -> Vec<f32> {
        let of = |h: usize| {
            let own = regrets[h..].iter().step_by(self.hands.len());
            own.map(|r| r.max(0.0)).sum()
        };
        (0..self.hands.len()).map(of).collect()
    }

    /// Whether every solver plays the same by these regrets. By next to
    /// nothing a hand plays evenly, but in 16 bits it goes by its regrets
    /// however small they are.
    pub fn plain(&self) -> bool {
        let small = |sum: &f32| *sum > 0.0 && *sum <= 1e-12;
        !(self.rows(self.regrets)).any(|r| self.for_an_action(&r.numbers).iter().any(small))
    }

    /// What the player goes on to play at a decision with these regrets.
    fn plays(&self, regrets: &[f32]) -> Vec<f32> {
        let sums = self.for_an_action(regrets);
        let least = match self.regrets {
            Store::F32(_) => 1e-12,
            _ => 0.0,
        };
        let evenly = self.hands.len() as f32 / regrets.len() as f32;
        let each = regrets.iter().enumerate();
        each.map(|(i, r)| match sums[i % self.hands.len()] {
            sum if sum > least => r.max(0.0) / sum,
            _ => evenly,
        })
        .collect()
    }

    /// Whether the player goes on to play the same in both. A hand with
    /// nothing to choose between has regrets of exactly zero in one and of
    /// next to nothing in the other, and plays evenly there and not here.
    fn plays_like(&self, other: &Learned) -> bool {
        let both = self.rows(self.regrets).zip(other.rows(other.regrets));
        both.into_iter()
            .all(|(x, y)| dice::apart(&self.plays(&x.numbers), &other.plays(&y.numbers)) < 1e-2)
    }
}

/// How far two players' numbers are apart beyond one `step`: as a share of the
/// largest of all, and of the largest of the same decision, there also beyond
/// what any number is off that is the difference of two large ones.
fn apart(
    a: impl Iterator<Item = Row>,
    b: impl Iterator<Item = Row>,
    step: f32,
) -> (/* of all */ f32, /* of the decision */ f32) {
    let rows: Vec<_> = a
        .zip(b)
        .map(|(x, y)| {
            let off = dice::apart(&x.numbers, &y.numbers) - step * x.largest.max(y.largest);
            (off.max(0.0), largest(&x.numbers))
        })
        .collect();
    let top = rows.iter().fold(1e-12f32, |most, row| most.max(row.1));
    // where hands (almost) never get to, a number is all noise
    let own = rows.iter().filter(|row| row.1 > 1e-4 * top);
    (
        rows.iter().fold(0f32, |most, row| most.max(row.0)) / top,
        own.fold(0f32, |most, row| most.max((row.0 - 1e-5 * top) / row.1)),
    )
}

/// Hold the numbers a card has to those it was given, where it keeps them in
/// steps.
pub fn well_kept(given: &[Learned], card: &[Learned], step: f32) -> Result<(), String> {
    for (p, (x, y)) in given.iter().zip(card).enumerate() {
        // (not all of these games are kept in 32 bits before)
        let step = step + 1e-4;
        let regrets = apart(x.rows(x.regrets), y.rows(y.regrets), step).1;
        let sums = apart(x.rows(x.sums), y.rows(y.sums), step).1;
        if regrets.max(sums) > 0.0 {
            return Err(format!(
                "the regrets of learner {p} are {regrets:.0e}, the sums {sums:.0e} of a decision \
                 further off what the card was given than its steps"
            ));
        }
    }
    Ok(())
}

/// Hold what the players learned in one round on the card to the CPU's.
///
/// They learn one after another, each against what those before have just
/// learned and what those after them played until now. So a learner is compared
/// only while all of these play the same in both: `plain` says it of the start
/// of the round, `exact` that nothing was rounded within it that the card did
/// not round. `step`: how exactly the numbers are kept.
pub fn same_round(
    cpu: &[Learned],
    card: &[Learned],
    plain: &[bool],
    exact: bool,
    step: f32,
) -> Result<String, String> {
    let mut told = Vec::new();
    for (p, (x, y)) in cpu.iter().zip(card).enumerate() {
        if plain[p + 1..].iter().all(|plain| *plain) {
            let regrets = apart(x.rows(x.regrets), y.rows(y.regrets), step);
            let sums = apart(x.rows(x.sums), y.rows(y.sums), step);
            let line = format!(
                "learner {p}: regrets {:.0e} ({:.0e}), sums {:.0e} ({:.0e})",
                regrets.0, regrets.1, sums.0, sums.1
            );
            let good = |of: (f32, f32)| of.0 <= 1e-4 && of.1 <= 1e-2;
            if !good(regrets) || !good(sums) {
                return Err(format!("one round of {line} apart"));
            }
            told.push(line);
        }
        if !exact || !x.plays_like(y) {
            break;
        }
    }
    Ok(format!("one round of {}", told.join(", ")))
}
