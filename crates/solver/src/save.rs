//! Save/load of solved spots: a JSON header line followed by raw f32 arenas.
//!
//! The on-disk format is always full-precision f32 regardless of the in-RAM
//! storage mode, so files written by compressed and uncompressed solvers are
//! interchangeable (and older saves keep loading).

use std::{
    io::{BufReader, BufWriter, Read, Write},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{
    cfr::{Algorithm, Solver},
    game::{Spot, SpotConfig},
    query::PROFILE_LABEL,
    store::{Storage, Store},
    tree::KIND_ACTION,
};

const MAGIC: &[u8] = b"GTOSOLVE2\n";
/// Tournament (ICM) saves: older binaries refuse them instead of continuing
/// the arenas as a chip-EV game.
const MAGIC_ICM: &[u8] = b"GTOSOLVE3\n";
/// Saves of a cash game with a side game: older binaries would drop it.
const MAGIC_SIDE_GAME: &[u8] = b"GTOSOLVE4\n";
/// Saves of a solve with "trust the read" below 100% (rnr.rs): older binaries
/// would drop the level and go on as if the read were certain. A superset of
/// the others (ICM and a side game may each be present or not).
const MAGIC_TRUST: &[u8] = b"GTOSOLVE5\n";
/// Saves with the seven-deuce prize, whatever else they have: a program that
/// does not know it would solve on without it.
const MAGIC_SEVEN_DEUCE: &[u8] = b"GTOSOLVE6\n";

/// Whether a file that starts with `magic` is a save this version reads.
pub fn known_magic(magic: &[u8]) -> bool {
    [
        MAGIC,
        MAGIC_ICM,
        MAGIC_SIDE_GAME,
        MAGIC_TRUST,
        MAGIC_SEVEN_DEUCE,
    ]
    .contains(&magic)
}

#[derive(Serialize, Deserialize)]
struct Header {
    config: SpotConfig,
    iteration: u32,
    // The algorithm and isomorphism switch are runtime settings, not tree
    // shape, but they decide how the arenas are updated: resuming a CFR+ or
    // non-isomorphic solve in a process with different defaults silently
    // continues the wrong update. `None` marks a save from before the fields
    // existed, which ran dcfr with isomorphism on.
    #[serde(default)]
    algo: Option<String>,
    #[serde(default)]
    use_isomorphism: Option<bool>,
    // Locked sigmas live only in the solver's maps (CFR freezes the arenas at
    // locked nodes), so they must ride along. serde defaults keep pre-lock
    // saves loading, and old readers ignore the extra fields.
    #[serde(default)]
    locks: Vec<(u32, Vec<f32>)>,
    #[serde(default)]
    lock_labels: Vec<(u32, String)>,
    // The players' position names (labels only). Left out when unknown, so a
    // save without names keeps the header it always had.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    positions: Option<[String; 2]>,
    // Written (as `true`) only on a board where a suit symmetry moves board
    // cards (the two suits of a pair, the three of trips). A save of such a
    // board without it comes from a solver that did not use those swaps, so
    // its locks were never held to them. Every other board keeps the header
    // it always had.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    board_swaps: Option<bool>,
    // Written (as `true`) only when the locks changed after the last solve
    // step, so that the next solve of the loaded spot restarts for them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    locks_moved: Option<bool>,
    // The "trust the read" level (`Solver::set_trust`), left out when it was
    // never set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trust: Option<f32>,
    // The player whose free version (rnr.rs) follows the four arenas with a
    // regret and a strategy arena of his own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    free_villain: Option<usize>,
}

/// Validate saved lock entries against the tree a [`Spot`] built.
///
/// Every consumer of `Solver::locks` assumes the exact shape — `sigma` copied
/// with `copy_from_slice`, indexed unchecked as `l[a * nh + j]`, the node
/// index used to address per-node offset tables — so a malformed entry that
/// reaches a live solver panics at the first query or solve step, under the
/// session mutex. Checks, per `(node_idx, sigma)` entry: the index is in
/// range, the node is an action node, `sigma.len()` is exactly
/// `num_children * num_hands(actor)`, and every value is finite and >= 0.
///
/// `load_with_storage` runs this before installing the locks, but callers
/// that vet a save file BEFORE discarding existing state (the server's
/// peek-then-swap load path) should also run it on the peeked header's lock
/// entries with the rebuilt spot, since a load-time error still fires after
/// the old session is gone.
pub fn validate_locks(spot: &Spot, locks: &[(u32, Vec<f32>)]) -> Result<(), String> {
    for (idx, sigma) in locks {
        let node = spot.tree.nodes.get(*idx as usize).ok_or_else(|| {
            format!(
                "lock at node {idx}: index out of range (tree has {} nodes)",
                spot.tree.nodes.len()
            )
        })?;
        if node.kind != KIND_ACTION {
            return Err(format!("lock at node {idx}: not an action node"));
        }
        let na = node.num_children as usize;
        let nh = spot.hands[node.player as usize].len();
        if sigma.len() != na * nh {
            return Err(format!(
                "lock at node {idx}: sigma has {} entries, expected {na} actions x {nh} hands = {}",
                sigma.len(),
                na * nh
            ));
        }
        if let Some(v) = sigma.iter().find(|v| !v.is_finite() || **v < 0.0) {
            return Err(format!(
                "lock at node {idx}: invalid frequency {v} (must be finite and >= 0)"
            ));
        }
    }
    Ok(())
}

/// Validate saved `lock_labels` entries against `spot` and the validated
/// `locks` slice: every labeled node index must be in range and present in
/// `locks` (consumers index `tree.nodes[idx]` and `locks[&idx]` directly).
pub fn validate_lock_labels(
    spot: &Spot,
    locks: &[(u32, Vec<f32>)],
    lock_labels: &[(u32, String)],
) -> Result<(), String> {
    if lock_labels.is_empty() {
        return Ok(());
    }
    let locked: std::collections::HashSet<u32> = locks.iter().map(|(idx, _)| *idx).collect();
    for (idx, _) in lock_labels {
        if (*idx as usize) >= spot.tree.nodes.len() {
            return Err(format!(
                "lock label at node {idx}: index out of range (tree has {} nodes)",
                spot.tree.nodes.len()
            ));
        }
        if !locked.contains(idx) {
            return Err(format!(
                "lock label at node {idx}: node is not present in locks"
            ));
        }
    }
    Ok(())
}

/// Validate a save's "trust the read" entries against `spot` and its validated
/// lock labels: a level between 0 and 1, there at all when the file's `magic`
/// says so, and a free villain only for the player whose profile locks that
/// level is about.
pub fn validate_trust(
    magic: &[u8],
    spot: &Spot,
    lock_labels: &[(u32, String)],
    trust: Option<f32>,
    free_villain: Option<usize>,
) -> Result<(), String> {
    if let Some(t) = trust {
        if !t.is_finite() || !(0.0..=1.0).contains(&t) {
            return Err(format!("trust must be between 0 and 1, got {t}"));
        }
    }
    if magic == MAGIC_TRUST && trust.is_none() {
        return Err("the trust level of this save is missing".into());
    }
    if let Some(v) = free_villain {
        let mut read = (lock_labels.iter())
            .filter(|(_, label)| label.starts_with(PROFILE_LABEL))
            .map(|(idx, _)| spot.tree.nodes[*idx as usize].player as usize)
            .peekable();
        let his = read.peek().is_some() && read.all(|p| p == v);
        if !his || trust.is_none_or(|t| t >= 1.0) {
            return Err(format!(
                "a free villain is saved for player {v}, but the read trusted below 1 is not that player's"
            ));
        }
    }
    Ok(())
}

fn write_slice(w: &mut BufWriter<std::fs::File>, slice: &[f32]) -> Result<(), String> {
    w.write_all(&(slice.len() as u64).to_le_bytes())
        .map_err(|e| e.to_string())?;
    // f32 slice as raw little-endian bytes
    let bytes: &[u8] =
        unsafe { std::slice::from_raw_parts(slice.as_ptr() as *const u8, slice.len() * 4) };
    w.write_all(bytes).map_err(|e| e.to_string())
}

impl Solver {
    /// Decode one whole arena (player `p`'s action-node blocks) to f32.
    pub(crate) fn arena_to_f32(&self, store: &Store, p: usize) -> Vec<f32> {
        let len = self.spot.tree.data_size[p] as usize;
        let nh = self.spot.hands[p].len();
        let mut buf = vec![0f32; len];
        for (idx, node) in self.spot.tree.nodes.iter().enumerate() {
            if node.kind == KIND_ACTION && node.player as usize == p {
                let n = node.num_children as usize * nh;
                let off = node.data_offset as usize;
                unsafe {
                    store.read_f32(idx as u32, node.data_offset, n, &mut buf[off..off + n]);
                }
            }
        }
        buf
    }

    /// Write the solved spot to `path`.
    ///
    /// Takes `&mut self` because it materializes the isomorphic sibling
    /// branches first: CFR traverses only orbit representatives, so without
    /// this a save is a valid-looking file whose non-canonical runouts hold
    /// stale data. `ensure_symmetric` is idempotent, so callers that already
    /// materialized (or disabled isomorphism) pay nothing.
    pub fn save(&mut self, path: &str) -> Result<(), String> {
        self.ensure_symmetric();
        // Stage into `{path}.tmp`, then rename over the destination (the
        // idiom the server's report writer uses): creating the destination
        // directly truncates the previous valid save BEFORE the new bytes
        // exist, so disk-full or a kill mid-write destroyed the only copy.
        let tmp = format!("{path}.tmp");
        let res = self
            .write_save(&tmp)
            .and_then(|()| std::fs::rename(&tmp, path).map_err(|e| e.to_string()));
        if res.is_err() {
            std::fs::remove_file(&tmp).ok();
        }
        res
    }

    fn write_save(&self, path: &str) -> Result<(), String> {
        let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
        let mut w = BufWriter::new(file);
        let rnr = self.rnr_active();
        // the free villain in force; one the next round would drop stays out
        let free =
            (self.free_arenas.as_deref()).filter(|f| rnr.is_some_and(|r| r.villain == f.villain));
        let magic = if self.spot.config.tree.seven_deuce.is_some() {
            MAGIC_SEVEN_DEUCE
        } else if rnr.is_some() {
            MAGIC_TRUST
        } else if self.spot.config.tree.icm.is_some() {
            MAGIC_ICM
        } else if self.spot.config.tree.side_gains.is_some() {
            MAGIC_SIDE_GAME
        } else {
            MAGIC
        };
        w.write_all(magic).map_err(|e| e.to_string())?;
        // Node-index order, not HashMap order: the header is part of the file
        // identity, and a load-then-save round trip must reproduce it byte for
        // byte even with several locks.
        let mut locks: Vec<(u32, Vec<f32>)> =
            self.locks.iter().map(|(k, v)| (*k, v.clone())).collect();
        locks.sort_unstable_by_key(|(idx, _)| *idx);
        let mut lock_labels: Vec<(u32, String)> = self
            .lock_labels
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        lock_labels.sort_unstable_by_key(|(idx, _)| *idx);
        let header = Header {
            config: self.spot.config.clone(),
            iteration: self.iteration,
            algo: Some(self.algo.name().to_string()),
            use_isomorphism: Some(self.use_isomorphism),
            locks,
            lock_labels,
            positions: self.positions.clone(),
            board_swaps: self.spot.symmetry_moves_board().then_some(true),
            locks_moved: self.locks_moved().then_some(true),
            trust: self.trust(),
            free_villain: free.map(|f| f.villain),
        };
        let hjson = serde_json::to_string(&header).map_err(|e| e.to_string())?;
        w.write_all(hjson.as_bytes()).map_err(|e| e.to_string())?;
        w.write_all(b"\n").map_err(|e| e.to_string())?;
        let mut arenas = vec![
            (&self.regrets[0], 0usize),
            (&self.regrets[1], 1),
            (&self.strat[0], 0),
            (&self.strat[1], 1),
        ];
        if let Some(f) = free {
            arenas.extend([(&f.regrets, f.villain), (&f.strat, f.villain)]);
        }
        for (store, p) in arenas {
            match store {
                Store::F32(b) => write_slice(&mut w, b.as_slice())?,
                _ => write_slice(&mut w, &self.arena_to_f32(store, p))?,
            }
        }
        w.flush().map_err(|e| e.to_string())?;
        // the data must be durable before the rename unlinks the old save
        w.get_ref().sync_all().map_err(|e| e.to_string())
    }

    pub fn load(path: &str) -> Result<Solver, String> {
        Solver::load_with_storage(path, Storage::F32)
    }

    pub fn load_with_storage(path: &str, storage: Storage) -> Result<Solver, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut r = BufReader::new(file);
        let mut magic = [0u8; 10];
        r.read_exact(&mut magic).map_err(|e| e.to_string())?;
        if !known_magic(&magic) {
            return Err("not a solver save file".to_string());
        }
        let mut header_line = Vec::new();
        loop {
            let mut b = [0u8; 1];
            r.read_exact(&mut b).map_err(|e| e.to_string())?;
            if b[0] == b'\n' {
                break;
            }
            header_line.push(b[0]);
        }
        let header: Header =
            serde_json::from_slice(&header_line).map_err(|e| format!("bad header: {e}"))?;
        // Lenient: a saved config may carry sizing quirks the pre-validation
        // builder silently dropped; the arenas match that dropped-size tree,
        // so the rebuild must reproduce it rather than reject the config.
        // a save without the shape switch predates the check-through fix:
        // rebuild the tree the way it was built, or the arenas won't line up
        let mut config = header.config;
        config
            .tree
            .carry_aggressor_through_checks
            .get_or_insert(true);
        let spot = Spot::new_lenient(config)?;
        // Refuse malformed lock entries here, while no state depends on them:
        // installed unchecked they would panic at the first query instead.
        validate_locks(&spot, &header.locks).map_err(|e| format!("bad lock section: {e}"))?;
        validate_lock_labels(&spot, &header.locks, &header.lock_labels)
            .map_err(|e| format!("bad lock_labels section: {e}"))?;
        validate_trust(
            &magic,
            &spot,
            &header.lock_labels,
            header.trust,
            header.free_villain,
        )
        .map_err(|e| format!("bad header: {e}"))?;
        let mut solver = Solver::with_storage(Arc::new(spot), storage);
        solver.iteration = header.iteration;
        // A save without these fields predates them and was solved with the
        // engine defaults, so leave today's defaults in place. An unknown
        // tag is corruption, not an invitation to guess a different update.
        if let Some(tag) = &header.algo {
            solver.algo = Algorithm::parse(tag).map_err(|e| format!("bad header: {e}"))?;
        }
        if let Some(use_isomorphism) = header.use_isomorphism {
            solver.use_isomorphism = use_isomorphism;
        }
        // A save from before the pair and trips swaps were used may hold a
        // lock those swaps cannot honor: one suit of a mirrored pair of
        // combos, or one of two turn cards that are now the same branch. The
        // shared-branch traversal would silently solve a different game with
        // it (wrong EVs, a gap that can read below zero). Such a solve keeps
        // running the way it was made, every branch on its own; a save it
        // writes records that, so the choice sticks.
        if solver.use_isomorphism
            && header.board_swaps.is_none()
            && solver.spot.symmetry_moves_board()
            && !solver.spot.locks_hold_with_symmetry(&header.locks)
        {
            solver.use_isomorphism = false;
        }
        solver.locks = header.locks.into_iter().collect();
        solver.lock_labels = header.lock_labels.into_iter().collect();
        solver.positions = header.positions;
        solver.locks_moved = header.locks_moved.unwrap_or(false);
        solver.trust = header.trust;
        if header.free_villain.is_some() {
            solver.sync_free_arenas(solver.rnr_active());
        }
        if !solver.locks.is_empty() {
            // sibling branches must re-materialize the locked sigmas
            solver.mark_sym_dirty();
        }
        let mut arenas = vec![
            (&solver.regrets[0], 0usize),
            (&solver.regrets[1], 1),
            (&solver.strat[0], 0),
            (&solver.strat[1], 1),
        ];
        if let Some(f) = solver.free_arenas.as_deref() {
            arenas.extend([(&f.regrets, f.villain), (&f.strat, f.villain)]);
        }
        for (store, p) in arenas {
            solver.read_arena(&mut r, store, p)?;
        }
        Ok(solver)
    }

    /// Read one arena section into `store`, an arena of player `p`.
    fn read_arena(
        &self,
        r: &mut BufReader<std::fs::File>,
        store: &Store,
        p: usize,
    ) -> Result<(), String> {
        let mut len_bytes = [0u8; 8];
        r.read_exact(&mut len_bytes).map_err(|e| e.to_string())?;
        let len = u64::from_le_bytes(len_bytes) as usize;
        let expected = self.spot.tree.data_size[p] as usize;
        if len != expected {
            return Err(format!(
                "arena size mismatch: file {len}, expected {expected} (tree config changed?)"
            ));
        }
        if let Store::F32(b) = store {
            // This solver is still private to the loader. Read directly
            // into its arena; an incomplete read drops the whole solver.
            // No extra full-size allocation or copy is needed for f32.
            let bytes: &mut [u8] = unsafe {
                std::slice::from_raw_parts_mut(b.slice(0, len).as_mut_ptr() as *mut u8, len * 4)
            };
            return r.read_exact(bytes).map_err(|e| e.to_string());
        }
        let mut buf = vec![0f32; len];
        {
            let bytes: &mut [u8] =
                unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, len * 4) };
            r.read_exact(bytes).map_err(|e| e.to_string())?;
        }
        let nh = self.spot.hands[p].len();
        for (idx, node) in self.spot.tree.nodes.iter().enumerate() {
            if node.kind == KIND_ACTION && node.player as usize == p {
                let n = node.num_children as usize * nh;
                let off = node.data_offset as usize;
                unsafe {
                    store.write_f32(idx as u32, node.data_offset, n, &buf[off..off + n]);
                }
            }
        }
        Ok(())
    }
}
