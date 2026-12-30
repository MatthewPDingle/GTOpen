//! Game tree construction from the spot configuration (board, ranges, sizes).
//!
//! Streets are indexed 0 = flop, 1 = turn, 2 = river. Players: 0 = OOP, 1 = IP.
//! All chip amounts are tracked as f64 during construction.

use serde::{Deserialize, Serialize};

pub const OOP: u8 = 0;
pub const IP: u8 = 1;
pub const SENTINEL: u32 = u32::MAX;

/// A bet size specification.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum BetSize {
    /// Percentage of the pot (e.g. 75.0 = 75% pot).
    PotPct(f64),
    /// Multiple of the opponent's bet (raises only), e.g. 3.0 = raise to 3x.
    PrevMult(f64),
    /// All-in.
    AllIn,
    /// The same share of the pot on each of this many streets, this one
    /// counted (0: on every street that is left), so that a bet and a call on
    /// each of them put the last chip in. The second number is the most it may
    /// be, in % of the pot as in `PotPct`.
    Geometric(u8, Option<f64>),
    /// All-in, but only where it is no more than this percentage of the pot,
    /// counted like `PotPct`: 300 leaves out a shove for four times the pot.
    AllInUpTo(f64),
}

/// Whether an all-in that puts `amount` on top of the bet faced is within
/// `most` percent of the pot (`BetSize::AllInUpTo`); for a raise that is the
/// pot after the call. Exactly the limit is within it, in stacks of millions
/// too: hence the margin for rounding.
pub(crate) fn allin_within(amount: f64, most: f64, pot: f64) -> bool {
    amount <= most / 100.0 * pot * (1.0 + 1e-9)
}

/// What a `BetSize::Geometric` bet or raise on `street` goes to. `high` is the
/// bet it raises (0 for a bet), `pot` the pot once that is called, and
/// `all_in` what everything the player can still bet goes to. It counts on one
/// caller a street, so the pot grows by twice the bet each time.
pub(crate) fn geometric_to(
    streets: u8,
    most: Option<f64>,
    street: u8,
    high: f64,
    pot: f64,
    all_in: f64,
) -> f64 {
    let streets = if streets == 0 { 3 - street } else { streets };
    let to = if streets == 1 {
        all_in // to the last chip, not a rounding error away from it
    } else {
        let growth = (1.0 + 2.0 * (all_in - high) / pot).powf(1.0 / f64::from(streets));
        high + (growth - 1.0) / 2.0 * pot
    };
    most.map_or(to, |most| to.min(high + most / 100.0 * pot))
}

/// What is wrong with the two numbers of a geometric size, if anything.
pub(crate) fn geometric_fault(streets: u8, most: Option<f64>) -> Option<String> {
    if streets > 3 {
        return Some(format!("a geometric size over {streets} streets"));
    }
    most.filter(|p| !p.is_finite() || *p <= 0.0)
        .map(|p| format!("size {p} must be a positive finite number"))
}

/// "e", "2e" (over two streets), "e150" (at most 150% of the pot): the text
/// before and after the letter.
fn parse_geometric(streets: &str, most: &str) -> Option<BetSize> {
    let streets = match streets {
        "" => 0,
        "1" | "2" | "3" => streets.parse().ok()?,
        _ => return None,
    };
    // f64::from_str also takes "+5" and "1e2", which nobody means here
    if !most.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let most = match most {
        "" => None,
        _ => Some(most.parse().ok()?),
    };
    geometric_fault(streets, most)
        .is_none()
        .then_some(BetSize::Geometric(streets, most))
}

/// Parse a size list like "33 75" / "50, a" / "2.5x, 100" / "e".
pub fn parse_sizes(s: &str) -> Result<Vec<BetSize>, String> {
    let mut out = Vec::new();
    for tok in s.split([',', ' ', ';']) {
        let tok = tok.trim().to_ascii_lowercase();
        if tok.is_empty() {
            continue;
        }
        if tok == "a" || tok == "allin" || tok == "all-in" {
            out.push(BetSize::AllIn);
        } else if let Some(most) = tok.strip_prefix('a') {
            // "a300": all-in up to 300% of the pot
            let p: f64 = most
                .parse()
                .map_err(|_| format!("invalid size token {tok:?}"))?;
            if !p.is_finite() || p <= 0.0 {
                return Err(format!(
                    "an all-in limit must be a positive number, as in a300 \
                     (all-in up to 300% of the pot): {tok:?}"
                ));
            }
            out.push(BetSize::AllInUpTo(p));
        } else if let Some(mult) = tok.strip_suffix('x') {
            let m: f64 = mult
                .parse()
                .map_err(|_| format!("invalid size token {tok:?}"))?;
            // f64::from_str accepts "nan"/"inf", and NaN passes every `<=`
            // comparison — admitted here it used to panic the amount sort
            // during tree build, so reject anything non-finite by name.
            if !m.is_finite() || m <= 1.0 {
                return Err(format!(
                    "raise multiple must be a finite number > 1: {tok:?}"
                ));
            }
            out.push(BetSize::PrevMult(m));
        } else if let Some((streets, most)) = tok.split_once('e') {
            out.push(parse_geometric(streets, most).ok_or_else(|| {
                format!(
                    "invalid size token {tok:?}: a geometric size is 'e', '2e' or '3e' \
                     (over two or three streets) or 'e150' (at most 150% of the pot)"
                )
            })?);
        } else {
            let p: f64 = tok
                .parse()
                .map_err(|_| format!("invalid size token {tok:?}"))?;
            if !p.is_finite() || p <= 0.0 {
                return Err(format!(
                    "bet size must be a positive finite number: {tok:?}"
                ));
            }
            out.push(BetSize::PotPct(p));
        }
    }
    Ok(out)
}

/// Bet sizing options for one player on one street.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StreetSizing {
    #[serde(default)]
    pub bet: Vec<BetSize>,
    #[serde(default)]
    pub raise: Vec<BetSize>,
    /// OOP only: lead sizes when the opponent was the last street's aggressor.
    #[serde(default)]
    pub donk: Vec<BetSize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreeConfig {
    /// Total chips in the pot at the root (both players' prior contributions).
    pub starting_pot: f64,
    /// Effective remaining stack behind for each player.
    pub effective_stack: f64,
    /// Rake percentage of the final pot (0.05 = 5%).
    #[serde(default)]
    pub rake_pct: f64,
    /// Rake cap in chips (0 = no cap).
    #[serde(default)]
    pub rake_cap: f64,
    /// Sizing per street for each player: [flop, turn, river].
    pub oop: [StreetSizing; 3],
    pub ip: [StreetSizing; 3],
    /// If a bet/raise commits more than this fraction of the player's total
    /// stack, it becomes all-in instead (the "all-in threshold"). 1.0
    /// disables the conversion except for exact overshoots.
    #[serde(default = "default_allin_threshold")]
    pub allin_threshold: f64,
    /// Always offer an all-in option in addition to configured sizes.
    #[serde(default)]
    pub add_allin: bool,
    /// Maximum number of raises per street (all-in always terminates anyway).
    #[serde(default = "default_max_raises")]
    pub max_raises: u8,
    /// Tree shape switch for save compatibility. Trees built before
    /// September 2026 carried the previous street's aggressor across a
    /// check-through street, so after e.g. flop bet/call + turn check/check
    /// OOP's river lead counted as a "donk" into an aggressor who no longer
    /// had the initiative — and vanished unless donk sizes were configured.
    /// New builds leave this unset and get `Some(false)`: a check-through
    /// street clears the initiative and OOP leads with its normal bet sizes.
    /// Saves from before the fix are loaded with `Some(true)` so their node
    /// numbering still matches the arenas on disk.
    #[serde(default)]
    pub carry_aggressor_through_checks: Option<bool>,
    /// Arena/tree layout switch for save compatibility. Before this change,
    /// single-action nodes (a forced check when OOP has no donk sizes, or a
    /// check-down street) still reserved a row of regrets and strategy sums in
    /// the arenas, and check-down remaining streets still built Check -> Check
    /// action pairs under every runout card. New builds record `Some(false)`
    /// (zero arena rows for single-action nodes, and check-down remaining
    /// streets built as runout chains); saves from before load with `Some(true)`
    /// so their stored arena offsets and `shape` continue to match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub single_action_rows: Option<bool>,
    /// Tournament payouts: terminals pay each player's ICM prize-equity
    /// change instead of chips (see `icm::postflop`). The tree is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icm: Option<crate::icm::postflop::PostflopIcm>,
    /// A side game of the table (`side_game`): `[w][p]` is what player p
    /// gains, in bb, when player w wins the pot (OOP first). Paid on top of
    /// the chips, never raked; a split pot pays nothing of it. Not with
    /// `icm`. The tree is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_gains: Option<crate::side_game::Gains>,
    /// The seven-deuce prize (`seven_deuce`), in bb: what a player gets for
    /// winning the pot alone with 7-2, and what the other one pays of it. On
    /// top of the chips, never raked. Not with `icm`. The tree is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seven_deuce: Option<crate::seven_deuce::SevenDeucePrize>,
    /// Custom betting lines added on top of (or instead of) the size menus,
    /// each given as cumulative chips from the root (`add_line` in UPI).
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lines"
    )]
    pub add_lines: Vec<Vec<f64>>,
    /// Betting lines whose final aggressive branch is removed from the tree
    /// (`remove_line` in UPI).
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lines"
    )]
    pub remove_lines: Vec<Vec<f64>>,
}

/// Changes to the size menus, in cumulative chips from the root.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TreeLines {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub add_lines: Vec<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove_lines: Vec<Vec<f64>>,
}

