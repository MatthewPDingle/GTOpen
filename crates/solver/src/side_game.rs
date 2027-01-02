//! Side games of a cash table: money that changes hands because of who wins
//! a pot, on top of the pot itself.
//!
//! In a stand-up game everybody starts standing, a player who wins a pot
//! sits down, and the last one standing pays every other player. In the
//! squid game a pot wins a squid, and who has none when the round ends pays
//! for every squid the others hold. Neither depends on the cards, only on
//! who wins the pot, so for one hand the whole side game comes down to a
//! small table: what each seat gains, in bb, when a given seat wins the pot
//! alone ([`SideGame::gains`]). A split pot wins nobody anything and leaves
//! the round where it was. When players are all in for different amounts the
//! main pot counts, the one they all play for.
//!
//! The seven-deuce game is the exception: its prize goes with the winner's
//! cards ([`SideGame::SevenDeuce`]).
//!
//! The table is the change of what the rest of the round is worth to each
//! seat. That needs an assumption about the hands still to come: every
//! player is equally likely to win each of them. (In a stand-up game only
//! the players still standing matter: a pot won by a seated player changes
//! nothing.) Under it the values are exact, worked out one pair of players
//! at a time: what i pays j when the round ends (`Round::pays`).
//!
//! For `s` players standing out of `n` and `x` bb paid to each of the
//! others, a standing player who wins gains `n x / s`, every other standing
//! player loses `n x / (s (s - 1))`, and a seated player nothing.
//!
//! Nothing here is raked.

use serde::{Deserialize, Serialize};

/// Both reprice every pot; tournaments have no side games.
pub const NOT_WITH_ICM: &str = "a side game cannot be combined with tournament payouts (ICM)";
/// The most squids one seat can hold, and pots a round can still have.
const MAX_SQUIDS: u32 = 60;
/// The most one payment can be, in bb.
const MAX_AMOUNT: f64 = 100_000.0;

/// A side game as it stands before the hand. Lists have one entry per seat,
/// in the order of the table's positions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SideGame {
    /// Stand-up (nit) game: win a pot and sit down; the last one standing
    /// pays every other player `amount` bb.
    StandUp { amount: f64, standing: Vec<bool> },
    /// Squid game: a pot wins a squid, and a player can hold several. When
    /// the round ends, a player without one pays every other player
    /// `amount` bb for each squid that player holds.
    Squid {
        amount: f64,
        /// Squids each seat holds.
        held: Vec<u32>,
        /// From this many squids on, all of a player's squids are worth
        /// `raised_amount` each (0: the price never changes).
        #[serde(default, skip_serializing_if = "is_zero_count")]
        raised_from: u32,
        #[serde(default, skip_serializing_if = "is_zero")]
        raised_amount: f64,
        /// The round ends after this many more pots, the one now played
        /// included. Absent: when only one player is without a squid.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pots_left: Option<u32>,
    },
    /// Money that only one seat can win, and does by winning the pot: a pot
    /// for the small blind, or a kitty for winning twice in a row. When that
    /// seat does not win it, it stays up for later hands, where every player
    /// has the same chance of it.
    SeatPrize { amount: f64, seat: usize },
    /// Seven-deuce: a player who wins the pot alone holding 7-2 gets
    /// `amount` bb from each of the others. The one game here that depends
    /// on the cards, so it has no [`SideGame::gains`]; the Preflop Lab
    /// prices it by hand (`preflop/seven_deuce.rs`).
    SevenDeuce {
        amount: f64,
        /// Suited 7-2 wins it too.
        #[serde(default = "yes", skip_serializing_if = "is_yes")]
        suited: bool,
        /// Everyone dealt in pays. If not, only the players who did not fold
        /// before the flop do.
        #[serde(default = "yes", skip_serializing_if = "is_yes")]
        everyone: bool,
    },
}

fn yes() -> bool {
    true
}
fn is_yes(x: &bool) -> bool {
    *x
}
fn is_zero_count(x: &u32) -> bool {
    *x == 0
}
fn is_zero(x: &f64) -> bool {
    *x == 0.0
}

