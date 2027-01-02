//! Shared solves: flop solves an app user chose to give to the public pool
//! (the app's SHARE SOLVES switch, `crates/server/src/share.rs`, and
//! docs/contribute-compute.md, "Shared solves from the app").
//!
//! What the app shares is the user's OWN SOLVE as it finished: the flop, the
//! two ranges, the pot, stacks and rake, the bet sizes it was solved with
//! ([`OwnTree`]) and the per-class results. Nothing is solved a second time
//! (the user asked for that, 2026-12-11: sharing must not double the work).
//! Such an example says `"menu": "own"` and carries its `tree`, so training
//! picks or skips solves with other bet sizes on purpose, and a checker can
//! solve the same tree again.
//!
//! Before that (format v1, and still as an opt-in that is off) the app
//! shared the SITUATION, solved once more on the pool's one fixed menu
//! ([`crate::datagen::MENU`]): values on one menu compare with the pool's.
//! Those examples say `"menu": "lean-v2"` and carry no tree.
//!
//! Only ranges a GTOpen preflop solve produced are shared, never ranges
//! somebody typed or pasted in (the dataset promises it holds no ranges from
//! charts or other solvers). The server therefore keeps what the Preflop Lab
//! exported ([`Situation`], from `PreflopSolver::share_situation`) and
//! shares a solved spot only when its ranges are those of an export
//! ([`Situation::matches`], [`Situation::same_ranges`]).
//!
//! A batch of examples is one file, `user/<sender>/<batch>.jsonl.gz` in the
//! dataset: a [`UserHeader`] line, [`UserExample`] lines, a done line. The
//! inputs cannot be regenerated from a number, so `solve-cli datagen verify`
//! checks every example for plausibility and re-solves a sample, an own
//! solve on its own stored bet sizes.

use serde::{Deserialize, Serialize};

use crate::{
    cards::{combo_from_index, parse_cards, rank, suit},
    datagen::{self, ExampleInputs, ExampleRecord},
    game::SpotConfig,
    preflop::equity::{class_index, NUM_CLASSES},
    range::Range,
    tree::{BetSize, StreetSizing, TreeConfig},
};

/// Format name of a file of shared solves.
pub const USER_FORMAT: &str = "gtopen-user-solves";
/// Version 2 names each example's menu and holds own solves with their bet
/// sizes; version 1 files (pool menu only, said once in the header) stay
/// valid.
pub const USER_FORMAT_VERSION: u32 = 2;
/// The `menu` of a user's own solve: its bet sizes are in the example's
/// `tree`.
pub const MENU_OWN: &str = "own";
/// An own solve less accurate than this (% of the pot) is not shared.
pub const OWN_MAX_EXPLOIT: f64 = 1.0;
/// How a checker solves an own solve again: to the accuracy the example
/// says it has but never finer than this (% of the pot), in at most this
/// many rounds, and allowed this many times the difference a pooled example
/// is (`solve-cli datagen verify`).
pub const OWN_CHECK_TARGET: f64 = 0.1;
pub const OWN_CHECK_ITERATIONS: u32 = 3000;
pub const OWN_CHECK_SLACK: f64 = 2.0;
/// Most sizes one list of a stored tree may hold, most raises a street, and
/// the largest tree a checker builds from a stranger's sizes.
pub const OWN_MAX_SIZES: usize = 8;
pub const OWN_MAX_RAISES: u8 = 20;
pub const OWN_MAX_NODES: usize = 40_000_000;
/// Shared examples take job numbers from here up to [`USER_JOB_SPAN`] more:
/// below the real-range leaf numbers (`datagen::LEAF_JOB_BASE`) and far
/// above any contributor's block.
pub const USER_JOB_BASE: u64 = 700_000_000_000;
pub const USER_JOB_SPAN: u64 = 100_000_000_000;
/// Weight given to every hand a shared range does not hold, as a share of
/// its most played hand, so the flop solve prices those hands too
/// (`datagen::export_range`).
pub const TOKEN: f32 = 0.0001;
/// Most examples one file may hold.
pub const MAX_EXAMPLES: usize = 200;
/// What a shared example may say it came from.
pub const SOURCES: [&str; 3] = ["postflop", "report", "my-hands"];
/// Accuracy and round limit of a shared solve: the pool's own.
pub const TARGET_PCT: f64 = 0.5;
pub const MAX_ITERATIONS: u32 = 1000;
/// A Preflop Lab game solved for fewer rounds than this is not shared: its
/// ranges are still close to where the solve started.
pub const MIN_ROUNDS: u32 = 50;

