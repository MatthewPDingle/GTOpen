//! Save/load of preflop games: a JSON header line (config, iteration, seat
//! models, point locks) followed by the raw f32 regret and strategy-sum
//! arenas. The equity table is NOT stored â€” it is deterministic and
//! disk-cached separately; the tree is rebuilt from the config on load and
//! must produce identical arena sizes (the builder is deterministic).

use std::{
    io::{BufReader, BufWriter, Read, Write},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::save::{read_slice, validate_rnr_values, write_slice};

use super::{
    equity::{EquityTable, NUM_CLASSES},
    PreflopConfig, PreflopSolver, SeatProfile, KIND_ACTION,
};

const MAGIC_LEGACY: &[u8] = b"GTOPREFLOP1\n";
// Older binaries must refuse coupled-deck arenas rather than reinterpret
// their regrets and strategy sums under the original product payoffs.
const MAGIC_COUPLED_DECK: &[u8] = b"GTOPREFLOP2\n";
const MAGIC_BALANCED: &[u8] = b"GTOPREFLOP4\n";
const MAGIC_STRADDLE: &[u8] = b"GTOPREFLOP3\n";
// Per-seat stacks change the tree and its payoffs; older binaries would drop
// the `stacks` field and rebuild an equal-stack game, so they must refuse.
// A superset of v4: model and realization are both required.
pub(super) const MAGIC_STACKS: &[u8] = b"GTOPREFLOP5\n";
// ICM payouts change every terminal's payoff; older binaries would drop the
// `icm` field and continue the arenas as a chip-EV game, so they must refuse.
// A superset of v5 (stacks may be equal or not).
pub(super) const MAGIC_ICM: &[u8] = b"GTOPREFLOP6\n";
// Sizes that follow the action (limpers, callers, position) change raise
// amounts but often not the tree's shape, so the arenas would still fit an
// older binary's rebuilt tree: it must refuse. A superset of v6 (ICM,
// unequal stacks and a straddle may each be present or not).
pub(super) const MAGIC_SIZING: &[u8] = b"GTOPREFLOP7\n";
// A big blind ante changes every payoff but not the tree's shape, so the
// arenas would fit an older binary's rebuilt tree: it would drop `bb_ante`
// and continue them as a game without it, so it must refuse. A superset of
// v7 (each earlier feature may be present or not).
pub(super) const MAGIC_BB_ANTE: &[u8] = b"GTOPREFLOP8\n";

// A straddle set-up beyond the single UTG straddle changes who acts when:
// an older binary would drop `straddle`, rebuild another tree and misread
// the arenas, so it must refuse. A superset of v8.
pub(super) const MAGIC_STRADDLE_SETUP: &[u8] = b"GTOPREFLOP9\n";
// A splash pot changes every payoff but not the tree's shape, so the arenas
// would fit an older binary's rebuilt tree: it would drop `splash` and
// continue them as a game without it, so it must refuse. Version 10: the
// magic stays twelve bytes, so the number is written "A". A superset of v9.
pub(super) const MAGIC_SPLASH: &[u8] = b"GTOPREFLOPA\n";
// The 3-bet rake rule changes preflop fold-win payoffs but not the tree's
// shape, so the arenas would fit an older binary's rebuilt tree: it would
// drop `rake_threebet` and continue them as a no-flop-no-drop game, so it
// must refuse. Version 11: the magic stays twelve bytes, so the number is
// written "B". A superset of v10 (each earlier feature may be present or not).
pub(super) const MAGIC_RAKE3BET: &[u8] = b"GTOPREFLOPB\n";
// The three-player leaf net changes the value of every flop three players
// see but not the tree's shape, so the arenas would fit an older binary's
// rebuilt tree: it would drop `leaf_net_3p` and continue them with those
// flops as check-downs, so it must refuse. Version 12, written "C". A
// superset of v11 (each earlier feature may be present or not).
pub(super) const MAGIC_LEAF3: &[u8] = b"GTOPREFLOPC\n";
// Bounties change every payoff of a tournament game but not the tree's shape,
// so the arenas would fit an older binary's rebuilt tree: it must refuse
// rather than continue them for the prizes alone. Version 13, written "D". A
// superset of v12 (each earlier feature may be present or not).
pub(super) const MAGIC_BOUNTIES: &[u8] = b"GTOPREFLOPD\n";
// The payout net changes the value of a tournament game's flops, again not
// the tree's shape: an older binary would drop `leaf_net_icm` and continue the
// game on the formula alone, so it must refuse. Version 14, written "E". A
// superset of v13 (each earlier feature may be present or not).
pub(super) const MAGIC_LEAF_ICM: &[u8] = b"GTOPREFLOPE\n";
// A side game (stand-up, squid) changes every payoff but not the tree's
// shape: an older binary would drop `side_game` and continue the arenas as a
// game without it, so it must refuse. Version 15, written "F". A superset of
// v14 (each earlier feature may be present or not).
pub(super) const MAGIC_SIDE_GAME: &[u8] = b"GTOPREFLOPF\n";
// Version 16: hero mode with the dial on, including 100% (the free types
// still learn for the readout). All earlier game settings are optional.
const MAGIC_RNR: &[u8] = b"GTOPREFLOPG\n";

fn legacy_multiway_equity_model() -> String {
    "legacy_product".into()
}

#[derive(Serialize, Deserialize)]
struct Header {
    config: PreflopConfig,
    /// Old arenas must continue with the payoff model that generated them.
    #[serde(default = "legacy_multiway_equity_model")]
    multiway_equity_model: String,
    iteration: u32,
    seat_frozen: Vec<bool>,
    seat_profiles: Vec<Option<SeatProfile>>,
    point_locks: Vec<(u32, Vec<f32>)>,
    /// Hero-mode state (defaulted so pre-2026-07-16 saves keep loading).
    #[serde(default)]
    hero: Option<usize>,
    #[serde(default)]
    pre_hero_frozen: Option<Vec<bool>>,
    /// (hero seat, table iteration) when the hero's pre-hero arena blocks
    /// follow the arenas in the file (defaulted: older saves have none, and
    /// older readers simply never read past the arenas).
    #[serde(default)]
    hero_backup: Option<(usize, u32)>,
    /// The point locks changed since the last solve (defaulted: older saves
    /// go on as they are).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    locks_moved: Option<bool>,
    /// Hero mode: they changed since the TABLE's last solve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    table_locks_moved: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rnr: Option<SavedRnr>,
}

/// The seat list binds the compact free blocks to the profiles that
/// produced them. Two different groups of seats can have the same size.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedRnr {
    trust: f32,
    seats: Vec<usize>,
    prune: bool,
}

