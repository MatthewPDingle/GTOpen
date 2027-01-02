//! The seven-deuce game before the flop: who wins the pot holding 7-2 is
//! paid by the others (`crate::side_game::SideGame::SevenDeuce`).
//!
//! The money depends on the winner's cards, so it is added hand by hand to
//! the chip value of every terminal, which stays exactly that of the game
//! without the prize:
//!
//! - everyone else folded: the winner is paid whenever it holds 7-2;
//! - all in: 7-2 is paid as often as it wins the pot alone. Between two
//!   players that is exact. With more, its chances against each of them are
//!   put together as odds (`1 / (1 + sum of (1 - b) / b)`), which is within
//!   0.02 of the coupled deck for 7-2 against two or three ranges;
//! - a flop with chips behind: see [`FlopPlay`].
//!
//! Who pays loses the same money, by the chance that a player still in the
//! hand holds 7-2 (given the payer's own cards when blockers are on) and
//! wins with it. Nothing here is raked.

use super::{
    equity::{class_index, TieTable, NUM_CLASSES},
    reach::Reach,
    removal, PNode, PreflopSolver, KIND_FOLD_WIN, KIND_POT_SHARE,
};
use crate::side_game::SideGame;

/// How a pot with a prize in it is decided.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Decided {
    /// Everyone else folded.
    Folds,
    /// The cards decide: all in.
    Cards,
    /// A flop with chips behind.
    Flop,
}

/// One terminal where a player can win the prize.
pub(crate) struct Stake {
    /// Read by the GPU engine.
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    pub node: u32,
    pub decided: Decided,
    pub live: u32,
    /// Seats that pay when somebody else wins it (the winner is one of them).
    pub payers: u32,
    /// What the winner gets from all of them.
    pub gain: f32,
    pub flop: FlopPlay,
}

/// The prize of a seven-deuce game at every terminal.
pub(crate) struct SevenDeuce {
    /// What one player pays.
    pub amount: f32,
    /// The hand classes that win it, 7-2 offsuit first.
    pub classes: Vec<usize>,
    pub stakes: Vec<Stake>,
    /// Node -> stake, or `NONE`.
    index: Vec<u32>,
    /// `[k * 169 + j]`: how often `classes[k]` beats class `j` outright at a
    /// showdown (a split pot pays nobody).
    pub beats: Vec<f32>,
}

const NONE: u32 = u32::MAX;

impl SevenDeuce {
    /// `None` when the game has another side game, or none.
    pub(super) fn build(s: &PreflopSolver) -> Option<Self> {
        let Some(SideGame::SevenDeuce {
            amount,
            suited,
            everyone,
        }) = s.cfg.side_game
        else {
            return None;
        };
        let mut classes = vec![class_index(5, 0, false)];
        if suited {
            classes.push(class_index(5, 0, true));
        }
        let ties = &TieTable::standard().t;
        let beats = classes
            .iter()
            .flat_map(|&k| {
                (0..NUM_CLASSES).map(move |j| {
                    (s.balanced_raw_equity(k, j) - 0.5 * ties[k * NUM_CLASSES + j]).max(0.0)
                })
            })
            .collect();
        let mut index = vec![NONE; s.nodes.len()];
        let mut stakes = Vec::new();
        for (node, nd) in s.nodes.iter().enumerate() {
            let (decided, live) = match nd.kind {
                KIND_FOLD_WIN => (Decided::Folds, 1u32 << nd.winner),
                KIND_POT_SHARE if s.can_still_bet(nd) => (Decided::Flop, nd.live),
                KIND_POT_SHARE => (Decided::Cards, nd.live),
                _ => continue,
            };
            // `live` have not folded, and pay each other under either rule
            let payers = if everyone { (1u32 << s.n) - 1 } else { live };
            let others = payers.count_ones() - 1;
            if others == 0 {
                continue;
            }
            index[node] = stakes.len() as u32;
            let gain = amount * others as f64;
            stakes.push(Stake {
                node: node as u32,
                decided,
                live,
                payers,
                gain: gain as f32,
                flop: if decided == Decided::Flop {
                    FlopPlay::new(gain, others, nd.pot, s.behind(nd), live.count_ones())
                } else {
                    FlopPlay::default()
                },
            });
        }
        Some(Self {
            amount: amount as f32,
            classes,
            stakes,
            index,
            beats,
        })
    }

