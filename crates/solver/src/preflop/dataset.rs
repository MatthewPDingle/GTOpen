//! Optional measured entry contexts. Old HUD profiles remain compatible.
use serde::{Deserialize, Serialize};

use super::{BucketPolicy, PreflopConfig};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatasetModel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contextual_reraise: Option<String>,
    pub site: String,
    pub min_players: usize,
    pub max_players: usize,
    pub ante: bool,
    #[serde(default)]
    pub small_blind_bb: Option<f64>,
    pub empirical_opening: bool,
    pub scope: String,
    pub rows: Vec<DatasetRow>,
    /// Shared policies avoid repeating extrapolated contexts in every row.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub response_policies: Vec<BucketPolicy>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub response_notes: std::collections::BTreeMap<String, String>,
    /// How the answers to a raise move with the raiser's seat and the size
    /// faced: one `TILT_LEN` table per situation in `TILT_KEYS` (see `tilt`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub raise_tilts: RaiseTilts,
    /// How every answer moves with the spot (spot_rule.rs). Used in place of
    /// `raise_tilts` when a model has both, which older versions of GTOpen read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spot_rule: Option<super::spot_rule::SpotRule>,
}

pub type RaiseTilts = std::collections::BTreeMap<String, Vec<f32>>;

pub const TILT_KEYS: [&str; 5] = [
    "raise",
    "squeeze",
    "reraise",
    "cold_reraise",
    "limp_defense",
];
const TILT_CONTEXT: usize = 21;
const TILT_HAND: usize = 5;
/// [context][hand feature][fold, call, raise, jam]
pub const TILT_LEN: usize = TILT_CONTEXT * TILT_HAND * 4;

pub(super) fn valid_tilts(tilts: &RaiseTilts) -> bool {
    tilts.iter().all(|(key, t)| {
        TILT_KEYS.contains(&key.as_str())
            && t.len() == TILT_LEN
            && t.iter().all(|v| v.is_finite() && v.abs() <= 50.0)
    })
}

/// The spot a raise is answered in. Roles as in `DatasetRow`.
#[derive(Debug, Clone, Copy)]
pub(super) struct RaiseSpot {
    pub heads_up: bool,
    pub role: i32,
    pub raiser: i32,
    /// TO amount faced, never more than the player's own stack (bb).
    pub faced: f64,
    /// The smaller of the player's stack and the biggest other live one (bb).
    pub effective: f64,
}