impl SavedRnr {
    fn validate(&self, header: &Header) -> Result<(), String> {
        crate::rnr::validate_trust(self.trust)?;
        let hero = header.hero.ok_or("preflop RNR requires hero mode")?;
        let n = header.config.positions.len();
        if hero >= n
            || header.seat_profiles.len() != n
            || !header
                .seat_frozen
                .iter()
                .copied()
                .eq((0..n).map(|p| p != hero))
        {
            return Err("preflop RNR requires a valid hero and every other seat frozen".into());
        }
        let ruled = (0..n).filter(|&p| p != hero && header.seat_profiles[p].is_some());
        if self.seats.is_empty() || !self.seats.iter().copied().eq(ruled) {
            return Err("preflop RNR seats do not match the opponent profiles".into());
        }
        Ok(())
    }
}

/// Validate a header's session state against the rebuilt tree BEFORE any of
/// it is installed (the preflop mirror of postflop's `validate_locks`,
/// save.rs). Every consumer of `point_locks` assumes the exact shape â€” the
/// traversal `copy_from_slice`s a forced sigma into an
/// `actions.len() x NUM_CLASSES` buffer and `average_strategy` returns it
/// as one â€” so a malformed entry that reached a live solver would panic at
/// the first query or solve step, under the server's session mutex.
fn validate_header(s: &PreflopSolver, header: &Header) -> Result<(), String> {
    super::validate_profiles(&header.seat_profiles)?;
    if header.seat_frozen.len() != s.n || header.seat_profiles.len() != s.n {
        return Err("save is inconsistent (seat count mismatch)".to_string());
    }
    if let Some(h) = header.hero {
        if h >= s.n {
            return Err(format!(
                "save is inconsistent (hero seat {h}, but the game has {} seats)",
                s.n
            ));
        }
    }
    if let Some((seat, _)) = header.hero_backup {
        if seat >= s.n || header.hero != Some(seat) {
            return Err(format!(
                "save is inconsistent (hero backup for seat {seat}, hero is {:?})",
                header.hero
            ));
        }
    }
    if let Some(f) = &header.pre_hero_frozen {
        if f.len() != s.n {
            return Err(format!(
                "save is inconsistent (pre-hero frozen flags have {} entries for {} seats)",
                f.len(),
                s.n
            ));
        }
    }
    for (idx, sigma) in &header.point_locks {
        let node = s.nodes.get(*idx as usize).ok_or_else(|| {
            format!(
                "point lock at node {idx}: index out of range (tree has {} nodes)",
                s.nodes.len()
            )
        })?;
        if node.kind != KIND_ACTION {
            return Err(format!("point lock at node {idx}: not an action node"));
        }
        let na = node.actions.len();
        if sigma.len() != na * NUM_CLASSES {
            return Err(format!(
                "point lock at node {idx}: sigma has {} entries, expected {na} actions x {NUM_CLASSES} classes = {}",
                sigma.len(),
                na * NUM_CLASSES
            ));
        }
        if let Some(v) = sigma.iter().find(|v| !v.is_finite() || **v < 0.0) {
            return Err(format!(
                "point lock at node {idx}: invalid frequency {v} (must be finite and >= 0)"
            ));
        }
        for h in 0..NUM_CLASSES {
            let sum: f64 = (0..na).map(|a| sigma[a * NUM_CLASSES + h] as f64).sum();
            if (sum - 1.0).abs() > 1e-2 {
                return Err(format!(
                    "point lock at node {idx}: class {} frequencies sum to {sum} (expected 1.0)",
                    super::equity::class_label(h)
                ));
            }
        }
    }
    Ok(())
}