    fn at(&self, node: usize) -> Option<&Stake> {
        self.stakes.get(self.index[node] as usize)
    }
}

/// What the prize does to a flop with chips behind.
///
/// With money to win, 7-2 bluffs its way to far more pots than its cards
/// deserve, and pays for that with chips. How far it gets depends on the spot:
/// the player whose range is the strong one bluffs well, the one who called
/// does not. The learned flop values already say that about 7-2 in the game
/// without the prize, as their correction to its share of the pot, and the
/// prize follows it closely. The numbers here are fitted on solved flops with
/// the prize in them (docs/technical_reference.md, "Side games", has the fit
/// and its errors):
///
/// - `worth`: the share of the prize that 7-2 gains by it, all in all: what
///   it takes in, less the chips the extra bluffs cost;
/// - `wins`: how often it wins the prize, which is what the players who
///   folded pay;
/// - the player it meets pays the rest, and that falls on the hands that
///   fold: a strong hand takes the bluffs' chips.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct FlopPlay {
    /// How much more of the prize 7-2 gains than its chance at a showdown.
    pub lift: f32,
    /// And how much more again for each share of the pot that the learned
    /// flop values add to it.
    pub learned: f32,
    /// Of the rest of the way to certainty, how much more often it wins the
    /// prize than `worth` says.
    pub extra: f32,
    /// How much less the other player pays for each share of the pot its
    /// hand is worth over its range.
    pub slope: f32,
}

impl FlopPlay {
    /// The numbers for a prize of `gain` bb from `payers` others in a pot of
    /// `pot` bb that `players` see with `behind` bb to play for.
    fn new(gain: f64, payers: u32, pot: f64, behind: f64, players: u32) -> Self {
        // with next to nothing behind there is nothing to bluff with
        let room = (behind / pot).min(1.0);
        let big = (gain / pot).clamp(0.2, 10.0).ln();
        let met = players - 1;
        Self {
            lift: (room * (0.14 + 0.03 * big) / met as f64) as f32,
            learned: (room * 1.6) as f32,
            extra: (room * 0.09) as f32,
            // the bluffs are for everybody's money, the player pays its own
            slope: (room * if payers > met { 2.0 } else { 1.0 }) as f32,
        }
    }

    /// How often 7-2 wins the prize, and what it gains by it as a share of
    /// the prize, given its chance `best` at a showdown and the learned
    /// correction to its share of the pot.
    fn chances(&self, best: f64, corr: f64) -> (f64, f64) {
        let worth = (best + self.lift as f64 + self.learned as f64 * corr).clamp(0.0, 1.0);
        (worth + (1.0 - worth) * self.extra as f64, worth)
    }
}

/// `best`, a chance to win against several players, from the odds against
/// winning against each of them.
fn from_odds(against: f64) -> f64 {
    1.0 / (1.0 + against)
}
fn odds(chance: f64) -> f64 {
    if chance > 0.0 {
        (1.0 - chance) / chance
    } else {
        f64::INFINITY
    }
}

impl PreflopSolver {
    /// Whether play goes on after the flop at a pot-share terminal: two
    /// live players still have chips. (With side pots somebody is all in and
    /// the hand is priced as a showdown.)
    fn can_still_bet(&self, nd: &PNode) -> bool {
        nd.side_pots.is_empty() && self.behind(nd) > 1e-9
    }

    /// What two or more live players can still bet at `nd`: the second
    /// largest stack behind.
    fn behind(&self, nd: &PNode) -> f64 {
        let mut left: Vec<f64> = (0..self.n)
            .filter(|&q| nd.live & (1 << q) != 0)
            .map(|q| self.cfg.left(q, nd.invested[q]))
            .collect();
        left.sort_by(|a, b| b.total_cmp(a));
        left.get(1).copied().unwrap_or(0.0)
    }

