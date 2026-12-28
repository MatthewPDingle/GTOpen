//! Why a hand bets: what one action gains over another (a bet over a check,
//! a raise over a call), split by what the opponent holds and how the
//! opponent answers.
//!
//! With both strategies fixed, a hand's counterfactual value is LINEAR in the
//! opponent's reach. So the opponent's range can be cut into pieces and the
//! hand's value worked out against each piece on its own: the pieces add back
//! up to the EV gap between the two actions exactly, later streets included.
//! Nothing here is estimated.
//!
//! A piece is one opponent combo together with its suit-symmetric twins (its
//! orbit under the suit swaps that fix the board and the cards dealt so far).
//! Keeping the twins together keeps the reach symmetric, which the traversal's
//! shared chance branches rely on; on a board with no symmetry a piece is a
//! single combo.
//!
//! The pieces are then taken together into UNITS: one kind of the opponent's
//! hands (the caller's `groups`), on one side of the hand, giving one reply.
//! The side is who is ahead NOW, on the board as it lies: 22 is ahead of a
//! flush draw and AK behind 22, whatever their equities, which is how a
//! player says it. A unit goes whole to one of these parts, by the reply, the
//! sign of its gain over the base action and the side:
//!
//! | reply        | gains                                      | costs                          |
//! |--------------|--------------------------------------------|--------------------------------|
//! | fold         | ahead: denial, behind: bluff, level: split | lost (pays more after a check) |
//! | call         | ahead: value, behind: draw, later or block | behind: pays, ahead: bloat     |
//! | raise        | ahead: value, behind: draw, later or block | raised                         |
//!
//! (Until 1.67 each PIECE went to a part by itself, by raw equity: ace high
//! could be on a gain's line and on the opposite cost's at once, and 22 was
//! "behind" a flush draw.)
//!
//! A better hand that stays in and that the hand still gains from is three
//! different stories, told apart by HOW THE POT ENDS (`Ends`): the walks keep
//! every hand's value by ending (it wins the showdown, takes the pot because
//! the opponent folds, splits, folds, loses the showdown), each counted from
//! folding at the decision, so a unit's gain over the base action is a sum
//! over the five. Where most of it is
//!   - showdowns won (or split), the hand gets there in a bigger pot: "draw";
//!   - pots taken, the better hand called now and folds to a later bet:
//!     "later" (on the river, to a raise back);
//!   - less given up and lost, the hand only gets away cheaper than after the
//!     base action, say a small bet that saves it calling a bigger one:
//!     "block".
//!
//! So a hand is never said to draw against a hand it cannot beat. (All three
//! were one part before, and A4 that bet T55 read "called by quads, with a
//! bigger pot for when it improves": Matt, 2026-12-23, "no matter how the
//! board runs out". What quads bring is a block's few cents.) `how` keeps the
//! five of every part, so a reader can say how a cost comes about too:
//! "raised, and has to fold".
//!
//! What the hand does AFTER the action matters as much as the action. A hand
//! that never checks has no solved play after a check worth the name (the
//! average strategy is weighted by the hand's own reach), and valuing the
//! check by it makes every such bet look better than it is. So after each of
//! the two actions the hand plays its BEST REPLY to the opponent's solved
//! strategy, worked out once against the whole range and then held fixed
//! (`ReplyPolicy`), which keeps the value linear and the split exact. For a
//! hand that takes both actions this is its solved value, to the solve's
//! accuracy. It is only right where the opponent's strategy is solved: an
//! action the acting player's range takes less than `PLAYED` of the time is
//! a line nobody was trained on, the best reply would feed on the opponent's
//! leftover play there, and the hand keeps its average play instead
//! (`base_solved` / `target_solved` say which). Such numbers are right on
//! average over the range, but hand by hand they are wrong, and so are the
//! reasons: the leftover play after a check loses to some hands in ways no
//! solved play would, and that turns up as a reason to bet. A caller that
//! wants the truth there works on a private copy (`Solver::fork`): it makes
//! every hand take the hardly played action as often as everything else
//! together (`play_sometimes`), solves the copy on, splits on the copy and
//! shows the result with the frequencies of the solve it copied (`show_as`).
//! With the action played by the whole range, both players learn its line.
//! The play on the way to the decision is held as solved, so both ranges
//! arrive as they do in the solve; the other line is then the same game as
//! before (every hand's reach into it shrinks by the same factor), and the
//! size of the share changes no answer. An even split makes the solve's
//! accuracy figure count the new line as much as the old one, so it says
//! when the new line is learned. The server's WHY does this unseen.
//!
//! How it is worked out. The plain way is one EV traversal per piece, each
//! for all of the player's hands (`traverse_reply`): hundreds of walks of the
//! whole tree on a flop. The same numbers come from walking the tree the
//! other way round, a few of the PLAYER'S hands at a time against every
//! opponent hand at once (`traverse_reply_against`). A hand that plays a
//! fixed best reply takes one action at each of its decisions, so it is
//! only carried down that one line, and the opponent's strategy at a node
//! is read once for all the hands carried there. On a wide single-raised
//! flop that is about a sixtieth of the work (4 threads: 184 s the plain
//! way, 3 s this way, every number the same to four decimals of a big
//! blind). `tests/reasons.rs` holds the plain way and checks the two agree.
//!
//! Any two actions can be compared, not only a bet with a check: the louder
//! one is the action explained (`target`) and the quieter one what it is
//! compared with (`base`), in the order fold, check or call, then bets and
//! raises by size. So a raise can be read against a fold, a big bet against a
//! small one, and a CALL against a FOLD. A call that ends the betting has no
//! reply from the opponent to split by, so the split is by what the opponent
//! holds alone, in six of the parts:
//!
//! | the caller is | gains                                                       | costs                       |
//! |---------------|-------------------------------------------------------------|-----------------------------|
//! | ahead         | value: beats a hand that bet                                | bloat: loses to it later    |
//! | behind        | draw: catches up often enough; later: makes it fold later   | pays: loses to a better one |
//! | level         | split: shares the pot with it; later: makes it fold later   | pays                        |
//!
//! (`ReasonsView::closes` says the split is of this kind, and a reader names
//! the parts for a call: "ahead", "catches up", "bluffs later", "loses
//! later", "loses", "chops".) A fold has no line after it, so it is never the unsolved one of
//! the two.
//!
//! LEVEL: a piece that is exactly as strong as the hand on the board as it
//! lies: the same hand in other suits (AK against AK), or two hands that both
//! play the board. It is no better or weaker hand of its kind (AK is not
//! "behind better ace high" against another AK), so it is counted under its
//! own group, `SAME_HAND`, in `who`, whatever kind of hand the caller says it
//! is, and a call's gain against it is the ninth part, `split`. In a bet's
//! split it takes the parts of a hand that is behind, except that a call that
//! costs is `bloat`, not `pays`: nothing better called.
//!
//! The work is offered in steps (`reasons_plan` / `reasons_step` /
//! `reasons_finish`; a step is some of the player's hands) so a server can
//! let other requests at the solver between steps and report progress;
//! `bet_reasons` runs them all.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    best_response::{Ends, ReplyPolicy, ENDS, END_FOLDS, END_LOSES, END_TAKES},
    cards::{combo_to_string, Card},
    cfr::Solver,
    evaluator::evaluate7,
    game::{Dealt, HandInfo},
    query::PathStep,
    tree::{Action, KIND_ACTION},
};

/// Part names, in the order every `parts` array uses.
pub const PARTS: [&str; 11] = [
    "value", "denial", "bluff", "draw", "lost", "pays", "bloat", "raised", "split", "later",
    "block",
];
const VALUE: usize = 0;
const DENIAL: usize = 1;
const BLUFF: usize = 2;
const DRAW: usize = 3;
const LOST: usize = 4;
const PAYS: usize = 5;
const BLOAT: usize = 6;
const RAISED: usize = 7;
const SPLIT: usize = 8;
const LATER: usize = 9;
const BLOCK: usize = 10;
const NP: usize = PARTS.len();

/// Share of the acting player's range that must take an action for the line
/// after it to count as solved (see the module notes).
pub const PLAYED: f32 = 0.05;

/// The group, in a hand's `who`, of the opponent's hands that are LEVEL with
/// it (see the module notes): no kind of hand, so past every caller's own
/// groups, which must stay below it.
pub const SAME_HAND: u16 = 255;