/// Move a policy's log odds by the spot. docs/raise_corrections.md lists the
/// features in the table's order; whoever fits a table must use the same ones.
pub(super) fn tilt(policy: &BucketPolicy, table: &[f32], spot: &RaiseSpot) -> BucketPolicy {
    let mut c = [0f64; TILT_CONTEXT];
    let own = match spot.role {
        -2 => 0,
        -1 => 1,
        _ => 2,
    };
    if !spot.heads_up {
        let seat = spot.raiser.max(-1) + 1; // blinds, BTN, CO, HJ, LJ, earlier
        c[seat.min(5) as usize] = 1.0;
        c[6 + own] = seat as f64 / 4.0;
    }
    let f = (spot.faced.clamp(2.0, 60.0) / 2.0).ln();
    let big = if spot.faced > 5.0 { 1.0 } else { 0.0 };
    let q = if spot.effective > 0.0 {
        (spot.faced / spot.effective).min(1.0)
    } else {
        0.0
    };
    c[9..15].copy_from_slice(&[f, f * f, big, big * f, q, big * q]);
    c[15 + own] = 1.0;
    if spot.effective > 0.0 {
        c[18 + own] = (spot.effective.clamp(5.0, 100.0) / 25.0).ln();
    }
    // the spot is the same for all hands: fold it in once
    let mut by_hand = [[0f64; 4]; TILT_HAND];
    for (i, c) in c.iter().enumerate().filter(|(_, c)| **c != 0.0) {
        for (j, row) in by_hand.iter_mut().enumerate() {
            for (a, v) in row.iter_mut().enumerate() {
                *v += c * table[(i * TILT_HAND + j) * 4 + a] as f64;
            }
        }
    }
    let mut out = policy.clone();
    for h in 0..169 {
        let (r, k) = (h / 13, h % 13);
        let hand = [
            1.0,
            r.max(k) as f64 / 12.0 - 0.6,
            r.min(k) as f64 / 12.0 - 0.4,
            (r == k) as u8 as f64,
            (r > k) as u8 as f64,
        ];
        let (call, raise, jam) = (
            policy.call[h] as f64,
            policy.raise[h] as f64,
            policy.jam[h] as f64,
        );
        let mut odds = [1.0 - call - raise - jam, call, raise, jam].map(|p| p.max(1e-6).ln());
        for (a, z) in odds.iter_mut().enumerate() {
            *z += (0..TILT_HAND).map(|j| hand[j] * by_hand[j][a]).sum::<f64>();
        }
        let top = odds.iter().copied().fold(f64::MIN, f64::max);
        let odds = odds.map(|z| (z - top).exp());
        let total: f64 = odds.iter().sum();
        out.call[h] = (odds[1] / total) as f32;
        out.raise[h] = (odds[2] / total) as f32;
        out.jam[h] = (odds[3] / total) as f32;
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatasetRow {
    pub players: usize,
    /// BTN=0, CO=1, continuing backwards; SB=-1, BB=-2.
    pub role: i32,
    pub open_raise: f64,
    pub open_limp: f64,
    pub iso_raise: f64,
    pub limp_behind: f64,
    #[serde(default)]
    pub opening: Option<BucketPolicy>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub responses: std::collections::BTreeMap<String, usize>,
}

impl DatasetModel {
    pub fn validate(&self) -> Result<(), String> {
        if let Some(version) = &self.contextual_reraise {
            super::contextual::validate_version(version)?;
        }
        if !(2..=9).contains(&self.min_players)
            || self.max_players < self.min_players
            || self.max_players > 9
            || self.rows.is_empty()
            || self.rows.len() > 72
        {
            return Err("dataset: invalid player coverage".into());
        }
        let mut seen = std::collections::HashSet::new();
        if self.response_policies.len() > 512 {
            return Err("dataset: too many response policies".into());
        }
        let shaped = |p: &BucketPolicy| -> bool {
            p.valid_sizing()
                && p.call.len() == 169
                && p.raise.len() == 169
                && p.jam.len() == 169
                && (0..169).all(|h| {
                    let v = [p.call[h], p.raise[h], p.jam[h]];
                    v.iter().all(|x| x.is_finite() && *x >= 0.0)
                        && v.iter().sum::<f32>() <= 1.000001
                })
        };
        if !valid_tilts(&self.raise_tilts) {
            return Err("dataset: invalid raise tilts".into());
        }
        if self.spot_rule.as_ref().is_some_and(|r| !r.valid()) {
            return Err("dataset: invalid spot rule".into());
        }
        if self.response_policies.iter().any(|p| !shaped(p)) {
            return Err("dataset: invalid response probabilities".into());
        }
        if self
            .small_blind_bb
            .is_some_and(|v| !v.is_finite() || v <= 0.0 || v > 1.0)
        {
            return Err("dataset: invalid small blind ratio".into());
        }
        for r in &self.rows {
            for (key, index) in &r.responses {
                if ![
                    "limps",
                    "raise",
                    "squeeze",
                    "reraise",
                    "cold_reraise",
                    "limp_defense",
                    "raise_2.5",
                    "raise_3.5",
                    "raise_5",
                    "raise_999",
                    "limps_paid_1",
                    "limps_paid_2",
                    "limps_paid_3",
                    "limps_free_1",
                    "limps_free_2",
                    "limps_free_3",
                ]
                .contains(&key.as_str())
                    || *index >= self.response_policies.len()
                {
                    return Err("dataset: invalid response reference".into());
                }
            }
            if !(2..=9).contains(&r.players)
                || r.role < -2
                || r.role >= r.players as i32 - 2
                || !seen.insert((r.players, r.role))
            {
                return Err("dataset: invalid or duplicate position".into());
            }
            for (a, b) in [(r.open_raise, r.open_limp), (r.iso_raise, r.limp_behind)] {
                if !a.is_finite() || !b.is_finite() || a < 0.0 || b < 0.0 || a + b > 100.000001 {
                    return Err("dataset: entry frequencies must be disjoint percentages".into());
                }
            }
            if self.empirical_opening != r.opening.is_some() {
                return Err("dataset: empirical openings need a policy for every context".into());
            }
            if let Some(p) = &r.opening {
                if !shaped(p) {
                    return Err("dataset: invalid opening probabilities or sizes".into());
                }
                if p.call.len() != 169 || p.raise.len() != 169 || p.jam.len() != 169 {
                    return Err("dataset: opening policies require 169 hands".into());
                }
                for h in 0..169 {
                    let vals = [p.call[h], p.raise[h], p.jam[h]];
                    if vals.iter().any(|v| !v.is_finite() || *v < 0.0)
                        || vals.iter().sum::<f32>() > 1.000001
                    {
                        return Err("dataset: invalid per-hand probabilities".into());
                    }
                }
            }
        }
        Ok(())
    }

    /// A seat as measured data names it: BTN=0, CO=1, ...; SB=-1, BB=-2.
    pub(super) fn role_of(cfg: &PreflopConfig, seat: usize) -> i32 {
        let blinds: Vec<usize> = (0..cfg.posts.len())
            .filter(|&s| cfg.posted_blind(s))
            .collect();
        if blinds.last() == Some(&seat) {
            -2
        } else if blinds.contains(&seat) {
            -1
        } else {
            (seat + 1..cfg.posts.len())
                .filter(|&s| !cfg.posted_blind(s))
                .count() as i32
        }
    }

    pub fn resolve(&self, cfg: &PreflopConfig, seat: usize) -> Result<&DatasetRow, String> {
        let role = Self::role_of(cfg, seat);
        self.rows
            .iter()
            .find(|r| r.players == cfg.posts.len() && r.role == role)
            .ok_or_else(|| "dataset: this table position has no supplied context".into())
    }

    /// Whether the hands behind this model were played with a straddle. Without
    /// one the big blind never decides first in: its range there only stands
    /// for the free check, and every hand "calls".
    pub(super) fn knows_straddles(&self, cfg: &PreflopConfig) -> bool {
        self.resolve(cfg, cfg.posts.len() - 1)
            .ok()
            .and_then(|r| r.opening.as_ref())
            .is_some_and(|p| p.call.iter().any(|&c| c < 0.99))
    }

    /// Whether the model is carried over to a straddled game it never saw.
    pub(super) fn straddle_is_new(&self, cfg: &PreflopConfig) -> bool {
        cfg.has_straddle() && !self.knows_straddles(cfg)
    }

    pub fn note(&self, cfg: &PreflopConfig) -> String {
        let mut note = format!(
            "{} · {}. {}",
            self.site,
            if !self.response_policies.is_empty() {
                "known-card policies in validated situations; each tab identifies its source"
            } else if self.empirical_opening {
                "opening hand probabilities learned from histories; other ranges inferred"
            } else {
                "entry frequencies learned by position/player count; hand composition inferred"
            },
            self.scope
        );
        if cfg.posts.len() < self.min_players || cfg.posts.len() > self.max_players {
            note.push_str(&format!(
                " Table size extrapolated: {} players; source {}–{}.",
                cfg.posts.len(),
                self.min_players,
                self.max_players
            ));
        }
        if cfg.has_ante() != self.ante {
            note.push_str(" Ante format differs from the source; transfer is unvalidated.");
        }
        if cfg.splash != 0.0 {
            note.push_str(" Splash pot: source hands have none; transfer is unvalidated.");
        }
        if self.straddle_is_new(cfg) {
            note.push_str(if cfg.utg_straddle {
                " Live UTG straddle:"
            } else {
                " Live straddle:"
            });
            note.push_str(" source histories are unstraddled; transferred hand policies and sizes are estimates, not measured straddle behavior.");
            note.push_str(" BB unopened entry is inferred from aggregate stats; its unstraddled free-check placeholder is not a paid calling range.");
        }
        if let Some(sb) = self.small_blind_bb {
            let blinds: Vec<f64> = cfg
                .posts
                .iter()
                .enumerate()
                .filter(|(s, _)| cfg.posted_blind(*s))
                .map(|(_, p)| *p)
                .collect();
            if blinds.len() >= 2 && (blinds[0] / blinds[blinds.len() - 1] - sb).abs() > 1e-6 {
                note.push_str(" Blind ratio differs from the source; transfer is unvalidated.");
            }
        }
        note
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers come from a separate implementation of the rule in
    /// docs/raise_corrections.md, on the same made-up table.
    #[test]
    fn tilt_follows_the_written_rule() {
        let table: Vec<f32> = (0..TILT_LEN)
            .map(|i| ((i * 37 % 11) as f32 - 5.0) / 20.0)
            .collect();
        let policy = BucketPolicy {
            raise_multiples: vec![],
            raise_sizes: vec![],
            call: vec![0.2; 169],
            raise: vec![0.3; 169],
            jam: vec![0.05; 169],
            raise_size: "max".into(),
        };
        let spot = |heads_up, role, raiser, faced, effective| RaiseSpot {
            heads_up,
            role,
            raiser,
            faced,
            effective,
        };
        for (spot, hand, want) in [
            (spot(false, 0, 2, 7.5, 24.0), 20, [0.1601, 0.24817, 0.08983]),
            (
                spot(false, 0, 2, 7.5, 24.0),
                155,
                [0.11011, 0.27107, 0.07864],
            ),
            (
                spot(true, -2, -1, 2.0, 40.0),
                168,
                [0.26995, 0.311, 0.03977],
            ),
            (
                spot(false, -2, 5, 2.2, 18.0),
                0,
                [0.14187, 0.33714, 0.06883],
            ),
        ] {
            let p = tilt(&policy, &table, &spot);
            for (got, want) in [p.call[hand], p.raise[hand], p.jam[hand]].iter().zip(want) {
                assert!(
                    (got - want).abs() < 2e-5,
                    "{spot:?} hand {hand}: {got} vs {want}"
                );
            }
        }
        // an empty table changes nothing, and bad tables are refused
        let same = tilt(&policy, &[0.0; TILT_LEN], &spot(false, 0, 2, 7.5, 24.0));
        assert!((same.call[33] - 0.2).abs() < 1e-6 && (same.jam[33] - 0.05).abs() < 1e-6);
        let one = |key: &str, t: Vec<f32>| valid_tilts(&RaiseTilts::from([(key.into(), t)]));
        assert!(one("raise", table.clone()));
        assert!(!one("open", table.clone()));
        assert!(!one("raise", vec![0.0; 7]));
        assert!(!one("raise", vec![f32::NAN; TILT_LEN]));
    }
}