/// The table a situation comes from: tags for picking examples, nothing a
/// solve needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Table {
    /// Seats in the preflop game.
    pub players: u8,
    /// Deepest starting stack, bb.
    pub stack_bb: f64,
    /// All dead antes in the pot, bb.
    pub ante_bb: f64,
    pub straddle: bool,
}

/// A heads-up flop situation of a solved Preflop Lab game, as the Lab
/// exported it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Situation {
    /// Class weights exactly as the export's range text holds them (three
    /// decimals), out of position first: what a spot built from the export
    /// is matched against.
    pub range: [Vec<f32>; 2],
    pub pot_bb: f64,
    pub stack_bb: f64,
    /// A fraction of the pot (0.05 = 5%).
    pub rake_pct: f64,
    pub rake_cap_bb: f64,
    /// limped, srp, 3bet or 4bet.
    pub pot_type: String,
    /// Out of position first.
    pub seats: [String; 2],
    pub table: Table,
}

fn fnv(h: u64, x: u64) -> u64 {
    let mut h = h;
    for b in x.to_le_bytes() {
        h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The weight every combo of each class has in `range`, or None when the
/// combos of some class differ: such a range was edited by hand (an export
/// of the Preflop Lab weighs a class as a whole).
pub fn class_weights(range: &Range) -> Option<Vec<f32>> {
    let mut w: Vec<Option<f32>> = vec![None; NUM_CLASSES];
    for (i, &weight) in range.weights.iter().enumerate() {
        let (c1, c2) = combo_from_index(i);
        let (r1, r2) = (rank(c1), rank(c2));
        let k = class_index(r1.max(r2), r1.min(r2), suit(c1) == suit(c2));
        match w[k] {
            None => w[k] = Some(weight),
            Some(x) if (x - weight).abs() > 1e-4 => return None,
            _ => {}
        }
    }
    Some(w.into_iter().map(|x| x.unwrap_or(0.0)).collect())
}

fn same_weights(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 6e-4)
}

fn same_amount(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6 * a.abs().max(1.0)
}

impl Situation {
    /// True when a spot with these class weights, pot and stack (bb) is this
    /// export as the Lab wrote it.
    pub fn matches(&self, oop: &[f32], ip: &[f32], pot_bb: f64, stack_bb: f64) -> bool {
        same_weights(&self.range[0], oop)
            && same_weights(&self.range[1], ip)
            && same_amount(self.pot_bb, pot_bb)
            && same_amount(self.stack_bb, stack_bb)
    }

    /// True when these class weights are this export's two ranges as the Lab
    /// wrote them, whatever the pot and stacks (My Hands solves the export's
    /// ranges with the pot and stacks of the hand that was played).
    pub fn same_ranges(&self, oop: &[f32], ip: &[f32]) -> bool {
        same_weights(&self.range[0], oop) && same_weights(&self.range[1], ip)
    }

    /// The range as the pool takes it: its most played hand at 1, and a
    /// token on every hand it does not hold.
    fn pool_range(&self, side: usize) -> Vec<f32> {
        let max = self.range[side].iter().cloned().fold(0f32, f32::max);
        let scaled: Vec<f32> = self.range[side]
            .iter()
            .map(|&w| if max > 0.0 { w / max } else { 0.0 })
            .collect();
        datagen::export_range(&scaled, TOKEN)
    }

    /// A number for this situation: the same ranges, pot, stack and rake
    /// give the same number on every machine.
    pub fn key(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for side in 0..2 {
            for &w in &self.pool_range(side) {
                h = fnv(h, (w as f64 * 1e7).round() as u64);
            }
        }
        for x in [self.pot_bb, self.stack_bb, self.rake_cap_bb] {
            h = fnv(h, (x * 100.0).round() as u64);
        }
        fnv(h, (self.rake_pct * 1e6).round() as u64)
    }

    /// The pool example this situation is on `board` (a flop). Its job
    /// number is the situation's and its index the flop's, so one situation
    /// on one flop is one example wherever it is solved.
    pub fn inputs(&self, board: &str) -> Result<ExampleInputs, String> {
        let index = flop_index(board)?;
        let r2 = |x: f64| (x * 100.0).round() / 100.0;
        let ex = ExampleInputs {
            job: USER_JOB_BASE + self.key() % USER_JOB_SPAN,
            index,
            board: board.to_string(),
            pot_type: self.pot_type.clone(),
            pot_bb: r2(self.pot_bb),
            stack_bb: r2(self.stack_bb),
            rake_pct: self.rake_pct,
            rake_cap_bb: self.rake_cap_bb,
            range: [self.pool_range(0), self.pool_range(1)],
            attempt: 0,
            pot_scale: 1.0,
            situation: None,
        };
        match datagen::check_real_inputs(&ex) {
            Some(why) => Err(why),
            None => Ok(ex),
        }
    }
}

/// The number of a flop, the same in any order of its cards: an example's
/// `index`.
fn flop_index(board: &str) -> Result<u32, String> {
    let mut cards = parse_cards(board)?;
    if cards.len() != 3 {
        return Err(format!("{board:?} is not a flop"));
    }
    cards.sort_unstable();
    Ok(cards.iter().fold(0u32, |acc, &c| acc * 52 + c as u32))
}

/// The bet sizes of a user's own solve: everything of its tree that the
/// example's pot, stack and rake do not already say.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnTree {
    /// Sizes per street (flop, turn, river) of the player out of position
    /// and of the one in position, as `TreeConfig` holds them.
    pub oop: [StreetSizing; 3],
    pub ip: [StreetSizing; 3],
    /// A fraction of the stack (0.85), as in `TreeConfig`.
    pub allin_threshold: f64,
    pub add_allin: bool,
    pub max_raises: u8,
}