/// How often every hand takes a hardly played action in the private copy
/// that learns its line, when it is the only such action: as often as all
/// the rest (see the module notes). `try_share` for any number of them.
pub const TRY_SHARE: f32 = 0.5;

/// The share each of `n` hardly played actions gets in the private copy:
/// the same as what the hand does now, all together.
pub fn try_share(n: usize) -> f32 {
    1.0 / (n + 1) as f32
}

/// A step on the way to a decision that the acting range hardly ever takes:
/// nothing after it was solved.
#[derive(Debug, Clone, PartialEq)]
pub struct RareStep {
    pub player: u8,
    /// 0 flop, 1 turn, 2 river.
    pub street: u8,
    /// The action's label ("Check", "Bet 10.80 (22%)").
    pub action: String,
    pub share: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum Reply {
    Fold,
    Call,
    Raise,
}

/// Who has the better hand on the board as it lies at the decision, seen from
/// the acting player's side.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Side {
    Ahead,
    Behind,
    /// The same strength: the same hand in other suits, or two hands that
    /// both play the board.
    Level,
}

/// The part one unit of the split belongs to (the tables in the module
/// notes): what one kind of the opponent's hands, on one side of the hand,
/// brings by one reply. `by`: what it brings, by how the pot ends (`Ends`'
/// order), each counted from folding at the decision; its sum's sign is the
/// unit's. `closes`: a call against a fold, whose one stand-in reply is a call.
fn part_of(reply: Reply, side: Side, by: &[f64; ENDS], closes: bool) -> usize {
    let gains = by.iter().sum::<f64>() > 0.0;
    if !gains {
        return match (reply, side) {
            (Reply::Fold, _) => LOST,
            (Reply::Raise, _) => RAISED,
            (Reply::Call, Side::Ahead) => BLOAT,
            (Reply::Call, Side::Level) if !closes => BLOAT,
            (Reply::Call, _) => PAYS,
        };
    }
    if reply == Reply::Fold {
        // the same hand's fold takes the half of the pot it would have won
        return match side {
            Side::Ahead => DENIAL,
            Side::Behind => BLUFF,
            Side::Level => SPLIT,
        };
    }
    if side == Side::Ahead {
        return VALUE;
    }
    // a better hand (or the same one) stays in, and the hand still gains:
    // by getting there, by a bet that makes it fold later, or only by losing
    // less than it would have
    let less = by[END_FOLDS] + by[END_LOSES];
    let takes = by[END_TAKES];
    let shows = by.iter().sum::<f64>() - less - takes;
    if less >= takes && less >= shows {
        BLOCK
    } else if takes > shows {
        LATER
    } else if closes && side == Side::Level {
        SPLIT
    } else {
        DRAW
    }
}

/// How strong each hand is on the board as it lies (0 for a hand that shares
/// a card with it).
fn strengths(hands: &[HandInfo], board: &[Card]) -> Vec<u32> {
    let mut cards = board.to_vec();
    hands
        .iter()
        .map(|h| {
            if board.contains(&h.c1) || board.contains(&h.c2) {
                return 0;
            }
            cards.truncate(board.len());
            cards.extend([h.c1, h.c2]);
            evaluate7(&cards)
        })
        .collect()
}

/// What a part keeps of how it comes about: the five endings (`Ends`), how
/// much of the part the other player's raises bring, how often its hands meet
/// this one with its reply (a share of the range), and how often this hand
/// then gives up later (in a part of folds: how often it would have).
const HOW: usize = ENDS + 3;
const HOW_RAISES: usize = ENDS;
const HOW_OFTEN: usize = ENDS + 1;
const HOW_GIVES_UP: usize = ENDS + 2;

/// The numbers per kind of the opponent's hands (`ReasonsHand::kinds`): how
/// much of the range folds, calls and raises, first the hands this one is
/// ahead of (or level with), then those that are ahead of it.
const KINDS: usize = 6;

/// What a hand gets in all, however the pot ends.
fn worth(e: &Ends) -> f64 {
    e.iter().map(|x| x[1]).sum()
}

/// Most hands of the acting player that go down the tree in one walk. The
/// opponent's side of a node is worked out once for all of them, so more is
/// cheaper per hand, up to about this many (measured on a wide flop: 4 hands
/// a walk take 1.8 times the work of 32, 64 the same as 32).
const TOGETHER: usize = 32;

/// The caller's label for each opponent hand, and how many labels there are.
#[derive(Clone, Copy)]
struct Labels<'a> {
    groups: &'a [u16],
    ng: usize,
}

/// One hand's sums over the pieces (`ReasonsAcc`'s rows for it).
struct HandRow {
    base: f64,
    target: f64,
    parts: [f64; NP],
    who: Vec<f64>,
    /// Per part, by how the pot ends and the rest of `HOW`.
    how: [[f64; HOW]; NP],
    /// Per group, how often it meets the hand with each reply (`KINDS`).
    kinds: Vec<f64>,
}

/// Everything fixed before the first step: the decision, the two actions
/// compared, the opponent's replies and the pieces of the opponent's range.
pub struct ReasonsPlan {
    pub player: usize,
    pub base: usize,
    pub target: usize,
    /// Solver iteration the plan was made at: a caller that lets the solver
    /// go between steps compares it to see that nothing moved.
    pub iteration: u32,
    /// The decision is on the river.
    pub river: bool,
    node_idx: u32,
    base_child: u32,
    target_child: u32,
    base_folds: bool,
    /// Index into `spot.suit_perms` mapping browsed-branch hands onto
    /// canonical-branch hands (0 = identity), and its inverse.
    perm: usize,
    inv_perm: usize,
    reply_children: Vec<u32>,
    reply_kind: Vec<Reply>,
    /// What the acting player gets by folding here and now, on the scale of
    /// the terminals' payoffs (its loss of what it has put in): the zero the
    /// `Ends` are counted from.
    given_up: f64,
    /// How strong each player's hands are on the board as it lies here, the
    /// acting player's first (`strengths`).
    strong: [Vec<u32>; 2],
    /// Opponent's average strategy at the target's child (replies x hands).
    sigma_o: Vec<f32>,
    reach_o: Vec<f32>,
    /// Acting player's reach and average strategy in browsed-branch hand order
    /// (so `hand_view` and `ReasonsView::show_as` read them directly).
    reach_p: Vec<f32>,
    sigma_p: Vec<f32>,
    dealt: Dealt,
    /// How much of the acting player's range takes the base / the target
    /// action here, and whether the line after it counts as solved.
    pub base_share: f32,
    pub target_share: f32,
    pub base_solved: bool,
    pub target_solved: bool,
    /// The explained action ends the betting (a call): the opponent has no
    /// reply to it, and the split is by what the opponent holds alone.
    pub closes: bool,
    /// The children of the decision whose line is solved: after those the
    /// acting player plays its best reply.
    reply_roots: Vec<u32>,
    /// That best reply, written down by the first `reasons_step` (it costs
    /// two walks of the tree, and a plan made only to see which actions are
    /// compared, or to look an answer up, never needs it).
    policy: std::sync::OnceLock<ReplyPolicy>,
    /// Opponent hand indexes, one list per piece.
    orbits: Vec<Vec<u32>>,
    valid: Vec<f64>,
    actions: Vec<String>,
    replies: Vec<String>,
}

impl ReasonsPlan {
    /// Of the two actions compared, the ones the range takes too rarely for
    /// their line to be solved (action indexes at the decision).
    pub fn unsolved(&self) -> Vec<usize> {
        let mut out = Vec::new();
        if !self.base_solved {
            out.push(self.base);
        }
        if !self.target_solved {
            out.push(self.target);
        }
        out
    }

    /// Override whether the lines after `base` and `target` count as solved.
    /// After `play_sometimes` halves the other actions' shares, an action that
    /// was played in `[PLAYED, 2 * PLAYED)` drops below `PLAYED` on the copy
    /// even though its line is solved. A fold has no line after it, so it
    /// stays solved without adding a best-reply root.
    pub fn mark_solved(&mut self, base: bool, target: bool) {
        self.base_solved = self.base_folds || base;
        self.target_solved = target;
        self.reply_roots.clear();
        if self.base_solved && !self.base_folds {
            self.reply_roots.push(self.base_child);
        }
        if self.target_solved {
            self.reply_roots.push(self.target_child);
        }
        self.policy = std::sync::OnceLock::new();
    }