fn deserialize_lines<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Vec<f64>>, D::Error> {
    use serde::de::{Error, SeqAccess, Visitor};

    struct LineSteps(Vec<f64>);
    impl<'de> Deserialize<'de> for LineSteps {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct StepsVisitor;
            impl<'de> Visitor<'de> for StepsVisitor {
                type Value = LineSteps;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a non-empty list of chip amounts")
                }
                fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                    let mut steps = Vec::new();
                    while let Some(x) = seq.next_element::<f64>()? {
                        if steps.len() == MAX_LINE_STEPS {
                            return Err(A::Error::custom(format!(
                                "a line takes 1 to {MAX_LINE_STEPS} chip amounts"
                            )));
                        }
                        steps.push(x);
                    }
                    if steps.is_empty() {
                        return Err(A::Error::custom(format!(
                            "a line takes 1 to {MAX_LINE_STEPS} chip amounts"
                        )));
                    }
                    Ok(LineSteps(steps))
                }
            }
            deserializer.deserialize_seq(StepsVisitor)
        }
    }

    struct LinesVisitor;
    impl<'de> Visitor<'de> for LinesVisitor {
        type Value = Vec<Vec<f64>>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a sequence of betting lines")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut lines = Vec::new();
            while let Some(line) = seq.next_element::<LineSteps>()? {
                if lines.len() == MAX_LINES {
                    return Err(A::Error::custom(format!(
                        "a tree takes at most {MAX_LINES} lines"
                    )));
                }
                lines.push(line.0);
            }
            Ok(lines)
        }
    }

    deserializer.deserialize_seq(LinesVisitor)
}

impl TreeConfig {
    pub(crate) fn has_lines(&self) -> bool {
        !self.add_lines.is_empty() || !self.remove_lines.is_empty()
    }

    pub fn lines(&self) -> TreeLines {
        TreeLines {
            add_lines: self.add_lines.clone(),
            remove_lines: self.remove_lines.clone(),
        }
    }

    pub fn set_lines(&mut self, lines: &TreeLines) -> Result<(), String> {
        if lines.add_lines.len() + lines.remove_lines.len() > MAX_LINES {
            return Err(format!("a tree takes at most {MAX_LINES} lines"));
        }
        for line in lines.add_lines.iter().chain(&lines.remove_lines) {
            if line.is_empty() || line.len() > MAX_LINE_STEPS {
                return Err(format!("a line takes 1 to {MAX_LINE_STEPS} chip amounts"));
            }
        }
        self.add_lines = lines.add_lines.clone();
        self.remove_lines = lines.remove_lines.clone();
        Ok(())
    }
}

fn default_allin_threshold() -> f64 {
    0.85
}
fn default_max_raises() -> u8 {
    10
}

pub(crate) const MAX_LINES: usize = 65_536;
pub(crate) const MAX_LINE_STEPS: usize = 64;

/// Check a line both when it is typed (the stack may not be set yet) and when
/// the tree is built, including when it is built from a save.
pub(crate) fn validate_line(
    line: &[f64],
    remove: bool,
    mut street: u8,
    stack: Option<f64>,
    max_raises: u8,
) -> Result<(), String> {
    if line.is_empty() || line.len() > MAX_LINE_STEPS {
        return Err(format!("a line takes 1 to {MAX_LINE_STEPS} chip amounts"));
    }
    let (mut base, mut high, mut increment) = (0.0, 0.0, 0.0);
    let (mut checked, mut raises) = (false, 0);
    for &chips in line {
        if !chips.is_finite() || chips < 0.0 {
            return Err("give a finite number of chips, 0 or more".into());
        }
        if chips < high {
            return Err(format!("the amount went down from {high} to {chips}"));
        }
        if let Some(stack) = stack {
            if chips > stack {
                return Err(format!(
                    "{chips} is more than the effective stack of {stack}"
                ));
            }
            if base == stack {
                return Err("the line goes on after an all-in call".into());
            }
            if chips > high && chips < stack && stack - chips <= 1e-6 {
                return Err(format!(
                    "go all-in for {stack} or leave more than 0.000001 behind"
                ));
            }
        }
        if street > 2 {
            return Err("the line goes on after the river".into());
        }
        let facing = high > base;
        if chips > high {
            let more = chips - high;
            if more < 1e-6 {
                return Err("a bet or raise must put in at least 0.000001 more".into());
            }
            if facing {
                if raises == max_raises {
                    return Err(format!("more than {max_raises} raises on one street"));
                }
                if more + 1e-9 < increment && stack.is_some_and(|s| chips != s) {
                    return Err(format!(
                        "raise to at least {} or go all-in",
                        high + increment
                    ));
                }
                raises += 1;
            }
            increment = more;
            high = chips;
        } else if facing || checked {
            street += 1;
            base = high;
            checked = false;
            raises = 0;
        } else {
            checked = true;
        }
    }
    if remove && high == base {
        return Err("remove_line must end in a bet or raise. Checks and calls stay".into());
    }
    Ok(())
}

impl TreeConfig {
    /// Only these EVs can be divided by the chip pot for equity realization.
    pub fn chip_ev(&self) -> bool {
        self.side_gains.is_none()
            && self.seven_deuce.is_none()
            && self.icm.as_ref().is_none_or(|icm| icm.winner_take_all())
    }

    /// Rake, ICM payoffs or a side game make the game general-sum:
    /// exploitability compares best responses with the players' actual values.
    pub fn general_sum(&self) -> bool {
        self.rake_pct > 0.0
            || self.icm.is_some()
            || self.side_gains.is_some()
            || self.seven_deuce.is_some()
    }
}

impl Default for TreeConfig {
    fn default() -> Self {
        TreeConfig {
            starting_pot: 60.0,
            effective_stack: 970.0,
            rake_pct: 0.0,
            rake_cap: 0.0,
            oop: Default::default(),
            ip: Default::default(),
            allin_threshold: default_allin_threshold(),
            add_allin: false,
            max_raises: default_max_raises(),
            carry_aggressor_through_checks: None,
            single_action_rows: None,
            icm: None,
            side_gains: None,
            seven_deuce: None,
            add_lines: Vec::new(),
            remove_lines: Vec::new(),
        }
    }
}

/// Player action at a decision node.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "amount")]
pub enum Action {
    Fold,
    Check,
    /// Call, matching the opponent's street contribution.
    Call(f64),
    /// Bet to this street-total amount.
    Bet(f64),
    /// Raise to this street-total amount.
    Raise(f64),
}

impl Action {
    pub fn is_aggressive(&self) -> bool {
        matches!(self, Action::Bet(_) | Action::Raise(_))
    }

    pub fn label(&self, pot_before: f64, all_in: bool) -> String {
        match self {
            Action::Fold => "Fold".to_string(),
            Action::Check => "Check".to_string(),
            Action::Call(_) => "Call".to_string(),
            Action::Bet(amt) => {
                let pct = (amt / pot_before * 100.0).round();
                if all_in {
                    format!("All-in {}", trim_num(*amt))
                } else {
                    format!("Bet {} ({}%)", trim_num(*amt), pct)
                }
            }
            Action::Raise(amt) => {
                if all_in {
                    format!("All-in {}", trim_num(*amt))
                } else {
                    format!("Raise {}", trim_num(*amt))
                }
            }
        }
    }
}

fn trim_num(x: f64) -> String {
    if (x - x.round()).abs() < 1e-6 {
        format!("{}", x.round() as i64)
    } else {
        format!("{:.2}", x)
    }
}

pub const KIND_ACTION: u8 = 0;
pub const KIND_CHANCE: u8 = 1;
pub const KIND_TERM_FOLD: u8 = 2;
pub const KIND_TERM_SHOWDOWN: u8 = 3;

/// Sentinel `Node::data_offset` for action nodes with no regret/strategy rows
/// (single-action decisions such as forced checks).
pub const NO_DATA: u64 = u64::MAX;

/// Compact node. Children / actions live in shared arenas in `Tree`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub kind: u8,
    /// Action node: acting player. Fold terminal: the player who folded.
    pub player: u8,
    /// Street of this node (0/1/2). For chance nodes: street being dealt INTO.
    pub street: u8,
    pub num_children: u8,
    /// Index into `Tree::children`. Chance nodes own 52 slots (card -> child).
    pub children_start: u32,
    /// Action nodes: index into `Tree::actions` (num_children entries).
    pub actions_start: u32,
    /// Action nodes: offset (in f32 elements) into the regret/strategy arenas,
    /// or [`NO_DATA`] when the node has only one action and stores no rows.
    pub data_offset: u64,
    /// Total contribution of each player when this node is reached.
    pub put: [f64; 2],
    /// Showdown: payoff for winner (+), loser (-), and tie delta.
    /// Fold terminal: t_win = winner's net gain, t_lose = folder's net loss (negative).
    pub t_win: f64,
    pub t_lose: f64,
    pub t_tie: f64,
}

impl Node {
    /// Whether this node owns regret and strategy rows in the solver arenas.
    #[inline]
    pub fn has_data(&self) -> bool {
        self.kind == KIND_ACTION && self.data_offset != NO_DATA
    }
}

impl Tree {
    /// Heap bytes of the tree arrays (nodes, child slots, actions).
    pub fn bytes(&self) -> u64 {
        (self.nodes.len() * std::mem::size_of::<Node>()
            + self.children.len() * std::mem::size_of::<u32>()
            + self.actions.len() * std::mem::size_of::<Action>()) as u64
    }
}

#[derive(Serialize, Deserialize)]
pub struct Tree {
    pub config: TreeConfig,
    /// Street of the root (0 if solving from the flop, 1 from turn, 2 from river).
    pub root_street: u8,
    pub nodes: Vec<Node>,
    pub children: Vec<u32>,
    pub actions: Vec<Action>,
    /// Total f32 elements needed per data arena, per player perspective:
    /// data_size[p] counts elements of action nodes where `player == p`.
    pub data_size: [u64; 2],
}

/// A decision of a finished tree as the builder sees it, to build only what
/// comes after it ([`TreeBuilder::build_from`]).
#[derive(Debug, Clone)]
pub struct Start {
    state: BuildState,
    /// The street the whole tree began on: a bet is a donk bet only after it.
    first_street: u8,
    /// Two paths can have the same pot and stacks but different bets to come.
    path: Vec<Action>,
}

