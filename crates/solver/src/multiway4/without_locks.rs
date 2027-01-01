//! `crate::without_locks` for four players.

use std::{collections::HashMap, mem::swap};

use rayon::prelude::*;

use super::Mw4Solver;
use crate::{
    store::Store,
    without_locks::{Kept, KeepsPlay},
};

/// All that says what four players play.
pub struct Play {
    pub(super) strat: Store,
    locks: HashMap<u32, Vec<f32>>,
    dirty: bool,
}

impl Play {
    /// A lock fills in every suit twin (`set_use_isomorphism`), so the
    /// averages a solve with locks starts from are whole.
    pub(super) fn of(strat: Store) -> Play {
        Play {
            strat,
            locks: HashMap::new(),
            dirty: false,
        }
    }
}

impl KeepsPlay for Mw4Solver {
    type Play = Play;

    fn has_locks(&self) -> bool {
        !self.locks.is_empty()
    }

    fn answers_without_locks(&self) -> bool {
        self.iteration > 0 && !self.solved_with_locks
    }

    fn play_bytes(&self) -> u64 {
        2 * self.spot.tree.entries + 4 * self.spot.tree.blocks as u64
    }

    fn copy_play(&self) -> Play {
        let tree = &self.spot.tree;
        let decisions = self.decisions().map(|(idx, board, id, offset)| {
            (id, offset, self.solved(idx, board))
        });
        Play::of(Store::shares(tree.entries, tree.blocks as usize, decisions))
    }

    fn swap_play(&mut self, play: &mut Play) {
        swap(&mut self.strat, &mut play.strat);
        swap(&mut self.locks, &mut play.locks);
        swap(&mut self.dirty, &mut play.dirty);
    }

    fn kept_slot(&mut self) -> &mut Option<Box<Kept<Play>>> {
        &mut self.unlocked
    }

    fn kept(&self) -> Option<&Kept<Play>> {
        self.unlocked.as_deref()
    }
}