    /// What the opponent's replies to the explained action are, in order:
    /// "fold", "call" or "raise" (a call that ends the betting has the one
    /// stand-in, "call").
    pub fn reply_kinds(&self) -> Vec<&'static str> {
        self.reply_kind
            .iter()
            .map(|k| match k {
                Reply::Fold => "fold",
                Reply::Call => "call",
                Reply::Raise => "raise",
            })
            .collect()
    }

    /// Number of `reasons_step` units: the acting player's hands.
    pub fn len(&self) -> usize {
        self.reach_p.len()
    }

    pub fn is_empty(&self) -> bool {
        self.reach_p.is_empty()
    }

    /// Pieces the opponent's range is cut into.
    pub fn pieces(&self) -> usize {
        self.orbits.len()
    }

    /// A good number of hands to give `reasons_step` at a time when other
    /// work waits for the solver in between: enough for every thread to
    /// carry two full walks.
    pub fn turn(&self) -> usize {
        2 * TOGETHER * rayon::current_num_threads().max(1)
    }
}

/// Running sums over the pieces done so far.
pub struct ReasonsAcc {
    /// The caller's groups and, last, the hands level with the hand
    /// (`SAME_HAND` in the result).
    ng: usize,
    parts: Vec<f64>,
    who: Vec<f64>,
    how: Vec<[f64; HOW]>,
    kinds: Vec<f64>,
    cfv_base: Vec<f64>,
    cfv_target: Vec<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReasonsHand {
    pub combo: String,
    pub c1: u8,
    pub c2: u8,
    /// Reach of the hand at the decision.
    pub reach: f32,
    /// How often the hand takes the explained action / the base action.
    pub freq: f32,
    pub base_freq: f32,
    /// EV of the explained action minus EV of the base action. `None` when
    /// no opponent holding is compatible with the hand.
    pub gain: Option<f32>,
    /// The gain split into `PARTS`; sums to `gain`.
    pub parts: Option<[f32; NP]>,
    /// Per part, the caller's opponent groups that make it up: (group,
    /// amount). The hands level with this one are group `SAME_HAND`.
    pub who: Vec<Vec<(u16, f32)>>,
    /// Per part, how it comes about: the same amount by how the pot ends
    /// (`Ends`' order: the hand wins the showdown, takes the pot because the
    /// other player folds, splits it, folds, loses the showdown), each
    /// counted from folding at the decision. In a part of the other
    /// player's folds (denial, bluff, lost) the endings are those of the base
    /// action, each counted from winning the pot at once: what the fold
    /// saves the hand from, or costs it. A part's five add up to it.
    /// The sixth is what raises bring of the part (against ace high that
    /// raises more often than it calls, "called by ace high" would be
    /// untrue). The seventh is how often the part's hands meet this one with
    /// their reply, as a share of the range, and the eighth how often this
    /// hand then folds later (where they fold: how often it would have after
    /// the base action). `[]` for a part that is nothing.
    pub how: Vec<Vec<f32>>,
    /// The opponent's range by kind of hand and side: (group, 1 the hand is
    /// ahead of it on the board as it lies / -1 behind / 0 level, how much of
    /// the range folds, calls and raises). Adds up to 1, but for kinds under a
    /// twentieth of a percent. A call against a
    /// fold has no reply: the hands are all under "calls".
    pub kinds: Vec<(u16, i8, [f32; 3])>,
}

/// One holding of the opponent's in one hand's split (`Solver::reasons_one`):
/// where the hand's gains and costs come from, holding by holding.
#[derive(Debug, Clone, PartialEq)]
pub struct Against {
    /// The holding's index in the opponent's hand list.
    pub hand: u32,
    /// How much of the opponent's range this holding is, as the range meets
    /// the hand (holdings that share a card with it are no part of it): the
    /// shares of one hand's list add up to 1.
    pub share: f32,
    /// The hand is ahead of the holding on the board as it lies.
    pub ahead: bool,
    /// The hand is LEVEL with the holding (the same hand in other suits, see
    /// the module notes): `SAME_HAND` in `who`, no better or weaker hand of
    /// its kind.
    pub level: bool,
    /// One entry per reply of the holding's that moved the split.
    pub replies: Vec<AgainstReply>,
    /// The piece the holding belongs to, by its first holding (which may
    /// itself share a card with the hand, and so not be in the list). What
    /// follows is the piece's, so twins all say the same.
    pub piece: u32,
    /// Shares of the run-outs the hand wins and ties against the holding's
    /// piece when both stay to the end.
    pub wins: f32,
    pub ties: f32,
    /// How the pot ends against the holding's piece after the base action.
    pub base: Ends,
    /// The same after each reply to the explained action (all of them, in
    /// `ReasonsView::replies`' order), the reply's own frequency included.
    pub after: Vec<Ends>,
}

/// What one reply of a holding adds to a hand's split.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AgainstReply {
    /// Which of the replies it is (`ReasonsView::replies`' order).
    pub reply: u8,
    /// The part it went to: an index into `PARTS`.
    pub part: u8,
    /// What it adds to that part. The entries of a part over all holdings
    /// add up to the part. (One holding's can point the other way: the part
    /// is its kind of hand's, taken together.)
    pub amount: f32,
    /// How often the holding gives the reply.
    pub often: f32,
    /// The reply is a raise. A raise can feed a part named for a call: a
    /// weaker hand's raise is value, a better hand's can be draw.
    pub raise: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReasonsView {
    pub player: u8,
    pub base: usize,
    pub target: usize,
    pub actions: Vec<String>,
    pub replies: Vec<String>,
    pub parts: Vec<&'static str>,
    pub hands: Vec<ReasonsHand>,
    /// The decision is on the river (no card to come).
    pub river: bool,
    /// Pieces the opponent's range was cut into.
    pub pieces: usize,
    pub iteration: u32,
    /// How much of the acting player's range takes the base / the target
    /// action here.
    pub base_share: f32,
    pub target_share: f32,
    /// Whether the line after the action is played often enough (`PLAYED`)
    /// to be solved. When it is not, the numbers are right on average over
    /// the range and wrong hand by hand, reasons included.
    pub base_solved: bool,
    pub target_solved: bool,
    /// The explained action ends the betting (a call compared with a fold):
    /// the parts are what the hand wins from and loses to, not replies.
    #[serde(default)]
    pub closes: bool,
    /// The split was read off a private copy of the solve in which a hardly
    /// played action is played (`show_as`); the frequencies are the solve's own.
    #[serde(default)]
    pub aside: bool,
}

impl ReasonsView {
    /// Show a split made on a private copy with the frequencies, reaches and
    /// shares of the solve it was copied from (`shown`: that solve's plan for
    /// the same decision and the same two actions).
    pub fn show_as(&mut self, shown: &ReasonsPlan) {
        let nh = self.hands.len();
        for (i, h) in self.hands.iter_mut().enumerate() {
            h.reach = shown.reach_p[i];
            h.freq = shown.sigma_p[shown.target * nh + i];
            h.base_freq = shown.sigma_p[shown.base * nh + i];
        }
        self.base_share = shown.base_share;
        self.target_share = shown.target_share;
        self.iteration = shown.iteration;
        self.aside = true;
    }
}

/// Kinds of hand the WHY story is told in: a made hand, or a draw for a hand
/// that has nothing else (mirrors GROUPS in web/js/why.js — keep the two in
/// lockstep; a group's index here is its label there).
pub const STORY: [&str; 21] = [
    "sf",
    "quads",
    "boat",
    "flush",
    "straight",
    "set",
    "trips",
    "two_pair",
    "overpair",
    "top_pair",
    "second_pair",
    "third_pair",
    "weak_pair",
    "underpair",
    "combo",
    "fd",
    "oesd",
    "gutshot",
    "ace_high",
    "king_high",
    "no_made",
];

/// The `STORY` index of a hand from its `report::classify` categories.
pub fn story_group(made: u8, draw: u8) -> u16 {
    let made = crate::report::MADE[made as usize];
    let draw = match crate::report::DRAW[draw as usize] {
        "combo" => Some("combo"),
        "nut_fd" | "fd" => Some("fd"),
        "oesd" => Some("oesd"),
        "gutshot" => Some("gutshot"),
        _ => None,
    };
    let nothing = matches!(made, "ace_high" | "king_high" | "no_made");
    let key = match draw {
        Some(d) if nothing => d,
        _ => made,
    };
    STORY
        .iter()
        .position(|k| *k == key)
        .unwrap_or(STORY.len() - 1) as u16
}

/// One kind of hand of the acting player at a decision: sums over its hands,
/// kept as sums so several boards pool by adding.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WhyGroup {
    /// Index into `STORY`.
    pub g: u8,
    /// Σ reach: how much of the range these hands are.
    pub reach: f32,
    /// Σ reach × how often the hand takes the explained action.
    pub betting: f32,
    /// Σ reach × part, per `PARTS`: the split whatever the hand does. (A
    /// report saved before `split` was a part has eight; the ninth is 0.)
    #[serde(deserialize_with = "padded_parts")]
    pub all: [f32; NP],
    /// Σ reach × frequency × part: the split of the hands that do bet.
    #[serde(deserialize_with = "padded_parts")]
    pub bet: [f32; NP],
    /// Per part of `bet`, the other player's kinds of hand it comes from:
    /// (`STORY` index, amount), with `SAME_HAND` for the hands level with
    /// the bettor's.
    pub who: Vec<Vec<(u8, f32)>>,
    /// Per part of `bet`, how it comes about (`ReasonsHand::how`). A report
    /// saved before this was kept has none.
    #[serde(default)]
    pub how: Vec<Vec<f32>>,
}