impl Start {
    /// What the player to act can do there with `sizes` in place of the
    /// config's, as [`TreeBuilder::build_from`] would build it.
    pub fn actions(&self, config: &TreeConfig, sizes: &[BetSize]) -> Vec<Action> {
        let stack_me = if config.has_lines() {
            LineWalk::replay_stack(config, &self.path, self.state.to_act as usize)
        } else {
            config.effective_stack
                - (self.state.put[self.state.to_act as usize] - config.starting_pot / 2.0)
        };
        TreeBuilder::new(
            config,
            self.state.street,
            self.first_street,
            &[],
            [0; 2],
            None,
        )
        .legal_actions(&self.state, stack_me, Some(sizes))
    }
}

#[derive(Debug, Clone, Copy)]
struct BuildState {
    street: u8,
    to_act: u8,
    put: [f64; 2],
    street_bet: [f64; 2],
    last_increment: f64,
    num_raises: u8,
    /// Previous street's final aggressor — None after a check-through street
    /// (legacy trees carry it over, see `carry_aggressor_through_checks`).
    last_aggressor: Option<u8>,
    /// Whether the first player already checked this street.
    checked: bool,
}

impl BuildState {
    /// The first decision of the whole tree.
    fn first(config: &TreeConfig, street: u8) -> BuildState {
        let half = config.starting_pot / 2.0;
        BuildState::of_street(street, [half, half], None)
    }

    /// The first decision of a street.
    fn of_street(street: u8, put: [f64; 2], last_aggressor: Option<u8>) -> BuildState {
        BuildState {
            street,
            to_act: OOP,
            put,
            street_bet: [0.0, 0.0],
            last_increment: 0.0,
            num_raises: 0,
            last_aggressor,
            checked: false,
        }
    }

    /// The other player's decision after a first check, a bet or a raise.
    fn after(&self, action: Action) -> BuildState {
        let me = self.to_act as usize;
        let mut st = BuildState {
            to_act: self.to_act ^ 1,
            ..*self
        };
        match action {
            Action::Bet(to) | Action::Raise(to) => {
                st.put[me] += to - self.street_bet[me];
                st.street_bet[me] = to;
                let increment = to - self.street_bet[1 - me].max(self.street_bet[me]);
                st.last_increment = increment.max(self.last_increment);
                st.num_raises += matches!(action, Action::Raise(_)) as u8;
            }
            _ => st.checked = true,
        }
        st
    }

    /// Who has the initiative on the next street when this one is checked
    /// through (see `check_behind`).
    fn initiative_after_checks(&self, config: &TreeConfig) -> Option<u8> {
        self.last_aggressor
            .filter(|_| config.carry_aggressor_through_checks.unwrap_or(false))
    }
}

impl Tree {
    /// The decision that `steps` lead to from the root: an action's index, or
    /// `None` for a card (which card makes no difference to the betting).
    /// `None` when the steps do not lead to a decision.
    pub fn start_at(&self, steps: impl IntoIterator<Item = Option<usize>>) -> Option<Start> {
        let mut st = BuildState::first(&self.config, self.root_street);
        let mut node = &self.nodes[0];
        let mut dealt_after = None; // the street that begins with the next card
        let mut path = Vec::new();
        for step in steps {
            let from = node.children_start as usize;
            let child = match (node.kind, step) {
                (KIND_ACTION, Some(a)) if a < node.num_children as usize => {
                    let action = self.actions[node.actions_start as usize + a];
                    if self.config.has_lines() {
                        path.push(action);
                    }
                    match action {
                        Action::Call(_) => dealt_after = Some(Some(st.to_act ^ 1)),
                        Action::Check if st.checked => {
                            dealt_after = Some(st.initiative_after_checks(&self.config))
                        }
                        Action::Fold => return None,
                        _ => st = st.after(action),
                    }
                    self.children[from + a]
                }
                (KIND_CHANCE, None) => {
                    let child = *self.children[from..from + 52]
                        .iter()
                        .find(|&&c| c != SENTINEL)?;
                    let next = &self.nodes[child as usize];
                    st = BuildState::of_street(next.street, next.put, dealt_after.take()?);
                    child
                }
                _ => return None,
            };
            node = &self.nodes[child as usize];
        }
        (node.kind == KIND_ACTION).then_some(Start {
            state: st,
            first_street: self.root_street,
            path,
        })
    }
}

/// Only the paths named by a line, shared by all cards of a deal. A removal
/// follows the path without adding any of its bets, and wins over an addition.
#[derive(Default)]
struct Lines {
    /// What each had put in at the start of the street, and the most put
    /// in now. Both count from the root. Only Actions count from the street.
    base: f64,
    high: f64,
    pass: Option<Box<Lines>>,
    bets: Vec<Lines>,
    add: bool,
    remove: bool,
}

impl Lines {
    fn at(base: f64, high: f64) -> Self {
        Self {
            base,
            high,
            ..Self::default()
        }
    }

    // At most two distinct bets can be within a millionth of a given amount.
    // Follow or remove the nearer one. An explicit bet replaces both.
    fn near<T>(bets: &[T], diff: impl Fn(&T) -> f64) -> (std::ops::Range<usize>, usize) {
        let i = bets.partition_point(|b| diff(b) <= -1e-6);
        let n = bets[i..].iter().take_while(|b| diff(b) < 1e-6).count();
        let second = n > 1 && diff(&bets[i + 1]) < -diff(&bets[i]);
        (i..i + n, i + usize::from(second))
    }

    fn find(&self, chips: f64) -> Result<usize, usize> {
        let (near, i) = Self::near(&self.bets, |b| b.high - chips);
        if near.is_empty() {
            Err(i)
        } else {
            Ok(i)
        }
    }

    fn new(config: &TreeConfig, street: u8) -> Result<Self, String> {
        if config.add_lines.len() + config.remove_lines.len() > MAX_LINES {
            return Err(format!("a tree takes at most {MAX_LINES} lines"));
        }
        // Even at the last chip we must be able to tell two bets apart.
        let most = config.starting_pot / 2.0 + config.effective_stack;
        if !most.is_finite() || most.next_up() - most > 1e-6 {
            return Err("the pot or stack is too large to tell bets 0.000001 apart".into());
        }
        let stack = config.effective_stack;
        let mut cursors = Vec::with_capacity(config.add_lines.len() + config.remove_lines.len());
        for (cut, list) in [(false, &config.add_lines), (true, &config.remove_lines)] {
            for (i, line) in list.iter().enumerate() {
                validate_line(line, cut, street, Some(stack), config.max_raises).map_err(
                    |why| {
                        let cmd = if cut { "remove_line" } else { "add_line" };
                        format!("{cmd} {}: {why}", i + 1)
                    },
                )?;
                cursors.push(LineCursor {
                    index: i + 1,
                    cut,
                    raw_last: 0.0,
                    rest: line.as_slice(),
                });
            }
        }
        let mut root = Self::default();
        let initial = LineState {
            street,
            base: 0.0,
            high: 0.0,
            increment: 0.0,
            checked: false,
            raises: 0,
        };
        root.insert_group(initial, &mut cursors, stack, config.max_raises)?;
        Ok(root)
    }