    /// The learned correction to class `h`'s share of the pot for seat `q`
    /// at a flop (0 where the learned values do not reach).
    fn learned_share(&self, node: usize, q: usize, h: usize) -> f64 {
        self.leaf_correction(node, q)
            .or_else(|| self.leaf3_correction(node, q))
            .map_or(0.0, |corr| corr[h] as f64)
    }

    /// What each hand of seat `p` pays for a seven-deuce prize when it gives
    /// up the pot of terminal `node` and each of the others takes it alike
    /// often, with 7-2 or without.
    pub(super) fn seven_deuce_given_up(
        &self,
        node: usize,
        p: usize,
        reaches: &[Vec<f32>],
    ) -> [f32; NUM_CLASSES] {
        let mut paid = [0f32; NUM_CLASSES];
        let Some(game) = &self.seven_deuce else {
            return paid;
        };
        let weights = self.cfg.card_removal.then(removal::weights);
        let live = self.nodes[node].live & !(1 << p);
        for q in (0..self.n).filter(|&q| live & (1 << q) != 0) {
            // what is left of q's range once p holds its cards
            let mut mass = [0f64; NUM_CLASSES];
            if weights.is_some() {
                removal::conditioned_mass(&reaches[q], &mut mass);
            } else {
                mass.fill(reaches[q].iter().map(|&x| x as f64).sum());
            }
            for (h, paid) in paid.iter_mut().enumerate().filter(|(h, _)| mass[*h] > 0.0) {
                let holds = |&c: &usize| {
                    let weight = weights.map_or(1.0, |w| w[c * NUM_CLASSES + h] as f64);
                    reaches[q][c] as f64 * weight / mass[h]
                };
                let often = game.classes.iter().map(holds).sum::<f64>() / live.count_ones() as f64;
                *paid += (game.amount as f64 * often) as f32;
            }
        }
        paid
    }