/// A parts array as saved, with 0 for the parts a shorter one does not have.
fn padded_parts<'de, D: serde::Deserializer<'de>>(d: D) -> Result<[f32; NP], D::Error> {
    let saved = Vec::<f32>::deserialize(d)?;
    let mut parts = [0f32; NP];
    for (part, x) in parts.iter_mut().zip(saved) {
        *part = x;
    }
    Ok(parts)
}

/// A decision's WHY by kind of hand (a report keeps one per flop).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WhySummary {
    /// The explained action and the one it is compared with, as indexes
    /// into the decision's actions.
    pub target: usize,
    pub base: usize,
    pub groups: Vec<WhyGroup>,
    pub pieces: usize,
    /// Read off a private copy in which a hardly played action is played
    /// (the view's `aside`): the numbers are solved ones all the same.
    #[serde(default)]
    pub aside: bool,
}

/// `view` by kind of hand. `own`: the acting player's `STORY` group per hand;
/// the view's `who` groups must be the other player's `STORY` groups.
pub fn why_summary(view: &ReasonsView, own: &[u16]) -> WhySummary {
    let ng = STORY.len();
    let mut reach = vec![0f64; ng];
    let mut betting = vec![0f64; ng];
    let mut all = vec![[0f64; NP]; ng];
    let mut bet = vec![[0f64; NP]; ng];
    // the other player's kinds and, last, the hands level with the bettor's
    let mut who = vec![vec![vec![0f64; ng + 1]; NP]; ng];
    let mut how = vec![[[0f64; HOW]; NP]; ng];
    for (i, h) in view.hands.iter().enumerate() {
        let (Some(parts), true) = (&h.parts, h.reach > 1e-9) else {
            continue;
        };
        let g = (own.get(i).copied().unwrap_or(0) as usize).min(ng - 1);
        let (r, f) = (h.reach as f64, h.freq as f64);
        reach[g] += r;
        betting[g] += r * f;
        for n in 0..NP {
            all[g][n] += r * parts[n] as f64;
            bet[g][n] += r * f * parts[n] as f64;
            for &(o, x) in &h.who[n] {
                let o = if o == SAME_HAND {
                    ng
                } else {
                    (o as usize).min(ng - 1)
                };
                who[g][n][o] += r * f * x as f64;
            }
            for (sum, &x) in how[g][n].iter_mut().zip(&h.how[n]) {
                *sum += r * f * x as f64;
            }
        }
    }
    let r4 = |x: f64| ((x * 1e4).round() / 1e4) as f32;
    let groups = (0..ng)
        .filter(|&g| reach[g] > 1e-9)
        .map(|g| WhyGroup {
            g: g as u8,
            reach: r4(reach[g]),
            betting: r4(betting[g]),
            all: all[g].map(r4),
            bet: bet[g].map(r4),
            who: who[g]
                .iter()
                .map(|row| {
                    row.iter()
                        .enumerate()
                        .map(|(o, &x)| (if o == ng { SAME_HAND as u8 } else { o as u8 }, r4(x)))
                        .filter(|&(_, x)| x.abs() >= 1e-3)
                        .collect()
                })
                .collect(),
            how: how[g]
                .iter()
                .zip(&bet[g])
                .map(|(row, x)| match x.abs() >= 1e-3 {
                    true => row.map(r4).to_vec(),
                    false => Vec::new(),
                })
                .collect(),
        })
        .collect();
    WhySummary {
        target: view.target,
        base: view.base,
        groups,
        pieces: view.pieces,
        aside: view.aside,
    }
}

impl Solver {
    /// Each hand of `player` as a `STORY` group, on the spot's own board.
    pub fn story_groups(&self, player: usize) -> Vec<u16> {
        let spot = &*self.spot;
        spot.hands[player]
            .iter()
            .map(|h| {
                let (made, draw) = crate::report::classify(&spot.board, h.c1, h.c2);
                story_group(made, draw)
            })
            .collect()
    }