    /// Merge lines node-by-node from small to large (as `dedupe_amounts` does),
    /// validating every newly created edge against the merged node's canonical
    /// betting state so cross-line merges can never create illegal actions.
    fn insert_group(
        &mut self,
        state: LineState,
        cursors: &mut [LineCursor<'_>],
        stack: f64,
        max_raises: u8,
    ) -> Result<(), String> {
        let mut passes = Vec::new();
        let mut bets = Vec::new();
        for c in cursors.iter().copied() {
            let Some((&chips, tail)) = c.rest.split_first() else {
                self.remove |= c.cut;
                continue;
            };
            if chips == c.raw_last {
                passes.push(LineCursor {
                    raw_last: chips,
                    rest: tail,
                    ..c
                });
            } else {
                bets.push(c);
            }
        }
        if !passes.is_empty() {
            let facing = state.high > state.base;
            let next_state = if facing || state.checked {
                if state.high == stack {
                    if let Some(c) = passes.iter().find(|c| !c.rest.is_empty()) {
                        let cmd = if c.cut { "remove_line" } else { "add_line" };
                        return Err(format!(
                            "{cmd} {}: the line goes on after an all-in call",
                            c.index
                        ));
                    }
                }
                LineState {
                    street: state.street + 1,
                    base: state.high,
                    high: state.high,
                    increment: 0.0,
                    checked: false,
                    raises: 0,
                }
            } else {
                LineState {
                    checked: true,
                    ..state
                }
            };
            let child = self
                .pass
                .get_or_insert_with(|| Box::new(Self::at(next_state.base, next_state.high)));
            child.insert_group(next_state, &mut passes, stack, max_raises)?;
        }
        if !bets.is_empty() {
            if state.street > 2 {
                let c = bets[0];
                let cmd = if c.cut { "remove_line" } else { "add_line" };
                return Err(format!(
                    "{cmd} {}: the line goes on after the river",
                    c.index
                ));
            }
            bets.sort_unstable_by(|a, b| {
                a.cut
                    .cmp(&b.cut)
                    .then_with(|| a.rest[0].total_cmp(&b.rest[0]))
            });
            let facing = state.high > state.base;
            let mut groups: Vec<Vec<LineCursor<'_>>> = Vec::new();
            for c in bets {
                let chips = c.rest[0];
                let next_cursor = LineCursor {
                    raw_last: chips,
                    rest: &c.rest[1..],
                    ..c
                };
                match self.find(chips) {
                    Ok(at) => {
                        self.bets[at].add |= !c.cut;
                        groups[at].push(next_cursor);
                    }
                    Err(i) => {
                        let cmd = if c.cut { "remove_line" } else { "add_line" };
                        let more = chips - state.high;
                        if more < 1e-6 {
                            return Err(format!(
                                "{cmd} {}: a bet or raise must put in at least 0.000001 more",
                                c.index
                            ));
                        }
                        if chips < stack && stack - chips <= 1e-6 {
                            return Err(format!(
                                "{cmd} {}: go all-in for {stack} or leave more than 0.000001 behind",
                                c.index
                            ));
                        }
                        if facing {
                            if state.raises == max_raises {
                                return Err(format!(
                                    "{cmd} {}: more than {max_raises} raises on one street",
                                    c.index
                                ));
                            }
                            if more + 1e-9 < state.increment && chips != stack {
                                return Err(format!(
                                    "{cmd} {}: raise to at least {} or go all-in",
                                    c.index,
                                    state.high + state.increment
                                ));
                            }
                        }
                        let mut child = Self::at(state.base, chips);
                        child.add = !c.cut;
                        self.bets.insert(i, child);
                        groups.insert(i, vec![next_cursor]);
                    }
                }
            }
            for (child, mut group) in self.bets.iter_mut().zip(groups) {
                let more = child.high - state.high;
                debug_assert!(more >= 1e-6 && child.high - state.base >= 1e-6);
                let next_state = LineState {
                    street: state.street,
                    base: state.base,
                    high: child.high,
                    increment: more,
                    checked: false,
                    raises: state.raises + u8::from(facing),
                };
                child.insert_group(next_state, &mut group, stack, max_raises)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct LineState {
    street: u8,
    base: f64,
    high: f64,
    increment: f64,
    checked: bool,
    raises: u8,
}

#[derive(Clone, Copy)]
struct LineCursor<'a> {
    index: usize,
    cut: bool,
    raw_last: f64,
    rest: &'a [f64],
}

/// With no lines the builder takes () and the walk costs nothing.
trait Changes: Copy {
    fn edit(self, _actions: &mut Vec<Action>) {}
    fn bet_state(self, st: &BuildState, action: Action) -> (BuildState, Self) {
        (st.after(action), self)
    }
    fn called(self, st: &BuildState, to: f64, config: &TreeConfig) -> ([f64; 2], bool, Self) {
        let me = st.to_act as usize;
        let opp = 1 - me;
        let mut put = st.put;
        put[me] += to - st.street_bet[me];
        let stack_after = config.effective_stack - (put[me] - config.starting_pot / 2.0);
        let opp_stack_after = config.effective_stack - (put[opp] - config.starting_pot / 2.0);
        let allin = stack_after <= 1e-6 || opp_stack_after <= 1e-6;
        (put, allin, self)
    }
    fn remaining_stack(self, st: &BuildState, config: &TreeConfig) -> f64 {
        let me = st.to_act as usize;
        config.effective_stack - (st.put[me] - config.starting_pot / 2.0)
    }
    fn after_check(self) -> Self {
        self
    }
    fn can_bet(self, tree: &TreeBuilder<'_>, st: BuildState) -> bool {
        tree.any_bet_possible_from(st.street, st.put, st.last_aggressor)
    }
}

impl Changes for () {}

/// Active line walk. Tracks cumulative chips from the root separately from
/// `starting_pot / 2.0` so multi-raise lines in huge pots do not accumulate
/// rounding drift in `put` or miss exact all-in calls.
#[derive(Clone, Copy)]
struct LineWalk<'a> {
    node: Option<&'a Lines>,
    half: f64,
    street_base: f64,
    from_root: [f64; 2],
}

impl<'a> LineWalk<'a> {
    fn from_path(config: &TreeConfig, root: Option<&'a Lines>, path: &[Action]) -> Self {
        let mut walk = Self {
            node: root,
            half: config.starting_pot / 2.0,
            street_base: 0.0,
            from_root: [0.0, 0.0],
        };
        let mut to_act = 0usize;
        let mut checked = false;
        for &a in path {
            match a {
                Action::Check => {
                    walk.node = walk.node.and_then(|h| h.pass.as_deref());
                    if checked {
                        to_act = 0;
                        checked = false;
                    } else {
                        to_act ^= 1;
                        checked = true;
                    }
                }
                Action::Call(_) => {
                    let opp = 1 - to_act;
                    walk.from_root[to_act] = walk.from_root[opp];
                    walk.street_base = walk.from_root[opp];
                    walk.node = walk.node.and_then(|h| h.pass.as_deref());
                    to_act = 0;
                    checked = false;
                }
                Action::Bet(to) | Action::Raise(to) => {
                    walk.from_root[to_act] = walk.street_base + to;
                    walk.node = walk
                        .node
                        .and_then(|h| h.find(h.base + to).ok().map(|i| &h.bets[i]));
                    to_act ^= 1;
                    checked = false;
                }
                Action::Fold => walk.node = None,
            }
        }
        walk
    }

    fn replay_stack(config: &TreeConfig, path: &[Action], player: usize) -> f64 {
        let walk = Self::from_path(config, None, path);
        config.effective_stack - walk.from_root[player]
    }
}

impl Changes for LineWalk<'_> {
    fn bet_state(mut self, st: &BuildState, action: Action) -> (BuildState, Self) {
        let me = st.to_act as usize;
        let mut next = st.after(action);
        if let Action::Bet(to) | Action::Raise(to) = action {
            self.from_root[me] = self.street_base + to;
            next.put[me] = self.half + self.from_root[me];
            self.node = self
                .node
                .and_then(|h| h.find(h.base + to).ok().map(|i| &h.bets[i]));
        }
        (next, self)
    }

    fn called(mut self, st: &BuildState, _to: f64, config: &TreeConfig) -> ([f64; 2], bool, Self) {
        // Both have put in the same amount. Computing from root avoids
        // accumulating rounding error against a large starting pot.
        let me = st.to_act as usize;
        let opp = 1 - me;
        self.from_root[me] = self.from_root[opp];
        self.street_base = self.from_root[opp];
        let put = [self.half + self.street_base; 2];
        let allin = config.effective_stack - self.street_base <= 1e-6;
        self.node = self.node.and_then(|h| h.pass.as_deref());
        (put, allin, self)
    }

    fn remaining_stack(self, st: &BuildState, config: &TreeConfig) -> f64 {
        config.effective_stack - self.from_root[st.to_act as usize]
    }

    fn after_check(mut self) -> Self {
        self.node = self.node.and_then(|h| h.pass.as_deref());
        self
    }

    fn edit(self, actions: &mut Vec<Action>) {
        let Some(here) = self.node else { return };
        if here.bets.is_empty() {
            return;
        }
        let bet = if here.high == here.base {
            Action::Bet
        } else {
            Action::Raise
        };
        for child in &here.bets {
            if !child.add && !child.remove {
                continue; // only the prefix of a removal
            }
            let (near, i) = Lines::near(actions, |&a| match a {
                Action::Bet(x) | Action::Raise(x) => here.base + x - child.high,
                _ => f64::NEG_INFINITY,
            });
            if child.remove {
                if !near.is_empty() {
                    actions.remove(i);
                }
            } else if child.add {
                let exact = bet(child.high - here.base);
                actions.splice(near, Some(exact));
            }
        }
    }

    fn can_bet(mut self, tree: &TreeBuilder<'_>, mut st: BuildState) -> bool {
        // Walk only the checks. A line may add the only bet left, or take it away.
        loop {
            if self.node.is_none() && !st.checked {
                let stack = (tree.config.effective_stack - self.from_root[0])
                    .min(tree.config.effective_stack - self.from_root[1]);
                return tree.any_bet_possible_with_stack(
                    st.street,
                    st.put,
                    stack,
                    st.last_aggressor,
                );
            }
            let mut actions = tree.legal_actions(&st, self.remaining_stack(&st, tree.config), None);
            self.edit(&mut actions);
            if actions.len() > 1 {
                return true;
            }
            self = self.after_check();
            if !st.checked {
                st = st.after(Action::Check);
            } else if st.street == 2 {
                return false;
            } else {
                st = BuildState::of_street(
                    st.street + 1,
                    st.put,
                    st.initiative_after_checks(tree.config),
                );
            }
        }
    }
}

/// How strictly the builder validates the sizing config.
///
/// `Strict` is for every NEW build: a raise-only size ("2.5x") in a
/// consumed bet/donk list is a build error, because the size the user
/// configured would otherwise silently vanish from the solved tree.
///
/// `LenientLoad` is for rebuilding a tree from a SAVED config only: it
/// reproduces the legacy pre-validation behavior exactly (the raise-only
/// size is silently dropped at action generation), so a .gto file written
/// before the validation existed rebuilds the byte-identical tree layout
/// its arenas were sized against and keeps loading. It relaxes only this
/// check — configs whose pre-fix solve was itself invalid (e.g. bad rake)
/// are still rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strictness {
    Strict,
    LenientLoad,
}

pub struct TreeBuilder<'a> {
    config: &'a TreeConfig,
    root_street: u8,
    /// Cards that can never appear as chance cards (the initial board).
    board_mask: u64,
    /// Abort the build once `nodes` grows past this budget (None = no cap).
    max_nodes: Option<usize>,
    nodes: Vec<Node>,
    children: Vec<u32>,
    actions: Vec<Action>,
    /// See `Start::first_street`.
    first_street: u8,
    /// The sizes of the first decision, in place of the config's.
    first_sizes: Option<Vec<BetSize>>,
    /// Number of hands per player; used to compute data offsets.
    num_hands: [u64; 2],
    data_size: [u64; 2],
}

impl<'a> TreeBuilder<'a> {
    pub fn build(
        config: &'a TreeConfig,
        board: &[u8],
        num_hands: [usize; 2],
    ) -> Result<Tree, String> {
        Self::build_with_limit(config, board, num_hands, None)
    }

    /// [`TreeBuilder::build`] with a node budget: the build aborts with an
    /// error once the tree grows past `max_nodes` nodes (None = no cap), so
    /// an oversized config fails fast instead of exhausting memory before
    /// any post-build size check can run.
    pub fn build_with_limit(
        config: &'a TreeConfig,
        board: &[u8],
        num_hands: [usize; 2],
        max_nodes: Option<usize>,
    ) -> Result<Tree, String> {
        Self::build_with_options(config, board, num_hands, max_nodes, Strictness::Strict)
    }

