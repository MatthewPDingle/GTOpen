//! Node locking, suit-isomorphism canonicalization, quick least-EV-loss fit,
//! line freezing, and undo/redo edit history for three-player postflop solves.
//!
//! Mirrors the heads-up locking surface (`crate::query::LockMode`,
//! `crate::lock_history`) so the Browse page and HTTP clients drive both
//! two-player and three-player locks with the same semantics and data shapes.

use std::collections::{HashMap, HashSet};

use super::{
    eval::compatible_mass,
    game::NO_HAND,
    query::{action_views, ev_budget, walk},
    solver::{Dealt, MwSolver},
    tree::{KIND_ACTION, KIND_CHANCE},
};
use crate::{
    cards::{
        card_from_str, card_mask, card_to_string, combo_index, parse_cards, permute_card, Card,
    },
    fit::{fit_least_loss, QUICK_TAU_POT},
    lock_history::{
        value_bytes, LockEdit, LockHistoryView, LockValue, LockView, LocksView, MAX_BYTES,
    },
    query::{normalize_freqs, rake_to_target, LockMode, PathStep},
    tree::SENTINEL,
};

impl MwSolver {
    /// Map every card step to its suit-isomorphism orbit representative, so
    /// operations land on the branch CFR actually traverses.
    pub fn canonical_path(&self, path: &[PathStep]) -> Vec<PathStep> {
        self.canonical_path_with_perm(path).0
    }

    /// Canonicalize card steps to orbit representatives, tracking the COMPOSED
    /// suit permutation that maps the browsed branch onto the canonical one.
    /// Mirrors heads-up `Solver::canonical_path_with_perm` and `symmetrize`.
    pub fn canonical_path_with_perm(&self, path: &[PathStep]) -> (Vec<PathStep>, [u8; 4]) {
        let mut composed: [u8; 4] = [0, 1, 2, 3];
        if !self.use_isomorphism || self.spot.suit_perms.len() < 2 {
            return (path.to_vec(), composed);
        }
        let mut dealt = Dealt::default();
        let out = path
            .iter()
            .map(|s| match s {
                PathStep::Card { card } => match card_from_str(card) {
                    Ok(_) if dealt.len as usize >= dealt.cards.len() => s.clone(),
                    Ok(c) => {
                        let cm = permute_card(c, &composed);
                        let valid = self.spot.perms_fixing(dealt.as_slice());
                        let (rep, k_rep) = self.spot.card_rep(cm, &valid);
                        if rep != cm {
                            let pm = &self.spot.suit_perms[k_rep];
                            for suit in composed.iter_mut() {
                                *suit = pm[*suit as usize];
                            }
                        }
                        dealt = dealt.push(rep);
                        PathStep::Card {
                            card: card_to_string(rep),
                        }
                    }
                    Err(_) => s.clone(),
                },
                a => a.clone(),
            })
            .collect();
        (out, composed)
    }

    /// Insert or replace a lock. Every lock mutation goes through this or
    /// `take_lock` so an open edit can journal it.
    pub(crate) fn put_lock(&mut self, idx: u32, sigma: Vec<f32>, label: String) {
        self.journal_lock(idx);
        self.locks_moved |= self.locks.get(&idx) != Some(&sigma);
        self.locks.insert(idx, sigma);
        self.lock_labels.insert(idx, label);
    }

    /// Remove a lock; true if the node was locked.
    pub(crate) fn take_lock(&mut self, idx: u32) -> bool {
        self.journal_lock(idx);
        self.lock_labels.remove(&idx);
        let was_locked = self.locks.remove(&idx).is_some();
        self.locks_moved |= was_locked;
        was_locked
    }

    fn journal_lock(&mut self, idx: u32) {
        if self
            .lock_history
            .journal
            .as_ref()
            .is_some_and(|j| !j.contains_key(&idx))
        {
            let before = self.lock_value(idx);
            self.lock_history
                .journal
                .as_mut()
                .unwrap()
                .insert(idx, before);
        }
    }

    fn lock_value(&self, idx: u32) -> LockValue {
        self.locks.get(&idx).map(|s| {
            (
                s.clone(),
                self.lock_labels.get(&idx).cloned().unwrap_or_default(),
            )
        })
    }