impl OwnTree {
    /// The sizes of a tree, or None for a tree an example cannot describe
    /// (tournament payouts, a side game, or the tree shape of saves from
    /// before September 2026).
    pub fn of(tree: &TreeConfig) -> Option<OwnTree> {
        if tree.icm.is_some()
            || tree.side_gains.is_some()
            || tree.seven_deuce.is_some()
            || tree.carry_aggressor_through_checks == Some(true)
            || tree.has_lines()
        {
            return None;
        }
        Some(OwnTree {
            oop: tree.oop.clone(),
            ip: tree.ip.clone(),
            allin_threshold: tree.allin_threshold,
            add_allin: tree.add_allin,
            max_raises: tree.max_raises,
        })
    }

    /// What is wrong with stored sizes, if anything. They are numbers a
    /// stranger wrote and a checker builds a tree from them, so each list is
    /// short and each size sane.
    pub fn check(&self) -> Option<String> {
        if !(self.allin_threshold.is_finite() && (0.0..=1.0).contains(&self.allin_threshold)) {
            return Some(format!(
                "all-in threshold {} is not a share of the stack",
                self.allin_threshold
            ));
        }
        if self.max_raises > OWN_MAX_RAISES {
            return Some(format!("{} raises a street", self.max_raises));
        }
        for side in [&self.oop, &self.ip] {
            for street in side {
                for (what, list) in [
                    ("bet", &street.bet),
                    ("raise", &street.raise),
                    ("donk", &street.donk),
                ] {
                    if list.len() > OWN_MAX_SIZES {
                        return Some(format!("{} {what} sizes on one street", list.len()));
                    }
                    for size in list {
                        let sane = match *size {
                            BetSize::PotPct(x) => x.is_finite() && x > 0.0 && x <= 2000.0,
                            BetSize::PrevMult(x) => {
                                what == "raise" && x.is_finite() && x > 1.0 && x <= 100.0
                            }
                            BetSize::AllIn => true,
                            // the pool's own check (tools/datagen/relay) does
                            // not know them: such a solve is never sent
                            BetSize::Geometric(..) | BetSize::AllInUpTo(_) => false,
                        };
                        if !sane {
                            return Some(format!("{what} size {size:?} is not a size"));
                        }
                    }
                }
            }
        }
        None
    }

    /// The tree of an own solve with these inputs, in bb as the app builds
    /// it.
    pub fn config(&self, inputs: &ExampleInputs) -> TreeConfig {
        TreeConfig {
            starting_pot: inputs.pot_bb,
            effective_stack: inputs.stack_bb,
            rake_pct: inputs.rake_pct,
            rake_cap: inputs.rake_cap_bb,
            oop: self.oop.clone(),
            ip: self.ip.clone(),
            allin_threshold: self.allin_threshold,
            add_allin: self.add_allin,
            max_raises: self.max_raises,
            carry_aggressor_through_checks: None,
            single_action_rows: None,
            old_chip_limit: None,
            icm: None,
            side_gains: None,
            seven_deuce: None,
            add_lines: Vec::new(),
            remove_lines: Vec::new(),
        }
    }

    /// The spot of an own solve: what a checker solves again.
    pub fn spot_config(&self, inputs: &ExampleInputs) -> SpotConfig {
        SpotConfig {
            board: inputs.board.clone(),
            range_oop: datagen::range_text(&inputs.range[0]),
            range_ip: datagen::range_text(&inputs.range[1]),
            tree: self.config(inputs),
        }
    }
}

