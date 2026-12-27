//! Bounties of a knockout tournament, on top of the payouts.
//!
//! After a hand a player has the ICM prize of their stack, plus
//!
//! - the bounties taken in the hand that are paid in cash: all of a bounty in
//!   a knockout (and the average one in a mystery bounty tournament), half of
//!   it in a progressive one, whose other half goes on the winner's own head;
//! - a share of every bounty still to be won, in proportion to chips.
//!
//! Whoever wins the pot that holds a busted player's last chips takes that
//! player's bounty, and players who split that pot split the bounty. The
//! last player left keeps their own, so every bounty is paid in the end and
//! the shares by chips add up to all of them.

use serde::{Deserialize, Serialize};

/// The bounties still in play, in the same unit as the payouts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bounties {
    /// What every player's bounty was at the start. Prices nothing: forms
    /// count bounties in it. 0 when not given.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub start: f64,
    /// The bounty on each player of the table (or of the hand, after the
    /// flop), in seat order.
    pub seats: Vec<f64>,
    /// All the bounties on everyone else, together.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub elsewhere: f64,
    /// Share of a bounty paid to whoever takes it: 1 in a knockout or mystery
    /// bounty tournament, 0.5 in a progressive one. 0 while a mystery bounty
    /// tournament has not started paying them.
    pub paid: f64,
}

fn is_zero(x: &f64) -> bool {
    *x == 0.0
}

impl Bounties {
    pub fn validate(&self, players: usize) -> Result<(), String> {
        if self.seats.len() != players {
            return Err(format!(
                "bounties: {} given for {players} players",
                self.seats.len()
            ));
        }
        if self
            .seats
            .iter()
            .chain([&self.elsewhere, &self.start])
            .any(|b| !b.is_finite() || *b < 0.0)
        {
            return Err("bounties must be finite and not negative".into());
        }
        if !(0.0..=1.0).contains(&self.paid) {
            return Err("the share of a bounty paid in cash must be between 0 and 1".into());
        }
        if !self.pool().is_finite() {
            return Err("bounties must have a finite total".into());
        }
        Ok(())
    }

    /// Everything still to be won.
    pub fn pool(&self) -> f64 {
        self.seats.iter().sum::<f64>() + self.elsewhere
    }

    /// Each player's bounty money after a hand that leaves them with
    /// `stacks` out of the tournament's `chips`: what they took in cash and
    /// their share of what is left. `takers(q)` is the players who won the
    /// pot holding busted player `q`'s last chips, as a mask of bits.
    pub fn after_hand(
        &self,
        stacks: &[f64],
        chips: f64,
        takers: impl Fn(usize) -> u32,
    ) -> Vec<f64> {
        let mut money = vec![0.0; stacks.len()];
        let mut left = self.pool();
        for (q, &bounty) in self.seats.iter().enumerate() {
            if stacks[q] > 0.0 {
                continue;
            }
            // A busted player can never collect their own bounty.
            let self_bit = 1u32.checked_shl(q as u32).unwrap_or(0);
            let who = takers(q) & !self_bit;
            if who == 0 {
                continue;
            }
            let cash = self.paid * bounty;
            left -= cash;
            for (w, m) in money.iter_mut().enumerate() {
                if who & (1 << w) != 0 {
                    *m += cash / who.count_ones() as f64;
                }
            }
        }
        if chips > 0.0 {
            for (m, stack) in money.iter_mut().zip(stacks) {
                *m += left * stack / chips;
            }
        }
        money
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GTO Wizard's worked example of a progressive knockout ("Bounty models
    /// explained"): 140 of 200 players left with 50.125 bb on average, $16,836
    /// of bounties and $20,000 of prizes still to win, early enough that
    /// prizes go by chips too. A 13 bb jam from UTG with the average bounty
    /// ($100, half paid): the big blind, who covers, needs 32.4% to call in
    /// place of 43.6% without bounties.
    #[test]
    fn the_price_of_a_call_matches_gto_wizards_example() {
        let chips = 140.0 * 50.125;
        let b = Bounties {
            start: 0.0,
            seats: vec![100.0, 100.0],
            elsewhere: 16_836.0 - 200.0,
            paid: 0.5,
        };
        // [the jammer, the big blind], 1.5 bb of blinds and antes from others
        let money = |stacks: [f64; 2], taker: u32| {
            b.after_hand(&stacks, chips, |_| taker)[1] + 20_000.0 * stacks[1] / chips
        };
        let fold = money([14.5, 68.0], 0);
        let win = money([0.0, 83.5], 0b10);
        let lose = money([27.5, 56.0], 0b01);
        let needed = (fold - lose) / (win - lose);
        assert!((needed - 0.324).abs() < 0.002, "{needed}");
        assert!((12.0f64 / 27.5 - 0.436).abs() < 0.001);
    }

    #[test]
    fn every_bounty_is_someones() {
        let b = Bounties {
            start: 0.0,
            seats: vec![30.0, 10.0, 50.0],
            elsewhere: 0.0,
            paid: 0.5,
        };
        // two players bust: the last one has every bounty, their own included
        let m = b.after_hand(&[60.0, 0.0, 0.0], 60.0, |_| 0b001);
        assert!((m[0] - 90.0).abs() < 1e-12 && m[1] == 0.0 && m[2] == 0.0);
        // two players split the pot that busts the third
        let m = b.after_hand(&[30.0, 30.0, 0.0], 60.0, |_| 0b011);
        assert!((m[0] - 45.0).abs() < 1e-12 && (m[1] - 45.0).abs() < 1e-12);
        // nobody busts: shares by chips only
        let m = b.after_hand(&[10.0, 20.0, 30.0], 60.0, |_| 0b001);
        assert_eq!(m, vec![15.0, 30.0, 45.0]);
        assert!(b.validate(2).is_err() && b.validate(3).is_ok());

        // a busted player can never collect their own bounty
        let m = b.after_hand(&[60.0, 0.0, 0.0], 60.0, |q| 1 << q);
        assert!((m[0] - 90.0).abs() < 1e-12 && m[1] == 0.0 && m[2] == 0.0);
        // zero chips must not divide by zero
        assert_eq!(b.after_hand(&[0.0, 0.0, 0.0], 0.0, |_| 0), [0.0; 3]);
        // overflowing pool is rejected
        let huge = Bounties {
            seats: vec![1e308, 1e308],
            ..b
        };
        assert!(huge.validate(2).is_err());
    }
}