/// `gains[w][p]`: what seat p gains, in bb, when seat w wins the pot alone.
pub type Gains = Vec<Vec<f64>>;

/// What a player gets from each player who ends without a squid.
#[derive(Clone, Copy)]
struct Price {
    /// One squid and every further one, below `raised_from`.
    each: f64,
    raised_from: u32,
    raised: f64,
    /// Stand-up: any number of squids is worth one.
    flat: bool,
}

impl Price {
    fn of(&self, squids: u32) -> f64 {
        if squids == 0 {
            0.0
        } else if self.flat {
            self.each
        } else {
            squids as f64 * self.slope(squids)
        }
    }
    /// The price of one more squid at `squids` and above, where the price
    /// no longer changes.
    fn slope(&self, squids: u32) -> f64 {
        if self.flat {
            0.0
        } else if self.raised_from > 0 && squids >= self.raised_from {
            self.raised
        } else {
            self.each
        }
    }
    /// From how many squids on `of` is a straight line.
    fn straight_from(&self) -> u32 {
        self.raised_from.max(1)
    }
}

/// A round of squids as it stands, for `Round::values`.
struct Round {
    price: Price,
    held: Vec<u32>,
    pots_left: Option<u32>,
}

impl Round {
    /// Expected payment from a player who has no squid to one who holds
    /// `c`, when the round ends as soon as one player is without a squid
    /// and `z` are now: `h[z][c]`, with `h[z][0]` for a receiver who has
    /// none yet either. Only the winners who change something count: a
    /// player without a squid (`z` of them) or the receiver.
    fn until_one_left(&self, zeros: u32) -> Vec<Vec<f64>> {
        let straight = self.price.straight_from();
        let top = straight.max(self.held.iter().copied().max().unwrap_or(0) + 1);
        let v = self.price.slope(top);
        let base = self.price.of(top) - v * top as f64;
        // beyond `top`: (base + v c) / z + v late(z)
        let mut late = 0.0;
        let mut rows: Vec<Vec<f64>> = vec![Vec::new()]; // z = 0 cannot happen
        for z in 1..=zeros {
            let zf = z as f64;
            if z > 1 {
                late = ((zf - 1.0) * late + 1.0 / zf) / zf;
            }
            let mut row = vec![0f64; top as usize + 2];
            for c in (1..=top + 1).rev() {
                row[c as usize] = if z == 1 {
                    self.price.of(c)
                } else if c >= top {
                    (base + v * c as f64) / zf + v * late
                } else {
                    let before = rows[z as usize - 1][c as usize];
                    ((zf - 1.0) * before + row[c as usize + 1]) / (zf + 1.0)
                };
            }
            if z > 1 {
                let before = &rows[z as usize - 1];
                row[0] = (before[1] + (zf - 2.0) * before[0]) / zf;
            }
            rows.push(row);
        }
        rows
    }

    /// What the rest of the round is worth to each seat.
    fn values(&self) -> Vec<f64> {
        let n = self.held.len();
        let zeros = self.held.iter().filter(|&&c| c == 0).count() as u32;
        let mut value = vec![0f64; n];
        if zeros == 0 {
            return value; // nobody will have to pay
        }
        let table = match self.pots_left {
            None => self.until_one_left(zeros),
            Some(_) => Vec::new(),
        };
        // from a player without a squid to one who holds c
        let pays = |c: u32| -> f64 {
            let Some(left) = self.pots_left else {
                return table[zeros as usize][c as usize];
            };
            // the payer wins none of the pots left, the receiver k of them
            let none = (1.0 - 1.0 / n as f64).powi(left as i32);
            let one = 1.0 / (n as f64 - 1.0);
            let mut chance = (1.0 - one).powi(left as i32);
            if one >= 1.0 {
                return none * self.price.of(c + left); // two players: the other wins them all
            }
            let mut sum = 0.0;
            for k in 0..=left {
                sum += chance * self.price.of(c + k);
                chance *= (left - k) as f64 / (k + 1) as f64 * one / (1.0 - one);
            }
            none * sum
        };
        for payer in (0..n).filter(|&i| self.held[i] == 0) {
            for taker in (0..n).filter(|&j| j != payer) {
                let x = pays(self.held[taker]);
                value[payer] -= x;
                value[taker] += x;
            }
        }
        value
    }

