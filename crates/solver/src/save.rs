//! Save/load of solved spots: a JSON header line followed by raw f32 arenas.
//!
//! The on-disk format is always full-precision f32 regardless of the in-RAM
//! storage mode, so files written by compressed and uncompressed solvers are
//! interchangeable (and older saves keep loading).

use std::{
    fs::File,
    io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{
    cfr::{Algorithm, Solver},
    game::{Spot, SpotConfig},
    query::PROFILE_LABEL,
    rnr::{validate_trust, Trust},
    store::{Storage, Store},
    tree::KIND_ACTION,
};

const MAGIC: &[u8] = b"GTOSOLVE2\n";
/// Tournament (ICM) saves: older binaries refuse them instead of continuing
/// the arenas as a chip-EV game.
const MAGIC_ICM: &[u8] = b"GTOSOLVE3\n";
/// Saves of a cash game with a side game: older binaries would drop it.
const MAGIC_SIDE_GAME: &[u8] = b"GTOSOLVE4\n";
/// A trust game (cash, ICM or side game). Old readers must not resume the
/// hero's averages as a full exploit of the profile.
const MAGIC_RNR: &[u8] = b"GTOSOLVE5\n";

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rnr: Option<Trust>,
}

// One order for writing, preflighting and loading. Only active trust games
// append the free villain's two blocks. PCFR+ also needs all three players'
// last instantaneous regrets to reproduce the very next strategy.
#[derive(Clone, Copy)]
enum Block {
    Regrets,
    Strategy,
    Prediction,
}

fn blocks(rnr: Option<Trust>, algo: Algorithm) -> Vec<(usize, bool, Block)> {
    use Block::*;
    let mut order = vec![
        (0, false, Regrets),
        (1, false, Regrets),
        (0, false, Strategy),
        (1, false, Strategy),
    ];
    if let Some(Trust { villain: v, .. }) = rnr {
        order.extend([(v, true, Regrets), (v, true, Strategy)]);
        if algo == Algorithm::PcfrPlus {
            order.extend([
                (0, false, Prediction),
                (1, false, Prediction),
                (v, true, Prediction),
            ]);
        }
    }
    order
}

impl Block {
    fn store(self, solver: &Solver, p: usize, free: bool) -> Option<&Store> {
        let (regrets, strat, preds) = solver.arenas(p, free);
        match self {
            Self::Regrets => Some(regrets),
            Self::Strategy => Some(strat),
            Self::Prediction => preds.or_else(|| solver.preds.as_deref().map(|b| &b[p])),
        }
    }
}

fn write_zeros(w: &mut impl Write, count: u64) -> Result<(), String> {
    w.write_all(&count.to_le_bytes())
        .map_err(|e| e.to_string())?;
    const CHUNK_FLOATS: usize = 2048;
    let zeros = [0u8; CHUNK_FLOATS * 4];
    let mut rem = count;
    while rem > 0 {
        let take = rem.min(CHUNK_FLOATS as u64) as usize;
        w.write_all(&zeros[..take * 4]).map_err(|e| e.to_string())?;
        rem -= take as u64;
    }
    Ok(())
}

// Both save formats use length-prefixed raw f32 slices. Always compare the
// full u64 length against the rebuilt tree before reading any data.
pub(crate) fn write_slice(w: &mut impl Write, slice: &[f32]) -> Result<(), String> {
    w.write_all(&(slice.len() as u64).to_le_bytes())
        .map_err(|e| e.to_string())?;
    // SAFETY: all bytes of an f32 are initialized.
    let bytes =
        unsafe { std::slice::from_raw_parts(slice.as_ptr().cast(), std::mem::size_of_val(slice)) };
    w.write_all(bytes).map_err(|e| e.to_string())
}

fn check_len(r: &mut impl Read, expected: u64) -> Result<(), String> {
    let mut len = [0; 8];
    r.read_exact(&mut len)
        .map_err(|_| "file truncated (missing arena)")?;
    let len = u64::from_le_bytes(len);
    if len != expected {
        return Err(format!(
            "arena size mismatch: file {len}, expected {expected} (tree config changed?)"
        ));
    }
    Ok(())
}

pub(crate) fn read_slice(r: &mut impl Read, into: &mut [f32]) -> Result<(), String> {
    check_len(r, into.len() as u64)?;
    read_floats(r, into)
}

