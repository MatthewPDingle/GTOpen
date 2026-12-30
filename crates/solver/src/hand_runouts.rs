//! One hand on every runout: what one combo does, and how much it puts in,
//! for every turn and river card that can still come. The numbers are the
//! browser's: the average strategy, locks included.
//!
//! A runout fixes the cards to come, so what is left is the betting. The hand
//! plays its own strategy; the other player plays the average of the hands that
//! can still be there, the hand's two cards and the runout's taken out.
//!
//! - **Line**: the action the hand takes most often at each of its decisions,
//!   and the other player's most common answer. A fold there would end the
//!   hand before the runout is out, so while cards are still to come the line
//!   goes on with the most common way to stay in. The hand's own fold ends it.
//! - **Put in**: an average over everything that can happen, folds included.

use std::ops::Range;

use rayon::prelude::*;
use serde::Serialize;

use crate::{
    cards::*,
    cfr::Solver,
    query::PathStep,
    store::Store,
    tree::{Action, Node, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD},
};

/// Two shares this close are a tie, and the action first in the tree wins it:
/// adding up the same hands in another order must not turn a line around.
const TIE: f64 = 1e-4;
/// A step of a line that is a card, not an action.
const CARD: u8 = u8::MAX;

/// One line of the map's legend. The cells point at it by its place there.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunoutLine {
    /// "Bet 33% · Call | Check · Check": both players' actions from here on,
    /// a bar where a street ends.
    pub label: String,
    /// What the hand itself does last: "fold", "check", "call", "bet",
    /// "raise", "allin", or "none" when it has nothing left to decide.
    pub kind: &'static str,
    /// On how many runouts this is the line.
    pub runouts: u32,
    /// The line as steps of a path: an action's index, or null where the next
    /// card of the runout comes.
    pub steps: Vec<Option<u8>>,
}

/// See the module notes. The cells are flat: `cards.len()` rivers, or with
/// two streets left a row of rivers for each turn (`turn * cards.len() +
/// river`). A cell is null where there is no such runout: a card cannot come
/// twice, and nobody plays when the other player has no hand left.
#[derive(Debug, Clone, Serialize)]
pub struct HandRunoutsView {
    /// The cards on the table at the spot.
    pub board: Vec<String>,
    /// The hand, its higher card first ("AsKs").
    pub hand: String,
    pub player: u8,
    /// 2: a turn and a river still come. 1: the river does.
    pub streets_left: u8,
    /// The cards that can come, aces first, the four suits of a rank together.
    pub cards: Vec<String>,
    /// What the player has put into the pot at the spot, and the whole pot:
    /// `NodeView::put` and `pot`, half of the starting pot included.
    pub starting_put: f64,
    pub pot: f64,
    /// How often the hand's own play brings it to the spot. At 0 the solve
    /// never does, and what the hand does from there means little.
    pub reach_prob: f64,
    /// The lines in the cells, the most common one first.
    pub legend: Vec<RunoutLine>,
    pub line_idx: Vec<Option<u16>>,
    /// How often exactly this line is played from the spot.
    pub line_prob: Vec<Option<f64>>,
    /// How often the river of this runout is dealt: nobody has folded by then.
    pub river_prob: Vec<Option<f64>>,
    /// Chips the player has put into the pot by the end of the hand, on
    /// average: `NodeView::put` there. A last bet nobody called counts.
    pub put_in: Vec<Option<f64>>,
    /// The part of `put_in` that comes after the spot.
    pub added_put_in: Vec<Option<f64>>,
}

impl Solver {
    /// The map of `player`'s `hand` ("AsKs") over the cards that can still
    /// come after `path`. An error says why there is none.
    pub fn hand_runouts(
        &mut self,
        path: &[PathStep],
        player: usize,
        hand: &str,
    ) -> Result<HandRunoutsView, String> {
        if player > 1 {
            return Err("player must be 0 (first to act) or 1".to_string());
        }
        let (c1, c2) = match parse_cards(hand)?[..] {
            [a, b] => (a.max(b), a.min(b)),
            _ => return Err(format!("expected a hand of two cards, got {hand:?}")),
        };
        // CFR solves one of the runouts that are the same but for the suits
        self.ensure_symmetric();
        let walk = self.walk_path(path)?;
        let spot = &*self.spot;
        let node = &spot.tree.nodes[walk.node_idx as usize];
        let streets_left = match node.kind {
            KIND_ACTION => 2 - node.street,
            KIND_CHANCE => 3 - node.street,
            KIND_TERM_FOLD => return Err("the hand is over here".to_string()),
            _ => 0,
        };
        if streets_left == 0 {
            return Err("the river is already dealt: no more cards can come".to_string());
        }
        let name = combo_to_string(c1, c2);
        let mine = card_mask(c1) | card_mask(c2);
        let table: Vec<Card> = (spot.board.iter())
            .chain(&walk.dealt.cards[..walk.dealt.len as usize])
            .copied()
            .collect();
        if let Some(&c) = table.iter().find(|&&c| mine & card_mask(c) != 0) {
            return Err(format!("{name}: {} is on the board", card_to_string(c)));
        }
        let index = (spot.hands[player].iter())
            .position(|h| h.mask == mine)
            .ok_or_else(|| format!("{name} is not in this player's range"))?;

        let dead = table.iter().fold(mine, |m, &c| m | card_mask(c));
        let deck: Vec<Card> = (0..52)
            .rev()
            .filter(|&c| dead & card_mask(c) == 0)
            .collect();
        let sweep = Sweep::new(self, player, index, mine);
        let turns: Vec<Option<Card>> = match streets_left {
            2 => deck.iter().map(|&c| Some(c)).collect(),
            _ => vec![None],
        };
        let row = |&turn| sweep.row(walk.node_idx, turn, &deck, &walk.reach[1 - player]);
        let rows: Vec<Row> = match &turns[..] {
            [only] => vec![row(only)], // quicker than calling for help
            _ => turns.par_iter().map(row).collect(),
        };

        let cells: Vec<Option<&Cell>> = (rows.iter())
            .flat_map(|row| deck.iter().map(|&c| row.cells[c as usize].as_ref()))
            .collect();
        let (legend, line_idx) = self.legend(walk.node_idx, player, &deck, &cells);
        let starting_put = node.put[player];
        let each = |f: &dyn Fn(&Cell) -> f64, unit: f64| {
            (cells.iter())
                .map(|c| c.map(|c| (f(c) * unit).round() / unit))
                .collect()
        };
        Ok(HandRunoutsView {
            board: table.iter().map(|&c| card_to_string(c)).collect(),
            hand: name,
            player: player as u8,
            streets_left,
            cards: deck.iter().map(|&c| card_to_string(c)).collect(),
            starting_put,
            pot: node.put[0] + node.put[1],
            reach_prob: (walk.reach[player][index] / spot.weights[player][index]) as f64,
            legend,
            line_idx,
            line_prob: each(&|c| c.line_prob, 1e4),
            river_prob: each(&|c| c.river_prob, 1e4),
            put_in: each(&|c| starting_put + c.added, 1e3),
            added_put_in: each(&|c| c.added, 1e3),
        })
    }

    /// The different lines of the cells, the most common one first, and each
    /// cell's place among them.
    fn legend(
        &self,
        start: u32,
        me: usize,
        deck: &[Card],
        cells: &[Option<&Cell>],
    ) -> (Vec<RunoutLine>, Vec<Option<u16>>) {
        let mut places = std::collections::HashMap::<&[u8], usize>::new();
        // each line with its first cell and the number of its cells
        let mut found: Vec<(&[u8], usize, u32)> = Vec::new();
        let raw: Vec<Option<usize>> = (cells.iter().enumerate())
            .map(|(at, cell)| {
                let steps = &cell.as_ref()?.steps[..];
                let place = *places.entry(steps).or_insert_with(|| {
                    found.push((steps, at, 0));
                    found.len() - 1
                });
                found[place].2 += 1;
                Some(place)
            })
            .collect();
        let mut order: Vec<usize> = (0..found.len()).collect();
        order.sort_by_key(|&k| (std::cmp::Reverse(found[k].2), found[k].1));
        let mut rank = vec![0u16; found.len()];
        for (place, &k) in order.iter().enumerate() {
            rank[k] = place as u16;
        }
        let legend = (order.iter())
            .map(|&k| {
                let (steps, at, runouts) = found[k];
                let cards = [deck[at / deck.len()], deck[at % deck.len()]];
                let cards = &cards[usize::from(cells.len() == deck.len())..];
                self.describe(start, me, steps, cards, runouts)
            })
            .collect();
        (legend, raw.iter().map(|p| p.map(|p| rank[p])).collect())
    }

