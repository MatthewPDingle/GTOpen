//! `crate::without_locks` for three players.

use std::{collections::HashMap, mem::swap};

use rayon::prelude::*;

use super::{
    solver::{blocks, Models, MwSolver},
    NP,
};
use crate::{
    store::Store,
    without_locks::{Kept, KeepsPlay},
};

/// All that says what three players play.
pub struct Play {
    strat: [Store; NP],
    locks: HashMap<u32, Vec<f32>>,
    lock_labels: HashMap<u32, String>,
    models: Models,
    sym_dirty: bool,
}

impl Play {
    pub(super) fn of(strat: [Store; NP]) -> Play {
        Play {
            strat,
            locks: HashMap::new(),
            lock_labels: HashMap::new(),
            models: Default::default(),
            // the twins of a locked decision hold its lock
            sym_dirty: true,
        }
    }

    /// One to be filled, of a loaded save.
    pub(super) fn blank(solver: &MwSolver) -> Play {
        let tree = &solver.spot.tree;
        Play::of(tree.data_size.map(|len| Store::u16(len, tree.nodes.len())))
    }

    /// Where the shares of a decision are (`pack_play`).
    pub(super) fn at<'a>(&'a self, solver: &MwSolver, node: u32) -> Option<(&'a Store, u64)> {
        let n = solver.node(node);
        Some((&self.strat[n.player as usize], n.data_offset))
    }
}

impl KeepsPlay for MwSolver {
    type Play = Play;

    fn has_locks(&self) -> bool {
        !self.locks.is_empty()
    }

    fn answers_without_locks(&self) -> bool {
        self.iteration > 0 && !self.solved_with_locks
    }

    fn play_bytes(&self) -> u64 {
        let tree = &self.spot.tree;
        let scales = (NP * 4 * tree.nodes.len()) as u64;
        2 * tree.data_size.iter().sum::<u64>() + scales
    }

    fn copy_play(&self) -> Play {
        let spot = &*self.spot;
        Play::of(std::array::from_fn(|p| {
            let decisions = blocks(spot, p).map(|(node, offset, len)| {
                let mut shares = vec![0f32; len];
                self.solved_strategy_into(node, &mut shares);
                (node, offset, shares)
            });
            Store::shares(spot.tree.data_size[p], spot.tree.nodes.len(), decisions)
        }))
    }

    fn swap_play(&mut self, play: &mut Play) {
        swap(&mut self.strat, &mut play.strat);
        swap(&mut self.locks, &mut play.locks);
        swap(&mut self.lock_labels, &mut play.lock_labels);
        swap(&mut self.models, &mut play.models);
        swap(&mut self.sym_dirty, &mut play.sym_dirty);
    }

    fn kept_slot(&mut self) -> &mut Option<Box<Kept<Play>>> {
        &mut self.unlocked
    }

    fn kept(&self) -> Option<&Kept<Play>> {
        self.unlocked.as_deref()
    }
}