    /// Adds the prize of a seven-deuce game to the chip values `out` of
    /// terminal `node` for traverser `p`. `prob` is the others' reach mass
    /// per class of `p`, as in `out`.
    pub(super) fn add_seven_deuce(
        &self,
        game: &SevenDeuce,
        node: usize,
        p: usize,
        reaches: &[impl Reach],
        prob: &[f64; NUM_CLASSES],
        out: &mut [f32],
    ) {
        let Some(stake) = game.at(node) else { return };
        let reaches: Vec<&[f32]> = reaches.iter().map(Reach::weights).collect();
        let nd = &self.nodes[node];
        let weights = self.cfg.card_removal.then(removal::weights);
        let weight = |k: usize, j: usize| weights.map_or(1.0, |w| w[k * NUM_CLASSES + j] as f64);
        let live = |q: usize| stake.live & (1 << q) != 0;
        // odds against `k` (an index into `classes`) at a showdown with seat r's range
        let against = |k: usize, r: usize| -> f64 {
            let (mut won, mut all) = (0f64, 0f64);
            for (j, &x) in reaches[r].iter().enumerate().filter(|(_, &x)| x > 0.0) {
                let d = x as f64 * weight(game.classes[k], j);
                all += d;
                won += d * game.beats[k * NUM_CLASSES + j] as f64;
            }
            if all > 0.0 {
                odds(won / all)
            } else {
                f64::INFINITY
            }
        };
        // the share of the pot each hand of p is worth in chips, over that of
        // its range: the range as a whole then pays what 7-2 gains
        let mut edge = [0f64; NUM_CLASSES];
        if stake.decided == Decided::Flop && live(p) {
            let (mut mean, mut all) = (0f64, 0f64);
            for h in (0..NUM_CLASSES).filter(|&h| prob[h] > 0.0) {
                edge[h] = (out[h] as f64 / prob[h] + nd.invested[p]) / nd.pot;
                mean += reaches[p][h] as f64 * edge[h];
                all += reaches[p][h] as f64;
            }
            let mean = if all > 0.0 {
                mean / all
            } else {
                1.0 / stake.live.count_ones() as f64
            };
            edge.iter_mut().for_each(|x| *x -= mean);
        }
        let mut value = [0f64; NUM_CLASSES];
        for q in (0..self.n).filter(|&q| live(q)) {
            if q == p {
                for (k, &h) in game.classes.iter().enumerate() {
                    let best = || {
                        from_odds(
                            (0..self.n)
                                .filter(|&r| r != p && live(r))
                                .map(|r| against(k, r))
                                .sum(),
                        )
                    };
                    value[h] += stake.gain as f64
                        * match stake.decided {
                            Decided::Folds => 1.0,
                            Decided::Cards => best(),
                            Decided::Flop => {
                                stake.flop.chances(best(), self.learned_share(node, p, h)).1
                            }
                        };
                }
                continue;
            }
            if stake.payers & (1 << p) == 0 {
                continue;
            }
            // what is left of q's range once p holds its cards
            let mut mass = [0f64; NUM_CLASSES];
            if weights.is_some() {
                removal::conditioned_mass(reaches[q], &mut mass);
            } else {
                mass.fill(reaches[q].iter().map(|&x| x as f64).sum());
            }
            for (k, &c) in game.classes.iter().enumerate() {
                let holds = reaches[q][c] as f64;
                if holds <= 0.0 {
                    continue;
                }
                let mut pay = |h: usize, chance: f64| {
                    if mass[h] > 0.0 {
                        value[h] -= game.amount as f64 * holds * weight(c, h) / mass[h] * chance;
                    }
                };
                if stake.decided == Decided::Folds {
                    (0..NUM_CLASSES).for_each(|h| pay(h, 1.0));
                    continue;
                }
                // the odds against 7-2 from everyone but p
                let rest: f64 = (0..self.n)
                    .filter(|&r| r != p && r != q && live(r))
                    .map(|r| against(k, r))
                    .sum();
                if !live(p) {
                    let best = from_odds(rest);
                    let wins = match stake.decided {
                        Decided::Flop => stake.flop.chances(best, self.learned_share(node, q, c)).0,
                        _ => best,
                    };
                    (0..NUM_CLASSES).for_each(|h| pay(h, wins));
                } else if stake.decided == Decided::Cards {
                    for h in 0..NUM_CLASSES {
                        pay(
                            h,
                            from_odds(rest + odds(game.beats[k * NUM_CLASSES + h] as f64)),
                        );
                    }
                } else {
                    let (wins, worth) = stake.flop.chances(
                        from_odds(rest + against(k, p)),
                        self.learned_share(node, q, c),
                    );
                    let met = stake.live.count_ones() as f64 - 1.0;
                    let others = stake.payers.count_ones() as f64 - 1.0;
                    // the players it meets pay what the others do not
                    let share = (others * worth - (others - met) * wins) / met;
                    (0..NUM_CLASSES)
                        .for_each(|h| pay(h, share - stake.flop.slope as f64 * edge[h]));
                }
            }
        }
        for h in 0..NUM_CLASSES {
            out[h] = (out[h] as f64 + prob[h] * value[h]) as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flop_lets_seven_deuce_win_more_than_its_cards_do() {
        // nothing behind: the cards decide, as in an all-in
        let all_in = FlopPlay::new(25.0, 5, 40.0, 1e-9, 2);
        let (wins, worth) = all_in.chances(0.3, 0.1);
        assert!((worth - 0.3).abs() < 1e-6 && (wins - 0.3).abs() < 1e-6);
        let flop = FlopPlay::new(25.0, 5, 5.5, 97.5, 2);
        let (wins, worth) = flop.chances(0.3, 0.0);
        assert!(worth > 0.4 && worth < 0.55 && wins > worth && wins < 0.6);
        // it follows what the learned values say about 7-2, and stays a chance
        assert!(flop.chances(0.3, 0.1).1 > worth + 0.1);
        assert!(flop.chances(0.3, -0.1).1 < worth - 0.1);
        assert_eq!(flop.chances(0.3, 1.0), (1.0, 1.0));
        let (wins, worth) = flop.chances(0.3, -1.0);
        assert!(worth == 0.0 && (0.0..0.2).contains(&wins));
        // more to win, more bluffs; more players to get past, fewer
        let worth = |gain, players| {
            let play = FlopPlay::new(gain, 5, 5.5, 97.5, players);
            play.chances(0.3, 0.0).1
        };
        assert!(worth(50.0, 2) > worth(25.0, 2) && worth(25.0, 3) < worth(25.0, 2));
    }
}