/// The inputs of a user's own solve: the two ranges as they were solved
/// (class weights, no tokens), the pot, stack and rake of the spot. The job
/// number is made from all of them and the bet sizes, so the same solve is
/// the same example wherever it was made, and never the number of the
/// situation's pool example.
#[allow(clippy::too_many_arguments)]
pub fn own_inputs(
    board: &str,
    range: [&[f32]; 2],
    pot_bb: f64,
    stack_bb: f64,
    rake_pct: f64,
    rake_cap_bb: f64,
    pot_type: &str,
    tree: &OwnTree,
) -> Result<ExampleInputs, String> {
    if let Some(why) = tree.check() {
        return Err(why);
    }
    let r3 = |w: &[f32]| -> Vec<f32> { w.iter().map(|x| (x * 1000.0).round() / 1000.0).collect() };
    let range = [r3(range[0]), r3(range[1])];
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in MENU_OWN.bytes() {
        h = fnv(h, b as u64);
    }
    for side in &range {
        for &w in side {
            h = fnv(h, (w as f64 * 1000.0).round() as u64);
        }
    }
    for x in [pot_bb, stack_bb, rake_cap_bb] {
        h = fnv(h, (x * 1e4).round() as u64);
    }
    h = fnv(h, (rake_pct * 1e6).round() as u64);
    let sizes = serde_json::to_string(tree).map_err(|e| e.to_string())?;
    for b in sizes.bytes() {
        h = fnv(h, b as u64);
    }
    let ex = ExampleInputs {
        job: USER_JOB_BASE + h % USER_JOB_SPAN,
        index: flop_index(board)?,
        board: board.to_string(),
        pot_type: pot_type.to_string(),
        pot_bb,
        stack_bb,
        rake_pct,
        rake_cap_bb,
        range,
        attempt: 0,
        pot_scale: 1.0,
        situation: None,
    };
    match datagen::check_real_inputs(&ex) {
        Some(why) => Err(why),
        None => Ok(ex),
    }
}

/// Header line of a file of shared solves.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserHeader {
    #[serde(rename = "type")]
    pub kind: String,
    pub format: String,
    pub format_version: u32,
    /// Version 1 only: the one menu of every example of the file. From
    /// version 2 on each example names its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu: Option<String>,
    /// The sender's folder in the dataset: the public name and a short id.
    pub contributor: String,
    /// The file's name without its extension.
    pub batch: String,
    pub examples: u32,
    /// Version 1 only: the accuracy and round limit of every solve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_iterations: Option<u32>,
    pub engine: String,
    pub gtopen_version: String,
    /// Version 1 only: [`TOKEN`] as the ranges were written with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<f32>,
}

impl UserHeader {
    pub fn new(contributor: &str, batch: &str, examples: u32, engine: &str) -> Self {
        UserHeader {
            kind: "header".into(),
            format: USER_FORMAT.into(),
            format_version: USER_FORMAT_VERSION,
            menu: None,
            contributor: contributor.into(),
            batch: batch.into(),
            examples,
            target_pct: None,
            max_iterations: None,
            engine: engine.into(),
            gtopen_version: env!("CARGO_PKG_VERSION").into(),
            tokens: None,
        }
    }

    /// What is wrong with the header's own fields, if anything (the names
    /// and the count are the caller's to check).
    pub fn check(&self) -> Option<String> {
        match self.format_version {
            1 => {
                // the pool's own menu, accuracy and round limit, said once for the file
                let pool = self.menu.as_deref() == Some(datagen::MENU)
                    && self.target_pct == Some(TARGET_PCT)
                    && self.max_iterations == Some(MAX_ITERATIONS)
                    && self.tokens == Some(TOKEN);
                (!pool).then(|| {
                    format!(
                        "a version 1 file holds solves on {} to {TARGET_PCT}% in up to \
                         {MAX_ITERATIONS} rounds with a token of {TOKEN}; this header says otherwise",
                        datagen::MENU
                    )
                })
            }
            2 => (self.menu.is_some()
                || self.target_pct.is_some()
                || self.max_iterations.is_some()
                || self.tokens.is_some())
            .then(|| "a version 2 header names no menu: each example names its own".to_string()),
            v => Some(format!(
                "format version {v}; this build reads versions 1 and {USER_FORMAT_VERSION}"
            )),
        }
    }
}

/// One shared example: a pool example and what it came from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserExample {
    #[serde(flatten)]
    pub record: ExampleRecord,
    /// The bet sizes it was solved with: [`datagen::MENU`] (the pool's) or
    /// [`MENU_OWN`] (the user's, in `tree`). Absent in a version 1 file,
    /// whose header says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu: Option<String>,
    /// The bet sizes of an own solve; absent on the pool's menu.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<OwnTree>,
    /// One of [`SOURCES`]: where in the app the situation was studied.
    pub source: String,
    /// The two seats, out of position first.
    pub seats: [String; 2],
    pub table: Table,
}