    fn lock_holds(&self, idx: u32, v: &LockValue) -> bool {
        match v {
            None => !self.locks.contains_key(&idx),
            Some((sigma, label)) => {
                self.locks.get(&idx) == Some(sigma)
                    && self.lock_labels.get(&idx).map_or("", String::as_str) == label
            }
        }
    }

    fn restore_lock(&mut self, idx: u32, v: LockValue) {
        let strat_changed = match &v {
            Some((sigma, _)) => self.locks.get(&idx) != Some(sigma),
            None => self.locks.contains_key(&idx),
        };
        if strat_changed {
            self.locks_moved = true;
        }
        match v {
            Some((sigma, label)) => {
                self.locks.insert(idx, sigma);
                self.lock_labels.insert(idx, label);
            }
            None => {
                self.locks.remove(&idx);
                self.lock_labels.remove(&idx);
            }
        }
    }

    /// Run `edit` as one undoable lock edit. An edit that changes nothing adds
    /// no entry; one that fails is rolled back. Nested calls fold into the
    /// outer edit.
    pub fn record_lock_edit<R>(
        &mut self,
        edit: impl FnOnce(&mut MwSolver) -> Result<(R, String), String>,
    ) -> Result<R, String> {
        if self.lock_history.journal.is_some() {
            return edit(self).map(|(r, _)| r);
        }
        let moved_before = self.locks_moved;
        let models = self.models.clone();
        self.lock_history.journal = Some(HashMap::new());
        let out = edit(self);
        let journal = self.lock_history.journal.take().unwrap_or_default();
        let (result, label) = match out {
            Ok(x) => x,
            Err(e) => {
                self.models = models;
                if !journal.is_empty() {
                    for (idx, before) in journal {
                        self.restore_lock(idx, before);
                    }
                    self.locks_moved = moved_before;
                    self.mark_sym_dirty();
                }
                return Err(e);
            }
        };
        let mut changes: Vec<(u32, LockValue, LockValue)> = journal
            .into_iter()
            .filter(|(idx, before)| !self.lock_holds(*idx, before))
            .map(|(idx, before)| (idx, before, self.lock_value(idx)))
            .collect();
        if changes.is_empty() {
            self.locks_moved = moved_before;
            if models == self.models {
                return Ok(result);
            }
        }
        changes.sort_unstable_by_key(|c| c.0);
        let bytes = label.len()
            + changes
                .iter()
                .map(|(_, b, a)| value_bytes(b) + value_bytes(a))
                .sum::<usize>();
        let h = &mut self.lock_history;
        h.redo.clear();
        if bytes > MAX_BYTES {
            h.undo.clear();
        } else {
            h.undo.push(LockEdit {
                label,
                changes,
                models: [models, self.models.clone()],
                bytes,
            });
            h.trim();
        }
        Ok(result)
    }

    /// Undo the most recent recorded lock edit.
    pub fn undo_lock_edit(&mut self) -> Result<Option<String>, String> {
        self.step_history(true)
    }

    /// Re-apply the most recently undone lock edit.
    pub fn redo_lock_edit(&mut self) -> Result<Option<String>, String> {
        self.step_history(false)
    }

    fn step_history(&mut self, undo: bool) -> Result<Option<String>, String> {
        let h = &mut self.lock_history;
        let Some(edit) = (if undo { h.undo.pop() } else { h.redo.pop() }) else {
            return Ok(None);
        };
        let current_ok = edit
            .changes
            .iter()
            .all(|(idx, before, after)| self.lock_holds(*idx, if undo { after } else { before }));
        if !current_ok {
            self.lock_history.clear();
            return Err("locks changed outside the edit history since this edit; \
                        the history has been cleared"
                .to_string());
        }
        self.models = edit.models[usize::from(!undo)].clone();
        for (idx, before, after) in &edit.changes {
            self.restore_lock(*idx, if undo { before.clone() } else { after.clone() });
        }
        self.mark_sym_dirty();
        let label = edit.label.clone();
        let h = &mut self.lock_history;
        if undo {
            h.redo.push(edit);
        } else {
            h.undo.push(edit);
        }
        Ok(Some(label))
    }