    /// The round after `winner` has won a pot.
    fn after(&self, winner: usize) -> Round {
        let mut held = self.held.clone();
        held[winner] += 1;
        Round {
            price: self.price,
            held,
            pots_left: self.pots_left.map(|k| k - 1),
        }
    }

    fn gains(&self) -> Gains {
        let now = self.values();
        (0..self.held.len())
            .map(|w| {
                let then = self.after(w).values();
                then.iter().zip(&now).map(|(a, b)| a - b).collect()
            })
            .collect()
    }
}

impl SideGame {
    /// Whether the game can be played by `n` seats as it stands.
    pub fn validate(&self, n: usize) -> Result<(), String> {
        let amount_ok = |name: &str, x: f64| -> Result<(), String> {
            if x.is_finite() && x > 0.0 && x <= MAX_AMOUNT {
                Ok(())
            } else {
                Err(format!(
                    "the side game's {name} must be more than 0 bb, got {x}"
                ))
            }
        };
        match self {
            SideGame::StandUp { amount, standing } => {
                amount_ok("amount", *amount)?;
                if standing.len() != n {
                    return Err(format!(
                        "the stand-up game needs to know for each of the {n} seats whether it stands"
                    ));
                }
                if standing.iter().filter(|&&s| s).count() < 2 {
                    return Err(
                        "a stand-up game is over once only one player stands: have at least two standing"
                            .into(),
                    );
                }
            }
            SideGame::Squid {
                amount,
                held,
                raised_from,
                raised_amount,
                pots_left,
            } => {
                amount_ok("amount", *amount)?;
                if held.len() != n {
                    return Err(format!(
                        "the squid game needs the squids of each of the {n} seats"
                    ));
                }
                if held.iter().any(|&c| c > MAX_SQUIDS) {
                    return Err(format!(
                        "a seat can hold at most {MAX_SQUIDS} squids in the squid game"
                    ));
                }
                match raised_from {
                    0 if *raised_amount != 0.0 => {
                        return Err("say from how many squids the squid game's higher price counts (raised_from)".into());
                    }
                    0 => {}
                    1 => {
                        return Err(
                            "the squid game's higher price starts at two or more squids".into()
                        );
                    }
                    k if *k > MAX_SQUIDS => {
                        return Err(format!(
                            "the squid game's higher price must start at {MAX_SQUIDS} squids or fewer"
                        ));
                    }
                    k => {
                        amount_ok("higher price", *raised_amount)?;
                        // (a pot that costs its winner money has no price in the Lab)
                        let least = amount * (k - 1) as f64 / *k as f64;
                        if *raised_amount < least {
                            return Err(format!(
                                "with the squid game's higher price {k} squids would be worth less than {}: it must be at least {} bb",
                                k - 1,
                                (100.0 * least).ceil() / 100.0
                            ));
                        }
                    }
                }
                let without = held.iter().filter(|&&c| c == 0).count();
                match pots_left {
                    None if without < 2 => {
                        return Err("the squid game is over once only one player is without a squid: have at least two without".into());
                    }
                    Some(k) if !(1..=MAX_SQUIDS).contains(k) => {
                        return Err(format!(
                            "the squid game can have 1 to {MAX_SQUIDS} pots left, got {k}"
                        ));
                    }
                    Some(_) if without == 0 => {
                        return Err(
                            "everybody has a squid, so nobody will pay in this squid game".into(),
                        );
                    }
                    _ => {}
                }
            }
            SideGame::SeatPrize { amount, seat } => {
                amount_ok("prize", *amount)?;
                if *seat >= n {
                    return Err(format!("the prize seat {seat} is not one of the {n} seats"));
                }
            }
            SideGame::SevenDeuce { amount, .. } => amount_ok("amount", *amount)?,
        }
        Ok(())
    }