impl UserExample {
    /// True for a user's own solve (its bet sizes are in `tree`).
    pub fn own(&self) -> bool {
        self.menu.as_deref() == Some(MENU_OWN)
    }

    /// What is wrong with the example's menu, sizes, accuracy and pooled
    /// fields in a file of this format version, if anything.
    pub fn check(&self, format_version: u32) -> Option<String> {
        let r = &self.record;
        if r.inputs.situation.is_some() || r.inputs.pot_scale != 1.0 || r.inputs.attempt != 0 {
            return Some("carries a pooled job's fields (situation, pot_scale or attempt)".into());
        }
        let menu = match (format_version, self.menu.as_deref()) {
            (1, None) => datagen::MENU,
            (1, Some(_)) => return Some("a version 1 example names no menu".into()),
            (_, Some(m)) if m == datagen::MENU || m == MENU_OWN => m,
            (_, m) => return Some(format!("unknown menu {m:?}")),
        };
        if menu == MENU_OWN {
            let Some(tree) = &self.tree else {
                return Some("an own solve without its bet sizes".into());
            };
            if let Some(why) = tree.check() {
                return Some(why);
            }
            if r.exploit_pct_pot > OWN_MAX_EXPLOIT {
                return Some(format!(
                    "exploitability {}% of the pot: an own solve is shared up to {OWN_MAX_EXPLOIT}%",
                    r.exploit_pct_pot
                ));
            }
        } else {
            if self.tree.is_some() {
                return Some(format!("bet sizes on an example of the menu {menu}"));
            }
            if r.exploit_pct_pot > TARGET_PCT * 1.5 && r.iterations < MAX_ITERATIONS {
                return Some(format!(
                    "exploitability {}% above target",
                    r.exploit_pct_pot
                ));
            }
        }
        None
    }
}

