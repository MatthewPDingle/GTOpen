//! Save/load of three-player solves: a magic line, a JSON header line, then
//! one of two things.
//!
//! * `save`: each player's regrets and strategy sums as raw little-endian f32
//!   (always full precision, whatever the in-RAM storage).
//! * `save_small`: how often each hand takes each action, packed (`pack.rs`).
//!   This is what the app writes; see `save.rs` of the two-player engine.

use std::{
    collections::{HashMap, HashSet},
    io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    sync::{Arc, Mutex, PoisonError},
};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::{
    game::{MwSpot, MwSpotConfig},
    locks::{check_lock_symmetry, path_to_node_in},
    profile::check_model,
    solver::{Dealt, MwSolver},
    tree::{KIND_ACTION, KIND_CHANCE, NP},
};
use crate::{
    cards::{card_from_str, card_mask, permute_card},
    cfr::Algorithm,
    game::HandInfo,
    pack::{self, PackedSolve, Step},
    query::{PathStep, PlayerModel},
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
/// Saves where the players have different bet or raise sizes, whatever else is
/// in them: older binaries would show such a spot with the first player's sizes
/// for all three, and build it again that way. (5 to 8 were lines of the fork
/// gag0712/GTOpen.)
const MAGIC_SIZES: &str = "GTOMW9";
/// Small saves, and small saves of a cash game with a side game, whatever else
/// is in them. Letters, as with two players (`crate::save`).
const MAGIC_SMALL: &str = "GTOMWP";
const MAGIC_SIDE_GAME_SMALL: &str = "GTOMWS";
/// Small saves of today, of every kind of game: they also say how rare the
/// rarest actions are, which a player model put on later goes by, and pack the
/// play of the models that are on (`ModelPlay`).
const MAGIC_SMALL_MODELS: &str = "GTOMWT";
/// ... and those where the players have different sizes (`MAGIC_SIZES`).
const MAGIC_SMALL_SIZES: &str = "GTOMWM";
/// Small saves without river strategies, keeping exact flop & turn EVs
/// (river-entry CFVs) and solving individual rivers on demand when browsed.
const MAGIC_SMALL_NO_RIVERS: &str = "GTOMWN";

/// What a save holds behind its header.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Full,
    Small {
        /// How rare the rarest actions are, too (`pack::Holds`).
        traces: bool,
        /// River strategies omitted; river-entry CFVs stored instead.
        no_rivers: bool,
    },
}

fn kind(magic: &str) -> Option<Kind> {
    match magic.trim_end() {
        MAGIC | MAGIC_ICM | MAGIC_SIDE_GAME | MAGIC_LOCKS | MAGIC_SIZES => Some(Kind::Full),
        MAGIC_SMALL | MAGIC_SIDE_GAME_SMALL => Some(Kind::Small {
            traces: false,
            no_rivers: false,
        }),
        MAGIC_SMALL_MODELS | MAGIC_SMALL_SIZES => Some(Kind::Small {
            traces: true,
            no_rivers: false,
        }),
        MAGIC_SMALL_NO_RIVERS => Some(Kind::Small {
            traces: true,
            no_rivers: true,
        }),
        _ => None,
    }
}