impl PreflopSolver {
    pub fn save_game(&self, path: &str) -> Result<(), String> {
        // Stage into `{path}.tmp`, then rename over the destination (the
        // idiom the server's report writer uses): creating the destination
        // directly truncates the previous valid save BEFORE the new bytes
        // exist, so disk-full or a kill mid-write destroyed the only copy.
        let tmp = format!("{path}.tmp");
        let res = self
            .write_game(&tmp)
            .and_then(|()| std::fs::rename(&tmp, path).map_err(|e| e.to_string()));
        if res.is_err() {
            std::fs::remove_file(&tmp).ok();
        }
        res
    }

    fn write_game(&self, path: &str) -> Result<(), String> {
        let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
        let mut w = BufWriter::new(file);
        let rnr = self.rnr_active().map(|(trust, _)| SavedRnr {
            trust,
            seats: self.trust_seats(),
            prune: self.prune,
        });
        let magic = if rnr.is_some() {
            MAGIC_RNR
        } else if self.cfg.side_game.is_some() {
            MAGIC_SIDE_GAME
        } else if self.cfg.leaf_net_icm.is_some() {
            MAGIC_LEAF_ICM
        } else if self.cfg.has_bounties() {
            MAGIC_BOUNTIES
        } else if self.cfg.leaf_net_3p.is_some() {
            MAGIC_LEAF3
        } else if self.cfg.rake_threebet {
            MAGIC_RAKE3BET
        } else if self.cfg.splash != 0.0 {
            MAGIC_SPLASH
        } else if self.cfg.straddle.is_some() {
            MAGIC_STRADDLE_SETUP
        } else if self.cfg.bb_ante != 0.0 {
            MAGIC_BB_ANTE
        } else if self.cfg.situational_sizing() {
            MAGIC_SIZING
        } else if self.cfg.icm.is_some() {
            MAGIC_ICM
        } else if self.cfg.unequal_stacks() {
            MAGIC_STACKS
        } else if super::balanced_family(&self.cfg.realization)
            || self.cfg.fourbet_mults.is_some()
            || self.cfg.fourbet_mults_by_seat.is_some()
        {
            MAGIC_BALANCED
        } else if self.cfg.utg_straddle {
            MAGIC_STRADDLE
        } else if self.multiway_equity_model() == "legacy_product" {
            MAGIC_LEGACY
        } else {
            MAGIC_COUPLED_DECK
        };
        w.write_all(magic).map_err(|e| e.to_string())?;
        let header = Header {
            config: self.cfg.clone(),
            multiway_equity_model: self.multiway_equity_model().into(),
            iteration: self.iteration,
            seat_frozen: self.seat_frozen.clone(),
            seat_profiles: self.seat_profiles.clone(),
            point_locks: self
                .point_locks
                .iter()
                .map(|(k, v)| (*k, v.clone()))
                .collect(),
            hero: self.hero,
            pre_hero_frozen: self.pre_hero_frozen.clone(),
            hero_backup: self.hero_backup_meta(),
            locks_moved: self.locks_moved.then_some(true),
            table_locks_moved: self.table_locks_moved.then_some(true),
            rnr,
        };
        let hjson = serde_json::to_string(&header).map_err(|e| e.to_string())?;
        w.write_all(hjson.as_bytes()).map_err(|e| e.to_string())?;
        w.write_all(b"\n").map_err(|e| e.to_string())?;
        // SAFETY: callers hold exclusive access (the server serializes solver
        // use through a mutex); no traversal mutates the arenas while we read
        unsafe {
            write_slice(&mut w, self.regrets.slice())?;
            write_slice(&mut w, self.strat_sum.slice())?;
        }
        if let Some(b) = &self.hero_backup {
            write_slice(&mut w, &b.regrets)?;
            write_slice(&mut w, &b.sums)?;
        }
        if let Some(read) = header.rnr {
            let hero = self.hero.expect("RNR has a hero");
            let initial;
            let free = match self.pf_free.as_ref() {
                Some(f) if f.hero == hero && f.seats == read.seats => f,
                _ => {
                    // The dial or hero changed before the first round.
                    initial = self.new_pf_free(hero, read.seats);
                    &initial
                }
            };
            // SAFETY: as for the table arenas, no traversal is running.
            unsafe {
                write_slice(&mut w, free.regrets.slice())?;
                write_slice(&mut w, free.strat.slice())?;
            }
        }
        w.flush().map_err(|e| e.to_string())?;
        // the data must be durable before the rename unlinks the old save
        w.get_ref().sync_all().map_err(|e| e.to_string())
    }