    pub fn lock_history(&self) -> LockHistoryView {
        let h = &self.lock_history;
        let models = self.profile_lock_counts();
        LockHistoryView {
            undo: h.undo.iter().rev().map(|e| e.label.clone()).collect(),
            redo: h.redo.iter().rev().map(|e| e.label.clone()).collect(),
            profile_players: (0..models.len()).filter(|&p| models[p] > 0).collect(),
            locked_nodes: self.locks.len(),
            locks_moved: None,
        }
    }

    /// Average strategy over each suit-mirror orbit so floating-point tie
    /// breaks or stochastic 8-bit quantization cannot leave tiny asymmetries
    /// while isomorphism is on.
    pub(crate) fn symmetrize_lock(&self, p: usize, dealt: Dealt, na: usize, sigma: &mut [f32]) {
        if !self.use_isomorphism {
            return;
        }
        let Some(mirrors) = self.spot.mirrors(p, dealt.as_slice()) else {
            return;
        };
        let nh = self.spot.hands[p].len();
        let mut counts = vec![0u32; nh];
        let mut sums = vec![0f64; na * nh];
        for (h, &first) in mirrors.iter().enumerate() {
            let f = first as usize;
            counts[f] += 1;
            for a in 0..na {
                sums[a * nh + f] += sigma[a * nh + h] as f64;
            }
        }
        for (h, &first) in mirrors.iter().enumerate() {
            let f = first as usize;
            let inv = 1.0 / counts[f].max(1) as f64;
            let mut row_sum = 0f64;
            for a in 0..na {
                let v = (sums[a * nh + f] * inv).max(0.0);
                sigma[a * nh + h] = v as f32;
                row_sum += sigma[a * nh + h] as f64;
            }
            if row_sum > 0.0 {
                for a in 0..na {
                    sigma[a * nh + h] = (sigma[a * nh + h] as f64 / row_sum) as f32;
                }
            }
        }
    }