    /// The legend's entry for `steps`, read off the tree on the runout `cards`.
    fn describe(
        &self,
        start: u32,
        me: usize,
        steps: &[u8],
        cards: &[Card],
        runouts: u32,
    ) -> RunoutLine {
        let tree = &self.spot.tree;
        let (mut idx, mut cards) = (start, cards.iter());
        let mut streets = vec![Vec::new()];
        let mut kind = "none";
        for &step in steps {
            let node = &tree.nodes[idx as usize];
            let slot = if step == CARD {
                streets.push(Vec::new());
                *cards.next().expect("a card for every card step") as usize
            } else {
                let view = self.action_view(node, step as usize);
                let all_in = view.label.starts_with("All-in");
                let (word, what) = match tree.actions[node.actions_start as usize + step as usize] {
                    _ if all_in => ("All-in".to_string(), "allin"),
                    Action::Bet(x) => {
                        let pct = (x / (node.put[0] + node.put[1]) * 100.0).round();
                        (format!("Bet {pct}%"), "bet")
                    }
                    Action::Fold => (view.label.clone(), "fold"),
                    Action::Check => (view.label.clone(), "check"),
                    Action::Call(_) => (view.label.clone(), "call"),
                    Action::Raise(_) => (view.label.clone(), "raise"),
                };
                streets.last_mut().expect("a street").push(word);
                if node.player as usize == me {
                    kind = what;
                }
                step as usize
            };
            idx = tree.children[node.children_start as usize + slot];
        }
        let label: Vec<String> = (streets.iter())
            .filter(|s| !s.is_empty())
            .map(|s| s.join(" · "))
            .collect();
        RunoutLine {
            label: if label.is_empty() {
                "No more betting".to_string()
            } else {
                label.join(" | ")
            },
            kind,
            runouts,
            steps: steps.iter().map(|&s| (s != CARD).then_some(s)).collect(),
        }
    }
}

/// One runout of the map.
struct Cell {
    steps: Vec<u8>,
    line_prob: f64,
    river_prob: f64,
    added: f64,
}

/// The runouts of one turn card (or of the only one there is), by river card.
struct Row {
    turn: Option<Card>,
    rivers: Vec<Card>,
    /// Weight of the hands the other player can hold on each runout.
    weight: [f64; 52],
    /// Sums over everything that can happen, times that weight: chips the hand
    /// puts in, and the times the river comes.
    added: [f64; 52],
    river: [f64; 52],
    cells: Vec<Option<Cell>>,
    spare: Spare,
}

/// Buffers a row is done with, for its next steps. Not `scratch::Buf`: on
/// Windows (the gnu toolchain) the standard library counts every use of a
/// thread's own pool in one counter for all threads. A map needs hundreds of
/// thousands of buffers, and sixteen threads were no faster than four.
#[derive(Default)]
struct Spare {
    /// A number for each of the other player's hands.
    rows: Vec<Vec<f32>>,
    short: Vec<Vec<f32>>,
}

impl Spare {
    /// A row of `n` numbers, whatever they are. It is always the same `n`.
    fn row(&mut self, n: usize) -> Vec<f32> {
        self.rows.pop().unwrap_or_else(|| vec![0.0; n])
    }

    /// A few numbers, whatever they are.
    fn short(&mut self, len: usize) -> Vec<f32> {
        let mut v = self.short.pop().unwrap_or_default();
        v.resize(len, 0.0);
        v
    }
}

/// The other player's hands at one point: their weight in all, and of those
/// that hold each card. No hand holds two cards that both came, so the weight
/// left when a river comes is one subtraction.
struct Mass {
    all: f64,
    with: [f64; 52],
}

impl Mass {
    fn without(&self, c: Card) -> f64 {
        // the rounding of the subtraction is not a hand
        let left = self.all - self.with[c as usize];
        if left > self.all * 1e-9 {
            left
        } else {
            0.0
        }
    }
}

/// The betting of a river, the same whatever card it is. The tree builds the
/// cards of a chance node from one state, one after another, so the nodes and
/// the strategies of each card lie like those of any other: only the
/// strategies have to be read card by card.
///
/// It is for maps with two streets to come. Those read far more than the
/// memory close to a core holds, and a plan tells where the numbers of the next
/// card are. With one street to come it costs more than it saves: a hand gets
/// to few of the decisions, a plan reads them all.
#[derive(Debug, Default, PartialEq)]
struct Plan {
    /// The decisions after which the hand can still put chips in, the first
    /// one first.
    steps: Vec<Step>,
    moves: Vec<Move>,
    /// The first decision of each player that has a strategy to look up.
    first: [u32; 2],
}

#[derive(Debug, PartialEq)]
struct Step {
    player: usize,
    /// The node, counted from that of the card's first decision.
    node: u32,
    /// Where its strategy is, counted from that of the player's first one.
    data: Option<u64>,
    moves: Range<usize>,
}

/// An action of a step.
#[derive(Debug, PartialEq)]
struct Move {
    /// What the hand puts in with it.
    chips: f64,
    /// The step it leads to.
    next: Option<usize>,
}

/// A river card of a plan.
struct River<'p, 'a> {
    plan: &'p Plan,
    /// The strategies of this card, step by step, then those of the next ones:
    /// while one card is worked out, the processor fetches the next one's.
    known: &'p [Rows<'a>],
}

/// The strategy at a node: a row for each action, with a number for each hand.
#[derive(Clone, Copy)]
enum Rows<'a> {
    /// There is only one action.
    One,
    /// How often the hand takes it.
    Lock(&'a [f32]),
    /// What the hand gathered for it in the solve.
    F32(&'a [f32]),
    U16(&'a [u16]),
}

impl Rows<'_> {
    /// Has the processor fetch `n` numbers from `from` on: they are read soon.
    #[inline(always)]
    fn fetch(self, from: usize, n: usize) {
        match self {
            Rows::One => {}
            Rows::Lock(x) | Rows::F32(x) => fetch(&x[from..][..n]),
            Rows::U16(x) => fetch(&x[from..][..n]),
        }
    }

    /// What each hand gathered for all its actions, if that is what is here.
    fn add_up(self, sums: &mut [f32]) {
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has AVX2
            return unsafe { self.add_up_avx2(sums) };
        }
        self.add_up_any(sums)
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn add_up_avx2(self, sums: &mut [f32]) {
        self.add_up_any(sums)
    }

    #[inline(always)]
    fn add_up_any(self, sums: &mut [f32]) {
        match self {
            Rows::One | Rows::Lock(_) => {}
            Rows::F32(x) => add_up(x, |x| x.max(0.0), sums),
            Rows::U16(x) => add_up(x, |x| x as f32, sums),
        }
    }
}

/// The hand and its opponent: what every runout of the map needs.
struct Sweep<'a> {
    solver: &'a Solver,
    me: usize,
    index: usize,
    /// The two cards of each of the other player's hands...
    pairs: Vec<[u8; 2]>,
    /// ...and which of those hands hold a card.
    holding: Vec<Vec<u16>>,
    mine: u64,
}

impl<'a> Sweep<'a> {
    fn new(solver: &'a Solver, me: usize, index: usize, mine: u64) -> Sweep<'a> {
        let pairs: Vec<[u8; 2]> = (solver.spot.hands[1 - me].iter())
            .map(|h| [h.c1, h.c2])
            .collect();
        let mut holding = vec![Vec::new(); 52];
        for (j, pair) in pairs.iter().enumerate() {
            for &c in pair {
                holding[c as usize].push(j as u16);
            }
        }
        Sweep {
            solver,
            me,
            index,
            pairs,
            holding,
            mine,
        }
    }

    fn node(&self, idx: u32) -> &'a Node {
        &self.solver.spot.tree.nodes[idx as usize]
    }