/// What is wrong with a shared example's tags, if anything. The tags are
/// text a stranger wrote, so they are held to short plain words and sane
/// numbers.
pub fn check_tags(ex: &UserExample) -> Option<String> {
    if !SOURCES.contains(&ex.source.as_str()) {
        return Some(format!("unknown source {:?}", ex.source));
    }
    for s in &ex.seats {
        let plain = !s.is_empty()
            && s.len() <= 12
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == ' ' || c == '(' || c == ')');
        if !plain {
            return Some(format!("seat name {s:?} is not a seat name"));
        }
    }
    let t = &ex.table;
    if !(2..=10).contains(&t.players) {
        return Some(format!("a table of {} players", t.players));
    }
    if !(t.stack_bb.is_finite() && t.stack_bb > 0.0 && t.stack_bb <= 10_000.0) {
        return Some(format!("table stack {} bb out of range", t.stack_bb));
    }
    if !(t.ante_bb.is_finite() && (0.0..=1_000.0).contains(&t.ante_bb)) {
        return Some(format!("ante {} bb out of range", t.ante_bb));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn situation() -> Situation {
        let mut oop = vec![0f32; NUM_CLASSES];
        let mut ip = vec![0f32; NUM_CLASSES];
        (oop[0], oop[1], oop[5]) = (0.6, 0.3, 0.12);
        (ip[0], ip[2], ip[7]) = (1.0, 0.5, 0.25);
        Situation {
            range: [oop, ip],
            pot_bb: 6.5,
            stack_bb: 97.5,
            rake_pct: 0.05,
            rake_cap_bb: 3.0,
            pot_type: "srp".into(),
            seats: ["BB".into(), "BTN".into()],
            table: Table {
                players: 6,
                stack_bb: 100.0,
                ante_bb: 0.0,
                straddle: false,
            },
        }
    }

    #[test]
    fn a_spot_built_from_an_export_matches_and_an_edited_one_does_not() {
        let s = situation();
        // the range text an export would write, read back as a postflop range
        let text = |w: &[f32]| datagen::range_text(w);
        let back = |w: &[f32]| class_weights(&Range::parse(&text(w)).unwrap()).unwrap();
        let (oop, ip) = (back(&s.range[0]), back(&s.range[1]));
        assert!(s.matches(&oop, &ip, 6.5, 97.5));
        assert!(!s.matches(&ip, &oop, 6.5, 97.5), "the seats swapped");
        assert!(!s.matches(&oop, &ip, 7.0, 97.5), "another pot");
        assert!(!s.matches(&oop, &ip, 6.5, 100.0), "another stack");
        let mut edited = oop.clone();
        edited[9] = 0.4;
        assert!(!s.matches(&edited, &ip, 6.5, 97.5), "a hand added");
        // one combo of a class changed by hand: not a class range any more
        let mut r = Range::parse(&text(&s.range[0])).unwrap();
        let i = r.weights.iter().position(|&w| w > 0.0).unwrap();
        r.weights[i] = 0.01;
        assert!(class_weights(&r).is_none());
    }

    #[test]
    fn the_pool_example_is_the_situation_with_tokens_and_keeps_its_numbers() {
        let s = situation();
        let ex = s.inputs("AsKd7c").unwrap();
        // largest weight 1, played hands keep their share of it, the rest get the token
        assert_eq!(ex.range[0][0], 1.0);
        assert_eq!(ex.range[0][1], 0.5);
        assert_eq!(ex.range[0][5], 0.2);
        assert!((ex.range[0][2] - TOKEN).abs() < 1e-9);
        assert_eq!(ex.range[1][0], 1.0);
        assert_eq!((ex.pot_bb, ex.stack_bb, ex.rake_pct), (6.5, 97.5, 0.05));
        assert!((USER_JOB_BASE..USER_JOB_BASE + USER_JOB_SPAN).contains(&ex.job));
        assert!(ex.job < datagen::LEAF_JOB_BASE);
        // the same flop in another order is the same example, another flop is another
        assert_eq!(s.inputs("7cAsKd").unwrap().index, ex.index);
        assert_ne!(s.inputs("AsKd8c").unwrap().index, ex.index);
        assert_eq!(s.inputs("AsKd8c").unwrap().job, ex.job);
        // another situation has another number
        let mut t = situation();
        t.stack_bb = 60.0;
        assert_ne!(t.inputs("AsKd7c").unwrap().job, ex.job);
        assert!(s.inputs("AsKd").is_err());
        assert!(s.inputs("AsKd7c2h").is_err());
    }

    #[test]
    fn tags_are_held_to_plain_words_and_sane_numbers() {
        let s = situation();
        let inputs = s.inputs("AsKd7c").unwrap();
        let record: ExampleRecord = serde_json::from_value(serde_json::json!({
            "type": "example", "job": inputs.job, "index": inputs.index, "board": inputs.board,
            "pot_type": "srp", "pot_bb": 6.5, "stack_bb": 97.5, "rake_pct": 0.05, "rake_cap_bb": 3.0,
            "range": inputs.range, "reach": [vec![0f32; 169], vec![0f32; 169]],
            "eq": [vec![None::<f32>; 169], vec![None::<f32>; 169]],
            "value": [vec![None::<f32>; 169], vec![None::<f32>; 169]],
            "iterations": 100, "exploit_pct_pot": 0.4, "seconds": 2.0,
        }))
        .unwrap();
        let good = UserExample {
            record,
            menu: Some(datagen::MENU.into()),
            tree: None,
            source: "report".into(),
            seats: s.seats.clone(),
            table: s.table.clone(),
        };
        assert_eq!(check_tags(&good), None);
        // a line of the file reads back as written
        let line = serde_json::to_string(&good).unwrap();
        let again: UserExample = serde_json::from_str(&line).unwrap();
        assert_eq!(again.source, "report");
        assert_eq!(again.record.inputs, good.record.inputs);
        let mut bad = good.clone();
        bad.source = "typed".into();
        assert!(check_tags(&bad).is_some());
        let mut bad = good.clone();
        bad.seats[0] = "<script>".into();
        assert!(check_tags(&bad).is_some());
        let mut bad = good.clone();
        bad.table.players = 40;
        assert!(check_tags(&bad).is_some());
        let mut bad = good;
        bad.table.stack_bb = f64::NAN;
        assert!(check_tags(&bad).is_some());
    }

    fn own_tree() -> OwnTree {
        serde_json::from_value(serde_json::json!({
            "oop": [
                {"bet": [{"PotPct": 33.0}, {"PotPct": 75.0}], "raise": [{"PrevMult": 3.0}], "donk": []},
                {"bet": [{"PotPct": 75.0}], "raise": ["AllIn"], "donk": []},
                {"bet": [{"PotPct": 75.0}], "raise": ["AllIn"], "donk": []}
            ],
            "ip": [
                {"bet": [{"PotPct": 50.0}], "raise": [{"PotPct": 60.0}], "donk": []},
                {"bet": [{"PotPct": 75.0}], "raise": ["AllIn"], "donk": []},
                {"bet": [{"PotPct": 75.0}], "raise": ["AllIn"], "donk": []}
            ],
            "allin_threshold": 0.67, "add_allin": false, "max_raises": 3
        }))
        .unwrap()
    }

    #[test]
    fn an_own_solve_keeps_its_ranges_and_sizes_and_has_its_own_number() {
        let s = situation();
        let tree = own_tree();
        let own = |board: &str, pot: f64, tree: &OwnTree| {
            own_inputs(
                board,
                [&s.range[0], &s.range[1]],
                pot,
                97.5,
                0.05,
                3.0,
                "srp",
                tree,
            )
        };
        let ex = own("AsKd7c", 6.5, &tree).unwrap();
        // the ranges as they were solved: no token on a hand the range does not hold
        assert_eq!(ex.range, s.range);
        assert_eq!((ex.pot_bb, ex.stack_bb, ex.rake_pct), (6.5, 97.5, 0.05));
        assert!((USER_JOB_BASE..USER_JOB_BASE + USER_JOB_SPAN).contains(&ex.job));
        // never the number of the same situation solved on the pool's menu
        let pool = s.inputs("AsKd7c").unwrap();
        assert_ne!(ex.job, pool.job);
        assert_eq!(ex.index, pool.index);
        // the same solve is the same example; another flop keeps the number,
        // another pot or other bet sizes are another solve
        assert_eq!(
            own("7cAsKd", 6.5, &tree).unwrap(),
            ExampleInputs {
                board: "7cAsKd".into(),
                ..ex.clone()
            }
        );
        assert_eq!(own("AsKd8c", 6.5, &tree).unwrap().job, ex.job);
        assert_ne!(own("AsKd7c", 7.0, &tree).unwrap().job, ex.job);
        let mut other = own_tree();
        other.ip[0].bet = vec![BetSize::PotPct(66.0)];
        assert_ne!(own("AsKd7c", 6.5, &other).unwrap().job, ex.job);
        assert!(own("AsKd", 6.5, &tree).is_err());
        // the stored sizes are the whole tree, in bb as the app builds it
        let cfg = tree.spot_config(&ex);
        assert_eq!(
            (cfg.tree.starting_pot, cfg.tree.effective_stack),
            (6.5, 97.5)
        );
        assert_eq!((cfg.tree.rake_pct, cfg.tree.rake_cap), (0.05, 3.0));
        assert_eq!(cfg.range_oop, datagen::range_text(&s.range[0]));
        assert!(cfg.tree.icm.is_none());
        let back = OwnTree::of(&cfg.tree).unwrap();
        assert_eq!(
            serde_json::to_string(&back).unwrap(),
            serde_json::to_string(&tree).unwrap()
        );
        // a tree of an old save's shape or custom betting lines cannot be described by sizes alone
        let mut old = cfg.tree.clone();
        old.carry_aggressor_through_checks = Some(true);
        assert!(OwnTree::of(&old).is_none());
        let mut lined = cfg.tree.clone();
        lined.add_lines = vec![vec![5.0]];
        assert!(OwnTree::of(&lined).is_none());
    }

    #[test]
    fn stored_sizes_are_short_lists_of_sane_sizes() {
        assert_eq!(own_tree().check(), None);
        let bad = |f: &dyn Fn(&mut OwnTree)| {
            let mut t = own_tree();
            f(&mut t);
            t.check().is_some()
        };
        assert!(bad(&|t| t.allin_threshold = 67.0));
        assert!(bad(&|t| t.allin_threshold = f64::NAN));
        assert!(bad(&|t| t.max_raises = OWN_MAX_RAISES + 1));
        assert!(bad(
            &|t| t.oop[1].bet = vec![BetSize::PotPct(50.0); OWN_MAX_SIZES + 1]
        ));
        assert!(bad(&|t| t.ip[2].bet = vec![BetSize::PotPct(0.0)]));
        assert!(bad(&|t| t.ip[2].bet = vec![BetSize::PotPct(-20.0)]));
        assert!(bad(&|t| t.ip[2].bet = vec![BetSize::PotPct(1e9)]));
        assert!(bad(&|t| t.ip[2].bet.push(BetSize::Geometric(0, None))));
        assert!(bad(&|t| t.oop[0].raise = vec![BetSize::Geometric(2, None)]));
        assert!(bad(
            &|t| t.oop[1].donk = vec![BetSize::Geometric(0, Some(150.0))]
        ));
        assert!(
            bad(&|t| t.ip[2].bet = vec![BetSize::PrevMult(3.0)]),
            "a multiple is a raise"
        );
        assert!(bad(&|t| t.ip[2].raise = vec![BetSize::PrevMult(1.0)]));
        assert!(
            bad(&|t| t.ip[2].bet = vec![BetSize::AllInUpTo(300.0)]),
            "the pool does not know an all-in limit"
        );
        assert!(bad(
            &|t| t.oop[0].donk = vec![BetSize::PotPct(f64::INFINITY)]
        ));
        // unknown fields are refused, so nothing rides along in a tree
        let mut v = serde_json::to_value(own_tree()).unwrap();
        v["note"] = "x".into();
        assert!(serde_json::from_value::<OwnTree>(v).is_err());
    }

    #[test]
    fn a_file_says_per_example_which_bet_sizes_it_was_solved_with() {
        let s = situation();
        let record = |inputs: &ExampleInputs, exploit: f64, iterations: u32| -> ExampleRecord {
            serde_json::from_value(serde_json::json!({
                "type": "example", "job": inputs.job, "index": inputs.index, "board": inputs.board,
                "pot_type": "srp", "pot_bb": inputs.pot_bb, "stack_bb": inputs.stack_bb,
                "rake_pct": inputs.rake_pct, "rake_cap_bb": inputs.rake_cap_bb,
                "range": inputs.range, "reach": [vec![0f32; 169], vec![0f32; 169]],
                "eq": [vec![None::<f32>; 169], vec![None::<f32>; 169]],
                "value": [vec![None::<f32>; 169], vec![None::<f32>; 169]],
                "iterations": iterations, "exploit_pct_pot": exploit, "seconds": 2.0,
            }))
            .unwrap()
        };
        let tree = own_tree();
        let inputs = own_inputs(
            "AsKd7c",
            [&s.range[0], &s.range[1]],
            6.5,
            97.5,
            0.05,
            3.0,
            "srp",
            &tree,
        )
        .unwrap();
        let own = UserExample {
            record: record(&inputs, 0.29, 2400),
            menu: Some(MENU_OWN.into()),
            tree: Some(tree.clone()),
            source: "postflop".into(),
            seats: s.seats.clone(),
            table: s.table.clone(),
        };
        assert!(own.own());
        assert_eq!(own.check(2), None);
        // a line reads back as written, sizes and all
        let line = serde_json::to_string(&own).unwrap();
        assert!(line.contains("\"menu\":\"own\"") && line.contains("\"PotPct\":33.0"));
        let again: UserExample = serde_json::from_str(&line).unwrap();
        assert_eq!(serde_json::to_string(&again).unwrap(), line);
        // an own solve needs its sizes, an accuracy of 1% and a version 2 file
        let mut bad = own.clone();
        bad.tree = None;
        assert!(bad.check(2).is_some());
        let mut bad = own.clone();
        bad.record.exploit_pct_pot = OWN_MAX_EXPLOIT + 0.1;
        assert!(bad.check(2).is_some());
        let mut bad = own.clone();
        bad.tree.as_mut().unwrap().max_raises = 99;
        assert!(bad.check(2).is_some());
        assert!(own.check(1).is_some());
        let mut bad = own.clone();
        bad.menu = Some("other".into());
        assert!(bad.check(2).is_some());

        // the pool's menu: no sizes, and the pool's own accuracy
        let pool = UserExample {
            record: record(&s.inputs("AsKd7c").unwrap(), 0.4, 300),
            menu: Some(datagen::MENU.into()),
            tree: None,
            ..own.clone()
        };
        assert!(!pool.own());
        assert_eq!(pool.check(2), None);
        let mut bad = pool.clone();
        bad.tree = Some(tree);
        assert!(bad.check(2).is_some());
        let mut bad = pool.clone();
        bad.record.exploit_pct_pot = 0.9;
        assert!(bad.check(2).is_some());
        let mut bad = pool.clone();
        bad.menu = None;
        assert!(bad.check(2).is_some(), "a version 2 example names its menu");
        // version 1: the header names the menu, the example none
        assert_eq!(bad.check(1), None);
        assert!(pool.check(1).is_some());

        // headers: version 2 names no menu, version 1 the pool's, nothing else is read
        let h2 = UserHeader::new("anon-0123456789abcdef", "b1796944463-85cc", 1, "gpu");
        assert_eq!((h2.format_version, h2.check()), (2, None));
        let text = serde_json::to_string(&h2).unwrap();
        assert!(!text.contains("menu") && !text.contains("tokens"));
        let h1: UserHeader = serde_json::from_value(serde_json::json!({
            "type": "header", "format": USER_FORMAT, "format_version": 1, "menu": "lean-v2",
            "contributor": "anon-0123456789abcdef", "batch": "b1796944463-85cc", "examples": 1,
            "target_pct": 0.5, "max_iterations": 1000, "engine": "gpu", "gtopen_version": "1.35.2",
            "tokens": 0.0001
        }))
        .unwrap();
        assert_eq!(h1.check(), None);
        let mut bad = h1.clone();
        bad.target_pct = Some(5.0);
        assert!(bad.check().is_some());
        let mut bad = h1.clone();
        bad.format_version = 3;
        assert!(bad.check().is_some());
        let mut bad = h2.clone();
        bad.menu = Some("lean-v2".into());
        assert!(bad.check().is_some());
    }
}
