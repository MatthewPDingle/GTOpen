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
//! other way round, the PLAYER'S hands together against every opponent hand
//! at once. A hand that plays a fixed best reply takes one action at each of
//! its decisions, so it is only carried down that one line, and the
//! opponent's strategy at a node is read once for all the hands carried
//! there. On a wide single-raised flop that is about a sixtieth of the work
//! (4 threads: 184 s the plain way, 3 s this way, every number the same to
//! four decimals of a big blind). `tests/reasons.rs` holds the plain way and
//! checks the two agree.
//!
//! `traverse_ends_against` is that walk written plainly. `reasons_walk` does
//! the same in two passes, in a third to a half of the time: one pass reads a
//! small part of the tree and writes down the ends of the pots, with the
//! opponent's reach at each (`Script`); then every hand, each on one thread,
//! adds up the ends it comes to in plain loops over the opponent's hands,
//! which the processor does several at a time. Every number is added up from
//! the same terms in the same order, so it is the same to the last bit:
//! `tests/reasons_perf.rs` checks that. Keep it so: a gain that is nothing but
//! rounding goes to a part by its sign, and another order would move it.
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

use std::{
    collections::VecDeque,
    ops::Range,
    sync::{Mutex, OnceLock},
};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    best_response::{Ends, ENDS, END_FOLDS, END_LOSES, END_SPLITS, END_TAKES, END_WINS},
    cards::{combo_to_string, permute_card, Card},
    cfr::Solver,
    evaluator::evaluate7,
    game::{Dealt, HandInfo, Spot},
    query::PathStep,
    store::Store,
    tree::{Action, Node, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, SENTINEL},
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

impl HandRow {
    fn empty(ng: usize) -> HandRow {
        HandRow {
            base: 0.0,
            target: 0.0,
            parts: [0.0; NP],
            who: vec![0.0; NP * ng],
            how: [[0.0; HOW]; NP],
            kinds: vec![0.0; ng * KINDS],
        }
    }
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
    /// That best reply and what else the walks read, worked out by the first
    /// `reasons_step` (it costs two walks of the tree, and a plan made only to
    /// see which actions are compared, or to look an answer up, never needs it).
    ready: OnceLock<Ready>,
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
        self.ready = OnceLock::new();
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

    /// How long a row of the opponent's hands is, filled up (`ABREAST`).
    fn width(&self) -> usize {
        self.reach_o.len().next_multiple_of(ABREAST)
    }

    /// How many numbers a hand's sums are: per line, `2 * ENDS` rows.
    fn sums(&self) -> usize {
        (1 + self.reply_children.len()) * 2 * ENDS * self.width()
    }

    /// Whether hand `i` (as the solved branch names it) can be held here
    /// against anything the opponent has. Without that there is no split.
    fn meets_any(&self, i: usize) -> bool {
        self.strong[0][i] > 0 && self.valid[i] > 1e-9
    }