    /// Lock a node's strategy. Each mode recomputes from a stable base so
    /// re-applying Freeze / Range / Fit is idempotent while Hands layers edits.
    pub fn lock_node(
        &mut self,
        path: &[PathStep],
        mode: LockMode,
        label: String,
    ) -> Result<(), String> {
        let (canon, perm) = self.canonical_path_with_perm(path);
        let (idx, reach, dealt) = walk(self, &canon)?;
        let node = self.spot.tree.nodes[idx as usize].clone();
        if node.kind != KIND_ACTION {
            return Err("only action nodes can be locked".to_string());
        }
        let na = node.num_children as usize;
        let p = node.player as usize;
        let nh = self.spot.hands[p].len();

        let sigma = match mode {
            LockMode::Freeze => {
                let mut s = vec![0f32; na * nh];
                self.solved_strategy_into(idx, &mut s);
                self.symmetrize_lock(p, dealt, na, &mut s);
                s
            }
            LockMode::Range { freqs } => {
                let target = normalize_freqs(&freqs, na)?;
                let mut s = vec![0f32; na * nh];
                self.solved_strategy_into(idx, &mut s);
                rake_to_target(&mut s, na, nh, &reach[p], &target);
                self.symmetrize_lock(p, dealt, na, &mut s);
                s
            }
            LockMode::Fit { freqs } => {
                if !ev_budget(self, &node).0 {
                    return Err(
                        "this spot is too big to compute EVs for a least-EV-loss lock here; \
                         use Scale or pick a later street"
                            .to_string(),
                    );
                }
                let target = normalize_freqs(&freqs, na)?;
                let mut prior = vec![0f32; na * nh];
                self.solved_strategy_into(idx, &mut prior);
                let rr = [&reach[0][..], &reach[1][..], &reach[2][..]];
                let dealt_mask = dealt.as_slice().iter().fold(0u64, |m, &c| m | (1u64 << c));
                let mut mass = vec![0f32; nh];
                compatible_mass(&self.spot, p, rr, &mut mass);
                for (m, h) in mass.iter_mut().zip(&self.spot.hands[p]) {
                    if h.mask & dealt_mask != 0 {
                        *m = 0.0;
                    }
                }
                // Only action differences matter to the fit. Keep the original
                // offset so changing the Browse baseline cannot change a lock.
                let put_p = node.put[p] as f64;
                let mut evs = vec![f64::NAN; na * nh];
                for a in 0..na {
                    let cfv = self.node_values(self.spot.tree.child(&node, a), p, rr, dealt, false);
                    for i in 0..nh {
                        if mass[i] > 0.0 {
                            evs[a * nh + i] = cfv[i] as f64 / mass[i] as f64 + put_p;
                        }
                    }
                }
                let valid: Vec<f64> = mass.iter().map(|&m| m as f64).collect();
                let pot: f64 = node.put.iter().map(|&x| x as f64).sum();
                let (mut s, _) = fit_least_loss(
                    &prior,
                    &evs,
                    &valid,
                    &reach[p],
                    &target,
                    QUICK_TAU_POT * pot,
                    na,
                    nh,
                );
                self.symmetrize_lock(p, dealt, na, &mut s);
                s
            }
            LockMode::Hands { edits } => {
                if edits.is_empty() {
                    return Err("expected at least one combo edit".to_string());
                }
                let mut s = self.average_strategy(idx);
                // Symmetrize the inherited base before layering edits so
                // stochastic 8-bit river rounding on unedited hands cannot
                // leave an asymmetric lock that save/load later rejects.
                self.symmetrize_lock(p, dealt, na, &mut s);
                let dealt_mask = dealt.as_slice().iter().fold(0u64, |m, &c| m | (1u64 << c));
                let mut seen: HashSet<usize> = HashSet::with_capacity(edits.len());
                let mut edited: Vec<(Card, Card, usize)> = Vec::with_capacity(edits.len());
                for edit in &edits {
                    let target = normalize_freqs(&edit.freqs, na)?;
                    let combo = parse_cards(&edit.combo)?;
                    if combo.len() != 2 || combo[0] == combo[1] {
                        return Err(format!("expected a 2-card combo, got {:?}", edit.combo));
                    }
                    let c1 = permute_card(combo[0], &perm);
                    let c2 = permute_card(combo[1], &perm);
                    if (card_mask(c1) | card_mask(c2)) & dealt_mask != 0 {
                        return Err(format!(
                            "{} is blocked by a dealt card on this line",
                            edit.combo
                        ));
                    }
                    let h_idx = self.spot.combo_hand[p][combo_index(c1, c2)];
                    if h_idx == NO_HAND {
                        let who = self
                            .spot
                            .config
                            .seats
                            .as_ref()
                            .and_then(|seats| seats.get(p))
                            .filter(|s| !s.is_empty())
                            .cloned()
                            .unwrap_or_else(|| format!("P{}", p + 1));
                        return Err(format!("{} is not in {}'s range here", edit.combo, who));
                    }
                    let hi = h_idx as usize;
                    if !seen.insert(hi) {
                        return Err(format!("duplicate edit for combo {}", edit.combo));
                    }
                    for a in 0..na {
                        s[a * nh + hi] = target[a];
                    }
                    edited.push((c1, c2, hi));
                }
                // Per-combo edits must respect the suit symmetry the traversal
                // exploits (both chance-node orbits and `cfr`'s per-hand mirror
                // fold). Check each edited hand against its mirror in O(1) via
                // `hand_perm` rather than scanning all edits quadratically.
                if self.use_isomorphism && self.spot.suit_perms.len() > 1 {
                    let mut inv = [0u8; 4];
                    for (i, &q) in perm.iter().enumerate() {
                        inv[q as usize] = i as u8;
                    }
                    let shown = |c1: Card, c2: Card| {
                        format!(
                            "{}{}",
                            card_to_string(permute_card(c1, &inv)),
                            card_to_string(permute_card(c2, &inv))
                        )
                    };
                    for &k in &self.spot.perms_fixing(dealt.as_slice()) {
                        let pm = &self.spot.suit_perms[k];
                        if *pm == [0, 1, 2, 3] {
                            continue;
                        }
                        let tbl = &self.spot.hand_perm[p][k];
                        for &(c1, c2, hi) in &edited {
                            let mi = tbl[hi] as usize;
                            if mi == hi {
                                continue;
                            }
                            let same =
                                (0..na).all(|a| (s[a * nh + hi] - s[a * nh + mi]).abs() < 1e-4);
                            if !same {
                                let m1 = permute_card(c1, pm);
                                let m2 = permute_card(c2, pm);
                                return Err(format!(
                                    "per-hand lock breaks the suit symmetry the solver uses on this board: \
                                     {} is mirrored by {} — lock the mirror to the same frequencies too \
                                     (or solve with isomorphism off)",
                                    shown(c1, c2),
                                    shown(m1, m2)
                                ));
                            }
                        }
                    }
                    // Snap any sub-1e-4 tolerance differences across orbits so
                    // saved locks are bit-identical across mirrors.
                    self.symmetrize_lock(p, dealt, na, &mut s);
                }
                s
            }
        };

        self.put_lock(idx, sigma, label);
        self.mark_sym_dirty();
        Ok(())
    }