    pub fn load_game(path: &str, eq: Arc<EquityTable>) -> Result<PreflopSolver, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut r = BufReader::new(file);
        let mut magic = [0u8; 12];
        r.read_exact(&mut magic).map_err(|e| e.to_string())?;
        if magic != MAGIC_LEGACY
            && magic != MAGIC_COUPLED_DECK
            && magic != MAGIC_STRADDLE
            && magic != MAGIC_BALANCED
            && magic != MAGIC_STACKS
            && magic != MAGIC_ICM
            && magic != MAGIC_SIZING
            && magic != MAGIC_BB_ANTE
            && magic != MAGIC_STRADDLE_SETUP
            && magic != MAGIC_SPLASH
            && magic != MAGIC_RAKE3BET
            && magic != MAGIC_LEAF3
            && magic != MAGIC_BOUNTIES
            && magic != MAGIC_LEAF_ICM
            && magic != MAGIC_SIDE_GAME
            && magic != MAGIC_RNR
        {
            return Err("not a preflop game save".to_string());
        }
        let rnr = magic == MAGIC_RNR;
        let side_game = magic == MAGIC_SIDE_GAME || rnr;
        // from v15 on the payout net is present or not, like the rest
        let leaf_icm = magic == MAGIC_LEAF_ICM || side_game;
        // from v14 on bounties are present or not, like the rest
        let bounties = magic == MAGIC_BOUNTIES || leaf_icm;
        // from v13 on the three-player net is present or not, like the rest
        let leaf3 = magic == MAGIC_LEAF3 || bounties;
        // from v12 on the 3-bet rake rule is present or not, like the rest
        let rake_threebet = magic == MAGIC_RAKE3BET || leaf3;
        let splash = magic == MAGIC_SPLASH || rake_threebet;
        // from v10 on a straddle set-up is present or not, like the rest
        let setup = magic == MAGIC_STRADDLE_SETUP;
        // from v9 on a big blind ante is present or not, like the rest
        let bb_ante = magic == MAGIC_BB_ANTE || setup || splash;
        // from v7 on, the earlier features are each present or not
        let sizing = magic == MAGIC_SIZING || bb_ante;
        let mut line = Vec::new();
        loop {
            let mut b = [0u8; 1];
            r.read_exact(&mut b).map_err(|e| e.to_string())?;
            if b[0] == b'\n' {
                break;
            }
            line.push(b[0]);
        }
        // V1 predates explicit model provenance; V2 must never silently
        // substitute that default when its required provenance is missing.
        let raw_header: serde_json::Value =
            serde_json::from_slice(&line).map_err(|e| e.to_string())?;
        if (magic == MAGIC_COUPLED_DECK
            || magic == MAGIC_STRADDLE
            || magic == MAGIC_BALANCED
            || magic == MAGIC_STACKS
            || magic == MAGIC_ICM
            || sizing)
            && raw_header.get("multiway_equity_model").is_none()
        {
            return Err("preflop v2 save is missing its multiway equity model".into());
        }
        if (magic == MAGIC_BALANCED || magic == MAGIC_STACKS || magic == MAGIC_ICM || sizing)
            && raw_header
                .get("config")
                .and_then(|c| c.get("realization"))
                .is_none()
        {
            return Err("preflop v4 save is missing its heads-up realization model".into());
        }
        // A JSON map only retains the last occurrence of a key. Decode
        // v16 from the original bytes so conflicting trust, seat or hero
        // fields are rejected, even when the last value looks valid.
        let header: Header = if rnr {
            drop(raw_header);
            serde_json::from_slice(&line)
        } else {
            serde_json::from_value(raw_header)
        }
        .map_err(|e| e.to_string())?;
        if rnr != header.rnr.is_some() {
            return Err("preflop RNR requires v16 format and the read settings".into());
        }
        if let Some(read) = &header.rnr {
            read.validate(&header)?;
        }
        if !rnr && side_game != header.config.side_game.is_some() {
            return Err(
                "saves of a game with a side game require preflop v15 format and its settings"
                    .into(),
            );
        }
        if !side_game && leaf_icm != header.config.leaf_net_icm.is_some() {
            return Err(
                "saves of a game with the payout net require preflop v14 format and the net's name"
                    .into(),
            );
        }
        if !leaf_icm && bounties != header.config.has_bounties() {
            return Err("saves of a game with bounties require preflop v13 format and them".into());
        }
        if !bounties && leaf3 != header.config.leaf_net_3p.is_some() {
            return Err(
                "saves of a game with the three-player leaf net require preflop v12 format and the net's name".into(),
            );
        }
        if !leaf3 && rake_threebet != header.config.rake_threebet {
            return Err(
                "3-bet rake saves require preflop v11 format and their rake setting".into(),
            );
        }
        if !rake_threebet && splash != (header.config.splash != 0.0) {
            return Err("splash pot saves require preflop v10 format and their splash".into());
        }
        if !rake_threebet && !splash && setup != header.config.straddle.is_some() {
            return Err("straddle set-ups require preflop v9 format and their settings".into());
        }
        if !rake_threebet && !setup && !splash && bb_ante != (header.config.bb_ante != 0.0) {
            return Err("big blind ante saves require preflop v8 format and their ante".into());
        }
        if !bb_ante && sizing != header.config.situational_sizing() {
            return Err(
                "action-dependent raise sizes require preflop v7 format and their settings".into(),
            );
        }
        if !sizing && (magic == MAGIC_ICM) != header.config.icm.is_some() {
            return Err("ICM saves require preflop v6 format and their payouts".into());
        }
        if !sizing
            && magic != MAGIC_ICM
            && (magic == MAGIC_STACKS) != header.config.unequal_stacks()
        {
            return Err(
                "unequal-stack saves require preflop v5 format and their per-seat stacks".into(),
            );
        }
        if !sizing
            && magic != MAGIC_BALANCED
            && magic != MAGIC_STACKS
            && magic != MAGIC_ICM
            && (magic == MAGIC_STRADDLE) != header.config.utg_straddle
        {
            return Err(
                "UTG straddle saves require preflop v3 format and explicit straddle metadata"
                    .into(),
            );
        }
        let mut s = PreflopSolver::new_with_saved_arenas(
            header.config.clone(),
            eq,
            header.hero_backup.map(|(seat, _)| seat),
            header
                .rnr
                .as_ref()
                .map_or(&[], |read| read.seats.as_slice()),
        )?;
        s.set_multiway_equity_model(&header.multiway_equity_model)?;
        // Refuse malformed session state here, while nothing depends on it:
        // installed unchecked it would panic at the first query instead.
        validate_header(&s, &header)?;
        // SAFETY: `s` is exclusively ours; nothing else touches its arenas
        unsafe {
            read_slice(&mut r, s.regrets.slice_mut())?;
            read_slice(&mut r, s.strat_sum.slice_mut())?;
        }
        s.iteration = header.iteration;
        s.seat_frozen = header.seat_frozen;
        s.seat_profiles = header.seat_profiles;
        s.point_locks = header.point_locks.into_iter().collect();
        s.locks_moved = header.locks_moved.unwrap_or(false);
        s.table_locks_moved = header.table_locks_moved.unwrap_or(false);
        s.hero = header.hero;
        s.pre_hero_frozen = header.pre_hero_frozen;
        if let Some((seat, iteration)) = header.hero_backup {
            let total: usize = s.seat_blocks(seat).iter().map(|b| b.1).sum();
            let mut regrets = vec![0f32; total];
            let mut sums = vec![0f32; total];
            read_slice(&mut r, &mut regrets)?;
            read_slice(&mut r, &mut sums)?;
            s.set_hero_backup(Some(super::HeroBackup {
                seat,
                iteration,
                regrets,
                sums,
            }));
        }
        if let Some(read) = header.rnr {
            // Restore directly: set_trust would clear the hero's average
            // and reset the iteration we just read.
            s.trust = Some(read.trust);
            s.prune = read.prune;
            s.sync_pf_free();
            let free = s.pf_free.as_ref().ok_or("missing preflop RNR seats")?;
            // SAFETY: like the table above, the loader owns the whole solver.
            unsafe {
                let regrets = free.regrets.slice_mut();
                read_slice(&mut r, regrets)?;
                validate_rnr_values(regrets, false)?;
                let strategy = free.strat.slice_mut();
                read_slice(&mut r, strategy)?;
                validate_rnr_values(strategy, true)?;
            }
            if r.read(&mut [0]).map_err(|e| e.to_string())? != 0 {
                return Err("unexpected trailing data in preflop RNR save".into());
            }
        }
        // The learned correction is not saved: recompute it from the loaded
        // averages. A solve measures against exactly these values and is
        // left priced with them when it ends (leaf_settle), so the loaded
        // game shows the EVs and the gap the solve reported.
        if s.iteration > 0 {
            s.refresh_leaf_values();
            s.refresh_leaf3_values();
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use super::*;

    fn fixture() -> PreflopSolver {
        static EQ: OnceLock<Arc<EquityTable>> = OnceLock::new();
        let cfg = PreflopConfig {
            bb_ante: 0.0,
            splash: 0.0,
            side_game: None,
            leaf_net: None,
            leaf_net_3p: None,
            leaf_net_icm: None,
            card_removal: false,
            limper_extra: 0.0,
            caller_extra: 0.0,
            raise_mults_oop: None,
            fourbet_mults_oop: None,
            utg_straddle: false,
            straddle: None,
            positions: vec!["BTN".into(), "SB".into(), "BB".into()],
            stack: 2.0,
            stacks: None,
            posts: vec![0.0, 0.5, 1.0],
            ante: 0.0,
            limp: false,
            open_raises: vec![],
            raise_mults: vec![],
            max_raises: 1,
            add_allin: true,
            allin_threshold: 0.85,
            rake_pct: 0.0,
            rake_cap: 0.0,
            no_flop_no_drop: true,
            rake_threebet: false,
            realization: "raw".into(),
            call_only_seats: vec![],
            open_raises_by_seat: None,
            fourbet_mults: None,
            fourbet_mults_by_seat: None,
            raise_mults_by_seat: None,
            icm: None,
        };
        PreflopSolver::new(
            cfg,
            EQ.get_or_init(|| Arc::new(EquityTable::build(8))).clone(),
        )
        .unwrap()
    }

    fn rewrite_model(path: &str, model: Option<&str>) {
        let bytes = std::fs::read(path).unwrap();
        let start = MAGIC_LEGACY.len();
        let end = start + bytes[start..].iter().position(|&b| b == b'\n').unwrap();
        let mut header: serde_json::Value = serde_json::from_slice(&bytes[start..end]).unwrap();
        if let Some(model) = model {
            header["multiway_equity_model"] = model.into();
        } else {
            header
                .as_object_mut()
                .unwrap()
                .remove("multiway_equity_model");
        }
        let mut out = bytes[..start].to_vec();
        out.extend(serde_json::to_vec(&header).unwrap());
        out.extend_from_slice(&bytes[end..]);
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn multiway_save_preserves_version_and_old_arenas() {
        let mut original = fixture();
        let path =
            std::env::temp_dir().join(format!("gtopen-multiway-save-{}.gtop", std::process::id()));
        let path = path.to_str().unwrap();
        for model in ["coupled_deck_v1", "legacy_product"] {
            original.iteration = 0;
            unsafe {
                original.regrets.slice_mut().fill(0.0);
                original.strat_sum.slice_mut().fill(0.0);
            }
            original.set_multiway_equity_model(model).unwrap();
            original.iteration = 37;
            unsafe {
                original.regrets.slice_mut()[0] = 1.25;
                original.strat_sum.slice_mut()[0] = 3.75;
            }
            original.save_game(path).unwrap();
            let saved = std::fs::read(path).unwrap();
            let expected_magic = if model == "legacy_product" {
                MAGIC_LEGACY
            } else {
                MAGIC_COUPLED_DECK
            };
            assert_eq!(&saved[..expected_magic.len()], expected_magic);
            let loaded = PreflopSolver::load_game(path, original.eq.clone()).unwrap();
            assert_eq!(loaded.multiway_equity_model(), model);
            assert_eq!(loaded.iteration, 37);
            unsafe {
                assert_eq!(loaded.regrets.slice(), original.regrets.slice());
                assert_eq!(loaded.strat_sum.slice(), original.strat_sum.slice());
            }
            if model == "coupled_deck_v1" {
                rewrite_model(path, None);
                assert!(PreflopSolver::load_game(path, original.eq.clone())
                    .err()
                    .unwrap()
                    .contains("missing its multiway equity model"));
            }
        }
        // Files predating this field are legacy, even under a new default.
        rewrite_model(path, None);
        let loaded = PreflopSolver::load_game(path, original.eq.clone()).unwrap();
        assert_eq!(loaded.multiway_equity_model(), "legacy_product");
        assert_eq!(loaded.iteration, 37);
        unsafe {
            assert_eq!(loaded.regrets.slice(), original.regrets.slice());
            assert_eq!(loaded.strat_sum.slice(), original.strat_sum.slice());
        }
        // A future/unknown payoff model must never silently reinterpret arenas.
        rewrite_model(path, Some("unknown_future_model"));
        assert!(PreflopSolver::load_game(path, original.eq.clone()).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