    /// A good number of hands to give `reasons_step` at a time when other
    /// work waits for the solver in between: a step reads the tree once, however
    /// many hands it has (measured on a wide flop: twice as many a step saved
    /// 1 to 4 %).
    pub fn turn(&self) -> usize {
        64 * rayon::current_num_threads().max(1)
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
            given_up: self.given_up(walk.node_idx, p),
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
            ready: OnceLock::new(),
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

    /// Empty sums for `plan`, with room for the caller's `groups` labels (one
    /// per opponent hand, in the order of the opponent's hand list).
    pub fn reasons_acc(&self, plan: &ReasonsPlan, groups: &[u16]) -> Result<ReasonsAcc, String> {
        let nh = self.spot.hands[plan.player].len();
        let ng = self.count_groups(plan, groups)?;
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

    /// How many kinds of hand the caller's `groups` tell apart, and one more:
    /// the hands level with the hand.
    fn count_groups(&self, plan: &ReasonsPlan, groups: &[u16]) -> Result<usize, String> {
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
        Ok(ng + 1)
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
    /// All of them against every piece of the opponent's range at once
    /// (`reasons_walk`), not one piece at a time against every hand: the same
    /// sums, in a small part of the work.
    pub fn reasons_step(
        &self,
        plan: &ReasonsPlan,
        range: std::ops::Range<usize>,
        groups: &[u16],
        acc: &mut ReasonsAcc,
    ) {
        let ng = acc.ng;
        let canon_groups = self.permute_groups(plan, groups);
        let labels = Labels {
            groups: &canon_groups,
            ng,
        };
        let live: Vec<u32> = range
            .filter(|&i| plan.meets_any(i))
            .map(|i| i as u32)
            .collect();
        let together = (SUMS / plan.sums()).max(1);
        let rows = live.chunks(together).flat_map(|hands| {
            self.reasons_walk(plan, hands, |i, ends| {
                self.reasons_hand(plan, i, ends, labels, None)
            })
        });
        for (i, row) in live.iter().map(|&i| i as usize).zip(rows) {
            acc.cfv_base[i] = row.base;
            acc.cfv_target[i] = row.target;
            acc.parts[i * NP..(i + 1) * NP].copy_from_slice(&row.parts);
            acc.who[i * NP * ng..(i + 1) * NP * ng].copy_from_slice(&row.who);
            acc.how[i * NP..(i + 1) * NP].copy_from_slice(&row.how);
            acc.kinds[i * ng * KINDS..(i + 1) * ng * KINDS].copy_from_slice(&row.kinds);
        }
    }

    /// Walk `hands` of the acting player down the lines after both actions, and
    /// `done` with each: the hand, and its sums, per line `2 * ENDS` rows of the
    /// opponent's hands (`Ends`: per ending how often, then what it adds).
    ///
    /// Reading the tree (the opponent's strategy, the reach it leaves) costs the
    /// same for one hand as for all, so it is done once, for all of them, and
    /// written down (`Script`); then every hand adds up the ends it comes to.
    /// Each number is added up from the same terms in the same order as by
    /// `traverse_ends_against`: it is the same to the last bit.
    fn reasons_walk<R: Send>(
        &self,
        plan: &ReasonsPlan,
        hands: &[u32],
        done: impl Fn(usize, &[f64]) -> R + Sync,
    ) -> Vec<R> {
        let ready = plan.ready.get_or_init(|| Ready::new(self, plan));
        let mut reader = Reader::new(self, plan, ready, hands);
        let add = |scripts: &[Script], n: usize, sums: &mut Vec<f64>| {
            if sums.is_empty() {
                *sums = vec![0.0; plan.sums()];
            }
            for script in scripts {
                script.add(self, plan.player, ready, n, sums);
            }
        };
        let mut sums: Vec<Vec<f64>> = vec![Vec::new(); hands.len()];
        let mut now = reader.read().unwrap_or_default();
        // while the hands add up one window, the next is read
        let mut next = reader.read();
        while let Some(scripts) = next {
            let sums = sums.par_iter_mut().enumerate();
            let add = || sums.for_each(|(n, sums)| add(&now, n, sums));
            next = rayon::join(add, || reader.read()).1;
            reader.spare.extend(now.into_iter().map(Script::emptied));
            now = scripts;
        }
        // what is left for each hand: the last window, and `done`
        let numbers = plan.sums() + now.iter().map(|s| s.reach.len()).sum::<usize>();
        let left = sums.into_iter().enumerate().collect();
        each(left, LITTLE / numbers, |(n, mut sums)| {
            add(&now, n, &mut sums);
            done(hands[n] as usize, &sums)
        })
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
        let ng = self.count_groups(plan, groups)?;
        if hand >= plan.len() {
            return Err(format!("no hand {hand}: the range has {}", plan.len()));
        }
        let canon_hand = self.spot.hand_perm[plan.player][plan.perm][hand] as usize;
        let canon_groups = self.permute_groups(plan, groups);
        let labels = Labels {
            groups: &canon_groups,
            ng,
        };
        let (row, mut against) = if plan.meets_any(canon_hand) {
            let one = self.reasons_walk(plan, &[canon_hand as u32], |i, ends| {
                let mut against = Vec::new();
                let row = self.reasons_hand(plan, i, ends, labels, Some(&mut against));
                (row, against)
            });
            one.into_iter().next().expect("the hand was walked")
        } else {
            (HandRow::empty(ng), Vec::new())
        };
        if plan.perm != 0 {
            let inv_o = &self.spot.hand_perm[1 - plan.player][plan.inv_perm];
            for a in &mut against {
                a.hand = inv_o[a.hand as usize] as u32;
                a.piece = inv_o[a.piece as usize] as u32;
            }
        }
        Ok((self.hand_view(plan, hand, canon_hand, &row, ng), against))
    }

    /// One hand's sums over the pieces, from what it earns against each
    /// opponent hand after the base action and after each reply, by how the
    /// pot ends.
    fn reasons_hand(
        &self,
        plan: &ReasonsPlan,
        i: usize,
        ends: &[f64],
        labels: Labels,
        mut detail: Option<&mut Vec<Against>>,
    ) -> HandRow {
        let Labels { groups, ng } = labels;
        let mut row = HandRow::empty(ng);
        let all = plan.valid[i];
        let spot = &*self.spot;
        let p = plan.player;
        let nh_o = spot.hands[1 - p].len();
        let width = plan.width();
        let (base, after) = ends.split_at(2 * ENDS * width);
        let after = after.chunks_exact(2 * ENDS * width);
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
            let ends = |v: &[f64]| -> Ends {
                let mut out = [[0f64; 2]; ENDS];
                for &j in members {
                    for (o, e) in out.iter_mut().zip(v.chunks_exact(2 * width)) {
                        let (often, worth) = (e[j as usize], e[width + j as usize]);
                        o[0] += often;
                        o[1] += worth - given_up * often;
                    }
                }
                out
            };
            let often = |e: &Ends| -> f64 { e.iter().map(|x| x[0]).sum() };
            let base = ends(base);
            row.base += worth(&base) + given_up * often(&base);
            let first = detail.as_ref().map(|d| d.len());
            let (mut gains, mut afters) = (Vec::new(), Vec::new());
            for (k, after) in after.clone().enumerate() {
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
                if first.is_some() {
                    gains.push(g);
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
            .into_par_iter()
            // for fewer hands it takes longer to wake another thread
            .with_min_len(64)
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
        self.step_under(path, PLAYED, true)
    }

    /// The first step on the way to `path`'s decision that the acting range
    /// takes less than `limit` of the time. Without `locked` a step the user
    /// locked does not count.
    pub fn step_under(
        &self,
        path: &[PathStep],
        limit: f32,
        locked: bool,
    ) -> Result<Option<RareStep>, String> {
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
            // (a lock sits on the branch of its suit group that is walked here)
            if share < limit && (locked || !self.locks.contains_key(&walk.node_idx)) {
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

/// Rows of the opponent's hands are filled up to a multiple of this with hands
/// of no reach, so the loops over them have no odd ones left over: the
/// processor takes 4 to 16 hands in one go.
const ABREAST: usize = 16;

/// Most numbers in the sums of the hands that go down the tree together
/// (128 MB). Only very wide ranges have more and go in turns.
const SUMS: usize = 16 << 20;

/// About how many numbers a thread goes through while another one wakes up.
const LITTLE: usize = 8_000;

/// `f` of every item, by all the threads, `few` items at least to each. Where
/// that leaves nothing to share out, the thread that asks wakes no other.
fn each<T: Send, R: Send>(items: Vec<T>, few: usize, f: impl Fn(T) -> R + Sync) -> Vec<R> {
    let items = items.into_par_iter().with_min_len(few);
    items.map(&f).collect()
}

/// `row` with zeros up to `width`.
fn filled<T: Copy + Default>(row: &[T], width: usize) -> Vec<T> {
    let mut out = row.to_vec();
    out.resize(width, T::default());
    out
}

/// Nothing of the opponent's range is left: every value is then 0.
fn nobody(reach: &[f32]) -> bool {
    reach.iter().all(|&r| r <= 0.0)
}

/// `card` is out: 0 for the hands that hold it.
fn without(row: &mut [f32], hands: &[HandInfo], card: Card) {
    for (x, h) in row.iter_mut().zip(hands) {
        if h.mask & (1 << card) != 0 {
            *x = 0.0;
        }
    }
}

/// What all the walks of a plan read, worked out once.
struct Ready {
    /// `ReasonsPlan::width`.
    width: usize,
    /// The acting player's best reply where the lines are solved: the action
    /// each of its hands takes, per decision (`None`: average play).
    replies: Picks,
    /// Per hand of the acting player, which of the opponent's hands can be out
    /// there with it (all bits set, or none), filled in when first asked for.
    beside: Vec<OnceLock<Box<[u32]>>>,
    /// What the seven-deuce prize brings the acting player per hand of the
    /// opponent's that wins the pot. Empty without a prize.
    prize: Vec<f64>,
    /// Who beats whom on each complete board, filled in as the walks get there.
    boards: Vec<OnceLock<Box<Showdown>>>,
}

/// The action every hand takes, by tree node.
#[derive(Default)]
struct Picks {
    /// The first node that has any, and from there on the place in `picks` of
    /// every node's (`u32::MAX`: it has none).
    first: u32,
    at: Vec<u32>,
    picks: Vec<Box<[u8]>>,
}

impl Picks {
    fn new(found: Vec<(u32, Box<[u8]>)>) -> Picks {
        let nodes = || found.iter().map(|f| f.0);
        let (Some(first), Some(last)) = (nodes().min(), nodes().max()) else {
            return Picks::default();
        };
        let mut at = vec![u32::MAX; (last - first) as usize + 1];
        for (k, node) in nodes().enumerate() {
            at[(node - first) as usize] = k as u32;
        }
        Picks {
            first,
            at,
            picks: found.into_iter().map(|f| f.1).collect(),
        }
    }

    fn at(&self, node: u32) -> Option<&[u8]> {
        let at = *self.at.get(node.checked_sub(self.first)? as usize)?;
        self.picks.get(at as usize).map(|p| &p[..])
    }
}

/// Who beats whom on a complete board.
struct Showdown {
    /// How strong the opponent's hands are (0: the hand holds a board card).
    theirs: Vec<i32>,
    /// Per hand of the acting player how strong it is, and from where to where
    /// in `by_strength` the hands exactly as strong are. (0: the hand holds a
    /// board card.)
    mine: Vec<(i32, u16, u16)>,
    /// The opponent's hands, from the weakest to the strongest.
    by_strength: Vec<u16>,
}

impl Showdown {
    /// `key`: the board (`RiverTable::key`).
    fn new(spot: &Spot, p: usize, key: usize, width: usize) -> Showdown {
        let eval = spot.river.entries[key].as_deref();
        let sorted = &eval.expect("river eval missing").sorted;
        let sorted_o = &sorted[1 - p];
        let mut theirs = vec![0; width];
        for &(s, j) in sorted_o {
            theirs[j as usize] = s as i32;
        }
        let mut mine = vec![(0, 0, 0); spot.hands[p].len()];
        let (mut from, mut to) = (0, 0);
        for &(s, i) in &sorted[p] {
            from += sorted_o[from..].iter().take_while(|t| t.0 < s).count();
            to = to.max(from);
            to += sorted_o[to..].iter().take_while(|t| t.0 == s).count();
            mine[i as usize] = (s as i32, from as u16, to as u16);
        }
        Showdown {
            theirs,
            mine,
            by_strength: sorted_o.iter().map(|&(_, j)| j).collect(),
        }
    }
}

impl Ready {
    fn new(solver: &Solver, plan: &ReasonsPlan) -> Ready {
        let spot = &*solver.spot;
        let (p, o) = (plan.player, 1 - plan.player);
        let nh_o = spot.hands[o].len();
        let width = plan.width();
        let best = BestReply {
            solver,
            p,
            found: Mutex::default(),
        };
        let reach_o = filled(&plan.reach_o, width);
        for &root in &plan.reply_roots {
            let mut out = vec![0f32; spot.hands[p].len()];
            best.walk(root, &reach_o, plan.dealt, &mut out);
        }
        let found = best.found.into_inner().unwrap_or_else(|e| e.into_inner());
        let prize = |z: &crate::seven_deuce::HandPrize| -> Vec<f64> {
            let each: Vec<f64> = (0..nh_o).map(|j| z.pair(p, 0, j, o)).collect();
            filled(&each, width)
        };
        Ready {
            width,
            replies: Picks::new(found),
            beside: spot.hands[p].iter().map(|_| OnceLock::new()).collect(),
            prize: spot.prize.as_ref().map(prize).unwrap_or_default(),
            boards: (0..spot.river.entries.len())
                .map(|_| OnceLock::new())
                .collect(),
        }
    }
}

impl Ready {
    /// The row of `beside` for hand `i`.
    #[inline]
    fn beside(&self, spot: &Spot, p: usize, i: usize) -> &[u32] {
        self.beside[i].get_or_init(|| {
            let mask = spot.hands[p][i].mask;
            let mut row = vec![u32::MAX; self.width];
            for (row, h) in row.iter_mut().zip(&spot.hands[1 - p]) {
                if h.mask & mask != 0 {
                    *row = 0;
                }
            }
            row.into_boxed_slice()
        })
    }
}

/// A card that can come at a card node, and whose branch it shares: its own,
/// or that of the lowest card the suit swaps make of it, where every hand goes
/// by the name `swap` (an index into `Spot::suit_perms`) gives it.
struct Coming {
    card: Card,
    stands_in: Card,
    swap: usize,
}

/// The cards that can come at `node`, exactly as `Solver::chance_node` groups
/// them.
fn coming(solver: &Solver, node: &Node, dealt: &Dealt) -> Vec<Coming> {
    let spot = &*solver.spot;
    let swaps = if solver.use_isomorphism && spot.suit_perms.len() > 1 {
        spot.perms_fixing(dealt)
    } else {
        Vec::new()
    };
    let children = &spot.tree.children[node.children_start as usize..][..52];
    (0..52u8)
        .filter(|&c| children[c as usize] != SENTINEL && !dealt.contains(c))
        .map(|card| {
            let (mut stands_in, mut swap) = (card, 0);
            for &k in &swaps {
                let twin = permute_card(card, &spot.suit_perms[k]);
                if twin < stands_in {
                    (stands_in, swap) = (twin, k);
                }
            }
            Coming {
                card,
                stands_in,
                swap,
            }
        })
        .collect()
}

/// The average strategy at `node` (locks included), a row per action, each as
/// long as `out` has room for: what `Solver::average_strategy_into` gives, to
/// the last bit, in loops the processor can take many hands of at a time.
fn average(solver: &Solver, node_idx: u32, node: &Node, out: &mut [f32]) {
    let na = node.num_children as usize;
    let nh = solver.spot.hands[node.player as usize].len();
    let rows = out.chunks_exact_mut(out.len() / na);
    if let Some(lock) = solver.lock_view(node_idx, false) {
        for (row, lock) in rows.zip(lock.chunks_exact(nh)) {
            row[..nh].copy_from_slice(lock);
        }
        return;
    }
    if na == 1 || !node.has_data() {
        out.fill(1.0);
        return;
    }
    let even = 1.0 / na as f32;
    let from = node.data_offset as usize;
    match &solver.strat[node.player as usize] {
        Store::F32(b) => {
            let sums = &b.as_slice()[from..from + na * nh];
            let mut all = vec![0f64; nh];
            for sums in sums.chunks_exact(nh) {
                for (all, x) in all.iter_mut().zip(sums) {
                    *all += x.max(0.0) as f64;
                }
            }
            for (row, sums) in rows.zip(sums.chunks_exact(nh)) {
                for ((out, x), &all) in row.iter_mut().zip(sums).zip(&all) {
                    let share = (x.max(0.0) as f64 / all) as f32;
                    *out = if all > 1e-12 { share } else { even };
                }
            }
        }
        // the scale of the 16-bit steps cancels
        Store::U16 { q, .. } => {
            let sums = &q.as_slice()[from..from + na * nh];
            let mut all = vec![0i32; nh];
            for sums in sums.chunks_exact(nh) {
                for (all, &x) in all.iter_mut().zip(sums) {
                    *all += x as i32;
                }
            }
            for (row, sums) in rows.zip(sums.chunks_exact(nh)) {
                for ((out, &x), &all) in row.iter_mut().zip(sums).zip(&all) {
                    let share = x as f32 * (1.0 / all as f32);
                    *out = if all > 0 { share } else { even };
                }
            }
        }
        Store::I16 { .. } => unreachable!("strategy store mismatch"),
    }
}

/// `sigma`, how often each hand of the opponent's takes an action, becomes the
/// reach below it: what is left there of `reach`.
fn arrive(sigma: &mut [f32], reach: &[f32]) {
    for (s, r) in sigma.iter_mut().zip(reach) {
        *s *= r;
    }
}

/// The best reply of `p` to the opponent's average strategy, written down:
/// `Solver::best_reply_policy`, number by number, in a form `Walk` can read.
struct BestReply<'a> {
    solver: &'a Solver,
    p: usize,
    found: Mutex<Vec<(u32, Box<[u8]>)>>,
}

impl BestReply<'_> {
    /// Writes what every hand earns from `node_idx` on into `out`, which must
    /// be all 0.
    fn walk(&self, node_idx: u32, reach: &[f32], dealt: Dealt, out: &mut [f32]) {
        if nobody(reach) {
            return;
        }
        let (solver, p) = (self.solver, self.p);
        let spot = &*solver.spot;
        let node = &spot.tree.nodes[node_idx as usize];
        let nh = out.len();
        let child = |a: usize| spot.tree.children[node.children_start as usize + a];
        match node.kind {
            KIND_TERM_FOLD => spot.fold_values(node_idx, node, p, reach, out),
            KIND_TERM_SHOWDOWN => spot.showdown_values(node_idx, node, &dealt, p, reach, out),
            KIND_CHANCE => {
                let cards = coming(solver, node, &dealt);
                let shown: Vec<Card> = cards
                    .iter()
                    .filter(|c| c.card == c.stands_in)
                    .map(|c| c.card)
                    .collect();
                let run = |&card: &Card| {
                    let c = card as usize;
                    let mut reach = reach.to_vec();
                    without(&mut reach, &spot.hands[1 - p], card);
                    let mut vals = vec![0f32; nh];
                    self.walk(child(c), &reach, dealt.push(card), &mut vals);
                    without(&mut vals, &spot.hands[p], card);
                    vals
                };
                let first = shown
                    .first()
                    .map(|&c| &spot.tree.nodes[child(c as usize) as usize]);
                let vals: Vec<Vec<f32>> =
                    if first.is_some_and(|n| matches!(n.kind, KIND_ACTION | KIND_CHANCE)) {
                        shown.par_iter().map(run).collect()
                    } else {
                        shown.iter().map(run).collect()
                    };
                let mut by_card: [&[f32]; 52] = [&[]; 52];
                for (&c, vals) in shown.iter().zip(&vals) {
                    by_card[c as usize] = vals;
                }
                for c in &cards {
                    let vals = by_card[c.stands_in as usize];
                    if c.card == c.stands_in {
                        for (out, v) in out.iter_mut().zip(vals) {
                            *out += v;
                        }
                    } else {
                        for (out, &name) in out.iter_mut().zip(&spot.hand_perm[p][c.swap]) {
                            *out += vals[name as usize];
                        }
                    }
                }
                let inv = 1.0 / (46 - node.street as i32) as f32;
                for x in out {
                    *x *= inv;
                }
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                let lock = solver.lock_view(node_idx, false);
                let fitted = solver.fits.contains_key(&node_idx);
                if na == 1 && lock.is_none() && !fitted {
                    return self.walk(child(0), reach, dealt, out);
                }
                let mut vals = vec![0f32; nh];
                if node.player as usize != p {
                    let mut below = vec![0f32; na * reach.len()];
                    average(solver, node_idx, node, &mut below);
                    for (a, below) in below.chunks_exact_mut(reach.len()).enumerate() {
                        arrive(below, reach);
                        if a == 0 {
                            self.walk(child(a), below, dealt, out);
                            continue;
                        }
                        vals.fill(0.0);
                        self.walk(child(a), below, dealt, &mut vals);
                        for (out, v) in out.iter_mut().zip(&vals) {
                            *out += v;
                        }
                    }
                } else if lock.is_some() || fitted {
                    // No choice at a lock. A running fit is the lock it will
                    // become: its average strategy.
                    let mut held = vec![0f32; na * nh];
                    match lock {
                        Some(lock) => held.copy_from_slice(lock),
                        None => solver.solved_strategy_into(node, &mut held),
                    }
                    for (a, held) in held.chunks_exact(nh).enumerate() {
                        vals.fill(0.0);
                        self.walk(child(a), reach, dealt, &mut vals);
                        for ((out, v), s) in out.iter_mut().zip(&vals).zip(held) {
                            *out += s * v;
                        }
                    }
                } else {
                    let mut picks = vec![0u8; nh].into_boxed_slice();
                    self.walk(child(0), reach, dealt, out);
                    for a in 1..na {
                        vals.fill(0.0);
                        self.walk(child(a), reach, dealt, &mut vals);
                        for ((out, &v), pick) in out.iter_mut().zip(&vals).zip(&mut picks) {
                            if v > *out {
                                *out = v;
                                *pick = a as u8;
                            }
                        }
                    }
                    let mut found = self.found.lock().unwrap_or_else(|e| e.into_inner());
                    found.push((node_idx, picks));
                }
            }
            _ => unreachable!(),
        }
    }
}

/// A hand of the acting player on its way down the tree.
#[derive(Clone, Copy)]
struct Carried {
    /// Which of the hands walked it is.
    row: u16,
    /// The hand's index here: under a suit twin's branch it goes by the name
    /// the swap gives it.
    hand: u16,
    /// How much of the hand comes this way (chance and mixed play so far).
    x: f32,
}

/// A part of the tree still to be read, with everything that comes to it.
struct Stretch {
    /// The line it is of: the base action's (0) or that of a reply to the
    /// explained one (from 1).
    line: u32,
    node: u32,
    dealt: Dealt,
    hands: Vec<Carried>,
    /// The opponent's reach.
    reach: Vec<f32>,
    /// About how many tree nodes it has.
    nodes: usize,
}

/// Ends of the pots in a part of the tree, in the order the walk came to them.
#[derive(Default)]
struct Script {
    ends: Vec<End>,
    /// The opponent's reach at each end, a row per end.
    reach: Vec<f32>,
    /// Per hand walked (`Carried::row`) the ends it comes to.
    comes: Vec<Vec<Comes>>,
}

/// One end of a pot, and what the hand gets there.
struct End {
    /// The line it is in (`Stretch::line`).
    line: u32,
    way: Way,
    /// The board the hands are shown on (`RiverTable::key`).
    board: usize,
    /// If it wins (takes the pot), loses (folds), ties.
    pays: [f32; 3],
}

#[derive(Clone, Copy, PartialEq)]
enum Way {
    Takes,
    Folds,
    Shown,
}

/// A hand comes to an end of a pot.
struct Comes {
    /// The end's place in `Script::ends`.
    at: u32,
    /// The hand's name there, and how much of it (`Carried`).
    hand: u16,
    x: f32,
}

/// Hands of the acting player on their way down the tree, against every hand of
/// the opponent's at once: the walk that reads the tree (`Solver::reasons_walk`).
struct Walk<'a> {
    solver: &'a Solver,
    p: usize,
    ready: &'a Ready,
    line: u32,
    /// The hands on their way, node by node: those at the node in hand last.
    hands: Vec<Carried>,
    /// The opponent's reach on the way, likewise.
    reach: Vec<f32>,
    script: Script,
    /// Go no further than the next card to come and list what is below.
    cut: Option<Vec<Stretch>>,
}

impl<'a> Walk<'a> {
    fn new(solver: &'a Solver, plan: &ReasonsPlan, ready: &'a Ready) -> Walk<'a> {
        Walk {
            solver,
            p: plan.player,
            ready,
            line: 0,
            hands: Vec::new(),
            reach: Vec::new(),
            script: Script::default(),
            cut: None,
        }
    }

    /// Read a part of the tree to the end.
    fn take(&mut self, s: &Stretch) {
        self.line = s.line;
        self.hands.clone_from(&s.hands);
        self.reach.clone_from(&s.reach);
        self.down(s.node, 0..s.hands.len(), 0, s.dealt);
    }

    /// Read a part of the tree down to the next card to come: what is below.
    fn split(mut self, s: &Stretch) -> Vec<Stretch> {
        self.cut = Some(Vec::new());
        self.take(s);
        self.cut.unwrap_or_default()
    }

    /// Carry the hands `w` (of `self.hands`) through `node_idx`, where the
    /// opponent's reach starts at `r` (of `self.reach`).
    fn down(&mut self, node_idx: u32, w: Range<usize>, r: usize, dealt: Dealt) {
        let (solver, p, ready, width) = (self.solver, self.p, self.ready, self.ready.width);
        if w.is_empty() || nobody(&self.reach[r..r + width]) {
            return;
        }
        let spot = &*solver.spot;
        let node = &spot.tree.nodes[node_idx as usize];
        let child = |a: usize| spot.tree.children[node.children_start as usize + a];
        match node.kind {
            KIND_TERM_FOLD | KIND_TERM_SHOWDOWN if self.cut.is_some() => {
                self.put_off(node_idx, w, r, dealt, 1);
            }
            KIND_TERM_FOLD => {
                let folds = node.player as usize == p;
                let way = if folds { Way::Folds } else { Way::Takes };
                let pays = [spot.fold_payoff(node_idx, node, p); 3];
                self.write(way, 0, pays, w, r);
            }
            KIND_TERM_SHOWDOWN => {
                let (win, lose, tie) = spot.showdown_payoffs(node_idx, node, p);
                let key = spot.river.key(&dealt);
                self.write(Way::Shown, key, [win, lose, tie], w, r);
            }
            KIND_CHANCE => {
                let inv = 1.0 / (46 - node.street as i32) as f32;
                let mut cards = coming(solver, node, &dealt);
                // every card's part of the tree is as large, one after the other
                let nodes = match (cards.first(), cards.last()) {
                    (Some(a), Some(b)) if a.card < b.card => {
                        let [from, to] = [a, b].map(|c| child(c.card as usize) as usize);
                        (to.saturating_sub(from) / (cards.len() - 1)).max(1)
                    }
                    _ => 1,
                };
                cards.sort_by_key(|c| c.stands_in);
                let (top, next) = (self.hands.len(), self.reach.len());
                // A card and its suit twins: a hand goes down the one branch
                // for each of them, under the name the swap gives it.
                for twins in cards.chunk_by(|a, b| a.stands_in == b.stands_in) {
                    for c in twins {
                        let names = &spot.hand_perm[p][c.swap];
                        for k in w.clone() {
                            let mut e = self.hands[k];
                            if spot.hands[p][e.hand as usize].mask & (1 << c.card) != 0 {
                                continue;
                            }
                            e.x *= inv;
                            if c.card != c.stands_in {
                                e.hand = names[e.hand as usize];
                            }
                            self.hands.push(e);
                        }
                    }
                    if twins.len() > 1 {
                        self.join_names(top);
                    }
                    let card = twins[0].stands_in;
                    self.reach.extend_from_within(r..r + width);
                    without(&mut self.reach[next..], &spot.hands[1 - p], card);
                    let (below, w) = (child(card as usize), top..self.hands.len());
                    if self.cut.is_some() {
                        self.put_off(below, w, next, dealt.push(card), nodes);
                    } else {
                        self.down(below, w, next, dealt.push(card));
                    }
                    self.hands.truncate(top);
                    self.reach.truncate(next);
                }
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                if na == 1 && solver.lock_view(node_idx, false).is_none() {
                    return self.down(child(0), w, r, dealt);
                }
                if node.player as usize != p {
                    let next = self.reach.len();
                    self.reach.resize(next + na * width, 0.0);
                    let (above, below) = self.reach.split_at_mut(next);
                    average(solver, node_idx, node, below);
                    for below in below.chunks_exact_mut(width) {
                        arrive(below, &above[r..r + width]);
                    }
                    for a in 0..na {
                        self.down(child(a), w.clone(), next + a * width, dealt);
                    }
                    self.reach.truncate(next);
                    return;
                }
                let top = self.hands.len();
                if let Some(picks) = ready.replies.at(node_idx) {
                    // each hand goes down its one written-down action
                    for a in 0..na {
                        for k in w.clone() {
                            let e = self.hands[k];
                            if picks[e.hand as usize] as usize == a {
                                self.hands.push(e);
                            }
                        }
                        self.down(child(a), top..self.hands.len(), r, dealt);
                        self.hands.truncate(top);
                    }
                    return;
                }
                let nh = spot.hands[p].len();
                let mut sigma = vec![0f32; na * nh];
                average(solver, node_idx, node, &mut sigma);
                for (a, sigma) in sigma.chunks_exact(nh).enumerate() {
                    for k in w.clone() {
                        let e = self.hands[k];
                        let x = e.x * sigma[e.hand as usize];
                        if x != 0.0 {
                            self.hands.push(Carried { x, ..e });
                        }
                    }
                    self.down(child(a), top..self.hands.len(), r, dealt);
                    self.hands.truncate(top);
                }
            }
            _ => unreachable!(),
        }
    }

    /// Twins of a hand that came to the same name go down as one: join them
    /// among the hands from `top` on.
    fn join_names(&mut self, top: usize) {
        self.hands[top..].sort_unstable_by_key(|e| (e.row, e.hand));
        let mut kept = top;
        for k in top + 1..self.hands.len() {
            let e = self.hands[k];
            let last = &mut self.hands[kept];
            if (last.row, last.hand) == (e.row, e.hand) {
                last.x += e.x;
            } else {
                kept += 1;
                self.hands[kept] = e;
            }
        }
        self.hands.truncate(kept + 1);
    }

    /// List the tree from `node` on as a part to be read later.
    fn put_off(&mut self, node: u32, w: Range<usize>, r: usize, dealt: Dealt, nodes: usize) {
        let reach = &self.reach[r..r + self.ready.width];
        if let (Some(cut), false) = (&mut self.cut, w.is_empty() || nobody(reach)) {
            cut.push(Stretch {
                line: self.line,
                node,
                dealt,
                hands: self.hands[w].to_vec(),
                reach: reach.to_vec(),
                nodes,
            });
        }
    }

    /// Write down that the hands `w` come to an end of the pot.
    fn write(&mut self, way: Way, board: usize, pays: [f32; 3], w: Range<usize>, r: usize) {
        let script = &mut self.script;
        let at = script.ends.len() as u32;
        script.ends.push(End {
            line: self.line,
            way,
            board,
            pays,
        });
        let reach = &self.reach[r..r + self.ready.width];
        script.reach.extend_from_slice(reach);
        for &Carried { row, hand, x } in &self.hands[w] {
            if script.comes.len() <= row as usize {
                script.comes.resize_with(row as usize + 1, Vec::new);
            }
            script.comes[row as usize].push(Comes { at, hand, x });
        }
    }
}

/// About how much is read before the hands add up what was written down, in
/// tree nodes times hands of the opponent's: little enough for it to stay
/// close to the processor.
const WINDOW: usize = 400_000;

/// Reads the tree behind both actions, a window (`WINDOW`) at a time.
struct Reader<'a> {
    solver: &'a Solver,
    plan: &'a ReasonsPlan,
    ready: &'a Ready,
    hands: usize,
    /// What is still to be read, in order: first the parts in `next`.
    parts: std::vec::IntoIter<Stretch>,
    next: VecDeque<Stretch>,
    /// Scripts that are done with, for the room they have.
    spare: Vec<Script>,
}

impl<'a> Reader<'a> {
    fn new(
        solver: &'a Solver,
        plan: &'a ReasonsPlan,
        ready: &'a Ready,
        hands: &[u32],
    ) -> Reader<'a> {
        let hand_count = hands.len();
        let hands: Vec<Carried> = (0..)
            .zip(hands)
            .map(|(row, &hand)| Carried {
                row,
                hand: hand as u16,
                x: 1.0,
            })
            .collect();
        let line = |line: usize, node: u32| Stretch {
            line: line as u32,
            node,
            dealt: plan.dealt,
            hands: hands.clone(),
            reach: filled(&plan.reach_o, ready.width),
            nodes: 1,
        };
        let mut lines = vec![line(0, plan.base_child)];
        let sigma = plan.sigma_o.chunks_exact(plan.reach_o.len());
        for (k, (&node, sigma)) in plan.reply_children.iter().zip(sigma).enumerate() {
            let mut line = line(k + 1, node);
            arrive(&mut line.reach, sigma);
            lines.push(line);
        }
        if !plan.river {
            let cut = |s| Walk::new(solver, plan, ready).split(s);
            lines = lines.iter().flat_map(cut).collect();
        }
        Reader {
            solver,
            plan,
            ready,
            hands: hand_count,
            parts: lines.into_iter(),
            next: VecDeque::new(),
            spare: Vec::new(),
        }
    }

    /// Read on by a window. `None`: that was all.
    fn read(&mut self) -> Option<Vec<Script>> {
        let new = || Walk::new(self.solver, self.plan, self.ready);
        let window = WINDOW / self.ready.width.max(self.hands).max(1);
        let mut nodes: usize = self.next.iter().map(|s| s.nodes).sum();
        while nodes < window {
            let Some(s) = self.parts.next() else {
                break;
            };
            // on a flop the parts are turn cards: cut on to the river cards,
            // so that there are many small ones for all the threads to read
            let last_card = self.solver.spot.board.len() + s.dealt.len as usize == 5;
            let parts = if last_card { vec![s] } else { new().split(&s) };
            nodes += parts.iter().map(|s| s.nodes).sum::<usize>();
            self.next.extend(parts);
        }
        nodes = 0;
        let fit = self.next.iter().take_while(|s| {
            nodes += s.nodes;
            nodes <= window
        });
        let fit = fit.count().max(1).min(self.next.len());
        if fit == 0 {
            return None;
        }
        let parts: Vec<Stretch> = self.next.drain(..fit).collect();
        // a river is read by one thread: nothing to share out there
        let threads = if self.plan.river {
            1
        } else {
            rayon::current_num_threads().max(1)
        };
        let share: Vec<(&[Stretch], Script)> = parts
            .chunks(fit.div_ceil(threads))
            .map(|parts| (parts, self.spare.pop().unwrap_or_default()))
            .collect();
        Some(each(share, 1, |(parts, script)| {
            let mut walk = Walk { script, ..new() };
            parts.iter().for_each(|s| walk.take(s));
            walk.script
        }))
    }
}

impl Script {
    /// Nothing written down, with the room it had.
    fn emptied(mut self) -> Script {
        self.ends.clear();
        self.reach.clear();
        self.comes.iter_mut().for_each(Vec::clear);
        self
    }

    /// Add what is written down for the `n`-th hand to its sums.
    fn add(&self, solver: &Solver, p: usize, ready: &Ready, n: usize, sums: &mut [f64]) {
        let (spot, width) = (&*solver.spot, ready.width);
        // the seven-deuce prize goes with the two hands: what the hand wins of
        // it is the same against all others, what it pays goes by the other's
        let won = |i: usize| (spot.prize.as_ref()).map_or(0.0, |z| z.pair(p, i, 0, p));
        for &Comes { at, hand, x } in self.comes.get(n).into_iter().flatten() {
            let end = &self.ends[at as usize];
            let reach = &self.reach[at as usize * width..][..width];
            let ends = &mut sums[end.line as usize * 2 * ENDS * width..][..2 * ENDS * width];
            let (x, i) = (x as f64, hand as usize);
            let beside = &ready.beside(spot, p, i)[..width];
            let [win, lose, tie] = end.pays.map(|pay| x * pay as f64);
            if end.way == Way::Takes {
                let ends = &mut ends[2 * END_TAKES * width..];
                add_end::<false>(ends, reach, beside, x, win + x * won(i), &[]);
                continue;
            }
            if end.way == Way::Folds {
                let ends = &mut ends[2 * END_FOLDS * width..];
                if ready.prize.is_empty() {
                    add_end::<false>(ends, reach, beside, x, lose, &[]);
                } else {
                    add_end::<true>(ends, reach, beside, x, lose, &ready.prize);
                }
                continue;
            }
            let board = ready.boards[end.board]
                .get_or_init(|| Box::new(Showdown::new(spot, p, end.board, width)));
            let (mine, from, to) = board.mine[i];
            // a hand that holds a board card earns nothing here
            if mine == 0 {
                continue;
            }
            let pays = [win + x * won(i), lose];
            let strong = (&board.theirs[..], mine);
            if ready.prize.is_empty() {
                add_shown::<false>(ends, reach, beside, strong, x, pays, &[]);
            } else {
                add_shown::<true>(ends, reach, beside, strong, x, pays, &ready.prize);
            }
            let splits = &mut ends[2 * END_SPLITS * width..][..2 * width];
            for &j in &board.by_strength[from as usize..to as usize] {
                let j = j as usize;
                if beside[j] != 0 {
                    splits[j] += reach[j] as f64 * x;
                    splits[width + j] += reach[j] as f64 * tie;
                }
            }
        }
    }
}

/// Add a pot that is not shown down to a hand's two rows for that ending, the
/// first of `ends`. `pay`: `x`, how much of the hand comes this way, times what
/// it gets. With `PRIZE` also what `prize` brings it per hand of the opponent's.
#[inline(never)]
fn add_end<const PRIZE: bool>(
    ends: &mut [f64],
    reach: &[f32],
    beside: &[u32],
    x: f64,
    pay: f64,
    prize: &[f64],
) {
    let n = reach.len();
    let (often, worth) = ends[..2 * n].split_at_mut(n);
    let beside = &beside[..n];
    let prize = if PRIZE { &prize[..n] } else { prize };
    for j in 0..n {
        let r = f32::from_bits(reach[j].to_bits() & beside[j]) as f64;
        let pay = if PRIZE { pay + x * prize[j] } else { pay };
        often[j] += r * x;
        worth[j] += r * pay;
    }
}

/// Add a pot that is shown down to a hand's rows `ends`, but for the opponent's
/// hands exactly as strong. `theirs`, `mine`: how strong their hands and this
/// one are; `win`, `lose`: `x` times what the hand gets.
#[inline(never)]
fn add_shown<const PRIZE: bool>(
    ends: &mut [f64],
    reach: &[f32],
    beside: &[u32],
    (theirs, mine): (&[i32], i32),
    x: f64,
    [win, lose]: [f64; 2],
    prize: &[f64],
) {
    const { assert!(END_WINS < END_LOSES) };
    let n = reach.len();
    let (wins, loses) = ends.split_at_mut(2 * END_LOSES * n);
    let (won, won_worth) = wins[2 * END_WINS * n..][..2 * n].split_at_mut(n);
    let (lost, lost_worth) = loses[..2 * n].split_at_mut(n);
    let (beside, theirs) = (&beside[..n], &theirs[..n]);
    let prize = if PRIZE { &prize[..n] } else { prize };
    for j in 0..n {
        let r = reach[j].to_bits() & beside[j];
        let below = f32::from_bits(if theirs[j] < mine { r } else { 0 }) as f64;
        let above = f32::from_bits(if theirs[j] > mine { r } else { 0 }) as f64;
        let lose = if PRIZE { lose + x * prize[j] } else { lose };
        won[j] += below * x;
        won_worth[j] += below * win;
        lost[j] += above * x;
        lost_worth[j] += above * lose;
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