    /// Set up the split for the decision at `path`: what `target` earns more
    /// than `base`. `base` defaults to the check (or the call when facing a
    /// bet); `target` to the bet or raise the range uses most. Any two
    /// actions will do as long as `target` is the louder one (fold, then
    /// check or call, then bets and raises by size): the parts are named by
    /// the opponent's reply to it.
    pub fn reasons_plan(
        &self,
        path: &[PathStep],
        base: Option<usize>,
        target: Option<usize>,
    ) -> Result<ReasonsPlan, String> {
        let spot = &*self.spot;
        let (canon, perm) = self.canonical_path_with_perm(path);
        let walk = self.walk_path(&canon)?;
        let node = &spot.tree.nodes[walk.node_idx as usize];
        if node.kind != KIND_ACTION {
            return Err("nobody acts here".to_string());
        }
        let perm_idx = spot
            .suit_perms
            .iter()
            .position(|pm| *pm == perm)
            .unwrap_or(0);
        let mut inv = [0u8; 4];
        for (s, &to) in perm.iter().enumerate() {
            inv[to as usize] = s as u8;
        }
        let inv_perm_idx = spot
            .suit_perms
            .iter()
            .position(|pm| *pm == inv)
            .unwrap_or(0);
        let p = node.player as usize;
        let o = 1 - p;
        let na = node.num_children as usize;
        let nh = spot.hands[p].len();
        let nh_o = spot.hands[o].len();
        let acts =
            &spot.tree.actions[node.actions_start as usize..node.actions_start as usize + na];
        let sigma_p = self.average_strategy(walk.node_idx, node);

        // fold, check or call, then bets and raises by size
        let loud = |a: &Action| match a {
            Action::Fold => -1.0,
            Action::Check | Action::Call(_) => 0.0,
            Action::Bet(x) | Action::Raise(x) => *x,
        };
        let base = match base {
            Some(b) if b < na => b,
            Some(_) => return Err("no such action to compare with".to_string()),
            None => acts
                .iter()
                .position(|a| matches!(a, Action::Check | Action::Call(_)))
                .ok_or("no check or call here to compare a bet with")?,
        };
        let target = match target {
            Some(t) if t < na => t,
            Some(_) => return Err("no such action to explain".to_string()),
            None => {
                let mass = |a: usize| -> f64 {
                    (0..nh)
                        .map(|i| walk.reach[p][i] as f64 * sigma_p[a * nh + i] as f64)
                        .sum()
                };
                (0..na)
                    .filter(|&a| acts[a].is_aggressive())
                    .max_by(|&a, &b| mass(a).total_cmp(&mass(b)).then(b.cmp(&a)))
                    .ok_or("no bet or raise at this decision")?
            }
        };
        if loud(&acts[target]) <= loud(&acts[base]) {
            return Err(
                "the action to explain must be the louder of the two: a call against a fold, \
                 a bet or a raise against a check or a call, a bigger bet against a smaller one"
                    .to_string(),
            );
        }
        let child = |a: usize| spot.tree.children[node.children_start as usize + a];
        let target_child = child(target);
        let tnode = &spot.tree.nodes[target_child as usize];
        // A call that ends the betting has no reply: one stand-in "reply"
        // that every opponent hand takes, so the split is by holding alone.
        let closes = tnode.kind != KIND_ACTION || tnode.player as usize != o;
        if closes && !matches!(acts[target], Action::Call(_)) {
            return Err("the other player has no reply to this action".to_string());
        }
        let (reply_kind, reply_children, sigma_o): (Vec<Reply>, Vec<u32>, Vec<f32>) = if closes {
            (vec![Reply::Call], vec![target_child], vec![1.0; nh_o])
        } else {
            let nr = tnode.num_children as usize;
            (
                spot.tree.actions[tnode.actions_start as usize..tnode.actions_start as usize + nr]
                    .iter()
                    .map(|a| match a {
                        Action::Fold => Reply::Fold,
                        Action::Check | Action::Call(_) => Reply::Call,
                        Action::Bet(_) | Action::Raise(_) => Reply::Raise,
                    })
                    .collect(),
                (0..nr)
                    .map(|k| spot.tree.children[tnode.children_start as usize + k])
                    .collect(),
                self.average_strategy(target_child, tnode),
            )
        };
        let mut board = spot.board.clone();
        board.extend(&walk.dealt.cards[..walk.dealt.len as usize]);
        let reach_o = walk.reach[o].clone();

        // The best reply after each action, where the range plays the action
        // often enough for the opponent's side of that line to be solved.
        let share = |a: usize| -> f32 {
            let (mut all, mut takes) = (0f64, 0f64);
            for i in 0..nh {
                let r = walk.reach[p][i] as f64;
                all += r;
                takes += r * sigma_p[a * nh + i] as f64;
            }
            if all > 0.0 {
                (takes / all) as f32
            } else {
                0.0
            }
        };
        let (base_share, target_share) = (share(base), share(target));
        // a fold has no line after it: nothing there can be unsolved
        let folds = acts[base] == Action::Fold;
        let (base_solved, target_solved) = (folds || base_share >= PLAYED, target_share >= PLAYED);
        let mut roots = Vec::new();
        if base_solved && !folds {
            roots.push(child(base));
        }
        if target_solved {
            roots.push(target_child);
        }

        // Pieces: each opponent combo with its suit-symmetric twins. Without
        // the shared-branch traversal there is nothing to keep symmetric.
        let perms = if self.use_isomorphism {
            spot.perms_fixing(&walk.dealt)
        } else {
            vec![0]
        };
        let mut seen = vec![false; nh_o];
        let mut orbits: Vec<Vec<u32>> = Vec::new();
        for j in 0..nh_o {
            if seen[j] || reach_o[j] <= 1e-9 {
                continue;
            }
            let mut members: Vec<u32> = Vec::with_capacity(perms.len());
            for &k in &perms {
                let m = spot.hand_perm[o][k][j] as usize;
                if !seen[m] {
                    seen[m] = true;
                    members.push(m as u32);
                }
            }
            orbits.push(members);
        }

        let (reach_p, sigma_p) = if perm_idx == 0 {
            (walk.reach[p].clone(), sigma_p)
        } else {
            let tbl_p = &spot.hand_perm[p][perm_idx];
            let reach_p = (0..nh).map(|i| walk.reach[p][tbl_p[i] as usize]).collect();
            let mut browsed_sigma = vec![0f32; na * nh];
            for a in 0..na {
                for i in 0..nh {
                    browsed_sigma[a * nh + i] = sigma_p[a * nh + tbl_p[i] as usize];
                }
            }
            (reach_p, browsed_sigma)
        };

        Ok(ReasonsPlan {
            player: p,
            base,
            target,
            iteration: self.iteration,
            river: node.street == 2,
            node_idx: walk.node_idx,
            base_child: child(base),
            target_child,
            base_folds: folds,
            perm: perm_idx,
            inv_perm: inv_perm_idx,
            reply_children,
            reply_kind,
            given_up: self.given_up(node, p),
            strong: [
                strengths(&spot.hands[p], &board),
                strengths(&spot.hands[o], &board),
            ],
            sigma_o,
            valid: self.valid_opp_sum(p, &reach_o),
            reach_o,
            reach_p,
            sigma_p,
            dealt: walk.dealt,
            base_share,
            target_share,
            base_solved,
            target_solved,
            closes,
            reply_roots: roots,
            policy: std::sync::OnceLock::new(),
            orbits,
            actions: self
                .action_views(walk.node_idx)
                .into_iter()
                .map(|a| a.label)
                .collect(),
            replies: if closes {
                Vec::new()
            } else {
                self.action_views(target_child)
                    .into_iter()
                    .map(|a| a.label)
                    .collect()
            },
        })
    }

    /// What player `p` ends with when it folds at `node`, on the scale of the
    /// terminals' payoffs.
    fn given_up(&self, node: &crate::tree::Node, p: usize) -> f64 {
        let spot = &*self.spot;
        let put = node.put[p];
        if spot.icm.is_none() {
            return -put;
        }
        // with prizes to win a loss is priced by what has been put in, and
        // some pot of the tree ends with the player losing just that
        spot.tree
            .nodes
            .iter()
            .enumerate()
            .find(|(_, n)| {
                (n.put[p] - put).abs() < 1e-9
                    && (n.kind == crate::tree::KIND_TERM_SHOWDOWN
                        || n.kind == crate::tree::KIND_TERM_FOLD && n.player as usize == p)
            })
            .map_or(-put, |(i, n)| {
                if n.kind == crate::tree::KIND_TERM_SHOWDOWN {
                    spot.showdown_payoffs(i as u32, n, p).1 as f64
                } else {
                    spot.fold_payoff(i as u32, n, p) as f64
                }
            })
    }

    /// Empty sums for `plan`, with room for the caller's `groups` labels (one
    /// per opponent hand, in the order of the opponent's hand list).
    pub fn reasons_acc(&self, plan: &ReasonsPlan, groups: &[u16]) -> Result<ReasonsAcc, String> {
        let nh = self.spot.hands[plan.player].len();
        let nh_o = self.spot.hands[1 - plan.player].len();
        if groups.len() != nh_o {
            return Err(format!(
                "one group per opponent hand is needed: got {}, the range has {nh_o}",
                groups.len()
            ));
        }
        let ng = groups.iter().copied().max().map_or(1, |g| g as usize + 1);
        if ng > SAME_HAND as usize {
            return Err(format!("too many opponent groups ({SAME_HAND} at most)"));
        }
        // one more than the caller's: the hands level with the hand
        let ng = ng + 1;
        Ok(ReasonsAcc {
            ng,
            parts: vec![0.0; nh * NP],
            who: vec![0.0; nh * NP * ng],
            how: vec![[0.0; HOW]; nh * NP],
            kinds: vec![0.0; nh * ng * KINDS],
            cfv_base: vec![0.0; nh],
            cfv_target: vec![0.0; nh],
        })
    }