    /// What each seat gains when a given seat wins the pot alone, for a game
    /// that passed `validate`. Every row adds up to zero. `None` when it
    /// depends on the winner's cards as well.
    pub fn gains(&self, n: usize) -> Option<Gains> {
        Some(match self {
            SideGame::StandUp { amount, standing } => Round {
                price: Price {
                    each: *amount,
                    raised_from: 0,
                    raised: 0.0,
                    flat: true,
                },
                held: standing.iter().map(|&s| u32::from(!s)).collect(),
                pots_left: None,
            }
            .gains(),
            SideGame::Squid {
                amount,
                held,
                raised_from,
                raised_amount,
                pots_left,
            } => Round {
                price: Price {
                    each: *amount,
                    raised_from: *raised_from,
                    raised: *raised_amount,
                    flat: false,
                },
                held: held.clone(),
                pots_left: *pots_left,
            }
            .gains(),
            SideGame::SeatPrize { amount, seat } => {
                let later = amount / n as f64;
                let mut gains = vec![vec![0.0; n]; n];
                for (p, g) in gains[*seat].iter_mut().enumerate() {
                    *g = if p == *seat { amount - later } else { -later };
                }
                gains
            }
            SideGame::SevenDeuce { .. } => return None,
        })
    }
}

/// What winning the pot instead of losing it adds for player `p` of the
/// players in `live` (a mask), averaged over who else could win it.
pub fn swing(gains: &Gains, live: u32, p: usize) -> f64 {
    let others: Vec<usize> = (0..gains.len())
        .filter(|&w| w != p && live & (1 << w) != 0)
        .collect();
    if others.is_empty() {
        return 0.0;
    }
    let lose = others.iter().map(|&w| gains[w][p]).sum::<f64>() / others.len() as f64;
    gains[p][p] - lose
}

/// The money a side game adds to a pot that the players in `live` contest:
/// their average `swing`. While each of them has the same swing the hand is
/// played exactly as with that much more in the pot.
pub fn extra_pot(gains: &Gains, live: u32) -> f64 {
    let seats: Vec<usize> = (0..gains.len()).filter(|&p| live & (1 << p) != 0).collect();
    if seats.len() < 2 {
        return 0.0;
    }
    seats.iter().map(|&p| swing(gains, live, p)).sum::<f64>() / seats.len() as f64
}