    /// [`TreeBuilder::build_with_limit`] with explicit [`Strictness`]. Every
    /// new build must use `Strict` (the wrappers above do); `LenientLoad` is
    /// reserved for rebuilding a tree from a saved config, where layout
    /// compatibility with the pre-validation builder matters more than
    /// flagging a size the legacy builder silently dropped.
    pub fn build_with_options(
        config: &'a TreeConfig,
        board: &[u8],
        num_hands: [usize; 2],
        max_nodes: Option<usize>,
        strictness: Strictness,
    ) -> Result<Tree, String> {
        if !(3..=5).contains(&board.len()) {
            return Err("board must have 3 to 5 cards".to_string());
        }
        // `<= 0.0` alone lets NaN through (every comparison on NaN is
        // false), and a non-finite pot/stack poisons every derived amount.
        if !(config.starting_pot > 0.0 && config.starting_pot.is_finite())
            || !(config.effective_stack > 0.0 && config.effective_stack.is_finite())
        {
            return Err("pot and stacks must be positive finite numbers".to_string());
        }
        let root_street = (board.len() - 3) as u8;
        // Reject non-finite sizes (NaN/inf) in EVERY list regardless of
        // strictness: they used to panic dedupe_amounts' sort mid-build, and
        // no legacy save can carry one (such a config could never finish a
        // build, so it could never have been saved). parse_sizes already
        // rejects them; this guards sizes built without it.
        for (player, streets) in [("OOP", &config.oop), ("IP", &config.ip)] {
            for (street, sizing) in streets.iter().enumerate() {
                for (field, list) in [
                    ("bet", &sizing.bet),
                    ("raise", &sizing.raise),
                    ("donk", &sizing.donk),
                ] {
                    for size in list.iter() {
                        let v = match size {
                            BetSize::PotPct(p) | BetSize::AllInUpTo(p) => *p,
                            BetSize::PrevMult(m) => *m,
                            BetSize::Geometric(_, Some(most)) => *most,
                            BetSize::AllIn | BetSize::Geometric(_, None) => continue,
                        };
                        if !v.is_finite() {
                            let street_name = ["flop", "turn", "river"][street];
                            return Err(format!(
                                "{street_name} {player} {field}: size {v} is not a \
                                 finite number"
                            ));
                        }
                    }
                }
            }
        }
        // Strict-only checks: LenientLoad stays permissive so legacy .gto saves
        // continue rebuilding byte-identical trees against their stored arenas.
        if strictness == Strictness::Strict {
            if !config.allin_threshold.is_finite()
                || config.allin_threshold <= 0.0
                || config.allin_threshold > 1.0
            {
                return Err(format!(
                    "allin_threshold must be a finite fraction in (0, 1], got {}",
                    config.allin_threshold
                ));
            }
            for (player, streets) in [("OOP", &config.oop), ("IP", &config.ip)] {
                for (street, sizing) in streets.iter().enumerate() {
                    for (field, list) in [
                        ("bet", &sizing.bet),
                        ("raise", &sizing.raise),
                        ("donk", &sizing.donk),
                    ] {
                        for size in list {
                            let bad = match size {
                                BetSize::PotPct(p) | BetSize::AllInUpTo(p) if *p <= 0.0 => {
                                    Some(format!("size {p} must be a positive finite number"))
                                }
                                BetSize::PrevMult(m) if *m <= 1.0 => {
                                    Some(format!("raise multiple '{m}x' must be > 1"))
                                }
                                BetSize::Geometric(n, most) => geometric_fault(*n, *most),
                                _ => None,
                            };
                            if let Some(msg) = bad {
                                let street_name = ["flop", "turn", "river"][street];
                                return Err(format!("{street_name} {player} {field}: {msg}"));
                            }
                        }
                    }
                }
            }
            // Reject raise-multiple sizes ("2.5x") in bet/donk lists up front:
            // with no prior bet to multiply they are meaningless there, and they
            // used to be dropped silently, solving a tree missing a size the
            // user configured. Only lists the build can consume are checked
            // (nothing below the root street is read, and IP never donks).
            // LenientLoad skips the check: saves written before it existed carry
            // such configs, and their arenas match the tree with the size
            // dropped, which `legal_actions` still reproduces.
            for (player, streets) in [("OOP", &config.oop), ("IP", &config.ip)] {
                for street in root_street as usize..3 {
                    let sizing = &streets[street];
                    let donk_used = player == "OOP" && street > root_street as usize;
                    for (field, list, used) in [
                        ("bet", &sizing.bet, true),
                        ("donk", &sizing.donk, donk_used),
                    ] {
                        if !used {
                            continue;
                        }
                        for size in list {
                            if let BetSize::PrevMult(m) = size {
                                let street_name = ["flop", "turn", "river"][street];
                                return Err(format!(
                                    "{street_name} {player} {field}: '{m}x' is a \
                                     raise-only size — use % of pot or 'a'"
                                ));
                            }
                        }
                    }
                }
            }
        }
        let first = BuildState::first(config, root_street);
        TreeBuilder::new(
            config,
            root_street,
            root_street,
            board,
            num_hands,
            max_nodes,
        )
        .run(first, &[])
    }

    /// Build only what comes after a decision of a tree of this same config:
    /// the same nodes in the same units (what each player has put in counts
    /// from the whole tree's root). `board` is the board at the decision.
    /// `sizes` takes the place of the config's sizes at that one decision, an
    /// all-in only where it is listed.
    pub fn build_from(
        config: &'a TreeConfig,
        start: &Start,
        sizes: Option<&[BetSize]>,
        board: &[u8],
        num_hands: [usize; 2],
        max_nodes: Option<usize>,
    ) -> Result<Tree, String> {
        let root_street = start.state.street;
        if board.len() != root_street as usize + 3 {
            return Err("the board does not match the street".to_string());
        }
        let bad = |s: &BetSize| match s {
            BetSize::PotPct(x) | BetSize::AllInUpTo(x) => !(x.is_finite() && *x > 0.0),
            BetSize::PrevMult(x) => !(x.is_finite() && *x > 1.0),
            BetSize::Geometric(n, most) => geometric_fault(*n, *most).is_some(),
            BetSize::AllIn => false,
        };
        if sizes.is_some_and(|l| l.iter().any(bad)) {
            return Err("bet sizes must be positive numbers".to_string());
        }
        let mut builder = TreeBuilder::new(
            config,
            root_street,
            start.first_street,
            board,
            num_hands,
            max_nodes,
        );
        builder.first_sizes = sizes.map(<[BetSize]>::to_vec);
        builder.run(start.state, &start.path)
    }

