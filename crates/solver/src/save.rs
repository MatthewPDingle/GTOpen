//! Save/load of solved spots, in two kinds. Both start with a magic line and a
//! JSON header line.
//!
//! * The full one (`Solver::save`) holds the raw f32 arenas and goes on to
//!   the last bit. It is always full precision regardless of the in-RAM
//!   storage mode, so files written by compressed and uncompressed solvers
//!   are interchangeable (and older saves keep loading).
//! * The small one (`Solver::save_small`) holds how often each hand takes
//!   each action, packed (`pack.rs`): about a thirtieth of the size. The app
//!   writes this kind. It answers everything the full one does; solving on
//!   from it takes more rounds (docs/technical_reference.md, "Small saves").

use std::{
    collections::HashMap,
    io::{BufReader, BufWriter, Read, Write},
    sync::Arc,
};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    cards::{card_mask, permute_card},
    cfr::{Algorithm, Solver},
    game::{Dealt, HandInfo, Spot, SpotConfig},
    pack::{self, PackedSolve, Step},
    query::PROFILE_LABEL,
    rnr::FreeArenas,
    store::{Storage, Store},
    tree::{KIND_ACTION, KIND_CHANCE, SENTINEL},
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
/// Saves with custom betting lines (`add_line` / `remove_line`), whatever else
/// they have: older binaries would ignore the lines and build the wrong tree.
const MAGIC_LINES: &[u8] = b"GTOSOLVE7\n";
/// Small saves, with payouts, a side game or neither. Letters, where the full
/// ones count.
const MAGIC_SMALL: &[u8] = b"GTOSOLVER\n";
/// Small saves with "trust the read" below 100%: without and with a side game.
const MAGIC_TRUST_SMALL: &[u8] = b"GTOSOLVEV\n";
const MAGIC_TRUST_SIDE_GAME_SMALL: &[u8] = b"GTOSOLVEW\n";
/// Small saves with the seven-deuce prize, whatever else they have.
const MAGIC_SEVEN_DEUCE_SMALL: &[u8] = b"GTOSOLVEX\n";
/// Small saves without river strategies, keeping exact flop & turn EVs
/// (river-entry CFVs) and solving individual rivers on demand when browsed.
const MAGIC_SMALL_NO_RIVERS: &[u8] = b"GTOSOLVEN\n";
/// Small saves with custom betting lines, whatever else they have.
const MAGIC_LINES_SMALL: &[u8] = b"GTOSOLVEY\n";
/// The same four as the fork gag0712/GTOpen wrote them first, without the
/// traces of what a hand hardly ever does (`pack.rs`). Read, never written.
const FORK_SMALL: &[u8] = b"GTOSOLVEP\n";
const FORK_TRUST_SMALL: &[u8] = b"GTOSOLVET\n";
const FORK_TRUST_SIDE_GAME_SMALL: &[u8] = b"GTOSOLVES\n";
const FORK_SEVEN_DEUCE_SMALL: &[u8] = b"GTOSOLVED\n";

/// Whether a file that starts with `magic` is a save this version reads.
pub fn known_magic(magic: &[u8]) -> bool {
    let full = [
        MAGIC,
        MAGIC_ICM,
        MAGIC_SIDE_GAME,
        MAGIC_TRUST,
        MAGIC_SEVEN_DEUCE,
        MAGIC_LINES,
    ];
    full.contains(&magic) || is_small(magic)
}

/// Whether a save that starts with `magic` is a small one.
pub fn is_small(magic: &[u8]) -> bool {
    let fork = [
        FORK_SMALL,
        FORK_TRUST_SMALL,
        FORK_TRUST_SIDE_GAME_SMALL,
        FORK_SEVEN_DEUCE_SMALL,
    ];
    has_traces(magic) || fork.contains(&magic)
}

/// Whether it is a small save that leaves out river strategies and keeps
/// river-entry CFVs for instant flop & turn EVs.
pub fn is_no_rivers(magic: &[u8]) -> bool {
    magic == MAGIC_SMALL_NO_RIVERS
}

