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
    io::{BufReader, BufWriter, Read, Write},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{
    cards::permute_card,
    cfr::{Algorithm, Solver},
    game::{Dealt, HandInfo, Spot, SpotConfig},
    pack::{self, PackedSolve, Step},
    query::PROFILE_LABEL,
    rnr::FreeArenas,
    store::{Storage, Store},
    tree::{KIND_ACTION, KIND_CHANCE, SENTINEL},
    without_locks::{pack_play, unpack_play, KeepsPlay, Kept, Play, SavedPlay},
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
/// Small saves with custom betting lines, whatever else they have.
const MAGIC_LINES_SMALL: &[u8] = b"GTOSOLVEY\n";
/// Small saves with the play from before the locks behind that of the solve
/// (`without_locks.rs`), whatever else they have.
const MAGIC_UNLOCKED_SMALL: &[u8] = b"GTOSOLVEU\n";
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

/// Whether it is a small one that says how rare the rarest actions are.
fn has_traces(magic: &[u8]) -> bool {
    [
        MAGIC_SMALL,
        MAGIC_TRUST_SMALL,
        MAGIC_TRUST_SIDE_GAME_SMALL,
        MAGIC_SEVEN_DEUCE_SMALL,
        MAGIC_LINES_SMALL,
        MAGIC_UNLOCKED_SMALL,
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
    // `Solver::regrets_ahead`, left out when it is 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    regrets_ahead: Option<u32>,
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
    // Where the play without the locks is, if it is in the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    without_locks: Option<SavedPlay>,
}

/// What a header says of `regrets_ahead`: nothing when it is 0, so a save of
/// such a solve keeps the header it always had.
pub(crate) fn ahead_to_save(regrets_ahead: u32) -> Option<u32> {
    (regrets_ahead > 0).then_some(regrets_ahead)
}

/// The other way round. An older save never says it, and its solve goes on with
/// regrets as old as its average.
pub(crate) fn saved_ahead(iteration: u32, saved: Option<u32>) -> Result<u32, String> {
    let ahead = saved.unwrap_or(0);
    match iteration.checked_add(ahead) {
        Some(_) => Ok(ahead),
        None => Err("bad header: regrets_ahead is too large".into()),
    }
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
/// free villain's play is in it too (`validate_trust`), and `kept` the one
/// without locks.
pub fn check_small(
    spot: &Spot,
    saved: Option<[u64; 3]>,
    free: bool,
    kept: bool,
    r: &mut impl Read,
) -> Result<(), String> {
    fits(spot, saved)?;
    pack::check(r, 1 + free as usize + kept as usize)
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
        let without_locks = SavedPlay::of(self);
        let kept =
            (self.unlocked.as_ref()).filter(|_| without_locks.is_some_and(SavedPlay::is_kept));
        let magic = if kept.is_some() {
            MAGIC_UNLOCKED_SMALL
        } else if tree.has_lines() {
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
            without_locks,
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
                .try_for_each(|play| pack::write(&play, self.algo, self.iteration, traces, w))?;
            match kept {
                Some(kept) => pack_play(&Played::of(self), |node| kept.play.at(self, node), w),
                None => Ok(()),
            }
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
            regrets_ahead: ahead_to_save(self.regrets_ahead),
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
            // (a full save holds no kept play)
            without_locks: SavedPlay::of(self).filter(|at| !at.is_kept()),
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
        Solver::load_with_room(path, storage, |_| true)
    }

    /// `load_with_storage`, where a play without locks that is in the file is
    /// left out unless `room` has so many bytes for it.
    pub fn load_with_room(
        path: &str,
        storage: Storage,
        room: impl FnOnce(u64) -> bool,
    ) -> Result<Solver, String> {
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
        config.tree.old_chip_limit.get_or_insert(true);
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
        solver.regrets_ahead = saved_ahead(header.iteration, header.regrets_ahead)?;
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
        solver.solved_with_locks =
            solver.has_locks() && header.without_locks != Some(SavedPlay::Averages);
        solver.trust = header.trust.map(SavedTrust::level);
        if free.is_some() {
            solver.sync_free_arenas(solver.rnr_active());
        }
        if !solver.locks.is_empty() {
            // sibling branches must re-materialize the locked sigmas
            solver.mark_sym_dirty();
        }
        if small {
            let holds = pack::Holds {
                traces: has_traces(&magic),
                sizes: header.regret_sizes.unwrap_or(false),
            };
            for play in Played::all(&solver) {
                pack::read(&play, solver.algo, solver.iteration, holds, &mut r)?;
            }
            match header.without_locks {
                Some(SavedPlay::Kept { .. }) if !room(solver.play_bytes()) => {}
                Some(SavedPlay::Kept { pct }) => {
                    let play = Play::blank(&solver);
                    let at = |node| play.at(&solver, node);
                    unpack_play(&Played::of(&solver), at, &mut r)?;
                    pack::at_end(&mut r)?;
                    solver.unlocked = Some(Box::new(Kept { play, pct }));
                }
                _ => pack::at_end(&mut r)?,
            }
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
    fn of(solver: &Solver) -> Played<'_> {
        Played { solver, free: None }
    }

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