    fn child(&self, node: &Node, slot: usize) -> u32 {
        self.solver.spot.tree.children[node.children_start as usize + slot]
    }

    fn mass(&self, v: &[f32]) -> Mass {
        let mut with = [0f64; 52];
        for (&w, pair) in v.iter().zip(&self.pairs) {
            with[pair[0] as usize] += w as f64;
            with[pair[1] as usize] += w as f64;
        }
        Mass {
            all: total(v),
            with,
        }
    }

    /// `mass` at `node` of hands that weigh `all`: on the river the hands that
    /// hold its card are out.
    fn mass_on(&self, node: &Node, v: &[f32], all: f64) -> Mass {
        match node.street {
            2 => Mass {
                all,
                with: [0.0; 52],
            },
            _ => self.mass(v),
        }
    }

    /// The runouts that begin with `turn`, from the node `start`, against the
    /// hands `reach` of the other player.
    fn row(&self, start: u32, turn: Option<Card>, deck: &[Card], reach: &[f32]) -> Row {
        let mut v = reach.to_vec();
        for c in (0..52).filter(|&c| self.mine & card_mask(c) != 0 || turn == Some(c)) {
            for &j in &self.holding[c as usize] {
                v[j as usize] = 0.0;
            }
        }
        let here = self.mass(&v);
        let mut row = Row {
            turn,
            // in the order the solve keeps them in, which reads much faster
            rivers: (deck.iter().rev().copied())
                .filter(|&c| turn != Some(c))
                .collect(),
            weight: std::array::from_fn(|c| here.without(c as Card)),
            added: [0.0; 52],
            river: [0.0; 52],
            cells: (0..52).map(|_| None).collect(),
            spare: Spare::default(),
        };
        row.rivers.retain(|&c| row.weight[c as usize] > 0.0);
        let on = row.rivers.iter().fold(0u64, |m, &c| m | card_mask(c));
        if on != 0 {
            self.chips(start, 1.0, &mut v, &mut row);
            self.follow(start, 1.0, &mut v, on, &mut Vec::new(), &mut row);
        }
        row
    }

    /// Adds up `added` and `river` below `idx`, for all rivers at once: `h` is
    /// how often the hand gets there, `v` the other player's hands there.
    fn chips(&self, idx: u32, h: f64, v: &mut [f32], row: &mut Row) {
        let node = self.node(idx);
        match node.kind {
            KIND_ACTION if node.player as usize == self.me => {
                let na = node.num_children as usize;
                let play = self.own(self.rows_at(idx, node), None, na, &mut row.spare);
                let chips = self.chips_now(node, &play);
                if chips > 0.0 {
                    let here = self.mass(v);
                    for &r in &row.rivers {
                        row.added[r as usize] += h * chips * here.without(r);
                    }
                }
                for (a, &p) in play.iter().enumerate() {
                    if p > 0.0 {
                        self.chips(self.child(node, a), h * p as f64, v, row);
                    }
                }
                row.spare.short.push(play);
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                let theirs = self.theirs(self.rows_at(idx, node), None, na, &mut row.spare);
                let mut c = row.spare.row(v.len());
                for a in 0..na {
                    let child = self.child(node, a);
                    if self.node(child).kind != KIND_TERM_FOLD && theirs.part(a, v, &mut c) > 0.0 {
                        self.chips(child, h, &mut c, row);
                    }
                }
                row.spare.rows.push(c);
                row.spare.rows.push(theirs.sums);
            }
            KIND_CHANCE => match row.turn {
                // the turn's hands left at the start of the row
                Some(t) if node.street == 1 => self.chips(self.child(node, t as usize), h, v, row),
                _ => {
                    let here = self.mass(v);
                    for &r in &row.rivers {
                        row.river[r as usize] += h * here.without(r);
                    }
                    if self.solver.action_free_runout(node) {
                        return;
                    }
                    let root = |r: Card| self.child(node, r as usize);
                    let plan = row.turn.map(|_| self.plan(root(row.rivers[0])));
                    let mut known = Vec::new();
                    if let Some(plan) = &plan {
                        known.reserve(plan.steps.len() * row.rivers.len());
                        for &r in &row.rivers {
                            self.river_rows(plan, root(r), &mut known);
                        }
                    }
                    for (k, &r) in row.rivers.iter().enumerate() {
                        let left = here.without(r);
                        if left > 0.0 {
                            let kept = self.deal(r, v, &mut row.spare);
                            let chips = match &plan {
                                Some(plan) => {
                                    let known = &known[k * plan.steps.len()..];
                                    let river = River { plan, known };
                                    self.planned_chips(&river, 0, v, left, &mut row.spare)
                                }
                                None => self.river_chips(root(r), v, left, &mut row.spare),
                            };
                            row.added[r as usize] += h * chips;
                            self.undo(r, v, kept, &mut row.spare);
                        }
                    }
                }
            },
            _ => {}
        }
    }

    /// Takes the hands that hold `r` out of `v`, for `undo` to put back.
    fn deal(&self, r: Card, v: &mut [f32], spare: &mut Spare) -> Vec<f32> {
        let held = &self.holding[r as usize];
        let mut kept = spare.short(held.len());
        for (k, &j) in kept.iter_mut().zip(held) {
            *k = std::mem::take(&mut v[j as usize]);
        }
        kept
    }

    fn undo(&self, r: Card, v: &mut [f32], kept: Vec<f32>, spare: &mut Spare) {
        for (&k, &j) in kept.iter().zip(&self.holding[r as usize]) {
            v[j as usize] = k;
        }
        spare.short.push(kept);
    }

    /// The betting from the river node `root` on.
    fn plan(&self, root: u32) -> Plan {
        let kids = |node: &'a Node| (0..node.num_children as usize).map(|a| self.child(node, a));
        let decides = |idx: u32| self.node(idx).kind == KIND_ACTION;
        // a call, a fold or a second check of the other player ends the hand
        let goes_on = |idx: u32| {
            let node = self.node(idx);
            decides(idx) && (node.player as usize == self.me || kids(node).any(decides))
        };
        let mut plan = Plan::default();
        // where each player's strategies begin
        let mut from = [None; 2];
        let mut nodes = vec![root];
        while let Some(&idx) = nodes.get(plan.steps.len()) {
            let (node, moves) = (self.node(idx), plan.moves.len());
            for child in kids(node) {
                let next = goes_on(child).then_some(nodes.len());
                nodes.extend(next.map(|_| child));
                let chips = self.node(child).put[self.me] - node.put[self.me];
                plan.moves.push(Move { chips, next });
            }
            let player = node.player as usize;
            let data = node.has_data().then(|| {
                let from = from[player].get_or_insert_with(|| {
                    plan.first[player] = idx - root;
                    node.data_offset
                });
                node.data_offset - *from
            });
            plan.steps.push(Step {
                player,
                node: idx - root,
                data,
                moves: moves..plan.moves.len(),
            });
        }
        plan
    }

    /// Adds the strategies of the river card with the first decision `root`.
    /// Where they are follows from the first one of each player: the nodes
    /// themselves are not looked at.
    fn river_rows(&self, plan: &Plan, root: u32, known: &mut Vec<Rows<'a>>) {
        let from = plan.first.map(|n| self.node(root + n).data_offset);
        known.extend(plan.steps.iter().map(|step| {
            let data = step.data.map(|d| from[step.player] + d);
            self.rows(root + step.node, step.player, step.moves.len(), data)
        }));
    }

