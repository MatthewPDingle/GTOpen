//! Save/load of three-player solves: a magic line, a JSON header line, then
//! one of two things.
//!
//! * `save`: each player's regrets and strategy sums as raw little-endian f32
//!   (always full precision, whatever the in-RAM storage).
//! * `save_small`: how often each hand takes each action, packed (`pack.rs`).
//!   This is what the app writes; see `save.rs` of the two-player engine.

use std::{
    io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use super::{
    game::{MwSpot, MwSpotConfig},
    locks::check_lock_symmetry,
    solver::MwSolver,
    tree::{KIND_ACTION, KIND_CHANCE, NP},
};
use crate::{
    cfr::Algorithm,
    game::HandInfo,
    pack::{self, PackedSolve, Step},
    store::Storage,
    tree::SENTINEL,
};

const MAGIC: &str = "GTOMW1";
/// Tournament (ICM) saves: older binaries refuse them.
const MAGIC_ICM: &str = "GTOMW2";
/// Saves of a cash game with a side game: older binaries would drop it.
const MAGIC_SIDE_GAME: &str = "GTOMW3";
/// Saves carrying node locks or explicit isomorphism settings: older binaries
/// would silently drop the locks or solve with the wrong symmetry mode.
const MAGIC_LOCKS: &str = "GTOMW4";
/// Small saves, and small saves of a cash game with a side game, whatever else
/// is in them. Letters, as with two players (`crate::save`).
const MAGIC_SMALL: &str = "GTOMWP";
const MAGIC_SIDE_GAME_SMALL: &str = "GTOMWS";

fn known(line: &str) -> bool {
    let full = [MAGIC, MAGIC_ICM, MAGIC_SIDE_GAME, MAGIC_LOCKS];
    full.contains(&line.trim_end()) || is_small(line)
}

fn is_small(line: &str) -> bool {
    [MAGIC_SMALL, MAGIC_SIDE_GAME_SMALL].contains(&line.trim_end())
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
    /// Nodes of the tree and numbers held for each player (small saves).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<[u64; 4]>,
    /// Whether a small save says how large each hand's regrets are. Those of
    /// the fork say it of groups of hands (`pack::Holds`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    regret_sizes: Option<bool>,
    #[serde(default, skip_serializing)]
    rules: Option<ForkRules>,
}

/// What the small saves of the fork gag0712/GTOpen say in place of the switches
/// for old saves in `MwTreeConfig`: `true` for a tree built as today. The first
/// goes with `old_unequal_stacks`, the second with `old_chip_limit`.
#[derive(Deserialize)]
struct ForkRules {
    threshold_of_stake: bool,
    #[serde(default)]
    growing_limit: bool,
}

fn shape(spot: &MwSpot) -> [u64; 4] {
    let [a, b, c] = spot.tree.data_size;
    [spot.tree.nodes.len() as u64, a, b, c]
}

/// A small save says what each hand does decision by decision, so its tree
/// must come out the same.
fn fits(small: bool, hdr: &MwSaveHeader, spot: &MwSpot) -> Result<(), String> {
    match small && hdr.shape != Some(shape(spot)) {
        true => Err("the save does not fit its tree (tree config changed?)".into()),
        false => Ok(()),
    }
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

fn header(s: &MwSolver, exploit_pct_pot: Option<f64>) -> MwSaveHeader {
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
    MwSaveHeader {
        config,
        iteration: s.iteration,
        algo: Some(s.algo.name().into()),
        exploit_pct_pot,
        use_isomorphism: has_lock_header.then_some(s.use_isomorphism),
        locks,
        lock_labels,
        locks_moved: s.locks_moved().then_some(true),
        shape: None,
        regret_sizes: None,
        rules: None,
    }
}

/// The two lines a save starts with.
fn write_head(w: &mut impl Write, magic: &str, hdr: &MwSaveHeader) -> Result<(), String> {
    let hdr_json = serde_json::to_string(hdr).map_err(|e| e.to_string())?;
    // Enforce the same MAX_HEADER_BYTES limit on write (including trailing '\n')
    // so save() can never emit a file its own loader would reject.
    if hdr_json.len() as u64 + 1 > MAX_HEADER_BYTES {
        return Err(format!(
            "save header with locks is too large ({:.1} MiB, limit {:.0} MiB); remove some locks and try again",
            (hdr_json.len() as f64 + 1.0) / (1024.0 * 1024.0),
            MAX_HEADER_BYTES as f64 / (1024.0 * 1024.0),
        ));
    }
    writeln!(w, "{magic}\n{hdr_json}").map_err(|e| e.to_string())
}

/// Writes `s` in the small kind (no `ensure_symmetric` needed: it holds the
/// branches the solver walks and no others).
pub fn save_small(s: &MwSolver, exploit_pct_pot: Option<f64>, w: impl Write) -> Result<(), String> {
    let mut w = BufWriter::new(w);
    let hdr = MwSaveHeader {
        shape: Some(shape(&s.spot)),
        regret_sizes: Some(true),
        ..header(s, exploit_pct_pot)
    };
    let magic = match s.spot.config.tree.side_gains {
        Some(_) => MAGIC_SIDE_GAME_SMALL,
        None => MAGIC_SMALL,
    };
    write_head(&mut w, magic, &hdr)?;
    // without traces (`pack.rs`): small saves for three players do not keep trace shares
    pack::write(s, s.algo, s.iteration, false, &mut w)?;
    w.flush().map_err(|e| e.to_string())
}

/// Writes `s` (call `ensure_symmetric` first when it uses isomorphism).
pub fn save(s: &MwSolver, exploit_pct_pot: Option<f64>, w: impl Write) -> Result<(), String> {
    let mut w = BufWriter::new(w);
    let io = |e: std::io::Error| e.to_string();
    let hdr = header(s, exploit_pct_pot);
    let magic = if hdr.use_isomorphism.is_some() {
        MAGIC_LOCKS
    } else if s.spot.config.tree.icm.is_some() {
        MAGIC_ICM
    } else if s.spot.config.tree.side_gains.is_some() {
        MAGIC_SIDE_GAME
    } else {
        MAGIC
    };
    write_head(&mut w, magic, &hdr)?;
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
    read_head(&mut BufReader::new(r)).map(|(_, hdr)| hdr)
}

/// Reads only listing metadata (board, iteration, exploitability) without
/// deserializing lock matrices.
pub fn peek_summary(r: impl Read) -> Result<MwSaveSummary, String> {
    let mut r = BufReader::new(r);
    let (_, line) = read_header_line(&mut r)?;
    serde_json::from_str(&line).map_err(|e| format!("bad save header: {e}"))
}

/// Reads the header and sees that the rest is whole and fits its tree: a small
/// save by its checksums and its `shape`, a full one by its length, for of a
/// flop it is gigabytes. For the moment before the loaded spot is dropped for
/// it, so it hands back the tree as well.
pub fn check(
    r: impl Read + Seek,
    max_nodes: Option<usize>,
) -> Result<(MwSaveHeader, MwSpot), String> {
    let io = |e: std::io::Error| e.to_string();
    let mut r = BufReader::new(r);
    let (small, hdr) = read_head(&mut r)?;
    let spot = MwSpot::new_with_limit(hdr.config.clone(), max_nodes)?;
    fits(small, &hdr, &spot)?;
    let use_iso = hdr.use_isomorphism.unwrap_or(true);
    validate_locks(&spot, &hdr.locks, use_iso).map_err(|e| format!("bad lock section: {e}"))?;
    validate_lock_labels(&spot, &hdr.locks, &hdr.lock_labels)
        .map_err(|e| format!("bad lock_labels section: {e}"))?;
    if small {
        pack::check(&mut r, 1)?;
        return Ok((hdr, spot));
    }
    let at = r.stream_position().map_err(io)?;
    let rest = r.seek(SeekFrom::End(0)).map_err(io)?.saturating_sub(at);
    // regrets and strategy sums, four bytes each
    match rest.cmp(&(8 * spot.tree.data_size.iter().sum::<u64>())) {
        std::cmp::Ordering::Less => Err("the save is cut short".into()),
        std::cmp::Ordering::Equal => Ok((hdr, spot)),
        std::cmp::Ordering::Greater => {
            Err("the save does not fit its tree (tree config changed?)".into())
        }
    }
}

/// The header line of a save; `true` for a small one.
fn read_header_line(r: &mut impl BufRead) -> Result<(bool, String), String> {
    let mut line = String::new();
    let n = r.take(64).read_line(&mut line).map_err(|e| e.to_string())?;
    if n == 0 || !line.ends_with('\n') || !known(&line) {
        return Err("not a three-player save".into());
    }
    let small = is_small(&line);
    line.clear();
    let n = r
        .take(MAX_HEADER_BYTES + 1)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    if n == 0 || !line.ends_with('\n') || n as u64 > MAX_HEADER_BYTES {
        return Err("save header exceeds maximum allowed size or is truncated".into());
    }
    Ok((small, line))
}

/// The header; `true` for a small save.
fn read_head(r: &mut impl BufRead) -> Result<(bool, MwSaveHeader), String> {
    let (small, line) = read_header_line(r)?;
    let mut hdr: MwSaveHeader =
        serde_json::from_str(&line).map_err(|e| format!("bad save header: {e}"))?;
    // a save that does not say was built the old way (see the fields)
    let (old_stacks, old_limit) = match &hdr.rules {
        Some(rules) => (!rules.threshold_of_stake, !rules.growing_limit),
        None => (true, true),
    };
    hdr.config.tree.old_unequal_stacks.get_or_insert(old_stacks);
    hdr.config.tree.old_chip_limit.get_or_insert(old_limit);
    Ok((small, hdr))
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
    let (small, mut hdr) = read_head(&mut r)?;
    let algo = match &hdr.algo {
        Some(a) => Algorithm::parse(a)?,
        None => Algorithm::Dcfr,
    };
    let spot = Arc::new(MwSpot::new_with_limit(hdr.config.clone(), max_nodes)?);
    fits(small, &hdr, &spot)?;
    let use_iso = hdr.use_isomorphism.unwrap_or(true);
    validate_locks(&spot, &hdr.locks, use_iso).map_err(|e| format!("bad lock section: {e}"))?;
    validate_lock_labels(&spot, &hdr.locks, &hdr.lock_labels)
        .map_err(|e| format!("bad lock_labels section: {e}"))?;
    let mut s = MwSolver::new(spot.clone(), storage);
    s.iteration = hdr.iteration;
    s.algo = algo;
    s.use_isomorphism = use_iso;
    for (idx, mut sigma) in std::mem::take(&mut hdr.locks) {
        if small {
            // as it was, to the last digit
            s.locks.insert(idx, sigma);
            continue;
        }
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
    if small {
        let holds = pack::Holds {
            traces: false,
            sizes: hdr.regret_sizes.unwrap_or(false),
        };
        pack::read(&s, s.algo, s.iteration, holds, &mut r)?;
        pack::at_end(&mut r)?;
        s.mark_sym_dirty();
        return Ok((s, hdr));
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

impl PackedSolve for MwSolver {
    fn hands(&self) -> &[Vec<HandInfo>] {
        &self.spot.hands
    }

    fn weights(&self) -> &[Vec<f32>] {
        &self.spot.weights
    }

    fn step(&self, node: u32) -> Step {
        let node = &self.spot.tree.nodes[node as usize];
        match node.kind {
            KIND_ACTION => Step::Decision {
                player: node.player as usize,
                actions: node.num_children as usize,
            },
            KIND_CHANCE => Step::Deal,
            _ => Step::End,
        }
    }

    fn after(&self, node: u32, a: usize) -> u32 {
        let tree = &self.spot.tree;
        tree.children[tree.nodes[node as usize].children_start as usize + a]
    }

    fn deals(&self, node: u32, dealt: &[u8]) -> Vec<(u8, u32)> {
        // the solver walks one card of each group that is alike by suit
        let swaps = match self.use_isomorphism {
            true => self.spot.perms_fixing(dealt),
            false => Vec::new(),
        };
        (0..52u8)
            .map(|c| (c, self.after(node, c as usize)))
            .filter(|&(c, child)| {
                child != SENTINEL && !dealt.contains(&c) && self.spot.card_rep(c, &swaps).0 == c
            })
            .collect()
    }

    fn to_come(&self) -> usize {
        5 - self.spot.board.len()
    }

    fn read(&self, node: u32, shares: &mut [f32], regrets: &mut [f32]) {
        let n = &self.spot.tree.nodes[node as usize];
        self.solved_strategy_into(node, shares);
        let store = &self.regrets[n.player as usize];
        // SAFETY: nothing writes the arenas while a save is made of them
        unsafe { store.read_f32(node, n.data_offset, regrets.len(), regrets) };
    }

    fn write(&self, node: u32, sums: &[f32], regrets: &[f32]) {
        let n = &self.spot.tree.nodes[node as usize];
        let p = n.player as usize;
        // SAFETY: every node is written once, and nodes share no entry
        unsafe {
            self.strat[p].write_f32(node, n.data_offset, sums.len(), sums);
            self.regrets[p].write_f32(node, n.data_offset, regrets.len(), regrets);
        }
    }

    fn lock(&self, node: u32) -> Option<&[f32]> {
        self.locks.get(&node).map(Vec::as_slice)
    }
}
