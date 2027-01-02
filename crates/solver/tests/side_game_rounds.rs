//! What a pot is worth in a side game, counted pot by pot from the rules.
//!
//! `SideGame::gains` works its numbers out one pair of players at a time. Here
//! a whole round is played to its end in every way it can go, each pot won by
//! any seat as often as by any other, and everybody pays then what the rules
//! say. What a pot changes is the rest of the round after it less the rest of
//! the round before it.

use std::collections::HashMap;

use solver::side_game::SideGame;

/// The most seats a round is counted for.
const SEATS: usize = 6;
/// The squids each seat holds; in a stand-up game 1 for a seat that sits.
type Held = [u32; SEATS];

#[derive(Clone, Copy)]
struct Rules<'a> {
    seats: usize,
    /// What a player with so many squids gets from each one without any.
    price: &'a dyn Fn(u32) -> f64,
    /// The round ends after this many more pots; without it, when one player
    /// is left without a squid.
    pots: Option<u32>,
    /// Who sits, sits: a second pot changes nothing.
    one_is_all: bool,
}

impl Rules<'_> {
    fn after(&self, held: &Held, winner: usize) -> Held {
        let mut held = *held;
        held[winner] = if self.one_is_all { 1 } else { held[winner] + 1 };
        held
    }

    /// What the rest of the round is worth to each seat.
    fn rest(&self, held: &Held) -> Held64 {
        let mut worth = [0.0; SEATS];
        let mut open = HashMap::from([(*held, 1.0)]);
        let mut played = 0;
        // (the ways that are still open get rarer with each pot)
        while open.values().sum::<f64>() > 1e-13 {
            let mut next = HashMap::new();
            for (held, chance) in open {
                let without = held[..self.seats].iter().filter(|&&c| c == 0).count();
                if self.pots.map_or(without <= 1, |pots| played == pots) {
                    self.pay(&held, chance, &mut worth);
                    continue;
                }
                for winner in 0..self.seats {
                    let held = self.after(&held, winner);
                    *next.entry(held).or_insert(0.0) += chance / self.seats as f64;
                }
            }
            open = next;
            played += 1;
        }
        worth
    }

    fn pay(&self, held: &Held, chance: f64, worth: &mut Held64) {
        for payer in (0..self.seats).filter(|&i| held[i] == 0) {
            for taker in (0..self.seats).filter(|&j| j != payer) {
                let x = chance * (self.price)(held[taker]);
                worth[payer] -= x;
                worth[taker] += x;
            }
        }
    }

    /// The table of `game`, from `held` on, against what the rules say.
    fn check(&self, game: &SideGame, held: &Held) {
        game.validate(self.seats).unwrap();
        let now = self.rest(held);
        let table = game.gains(self.seats).unwrap();
        for (winner, gains) in table.iter().enumerate() {
            let pots = self.pots.map(|pots| pots - 1);
            let then = Rules { pots, ..*self }.rest(&self.after(held, winner));
            for (p, gain) in gains.iter().enumerate() {
                let want = then[p] - now[p];
                assert!(
                    (gain - want).abs() < 1e-9 * (1.0 + want.abs()),
                    "{game:?}: {p} when {winner} wins: {gain}, counted {want}"
                );
                // (the Lab counts on it that a pot is worth winning)
                let own = table[p][p];
                assert!(
                    own > gain - 1e-9,
                    "{game:?}: {p} would rather see {winner} win"
                );
            }
        }
    }
}

type Held64 = [f64; SEATS];

/// Every way so many seats can hold up to `most` squids each, whoever of them
/// holds how many (the seats of a round have no order).
fn ways(seats: usize, most: u32) -> Vec<Held> {
    let mut all = vec![[0; SEATS]];
    for p in 0..seats {
        let from = |held: &Held| if p == 0 { 0 } else { held[p - 1] };
        let with = |held: Held| {
            (from(&held)..=most).map(move |squids| {
                let mut held = held;
                held[p] = squids;
                held
            })
        };
        all = all.into_iter().flat_map(with).collect();
    }
    all
}

#[test]
fn stand_up_rounds() {
    for seats in 2..=SEATS {
        for standing in 2..=seats {
            // (who stands: the first of them, and once the last)
            for turned in [false, true] {
                let stands = |i: usize| {
                    if turned {
                        i >= seats - standing
                    } else {
                        i < standing
                    }
                };
                let game = SideGame::StandUp {
                    amount: 2.5,
                    standing: (0..seats).map(stands).collect(),
                };
                let rules = Rules {
                    seats,
                    price: &|sits| if sits > 0 { 2.5 } else { 0.0 },
                    pots: None,
                    one_is_all: true,
                };
                let held = std::array::from_fn(|i| u32::from(i < seats && !stands(i)));
                rules.check(&game, &held);
            }
        }
    }
}

#[test]
fn squid_rounds() {
    let mut rounds = 0;
    // one price for every squid; more for each from two or three on; or as
    // little as there can be, where the third squid adds nothing
    for (raised_from, raised_amount) in [(0, 0.0), (2, 3.0), (3, 5.5), (3, 1.0)] {
        let price = |squids: u32| {
            let raised = raised_from > 0 && squids >= raised_from;
            squids as f64 * if raised { raised_amount } else { 1.5 }
        };
        for (seats, most) in [(2, 4), (3, 4), (4, 3), (5, 1)] {
            for held in ways(seats, most) {
                let without = held[..seats].iter().filter(|&&c| c == 0).count();
                let ends = (without > 1).then_some(None).into_iter();
                let fixed = (1..=5).filter(|_| without > 0).map(Some);
                for pots in ends.chain(fixed) {
                    let game = SideGame::Squid {
                        amount: 1.5,
                        held: held[..seats].to_vec(),
                        raised_from,
                        raised_amount,
                        pots_left: pots,
                    };
                    let rules = Rules {
                        seats,
                        price: &price,
                        pots,
                        one_is_all: false,
                    };
                    rules.check(&game, &held);
                    rounds += 1;
                }
            }
        }
    }
    println!("{rounds} squid rounds");
    assert!(rounds > 800, "{rounds}");
}