/// Whether it is a small one that says how rare the rarest actions are.
fn has_traces(magic: &[u8]) -> bool {
    [
        MAGIC_SMALL,
        MAGIC_TRUST_SMALL,
        MAGIC_TRUST_SIDE_GAME_SMALL,
        MAGIC_SEVEN_DEUCE_SMALL,
        MAGIC_SMALL_NO_RIVERS,
        MAGIC_LINES_SMALL,
    ]
    .contains(&magic)
}

/// The "trust the read" level in the header of a save.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SavedTrust {
    /// The level alone: in a full save, and in a small one it does not shape.
    Level(f32),
    /// In a small save the level shapes. `free`: the free villain's own play
    /// (rnr.rs) follows that of the two players. Before the first round he has
    /// none, and the loaded solve makes him as this one would.
    InForce { level: f32, free: bool },
}

impl SavedTrust {
    pub fn level(self) -> f32 {
        match self {
            SavedTrust::Level(level) | SavedTrust::InForce { level, .. } => level,
        }
    }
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
    // Older saves have the exact locks but no read for a new bet size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<crate::query::PlayerModel>,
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
    trust: Option<SavedTrust>,
    // The player whose free version (rnr.rs) follows the four arenas with a
    // regret and a strategy arena of his own (full saves; see `SavedTrust`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    free_villain: Option<usize>,
    // Small saves only: the measured accuracy in percent of the pot, and
    // `shape` of the tree the shares belong to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exploit_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shape: Option<[u64; 3]>,
    // Whether they come with how large each hand's regrets are. Small saves of
    // the fork say it of groups of hands (`pack::Holds`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    regret_sizes: Option<bool>,
}

/// Nodes of the tree and numbers held for each player.
fn shape(spot: &Spot) -> [u64; 3] {
    let [a, b] = spot.tree.data_size;
    [spot.tree.nodes.len() as u64, a, b]
}

/// A small save says what each hand does decision by decision, so its tree
/// must come out the same. `saved` is the header's `shape`.
fn fits(spot: &Spot, saved: Option<[u64; 3]>) -> Result<(), String> {
    match saved == Some(shape(spot)) {
        true => Ok(()),
        false => Err("the save does not fit its tree (tree config changed?)".into()),
    }
}

/// See that the rest of a small save, from behind its header line, is whole
/// and belongs to `spot`. `saved` is the header's `shape`; `free` says that the
/// free villain's play is in it too (`validate_trust`).
pub fn check_small(
    spot: &Spot,
    saved: Option<[u64; 3]>,
    free: bool,
    r: &mut impl Read,
) -> Result<(), String> {
    fits(spot, saved)?;
    pack::check(r, 1 + free as usize)
}

