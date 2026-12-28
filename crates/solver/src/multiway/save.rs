//! Save/load of three-player solves: a magic line, a JSON header line, then
//! each player's regrets and strategy sums as raw little-endian f32 (always
//! full precision, whatever the in-RAM storage).

use std::{
    fs::File,
    io::{BufRead, BufReader, BufWriter, Read, Seek, Write},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use super::{
    game::{MwSpot, MwSpotConfig},
    locks::check_lock_symmetry,
    solver::MwSolver,
    tree::{KIND_ACTION, NP},
};
use crate::{cfr::Algorithm, store::Storage};

const MAGIC: &str = "GTOMW1";
/// Tournament (ICM) saves: older binaries refuse them.
const MAGIC_ICM: &str = "GTOMW2";
/// Saves of a cash game with a side game: older binaries would drop it.
const MAGIC_SIDE_GAME: &str = "GTOMW3";
/// Saves carrying node locks or explicit isomorphism settings: older binaries
/// would silently drop the locks or solve with the wrong symmetry mode.
const MAGIC_LOCKS: &str = "GTOMW4";

fn known(line: &str) -> bool {
    [MAGIC, MAGIC_ICM, MAGIC_SIDE_GAME, MAGIC_LOCKS].contains(&line.trim_end())
}

/// Maximum JSON header line size read from a `.gtomw` file (128 MiB).
const MAX_HEADER_BYTES: u64 = 128 << 20;

#[derive(Deserialize)]
struct BoardConfigSummary {
    board: String,
}

/// Lightweight save metadata for listing files without allocating lock matrices.
#[derive(Deserialize)]
pub struct MwSaveSummary {
    config: BoardConfigSummary,
    pub iteration: u32,
    #[serde(default)]
    pub exploit_pct_pot: Option<f64>,
    #[serde(default)]
    pub locks_moved: Option<bool>,
}

impl MwSaveSummary {
    pub fn board(&self) -> &str {
        &self.config.board
    }

    /// Measured exploitability, suppressed when locks moved since the last solve.
    pub fn effective_exploit_pct(&self) -> Option<f64> {
        if self.locks_moved == Some(true) {
            None
        } else {
            self.exploit_pct_pot
        }
    }
}

/// Conservative in-memory byte estimate for lock matrices, labels, and
/// `HashMap`/`Vec`/`String` collection overhead (including any missing labels
/// backfilled from node paths on load).
pub fn lock_bytes(hdr: &MwSaveHeader) -> u64 {
    const MAP_ENTRY_OVERHEAD: u64 = 64;
    const BACKFILL_LABEL_EST: u64 = 128;
    let sig: u64 = hdr
        .locks
        .iter()
        .map(|(_, v)| MAP_ENTRY_OVERHEAD + (v.len() as u64) * 4)
        .sum();
    let lbl: u64 = hdr
        .lock_labels
        .iter()
        .map(|(_, s)| MAP_ENTRY_OVERHEAD + s.len() as u64)
        .sum();
    let populated_labels = hdr
        .lock_labels
        .iter()
        .filter(|(_, s)| !s.is_empty())
        .count();
    let missing_labels = hdr.locks.len().saturating_sub(populated_labels) as u64;
    sig + lbl + missing_labels * (MAP_ENTRY_OVERHEAD + BACKFILL_LABEL_EST)
}

#[derive(Serialize, Deserialize)]
pub struct MwSaveHeader {
    pub config: MwSpotConfig,
    pub iteration: u32,
    #[serde(default)]
    pub algo: Option<String>,
    #[serde(default)]
    pub exploit_pct_pot: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_isomorphism: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locks: Vec<(u32, Vec<f32>)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lock_labels: Vec<(u32, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locks_moved: Option<bool>,
}

/// Validate saved 3-way lock entries against the rebuilt [`MwSpot`]: node
/// bounds, action kind, exact `na * nh` length, finite non-negative per-hand
/// probability distributions, no duplicate keys, and (when `use_isomorphism`
/// is on) canonical branch + suit-symmetry invariance.
pub fn validate_locks(
    spot: &MwSpot,
    locks: &[(u32, Vec<f32>)],
    use_isomorphism: bool,
) -> Result<(), String> {
    let mut seen = std::collections::HashSet::with_capacity(locks.len());
    for (idx, sigma) in locks {
        if !seen.insert(*idx) {
            return Err(format!("lock at node {idx}: duplicate lock entry"));
        }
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
        if let Some(v) = sigma
            .iter()
            .find(|v| !v.is_finite() || **v < 0.0 || **v > 1.0 + 1e-5)
        {
            return Err(format!(
                "lock at node {idx}: invalid frequency {v} (must be finite and in [0, 1])"
            ));
        }
        for i in 0..nh {
            let sum: f64 = (0..na).map(|a| sigma[a * nh + i] as f64).sum();
            if (sum - 1.0).abs() > 1e-3 {
                return Err(format!(
                    "lock at node {idx}: hand {i} frequencies sum to {sum:.6} (expected 1.0)"
                ));
            }
        }
        if use_isomorphism {
            check_lock_symmetry(spot, *idx, sigma)?;
        }
    }
    Ok(())
}

/// Validate saved `lock_labels` entries against `spot` and the validated
/// `locks` slice.
pub fn validate_lock_labels(
    spot: &MwSpot,
    locks: &[(u32, Vec<f32>)],
    lock_labels: &[(u32, String)],
) -> Result<(), String> {
    if lock_labels.is_empty() {
        return Ok(());
    }
    let locked: std::collections::HashSet<u32> = locks.iter().map(|(idx, _)| *idx).collect();
    let mut seen = std::collections::HashSet::with_capacity(lock_labels.len());
    for (idx, _) in lock_labels {
        if !seen.insert(*idx) {
            return Err(format!("lock label at node {idx}: duplicate label entry"));
        }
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

/// Writes `s` (call `ensure_symmetric` first when it uses isomorphism).
pub fn save(s: &MwSolver, exploit_pct_pot: Option<f64>, w: impl Write) -> Result<(), String> {
    let mut w = BufWriter::new(w);
    let mut locks: Vec<(u32, Vec<f32>)> = s.locks.iter().map(|(k, v)| (*k, v.clone())).collect();
    locks.sort_unstable_by_key(|(idx, _)| *idx);
    let mut lock_labels: Vec<(u32, String)> =
        s.lock_labels.iter().map(|(k, v)| (*k, v.clone())).collect();
    lock_labels.sort_unstable_by_key(|(idx, _)| *idx);
    let has_lock_header = !locks.is_empty() || !s.use_isomorphism;
    let exploit_pct_pot = if s.locks_moved() {
        None
    } else {
        exploit_pct_pot
    };
    let mut config = s.spot.config.clone();
    config.tree.old_unequal_stacks.get_or_insert(false);
    config.tree.old_chip_limit.get_or_insert(false);
    let hdr = MwSaveHeader {
        config,
        iteration: s.iteration,
        algo: Some(s.algo.name().into()),
        exploit_pct_pot,
        use_isomorphism: has_lock_header.then_some(s.use_isomorphism),
        locks,
        lock_labels,
        locks_moved: s.locks_moved().then_some(true),
    };
    let hdr_json = serde_json::to_string(&hdr).map_err(|e| e.to_string())?;
    // Enforce the same MAX_HEADER_BYTES limit on write (including trailing '\n')
    // so save() can never emit a file its own loader would reject.
    if hdr_json.len() as u64 + 1 > MAX_HEADER_BYTES {
        return Err(format!(
            "save header with locks is too large ({:.1} MiB, limit {:.0} MiB); remove some locks and try again",
            (hdr_json.len() as f64 + 1.0) / (1024.0 * 1024.0),
            MAX_HEADER_BYTES as f64 / (1024.0 * 1024.0),
        ));
    }
    let io = |e: std::io::Error| e.to_string();
    let magic = if has_lock_header {
        MAGIC_LOCKS
    } else if s.spot.config.tree.icm.is_some() {
        MAGIC_ICM
    } else if s.spot.config.tree.side_gains.is_some() {
        MAGIC_SIDE_GAME
    } else {
        MAGIC
    };
    writeln!(w, "{magic}").map_err(io)?;
    writeln!(w, "{hdr_json}").map_err(io)?;
    let spot = &*s.spot;
    let mut buf = Vec::new();
    for p in 0..NP {
        let nh = spot.hands[p].len();
        for store in [&s.regrets[p], &s.strat[p]] {
            for (i, n) in spot.tree.nodes.iter().enumerate() {
                if n.kind != KIND_ACTION || n.player as usize != p {
                    continue;
                }
                let k = n.num_children as usize * nh;
                buf.resize(k, 0f32);
                unsafe { store.read_f32(i as u32, n.data_offset, k, &mut buf) };
                for v in &buf {
                    w.write_all(&v.to_le_bytes()).map_err(io)?;
                }
            }
        }
    }
    w.flush().map_err(io)
}

/// Reads just the header (cheap; for listings).
pub fn peek(r: impl Read) -> Result<MwSaveHeader, String> {
    read_head(&mut BufReader::new(r))
}

/// Reads only listing metadata (board, iteration, exploitability) without
/// deserializing lock matrices.
pub fn peek_summary(r: impl Read) -> Result<MwSaveSummary, String> {
    let mut r = BufReader::new(r);
    let line = read_header_line(&mut r)?;
    serde_json::from_str(&line).map_err(|e| format!("bad save header: {e}"))
}

/// Reads the header and sees by the length of the file that all the numbers of
/// its tree are there: of a flop they are gigabytes. For the moment before the
/// loaded spot is dropped for it, so it hands back that tree as well.
pub fn check(file: &File, max_nodes: Option<usize>) -> Result<(MwSaveHeader, MwSpot), String> {
    let io = |e: std::io::Error| e.to_string();
    let mut r = BufReader::new(file);
    let hdr = read_head(&mut r)?;
    let spot = MwSpot::new_with_limit(hdr.config.clone(), max_nodes)?;
    let use_iso = hdr.use_isomorphism.unwrap_or(true);
    validate_locks(&spot, &hdr.locks, use_iso).map_err(|e| format!("bad lock section: {e}"))?;
    validate_lock_labels(&spot, &hdr.locks, &hdr.lock_labels)
        .map_err(|e| format!("bad lock_labels section: {e}"))?;
    let end = file.metadata().map_err(io)?.len();
    let rest = end.saturating_sub(r.stream_position().map_err(io)?);
    // regrets and strategy sums, four bytes each
    match rest.cmp(&(8 * spot.tree.data_size.iter().sum::<u64>())) {
        std::cmp::Ordering::Less => Err("the save is cut short".into()),
        std::cmp::Ordering::Equal => Ok((hdr, spot)),
        std::cmp::Ordering::Greater => {
            Err("the save does not fit its tree (tree config changed?)".into())
        }
    }
}

fn read_header_line(r: &mut impl BufRead) -> Result<String, String> {
    let mut line = String::new();
    let n = r.take(64).read_line(&mut line).map_err(|e| e.to_string())?;
    if n == 0 || !line.ends_with('\n') || !known(&line) {
        return Err("not a three-player save".into());
    }
    line.clear();
    let n = r
        .take(MAX_HEADER_BYTES + 1)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    if n == 0 || !line.ends_with('\n') || n as u64 > MAX_HEADER_BYTES {
        return Err("save header exceeds maximum allowed size or is truncated".into());
    }
    Ok(line)
}

fn read_head(r: &mut impl BufRead) -> Result<MwSaveHeader, String> {
    let line = read_header_line(r)?;
    let mut hdr: MwSaveHeader =
        serde_json::from_str(&line).map_err(|e| format!("bad save header: {e}"))?;
    // a save that does not say was built the old way (see the fields)
    hdr.config.tree.old_unequal_stacks.get_or_insert(true);
    hdr.config.tree.old_chip_limit.get_or_insert(true);
    Ok(hdr)
}

pub fn load(r: impl Read, storage: Storage) -> Result<(MwSolver, MwSaveHeader), String> {
    load_with_limit(r, storage, None)
}

/// Loads a saved 3-way solve, enforcing an optional tree-node limit.
/// Lock matrices and labels are moved from the returned header into the
/// returned [`MwSolver`] to avoid duplicating large lock buffers in memory.
pub fn load_with_limit(
    r: impl Read,
    storage: Storage,
    max_nodes: Option<usize>,
) -> Result<(MwSolver, MwSaveHeader), String> {
    let mut r = BufReader::new(r);
    let mut hdr = read_head(&mut r)?;
    let algo = match &hdr.algo {
        Some(a) => Algorithm::parse(a)?,
        None => Algorithm::Dcfr,
    };
    let spot = Arc::new(MwSpot::new_with_limit(hdr.config.clone(), max_nodes)?);
    let use_iso = hdr.use_isomorphism.unwrap_or(true);
    validate_locks(&spot, &hdr.locks, use_iso).map_err(|e| format!("bad lock section: {e}"))?;
    validate_lock_labels(&spot, &hdr.locks, &hdr.lock_labels)
        .map_err(|e| format!("bad lock_labels section: {e}"))?;
    let mut s = MwSolver::new(spot.clone(), storage);
    s.iteration = hdr.iteration;
    s.algo = algo;
    s.use_isomorphism = use_iso;
    for (idx, mut sigma) in std::mem::take(&mut hdr.locks) {
        let node = &spot.tree.nodes[idx as usize];
        let p = node.player as usize;
        let na = node.num_children as usize;
        let nh = spot.hands[p].len();
        // Normalize small rounding drift to exact [0, 1] probability vectors.
        for i in 0..nh {
            let mut sum = 0.0f64;
            for a in 0..na {
                let v = sigma[a * nh + i].clamp(0.0, 1.0);
                sigma[a * nh + i] = v;
                sum += v as f64;
            }
            if sum > 0.0 {
                for a in 0..na {
                    sigma[a * nh + i] = (sigma[a * nh + i] as f64 / sum) as f32;
                }
            }
        }
        if use_iso {
            let mut dealt = super::solver::Dealt::default();
            if let Some(path) = super::locks::path_to_node_in(&spot.tree, idx) {
                for step in &path {
                    if let crate::query::PathStep::Card { card } = step {
                        if let Ok(c) = crate::cards::card_from_str(card) {
                            dealt = dealt.push(c);
                        }
                    }
                }
            }
            s.symmetrize_lock(p, dealt, na, &mut sigma);
        }
        s.locks.insert(idx, sigma);
    }
    s.lock_labels = std::mem::take(&mut hdr.lock_labels).into_iter().collect();
    // Backfill any missing labels from the node path so loaded locks always
    // appear in `/api/mw/locks` and discard prompts.
    for &idx in s.locks.keys() {
        if !s.lock_labels.get(&idx).is_some_and(|l| !l.is_empty()) {
            if let Some(path) = s.path_to_node(idx) {
                if let Ok(desc) = s.path_description(&path) {
                    s.lock_labels.insert(idx, desc);
                }
            }
        }
    }
    s.locks_moved = hdr.locks_moved.unwrap_or(false);
    if s.locks_moved {
        hdr.exploit_pct_pot = None;
    }
    let mut bytes = Vec::new();
    let mut buf = Vec::new();
    for p in 0..NP {
        let nh = spot.hands[p].len();
        for which in 0..2 {
            for (i, n) in spot.tree.nodes.iter().enumerate() {
                if n.kind != KIND_ACTION || n.player as usize != p {
                    continue;
                }
                let k = n.num_children as usize * nh;
                bytes.resize(k * 4, 0u8);
                r.read_exact(&mut bytes)
                    .map_err(|e| format!("truncated save: {e}"))?;
                buf.clear();
                buf.extend(
                    bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
                );
                let store = if which == 0 {
                    &s.regrets[p]
                } else {
                    &s.strat[p]
                };
                unsafe { store.write_f32(i as u32, n.data_offset, k, &buf) };
            }
        }
    }
    let mut extra = [0u8; 1];
    if r.read(&mut extra).map_err(|e| e.to_string())? != 0 {
        return Err("corrupt save: trailing bytes after arena data".into());
    }
    if !s.locks.is_empty() {
        // Sibling branches must re-materialize locked sigmas on ensure_symmetric.
        s.mark_sym_dirty();
    }
    Ok((s, hdr))
}