    /// Chips the hand puts in on the river below `idx` times the weight of the
    /// hands `v`, which is `left` in all.
    fn river_chips(&self, idx: u32, v: &[f32], left: f64, spare: &mut Spare) -> f64 {
        let node = self.node(idx);
        let na = node.num_children as usize;
        // a call, a fold or a second check ends the hand
        let on = (0..na)
            .map(|a| (a, self.child(node, a)))
            .filter(|&(_, child)| self.node(child).kind == KIND_ACTION);
        let mut sum = 0f64;
        if node.player as usize == self.me {
            let play = self.own(self.rows_at(idx, node), None, na, spare);
            sum += left * self.chips_now(node, &play);
            for (a, child) in on.filter(|&(a, _)| play[a] > 0.0) {
                sum += play[a] as f64 * self.river_chips(child, v, left, spare);
            }
            spare.short.push(play);
        } else if on.clone().next().is_some() {
            let theirs = self.theirs(self.rows_at(idx, node), None, na, spare);
            let mut c = spare.row(v.len());
            for (a, child) in on {
                let left = theirs.part(a, v, &mut c);
                if left > 0.0 {
                    sum += self.river_chips(child, &c, left, spare);
                }
            }
            spare.rows.push(c);
            spare.rows.push(theirs.sums);
        }
        sum
    }

    /// `river_chips` from step `at` of a plan on.
    fn planned_chips(
        &self,
        river: &River,
        at: usize,
        v: &[f32],
        left: f64,
        spare: &mut Spare,
    ) -> f64 {
        let step = &river.plan.steps[at];
        let moves = &river.plan.moves[step.moves.clone()];
        let here = river.known[at];
        let next = river.known.get(river.plan.steps.len() + at).copied();
        let mut sum = 0f64;
        if step.player == self.me {
            let play = self.own(here, next, moves.len(), spare);
            let taken = || play.iter().zip(moves).filter(|(&p, _)| p > 0.0);
            sum += left * taken().map(|(&p, m)| p as f64 * m.chips).sum::<f64>();
            for (&p, m) in taken() {
                if let Some(next) = m.next {
                    sum += p as f64 * self.planned_chips(river, next, v, left, spare);
                }
            }
            spare.short.push(play);
        } else {
            let theirs = self.theirs(here, next, moves.len(), spare);
            let mut c = spare.row(v.len());
            for (a, m) in moves.iter().enumerate() {
                let Some(next) = m.next else { continue };
                let left = theirs.part(a, v, &mut c);
                if left > 0.0 {
                    sum += self.planned_chips(river, next, &c, left, spare);
                }
            }
            spare.rows.push(c);
            spare.rows.push(theirs.sums);
        }
        sum
    }

    /// Chips the hand puts in with its action at `node`, on average.
    fn chips_now(&self, node: &Node, play: &[f32]) -> f64 {
        (play.iter().enumerate())
            .filter(|(_, &p)| p > 0.0)
            .map(|(a, &p)| {
                p as f64 * (self.node(self.child(node, a)).put[self.me] - node.put[self.me])
            })
            .sum()
    }

    /// Follows the line below `idx` for the rivers `on` (a mask), and leaves a
    /// cell for each. `h` and `v` as in `chips`, along this one line.
    fn follow(&self, idx: u32, h: f64, v: &mut [f32], on: u64, steps: &mut Vec<u8>, row: &mut Row) {
        let node = self.node(idx);
        let depth = steps.len();
        match node.kind {
            KIND_ACTION if node.player as usize == self.me => {
                let na = node.num_children as usize;
                let play = self.own(self.rows_at(idx, node), None, na, &mut row.spare);
                let mut best = (0, 0f64);
                for (a, &p) in play.iter().enumerate() {
                    if p as f64 > best.1 * (1.0 + TIE) {
                        best = (a, p as f64);
                    }
                }
                row.spare.short.push(play);
                steps.push(best.0 as u8);
                self.follow(self.child(node, best.0), h * best.1, v, on, steps, row);
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                let theirs = self.theirs(self.rows_at(idx, node), None, na, &mut row.spare);
                let mut parts = Vec::with_capacity(na);
                // the most common action on each river, and the rivers of each
                let mut best = [(None, 0f64); 52];
                for a in 0..na {
                    let mut c = row.spare.row(v.len());
                    let all = theirs.part(a, v, &mut c);
                    let here = self.mass_on(node, &c, all);
                    // a fold with cards to come is the last resort
                    let last =
                        node.street < 2 && self.node(self.child(node, a)).kind == KIND_TERM_FOLD;
                    for r in rivers(on) {
                        let (at, most) = &mut best[r as usize];
                        let share = if last { 0.0 } else { here.without(r) };
                        if at.is_none() || share > *most * (1.0 + TIE) {
                            (*at, *most) = (Some(a), share);
                        }
                    }
                    parts.push(c);
                }
                row.spare.rows.push(theirs.sums);
                for (a, c) in parts.iter_mut().enumerate() {
                    let on = rivers(on)
                        .filter(|&r| best[r as usize].0 == Some(a))
                        .fold(0u64, |m, r| m | card_mask(r));
                    if on != 0 {
                        steps.push(a as u8);
                        self.follow(self.child(node, a), h, c, on, steps, row);
                        steps.truncate(depth);
                    }
                }
                row.spare.rows.append(&mut parts);
            }
            KIND_CHANCE => {
                steps.push(CARD);
                match row.turn {
                    Some(t) if node.street == 1 => {
                        self.follow(self.child(node, t as usize), h, v, on, steps, row)
                    }
                    _ => {
                        for r in rivers(on) {
                            let kept = self.deal(r, v, &mut row.spare);
                            let child = self.child(node, r as usize);
                            self.follow(child, h, v, card_mask(r), steps, row);
                            self.undo(r, v, kept, &mut row.spare);
                            steps.truncate(depth + 1);
                        }
                    }
                }
            }
            _ => {
                let here = self.mass_on(node, v, total(v));
                for r in rivers(on) {
                    let weight = row.weight[r as usize];
                    row.cells[r as usize] = Some(Cell {
                        steps: steps.clone(),
                        line_prob: h * here.without(r) / weight,
                        river_prob: row.river[r as usize] / weight,
                        added: row.added[r as usize] / weight,
                    });
                }
            }
        }
        steps.truncate(depth);
    }

    /// What `Solver::average_strategy` reads at the node `idx`, where `player`
    /// has `na` actions. `data` is where the solve keeps the strategy, if it
    /// does; a lock comes first.
    #[inline(always)] // as the next three: else a map takes up to 5% longer
    fn rows(&self, idx: u32, player: usize, na: usize, data: Option<u64>) -> Rows<'a> {
        if let Some(lock) = self.solver.lock_view(idx, false) {
            return Rows::Lock(lock);
        }
        let Some(from) = data.filter(|_| na > 1) else {
            return Rows::One;
        };
        let at = from as usize..from as usize + na * self.solver.spot.hands[player].len();
        match self.solver.arenas(player, false).1 {
            Store::F32(b) => Rows::F32(&b.as_slice()[at]),
            Store::U16 { q, .. } => Rows::U16(&q.as_slice()[at]),
            _ => unreachable!("strategy store mismatch"),
        }
    }

    #[inline(always)]
    fn rows_at(&self, idx: u32, node: &Node) -> Rows<'a> {
        let (player, na) = (node.player as usize, node.num_children as usize);
        let data = node.has_data().then_some(node.data_offset);
        self.rows(idx, player, na, data)
    }

    /// How often the hand takes each of `na` actions. `next` is read soon.
    #[inline(always)]
    fn own(&self, rows: Rows, next: Option<Rows>, na: usize, spare: &mut Spare) -> Vec<f32> {
        let nh = self.solver.spot.hands[self.me].len();
        let mut play = spare.short(na);
        for (a, p) in play.iter_mut().enumerate() {
            let at = a * nh + self.index;
            *p = match rows {
                Rows::One => 1.0,
                Rows::Lock(x) => x[at],
                Rows::F32(x) => x[at].max(0.0),
                Rows::U16(x) => x[at] as f32,
            };
            if let Some(next) = next {
                next.fetch(at, 1);
            }
        }
        if let Rows::F32(_) | Rows::U16(_) = rows {
            let sum: f64 = play.iter().map(|&p| p as f64).sum();
            for p in play.iter_mut() {
                *p = if sum > 1e-12 {
                    (*p as f64 / sum) as f32
                } else {
                    1.0 / na as f32
                };
            }
        }
        play
    }

    /// How the other player plays, with `na` actions. `next` is read soon.
    #[inline(always)]
    fn theirs<'r>(
        &self,
        rows: Rows<'r>,
        next: Option<Rows<'r>>,
        na: usize,
        spare: &mut Spare,
    ) -> Theirs<'r> {
        let n = self.pairs.len();
        let ahead = match next {
            Some(Rows::Lock(lock)) => Some(lock),
            Some(next) => {
                next.fetch(0, na * n);
                None
            }
            None => None,
        };
        let mut sums = spare.row(n);
        rows.add_up(&mut sums);
        let even = 1.0 / na as f32;
        Theirs {
            rows,
            ahead,
            sums,
            even,
        }
    }
}

