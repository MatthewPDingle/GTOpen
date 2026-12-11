//! Shared solves: flop solves an app user chose to give to the public pool
//! (the app's SHARE SOLVES switch, `crates/server/src/share.rs`, and
//! docs/contribute-compute.md, "Shared solves from the app").
//!
//! The pool's values are only comparable, and only checkable by a re-solve,
//! when every example is solved on the pool's one fixed menu
//! ([`crate::datagen::MENU`]). A user's own solve has the user's bet sizes,
//! so it is never sent. What the app shares is the SITUATION the user
//! studied: the two ranges a GTOpen preflop solve brings to a flop, with the
//! pot, the stacks and the rake of that game. The app solves it once more on
//! the pool's menu and sends that example.
//!
//! Only ranges a GTOpen preflop solve produced are shared, never ranges
//! somebody typed or pasted in (the dataset promises it holds no ranges from
//! charts or other solvers). The server therefore keeps what the Preflop Lab
//! exported ([`Situation`], from `PreflopSolver::share_situation`) and
//! shares a solved spot only when its ranges, pot and stack are those of an
//! export ([`Situation::matches`]).
//!
//! A batch of examples is one file, `user/<sender>/<batch>.jsonl.gz` in the
//! dataset: a [`UserHeader`] line, [`UserExample`] lines, a done line. The
//! inputs cannot be regenerated from a number, so `solve-cli datagen verify`
//! checks every example for plausibility and re-solves a sample, as it does
//! for the maintainers' real-range game files.

use serde::{Deserialize, Serialize};

use crate::{
    cards::{combo_from_index, parse_cards, rank, suit, NUM_COMBOS},
    datagen::{self, ExampleInputs, ExampleRecord},
    preflop::equity::{class_index, NUM_CLASSES},
    range::Range,
};

/// Format name of a file of shared solves.
pub const USER_FORMAT: &str = "gtopen-user-solves";
pub const USER_FORMAT_VERSION: u32 = 1;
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
    for i in 0..NUM_COMBOS {
        let (c1, c2) = combo_from_index(i);
        let (r1, r2) = (rank(c1), rank(c2));
        let k = class_index(r1.max(r2), r1.min(r2), suit(c1) == suit(c2));
        match w[k] {
            None => w[k] = Some(range.weights[i]),
            Some(x) if (x - range.weights[i]).abs() > 1e-4 => return None,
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
        let cards = parse_cards(board)?;
        if cards.len() != 3 {
            return Err(format!("{board:?} is not a flop"));
        }
        let mut sorted = cards.clone();
        sorted.sort_unstable();
        let index = sorted.iter().fold(0u32, |acc, &c| acc * 52 + c as u32);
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

/// Header line of a file of shared solves.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserHeader {
    #[serde(rename = "type")]
    pub kind: String,
    pub format: String,
    pub format_version: u32,
    pub menu: String,
    /// The sender's folder in the dataset: the public name and a short id.
    pub contributor: String,
    /// The file's name without its extension.
    pub batch: String,
    pub examples: u32,
    pub target_pct: f64,
    pub max_iterations: u32,
    pub engine: String,
    pub gtopen_version: String,
    /// [`TOKEN`] as the ranges were written with.
    pub tokens: f32,
}

impl UserHeader {
    pub fn new(contributor: &str, batch: &str, examples: u32, engine: &str) -> Self {
        UserHeader {
            kind: "header".into(),
            format: USER_FORMAT.into(),
            format_version: USER_FORMAT_VERSION,
            menu: datagen::MENU.into(),
            contributor: contributor.into(),
            batch: batch.into(),
            examples,
            target_pct: TARGET_PCT,
            max_iterations: MAX_ITERATIONS,
            engine: engine.into(),
            gtopen_version: env!("CARGO_PKG_VERSION").into(),
            tokens: TOKEN,
        }
    }
}

/// One shared example: a pool example and what it came from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserExample {
    #[serde(flatten)]
    pub record: ExampleRecord,
    /// One of [`SOURCES`]: where in the app the situation was studied.
    pub source: String,
    /// The two seats, out of position first.
    pub seats: [String; 2],
    pub table: Table,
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
}
