//! Random games for the tests that hold the graphics card to the processor
//! (random_postflop.rs, random_three.rs, random_preflop.rs).
//!
//! Every game has a number, and the number says all of it. SOLVER_RANDOM is
//! how many are played (300 without it), SOLVER_RANDOM_FROM the first one.
//! Some of those without prizes have a side game; with
//! SOLVER_RANDOM_SIDE_GAMES=1 every one of them has. The same goes for a prize
//! for 7-2 after the flop, and SOLVER_RANDOM_PRIZES=1.

use std::fmt::Display;

use solver::side_game::SideGame;

/// Chance from a number: the same number throws the same.
#[derive(Clone)]
pub struct Dice(u64);

impl Dice {
    pub fn new(number: u64) -> Dice {
        Dice(number.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5bf0_3635)
    }

    fn throw(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.throw() % n as u64) as usize
    }

    /// From 0 up to 1.
    pub fn share(&mut self) -> f64 {
        (self.throw() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn chance(&mut self, share: f64) -> bool {
        self.share() < share
    }

    pub fn pick<T: Clone>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())].clone()
    }

    /// From `low` to `high`, in steps of a tenth.
    pub fn tenth(&mut self, low: f64, high: f64) -> f64 {
        ((low + (high - low) * self.share()) * 10.0).round() / 10.0
    }
}

pub fn setting(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.trim().parse().ok()
}

/// Play the games one after another and fail at the end if one went wrong.
/// `play` gives a line about a game that went well.
pub fn play_all<E: Display>(play: impl Fn(u64) -> Result<String, E>) {
    let first = setting("SOLVER_RANDOM_FROM").unwrap_or(1);
    let games = setting("SOLVER_RANDOM").unwrap_or(300);
    let mut wrong = Vec::new();
    for number in first..first + games {
        match play(number) {
            Ok(line) => println!("{number}: {line}"),
            Err(why) => {
                println!("{number}: WRONG: {why}");
                wrong.push(number);
            }
        }
    }
    println!("{games} games, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "games {wrong:?} went wrong");
}

/// The side game of game `number` at a table of `seats`, if it has one. It is
/// thrown apart from the rest, which stays what the number said before there
/// were side games.
pub fn side_game(number: u64, seats: usize) -> Option<SideGame> {
    let mut d = Dice::new(!number);
    if !d.chance(0.4) && setting("SOLVER_RANDOM_SIDE_GAMES") != Some(1) {
        return None;
    }
    loop {
        let amount = d.pick(&[0.5, 2.0, 3.0, 20.0]);
        let raised = d.chance(0.3);
        let game = match d.below(3) {
            0 => SideGame::StandUp {
                amount,
                standing: (0..seats).map(|_| d.chance(0.7)).collect(),
            },
            1 => SideGame::Squid {
                amount,
                held: (0..seats).map(|_| d.pick(&[0, 0, 0, 1, 2, 5])).collect(),
                raised_from: if raised { d.pick(&[2, 4]) } else { 0 },
                raised_amount: if raised { amount * 1.5 } else { 0.0 },
                pots_left: d.chance(0.4).then(|| 1 + d.below(8) as u32),
            },
            _ => SideGame::SeatPrize {
                amount,
                seat: d.below(seats),
            },
        };
        // (a round has to have some way to go)
        if game.validate(seats).is_ok() {
            return Some(game);
        }
    }
}

/// The largest difference between two lists. A number that is none is one.
pub fn apart(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).fold(0.0, |most: f32, (x, y)| {
        let d = (x - y).abs();
        if d.is_nan() {
            f32::INFINITY
        } else {
            most.max(d)
        }
    })
}

/// The same for two lists of results.
pub fn far(a: &[f64], b: &[f64]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).fold(0.0, |most: f64, (x, y)| {
        let d = (x - y).abs();
        if d.is_nan() {
            f64::INFINITY
        } else {
            most.max(d)
        }
    })
}