/// How the other player plays a node.
struct Theirs<'a> {
    rows: Rows<'a>,
    /// The next card's lock. Of a lock only the actions that are asked for are
    /// read, so only those are fetched.
    ahead: Option<&'a [f32]>,
    /// What each hand gathered for all its actions, if that is what `rows` has.
    sums: Vec<f32>,
    even: f32,
}

impl Theirs<'_> {
    /// The part of the hands `v` that takes action `a`, and its weight.
    fn part(&self, a: usize, v: &[f32], out: &mut [f32]) -> f64 {
        if let Some(lock) = self.ahead {
            fetch(&lock[a * v.len()..][..v.len()]);
        }
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has AVX2
            return unsafe { self.part_avx2(a, v, out) };
        }
        self.part_any(a, v, out)
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn part_avx2(&self, a: usize, v: &[f32], out: &mut [f32]) -> f64 {
        self.part_any(a, v, out)
    }

    #[inline(always)]
    fn part_any(&self, a: usize, v: &[f32], out: &mut [f32]) -> f64 {
        let (row, even) = (a * v.len(), self.even);
        match self.rows {
            Rows::One => out.copy_from_slice(v),
            Rows::Lock(x) => take(out, v, &x[row..], v, |w, x, _| w * x),
            Rows::F32(x) => take(out, v, &x[row..], &self.sums, |w, x, sum| {
                // divided before it is known to be of use: that way the loop
                // is done several hands at a time
                let share = x.max(0.0) / sum;
                w * if sum > 1e-12 { share } else { even }
            }),
            Rows::U16(x) => take(out, v, &x[row..], &self.sums, |w, x, sum| {
                let share = x as f32 / sum;
                w * if sum > 0.0 { share } else { even }
            }),
        }
        total(out)
    }
}