    fn new(
        config: &'a TreeConfig,
        root_street: u8,
        first_street: u8,
        board: &[u8],
        num_hands: [usize; 2],
        max_nodes: Option<usize>,
    ) -> TreeBuilder<'a> {
        TreeBuilder {
            config,
            root_street,
            board_mask: board.iter().fold(0u64, |m, &c| m | 1u64 << c),
            max_nodes,
            first_street,
            first_sizes: None,
            nodes: Vec::new(),
            children: Vec::new(),
            actions: Vec::new(),
            num_hands: num_hands.map(|n| n as u64),
            data_size: [0, 0],
        }
    }

    /// The tree of everything from `state` on.
    fn run(mut self, state: BuildState, path: &[Action]) -> Result<Tree, String> {
        if self.config.has_lines() {
            let lines = Lines::new(self.config, self.first_street)?;
            let walk = LineWalk::from_path(self.config, Some(&lines), path);
            self.action_node(state, walk)?;
        } else {
            self.action_node(state, ())?;
        }
        Ok(Tree {
            config: self.config.clone(),
            root_street: self.root_street,
            nodes: self.nodes,
            children: self.children,
            actions: self.actions,
            data_size: self.data_size,
        })
    }

    fn push_node(&mut self, node: Node) -> u32 {
        let idx = self.nodes.len() as u32;
        self.nodes.push(node);
        idx
    }

    /// Enforce the optional node budget. Called on every growth path so an
    /// oversized config aborts mid-build instead of thrashing into OOM.
    fn check_budget(&self) -> Result<(), String> {
        match self.max_nodes {
            Some(cap) if self.nodes.len() >= cap => Err(format!(
                "tree too large: over the max_nodes budget of {cap}; \
                 reduce bet/raise sizes, max_raises, or effective stack"
            )),
            _ => Ok(()),
        }
    }

    fn sizing(&self, player: u8, street: u8) -> &StreetSizing {
        let arr = if player == OOP {
            &self.config.oop
        } else {
            &self.config.ip
        };
        &arr[street as usize]
    }

    /// Generate the list of legal actions for the given state.
    /// `only`: these sizes in place of the config's (and of its all-in).
    fn legal_actions(
        &self,
        st: &BuildState,
        stack_me: f64,
        only: Option<&[BetSize]>,
    ) -> Vec<Action> {
        let me = st.to_act as usize;
        let opp = 1 - me;
        let mut actions = Vec::new();

        let facing = st.street_bet[opp] - st.street_bet[me];
        debug_assert!(facing >= -1e-9);

        if facing > 1e-9 {
            // Facing a bet/raise: fold, call, raise.
            actions.push(Action::Fold);
            actions.push(Action::Call(st.street_bet[opp]));
            let can_raise = stack_me > facing + 1e-9 && st.num_raises < self.config.max_raises;
            if can_raise {
                let pot_after_call = st.put[0] + st.put[1] + facing;
                let max_to = st.street_bet[me] + stack_me; // all-in "to" amount
                let mut candidates: Vec<f64> = Vec::new();
                let sizing = self.sizing(st.to_act, st.street);
                for size in only.unwrap_or(&sizing.raise) {
                    let to = match size {
                        BetSize::PotPct(p) => st.street_bet[opp] + p / 100.0 * pot_after_call,
                        BetSize::PrevMult(m) => st.street_bet[opp] * m,
                        BetSize::AllIn => max_to,
                        BetSize::Geometric(n, most) => {
                            let high = st.street_bet[opp];
                            geometric_to(*n, *most, st.street, high, pot_after_call, max_to)
                        }
                        BetSize::AllInUpTo(p)
                            if !allin_within(max_to - st.street_bet[opp], *p, pot_after_call) =>
                        {
                            continue
                        }
                        BetSize::AllInUpTo(_) => max_to,
                    };
                    candidates.push(to);
                }
                if self.config.add_allin && only.is_none() {
                    candidates.push(max_to);
                }
                let min_to = st.street_bet[opp] + st.last_increment.max(1e-9);
                let mut tos: Vec<f64> = Vec::new();
                for mut to in candidates {
                    if to < min_to {
                        to = min_to;
                    }
                    if to >= max_to - 1e-6 || to >= self.config.allin_threshold * max_to - 1e-6 {
                        to = max_to;
                    }
                    if to > st.street_bet[opp] + 1e-9 {
                        tos.push(to);
                    }
                }
                dedupe_amounts(&mut tos);
                for to in tos {
                    actions.push(Action::Raise(to));
                }
            }
        } else {
            // No bet yet this street: check or bet.
            actions.push(Action::Check);
            if stack_me > 1e-9 {
                let sizing = self.sizing(st.to_act, st.street);
                // Donk situation: OOP leading into the previous street's aggressor.
                let donking = st.to_act == OOP
                    && st.street > self.first_street
                    && st.last_aggressor == Some(IP);
                let own = if donking { &sizing.donk } else { &sizing.bet };
                let size_list = only.unwrap_or(own);
                let pot = st.put[0] + st.put[1];
                let max_to = stack_me;
                let mut candidates: Vec<f64> = Vec::new();
                for size in size_list {
                    let to = match size {
                        BetSize::PotPct(p) => p / 100.0 * pot,
                        // Raise-only: rejected up front in strict builds. The
                        // silent drop must stay for LenientLoad — old saves'
                        // arenas were sized against the dropped-size tree.
                        BetSize::PrevMult(_) => continue,
                        BetSize::AllIn => max_to,
                        BetSize::Geometric(n, most) => {
                            geometric_to(*n, *most, st.street, 0.0, pot, max_to)
                        }
                        BetSize::AllInUpTo(p) if !allin_within(max_to, *p, pot) => continue,
                        BetSize::AllInUpTo(_) => max_to,
                    };
                    candidates.push(to);
                }
                if self.config.add_allin && only.is_none() && (!size_list.is_empty() || !donking) {
                    candidates.push(max_to);
                }
                let mut tos: Vec<f64> = Vec::new();
                for mut to in candidates {
                    if to <= 1e-9 {
                        continue;
                    }
                    if to >= max_to - 1e-6 || to >= self.config.allin_threshold * max_to - 1e-6 {
                        to = max_to;
                    }
                    tos.push(to);
                }
                dedupe_amounts(&mut tos);
                for to in tos {
                    actions.push(Action::Bet(to));
                }
            }
        }
        actions
    }

    fn rake(&self, pot: f64) -> f64 {
        let r = self.config.rake_pct * pot;
        if self.config.rake_cap > 0.0 {
            r.min(self.config.rake_cap)
        } else {
            r
        }
    }

    fn action_node(&mut self, st: BuildState, lines: impl Changes) -> Result<u32, String> {
        self.check_budget()?;
        let only = self.first_sizes.take();
        let mut actions = self.legal_actions(
            &st,
            lines.remaining_stack(&st, self.config),
            only.as_deref(),
        );
        if only.is_none() {
            lines.edit(&mut actions);
        }
        let n = actions.len();
        if n == 0 || n > 250 {
            return Err(format!("a decision needs 1 to 250 actions, got {n}"));
        }

        let actions_start = self.actions.len() as u32;
        self.actions.extend(actions.iter().copied());

        let me = st.to_act as usize;
        let keep_single = self.config.single_action_rows.unwrap_or(false);
        let data_offset = if n > 1 || keep_single {
            let off = self.data_size[me];
            self.data_size[me] += (n as u64) * self.num_hands[me];
            off
        } else {
            NO_DATA
        };

        // Reserve the node before children so parents precede children.
        let node_idx = self.push_node(Node {
            kind: KIND_ACTION,
            player: st.to_act,
            street: st.street,
            num_children: n as u8,
            children_start: 0, // patched below
            actions_start,
            data_offset,
            put: st.put,
            t_win: 0.0,
            t_lose: 0.0,
            t_tie: 0.0,
        });

        let mut child_indices = Vec::with_capacity(n);
        for action in &actions {
            let child = self.apply_action(&st, *action, lines)?;
            child_indices.push(child);
        }
        let children_start = self.children.len() as u32;
        self.children.extend(child_indices);
        self.nodes[node_idx as usize].children_start = children_start;
        Ok(node_idx)
    }

    fn apply_action(
        &mut self,
        st: &BuildState,
        action: Action,
        lines: impl Changes,
    ) -> Result<u32, String> {
        let me = st.to_act as usize;
        match action {
            Action::Fold => {
                // Folder loses what they've put in beyond the start... net loss is
                // their full contribution relative to pre-hand stack; in our EV
                // convention payoffs are measured from the node's pot, so the
                // winner gains the folder's total contribution minus rake.
                let f = st.put[me];
                let pot_raked = 2.0 * f; // matched portion of the pot
                let rake = self.rake(pot_raked);
                Ok(self.push_node(Node {
                    kind: KIND_TERM_FOLD,
                    player: st.to_act, // who folded
                    street: st.street,
                    num_children: 0,
                    children_start: 0,
                    actions_start: 0,
                    data_offset: 0,
                    put: st.put,
                    t_win: f - rake,
                    t_lose: -f,
                    t_tie: 0.0,
                }))
            }
            Action::Check => {
                let next_lines = lines.after_check();
                if st.checked {
                    // Second check: street is over (see check_behind).
                    self.check_behind(st, next_lines)
                } else {
                    // First check: pass action to the other player.
                    self.action_node(st.after(action), next_lines)
                }
            }
            Action::Call(to) => {
                let (put, allin, next_lines) = lines.called(st, to, self.config);
                let aggressor = Some(st.to_act ^ 1);
                self.street_end(st.street, put, aggressor, allin, next_lines)
            }
            Action::Bet(_) | Action::Raise(_) => {
                let (next_st, next_lines) = lines.bet_state(st, action);
                self.action_node(next_st, next_lines)
            }
        }
    }

    /// Handle the second check of a street (called from action_node when the
    /// IP player checks behind, or check-check ends the street).
    fn check_behind(&mut self, st: &BuildState, lines: impl Changes) -> Result<u32, String> {
        // A check-through street clears the initiative: nobody bet, so on the
        // next street OOP leads with its normal bet sizes (a "donk" is a lead
        // INTO the previous street's aggressor). Legacy trees carried the
        // aggressor across and muted OOP's lead unless donk sizes existed —
        // after flop bet/call + turn check/check the default tree gave OOP a
        // lone Check on the river.
        let aggressor = st.initiative_after_checks(self.config);
        self.street_end(st.street, st.put, aggressor, false, lines)
    }

    /// Whether either player has any betting option on `start_street..=2`.
    /// When false, every remaining street would only check down to showdown
    /// with no real decisions, so `street_end` can build an action-free runout.
    fn any_bet_possible_from(
        &self,
        start_street: u8,
        put: [f64; 2],
        aggressor: Option<u8>,
    ) -> bool {
        let half = self.config.starting_pot / 2.0;
        let stack = (self.config.effective_stack - (put[0] - half))
            .min(self.config.effective_stack - (put[1] - half));
        self.any_bet_possible_with_stack(start_street, put, stack, aggressor)
    }

    fn any_bet_possible_with_stack(
        &self,
        start_street: u8,
        put: [f64; 2],
        stack: f64,
        mut aggressor: Option<u8>,
    ) -> bool {
        if stack <= 1e-9 {
            return false;
        }
        let pot = put[0] + put[1];
        let has_bet = |list: &[BetSize], street: u8| {
            list.iter().any(|size| match *size {
                BetSize::PotPct(p) => p / 100.0 * pot > 1e-9,
                BetSize::PrevMult(_) => false,
                BetSize::AllIn => true,
                BetSize::Geometric(n, most) => {
                    geometric_to(n, most, street, 0.0, pot, stack) > 1e-9
                }
                BetSize::AllInUpTo(p) => allin_within(stack, p, pot),
            })
        };
        for street in start_street..=2 {
            let donking = street > self.first_street && aggressor == Some(IP);
            let oop_sizing = self.sizing(OOP, street);
            let oop_list = if donking {
                &oop_sizing.donk
            } else {
                &oop_sizing.bet
            };
            if has_bet(oop_list, street)
                || (self.config.add_allin && (!oop_list.is_empty() || !donking))
            {
                return true;
            }
            let ip_list = &self.sizing(IP, street).bet;
            if has_bet(ip_list, street) || self.config.add_allin {
                return true;
            }
            if !self.config.carry_aggressor_through_checks.unwrap_or(false) {
                aggressor = None;
            }
        }
        false
    }

    /// Street is over: showdown, all-in runout, or next street chance node.
    fn street_end(
        &mut self,
        street: u8,
        put: [f64; 2],
        aggressor: Option<u8>,
        allin: bool,
        lines: impl Changes,
    ) -> Result<u32, String> {
        if street == 2 {
            return Ok(self.showdown_node(2, put));
        }
        let keep_single = self.config.single_action_rows.unwrap_or(false);
        let next = BuildState::of_street(street + 1, put, aggressor);
        if allin || (!keep_single && !lines.can_bet(self, next)) {
            // Runout: chance chain with no action until showdown.
            return self.runout_chance(street, put);
        }
        self.check_budget()?;
        // Chance node into next street, then a fresh action round.
        let next_street = street + 1;
        let node_idx = self.push_node(Node {
            kind: KIND_CHANCE,
            player: 0,
            street: next_street,
            num_children: 0,
            children_start: 0,
            actions_start: 0,
            data_offset: 0,
            put,
            t_win: 0.0,
            t_lose: 0.0,
            t_tie: 0.0,
        });
        // Known waste, kept deliberately: only the static root board is
        // excluded below, so e.g. the river chance node under turn card T
        // still builds a subtree in T's own slot even though traversal
        // (cfr, best_response, gpu) skips already-dealt cards and never
        // visits it (~2% of nodes/arena on flop solves). Excluding ancestor
        // cards would renumber every node and break existing .gto saves.
        let mut child_indices = vec![SENTINEL; 52];
        for card in 0..52u8 {
            if self.board_mask & (1 << card) != 0 {
                continue;
            }
            let child = self.action_node(next, lines)?;
            child_indices[card as usize] = child;
        }
        let children_start = self.children.len() as u32;
        self.children.extend(child_indices);
        let node = &mut self.nodes[node_idx as usize];
        node.children_start = children_start;
        node.num_children = 52;
        Ok(node_idx)
    }

    fn runout_chance(&mut self, street: u8, put: [f64; 2]) -> Result<u32, String> {
        self.check_budget()?;
        let next_street = street + 1;
        let node_idx = self.push_node(Node {
            kind: KIND_CHANCE,
            player: 0,
            street: next_street,
            num_children: 0,
            children_start: 0,
            actions_start: 0,
            data_offset: 0,
            put,
            t_win: 0.0,
            t_lose: 0.0,
            t_tie: 0.0,
        });
        let mut child_indices = vec![SENTINEL; 52];
        for card in 0..52u8 {
            if self.board_mask & (1 << card) != 0 {
                continue;
            }
            let child = if next_street == 2 {
                self.showdown_node(2, put)
            } else {
                self.runout_chance(next_street, put)?
            };
            child_indices[card as usize] = child;
        }
        let children_start = self.children.len() as u32;
        self.children.extend(child_indices);
        let node = &mut self.nodes[node_idx as usize];
        node.children_start = children_start;
        node.num_children = 52;
        Ok(node_idx)
    }

    fn showdown_node(&mut self, street: u8, put: [f64; 2]) -> u32 {
        debug_assert!((put[0] - put[1]).abs() < 1e-6);
        let pot = put[0] + put[1];
        let rake = self.rake(pot);
        self.push_node(Node {
            kind: KIND_TERM_SHOWDOWN,
            player: 0,
            street,
            num_children: 0,
            children_start: 0,
            actions_start: 0,
            data_offset: 0,
            put,
            t_win: put[0] - rake,
            t_lose: -put[0],
            t_tie: -rake / 2.0,
        })
    }
}