    pub fn unlock_node(&mut self, path: &[PathStep]) -> Result<bool, String> {
        let canon = self.canonical_path(path);
        let (idx, _, _) = walk(self, &canon)?;
        let removed = self.take_lock(idx);
        if removed {
            self.mark_sym_dirty();
        }
        Ok(removed)
    }

    pub fn clear_locks(&mut self) {
        if !self.locks.is_empty() {
            self.mark_sym_dirty();
        }
        let mut keys: Vec<u32> = self
            .locks
            .keys()
            .chain(self.lock_labels.keys())
            .copied()
            .collect();
        keys.sort_unstable();
        keys.dedup();
        for k in keys {
            self.take_lock(k);
        }
    }

    /// Remove every lock. Returns how many locks went. Call inside
    /// `record_lock_edit` to make it one undoable edit.
    pub fn clear_all_locks(&mut self) -> usize {
        let n = self.locks.len();
        self.clear_locks();
        n
    }

    pub fn list_locks(&self) -> Vec<String> {
        let mut keys: Vec<u32> = self.locks.keys().copied().collect();
        keys.sort_unstable();
        let mut v: Vec<String> = keys
            .into_iter()
            .map(|idx| {
                self.lock_labels
                    .get(&idx)
                    .filter(|l| !l.is_empty())
                    .cloned()
                    .or_else(|| {
                        self.path_to_node(idx)
                            .and_then(|p| self.path_description(&p).ok())
                    })
                    .unwrap_or_else(|| format!("node {idx}"))
            })
            .collect();
        v.sort();
        v
    }

    /// The path from the root to node `target`. `MwTreeBuilder` numbers nodes
    /// parent first, then each child's whole subtree in turn, so the way down
    /// is always the child with the largest index not above `target`.
    pub(crate) fn path_to_node(&self, target: u32) -> Option<Vec<PathStep>> {
        path_to_node_in(&self.spot.tree, target)
    }