    /// Map caller's opponent `groups` (in browsed-branch hand order) onto the
    /// canonical branch's hand order.
    fn permute_groups<'a>(
        &self,
        plan: &ReasonsPlan,
        groups: &'a [u16],
    ) -> std::borrow::Cow<'a, [u16]> {
        if plan.perm == 0 {
            return std::borrow::Cow::Borrowed(groups);
        }
        let inv_o = &self.spot.hand_perm[1 - plan.player][plan.inv_perm];
        std::borrow::Cow::Owned(inv_o.iter().map(|&j| groups[j as usize]).collect())
    }

    /// Work through the acting player's hands `range` (indexes below
    /// `plan.len()`), in parallel, and write their sums to `acc`.
    ///
    /// One hand at a time against every piece of the opponent's range at
    /// once (`traverse_reply_against`), not one piece at a time against
    /// every hand: the same sums, in a small part of the work.
    pub fn reasons_step(
        &self,
        plan: &ReasonsPlan,
        range: std::ops::Range<usize>,
        groups: &[u16],
        acc: &mut ReasonsAcc,
    ) {
        let ng = acc.ng;
        let canon_groups = self.permute_groups(plan, groups);
        // before the walks share it out
        self.reply_policy(plan);
        let all: Vec<u32> = range.clone().map(|i| i as u32).collect();
        // A walk is one thread's work: at least two per thread, so the
        // threads stay busy when some hands take longer than others.
        let walks = 2 * rayon::current_num_threads().max(1);
        let together = all.len().div_ceil(walks).clamp(TOGETHER / 4, TOGETHER);
        let rows: Vec<HandRow> = all
            .par_chunks(together)
            .flat_map_iter(|hands| {
                self.reasons_hands(
                    plan,
                    hands,
                    Labels {
                        groups: &canon_groups,
                        ng,
                    },
                    None,
                )
            })
            .collect();
        for (i, row) in range.zip(rows) {
            acc.cfv_base[i] = row.base;
            acc.cfv_target[i] = row.target;
            acc.parts[i * NP..(i + 1) * NP].copy_from_slice(&row.parts);
            acc.who[i * NP * ng..(i + 1) * NP * ng].copy_from_slice(&row.who);
            acc.how[i * NP..(i + 1) * NP].copy_from_slice(&row.how);
            acc.kinds[i * ng * KINDS..(i + 1) * ng * KINDS].copy_from_slice(&row.kinds);
        }
    }

    /// The acting player's best reply after each action whose line is
    /// solved, worked out against the opponent's whole range when first asked for.
    fn reply_policy<'a>(&self, plan: &'a ReasonsPlan) -> &'a ReplyPolicy {
        plan.policy.get_or_init(|| {
            let reaches: Vec<&[f32]> = plan.reply_roots.iter().map(|_| &plan.reach_o[..]).collect();
            self.best_reply_policy(&plan.reply_roots, plan.player, &reaches, plan.dealt)
        })
    }

    /// A few hands of the acting player in one walk: their sums over all pieces.
    /// `detail`: where the sums come from, holding by holding (`Against`),
    /// for a caller that walks ONE hand.
    fn reasons_hands(
        &self,
        plan: &ReasonsPlan,
        hands: &[u32],
        labels: Labels,
        mut detail: Option<&mut Vec<Against>>,
    ) -> Vec<HandRow> {
        let spot = &*self.spot;
        let p = plan.player;
        let nh_o = spot.hands[1 - p].len();
        let nr = plan.reply_children.len();
        let policy = self.reply_policy(plan);
        let base = self.traverse_ends_against(
            plan.base_child,
            p,
            hands,
            &plan.reach_o,
            plan.dealt,
            policy,
        );
        let mut rk = vec![0f32; nh_o];
        let replies: Vec<Vec<Ends>> = (0..nr)
            .map(|k| {
                let sigma = &plan.sigma_o[k * nh_o..(k + 1) * nh_o];
                for ((x, &r), &sig) in rk.iter_mut().zip(&plan.reach_o).zip(sigma) {
                    *x = r * sig;
                }
                let child = plan.reply_children[k];
                self.traverse_ends_against(child, p, hands, &rk, plan.dealt, policy)
            })
            .collect();
        hands
            .iter()
            .enumerate()
            .map(|(n, &i)| {
                let row = n * nh_o..(n + 1) * nh_o;
                let after: Vec<&[Ends]> = replies.iter().map(|v| &v[row.clone()]).collect();
                let detail = detail.as_deref_mut();
                self.reasons_hand(plan, i as usize, &base[row], &after, labels, detail)
            })
            .collect()
    }

    /// One hand's whole split in one go, with where it comes from holding by
    /// holding: the same numbers `reasons_step` and `reasons_finish` give
    /// the hand, from the same single walk, and beside them one `Against`
    /// per holding of the opponent's that can be out there with the hand.
    /// For a reader that wants to show WHICH hands call a bet, not only
    /// which kinds of hand.
    pub fn reasons_one(
        &self,
        plan: &ReasonsPlan,
        hand: usize,
        groups: &[u16],
    ) -> Result<(ReasonsHand, Vec<Against>), String> {
        let acc = self.reasons_acc(plan, groups)?;
        if hand >= plan.len() {
            return Err(format!("no hand {hand}: the range has {}", plan.len()));
        }
        let ng = acc.ng;
        let canon_hand = self.spot.hand_perm[plan.player][plan.perm][hand] as usize;
        let canon_groups = self.permute_groups(plan, groups);
        let mut against = Vec::new();
        let labels = Labels {
            groups: &canon_groups,
            ng,
        };
        let rows = self.reasons_hands(plan, &[canon_hand as u32], labels, Some(&mut against));
        if plan.perm != 0 {
            let inv_o = &self.spot.hand_perm[1 - plan.player][plan.inv_perm];
            for a in &mut against {
                a.hand = inv_o[a.hand as usize] as u32;
                a.piece = inv_o[a.piece as usize] as u32;
            }
        }
        let row = &rows[0];
        Ok((self.hand_view(plan, hand, canon_hand, row, ng), against))
    }

    /// One hand's sums over the pieces, from what it earns against each
    /// opponent hand after the base action and after each reply, by how the
    /// pot ends.
    fn reasons_hand(
        &self,
        plan: &ReasonsPlan,
        i: usize,
        base: &[Ends],
        after: &[&[Ends]],
        labels: Labels,
        mut detail: Option<&mut Vec<Against>>,
    ) -> HandRow {
        let Labels { groups, ng } = labels;
        let mut row = HandRow {
            base: 0.0,
            target: 0.0,
            parts: [0.0; NP],
            who: vec![0.0; NP * ng],
            how: [[0.0; HOW]; NP],
            kinds: vec![0.0; ng * KINDS],
        };
        let all = plan.valid[i];
        if plan.strong[0][i] == 0 || all <= 1e-9 {
            return row;
        }
        let spot = &*self.spot;
        let p = plan.player;
        let nh_o = spot.hands[1 - p].len();
        let nr = after.len();
        let mask = spot.hands[p][i].mask;
        // run-outs won and tied, only for a caller that wants the holdings
        let meets = detail
            .is_some()
            .then(|| crate::best_response::showdowns_against(spot, p, i, plan.dealt));
        // The units: what each kind of the opponent's hands, on each side of
        // this one, brings by each reply (level hands have a kind of their
        // own, the last). Every unit goes to one part whole.
        let unit = |k: usize, side: Side, group: usize| {
            (k * 2 + usize::from(side == Side::Behind)) * ng + group
        };
        let mut units = vec![[0f64; ENDS]; nr * 2 * ng];
        // per unit how often it meets the hand, and how often the hand then
        // folds later (or would have, had the other player not folded)
        let mut meet = vec![[0f64; 2]; nr * 2 * ng];
        // the holdings' places in `detail`, with their piece's unit and gains
        let mut held: Vec<(usize, usize, Side, Vec<f64>)> = Vec::new();
        for members in &plan.orbits {
            // twins stand to the hand's twins as they do to it, so any one
            // holding that can be out there says who is ahead of all of them
            let Some(&live) = members
                .iter()
                .find(|&&j| spot.hands[1 - p][j as usize].mask & mask == 0)
            else {
                continue;
            };
            let side = match plan.strong[0][i].cmp(&plan.strong[1][live as usize]) {
                std::cmp::Ordering::Greater => Side::Ahead,
                std::cmp::Ordering::Less => Side::Behind,
                std::cmp::Ordering::Equal => Side::Level,
            };
            let j0 = members[0] as usize;
            // a level piece is no better or weaker hand of its kind
            let group = match side {
                Side::Level => ng - 1,
                _ => groups[j0] as usize,
            };
            // folding to a 7-2 costs the seven-deuce prize as well
            let given_up = plan.given_up
                + (spot.prize.as_ref()).map_or(0.0, |z| z.pair(p, i, live as usize, 1 - p));
            // summed over the twins, and counted from folding here and now
            let ends = |v: &[Ends]| -> Ends {
                let mut out = [[0f64; 2]; ENDS];
                for &j in members {
                    for (o, e) in out.iter_mut().zip(&v[j as usize]) {
                        o[0] += e[0];
                        o[1] += e[1] - given_up * e[0];
                    }
                }
                out
            };
            let often = |e: &Ends| -> f64 { e.iter().map(|x| x[0]).sum() };
            let base = ends(base);
            row.base += worth(&base) + given_up * often(&base);
            let first = detail.as_ref().map(|d| d.len());
            let mut afters = Vec::new();
            let mut gains = Vec::with_capacity(nr);
            for (k, after) in after.iter().enumerate() {
                let end = ends(after);
                row.target += worth(&end) + given_up * often(&end);
                let sigma = plan.sigma_o[k * nh_o + j0] as f64;
                let u = &mut units[unit(k, side, group)];
                // A fold is one ending, the pot won here and now, so its gain
                // is told by the endings it saves the hand from (each counted
                // from winning that pot): folding later, losing later.
                let won = match plan.reply_kind[k] {
                    Reply::Fold if often(&base) > 0.0 => Some(worth(&end) / often(&base)),
                    _ => None,
                };
                let m = &mut meet[unit(k, side, group)];
                m[0] += often(&end);
                m[1] += match won {
                    Some(_) => sigma * base[END_FOLDS][0],
                    None => end[END_FOLDS][0],
                };
                let mut g = 0.0;
                for ((u, a), b) in u.iter_mut().zip(&end).zip(&base) {
                    let x = match won {
                        Some(pot) => pot * b[0] - sigma * b[1],
                        None => a[1] - sigma * b[1],
                    };
                    *u += x;
                    g += x;
                }
                gains.push(g);
                if first.is_some() {
                    afters.push(end.map(|x| x.map(|x| x / all)));
                }
            }
            // the piece's holdings one by one, for a caller that asked
            if let (Some(detail), Some(first), Some(meets)) = (detail.as_deref_mut(), first, &meets)
            {
                let (mut win, mut tie, mut valid) = (0f64, 0f64, 0f64);
                for &j in members {
                    let (r, m) = (plan.reach_o[j as usize] as f64, meets[j as usize]);
                    win += r * m[0] as f64;
                    tie += r * m[1] as f64;
                    valid += r * m[2] as f64;
                }
                let (wins, ties) = if valid > 0.0 {
                    ((win / valid) as f32, (tie / valid) as f32)
                } else {
                    (0.0, 0.0)
                };
                for &j in members {
                    if meets[j as usize][2] > 0 {
                        detail.push(Against {
                            hand: j,
                            share: (plan.reach_o[j as usize] as f64 / all) as f32,
                            ahead: side == Side::Ahead,
                            level: side == Side::Level,
                            replies: Vec::new(),
                            piece: members[0],
                            wins,
                            ties,
                            base: base.map(|x| x.map(|x| x / all)),
                            after: afters.clone(),
                        });
                    }
                }
                held.push((first, detail.len(), side, gains));
            }
        }
        let part = |k: usize, side: Side, u: &[f64; ENDS]| {
            part_of(plan.reply_kind[k], side, u, plan.closes)
        };
        for k in 0..nr {
            for group in 0..ng {
                for side in [Side::Ahead, Side::Behind] {
                    let by = &units[unit(k, side, group)];
                    let m = &meet[unit(k, side, group)];
                    let reply = match plan.reply_kind[k] {
                        _ if plan.closes => 1,
                        Reply::Fold => 0,
                        Reply::Call => 1,
                        Reply::Raise => 2,
                    };
                    row.kinds[group * KINDS + usize::from(side == Side::Behind) * 3 + reply] +=
                        m[0];
                    let g: f64 = by.iter().sum();
                    if g == 0.0 {
                        continue;
                    }
                    let side = if group == ng - 1 { Side::Level } else { side };
                    let part = part(k, side, by);
                    row.parts[part] += g;
                    row.who[part * ng + group] += g;
                    for (h, x) in row.how[part].iter_mut().zip(by) {
                        *h += x;
                    }
                    if plan.reply_kind[k] == Reply::Raise {
                        row.how[part][HOW_RAISES] += g;
                    }
                    row.how[part][HOW_OFTEN] += m[0];
                    row.how[part][HOW_GIVES_UP] += m[1];
                }
            }
        }
        let Some(detail) = detail else {
            return row;
        };
        for (first, end, side, gains) in held {
            // The piece's amount goes to its holdings by how much of the
            // range each is. A piece is the unit of the walk: with shared
            // card branches only the twins' sum is the hand's value against
            // them, not each twin's number.
            let shares: f64 = detail[first..end].iter().map(|a| a.share as f64).sum();
            if first == end || shares <= 0.0 {
                continue;
            }
            let group = match side {
                Side::Level => ng - 1,
                _ => groups[detail[first].piece as usize] as usize,
            };
            for (k, g) in gains.into_iter().enumerate() {
                if g == 0.0 {
                    continue;
                }
                let part = part(k, side, &units[unit(k, side, group)]);
                for a in &mut detail[first..end] {
                    a.replies.push(AgainstReply {
                        reply: k as u8,
                        part: part as u8,
                        amount: (g / all * a.share as f64 / shares) as f32,
                        often: plan.sigma_o[k * nh_o + a.piece as usize],
                        raise: plan.reply_kind[k] == Reply::Raise,
                    });
                }
            }
        }
        row
    }

    /// One hand's finished sums as the view shows them, in EV units.
    fn hand_view(
        &self,
        plan: &ReasonsPlan,
        browsed: usize,
        canon: usize,
        row: &HandRow,
        ng: usize,
    ) -> ReasonsHand {
        let spot = &*self.spot;
        let p = plan.player;
        let nh = spot.hands[p].len();
        let h = &spot.hands[p][browsed];
        let v = plan.valid[canon];
        let live = v > 1e-9 && plan.strong[0][canon] > 0;
        let mut parts = [0f32; NP];
        let mut who: Vec<Vec<(u16, f32)>> = vec![Vec::new(); NP];
        let mut how: Vec<Vec<f32>> = vec![Vec::new(); NP];
        let mut kinds = Vec::new();
        // words are picked by these: five decimals do, and keep the reply small
        let short = |x: f64| ((x * 1e5).round() / 1e5) as f32;
        if live {
            for (at, does) in row.kinds.as_chunks::<3>().0.iter().enumerate() {
                if does.iter().sum::<f64>() / v < 5e-4 {
                    continue;
                }
                let (g, side) = match at / 2 {
                    g if g + 1 == ng => (SAME_HAND, 0),
                    g => (g as u16, if at % 2 == 0 { 1 } else { -1 }),
                };
                kinds.push((g, side, [0, 1, 2].map(|k| short(does[k] / v))));
            }
            for part in 0..NP {
                parts[part] = (row.parts[part] / v) as f32;
                if parts[part].abs() >= 5e-4 {
                    how[part] = row.how[part].iter().map(|x| short(x / v)).collect();
                }
                who[part] = row.who[part * ng..(part + 1) * ng]
                    .iter()
                    .enumerate()
                    .map(|(g, &x)| {
                        let g = if g + 1 == ng { SAME_HAND } else { g as u16 };
                        (g, (x / v) as f32)
                    })
                    .filter(|&(_, x)| x.abs() >= 5e-4)
                    .collect();
            }
        }
        ReasonsHand {
            combo: combo_to_string(h.c1, h.c2),
            c1: h.c1,
            c2: h.c2,
            reach: plan.reach_p[browsed],
            freq: plan.sigma_p[plan.target * nh + browsed],
            base_freq: plan.sigma_p[plan.base * nh + browsed],
            gain: live.then(|| ((row.target - row.base) / v) as f32),
            parts: live.then_some(parts),
            who,
            how,
            kinds,
        }
    }

    /// Per-hand results from the finished sums, in EV units: the gain is the
    /// EV of the explained action minus the EV of the base action, each with
    /// the play after it described in the module notes.
    pub fn reasons_finish(&self, plan: &ReasonsPlan, acc: &ReasonsAcc) -> ReasonsView {
        let spot = &*self.spot;
        let p = plan.player;
        let nh = spot.hands[p].len();
        let tbl_p = &spot.hand_perm[p][plan.perm];
        let hands = (0..nh)
            .map(|browsed| {
                let i = tbl_p[browsed] as usize;
                let mut parts = [0f64; NP];
                parts.copy_from_slice(&acc.parts[i * NP..(i + 1) * NP]);
                let mut how = [[0f64; HOW]; NP];
                how.copy_from_slice(&acc.how[i * NP..(i + 1) * NP]);
                let row = HandRow {
                    base: acc.cfv_base[i],
                    target: acc.cfv_target[i],
                    parts,
                    who: acc.who[i * NP * acc.ng..(i + 1) * NP * acc.ng].to_vec(),
                    how,
                    kinds: acc.kinds[i * acc.ng * KINDS..(i + 1) * acc.ng * KINDS].to_vec(),
                };
                self.hand_view(plan, browsed, i, &row, acc.ng)
            })
            .collect();
        ReasonsView {
            player: p as u8,
            base: plan.base,
            target: plan.target,
            actions: plan.actions.clone(),
            replies: plan.replies.clone(),
            parts: PARTS.to_vec(),
            hands,
            river: plan.river,
            pieces: plan.pieces(),
            iteration: plan.iteration,
            base_share: plan.base_share,
            target_share: plan.target_share,
            base_solved: plan.base_solved,
            target_solved: plan.target_solved,
            closes: plan.closes,
            aside: false,
        }
    }

    /// The first step on the way to `path`'s decision that the acting range
    /// takes less than `PLAYED` of the time, if there is one: the decision
    /// then sits in a line nobody was trained on, and nothing read there
    /// (strategies, EVs, reasons) is solved play.
    pub fn rare_step(&self, path: &[PathStep]) -> Result<Option<RareStep>, String> {
        let spot = &*self.spot;
        let canon = self.canonical_path(path);
        for (at, step) in canon.iter().enumerate() {
            let PathStep::Action { index } = step else {
                continue;
            };
            let walk = self.walk_path(&canon[..at])?;
            let node = &spot.tree.nodes[walk.node_idx as usize];
            if node.kind != KIND_ACTION || *index >= node.num_children as usize {
                return Err("path step does not match node type".to_string());
            }
            let p = node.player as usize;
            let nh = spot.hands[p].len();
            let sigma = self.average_strategy(walk.node_idx, node);
            let (mut all, mut takes) = (0f64, 0f64);
            for i in 0..nh {
                let r = walk.reach[p][i] as f64;
                all += r;
                takes += r * sigma[index * nh + i] as f64;
            }
            let share = if all > 0.0 { (takes / all) as f32 } else { 0.0 };
            if share < PLAYED {
                return Ok(Some(RareStep {
                    player: p as u8,
                    street: node.street,
                    action: self.action_views(walk.node_idx)[*index].label.clone(),
                    share,
                }));
            }
        }
        Ok(None)
    }

    /// Make every hand take each of `actions` `try_share` of the time at the
    /// decision at `path` and play the rest as it does now, scaled down; and
    /// hold the play on the way there as it is solved, so both players still
    /// arrive with the ranges they have now. The average play gathered
    /// after those actions so far is forgotten (`forget_below`). Meant for a
    /// private copy (`fork`) that is then solved on so both players learn
    /// the lines after those actions.
    pub fn play_sometimes(&mut self, path: &[PathStep], actions: &[usize]) -> Result<(), String> {
        // the branch the solver visits, as lock_node does
        let canon = self.canonical_path(path);
        let walk = self.walk_path(&canon)?;
        let node = &self.spot.tree.nodes[walk.node_idx as usize];
        if node.kind != KIND_ACTION {
            return Err("nobody acts here".to_string());
        }
        let na = node.num_children as usize;
        let nh = self.spot.hands[node.player as usize].len();
        if actions.is_empty() || actions.iter().any(|&a| a >= na) {
            return Err("no such action here".to_string());
        }
        let first = node.children_start as usize;
        let lines: Vec<u32> = actions
            .iter()
            .map(|&a| self.spot.tree.children[first + a])
            .collect();
        let share = try_share(actions.len());
        let keep = 1.0 - share * actions.len() as f32;
        let mut sigma = self.average_strategy(walk.node_idx, node);
        for a in 0..na {
            let add = if actions.contains(&a) { share } else { 0.0 };
            for x in &mut sigma[a * nh..(a + 1) * nh] {
                *x = keep * *x + add;
            }
        }
        // every decision on the way, unless a lock holds it already
        for (at, step) in canon.iter().enumerate() {
            if !matches!(step, PathStep::Action { .. }) {
                continue;
            }
            let idx = self.walk_path(&canon[..at])?.node_idx;
            if !self.locks.contains_key(&idx) {
                let held = self.average_strategy(idx, &self.spot.tree.nodes[idx as usize]);
                self.put_lock(idx, held, "WHY: as solved".to_string());
            }
        }
        // The averages gathered after those actions answer a line that was
        // hardly played: left in, they weigh on the new average for hundreds
        // of rounds (measured: the gains settle about half again as fast
        // without them). The regrets stay: starting those anew was slower.
        self.put_lock(walk.node_idx, sigma, "WHY: line played".to_string());
        for child in lines {
            self.forget_below(child, false);
        }
        // and what the rest of the tree gathered is the answer to a range
        // that hardly took them
        self.restart_after_locks(self.iteration);
        self.mark_sym_dirty();
        Ok(())
    }

    /// The whole split in one call. `groups` labels each opponent hand (any
    /// small numbers the caller likes, e.g. made-hand tiers); the result says
    /// which groups each part of each hand's gain comes from.
    pub fn bet_reasons(
        &self,
        path: &[PathStep],
        base: Option<usize>,
        target: Option<usize>,
        groups: &[u16],
    ) -> Result<ReasonsView, String> {
        let plan = self.reasons_plan(path, base, target)?;
        let mut acc = self.reasons_acc(&plan, groups)?;
        self.reasons_step(&plan, 0..plan.len(), groups, &mut acc);
        Ok(self.reasons_finish(&plan, &acc))
    }

    /// Tree node of a plan's decision (for callers that key a cache on it).
    pub fn reasons_node(&self, plan: &ReasonsPlan) -> u32 {
        plan.node_idx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [wins, takes, splits, folds, loses]
    fn part(reply: Reply, side: Side, by: [f64; ENDS], closes: bool) -> &'static str {
        PARTS[part_of(reply, side, &by, closes)]
    }

    #[test]
    fn a_gain_from_a_better_hand_that_stays_in_is_named_by_how_it_comes_about() {
        use {Reply::*, Side::*};
        for reply in [Call, Raise] {
            // it gets there, and wins a bigger pot
            assert_eq!(
                part(reply, Behind, [0.6, 0.1, 0.0, -0.1, -0.2], false),
                "draw"
            );
            // the better hand calls now and folds to a later bet
            assert_eq!(
                part(reply, Behind, [0.1, 0.6, 0.0, -0.1, -0.2], false),
                "later"
            );
            // it only loses less than after the check
            assert_eq!(
                part(reply, Behind, [0.0, -0.1, 0.0, 0.1, 0.3], false),
                "block"
            );
            // ahead, a gain is value however it comes
            assert_eq!(
                part(reply, Ahead, [0.0, 0.0, 0.0, 0.1, 0.3], false),
                "value"
            );
        }
        // quads can never be outdrawn: with nothing won, no words of a draw
        for by in [[0.0, 0.2, 0.0, 0.0, -0.1], [0.0, 0.0, 0.0, 0.3, 0.2]] {
            assert_ne!(part(Call, Behind, by, false), "draw");
        }
    }

    #[test]
    fn who_folds_and_what_costs_go_by_who_is_ahead_now() {
        use {Reply::*, Side::*};
        let (gain, cost) = ([0.0, 1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, -1.0, 0.0]);
        assert_eq!(part(Fold, Ahead, gain, false), "denial");
        assert_eq!(part(Fold, Behind, gain, false), "bluff");
        assert_eq!(part(Fold, Level, gain, false), "split");
        for side in [Ahead, Behind, Level] {
            assert_eq!(part(Fold, side, cost, false), "lost");
            assert_eq!(part(Raise, side, cost, false), "raised");
        }
        assert_eq!(part(Call, Ahead, cost, false), "bloat");
        assert_eq!(part(Call, Level, cost, false), "bloat");
        assert_eq!(part(Call, Behind, cost, false), "pays");
        // a call against a fold
        assert_eq!(part(Call, Ahead, gain, true), "value");
        assert_eq!(part(Call, Ahead, cost, true), "bloat");
        assert_eq!(part(Call, Behind, gain, true), "later");
        assert_eq!(part(Call, Level, [0.0, 0.1, 0.4, 0.0, -0.1], true), "split");
        assert_eq!(part(Call, Level, cost, true), "pays");
    }
}