/// Has the processor fetch `soon`.
#[inline(always)]
fn fetch<T>(soon: &[T]) {
    #[cfg(target_arch = "x86_64")]
    for line in soon.chunks(64 / size_of::<T>()) {
        use std::arch::x86_64::*;
        // SAFETY: a hint about memory we hold, it changes nothing
        unsafe { _mm_prefetch::<_MM_HINT_T0>(line.as_ptr().cast()) };
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = soon;
}

/// `sums` = the numbers of each hand in all rows of `rows`, added up. There are
/// two rows at least.
#[inline(always)]
fn add_up<T: Copy>(rows: &[T], num: impl Fn(T) -> f32, sums: &mut [f32]) {
    let (one, rows) = rows.split_at(sums.len());
    let (two, rows) = rows.split_at(sums.len());
    for ((sum, &x), &y) in sums.iter_mut().zip(one).zip(two) {
        *sum = num(x) + num(y);
    }
    for row in rows.chunks_exact(sums.len()) {
        for (sum, &x) in sums.iter_mut().zip(row) {
            *sum += num(x);
        }
    }
}

/// `out` = `f` of each hand's numbers in `v`, `x` and `y`. Most of a map's time
/// goes in here and in `total`. Both are plain loops that every processor does
/// several hands at a time; look at the build for old processors after a change
/// (`-C target-cpu=x86-64`): there that is easily lost.
#[inline(always)]
fn take<X: Copy>(out: &mut [f32], v: &[f32], x: &[X], y: &[f32], f: impl Fn(f32, X, f32) -> f32) {
    for (((out, &v), &x), &y) in out.iter_mut().zip(v).zip(x).zip(y) {
        *out = f(v, x, y);
    }
}

/// The sum of the weights, eight at a time.
#[inline(always)]
fn total(v: &[f32]) -> f64 {
    let mut lanes = [0f64; 8];
    let (eights, rest) = v.as_chunks::<8>();
    for eight in eights {
        for (l, &x) in lanes.iter_mut().zip(eight) {
            *l += x as f64;
        }
    }
    let rest: f64 = rest.iter().map(|&x| x as f64).sum();
    rest + lanes.iter().sum::<f64>()
}

/// The cards of a mask, the lowest first.
fn rivers(mut mask: u64) -> impl Iterator<Item = Card> {
    std::iter::from_fn(move || {
        let card = (mask != 0).then(|| mask.trailing_zeros() as Card);
        mask &= mask.wrapping_sub(1);
        card
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::{Spot, SpotConfig},
        query::LockMode,
        store::Storage,
        tree::{parse_sizes, StreetSizing, TreeConfig, SENTINEL},
    };
    use std::sync::Arc;

    /// A short-stacked flop with one bet and one raise size, `rounds` in.
    fn flop(board: &str, storage: Storage, rounds: u32) -> Solver {
        let menu = || StreetSizing {
            bet: parse_sizes("50").unwrap(),
            raise: parse_sizes("60").unwrap(),
            ..Default::default()
        };
        let spot = Spot::new(SpotConfig {
            board: board.into(),
            range_oop: "KK,AK,KQ,88,A8s,JTs,65s".into(),
            range_ip: "AA,KQ,KJ,QJs,77,44,T9s".into(),
            tree: TreeConfig {
                starting_pot: 10.0,
                effective_stack: 20.0,
                oop: [menu(), menu(), menu()],
                ip: [menu(), menu(), menu()],
                ..Default::default()
            },
        });
        let mut s = Solver::with_storage(Arc::new(spot.unwrap()), storage);
        for _ in 0..rounds {
            s.iterate();
        }
        s
    }

    /// "0 1 Qs 0": action indices and cards.
    fn path(steps: &str) -> Vec<PathStep> {
        (steps.split_whitespace())
            .map(|s| match s.parse() {
                Ok(index) => PathStep::Action { index },
                Err(_) => PathStep::Card { card: s.into() },
            })
            .collect()
    }

    fn cards(of: &str) -> Vec<Card> {
        parse_cards(of).unwrap()
    }

    impl HandRunoutsView {
        /// The place of a runout ("Qs2d", or "2d" with one card to come).
        fn at(&self, runout: &str) -> usize {
            (cards(runout).iter()).fold(0, |at, &c| {
                let k = (self.cards.iter()).position(|x| *x == card_to_string(c));
                at * self.cards.len() + k.unwrap_or_else(|| panic!("{runout} cannot come"))
            })
        }

        fn line(&self, runout: &str) -> &RunoutLine {
            &self.legend[self.line_idx[self.at(runout)].unwrap() as usize]
        }

        fn runouts(&self) -> Vec<String> {
            let one = || self.cards.iter();
            match self.streets_left {
                1 => one().cloned().collect(),
                _ => (one().flat_map(|t| one().map(move |r| (t, r))))
                    .filter(|(t, r)| t != r)
                    .map(|(t, r)| format!("{t}{r}"))
                    .collect(),
            }
        }
    }

    /// One way the hand can go on a runout, as steps of a path.
    struct Way {
        steps: Vec<Option<u8>>,
        chance: f64,
        put: f64,
        river: bool,
    }

    /// How often each action is taken at `path`, by the reads Browse has: the
    /// hand's own strategy, or the other player's range without `dead`.
    fn shares(s: &Solver, path: &[PathStep], me: usize, hand: &str, dead: &[Card]) -> Vec<f64> {
        let idx = s.walk_path(path).unwrap().node_idx;
        let node = &s.spot.tree.nodes[idx as usize];
        if node.player as usize != me {
            return s.action_shares(path, dead).unwrap().1;
        }
        let hands = &s.spot.hands[me];
        let mask = cards(hand).iter().fold(0, |m, &c| m | card_mask(c));
        let own = hands.iter().position(|h| h.mask == mask).unwrap();
        let play = s.average_strategy(idx, node);
        (play.iter().skip(own).step_by(hands.len()))
            .map(|&x| x as f64)
            .collect()
    }

    /// Every way the hand can go on `runout`, played out one by one.
    fn ways(s: &Solver, from: &[PathStep], me: usize, hand: &str, runout: &[Card]) -> Vec<Way> {
        let dead = [&cards(hand)[..], runout].concat();
        let mut found = Vec::new();
        let mut open = vec![(from.to_vec(), Vec::new(), 1.0)];
        while let Some((path, steps, chance)) = open.pop() {
            let node = s.walk_path(&path).unwrap().node_idx as usize;
            let node = &s.spot.tree.nodes[node];
            let dealt = steps.iter().filter(|s: &&Option<u8>| s.is_none()).count();
            let mut on = |step: PathStep, code: Option<u8>, share: f64| {
                if share > 0.0 {
                    let path = [&path[..], &[step]].concat();
                    let steps = [&steps[..], &[code]].concat();
                    open.push((path, steps, chance * share));
                }
            };
            match node.kind {
                KIND_CHANCE => {
                    let card = card_to_string(runout[dealt]);
                    on(PathStep::Card { card }, None, 1.0);
                }
                KIND_ACTION => {
                    let shares = shares(s, &path, me, hand, &dead);
                    for (index, &share) in shares.iter().enumerate() {
                        on(PathStep::Action { index }, Some(index as u8), share);
                    }
                }
                _ => found.push(Way {
                    river: dealt == runout.len(),
                    put: node.put[me],
                    steps,
                    chance,
                }),
            }
        }
        found
    }

    /// Checks some runouts of a map against every way they can go.
    fn check(s: &mut Solver, at: &str, me: usize, hand: &str, some: usize) {
        let at = path(at);
        let map = s.hand_runouts(&at, me, hand).unwrap();
        let here = s.node_view(&at).unwrap();
        assert_eq!((map.starting_put, map.pot), (here.put[me], here.pot));
        let runouts = map.runouts();
        for runout in runouts.iter().step_by(runouts.len() / some + 1) {
            let k = map.at(runout);
            let ways = ways(s, &at, me, hand, &cards(runout));
            let sum = |f: &dyn Fn(&Way) -> f64| ways.iter().map(|w| w.chance * f(w)).sum::<f64>();
            let near = |what: &str, is: Option<f64>, want: f64, unit: f64| {
                let is = is.unwrap();
                let said = format!("{hand} on {runout}: {what} is {is}, want {want}");
                assert!((is - want).abs() < 0.51 * unit + 1e-5, "{said}");
            };
            assert!((sum(&|_| 1.0) - 1.0).abs() < 1e-5);
            near("put in", map.put_in[k], sum(&|w| w.put), 1e-3);
            let added = sum(&|w| w.put) - map.starting_put;
            near("added", map.added_put_in[k], added, 1e-3);
            let river = sum(&|w| w.river as u8 as f64);
            near("river", map.river_prob[k], river, 1e-4);
            let line = map.line(runout);
            let way = ways.iter().find(|w| w.steps == line.steps).unwrap();
            near("line", map.line_prob[k], way.chance, 1e-4);
        }
    }

    #[test]
    fn agrees_with_every_line_played_out_one_by_one() {
        for storage in [Storage::F32, Storage::Compressed] {
            let mut s = flop("Ks8h4d", storage, 15);
            // a flop decision, the other player's, the turn to come, a turn decision
            check(&mut s, "", 0, "AhKh", 4);
            check(&mut s, "0", 0, "6s5s", 4);
            check(&mut s, "0", 1, "QdJd", 4);
            check(&mut s, "0 1 1", 1, "AsAc", 8);
            check(&mut s, "0 0 2c", 0, "Ad8d", 12);
            check(&mut s, "0 0 2c 0", 0, "JsTs", 12);
            check(&mut s, "0 1 1 Qs", 1, "KdJd", 46);
        }
    }

    /// The line is what the legend says it is: at every step the action taken
    /// most, but for a fold of the other player that would keep a card in.
    #[test]
    fn each_step_of_a_line_is_the_one_taken_most() {
        let mut s = flop("Ks8h4d", Storage::Compressed, 15);
        for (me, hand) in [(0, "AhKh"), (0, "6s5s"), (1, "QdJd"), (1, "7h7c")] {
            let map = s.hand_runouts(&[], me, hand).unwrap();
            for runout in map.runouts().iter().step_by(97) {
                let runout_cards = cards(runout);
                let dead = [&cards(hand)[..], &runout_cards].concat();
                let (mut at, mut dealt) = (Vec::new(), runout_cards.iter());
                for step in &map.line(runout).steps {
                    let Some(a) = step.map(usize::from) else {
                        let card = card_to_string(*dealt.next().unwrap());
                        at.push(PathStep::Card { card });
                        continue;
                    };
                    let idx = s.walk_path(&at).unwrap().node_idx;
                    let node = &s.spot.tree.nodes[idx as usize];
                    let kinds = s.action_views(idx);
                    // while a card is to come the other player stays in
                    let stays = node.player as usize != me && node.street < 2;
                    let shares = shares(&s, &at, me, hand, &dead);
                    let most = (shares.iter().zip(&kinds))
                        .filter(|(_, x)| !(stays && x.kind == "fold"))
                        .fold(0f64, |most, (&share, _)| most.max(share));
                    assert!(shares[a] >= most * 0.999, "{hand} {runout}: {at:?} {a}");
                    assert!(!(stays && kinds[a].kind == "fold") || most == 0.0, "{at:?}");
                    at.push(PathStep::Action { index: a });
                }
                let end = s.walk_path(&at).unwrap().node_idx as usize;
                let end = s.spot.tree.nodes[end].kind;
                assert!(end != KIND_ACTION && end != KIND_CHANCE);
            }
        }
    }

    /// The same cards with spades and clubs the other way around.
    fn swap(cards: &str) -> String {
        let swap = |c| match c {
            's' => 'c',
            'c' => 's',
            c => c,
        };
        cards.chars().map(swap).collect()
    }

    /// Whether two maps say the same of a runout, `at` in one and `other` in
    /// the other, but for the rounding.
    fn alike(x: &HandRunoutsView, at: &str, y: &HandRunoutsView, other: &str) -> bool {
        let (a, b) = (x.at(at), y.at(other));
        let near = |x: &[Option<f64>], y: &[Option<f64>], unit: f64| {
            (x[a].unwrap() - y[b].unwrap()).abs() < 1.01 * unit
        };
        x.line(at).label == y.line(other).label
            && near(&x.line_prob, &y.line_prob, 1e-4)
            && near(&x.river_prob, &y.river_prob, 1e-4)
            && near(&x.put_in, &y.put_in, 1e-3)
    }

    /// Of the runouts that differ by their suits alone CFR solves one and
    /// leaves the others for later. They must come out filled in, as that one.
    #[test]
    fn runouts_alike_but_for_the_suits_get_the_same_answers() {
        for storage in [Storage::F32, Storage::Compressed] {
            // clubs, diamonds and spades are alike here; clubs are solved
            let mut s = flop("Kh9h5h", storage, 15);
            assert!(s.is_sym_dirty(), "the twins wait for the map to fill them");
            let spades = s.hand_runouts(&path("0"), 0, "AsKs").unwrap();
            let clubs = s.hand_runouts(&path("0"), 0, "AcKc").unwrap();
            for runout in spades.runouts() {
                assert!(alike(&spades, &runout, &clubs, &swap(&runout)), "{runout}");
            }
            assert!(spades.legend.len() > 3, "one line would show nothing");
        }
    }

    /// A solve of every single card says the same. After a few rounds: the
    /// rounding of the two grows until they are two solves of their own (so
    /// do two that start with a weight a millionth apart).
    #[test]
    fn a_solve_card_by_card_has_the_same_map() {
        let mut short = flop("Kh9h5h", Storage::F32, 6);
        let mut full = flop("Kh9h5h", Storage::F32, 0);
        full.use_isomorphism = false;
        for _ in 0..6 {
            full.iterate();
        }
        for (me, hand) in [(0, "AsKs"), (1, "QdJd")] {
            let one = short.hand_runouts(&path("0"), me, hand).unwrap();
            let all = full.hand_runouts(&path("0"), me, hand).unwrap();
            for runout in one.runouts() {
                assert!(alike(&one, &runout, &all, &runout), "{hand} {runout}");
            }
        }
    }

    /// What `Plan` relies on, for trees with sizes of all kinds.
    #[test]
    fn every_river_card_has_the_betting_of_the_first() {
        let menu = |bet: &str, raise: &str, donk: &str| StreetSizing {
            bet: parse_sizes(bet).unwrap(),
            raise: parse_sizes(raise).unwrap(),
            donk: parse_sizes(donk).unwrap(),
        };
        for single_action_rows in [None, Some(true)] {
            let spot = Spot::new(SpotConfig {
                board: "Ks8h4d".into(),
                range_oop: "AK,88,A8s".into(),
                range_ip: "AA,KQ,77,T9s,65s".into(),
                tree: TreeConfig {
                    starting_pot: 10.0,
                    effective_stack: 45.0,
                    oop: [
                        menu("50", "60", ""),
                        menu("", "3x", "40"),
                        menu("33,75", "60", ""),
                    ],
                    ip: [
                        menu("50", "60", ""),
                        menu("75", "", ""),
                        menu("60,a", "50,a", ""),
                    ],
                    single_action_rows,
                    ..Default::default()
                },
            });
            let s = Solver::with_storage(Arc::new(spot.unwrap()), Storage::Compressed);
            for me in 0..2 {
                let sweep = Sweep::new(&s, me, 0, s.spot.hands[me][0].mask);
                let mut different = Vec::new();
                for node in &s.spot.tree.nodes {
                    if node.kind != KIND_CHANCE || node.street != 2 || s.action_free_runout(node) {
                        continue;
                    }
                    let mut plans = (0..52)
                        .map(|c| sweep.child(node, c))
                        .filter(|&root| root != SENTINEL)
                        .map(|root| sweep.plan(root));
                    let first = plans.next().unwrap();
                    assert_eq!(plans.filter(|plan| *plan == first).count(), 48);
                    if !different.contains(&first) {
                        different.push(first);
                    }
                }
                assert!(different.len() > 5, "only {} plans", different.len());
            }
        }
    }

    /// The part of a range and its weight: of every kind of strategy, for any
    /// number of hands, and with the code of every processor.
    #[test]
    fn a_part_weighs_what_its_hands_do() {
        // of all sizes, so that the order they are added up in shows
        let size = |i: usize| (i * 7919 % 1009) as f32 * 10f32.powi(-((i * 5 % 17) as i32));
        // eight sums side by side, then one after another
        let weigh = |v: &[f32]| {
            let sum = |of: &mut dyn Iterator<Item = f64>| of.fold(0f64, |sum, x| sum + x);
            let (whole, rest) = v.split_at(v.len() / 8 * 8);
            let lane = |l: usize| sum(&mut whole.iter().skip(l).step_by(8).map(|&x| x as f64));
            sum(&mut rest.iter().map(|&x| x as f64)) + sum(&mut (0..8).map(lane))
        };
        for n in 1..70 {
            let v: Vec<f32> = (0..n).map(size).collect();
            // every seventh hand never gathered anything
            let some = |i: usize| i % n % 7 != 3;
            let gathered = |i| if some(i) { size(i + 5) - 1e-3 } else { -1.0 };
            let x: Vec<f32> = (0..3 * n).map(gathered).collect();
            let count = |i| if some(i) { i * 40503 % 977 } else { 0 };
            let q: Vec<u16> = (0..3 * n).map(|i| count(i) as u16).collect();
            for rows in [Rows::One, Rows::Lock(&x), Rows::F32(&x), Rows::U16(&q)] {
                let [mut sums, mut any] = [vec![0.0; n], vec![0.0; n]];
                rows.add_up(&mut sums);
                rows.add_up_any(&mut any);
                assert_eq!(sums, any);
                let theirs = Theirs {
                    rows,
                    ahead: None,
                    sums,
                    even: 0.25,
                };
                for a in 0..3 {
                    let share = |of: [f32; 3], none: f32| match of[0] + of[1] + of[2] {
                        sum if sum > none => of[a] / sum,
                        _ => 0.25,
                    };
                    let plain = |i: usize| match rows {
                        Rows::One => v[i],
                        Rows::Lock(x) => v[i] * x[a * n + i],
                        Rows::F32(x) => {
                            v[i] * share([0, 1, 2].map(|b| x[b * n + i].max(0.0)), 1e-12)
                        }
                        Rows::U16(q) => v[i] * share([0, 1, 2].map(|b| q[b * n + i] as f32), 0.0),
                    };
                    let plain: Vec<f32> = (0..n).map(plain).collect();
                    let [mut out, mut any] = [vec![9.0; n], vec![9.0; n]];
                    let weight = theirs.part(a, &v, &mut out);
                    assert_eq!(weight.to_bits(), theirs.part_any(a, &v, &mut any).to_bits());
                    assert_eq!((&out, &any), (&plain, &plain), "{n} hands");
                    assert_eq!(weight.to_bits(), weigh(&plain).to_bits(), "{n} hands");
                }
            }
        }
    }

    #[test]
    fn follows_the_locks() {
        let mut s = flop("Kh9h5h", Storage::Compressed, 10);
        let mut lock = |at: &str, freqs: &[f32]| {
            let mode = LockMode::Range {
                freqs: freqs.to_vec(),
            };
            s.lock_node(&path(at), mode, String::new()).unwrap();
        };
        // after two checks the first player always bets a 2, and is let through
        lock("0 0 2d", &[0.0, 1.0]);
        lock("0 0 2d 1", &[1.0, 0.0, 0.0]);
        // set on diamonds: clubs and spades are the same card to the solve
        let map = s.hand_runouts(&path("0 0"), 0, "AsKs").unwrap();
        for turn in ["2c", "2d", "2s"] {
            for river in ["7c", "Jh"] {
                let runout = format!("{turn}{river}");
                assert_eq!(map.line(&runout).label, "Bet 50% · Fold");
                assert_eq!(map.line(&runout).kind, "bet");
                let k = map.at(&runout);
                assert_eq!(
                    (map.line_prob[k], map.river_prob[k]),
                    (Some(1.0), Some(0.0))
                );
                assert_eq!(
                    (map.put_in[k], map.added_put_in[k]),
                    (Some(10.0), Some(5.0))
                );
            }
        }
        assert!(map.river_prob[map.at("3d7c")].unwrap() > 0.0);
        check(&mut s, "0 0", 0, "AsKs", 8);
        check(&mut s, "0 0", 1, "QsJs", 8);
    }

    #[test]
    fn an_unsolved_spot_is_played_evenly_as_browse_shows_it() {
        for storage in [Storage::F32, Storage::Compressed] {
            let mut s = flop("Kh9h5h", storage, 0);
            let map = s.hand_runouts(&[], 0, "AsKs").unwrap();
            assert_eq!(map.legend.len(), 1, "every runout is played alike");
            assert_eq!(
                map.legend[0].label,
                "Check · Check | Check · Check | Check · Check"
            );
            assert_eq!(map.line_prob[1], Some((0.5f64.powi(6) * 1e4).round() / 1e4));
            check(&mut s, "", 0, "AsKs", 4);
        }
    }

    #[test]
    fn a_card_comes_once_and_never_out_of_the_hand() {
        let mut s = flop("Ks8h4d", Storage::Compressed, 3);
        let map = s.hand_runouts(&path("0"), 0, "KhAh").unwrap();
        assert_eq!((map.hand.as_str(), map.player), ("AhKh", 0));
        assert_eq!((map.streets_left, map.cards.len()), (2, 47));
        assert_eq!(map.board, ["Ks", "8h", "4d"]);
        assert_eq!(map.cards[..5], ["As", "Ad", "Ac", "Kd", "Kc"]);
        assert_eq!((map.starting_put, map.pot), (5.0, 10.0));
        let lists = [
            &map.line_prob,
            &map.river_prob,
            &map.put_in,
            &map.added_put_in,
        ];
        assert!(lists.iter().all(|x| x.len() == 47 * 47));
        for (k, line) in map.line_idx.iter().enumerate() {
            assert_eq!(line.is_none(), k / 47 == k % 47, "no card comes twice");
            assert!(lists.iter().all(|x| x[k].is_some() == line.is_some()));
        }
        let all: u32 = map.legend.iter().map(|l| l.runouts).sum();
        assert_eq!(all, 47 * 46);
        assert!(map
            .legend
            .is_sorted_by_key(|l| std::cmp::Reverse(l.runouts)));

        // the turn is on the table: one row, without that card
        let map = s.hand_runouts(&path("0 0 Qd"), 1, "QsJs").unwrap();
        assert_eq!((map.streets_left, map.cards.len()), (1, 46));
        assert_eq!(map.board, ["Ks", "8h", "4d", "Qd"]);
        assert_eq!(map.line_idx.len(), 46);
        assert!(map.line_idx.iter().all(Option::is_some));
        for gone in ["Ks", "8h", "4d", "Qd", "Qs", "Js"] {
            assert!(!map.cards.contains(&gone.to_string()), "{gone}");
        }
    }

    #[test]
    fn says_why_there_is_no_map() {
        let mut s = flop("Ks8h4d", Storage::Compressed, 0);
        let mut no = |at: &str, player, hand: &str, why: &str| {
            let said = s.hand_runouts(&path(at), player, hand).unwrap_err();
            assert!(said.contains(why), "{at} {hand}: {said}");
        };
        no("0 0 Qd 0 0 2c", 0, "AhKh", "the river is already dealt");
        no("0 0 Qd 0 0 2c 0 0", 0, "AhKh", "the river is already dealt");
        no("0 1 0", 0, "AhKh", "the hand is over");
        no("", 2, "AhKh", "player must be 0");
        no("", 0, "AsAh", "AsAh is not in this player's range");
        no("", 0, "KsQs", "Ks is on the board");
        no("0 0 Ah", 0, "AhKh", "Ah is on the board");
        no("", 0, "Ah", "two cards");
        no("", 0, "AhKhQh", "two cards");
        no("", 0, "AhAh", "duplicate card");
        no("", 0, "AhXx", "invalid");
        no("7", 0, "AhKh", "out of range");
    }

    #[test]
    fn nobody_to_play_against_leaves_the_cells_empty() {
        let mut s = flop("Ks8h4d", Storage::Compressed, 3);
        let freqs = vec![1.0, 0.0];
        s.lock_node(&path("0"), LockMode::Range { freqs }, String::new())
            .unwrap();
        // the second player never bets after a check: no hand of theirs is here
        let map = s.hand_runouts(&path("0 1"), 0, "AhKh").unwrap();
        assert!(map.legend.is_empty());
        assert!(map.line_idx.iter().all(Option::is_none));
        assert!(map.put_in.iter().all(Option::is_none));
        // a hand of that player still has its map, at a reach of 0
        let map = s.hand_runouts(&path("0 1"), 1, "QdJd").unwrap();
        assert_eq!(map.reach_prob, 0.0);
        assert!(!map.legend.is_empty());
    }

    #[test]
    fn all_in_leaves_nothing_to_decide() {
        let mut s = flop("Ks8h4d", Storage::Compressed, 1);
        let mut at = Vec::new();
        loop {
            let view = s.node_view(&at).unwrap();
            let last = view.actions.len() - 1;
            at.push(PathStep::Action { index: last });
            if view.actions[last].kind == "call" {
                break;
            }
        }
        let map = s.hand_runouts(&at, 1, "KhQh").unwrap();
        assert_eq!((map.streets_left, map.legend.len()), (2, 1));
        let line = &map.legend[0];
        assert_eq!(
            (line.label.as_str(), line.kind),
            ("No more betting", "none")
        );
        assert_eq!(line.steps, [None, None]);
        assert_eq!((map.starting_put, map.pot), (25.0, 50.0));
        assert_eq!(
            (map.line_prob[1], map.river_prob[1]),
            (Some(1.0), Some(1.0))
        );
        assert_eq!(
            (map.put_in[1], map.added_put_in[1]),
            (Some(25.0), Some(0.0))
        );
    }

    #[test]
    fn turn_root_river_root_and_monotone_nested_lock() {
        // 1. 4-card turn-root spot: streets_left == 1, 46 remaining river cards
        let mut turn = flop("Ks8h4d2c", Storage::Compressed, 4);
        let map = turn.hand_runouts(&[], 0, "AhKh").unwrap();
        assert_eq!(map.streets_left, 1);
        assert_eq!(map.cards.len(), 46);
        assert_eq!(map.line_idx.len(), 46);
        assert!(map.line_idx.iter().all(Option::is_some));

        // 2. 5-card river-root spot: no cards left to come -> clean Err
        let mut river = flop("Ks8h4d2c7s", Storage::Compressed, 4);
        assert!(river.hand_runouts(&[], 0, "AhKh").is_err());

        // 3. Monotone flop with nested river lock: lock applies cleanly on twin rivers
        let mut mono = flop("Kh9h5h", Storage::Compressed, 4);
        let mode = LockMode::Range {
            freqs: vec![0.0, 1.0],
        };
        mono.lock_node(&path("0 0 2d 0 0 3c"), mode, String::new())
            .unwrap();
        let map = mono.hand_runouts(&path("0 0 2d 0 0"), 0, "AsKs").unwrap();
        assert_eq!(map.streets_left, 1);
        for river in ["3c", "3s"] {
            // path("0 0 2d 0 0") is the river chance node, so steps[0] is None (card)
            // and steps[1] is OOP's locked river bet (action 1)
            assert_eq!(map.line(river).steps.get(1).copied().flatten(), Some(1));
            assert!(map.line(river).label.starts_with("Bet"));
        }
    }

    /// How long a map takes on the bench flop, over every 29th hand:
    /// `cargo test --release -p solver --lib hand_runouts::tests::speed -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement, not a check"]
    fn speed() {
        let mut spot: SpotConfig =
            serde_json::from_str(include_str!("../../../bench_spot.json")).unwrap();
        spot.board = "Ks7h2d".into();
        let spot = Arc::new(Spot::new(spot).unwrap());
        let mut s = Solver::with_storage(spot.clone(), Storage::Compressed);
        for _ in 0..10 {
            s.iterate();
        }
        println!("{} threads", rayon::current_num_threads());
        for (at, me) in [
            ("", 0),
            ("0", 0),
            ("0", 1),
            ("0 1", 0),
            ("0 1 1", 1),
            ("0 1 1 5c", 1),
        ] {
            let mut ms = Vec::new();
            for hand in spot.hands[me].iter().step_by(29).cycle().take(40) {
                let start = std::time::Instant::now();
                let hand = combo_to_string(hand.c1, hand.c2);
                if s.hand_runouts(&path(at), me, &hand).is_ok() {
                    ms.push(start.elapsed().as_secs_f64() * 1e3);
                }
            }
            let mean = ms.iter().sum::<f64>() / ms.len() as f64;
            let least = ms.iter().fold(f64::MAX, |a, &b| a.min(b));
            let most = ms.iter().fold(0f64, |a, &b| a.max(b));
            let n = ms.len();
            println!("after {at:?}, player {me}: {mean:.1} ms [{least:.1}..{most:.1}], {n} maps");
        }
    }
}