    /// Every non-profile lock, described for the UI: where it is, whose
    /// decision, and how often the locked range takes each action.
    pub(crate) fn manual_lock_views(&self) -> Vec<LockView> {
        let spot = &*self.spot;
        let mut idxs: Vec<u32> = self
            .locks
            .keys()
            .copied()
            .filter(|&idx| !self.is_profile_lock(idx))
            .collect();
        idxs.sort_unstable();
        idxs.into_iter()
            .map(|idx| {
                let node = &spot.tree.nodes[idx as usize];
                let p = node.player as usize;
                let na = node.num_children as usize;
                let nh = spot.hands[p].len();
                let sigma = &self.locks[&idx];
                let label = self.lock_labels.get(&idx).cloned().unwrap_or_default();
                let path = self.path_to_node(idx);
                let walked = path.as_ref().and_then(|p| walk(self, p).ok());
                let mut line = Vec::new();
                if let Some(path) = &path {
                    let mut at = 0u32;
                    for step in path {
                        let n = &spot.tree.nodes[at as usize];
                        let slot = match step {
                            PathStep::Action { index } => {
                                line.push(
                                    action_views(self, at)
                                        .get(*index)
                                        .map(|a| a.label.clone())
                                        .unwrap_or_default(),
                                );
                                *index
                            }
                            PathStep::Card { card } => {
                                line.push(card.clone());
                                card_from_str(card).unwrap_or(0) as usize
                            }
                        };
                        at = spot.tree.children[n.children_start as usize + slot];
                    }
                }
                let reach = walked.as_ref().map(|(_, r, _)| &r[p]);
                let dealt = walked.as_ref().map(|(_, _, d)| *d).unwrap_or_default();
                let by_reach =
                    reach.is_some_and(|r| r.iter().map(|&x| x as f64).sum::<f64>() > 1e-9);
                let mut freqs = vec![0f64; na];
                let mut total = 0f64;
                for i in 0..nh {
                    let w = if by_reach {
                        reach.unwrap()[i] as f64
                    } else {
                        let h = &spot.hands[p][i];
                        if dealt.contains(h.c1) || dealt.contains(h.c2) {
                            0.0
                        } else {
                            spot.weights[p][i] as f64
                        }
                    };
                    total += w;
                    for (a, f) in freqs.iter_mut().enumerate() {
                        *f += w * sigma[a * nh + i] as f64;
                    }
                }
                let kind = if label.contains(" (frozen on the line to ") {
                    "kept"
                } else {
                    "manual"
                };
                LockView {
                    path,
                    label,
                    line,
                    player: p as u8,
                    street: node.street,
                    kind,
                    actions: action_views(self, idx)
                        .into_iter()
                        .map(|a| a.label)
                        .collect(),
                    freqs: freqs
                        .iter()
                        .map(|&f| if total > 0.0 { (f / total) as f32 } else { 0.0 })
                        .collect(),
                }
            })
            .collect()
    }

    /// Every lock, described for the UI: where it is, whose decision, and how
    /// often the locked range takes each action.
    pub fn locks_view(&self) -> LocksView {
        let counts = self.profile_lock_counts();
        LocksView {
            locks: self.manual_lock_views(),
            profile: [counts[0], counts[1]],
        }
    }

    /// Readable description of a path, matching heads-up `path_description`:
    /// board, then each action label or dealt card ("Ks7d2c Check > Bet 3.3 (33%)").
    pub fn path_description(&self, path: &[PathStep]) -> Result<String, String> {
        let canon = self.canonical_path(path);
        let board: String = self.spot.board.iter().map(|&c| card_to_string(c)).collect();
        let mut parts = Vec::with_capacity(path.len());
        for (i, step) in path.iter().enumerate() {
            match step {
                PathStep::Card { card } => parts.push(card.clone()),
                PathStep::Action { index } => {
                    let (node_idx, _, _) = walk(self, &canon[..i])?;
                    let label = action_views(self, node_idx)
                        .get(*index)
                        .map(|a| a.label.clone())
                        .ok_or_else(|| format!("action index {index} out of range"))?;
                    parts.push(label);
                }
            }
        }
        Ok(if parts.is_empty() {
            format!("{board} root")
        } else {
            format!("{board} {}", parts.join(" > "))
        })
    }

    /// Lock the node at `path`; with `freeze_path`, also freeze every unlocked
    /// earlier decision on the line. Target is locked first so a refused lock
    /// leaves no frozen ancestors behind.
    pub fn lock_node_on_line(
        &mut self,
        path: &[PathStep],
        mode: LockMode,
        label: String,
        freeze_path: bool,
    ) -> Result<usize, String> {
        self.lock_node(path, mode, label.clone())?;
        if !freeze_path {
            return Ok(0);
        }
        self.freeze_line(path, &label)
    }

    /// Freeze (lock as solved) every unlocked decision on the line leading to
    /// `path`.
    pub fn freeze_line(&mut self, path: &[PathStep], label: &str) -> Result<usize, String> {
        self.freeze_line_of(path, label, None)
    }

    /// Like `freeze_line`, but only the decisions of the player who acts at
    /// `path`: how that player gets to the lock stays as solved, while the
    /// other two players' earlier play stays free to answer it.
    pub fn freeze_own_line(&mut self, path: &[PathStep], label: &str) -> Result<usize, String> {
        let canon = self.canonical_path(path);
        let (idx, _, _) = walk(self, &canon)?;
        let node = &self.spot.tree.nodes[idx as usize];
        if node.kind != KIND_ACTION {
            return Err("only action nodes can be locked".to_string());
        }
        self.freeze_line_of(path, label, Some(node.player))
    }

