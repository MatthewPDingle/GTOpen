//! What a two- or three-player branch inherits from the open solve.
use std::collections::HashMap;

use crate::{
    cards::*,
    game::HandInfo,
    query::{HistoryStep, PathStep, PlayerView},
    tree::{Action, BetSize},
};

/// The original comparison leaves out hands this rare relative to the most
/// frequent one. Keep even those for a player with a manual lock below.
const ARRIVES: f32 = 1e-5;
pub(crate) const NOBODY: &str = "Nobody acts here. Pick a decision in the line above.";
pub(crate) const MOVED: &str =
    "A lock changed after this was solved. Solve again first: players can \
                     get here with other hands now.";
const NO_BET: &str = "There is no bet or raise to make here: the stacks are in, or the raises for \
                      this street are used up.";
const MULTIPLE: &str = "A size like 3x raises a bet, and nobody has bet here yet. Give percent of \
                        the pot instead, like 75.";
const LOCKED: &str =
    "This decision is locked. Keep exactly its actions or unlock it and solve again.";

/// Reach and hand order in the solve from which the branch was read.
pub(crate) struct Ranges<const N: usize> {
    pub hands: [Vec<HandInfo>; N],
    scale: [f32; N],
    original: [HashMap<usize, (usize, f32)>; N],
    history: Vec<HistoryStep>,
}

fn combo(h: &HandInfo, perm: &[u8; 4]) -> usize {
    combo_index(permute_card(h.c1, perm), permute_card(h.c2, perm))
}

impl<const N: usize> Ranges<N> {
    pub fn new(
        source: &[Vec<HandInfo>; N],
        reach: &[Vec<f32>; N],
        perm: &[u8; 4],
        board: &[Card],
        mut history: Vec<HistoryStep>,
    ) -> Result<Self, String> {
        history.pop(); // the new tree supplies the decision itself
        let dead = board.iter().fold(0u64, |m, &c| m | card_mask(c));
        let mut hands: [Vec<HandInfo>; N] = std::array::from_fn(|_| Vec::new());
        let mut scale = [0f32; N];
        let original: [HashMap<_, _>; N] = std::array::from_fn(|p| {
            source[p]
                .iter()
                .enumerate()
                .map(|(i, h)| (combo_index(h.c1, h.c2), (i, h.weight)))
                .collect()
        });
        for p in 0..N {
            let most = reach[p].iter().copied().fold(0f32, f32::max);
            if !(most > 0.0 && most.is_finite()) {
                return Err("No hands get to this decision in the solve.".into());
            }
            scale[p] = most;
            for h in &source[p] {
                let weight = reach[p][original[p][&combo(h, perm)].0] / most;
                if weight > 0.0 && h.mask & dead == 0 {
                    hands[p].push(HandInfo {
                        weight,
                        ..h.clone()
                    });
                }
            }
        }
        Ok(Self {
            hands,
            scale,
            original,
            history,
        })
    }

    pub fn restore(&self, players: &mut [PlayerView], history: &mut Vec<HistoryStep>) {
        for (p, player) in players.iter_mut().enumerate() {
            // valid is the compatible mass of ALL the other players,
            // including the cards of any player who has folded.
            let others: f32 = (0..N).filter(|&q| q != p).map(|q| self.scale[q]).product();
            for h in &mut player.hands {
                h.reach *= self.scale[p];
                h.valid *= others;
                h.weight = self.original[p][&combo_index(h.c1, h.c2)].1;
            }
        }
        history.splice(0..0, self.history.iter().cloned());
    }
}

pub(crate) struct Manual<'a> {
    pub path: Option<Vec<PathStep>>,
    pub player: usize,
    pub sigma: &'a [f32],
    pub label: &'a str,
}

struct Lock {
    path: Vec<PathStep>,
    sigma: Vec<f32>,
    label: String,
}

pub(crate) struct Locks {
    actions: Vec<Action>,
    lines: Vec<Lock>,
    /// A new symmetry of just the arriving ranges must not turn a lock
    /// into one on two lines that were distinct in the parent.
    symmetries: Vec<[u8; 4]>,
}

