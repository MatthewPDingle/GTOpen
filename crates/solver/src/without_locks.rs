//! The play without locks, kept beside a solve that has some.
//!
//! A solve that starts after a lock goes on from the last answer and writes
//! over it. So where that answer is one without any lock (player models and
//! least-exploitable fits count as locks), its play is put aside first, for
//! Browse to show how the other players adjust. It stays what it is however
//! many locks follow. A copy takes 16 bits for each share, a quarter of a solve
//! in full numbers, in main memory and never on the card.

use std::{
    collections::HashMap,
    io::{Read, Write},
    sync::Arc,
};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    cfr::{blocks, Algorithm, Solver},
    fit::FitConstraint,
    game::HandInfo,
    pack::{self, Holds, PackedSolve, Step},
    query::PlayerModel,
    rnr::FreeArenas,
    store::Store,
};

/// A play that was put aside.
pub struct Kept<P> {
    pub(crate) play: P,
    /// How accurate it was measured to be (% of the pot), if it was.
    pub pct: Option<f64>,
}

/// An engine whose play without locks can be kept.
pub trait KeepsPlay: Sized {
    /// All that says what is played: the averages, and the locks over them.
    type Play;

    /// Whether the next round plays any lock.
    fn has_locks(&self) -> bool;
    /// Whether the averages answer the game without locks: the last round
    /// played none (one set since then changes nothing in them yet).
    fn answers_without_locks(&self) -> bool;
    /// What a copy of the play takes.
    fn play_bytes(&self) -> u64;
    /// The averages, with no lock over them.
    fn copy_play(&self) -> Self::Play;
    /// Put `play` in the place of the solve's own, which comes back in it.
    fn swap_play(&mut self, play: &mut Self::Play);
    fn kept_slot(&mut self) -> &mut Option<Box<Kept<Self::Play>>>;
    fn kept(&self) -> Option<&Kept<Self::Play>>;

    /// What the kept play takes, if there is one.
    fn kept_bytes(&self) -> u64 {
        self.kept().map_or(0, |_| self.play_bytes())
    }

    /// A solve is about to start: keep the play it writes over if that is one
    /// without locks and the solve has some. `pct` is its accuracy; `room` says
    /// whether there is memory for so many bytes, and false comes back where
    /// there is none. A solve without locks needs no other play beside it.
    fn keep_play(&mut self, pct: Option<f64>, room: impl FnOnce(u64) -> bool) -> bool {
        if !self.has_locks() {
            *self.kept_slot() = None;
        } else if self.answers_without_locks() {
            // (the old copy goes before there is a new one)
            *self.kept_slot() = None;
            if !room(self.play_bytes()) {
                return false;
            }
            let play = self.copy_play();
            *self.kept_slot() = Some(Box::new(Kept { play, pct }));
        }
        true
    }

    /// What `read` finds in the solver while the kept play stands in for its
    /// own. None when there is none.
    fn without_locks<R>(&mut self, read: impl FnOnce(&mut Self) -> R) -> Option<R> {
        /// Puts everything back, also when `read` panics.
        struct Back<'a, S: KeepsPlay>(&'a mut S, Option<Box<Kept<S::Play>>>);
        impl<S: KeepsPlay> Drop for Back<'_, S> {
            fn drop(&mut self) {
                if let Some(mut kept) = self.1.take() {
                    self.0.swap_play(&mut kept.play);
                    *self.0.kept_slot() = Some(kept);
                }
            }
        }
        let mut kept = self.kept_slot().take()?;
        self.swap_play(&mut kept.play);
        let back = Back(self, Some(kept));
        Some(read(back.0))
    }
}

/// What the header of a save with locks says of the play without them.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedPlay {
    /// It is what the averages hold: no round was played since the locks.
    Averages,
    /// It was kept, and is the last thing in the file.
    Kept { pct: Option<f64> },
}

impl SavedPlay {
    pub(crate) fn of(s: &impl KeepsPlay) -> Option<SavedPlay> {
        if !s.has_locks() {
            None
        } else if s.answers_without_locks() {
            Some(SavedPlay::Averages)
        } else {
            s.kept().map(|kept| SavedPlay::Kept { pct: kept.pct })
        }
    }

    pub fn is_kept(self) -> bool {
        matches!(self, SavedPlay::Kept { .. })
    }
}

/// A kept play on the tree of `solve`, as `pack` takes it: nothing but shares.
/// `at` says where those of a decision are, None where there is no choice.
struct PackedPlay<'a, S, F> {
    solve: &'a S,
    at: F,
}

/// It has no rounds of its own: one stands for them.
const ROUNDS: u32 = 1;

/// Pack a kept play behind the solve it belongs to.
pub(crate) fn pack_play<'a, S: PackedSolve>(
    solve: &'a S,
    at: impl Fn(u32) -> Option<(&'a Store, u64)> + Sync,
    w: &mut impl Write,
) -> Result<(), String> {
    pack::write(&PackedPlay { solve, at }, Algorithm::Dcfr, ROUNDS, false, w)
}

/// Fill a new kept play with what `pack_play` wrote.
pub(crate) fn unpack_play<'a, S: PackedSolve>(
    solve: &'a S,
    at: impl Fn(u32) -> Option<(&'a Store, u64)> + Sync,
    r: &mut impl Read,
) -> Result<(), String> {
    let holds = Holds {
        traces: false,
        sizes: true,
    };
    pack::read(&PackedPlay { solve, at }, Algorithm::Dcfr, ROUNDS, holds, r)
}