    fn freeze_line_of(
        &mut self,
        path: &[PathStep],
        label: &str,
        only: Option<u8>,
    ) -> Result<usize, String> {
        // Validate the entire path up front so an invalid step cannot leave
        // earlier ancestors frozen outside `record_lock_edit`.
        let full_canon = self.canonical_path(path);
        walk(self, &full_canon)?;
        let mut frozen = 0;
        for (i, step) in path.iter().enumerate() {
            if !matches!(step, PathStep::Action { .. }) {
                continue;
            }
            let prefix = &path[..i];
            let canon = self.canonical_path(prefix);
            let (node_idx, _, _) = walk(self, &canon)?;
            let node = &self.spot.tree.nodes[node_idx as usize];
            debug_assert_eq!(node.kind, KIND_ACTION);
            if self.locks.contains_key(&node_idx) {
                continue;
            }
            if only.is_some_and(|p| node.player != p) {
                continue;
            }
            let desc = self.path_description(prefix)?;
            self.lock_node(
                prefix,
                LockMode::Freeze,
                format!("{desc} (frozen on the line to {label})"),
            )?;
            frozen += 1;
        }
        Ok(frozen)
    }
}

/// Trace the path from root to `target` in `tree` (used by `locks_view` and
/// save validation).
pub(crate) fn path_to_node_in(tree: &super::tree::MwTree, target: u32) -> Option<Vec<PathStep>> {
    let mut idx = 0u32;
    let mut path = Vec::new();
    while idx != target {
        let node = tree.nodes.get(idx as usize)?;
        let slots = match node.kind {
            KIND_ACTION => node.num_children as usize,
            KIND_CHANCE => 52,
            _ => return None,
        };
        let (slot, child) = (0..slots)
            .map(|k| (k, tree.children[node.children_start as usize + k]))
            .filter(|&(_, c)| c != SENTINEL && c <= target)
            .max_by_key(|&(_, c)| c)?;
        path.push(if node.kind == KIND_ACTION {
            PathStep::Action { index: slot }
        } else {
            PathStep::Card {
                card: card_to_string(slot as u8),
            }
        });
        idx = child;
    }
    Some(path)
}

/// Check whether a saved node index is on the canonical branch and whether its
/// strategy respects suit symmetries fixing the board + dealt cards.
pub(crate) fn check_lock_symmetry(
    spot: &super::game::MwSpot,
    idx: u32,
    sigma: &[f32],
) -> Result<(), String> {
    if spot.suit_perms.len() < 2 {
        return Ok(());
    }
    let path = path_to_node_in(&spot.tree, idx)
        .ok_or_else(|| format!("lock at node {idx}: unreachable from root"))?;
    let mut dealt = Dealt::default();
    for step in &path {
        if let PathStep::Card { card } = step {
            let c = card_from_str(card)?;
            let valid = spot.perms_fixing(dealt.as_slice());
            let (rep, _) = spot.card_rep(c, &valid);
            if rep != c {
                return Err(format!(
                    "lock at node {idx}: lies on a non-canonical mirrored branch ({card} mirrors {})",
                    card_to_string(rep)
                ));
            }
            dealt = dealt.push(c);
        }
    }
    let node = &spot.tree.nodes[idx as usize];
    let p = node.player as usize;
    let na = node.num_children as usize;
    let nh = spot.hands[p].len();
    for &k in &spot.perms_fixing(dealt.as_slice()) {
        if spot.suit_perms[k] == [0, 1, 2, 3] {
            continue;
        }
        let tbl = &spot.hand_perm[p][k];
        for i in 0..nh {
            let j = tbl[i] as usize;
            if j == i {
                continue;
            }
            if (0..na).any(|a| (sigma[a * nh + i] - sigma[a * nh + j]).abs() > 1e-4) {
                return Err(format!(
                    "lock at node {idx}: hand frequencies break board suit symmetry"
                ));
            }
        }
    }
    Ok(())
}