fn read_floats(r: &mut impl Read, into: &mut [f32]) -> Result<(), String> {
    // SAFETY: exclusive access, and every bit pattern is a valid f32.
    let bytes = unsafe {
        std::slice::from_raw_parts_mut(into.as_mut_ptr().cast(), std::mem::size_of_val(into))
    };
    r.read_exact(bytes).map_err(|e| e.to_string())
}

pub(crate) fn validate_rnr_values(values: &[f32], strategy: bool) -> Result<(), String> {
    if values
        .iter()
        .any(|&v| !v.is_finite() || (strategy && v < 0.0))
    {
        return Err("invalid value in RNR arena".into());
    }
    Ok(())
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
/// [`SavedSolve::open`] runs this while the old session still exists.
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
        let magic = if rnr.is_some() {
            MAGIC_RNR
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
            rnr,
        };
        let hjson = serde_json::to_string(&header).map_err(|e| e.to_string())?;
        w.write_all(hjson.as_bytes()).map_err(|e| e.to_string())?;
        w.write_all(b"\n").map_err(|e| e.to_string())?;
        for (p, free, block) in blocks(rnr, self.algo) {
            match block.store(self, p, free) {
                Some(Store::F32(b)) => write_slice(&mut w, b.as_slice())?,
                Some(store) => write_slice(&mut w, &self.arena_to_f32(store, p))?,
                None => write_zeros(&mut w, self.spot.tree.data_size[p])?,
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
        SavedSolve::open(path, |_| None)?.load(storage)
    }
}

/// A checked save with its tree but no solver arenas. The server sizes this
/// before giving up a live session. Keep the same open file and tree for
/// the actual load so a replacement at the same path cannot skip the check.
pub struct SavedSolve {
    reader: BufReader<File>,
    header: Header,
    spot: Spot,
    algo: Algorithm,
}

impl SavedSolve {
    pub fn open(
        path: &str,
        node_limit: impl FnOnce(&SpotConfig) -> Option<usize>,
    ) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        let file_len = file.metadata().map_err(|e| e.to_string())?.len();
        let mut r = BufReader::new(file);
        let mut magic = [0u8; 10];
        r.read_exact(&mut magic).map_err(|e| e.to_string())?;
        if magic != MAGIC && magic != MAGIC_ICM && magic != MAGIC_SIDE_GAME && magic != MAGIC_RNR {
            return Err("not a solver save file".to_string());
        }
        let mut header_line = Vec::new();
        r.read_until(b'\n', &mut header_line)
            .map_err(|e| e.to_string())?;
        if header_line.last() != Some(&b'\n') {
            return Err("file truncated (unterminated header)".into());
        }
        let header: Header =
            serde_json::from_slice(&header_line).map_err(|e| format!("bad header: {e}"))?;
        if (magic == MAGIC_RNR) != header.rnr.is_some() {
            return Err("bad header: trust games require GTOSOLVE5 and the read settings".into());
        }
        let algo = Algorithm::parse(header.algo.as_deref().unwrap_or("dcfr"))
            .map_err(|e| format!("bad header: {e}"))?;
        // Lenient: a saved config may carry sizing quirks the pre-validation
        // builder silently dropped; the arenas match that dropped-size tree,
        // so the rebuild must reproduce it rather than reject the config.
        // a save without the shape switch predates the check-through fix:
        // rebuild the tree the way it was built, or the arenas won't line up
        let mut config = header.config.clone();
        config
            .tree
            .carry_aggressor_through_checks
            .get_or_insert(true);
        let limit = node_limit(&config);
        let spot = Spot::new_lenient_with_limit(config, limit)?;
        // Refuse malformed lock entries here, while no state depends on them:
        // installed unchecked they would panic at the first query instead.
        validate_locks(&spot, &header.locks).map_err(|e| format!("bad lock section: {e}"))?;
        validate_lock_labels(&spot, &header.locks, &header.lock_labels)
            .map_err(|e| format!("bad lock_labels section: {e}"))?;
        if let Some(read) = header.rnr {
            validate_trust(read.trust)?;
            // At 100% postflop the free type is off and the save is plain.
            if read.trust == 1.0 || read.villain >= 2 {
                return Err("bad RNR header: expected trust below 1 and player 0 or 1".into());
            }
            let mut seen = std::collections::HashSet::new();
            if header.locks.iter().any(|(idx, _)| !seen.insert(*idx)) {
                return Err("duplicate lock in RNR save".into());
            }
            seen.clear();
            let mut found = false;
            for (idx, label) in &header.lock_labels {
                if !seen.insert(*idx) {
                    return Err(format!("duplicate lock label at node {idx}"));
                }
                if label.starts_with(PROFILE_LABEL) {
                    if spot.tree.nodes[*idx as usize].player as usize != read.villain {
                        return Err("RNR villain does not match the profile locks".into());
                    }
                    found = true;
                }
            }
            if !found {
                return Err("RNR save has no profile locks".into());
            }
        }

        let start = r.stream_position().map_err(|e| e.to_string())?;
        let mut pos = start;
        for (p, free, block) in blocks(header.rnr, algo) {
            let len = spot.tree.data_size[p];
            check_len(&mut r, len)?;
            pos += 8 + len * 4;
            if pos > file_len {
                return Err(format!(
                    "file truncated ({file_len} bytes, arenas need {pos})"
                ));
            }
            if free || matches!(block, Block::Prediction) {
                // Check the extra blocks before dropping the live session.
                // No file-supplied length controls an allocation.
                let mut chunk = [0f32; 2048];
                let mut remaining = len;
                while remaining != 0 {
                    let n = remaining.min(chunk.len() as u64) as usize;
                    read_floats(&mut r, &mut chunk[..n])?;
                    validate_rnr_values(&chunk[..n], matches!(block, Block::Strategy))?;
                    remaining -= n as u64;
                }
            } else {
                r.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
            }
        }
        if header.rnr.is_some() && pos != file_len {
            return Err("unexpected trailing data in RNR save".into());
        }
        r.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
        Ok(Self {
            reader: r,
            header,
            spot,
            algo,
        })
    }

    /// Includes the actual profiled player's blocks, which can be much
    /// larger than half the two players' data, and each per-node scale.
    pub fn arena_bytes_for(&self, storage: Storage) -> u64 {
        blocks(self.header.rnr, self.algo)
            .into_iter()
            .map(|(p, _, _)| {
                let len = self.spot.tree.data_size[p];
                match storage {
                    Storage::F32 => len * 4,
                    Storage::Compressed => len * 2 + self.spot.tree.nodes.len() as u64 * 4,
                }
            })
            .sum()
    }

    pub fn staging_bytes_for(&self, storage: Storage) -> u64 {
        match storage {
            Storage::F32 => 0,
            Storage::Compressed => self.spot.tree.data_size.into_iter().max().unwrap() * 4,
        }
    }

    pub fn tree_bytes(&self) -> u64 {
        self.spot.tree_bytes()
    }

    pub fn load(self, storage: Storage) -> Result<Solver, String> {
        let Self {
            reader: mut r,
            header,
            spot,
            algo,
        } = self;
        let mut solver = Solver::with_storage(Arc::new(spot), storage);
        solver.iteration = header.iteration;
        solver.algo = algo;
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
        if !solver.locks.is_empty() {
            // sibling branches must re-materialize the locked sigmas
            solver.mark_sym_dirty();
        }
        if let Some(read) = header.rnr {
            solver.trust = Some(read.trust);
            if algo == Algorithm::PcfrPlus {
                solver.ensure_preds();
            }
            solver.sync_free_arenas(Some(read));
        }
        for (p, free, block) in blocks(header.rnr, algo) {
            let len = solver.spot.tree.data_size[p] as usize;
            let store = block
                .store(&solver, p, free)
                .expect("loaded arenas prepared");
            if let Store::F32(b) = store {
                // This solver is still private to the loader. Read directly
                // into its arena; an incomplete read drops the whole solver.
                // No extra full-size allocation or copy is needed for f32.
                read_slice(&mut r, unsafe { b.slice(0, len) })?;
                continue;
            }
            let mut buf = vec![0f32; len];
            read_slice(&mut r, &mut buf)?;
            let nh = solver.spot.hands[p].len();
            for (idx, node) in solver.spot.tree.nodes.iter().enumerate() {
                if node.kind == KIND_ACTION && node.player as usize == p {
                    let n = node.num_children as usize * nh;
                    let off = node.data_offset as usize;
                    unsafe {
                        store.write_f32(idx as u32, node.data_offset, n, &buf[off..off + n]);
                    }
                }
            }
        }
        Ok(solver)
    }
}