/// Like [`check_small`], accounting for `no_rivers` saves which carry an extra
/// checksummed block list of river-entry CFVs per `Played` layer.
pub fn check_small_magic(
    magic: &[u8],
    spot: &Spot,
    saved: Option<[u64; 3]>,
    free: bool,
    r: &mut impl Read,
) -> Result<(), String> {
    fits(spot, saved)?;
    let layers = 1 + free as usize;
    let lists = if is_no_rivers(magic) && spot.board.len() < 5 {
        layers * 2
    } else {
        layers
    };
    pack::check(r, lists)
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
/// level is about. Returns the player whose free version is in the file.
pub fn validate_trust(
    magic: &[u8],
    spot: &Spot,
    lock_labels: &[(u32, String)],
    trust: Option<SavedTrust>,
    free_villain: Option<usize>,
) -> Result<Option<usize>, String> {
    let level = trust.map(SavedTrust::level);
    if let Some(t) = level {
        if !t.is_finite() || !(0.0..=1.0).contains(&t) {
            return Err(format!("trust must be between 0 and 1, got {t}"));
        }
    }
    let promised = [
        MAGIC_TRUST,
        MAGIC_TRUST_SMALL,
        MAGIC_TRUST_SIDE_GAME_SMALL,
        FORK_TRUST_SMALL,
        FORK_TRUST_SIDE_GAME_SMALL,
    ];
    if promised.contains(&magic) && trust.is_none() {
        return Err("the trust level of this save is missing".into());
    }
    // the player all profile locks belong to, if the level is below 1
    let mut read = (lock_labels.iter())
        .filter(|(_, label)| label.starts_with(PROFILE_LABEL))
        .map(|(idx, _)| spot.tree.nodes[*idx as usize].player as usize);
    let villain = (read.next())
        .filter(|&v| read.all(|p| p == v))
        .filter(|_| level.is_some_and(|t| t < 1.0));
    if let Some(v) = free_villain.filter(|_| free_villain != villain) {
        return Err(format!(
            "a free villain is saved for player {v}, but the read trusted below 1 is not that player's"
        ));
    }
    match trust {
        Some(SavedTrust::InForce { .. }) if villain.is_none() => {
            Err("a trust level is saved as in force, but there is no read to trust below 1".into())
        }
        Some(SavedTrust::InForce { free, .. }) => Ok(villain.filter(|_| free)),
        _ => Ok(free_villain),
    }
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
            if node.has_data() && node.player as usize == p {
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
        replace_file(path, |w| self.write_full(w))
    }

    /// Write the solved spot to `path` in the small kind, with the accuracy
    /// it was measured at (percent of the pot) if that is known.
    ///
    /// What each hand does is kept to about a tenth of a percent, and what it
    /// hardly ever does to a factor of two or so, so the loaded solve answers
    /// what this one does, also to a player model put on it. Its regrets are a
    /// stand-in: solving on takes a little longer than from a full save.
    ///
    /// With "trust the read" below 100% the level and the free villain go
    /// with it, so that it is the same game that goes on.
    pub fn save_small(&self, path: &str, exploit_pct: Option<f64>) -> Result<(), String> {
        let tree = &self.spot.config.tree;
        let rnr = self.rnr_active();
        let magic = if tree.has_lines() {
            MAGIC_LINES_SMALL
        } else if tree.seven_deuce.is_some() {
            MAGIC_SEVEN_DEUCE_SMALL
        } else if rnr.is_none() {
            MAGIC_SMALL
        } else if tree.side_gains.is_some() {
            MAGIC_TRUST_SIDE_GAME_SMALL
        } else {
            MAGIC_TRUST_SMALL
        };
        let mut header = Header {
            free_villain: None,
            exploit_pct,
            shape: Some(shape(&self.spot)),
            regret_sizes: Some(true),
            ..self.header()
        };
        if let Some(r) = rnr {
            header.trust = Some(SavedTrust::InForce {
                level: r.trust,
                free: self.free_in_force().is_some(),
            });
        }
        replace_file(path, |w| {
            w.write_all(magic).map_err(|e| e.to_string())?;
            write_header(w, &header)?;
            let traces = has_traces(magic);
            Played::all(self)
                .try_for_each(|play| pack::write(&play, self.algo, self.iteration, traces, w))
        })
    }

    /// Write the solved spot to `path` as a `no_rivers` small save: flop and
    /// turn strategies are packed via `pack.rs`, river strategies are omitted,
    /// and exact river-entry CFVs are saved so flop & turn EVs stay instant and
    /// accurate while individual rivers are solved on demand when browsed.
    ///
    /// For a river root (5 board cards already dealt), falls back to `save_small`.
    pub fn save_small_no_rivers(&self, path: &str, exploit_pct: Option<f64>) -> Result<(), String> {
        if self.spot.board.len() >= 5 {
            return self.save_small(path, exploit_pct);
        }
        let rnr = self.rnr_active();
        let mut header = Header {
            free_villain: None,
            exploit_pct,
            shape: Some(shape(&self.spot)),
            regret_sizes: Some(true),
            ..self.header()
        };
        if let Some(r) = rnr {
            header.trust = Some(SavedTrust::InForce {
                level: r.trust,
                free: self.free_in_force().is_some(),
            });
        }
        replace_file(path, |w| {
            w.write_all(MAGIC_SMALL_NO_RIVERS)
                .map_err(|e| e.to_string())?;
            write_header(w, &header)?;
            let holds = pack::Holds {
                traces: true,
                sizes: true,
                skip_last: true,
            };
            for play in Played::all(self) {
                pack::write_with(&play, self.algo, self.iteration, holds, w)?;
            }
            for play in Played::all(self) {
                write_river_cfvs(self, play.free.is_some(), w)?;
            }
            Ok(())
        })
    }

    /// The free villain a save holds: the one in force. One the next round
    /// would drop stays out.
    fn free_in_force(&self) -> Option<&FreeArenas> {
        let villain = self.rnr_active()?.villain;
        (self.free_arenas.as_deref()).filter(|f| f.villain == villain)
    }

    fn header(&self) -> Header {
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
        Header {
            config: self.spot.config.clone(),
            iteration: self.iteration,
            algo: Some(self.algo.name().to_string()),
            use_isomorphism: Some(self.use_isomorphism),
            locks,
            lock_labels,
            model: self.model.as_deref().cloned(),
            positions: self.positions.clone(),
            board_swaps: self.spot.symmetry_moves_board().then_some(true),
            locks_moved: self.locks_moved().then_some(true),
            trust: self.trust().map(SavedTrust::Level),
            free_villain: self.free_in_force().map(|f| f.villain),
            exploit_pct: None,
            shape: None,
            regret_sizes: None,
        }
    }

    fn write_full(&self, w: &mut BufWriter<std::fs::File>) -> Result<(), String> {
        let magic = if self.spot.config.tree.has_lines() {
            MAGIC_LINES
        } else if self.spot.config.tree.seven_deuce.is_some() {
            MAGIC_SEVEN_DEUCE
        } else if self.rnr_active().is_some() {
            MAGIC_TRUST
        } else if self.spot.config.tree.icm.is_some() {
            MAGIC_ICM
        } else if self.spot.config.tree.side_gains.is_some() {
            MAGIC_SIDE_GAME
        } else {
            MAGIC
        };
        w.write_all(magic).map_err(|e| e.to_string())?;
        write_header(w, &self.header())?;
        let mut arenas = vec![
            (&self.regrets[0], 0usize),
            (&self.regrets[1], 1),
            (&self.strat[0], 0),
            (&self.strat[1], 1),
        ];
        if let Some(f) = self.free_in_force() {
            arenas.extend([(&f.regrets, f.villain), (&f.strat, f.villain)]);
        }
        for (store, p) in arenas {
            match store {
                Store::F32(b) => write_slice(w, b.as_slice())?,
                _ => write_slice(w, &self.arena_to_f32(store, p))?,
            }
        }
        Ok(())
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
        if let Some(model) = &header.model {
            model.validate().map_err(|e| format!("bad header: {e}"))?;
        }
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
        config.tree.single_action_rows.get_or_insert(true);
        let spot = Spot::new_lenient(config)?;
        let small = is_small(&magic);
        if small {
            fits(&spot, header.shape)?;
        }
        // Refuse malformed lock entries here, while no state depends on them:
        // installed unchecked they would panic at the first query instead.
        validate_locks(&spot, &header.locks).map_err(|e| format!("bad lock section: {e}"))?;
        validate_lock_labels(&spot, &header.locks, &header.lock_labels)
            .map_err(|e| format!("bad lock_labels section: {e}"))?;
        let free = validate_trust(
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
        solver.model = header.model.map(Arc::new);
        solver.positions = header.positions;
        solver.locks_moved = header.locks_moved.unwrap_or(false);
        solver.trust = header.trust.map(SavedTrust::level);
        if free.is_some() {
            solver.sync_free_arenas(solver.rnr_active());
        }
        if !solver.locks.is_empty() {
            // sibling branches must re-materialize the locked sigmas
            solver.mark_sym_dirty();
        }
        if small {
            let no_rivers = is_no_rivers(&magic) && solver.spot.board.len() < 5;
            let holds = pack::Holds {
                traces: has_traces(&magic),
                sizes: header.regret_sizes.unwrap_or(false),
                skip_last: no_rivers,
            };
            for play in Played::all(&solver) {
                pack::read(&play, solver.algo, solver.iteration, holds, &mut r)?;
            }
            if no_rivers {
                let mut cfvs = RiverCfvs::default();
                for play in Played::all(&solver) {
                    read_river_cfvs(&solver, play.free.is_some(), &mut r, &mut cfvs)?;
                }
                if solver.use_isomorphism && solver.spot.board.len() == 3 {
                    mirror_river_cfvs(&solver.spot, &mut cfvs);
                }
                solver.river_cfvs = Some(Arc::new(cfvs));
                solver.no_rivers = true;
            }
            pack::at_end(&mut r)?;
            // it holds the branches the solver walks and no others
            solver.mark_sym_dirty();
            crate::subgame::restore_average_epoch(&mut solver);
            return Ok(solver);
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
        crate::subgame::restore_average_epoch(&mut solver);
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
            if node.has_data() && node.player as usize == p {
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

fn write_header(w: &mut impl Write, header: &Header) -> Result<(), String> {
    let line = serde_json::to_string(header).map_err(|e| e.to_string())?;
    writeln!(w, "{line}").map_err(|e| e.to_string())
}

/// Write a file under a name that may be taken: into `{path}.tmp`, then
/// renamed over the destination (the idiom the server's report writer uses).
/// Creating the destination directly truncates the previous valid save BEFORE
/// the new bytes exist, so disk-full or a kill mid-write destroyed the only
/// copy.
pub(crate) fn replace_file(
    path: &str,
    write: impl FnOnce(&mut BufWriter<std::fs::File>) -> Result<(), String>,
) -> Result<(), String> {
    let tmp = format!("{path}.tmp");
    let all = || {
        let file = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut w = BufWriter::new(file);
        write(&mut w)?;
        w.flush().map_err(|e| e.to_string())?;
        // the data must be durable before the rename unlinks the old save
        w.get_ref().sync_all().map_err(|e| e.to_string())?;
        drop(w);
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    };
    let res = all();
    if res.is_err() {
        std::fs::remove_file(&tmp).ok();
    }
    res
}

/// What a small save packs of a solve: the play of the two players, or that of
/// the free villain.
struct Played<'a> {
    solver: &'a Solver,
    /// The free villain. The other player's play is packed with the first.
    free: Option<usize>,
}

impl Played<'_> {
    /// All a small save holds of `solver`, in the order it is written.
    fn all(solver: &Solver) -> impl Iterator<Item = Played<'_>> {
        let free = solver.free_in_force().map(|f| Some(f.villain));
        [None]
            .into_iter()
            .chain(free)
            .map(move |free| Played { solver, free })
    }
}

impl PackedSolve for Played<'_> {
    fn hands(&self) -> &[Vec<HandInfo>] {
        &self.solver.spot.hands
    }

    fn weights(&self) -> &[Vec<f32>] {
        &self.solver.spot.weights
    }

    fn packs(&self, player: usize) -> bool {
        self.free.is_none_or(|villain| villain == player)
    }

    fn step(&self, node: u32) -> Step {
        let node = &self.solver.spot.tree.nodes[node as usize];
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
        let tree = &self.solver.spot.tree;
        tree.children[tree.nodes[node as usize].children_start as usize + a]
    }

    fn deals(&self, node: u32, dealt: &[u8]) -> Vec<(u8, u32)> {
        let spot = &*self.solver.spot;
        let at = (dealt.iter()).fold(Dealt::default(), |d, &c| d.push(c));
        // the solver walks one card of each group that is alike by suit
        let swaps = match self.solver.use_isomorphism {
            true => spot.perms_fixing(&at),
            false => Vec::new(),
        };
        (0..52u8)
            .map(|c| (c, self.after(node, c as usize)))
            .filter(|&(c, child)| {
                child != SENTINEL
                    && !dealt.contains(&c)
                    && (swaps.iter()).all(|&k| permute_card(c, &spot.suit_perms[k]) >= c)
            })
            .collect()
    }

    fn to_come(&self) -> usize {
        5 - self.solver.spot.board.len()
    }

    fn read(&self, node: u32, shares: &mut [f32], regrets: &mut [f32]) {
        let n = &self.solver.spot.tree.nodes[node as usize];
        if !n.has_data() {
            shares.fill(1.0);
            regrets.fill(0.0);
            return;
        }
        let (store, sums, _) = (self.solver).arenas(n.player as usize, self.free.is_some());
        self.solver.strategy_from(sums, n, shares);
        // SAFETY: nothing writes the arenas while a save is made of them
        unsafe { store.read_f32(node, n.data_offset, regrets.len(), regrets) };
    }

    fn write(&self, node: u32, sums: &[f32], regrets: &[f32]) {
        let n = &self.solver.spot.tree.nodes[node as usize];
        if !n.has_data() {
            return;
        }
        let (store, strat, _) = (self.solver).arenas(n.player as usize, self.free.is_some());
        // SAFETY: every node is written once, and nodes share no entry
        unsafe {
            strat.write_f32(node, n.data_offset, sums.len(), sums);
            store.write_f32(node, n.data_offset, regrets.len(), regrets);
        }
    }

    fn lock(&self, node: u32) -> Option<&[f32]> {
        let lock = self.solver.lock_view(node, self.free.is_some());
        lock.map(Vec::as_slice)
    }
}

// ---------------------------------------------------------------------------
// Saved river-entry CFVs for `no_rivers` small saves
// ---------------------------------------------------------------------------

/// Cached unnormalized CFVs at river chance nodes (`board.len() + dealt == 4`)
/// so flop & turn EV queries stay exact and instant without river strategies.
#[derive(Default)]
pub(crate) struct RiverCfvs {
    entries: HashMap<(u32, bool), [Vec<f32>; 2]>,
}

impl RiverCfvs {
    pub(crate) fn get(&self, node_idx: u32, free: bool) -> Option<&[Vec<f32>; 2]> {
        self.entries.get(&(node_idx, free))
    }
}

struct RiverChanceJob {
    node_idx: u32,
    dealt: Dealt,
    reach: [Vec<f32>; 2],
}

fn collect_river_chance_jobs(
    solver: &Solver,
    node_idx: u32,
    dealt: Dealt,
    reach: &[Vec<f32>; 2],
    free: bool,
    out: &mut Vec<RiverChanceJob>,
) {
    let spot = &*solver.spot;
    let node = &spot.tree.nodes[node_idx as usize];
    match node.kind {
        KIND_ACTION => {
            let p = node.player as usize;
            let na = node.num_children as usize;
            let nh = spot.hands[p].len();
            let mut sigma = vec![0f32; na * nh];
            if na == 1 && solver.lock_view(node_idx, free).is_none() {
                sigma.fill(1.0);
            } else {
                solver.average_strategy_view(node_idx, node, &mut sigma, free);
            }
            for a in 0..na {
                let child = spot.tree.children[node.children_start as usize + a];
                let mut next_reach = reach.clone();
                let sig = &sigma[a * nh..(a + 1) * nh];
                for i in 0..nh {
                    next_reach[p][i] *= sig[i];
                }
                collect_river_chance_jobs(solver, child, dealt, &next_reach, free, out);
            }
        }
        KIND_CHANCE => {
            if spot.board.len() + dealt.len as usize == 4 {
                out.push(RiverChanceJob {
                    node_idx,
                    dealt,
                    reach: reach.clone(),
                });
                return;
            }
            let swaps = if solver.use_isomorphism {
                spot.perms_fixing(&dealt)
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
                for p in 0..2 {
                    for (i, h) in spot.hands[p].iter().enumerate() {
                        if h.mask & cm != 0 {
                            next_reach[p][i] = 0.0;
                        }
                    }
                }
                collect_river_chance_jobs(solver, child, dealt.push(c), &next_reach, free, out);
            }
        }
        _ => {}
    }
}

fn write_river_cfvs(solver: &Solver, free: bool, w: &mut impl Write) -> Result<(), String> {
    let spot = &*solver.spot;
    let init_reach = [spot.weights[0].clone(), spot.weights[1].clone()];
    let mut jobs = Vec::new();
    collect_river_chance_jobs(solver, 0, Dealt::default(), &init_reach, free, &mut jobs);

    let board_mask = spot.board.iter().fold(0u64, |m, &c| m | card_mask(c));
    let encoded: Vec<Vec<u8>> = jobs
        .par_iter()
        .map(|job| {
            let mut dealt_mask = board_mask;
            let turn_card = if job.dealt.len > 0 {
                let c = job.dealt.cards[0];
                dealt_mask |= card_mask(c);
                c
            } else {
                u8::MAX
            };
            let mut buf = Vec::new();
            buf.extend_from_slice(&job.node_idx.to_le_bytes());
            buf.push(turn_card);
            for p in 0..2 {
                let cfv =
                    solver.traverse_avg_view(job.node_idx, p, &job.reach[1 - p], job.dealt, free);
                let max_abs = cfv
                    .iter()
                    .enumerate()
                    .filter(|&(i, _)| spot.hands[p][i].mask & dealt_mask == 0)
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
                    for (i, h) in spot.hands[p].iter().enumerate() {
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

    // Pack into chunks of up to 256 nodes per checksummed block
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

fn read_river_cfvs(
    solver: &Solver,
    free: bool,
    r: &mut impl Read,
    out: &mut RiverCfvs,
) -> Result<(), String> {
    let spot = &*solver.spot;
    let board_mask = spot.board.iter().fold(0u64, |m, &c| m | card_mask(c));
    while let Some(block) = pack::get_raw_block(r)? {
        let mut at = 0usize;
        let take = |at: &mut usize, n: usize| -> Result<&[u8], String> {
            let end = at.checked_add(n).ok_or("the save is damaged")?;
            if end > block.len() {
                return Err("the save is damaged".into());
            }
            let s = &block[*at..end];
            *at = end;
            Ok(s)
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
            let mut both = [
                vec![0.0f32; spot.hands[0].len()],
                vec![0.0f32; spot.hands[1].len()],
            ];
            for (p, vec_p) in both.iter_mut().enumerate() {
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
            out.entries.insert((node_idx, free), both);
        }
        if at != block.len() {
            return Err("the save is damaged".into());
        }
    }
    Ok(())
}

/// Mirror canonical river-chance CFVs onto suit-symmetric sibling turn branches.
fn mirror_river_cfvs(spot: &Spot, cfvs: &mut RiverCfvs) {
    type RiverCfvEntry = ((u32, bool), [Vec<f32>; 2]);
    let swaps = spot.perms_fixing(&Dealt::default());
    if swaps.is_empty() {
        return;
    }
    let mut additions: Vec<RiverCfvEntry> = Vec::new();
    fn walk_flop(
        spot: &Spot,
        swaps: &[usize],
        node_idx: u32,
        cfvs: &RiverCfvs,
        additions: &mut Vec<RiverCfvEntry>,
    ) {
        let node = &spot.tree.nodes[node_idx as usize];
        match node.kind {
            KIND_ACTION => {
                for a in 0..node.num_children as usize {
                    let child = spot.tree.children[node.children_start as usize + a];
                    walk_flop(spot, swaps, child, cfvs, additions);
                }
            }
            KIND_CHANCE => {
                for c in 0..52u8 {
                    let src = spot.tree.children[node.children_start as usize + c as usize];
                    if src == SENTINEL {
                        continue;
                    }
                    if !swaps
                        .iter()
                        .all(|&k| permute_card(c, &spot.suit_perms[k]) >= c)
                    {
                        continue;
                    }
                    for &k in swaps {
                        let c2 = permute_card(c, &spot.suit_perms[k]);
                        if c2 == c {
                            continue;
                        }
                        let dst = spot.tree.children[node.children_start as usize + c2 as usize];
                        if dst == SENTINEL {
                            continue;
                        }
                        mirror_turn_branch(spot, src, dst, k, cfvs, additions);
                    }
                }
            }
            _ => {}
        }
    }
    fn mirror_turn_branch(
        spot: &Spot,
        src_idx: u32,
        dst_idx: u32,
        k: usize,
        cfvs: &RiverCfvs,
        additions: &mut Vec<RiverCfvEntry>,
    ) {
        let src = &spot.tree.nodes[src_idx as usize];
        let dst = &spot.tree.nodes[dst_idx as usize];
        match src.kind {
            KIND_ACTION => {
                for a in 0..src.num_children as usize {
                    let sc = spot.tree.children[src.children_start as usize + a];
                    let dc = spot.tree.children[dst.children_start as usize + a];
                    mirror_turn_branch(spot, sc, dc, k, cfvs, additions);
                }
            }
            KIND_CHANCE => {
                for free in [false, true] {
                    if let Some(src_vals) = cfvs.entries.get(&(src_idx, free)) {
                        let mut dst_vals = [
                            vec![0.0f32; spot.hands[0].len()],
                            vec![0.0f32; spot.hands[1].len()],
                        ];
                        for p in 0..2 {
                            let tbl = &spot.hand_perm[p][k];
                            for (i, v) in dst_vals[p].iter_mut().enumerate() {
                                *v = src_vals[p][tbl[i] as usize];
                            }
                        }
                        additions.push(((dst_idx, free), dst_vals));
                    }
                }
            }
            _ => {}
        }
    }
    walk_flop(spot, &swaps, 0, cfvs, &mut additions);
    for (key, vals) in additions {
        cfvs.entries.entry(key).or_insert(vals);
    }
}