fn dedupe_amounts(v: &mut Vec<f64>) {
    // total_cmp: amounts are validated finite at build entry, but a NaN that
    // ever slipped through must not panic the sort (defense in depth — this
    // used to be partial_cmp().unwrap(), which panicked on NaN sizes).
    v.sort_by(f64::total_cmp);
    v.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;

    fn config(add: &[&[f64]], remove: &[&[f64]]) -> TreeConfig {
        let mut cfg = TreeConfig {
            starting_pot: 60.0,
            effective_stack: 100.0,
            ..Default::default()
        };
        cfg.set_lines(&TreeLines {
            add_lines: add.iter().map(|line| line.to_vec()).collect(),
            remove_lines: remove.iter().map(|line| line.to_vec()).collect(),
        })
        .unwrap();
        cfg
    }

    fn at<'a>(tree: &'a Tree, path: &[usize]) -> &'a Node {
        path.iter().fold(&tree.nodes[0], |n, &step| {
            assert!(step < n.num_children as usize);
            &tree.nodes[tree.children[n.children_start as usize + step] as usize]
        })
    }

    fn menu<'a>(tree: &'a Tree, path: &[usize]) -> &'a [Action] {
        let n = at(tree, path);
        assert_eq!(n.kind, KIND_ACTION);
        &tree.actions[n.actions_start as usize..][..n.num_children as usize]
    }

    #[test]
    fn exact_bets_share_a_prefix_and_the_last_raise_can_be_short() {
        let cfg = config(
            &[
                &[90.0],
                &[15.0, 40.0, 70.0, 100.0, 100.0],
                &[15.0, 30.0],
                &[15.0, 40.0, 80.0, 100.0],
                &[15.0000001, 45.0],
                &[15.0, 30.0],
            ],
            &[],
        );
        let t = TreeBuilder::build(&cfg, &[0, 1, 2, 3, 4], [3, 4]).unwrap();
        assert_eq!(menu(&t, &[]), [Check, Bet(15.0), Bet(90.0)]);
        assert_eq!(menu(&t, &[0]), [Check]);
        assert_eq!(
            menu(&t, &[1]),
            [Fold, Call(15.0), Raise(30.0), Raise(40.0), Raise(45.0)]
        );
        assert_eq!(
            menu(&t, &[1, 3]),
            [Fold, Call(40.0), Raise(70.0), Raise(80.0)]
        );
        assert_eq!(menu(&t, &[1, 3, 3]), [Fold, Call(80.0), Raise(100.0)]);
        let end = at(&t, &[1, 3, 3, 2, 1]);
        assert_eq!((end.kind, end.put), (KIND_TERM_SHOWDOWN, [130.0; 2]));
        assert_eq!(menu(&t, &[2]), [Fold, Call(90.0)]);
        assert_eq!(at(&t, &[2, 0]).kind, KIND_TERM_FOLD);
        assert_eq!(at(&t, &[2, 1]).put, [120.0; 2]);
    }

    #[test]
    fn a_shared_bet_keeps_the_exact_totals_on_the_next_street() {
        let mut cfg = config(
            &[&[20.0000001, 20.0000001, 100.0], &[20.0, 20.0, 50.0]],
            &[],
        );
        cfg.oop[1].bet = parse_sizes("33.333333").unwrap();
        let t = TreeBuilder::build(&cfg, &[0, 1, 2, 3], [2; 2]).unwrap();
        assert_eq!(menu(&t, &[]), [Check, Bet(20.0)]);
        assert_eq!(menu(&t, &[1, 1, 4]), [Check, Bet(30.0), Bet(80.0)]);
        assert_eq!(at(&t, &[1, 1, 4, 2, 1]).put, [130.0; 2]);
    }

    #[test]
    fn a_removal_prefix_cannot_give_a_bet_two_children_with_the_same_name() {
        let mut cfg = config(&[&[10.0000014]], &[&[10.0, 20.0]]);
        cfg.starting_pot = 100.0;
        cfg.oop[2].bet = parse_sizes("10.0000008").unwrap();
        let river = |cfg| TreeBuilder::build(cfg, &[0, 1, 2, 3, 4], [2; 2]).unwrap();
        assert_eq!(menu(&river(&cfg), &[]), [Check, Bet(10.0000014)]);

        let mut cfg = config(&[], &[&[10.0000008]]);
        cfg.starting_pot = 100.0;
        cfg.oop[2].bet = parse_sizes("10 10.0000014").unwrap();
        assert_eq!(menu(&river(&cfg), &[]), [Check, Bet(10.0)]);
    }

    #[test]
    fn lines_follow_the_play_across_every_card_and_only_that_play() {
        let cfg = config(
            &[
                &[30.0, 30.0, 75.0, 75.0, 75.0, 92.5],
                &[0.0, 30.0, 30.0, 30.0, 30.0, 80.0],
                &[0.0, 0.0, 30.0, 30.0],
                &[100.0, 100.0],
            ],
            &[],
        );
        let t = TreeBuilder::build(&cfg, &[0, 1, 2], [4, 5]).unwrap();
        for turn in 3..52 {
            assert_eq!(menu(&t, &[1, 1, turn]), [Check, Bet(45.0)]);
            assert_eq!(menu(&t, &[0, 1, 1, turn]), [Check]);
            assert_eq!(menu(&t, &[0, 0, turn]), [Check, Bet(30.0)]);
            for river in 3..52 {
                if turn == river {
                    continue;
                }
                assert_eq!(menu(&t, &[1, 1, turn, 1, 1, river, 0]), [Check, Bet(17.5)]);
                assert_eq!(menu(&t, &[0, 1, 1, turn, 0, 0, river]), [Check, Bet(50.0)]);
                assert_eq!(at(&t, &[0, 0, turn, 1, 1, river]).kind, KIND_TERM_SHOWDOWN);
                assert_eq!(at(&t, &[2, 1, turn, river]).put, [130.0; 2]);
            }
        }
        for n in &t.nodes {
            if n.kind == KIND_ACTION {
                assert!(n.num_children > 0);
                assert_eq!(n.has_data(), n.num_children > 1);
            }
        }
    }

    #[test]
    fn removing_the_last_bet_leaves_an_ordinary_runout() {
        let mut cfg = config(&[], &[&[0.0, 0.0, 30.0]]);
        cfg.oop[2].bet = parse_sizes("50").unwrap();
        let tree = TreeBuilder::build(&cfg, &[0, 1, 2, 3], [2; 2]).unwrap();
        assert_eq!(at(&tree, &[0, 0, 4]).kind, KIND_TERM_SHOWDOWN);
        assert_eq!(tree.data_size, [0; 2]);
        cfg.ip[2].bet = parse_sizes("50").unwrap();
        let tree = TreeBuilder::build(&cfg, &[0, 1, 2, 3], [2; 2]).unwrap();
        assert_eq!(menu(&tree, &[0, 0, 4]), [Check]);
        assert_eq!(menu(&tree, &[0, 0, 4, 0]), [Check, Bet(30.0)]);
    }

    #[test]
    fn a_branch_keeps_the_lines_below_the_size_being_changed() {
        let cfg = config(&[&[10.0, 10.0, 40.0, 80.0], &[0.0, 10.0, 10.0, 60.0]], &[]);
        let t = TreeBuilder::build(&cfg, &[0, 1, 2, 3], [2; 2]).unwrap();
        let start = t.start_at([Some(1), Some(1), None]).unwrap();
        let branch = |sizes| {
            TreeBuilder::build_from(&cfg, &start, sizes, &[0, 1, 2, 3, 4], [2; 2], None).unwrap()
        };
        let same = branch(None);
        assert_eq!(menu(&same, &[]), [Check, Bet(30.0)]);
        assert_eq!(menu(&same, &[1]), [Fold, Call(30.0), Raise(70.0)]);
        let other = branch(Some(&[BetSize::PotPct(25.0), BetSize::PotPct(37.5)]));
        assert_eq!(menu(&other, &[]), [Check, Bet(20.0), Bet(30.0)]);
        assert_eq!(menu(&other, &[1]), [Fold, Call(20.0)]);
        assert_eq!(menu(&other, &[2]), menu(&same, &[1]));
    }

    #[test]
    fn the_limits_apply_to_new_and_saved_lines() {
        for line in [
            &[0.0, 0.0, 0.0][..],
            &[10.0, 19.0],
            &[10.0, 25.0, 39.0],
            &[101.0],
            &[-1.0],
            &[f64::NAN],
            &[f64::INFINITY],
        ] {
            for mode in [Strictness::Strict, Strictness::LenientLoad] {
                let result = TreeBuilder::build_with_options(
                    &config(&[line], &[]),
                    &[0, 1, 2, 3, 4],
                    [1; 2],
                    None,
                    mode,
                );
                assert!(result.is_err(), "{line:?} {mode:?}");
            }
        }
        let mut cfg = config(&[&[10.0, 20.0]], &[]);
        assert!(TreeBuilder::build_with_limit(&cfg, &[0, 1, 2, 3, 4], [1; 2], Some(2)).is_err());
        cfg.max_raises = 0;
        assert!(TreeBuilder::build(&cfg, &[0, 1, 2, 3, 4], [1; 2]).is_err());
        let mut wide = TreeConfig::default();
        wide.set_lines(&TreeLines {
            add_lines: (1..=250).map(|chips| vec![chips as f64]).collect(),
            ..Default::default()
        })
        .unwrap();
        assert!(TreeBuilder::build(&wide, &[0, 1, 2, 3, 4], [1; 2]).is_err());
    }

    #[test]
    fn a_long_fraction_survives_the_json_in_a_save() {
        let all_in = 12.727922061357857;
        let mut cfg = config(&[&[9.899494936611665, all_in]], &[&[11.313708498984761]]);
        cfg.effective_stack = all_in;
        cfg.oop[2].bet = parse_sizes("9.899494936611665").unwrap();
        cfg.allin_threshold = 0.9899494936611665;
        let json = serde_json::to_string(&cfg).unwrap();
        let loaded: TreeConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.effective_stack, all_in);
        assert_eq!(loaded.oop[2].bet, cfg.oop[2].bet);
        assert_eq!(loaded.allin_threshold, cfg.allin_threshold);
        assert_eq!(loaded.lines(), cfg.lines());
        TreeBuilder::build(&loaded, &[0, 1, 2, 3, 4], [2; 2]).unwrap();
    }

    #[test]
    fn a_call_matches_the_last_raise_even_in_a_large_pot() {
        let mut cfg = config(&[&[9.348, 20.871, 36.09, 54.516]], &[]);
        cfg.starting_pot = 1e10;
        let t = TreeBuilder::build(&cfg, &[0, 1, 2, 3, 4], [1; 2]).unwrap();
        let end = at(&t, &[1, 2, 2, 2, 1]);
        assert_eq!(end.put[0], end.put[1]);
        assert_eq!(end.kind, KIND_TERM_SHOWDOWN);
    }

    #[test]
    fn the_same_bets_from_sizes_and_from_lines_make_the_same_tree() {
        let mut sizes = TreeConfig {
            starting_pot: 60.0,
            effective_stack: 100.0,
            ..Default::default()
        };
        sizes.oop[1].bet = parse_sizes("50 a").unwrap();
        sizes.ip[1].raise = parse_sizes("2x").unwrap();
        let lines = config(&[&[100.0], &[30.0, 60.0]], &[]);
        let mut hybrid = config(
            &[&[30.0, 60.0], &[95.0], &[30.0, 30.0, 45.0]],
            &[&[95.0], &[30.0, 30.0, 45.0]],
        );
        hybrid.oop = sizes.oop.clone();
        let build = |cfg| {
            let mut t = TreeBuilder::build(cfg, &[0, 1, 2, 3], [7, 9]).unwrap();
            t.config = TreeConfig::default();
            serde_json::to_vec(&t).unwrap()
        };
        assert_eq!(build(&lines), build(&sizes));
        assert_eq!(build(&hybrid), build(&sizes));
        let json = serde_json::to_value(&sizes).unwrap();
        assert!(json.get("add_lines").is_none() && json.get("remove_lines").is_none());
        let old: TreeConfig = serde_json::from_value(json).unwrap();
        assert_eq!(build(&old), build(&sizes));
        let json = serde_json::to_value(&hybrid).unwrap();
        assert_eq!(json["add_lines"][0], serde_json::json!([30.0, 60.0]));
        assert_eq!(json["remove_lines"][0], serde_json::json!([95.0]));
        assert_eq!(json["ip"][0]["donk"], serde_json::json!([]));
        let loaded: TreeConfig = serde_json::from_value(json).unwrap();
        assert_eq!(loaded.lines(), hybrid.lines());
        assert_eq!(build(&loaded), build(&sizes));
    }

    #[test]
    fn merged_near_equal_lines_keep_legal_actions_and_reject_illegal_merges() {
        // Near-equal prefixes merge smallest-to-largest at each node, so the
        // turn bet after 15 keeps a legal > 1e-6 size and IP faces Fold/Call/Raise.
        let cfg = config(
            &[
                &[5.0, 15.00000099999999, 15.00000099999999],
                &[5.0000005, 15.0, 15.0, 15.0000010000001, 25.0],
            ],
            &[],
        );
        let t = TreeBuilder::build(&cfg, &[0, 1, 2], [2; 2]).unwrap();
        let turn_oop = menu(&t, &[1, 2, 1, 3]);
        assert_eq!(turn_oop.len(), 2);
        let turn_ip = menu(&t, &[1, 2, 1, 3, 1]);
        assert_eq!(turn_ip[0], Fold);
        assert!(matches!(turn_ip[1], Call(x) if x >= 1e-6));
        assert!(matches!(turn_ip[2], Raise(_)));
        // Every non-check action in the tree must be strictly >= 1e-6.
        for &a in &t.actions {
            if let Bet(x) | Raise(x) = a {
                assert!(x >= 1e-6, "illegal tiny action {a:?}");
            }
        }

        // Cross-line merge that drops a downstream raise below the merged
        // min-raise increment must be rejected cleanly.
        let bad_min_raise = config(&[&[5.0, 15.0], &[5.0000008, 15.0000016, 25.0000024]], &[]);
        assert!(TreeBuilder::build(&bad_min_raise, &[0, 1, 2], [2; 2]).is_err());

        // A remove_line merging upward into a slightly larger add_line cannot
        // leave a sub-1e-6 next-street bet.
        let bad_remove = config(
            &[&[5.0, 15.00000099999999]],
            &[&[5.0000005, 15.0, 15.0, 15.0000010000001]],
        );
        assert!(TreeBuilder::build(&bad_remove, &[0, 1, 2], [2; 2]).is_err());
    }

    #[test]
    fn multi_raise_allin_in_a_large_pot_does_not_drift() {
        for line in [
            &[
                1.00000045,
                3.0,
                5.00000090,
                9.0,
                13.00000135,
                21.0,
                29.00000180,
                45.0,
                100.0,
                100.0,
            ][..],
            &[
                1.00000055,
                3.0,
                5.00000110,
                9.0,
                13.00000165,
                21.0,
                29.00000220,
                45.0,
                100.0,
                100.0,
            ][..],
        ] {
            let mut cfg = config(&[line], &[]);
            cfg.starting_pot = 1e10;
            cfg.effective_stack = 100.0;
            cfg.oop[1].bet = parse_sizes("50 a").unwrap();
            let t = TreeBuilder::build(&cfg, &[0, 1, 2], [1; 2]).unwrap();
            // After 9 raises + all-in call on the flop, the turn is a runout
            // (chance node into river, then showdown) with exact effective_stack put.
            let turn_card = at(&t, &[1, 2, 2, 2, 2, 2, 2, 2, 2, 1, 3]);
            assert_eq!(turn_card.kind, KIND_CHANCE);
            let showdown = at(&t, &[1, 2, 2, 2, 2, 2, 2, 2, 2, 1, 3, 4]);
            assert_eq!(showdown.kind, KIND_TERM_SHOWDOWN);
            assert_eq!(showdown.put, [5e9 + 100.0; 2]);
        }
    }

    #[test]
    fn add_and_remove_same_line_removes_only_the_nearest_menu_bet() {
        let mut only_remove = config(&[], &[&[10.0000005]]);
        only_remove.starting_pot = 100.0;
        only_remove.oop[2].bet = parse_sizes("10 10.0000012").unwrap();
        let mut add_and_remove = only_remove.clone();
        add_and_remove.add_lines = vec![vec![10.0000005]];
        let river = |cfg| TreeBuilder::build(cfg, &[0, 1, 2, 3, 4], [2; 2]).unwrap();
        assert_eq!(
            menu(&river(&add_and_remove), &[]),
            menu(&river(&only_remove), &[])
        );
        assert_eq!(menu(&river(&add_and_remove), &[]), [Check, Bet(10.0000012)]);
    }

    #[test]
    fn serde_and_builder_enforce_line_limits() {
        let mut base = serde_json::to_value(TreeConfig::default()).unwrap();
        base["add_lines"] = serde_json::json!([[]]);
        assert!(serde_json::from_value::<TreeConfig>(base.clone()).is_err());

        let too_long: Vec<f64> = (1..=MAX_LINE_STEPS + 1).map(|i| i as f64).collect();
        base["add_lines"] = serde_json::json!([too_long]);
        assert!(serde_json::from_value::<TreeConfig>(base.clone()).is_err());

        let half_plus = MAX_LINES / 2 + 1;
        let over = TreeConfig {
            add_lines: vec![vec![10.0]; half_plus],
            remove_lines: vec![vec![10.0]; half_plus],
            ..Default::default()
        };
        assert!(TreeBuilder::build(&over, &[0, 1, 2, 3, 4], [1; 2]).is_err());
    }
}