/// Whether a file whose first line is `magic` is a three-player save this version reads.
pub fn known_magic(magic: &str) -> bool {
    kind(magic).is_some()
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
pub fn lock_bytes(hdr: &MwSaveHeader, spot: &MwSpot) -> u64 {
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
    let model = |&(idx, _): &(u32, u32)| {
        // (one that is not of this tree is refused elsewhere)
        let node = spot.tree.nodes.get(idx as usize);
        let len = node.map_or(0, |n| {
            n.num_children as usize * spot.hands.get(n.player as usize).map_or(0, Vec::len)
        });
        2 * MAP_ENTRY_OVERHEAD + BACKFILL_LABEL_EST + len as u64 * 4
    };
    let models: u64 = (hdr.models.iter()).flat_map(|m| &m.at).map(model).sum();
    sig + lbl + missing_labels * (MAP_ENTRY_OVERHEAD + BACKFILL_LABEL_EST) + models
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
    /// The locks of player models in a small save, whose play is packed. They
    /// are not in `locks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    models: Option<ModelLocks>,
    /// The stats behind the locks of each player's model, in either kind of
    /// save. Older ones have the exact locks but no read for a new bet size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reads: Option<[Option<PlayerModel>; NP]>,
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

/// The decisions that player models hold: tens of thousands on a turn, which
/// as text would take hundreds of megabytes.
#[derive(Default, Serialize, Deserialize)]
struct ModelLocks {
    labels: Vec<String>,
    /// Each node with the number of its label, in tree order.
    at: Vec<(u32, u32)>,
}

impl ModelLocks {
    fn of(s: &MwSolver) -> Option<ModelLocks> {
        let mut nodes: Vec<u32> = (s.locks.keys().copied())
            .filter(|&idx| s.is_profile_lock(idx))
            .collect();
        if nodes.is_empty() {
            return None;
        }
        nodes.sort_unstable();
        let mut models = ModelLocks::default();
        let mut known = HashMap::new();
        for idx in nodes {
            let label = &s.lock_labels[&idx];
            let number = *known.entry(label).or_insert_with(|| {
                models.labels.push(label.clone());
                models.labels.len() as u32 - 1
            });
            models.at.push((idx, number));
        }
        Some(models)
    }

    /// Whether these are decisions of `spot`, each once and with a label, and
    /// none of them among the user's `locks`.
    fn check(&self, spot: &MwSpot, locks: &[(u32, Vec<f32>)]) -> Result<(), String> {
        let own: HashSet<u32> = locks.iter().map(|(idx, _)| *idx).collect();
        let in_order = self.at.is_sorted_by(|a, b| a.0 < b.0);
        let fits = |&(idx, label): &(u32, u32)| {
            let node = spot.tree.nodes.get(idx as usize);
            node.is_some_and(|n| n.kind == KIND_ACTION)
                && (label as usize) < self.labels.len()
                && !own.contains(&idx)
        };
        match in_order && self.at.iter().all(fits) {
            true => Ok(()),
            false => Err("bad player models in the save".into()),
        }
    }
}

fn shape(spot: &MwSpot) -> [u64; 4] {
    let [a, b, c] = spot.tree.data_size;
    [spot.tree.nodes.len() as u64, a, b, c]
}

/// A small save says what each hand does decision by decision, so its tree
/// must come out the same.
fn fits(kind: Kind, hdr: &MwSaveHeader, spot: &MwSpot) -> Result<(), String> {
    if kind != Kind::Full && hdr.shape != Some(shape(spot)) {
        return Err("the save does not fit its tree (tree config changed?)".into());
    }
    match &hdr.models {
        Some(models) if kind != Kind::Full => models.check(spot, &hdr.locks),
        _ => Ok(()),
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

/// The header with all locks that `packed` does not hold.
fn header(s: &MwSolver, exploit_pct_pot: Option<f64>, packed: Option<ModelLocks>) -> MwSaveHeader {
    let here = |idx: &u32| packed.is_none() || !s.is_profile_lock(*idx);
    let mut locks: Vec<(u32, Vec<f32>)> = (s.locks.iter())
        .filter(|(idx, _)| here(idx))
        .map(|(k, v)| (*k, v.clone()))
        .collect();
    locks.sort_unstable_by_key(|(idx, _)| *idx);
    let mut lock_labels: Vec<(u32, String)> = (s.lock_labels.iter())
        .filter(|(idx, _)| here(idx))
        .map(|(k, v)| (*k, v.clone()))
        .collect();
    lock_labels.sort_unstable_by_key(|(idx, _)| *idx);
    let has_lock_header = !s.locks.is_empty() || !s.use_isomorphism;
    let exploit_pct_pot = if s.locks_moved() {
        None
    } else {
        exploit_pct_pot
    };
    let mut config = s.spot.config.clone();
    config.tree.old_unequal_stacks.get_or_insert(false);
    config.tree.old_chip_limit.get_or_insert(false);
    let reads: [Option<PlayerModel>; NP] =
        std::array::from_fn(|p| s.model_of(p).map(|model| PlayerModel::clone(model)));
    MwSaveHeader {
        config,
        iteration: s.iteration,
        algo: Some(s.algo.name().into()),
        exploit_pct_pot,
        use_isomorphism: has_lock_header.then_some(s.use_isomorphism),
        locks,
        lock_labels,
        locks_moved: s.locks_moved().then_some(true),
        models: packed,
        reads: reads.iter().any(Option::is_some).then_some(reads),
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
    let models = ModelLocks::of(s);
    let play = models.as_ref().map(|m| ModelPlay::new(s, m));
    let hdr = MwSaveHeader {
        shape: Some(shape(&s.spot)),
        regret_sizes: Some(true),
        ..header(s, exploit_pct_pot, models)
    };
    let magic = match s.spot.config.tree.shared_sizing() {
        Some(_) => MAGIC_SMALL_MODELS,
        None => MAGIC_SMALL_SIZES,
    };
    write_head(&mut w, magic, &hdr)?;
    if let Some(play) = play {
        play.save(&mut w)?;
    }
    pack::write(s, s.algo, s.iteration, true, &mut w)?;
    w.flush().map_err(|e| e.to_string())
}

/// Write a three-player `no_rivers` small save: flop & turn strategies are
/// packed via `pack.rs`, river strategies are omitted, and exact river-entry
/// CFVs are stored so flop & turn EVs stay instant and accurate while
/// individual rivers solve on demand when browsed.
///
/// For a river root (5 board cards already dealt), falls back to `save_small`.
pub fn save_small_no_rivers(
    s: &MwSolver,
    exploit_pct_pot: Option<f64>,
    w: impl Write,
) -> Result<(), String> {
    if s.spot.board.len() >= 5 {
        return save_small(s, exploit_pct_pot, w);
    }
    let mut w = BufWriter::new(w);
    let models = ModelLocks::of(s);
    let play = models.as_ref().map(|m| ModelPlay::new(s, m));
    let hdr = MwSaveHeader {
        shape: Some(shape(&s.spot)),
        regret_sizes: Some(true),
        ..header(s, exploit_pct_pot, models)
    };
    write_head(&mut w, MAGIC_SMALL_NO_RIVERS, &hdr)?;
    if let Some(play) = play {
        play.save(&mut w)?;
    }
    let holds = pack::Holds {
        traces: true,
        sizes: true,
        skip_last: true,
    };
    pack::write_with(s, s.algo, s.iteration, holds, &mut w)?;
    write_mw_river_cfvs(s, &mut w)?;
    w.flush().map_err(|e| e.to_string())
}

/// Writes `s` (call `ensure_symmetric` first when it uses isomorphism).
pub fn save(s: &MwSolver, exploit_pct_pot: Option<f64>, w: impl Write) -> Result<(), String> {
    let mut w = BufWriter::new(w);
    let io = |e: std::io::Error| e.to_string();
    let hdr = header(s, exploit_pct_pot, None);
    let magic = if s.spot.config.tree.shared_sizing().is_none() {
        MAGIC_SIZES
    } else if hdr.use_isomorphism.is_some() {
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
    let (kind, hdr) = read_head(&mut r)?;
    let spot = MwSpot::new_with_limit(hdr.config.clone(), max_nodes)?;
    fits(kind, &hdr, &spot)?;
    let use_iso = hdr.use_isomorphism.unwrap_or(true);
    validate_locks(&spot, &hdr.locks, use_iso).map_err(|e| format!("bad lock section: {e}"))?;
    validate_lock_labels(&spot, &hdr.locks, &hdr.lock_labels)
        .map_err(|e| format!("bad lock_labels section: {e}"))?;
    if let Kind::Small { no_rivers, .. } = kind {
        let extra = usize::from(no_rivers && spot.board.len() < 5);
        pack::check(&mut r, 1 + hdr.models.is_some() as usize + extra)?;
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

/// The header line of a save, with what comes behind it.
fn read_header_line(r: &mut impl BufRead) -> Result<(Kind, String), String> {
    let mut line = String::new();
    let n = r.take(64).read_line(&mut line).map_err(|e| e.to_string())?;
    let kind = kind(&line).filter(|_| n > 0 && line.ends_with('\n'));
    let kind = kind.ok_or("not a three-player save")?;
    line.clear();
    let n = r
        .take(MAX_HEADER_BYTES + 1)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    if n == 0 || !line.ends_with('\n') || n as u64 > MAX_HEADER_BYTES {
        return Err("save header exceeds maximum allowed size or is truncated".into());
    }
    Ok((kind, line))
}

/// The header, with what comes behind it.
fn read_head(r: &mut impl BufRead) -> Result<(Kind, MwSaveHeader), String> {
    let (kind, line) = read_header_line(r)?;
    let mut hdr: MwSaveHeader =
        serde_json::from_str(&line).map_err(|e| format!("bad save header: {e}"))?;
    for model in hdr.reads.iter().flatten().flatten() {
        check_model(model).map_err(|e| format!("bad save header: {e}"))?;
    }
    // a save that does not say was built the old way (see the fields)
    let (old_stacks, old_limit) = match &hdr.rules {
        Some(rules) => (!rules.threshold_of_stake, !rules.growing_limit),
        None => (true, true),
    };
    hdr.config.tree.old_unequal_stacks.get_or_insert(old_stacks);
    hdr.config.tree.old_chip_limit.get_or_insert(old_limit);
    Ok((kind, hdr))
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
    let (kind, mut hdr) = read_head(&mut r)?;
    let algo = match &hdr.algo {
        Some(a) => Algorithm::parse(a)?,
        None => Algorithm::Dcfr,
    };
    let spot = Arc::new(MwSpot::new_with_limit(hdr.config.clone(), max_nodes)?);
    fits(kind, &hdr, &spot)?;
    let use_iso = hdr.use_isomorphism.unwrap_or(true);
    validate_locks(&spot, &hdr.locks, use_iso).map_err(|e| format!("bad lock section: {e}"))?;
    validate_lock_labels(&spot, &hdr.locks, &hdr.lock_labels)
        .map_err(|e| format!("bad lock_labels section: {e}"))?;
    let mut s = MwSolver::new(spot.clone(), storage);
    s.iteration = hdr.iteration;
    s.algo = algo;
    s.use_isomorphism = use_iso;
    s.models = hdr
        .reads
        .take()
        .unwrap_or_default()
        .map(|m| m.map(Arc::new));
    for (idx, mut sigma) in std::mem::take(&mut hdr.locks) {
        if kind != Kind::Full {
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
            let dealt = dealt_before(&spot, idx);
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
    if let Kind::Small { traces, no_rivers } = kind {
        if let Some(models) = hdr.models.take() {
            let mut play = ModelPlay::new(&s, &models).load(&mut r)?;
            for (idx, label) in models.at {
                let mut sigma = (play.remove(&idx)).ok_or("the save does not fit its tree")?;
                let node = &spot.tree.nodes[idx as usize];
                let (p, na) = (node.player as usize, node.num_children as usize);
                s.symmetrize_lock(p, dealt_before(&spot, idx), na, &mut sigma);
                s.locks.insert(idx, sigma);
                let label = models.labels[label as usize].clone();
                s.lock_labels.insert(idx, label);
            }
        }
        let skip_river = no_rivers && spot.board.len() < 5;
        let holds = pack::Holds {
            traces,
            sizes: hdr.regret_sizes.unwrap_or(false),
            skip_last: skip_river,
        };
        pack::read(&s, s.algo, s.iteration, holds, &mut r)?;
        if skip_river {
            let cfvs = read_mw_river_cfvs(&s, &mut r)?;
            s.river_cfvs = Some(Arc::new(cfvs));
            s.no_rivers = true;
        }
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

    /// Not those of the models: their play is rounded in the file, and what
    /// writes it and what reads it have to go by the same numbers.
    fn lock(&self, node: u32) -> Option<&[f32]> {
        let lock = self.locks.get(&node)?;
        (!self.is_profile_lock(node)).then_some(lock)
    }
}

/// The play of the player models that are on, packed like a solve of its own.
struct ModelPlay<'a> {
    solver: &'a MwSolver,
    /// The decisions they hold, and whose those are.
    held: HashSet<u32>,
    players: [bool; NP],
    /// What was read of them.
    found: Mutex<Vec<(u32, Vec<f32>)>>,
}

impl<'a> ModelPlay<'a> {
    /// It has no rounds of its own: one stands for them.
    const ALGO: Algorithm = Algorithm::Dcfr;
    const ROUNDS: u32 = 1;

    fn new(solver: &'a MwSolver, models: &ModelLocks) -> ModelPlay<'a> {
        let held: HashSet<u32> = models.at.iter().map(|&(idx, _)| idx).collect();
        let mut players = [false; NP];
        for &idx in &held {
            players[solver.spot.tree.nodes[idx as usize].player as usize] = true;
        }
        ModelPlay {
            solver,
            held,
            players,
            found: Mutex::default(),
        }
    }

    fn save(&self, w: &mut impl Write) -> Result<(), String> {
        pack::write(self, Self::ALGO, Self::ROUNDS, false, w)
    }

    /// The locks in a file, by node.
    fn load(self, r: &mut impl Read) -> Result<HashMap<u32, Vec<f32>>, String> {
        let holds = pack::Holds {
            traces: false,
            sizes: true,
            skip_last: false,
        };
        pack::read(&self, Self::ALGO, Self::ROUNDS, holds, r)?;
        let found = self.found.into_inner();
        Ok(found
            .unwrap_or_else(PoisonError::into_inner)
            .into_iter()
            .collect())
    }
}

impl PackedSolve for ModelPlay<'_> {
    fn hands(&self) -> &[Vec<HandInfo>] {
        PackedSolve::hands(self.solver)
    }

    fn weights(&self) -> &[Vec<f32>] {
        PackedSolve::weights(self.solver)
    }

    fn step(&self, node: u32) -> Step {
        self.solver.step(node)
    }

    fn after(&self, node: u32, a: usize) -> u32 {
        self.solver.after(node, a)
    }

    fn deals(&self, node: u32, dealt: &[u8]) -> Vec<(u8, u32)> {
        self.solver.deals(node, dealt)
    }

    fn to_come(&self) -> usize {
        self.solver.to_come()
    }

    fn packs(&self, player: usize) -> bool {
        self.players[player]
    }

    fn read(&self, node: u32, shares: &mut [f32], _regrets: &mut [f32]) {
        match self.held.contains(&node) {
            true => shares.copy_from_slice(&self.solver.locks[&node]),
            // not theirs: every hand goes every way, so that what they do
            // further down is in the file whatever is played here
            false => {
                let actions = self.solver.spot.tree.nodes[node as usize].num_children;
                shares.fill(1.0 / actions as f32);
            }
        }
    }

    fn write(&self, node: u32, sums: &[f32], _regrets: &[f32]) {
        if !self.held.contains(&node) {
            return;
        }
        let actions = self.solver.spot.tree.nodes[node as usize].num_children as usize;
        let hands = sums.len() / actions;
        let mut lock = vec![1.0 / actions as f32; sums.len()];
        for h in 0..hands {
            let all: f32 = (h..sums.len()).step_by(hands).map(|i| sums[i]).sum();
            // (a hand that a dealt card rules out has no sums)
            if all > 0.0 {
                for i in (h..sums.len()).step_by(hands) {
                    lock[i] = sums[i] / all;
                }
            }
        }
        let mut found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
        found.push((node, lock));
    }

    fn lock(&self, _node: u32) -> Option<&[f32]> {
        None
    }
}

/// The cards dealt on the way to node `idx`.
fn dealt_before(spot: &MwSpot, idx: u32) -> Dealt {
    let path = path_to_node_in(&spot.tree, idx).unwrap_or_default();
    let card = |step: &PathStep| match step {
        PathStep::Card { card } => card_from_str(card).ok(),
        PathStep::Action { .. } => None,
    };
    (path.iter().filter_map(card)).fold(Dealt::default(), Dealt::push)
}

// ---------------------------------------------------------------------------
// Saved river-entry CFVs for three-player `no_rivers` small saves
// ---------------------------------------------------------------------------

/// Cached unnormalized CFVs at canonical river chance nodes (`board.len() + dealt == 4`)
/// so flop & turn EV queries stay exact and instant without river strategies.
#[derive(Default)]
pub(super) struct MwRiverCfvs {
    entries: HashMap<u32, [Vec<f32>; NP]>,
}

impl MwRiverCfvs {
    pub(super) fn get(&self, node_idx: u32) -> Option<&[Vec<f32>; NP]> {
        self.entries.get(&node_idx)
    }
}

struct MwRiverChanceJob {
    node_idx: u32,
    dealt: Dealt,
    reach: [Vec<f32>; NP],
}

fn collect_mw_river_jobs(
    s: &MwSolver,
    node_idx: u32,
    dealt: Dealt,
    reach: &[Vec<f32>; NP],
    out: &mut Vec<MwRiverChanceJob>,
) {
    let spot = &*s.spot;
    let node = &spot.tree.nodes[node_idx as usize];
    match node.kind {
        KIND_ACTION => {
            let p = node.player as usize;
            let na = node.num_children as usize;
            let nh = spot.hands[p].len();
            let mut sigma = vec![0f32; na * nh];
            s.average_strategy_into(node_idx, node, &mut sigma);
            for a in 0..na {
                let child = spot.tree.child(node, a);
                let mut next_reach = reach.clone();
                let sig = &sigma[a * nh..(a + 1) * nh];
                for i in 0..nh {
                    next_reach[p][i] *= sig[i];
                }
                collect_mw_river_jobs(s, child, dealt, &next_reach, out);
            }
        }
        KIND_CHANCE => {
            if spot.board.len() + dealt.len as usize == 4 {
                out.push(MwRiverChanceJob {
                    node_idx,
                    dealt,
                    reach: reach.clone(),
                });
                return;
            }
            let swaps = if s.use_isomorphism {
                spot.perms_fixing(dealt.as_slice())
            } else {
                Vec::new()
            };
            for c in 0..52u8 {
                let child = spot.tree.children[node.children_start as usize + c as usize];
                if child == SENTINEL
                    || dealt.contains(c)
                    || !swaps
                        .iter()
                        .all(|&k| permute_card(c, &spot.suit_perms[k]) >= c)
                {
                    continue;
                }
                let cm = card_mask(c);
                let mut next_reach = reach.clone();
                for p in 0..NP {
                    for (i, h) in spot.hands[p].iter().enumerate() {
                        if h.mask & cm != 0 {
                            next_reach[p][i] = 0.0;
                        }
                    }
                }
                collect_mw_river_jobs(s, child, dealt.push(c), &next_reach, out);
            }
        }
        _ => {}
    }
}

fn write_mw_river_cfvs(s: &MwSolver, w: &mut impl Write) -> Result<(), String> {
    let spot = &*s.spot;
    let init_reach: [Vec<f32>; NP] = std::array::from_fn(|p| spot.weights[p].clone());
    let mut jobs = Vec::new();
    collect_mw_river_jobs(s, 0, Dealt::default(), &init_reach, &mut jobs);

    let board_mask = spot.board.iter().fold(0u64, |m, &c| m | card_mask(c));
    let encoded: Vec<Vec<u8>> = jobs
        .par_iter()
        .map(|job| {
            let mut dealt_mask = board_mask;
            let turn_card = if job.dealt.len > 0 {
                let c = job.dealt.as_slice()[0];
                dealt_mask |= card_mask(c);
                c
            } else {
                u8::MAX
            };
            let rr = [&job.reach[0][..], &job.reach[1][..], &job.reach[2][..]];
            let mut buf = Vec::new();
            buf.extend_from_slice(&job.node_idx.to_le_bytes());
            buf.push(turn_card);
            for (p, hands_p) in spot.hands.iter().enumerate() {
                let cfv = s.eval_avg(job.node_idx, p, rr, job.dealt);
                let max_abs = cfv
                    .iter()
                    .enumerate()
                    .filter(|&(i, _)| hands_p[i].mask & dealt_mask == 0)
                    .fold(
                        0.0f32,
                        |m, (_, &v)| {
                            if v.is_finite() {
                                m.max(v.abs())
                            } else {
                                m
                            }
                        },
                    );
                if max_abs <= 0.0 {
                    buf.extend_from_slice(&0.0f32.to_le_bytes());
                } else {
                    buf.extend_from_slice(&max_abs.to_le_bytes());
                    let inv = 32767.0 / max_abs;
                    for (i, h) in hands_p.iter().enumerate() {
                        if h.mask & dealt_mask == 0 {
                            let q = (cfv[i] * inv).round().clamp(-32767.0, 32767.0) as i16;
                            buf.extend_from_slice(&q.to_le_bytes());
                        }
                    }
                }
            }
            buf
        })
        .collect();

    for chunk in encoded.chunks(256) {
        let total: usize = 4 + chunk.iter().map(Vec::len).sum::<usize>();
        let mut block = Vec::with_capacity(total);
        block.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
        for rec in chunk {
            block.extend_from_slice(rec);
        }
        pack::put_raw_block(w, &block)?;
    }
    pack::put_end(w)
}

fn read_mw_river_cfvs(s: &MwSolver, r: &mut impl Read) -> Result<MwRiverCfvs, String> {
    let spot = &*s.spot;
    let board_mask = spot.board.iter().fold(0u64, |m, &c| m | card_mask(c));
    let mut out = MwRiverCfvs::default();
    while let Some(block) = pack::get_raw_block(r)? {
        let mut at = 0usize;
        let take = |at: &mut usize, n: usize| -> Result<&[u8], String> {
            let end = at.checked_add(n).ok_or("the save is damaged")?;
            if end > block.len() {
                return Err("the save is damaged".into());
            }
            let slice = &block[*at..end];
            *at = end;
            Ok(slice)
        };
        let count = u32::from_le_bytes(take(&mut at, 4)?.try_into().unwrap()) as usize;
        for _ in 0..count {
            let node_idx = u32::from_le_bytes(take(&mut at, 4)?.try_into().unwrap());
            let turn_card = take(&mut at, 1)?[0];
            if (node_idx as usize) >= spot.tree.nodes.len() {
                return Err("the save does not fit its tree".into());
            }
            let dealt_mask = if turn_card < 52 {
                board_mask | card_mask(turn_card)
            } else {
                board_mask
            };
            let mut all: [Vec<f32>; NP] =
                std::array::from_fn(|p| vec![0.0f32; spot.hands[p].len()]);
            for (p, vec_p) in all.iter_mut().enumerate() {
                let scale = f32::from_le_bytes(take(&mut at, 4)?.try_into().unwrap());
                if !scale.is_finite() || scale < 0.0 {
                    return Err("the save is damaged".into());
                }
                if scale > 0.0 {
                    let k = scale / 32767.0;
                    for (i, h) in spot.hands[p].iter().enumerate() {
                        if h.mask & dealt_mask == 0 {
                            let q = i16::from_le_bytes(take(&mut at, 2)?.try_into().unwrap());
                            vec_p[i] = q as f32 * k;
                        }
                    }
                }
            }
            out.entries.insert(node_idx, all);
        }
        if at != block.len() {
            return Err("the save is damaged".into());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod no_rivers_tests {
    use super::*;
    use crate::multiway::{query::node_view, tree::MwTreeConfig};

    #[test]
    fn mw_no_rivers_keeps_flop_and_turn_evs_and_solves_rivers_on_demand() {
        let tree = MwTreeConfig::uniform(10.0, 40.0, &[crate::tree::BetSize::PotPct(50.0)], &[]);
        let cfg = MwSpotConfig {
            board: "As9s4d".into(),
            ranges: [
                "AA,KK,QQ,JJ,AKs,AQs,KQs".into(),
                "AA,KK,QQ,TT,AKs,AJs,QJs".into(),
                "KK,QQ,JJ,99,AQs,JTs,T9s".into(),
            ],
            seats: None,
            tree,
        };
        let spot = Arc::new(MwSpot::new(cfg).unwrap());
        let mut orig = MwSolver::new(spot, Storage::F32);
        for _ in 0..30 {
            orig.iterate();
        }
        orig.ensure_symmetric();

        let mut buf_small = Vec::new();
        save_small(&orig, None, &mut buf_small).unwrap();
        let mut buf_nr = Vec::new();
        save_small_no_rivers(&orig, None, &mut buf_nr).unwrap();
        println!(
            "MW no_rivers size: small={} B, no_rivers={} B ({:.2}x smaller)",
            buf_small.len(),
            buf_nr.len(),
            buf_small.len() as f64 / buf_nr.len() as f64,
        );
        assert!(buf_nr.len() < buf_small.len());

        // check() validates checksums
        check(std::io::Cursor::new(&buf_nr), None).unwrap();

        let (mut loaded, _) = load(std::io::Cursor::new(&buf_nr), Storage::F32).unwrap();
        assert!(loaded.is_no_rivers());
        loaded.ensure_symmetric();

        // Flop root, canonical turn (2c), and mirrored turn (2h) EVs match
        let paths: &[&[PathStep]] = &[
            &[],
            &[
                PathStep::Action { index: 0 },
                PathStep::Action { index: 0 },
                PathStep::Action { index: 0 },
                PathStep::Card { card: "2c".into() },
            ],
            &[
                PathStep::Action { index: 0 },
                PathStep::Action { index: 0 },
                PathStep::Action { index: 0 },
                PathStep::Card { card: "2h".into() },
            ],
        ];
        for &p in paths {
            let a = node_view(&orig, p).unwrap();
            let b = node_view(&loaded, p).unwrap();
            let mut max_diff = 0.0f32;
            for pl in 0..NP {
                for (ha, hb) in a.players[pl].hands.iter().zip(&b.players[pl].hands) {
                    if let (Some(ea), Some(eb)) = (ha.ev, hb.ev) {
                        max_diff = max_diff.max((ea - eb).abs());
                    }
                }
            }
            assert!(max_diff < 0.05, "path {p:?}: max EV diff {max_diff}");
        }

        // On-demand river solve when browsing into a river card
        let river_path = vec![
            PathStep::Action { index: 0 },
            PathStep::Action { index: 0 },
            PathStep::Action { index: 0 },
            PathStep::Card { card: "2c".into() },
            PathStep::Action { index: 0 },
            PathStep::Action { index: 0 },
            PathStep::Action { index: 0 },
            PathStep::Card { card: "7d".into() },
        ];
        let t0 = std::time::Instant::now();
        loaded.ensure_river_solved(&river_path).unwrap();
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        println!("MW on-demand river solve: {ms:.1} ms");
        let rv = node_view(&loaded, &river_path).unwrap();
        assert_eq!(rv.street, 2);
        assert!(rv.players[0].hands.iter().any(|h| h.ev.is_some()));

        // Second call is cached
        let t1 = std::time::Instant::now();
        loaded.ensure_river_solved(&river_path).unwrap();
        assert!(t1.elapsed().as_millis() < 20);
    }
}