impl Locks {
    /// Read the per-hand distributions themselves. Re-running a Range or
    /// Freeze edit on new reaches would give different hands the lock.
    pub fn read<'a, const N: usize>(
        path: &[PathStep],
        actions: &[Action],
        mut ranges: Ranges<N>,
        perms: &[[u8; 4]],
        canonical: impl Fn(&[PathStep]) -> (Vec<PathStep>, [u8; 4]),
        manual: impl Iterator<Item = Manual<'a>>,
    ) -> Result<(Self, Ranges<N>), String> {
        // The API also accepts "th" and "TH". A stored lock always
        // spells it "Th", even when suit reduction was switched off.
        let mut path = path.to_vec();
        let mut cards = Vec::new();
        for step in &mut path {
            if let PathStep::Card { card } = step {
                let c = card_from_str(card)?;
                *card = card_to_string(c);
                cards.push(c);
            }
        }
        let (prefix, _) = canonical(&path);
        let mut locked = [false; N];
        let mut here = Vec::new();
        for lock in manual {
            let full = lock.path.ok_or("A locked decision could not be located.")?;
            if full.starts_with(&prefix) {
                locked[lock.player] = true;
                here.push((full, lock.player, lock.sigma, lock.label));
            } // earlier locks are already in reach, other lines do not affect it
        }
        for (hands, keep_all) in ranges.hands.iter_mut().zip(locked) {
            if !keep_all {
                hands.retain(|h| h.weight > ARRIVES);
            }
        }
        let mut lines = Vec::new();
        let symmetries = perms
            .iter()
            .copied()
            .filter(|pm| cards.iter().all(|&c| permute_card(c, pm) == c))
            .collect();
        for (full, p, source, label) in here {
            let tail = &full[prefix.len()..];
            // A parent lock is stored only on its suit representative. Find
            // every continuation it covers on the board being browsed. A
            // branch can have fewer suit twins than the parent.
            let mut seen = Vec::new();
            let before = lines.len();
            for pm in perms {
                let mut actual = path.clone();
                for step in tail {
                    actual.push(match step {
                        PathStep::Card { card } => PathStep::Card {
                            card: card_to_string(permute_card(card_from_str(card)?, pm)),
                        },
                        a => a.clone(),
                    });
                }
                if seen.contains(&actual) {
                    continue;
                }
                let (canon, to_old) = canonical(&actual);
                if canon == full {
                    let old = &ranges.original[p];
                    let indices = ranges.hands[p]
                        .iter()
                        .map(|h| old[&combo(h, &to_old)].0)
                        .collect::<Vec<_>>();
                    let sigma = source
                        .chunks_exact(old.len())
                        .flat_map(|row| indices.iter().map(|&i| row[i]))
                        .collect();
                    lines.push(Lock {
                        path: actual[path.len()..].to_vec(),
                        sigma,
                        label: label.into(),
                    });
                }
                seen.push(actual);
            }
            if lines.len() == before {
                return Err("A locked decision has no matching line.".into());
            }
        }
        Ok((
            Self {
                actions: actions.to_vec(),
                lines,
                symmetries,
            },
            ranges,
        ))
    }

    pub fn use_iso(&self, perms: &[[u8; 4]]) -> bool {
        self.lines.is_empty() || perms.iter().all(|pm| self.symmetries.contains(pm))
    }

    pub fn bytes(&self) -> u64 {
        self.lines
            .iter()
            .map(|l| (l.sigma.len() * 4 + l.label.len()) as u64)
            .sum()
    }

    pub fn takes(
        &self,
        sizes: &[BetSize],
        pot: f64,
        actions: impl Fn(&[BetSize]) -> Vec<Action>,
    ) -> Result<(), String> {
        let bets = |size| actions(&[size]).iter().any(Action::is_aggressive);
        if !bets(BetSize::AllIn) {
            return Err(NO_BET.into());
        }
        if !sizes.iter().all(|&s| bets(s)) {
            return Err(MULTIPLE.into());
        }
        let menu = actions(sizes);
        for lock in &self.lines {
            if let Some(PathStep::Action { index }) = lock.path.first() {
                let action = self.actions[*index];
                if !menu.contains(&action) {
                    return Err(format!(
                        "A lock follows {}, missing from this menu. Use + to keep that size \
                         in each menu, or remove the lock and solve again.",
                        action.label(pot, false)
                    ));
                }
            } else if menu != self.actions {
                return Err(LOCKED.into());
            }
        }
        Ok(())
    }

    /// Only the first menu can differ. Match it by actual action (including
    /// amount), never by slot. All later actions and cards are unchanged.
    pub fn apply(&self, menu: &[Action], mut put: impl FnMut(&[PathStep], Vec<f32>, String)) {
        for lock in &self.lines {
            let mut path = lock.path.clone();
            if let Some(PathStep::Action { index }) = path.first_mut() {
                *index = menu
                    .iter()
                    .position(|a| a == &self.actions[*index])
                    .expect("checked by takes");
            }
            put(&path, lock.sigma.clone(), lock.label.clone());
        }
    }
}