/// Whether a table given for `players` players can be used (a flop's own
/// `TreeConfig.side_gains`).
pub fn validate_gains(gains: &Gains, players: usize) -> Result<(), String> {
    if gains.len() != players || gains.iter().any(|row| row.len() != players) {
        return Err(format!(
            "side_gains needs {players} rows of {players} amounts: what each player gains when a given player wins"
        ));
    }
    if gains
        .iter()
        .flatten()
        .any(|x| !x.is_finite() || x.abs() > 1000.0 * MAX_AMOUNT)
    {
        return Err("side_gains must be finite bb amounts".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9 * (1.0 + b.abs()), "{a} vs {b}");
    }

    fn stand_up(amount: f64, standing: &[bool]) -> Gains {
        let game = SideGame::StandUp {
            amount,
            standing: standing.to_vec(),
        };
        game.validate(standing.len()).unwrap();
        game.gains(standing.len()).unwrap()
    }

    fn squid(amount: f64, held: &[u32], raised: (u32, f64), pots_left: Option<u32>) -> SideGame {
        SideGame::Squid {
            amount,
            held: held.to_vec(),
            raised_from: raised.0,
            raised_amount: raised.1,
            pots_left,
        }
    }

    #[test]
    fn stand_up_follows_the_closed_form() {
        for n in 2..=9usize {
            for s in 2..=n {
                let standing: Vec<bool> = (0..n).map(|i| i < s).collect();
                let g = stand_up(3.0, &standing);
                let (nf, sf) = (n as f64, s as f64);
                for (w, row) in g.iter().enumerate() {
                    for (p, &gain) in row.iter().enumerate() {
                        let want = if w >= s || p >= s {
                            0.0 // a seated winner changes nothing, a seated player is paid either way
                        } else if w == p {
                            nf * 3.0 / sf
                        } else {
                            -nf * 3.0 / (sf * (sf - 1.0))
                        };
                        close(gain, want);
                    }
                }
                // everybody in the hand standing: as a splash of n x / (s - 1)
                close(extra_pot(&g, (1 << s) - 1), nf * 3.0 / (sf - 1.0));
            }
        }
    }

    #[test]
    fn every_row_adds_up_to_nothing() {
        let games = [
            squid(2.0, &[0, 3, 0, 1, 0, 7], (4, 5.0), None),
            squid(2.5, &[0, 0, 2, 0, 1, 0, 0, 4, 1], (0, 0.0), Some(5)),
            squid(1.0, &[0, 2], (0, 0.0), Some(1)),
            SideGame::SeatPrize {
                amount: 12.0,
                seat: 1,
            },
        ];
        for game in games {
            let n = match &game {
                SideGame::Squid { held, .. } => held.len(),
                _ => 6,
            };
            game.validate(n).unwrap();
            for row in game.gains(n).unwrap() {
                assert!(row.iter().sum::<f64>().abs() < 1e-9, "{game:?}: {row:?}");
            }
        }
    }

    /// The rest of a round played out many times, every player equally
    /// likely to win each pot.
    fn played_out(game: &SideGame, rounds: usize) -> Vec<f64> {
        let SideGame::Squid {
            amount,
            held,
            raised_from,
            raised_amount,
            pots_left,
        } = game
        else {
            unreachable!()
        };
        let price = |c: u32| {
            if *raised_from > 0 && c >= *raised_from {
                c as f64 * raised_amount
            } else {
                c as f64 * amount
            }
        };
        let n = held.len();
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut total = vec![0f64; n];
        for _ in 0..rounds {
            let mut have = held.clone();
            let mut left = *pots_left;
            loop {
                let over = match left {
                    Some(k) => k == 0,
                    None => have.iter().filter(|&&c| c == 0).count() == 1,
                };
                if over {
                    break;
                }
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                have[(seed % n as u64) as usize] += 1;
                left = left.map(|k| k - 1);
            }
            for i in (0..n).filter(|&i| have[i] == 0) {
                for j in 0..n {
                    total[i] -= price(have[j]);
                    total[j] += price(have[j]);
                }
            }
        }
        total.iter().map(|x| x / rounds as f64).collect()
    }

    #[test]
    fn a_round_is_worth_what_playing_it_out_gives() {
        let round = |game: &SideGame| {
            let SideGame::Squid {
                amount,
                held,
                raised_from,
                raised_amount,
                pots_left,
            } = game.clone()
            else {
                unreachable!()
            };
            Round {
                price: Price {
                    each: amount,
                    raised_from,
                    raised: raised_amount,
                    flat: false,
                },
                held,
                pots_left,
            }
        };
        for game in [
            squid(1.0, &[0, 0, 0, 0, 0, 0], (0, 0.0), None),
            squid(2.0, &[0, 3, 0, 1, 0, 5], (4, 5.0), None),
            squid(2.0, &[1, 2, 0, 0], (3, 6.0), None),
            squid(2.5, &[0, 0, 2, 0, 1, 0], (0, 0.0), Some(4)),
            squid(2.5, &[0, 3, 0, 1], (5, 4.0), Some(3)),
        ] {
            let exact = round(&game).values();
            let played = played_out(&game, 1_000_000);
            for (a, b) in exact.iter().zip(&played) {
                assert!((a - b).abs() < 0.12, "{game:?}: {exact:?} vs {played:?}");
            }
        }
    }

    /// A higher price that makes one more squid worth less takes money from
    /// whoever wins the pot. From the least one on, where that squid adds
    /// nothing, nobody would rather see somebody else win.
    #[test]
    fn a_higher_price_may_not_make_a_squid_cost_money() {
        let round = |price| squid(1.0, &[0, 2, 0], (3, price), None).validate(3);
        assert!(round(0.67).is_ok() && round(2.0).is_ok());
        let why = round(0.66).unwrap_err();
        assert!(why.contains("3 squids would be worth less than 2"), "{why}");
        assert!(why.ends_with("at least 0.67 bb"), "{why}");

        for (from, held) in [
            (2, [0, 1, 0, 0]),
            (3, [0, 2, 0, 1]),
            (4, [3, 0, 5, 0]),
            (5, [4, 4, 0, 0]),
        ] {
            let least = 1.0 * (from - 1) as f64 / from as f64;
            for pots_left in [None, Some(1), Some(4)] {
                let game = squid(1.0, &held, (from, least), pots_left);
                game.validate(4).unwrap();
                let gains = game.gains(4).unwrap();
                for (w, row) in gains.iter().enumerate() {
                    for (p, gain) in row.iter().enumerate() {
                        let own = gains[p][p];
                        assert!(own > gain - 1e-9, "{game:?}: {p} would rather see {w} win");
                    }
                }
            }
        }
    }

    #[test]
    fn squid_with_two_players_or_one_pot_left() {
        // two players without a squid: the pot decides who pays, as in a stand-up game
        let g = squid(3.0, &[0, 0], (0, 0.0), None).gains(2).unwrap();
        assert_eq!(g, stand_up(3.0, &[true, true]));
        // the last of a fixed number of pots, one of four without a squid
        let g = squid(3.0, &[1, 1, 1, 0], (0, 0.0), Some(1))
            .gains(4)
            .unwrap();
        // it pays 3 bb for each of 4 squids unless it wins now, three times in four
        for (w, want) in [(0, [3.0, 0.0, 0.0, -3.0]), (3, [-3.0, -3.0, -3.0, 9.0])] {
            for p in 0..4 {
                close(g[w][p], want[p]);
            }
        }
    }

    #[test]
    fn a_prize_for_one_seat() {
        let g = SideGame::SeatPrize {
            amount: 6.0,
            seat: 4,
        }
        .gains(6)
        .unwrap();
        close(g[4][4], 5.0);
        close(g[4][0], -1.0);
        assert!(g[5].iter().all(|&x| x == 0.0));
        close(swing(&g, 0b110000, 4), 5.0);
        close(swing(&g, 0b110000, 5), 1.0);
        close(swing(&g, 0b100001, 5), 0.0);
        close(extra_pot(&g, 0b110000), 3.0);
    }

    #[test]
    fn json_and_what_is_refused() {
        let read = |s: &str| serde_json::from_str::<SideGame>(s);
        let g = read(r#"{"kind":"stand_up","amount":3,"standing":[true,true,false]}"#).unwrap();
        assert!(g.validate(3).is_ok());
        assert!(g.validate(4).is_err());
        assert_eq!(
            serde_json::to_string(&squid(2.0, &[0, 0, 1], (0, 0.0), None)).unwrap(),
            r#"{"kind":"squid","amount":2.0,"held":[0,0,1]}"#
        );
        assert!(
            read(r#"{"kind":"stand_up","amount":3,"standing":[true,true],"seated":1}"#).is_err()
        );
        assert!(read(r#"{"kind":"bomb_pot","amount":3}"#).is_err());
        for bad in [
            SideGame::StandUp {
                amount: 0.0,
                standing: vec![true; 3],
            },
            SideGame::StandUp {
                amount: f64::NAN,
                standing: vec![true; 3],
            },
            SideGame::StandUp {
                amount: 1.0,
                standing: vec![true, false, false],
            },
            squid(1.0, &[0, 1, 1], (0, 0.0), None),
            squid(1.0, &[1, 1, 1], (0, 0.0), Some(3)),
            squid(1.0, &[0, 0, 1], (0, 0.0), Some(0)),
            squid(1.0, &[0, 0, 1], (1, 2.0), None),
            squid(1.0, &[0, 0, 1], (4, 0.0), None),
            squid(1.0, &[0, 0, 1], (0, 2.0), None),
            SideGame::SeatPrize {
                amount: 1.0,
                seat: 3,
            },
        ] {
            assert!(bad.validate(3).is_err(), "{bad:?}");
        }
    }
}