impl<'a, S: PackedSolve, F: Fn(u32) -> Option<(&'a Store, u64)> + Sync> PackedSolve
    for PackedPlay<'a, S, F>
{
    fn hands(&self) -> &[Vec<HandInfo>] {
        self.solve.hands()
    }

    fn weights(&self) -> &[Vec<f32>] {
        self.solve.weights()
    }

    fn step(&self, node: u32) -> Step {
        self.solve.step(node)
    }

    fn after(&self, node: u32, a: usize) -> u32 {
        self.solve.after(node, a)
    }

    fn deals(&self, node: u32, dealt: &[u8]) -> Vec<(u8, u32)> {
        self.solve.deals(node, dealt)
    }

    fn to_come(&self) -> usize {
        self.solve.to_come()
    }

    fn read(&self, node: u32, shares: &mut [f32], _regrets: &mut [f32]) {
        match (self.at)(node) {
            // SAFETY: nothing writes a kept play while it is saved
            Some((store, offset)) => unsafe {
                store.read_f32(node, offset, shares.len(), shares);
            },
            None => shares.fill(1.0),
        }
    }

    fn write(&self, node: u32, sums: &[f32], _regrets: &[f32]) {
        let (Some((store, offset)), Step::Decision { actions, .. }) =
            ((self.at)(node), self.solve.step(node))
        else {
            return;
        };
        let hands = sums.len() / actions;
        let mut shares = sums.to_vec();
        for hand in 0..hands {
            let of = (hand..sums.len()).step_by(hands);
            let all: f32 = of.clone().map(|i| sums[i]).sum();
            for i in of {
                shares[i] = match all > 0.0 {
                    true => sums[i] / all,
                    false => 1.0 / actions as f32,
                };
            }
        }
        // SAFETY: every node is written once, and nodes share no entry
        unsafe { store.write_f32(node, offset, shares.len(), &shares) };
    }

    fn lock(&self, _node: u32) -> Option<&[f32]> {
        None
    }
}

/// All that says what two players play (`KeepsPlay::Play`).
pub struct Play {
    pub(crate) strat: [Store; 2],
    locks: HashMap<u32, Vec<f32>>,
    lock_labels: HashMap<u32, String>,
    model: Option<Arc<PlayerModel>>,
    fits: HashMap<u32, FitConstraint>,
    trust: Option<f32>,
    free_arenas: Option<Box<FreeArenas>>,
    sym_dirty: bool,
}

impl Play {
    pub(crate) fn of(strat: [Store; 2]) -> Play {
        Play {
            strat,
            locks: HashMap::new(),
            lock_labels: HashMap::new(),
            model: None,
            fits: HashMap::new(),
            trust: None,
            free_arenas: None,
            // the twins of a locked decision hold its lock (`copy_branch`)
            sym_dirty: true,
        }
    }

    /// One to be filled, of a loaded save.
    pub(crate) fn blank(solver: &Solver) -> Play {
        let tree = &solver.spot.tree;
        Play::of(tree.data_size.map(|len| Store::u16(len, tree.nodes.len())))
    }

    /// Where the shares of a decision are (`pack_play`).
    pub(crate) fn at<'a>(&'a self, solver: &Solver, node: u32) -> Option<(&'a Store, u64)> {
        let n = &solver.spot.tree.nodes[node as usize];
        n.has_data()
            .then(|| (&self.strat[n.player as usize], n.data_offset))
    }
}

impl KeepsPlay for Solver {
    type Play = Play;

    fn has_locks(&self) -> bool {
        !self.locks.is_empty() || self.has_fits()
    }

    fn answers_without_locks(&self) -> bool {
        self.iteration > 0 && !self.carried && !self.solved_with_locks
    }

    fn play_bytes(&self) -> u64 {
        let tree = &self.spot.tree;
        let scales = 2 * 4 * tree.nodes.len() as u64;
        2 * tree.data_size.iter().sum::<u64>() + scales
    }

    fn copy_play(&self) -> Play {
        let spot = &*self.spot;
        Play::of(std::array::from_fn(|p| {
            let (len, nodes) = (spot.tree.data_size[p], &spot.tree.nodes);
            let decisions = blocks(spot, p).map(|(node, offset, len)| {
                let mut shares = vec![0f32; len];
                self.solved_strategy_into(&nodes[node as usize], &mut shares);
                (node, offset, shares)
            });
            Store::shares(len, nodes.len(), decisions)
        }))
    }

    fn swap_play(&mut self, play: &mut Play) {
        use std::mem::swap;
        swap(&mut self.strat, &mut play.strat);
        swap(&mut self.locks, &mut play.locks);
        swap(&mut self.lock_labels, &mut play.lock_labels);
        swap(&mut self.model, &mut play.model);
        swap(&mut self.fits, &mut play.fits);
        swap(&mut self.trust, &mut play.trust);
        swap(&mut self.free_arenas, &mut play.free_arenas);
        swap(&mut self.sym_dirty, &mut play.sym_dirty);
    }

    fn kept_slot(&mut self) -> &mut Option<Box<Kept<Play>>> {
        &mut self.unlocked
    }

    fn kept(&self) -> Option<&Kept<Play>> {
        self.unlocked.as_deref()
    }
}
