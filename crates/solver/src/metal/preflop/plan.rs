//! A preflop game laid out for the Metal engine: its nodes, reach and value
//! blocks, and for every seat the work of one pass over the tree.
//!
//! This file belongs to the module `preflop`, whose private tables it reads;
//! it holds nothing of Metal.
//!
//! - A reach block is one seat's weights on the 169 classes. The seats' at the
//!   root come first, then one per edge of the tree: the range of the seat
//!   that acts, after that action. `sources` says which block a seat has at a
//!   node.
//! - A value block is the traverser's value of a node, per class. Terminals
//!   keep theirs, action nodes share two scratch areas by the parity of their
//!   depth.
//! - In a game for chips a seat that has folded has lost what it put in,
//!   whatever the others do. A seat's lists therefore end where it folds. With
//!   payouts or a side game it can matter who wins: every seat then sees the
//!   whole tree, as on the processor (`PreflopSolver::settled`).
//! - With payouts a seat's value is still linear in its chances of the pots.
//!   What a pot is worth to it then depends on who takes the others, by their
//!   ranges: a `Prize` works that out before the seat's pots are priced.

use super::{
    balanced_family,
    equity::{class_prob, TieTable, NUM_CLASSES},
    icm::IcmFlat,
    leaf3::{MAX_CORRECTION, META},
    multiway::{CoupledDeck, SAMPLES},
    seven_deuce::Decided,
    three_way::{ThreeWay, DIRECTIONS},
    PNode, PreflopSolver, KIND_ACTION, KIND_POT_SHARE,
};

pub(crate) const NONE: u32 = u32::MAX;
/// Set in a value block's number: in `kid_slots` where the seat that acts
/// folds, in a `Leaf` where the seat has no pot to win.
pub(crate) const FOLDED: u32 = 1 << 31;

/// Choices a decision can have at most: the kernels keep a number for each of
/// them in arrays of this length (`MOST` there).
pub(crate) const MOST_CHOICES: usize = 32;

/// Why the kernels cannot take a game with so many choices at one of its
/// decisions, if they cannot.
pub(crate) fn refused(choices: usize) -> Option<&'static str> {
    (choices > MOST_CHOICES).then_some("a decision has more than 32 choices")
}

/// Entries of a work list: (first, count).
pub(crate) type Span = (u32, u32);

/// `Node` in kernels.metal. Terminals only have a `slot`.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Node {
    /// Where its regrets and sums start.
    pub off: u32,
    /// Its first edge.
    pub kids: u32,
    /// Where the strategy it is forced to play starts.
    pub forced: u32,
    /// Its value block.
    pub slot: u32,
    /// The reach block of the seat that acts, as that seat knows it.
    pub mine: u32,
    /// What the seat that acts has put in.
    pub paid: f32,
    pub actor: u8,
    pub actions: u8,
    /// Where its strategy comes from: `LEARNS`, `SUMS` or `FORCED`.
    pub source: u8,
    /// Its seat is frozen: the sums are its play and stay as they are.
    pub frozen: u8,
}

pub(crate) const LEARNS: u8 = 0;
pub(crate) const SUMS: u8 = 1;
pub(crate) const FORCED: u8 = 2;

/// One pot a seat can win: `Item` in kernels.metal.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct Item {
    pub node: u32,
    /// The seats that can win it.
    pub mask: u32,
    /// How much of its equity the seat realizes.
    pub weight: f32,
    /// What the whole pot is worth to it.
    pub amount: f32,
}

/// A terminal as a seat sees it: `Leaf` in kernels.metal.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct Leaf {
    pub node: u32,
    pub slot: u32,
    /// Its block of flop corrections, or `NONE`.
    pub corr: u32,
    /// What the seat loses with a hand that wins nothing.
    pub cost: f32,
    /// What a correction of 1 is worth: the whole pot.
    pub chips: f32,
}

/// The ways a terminal of a game with payouts or a side game can end (icm.rs):
/// `Term` in
/// kernels.metal. Spans of `masks` (the seats that can win each pot) and of
/// `winners`, then those of the all-in a flop can turn into, empty elsewhere.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Term {
    pub node: u32,
    pub live: u32,
    pub pots: [u32; 2],
    pub ends: [u32; 2],
    pub all_in_pots: [u32; 2],
    pub all_in_ends: [u32; 2],
    /// How often it turns into that all-in.
    pub weight: f32,
    /// 1 where there are no side pots.
    pub single: u32,
}

/// A terminal whose money a seat has to work out: `Prize` in kernels.metal.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Prize {
    pub term: u32,
    pub leaf: u32,
    /// Its pots start here in `prize_items`.
    pub items: u32,
    /// In the all-in the flop can turn into: what the seat adds, and the flop's
    /// pot, as parts of all it can win.
    pub commit: f32,
    pub pot: f32,
    /// For a seat that has folded: what it is worth to it that the two who are
    /// all in split.
    pub split: f32,
    /// 1 where it matters to the seat which of the others win.
    pub odds: u32,
    /// The pot before rake over the one after it: a flop correction is a share
    /// of the first.
    pub gross: f32,
    /// The same where the pot's price is a share of the pot before rake too
    /// (`Realization::Calibrated`), else 1.
    pub share_of: f32,
}

/// The prize for 7-2 at a terminal (preflop/seven_deuce.rs): `Seven` in
/// seven_deuce.metal. All 0 where there is none.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Seven {
    /// The seats that can win it, and those that pay when another one does.
    pub live: u32,
    pub payers: u32,
    /// 1 at a flop with chips behind, which goes by these numbers (`FlopPlay`).
    pub flop: u32,
    pub lift: f32,
    pub learned: f32,
    pub extra: f32,
    pub slope: f32,
    /// The blocks of flop corrections of the first three in `live`, or `NONE`.
    pub corr: [u32; 3],
}

/// How a pot is priced. The GPU starts on them in this order and works on as
/// many side by side as it has room for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Price {
    /// Two opponents, by the short form of the table that deals all three hands
    /// from one deck. First, because a few of these pots take as long as
    /// hundreds: at the end the rest of the GPU would wait for them.
    Exact,
    /// The only pot of two players.
    HeadsUp(Realization),
    /// The chances against each opponent multiplied: side pots of one or two
    /// players, and pots of more in games from before the coupled deck. `alone`:
    /// only one opponent is left, and the seat's cards rule out hands of it.
    Product { alone: bool },
    /// The coupled deck, by the number of opponents (2 to 8).
    Deck(u8),
    /// Not a pot: what it is worth beyond half a win and half a loss that two
    /// players who are all in split.
    Split,
}

/// How a pot of two turns equity into a share: `g.mode` in the kernel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Realization {
    /// The seat's weight times its equity, never more than the pot.
    Weighted,
    /// The calibrated fit, of the pot before rake.
    Calibrated,
    /// Between the raw equity and the share for the seat's position.
    Balanced,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Group {
    pub price: Price,
    /// Which of its terminal's pots this is, counting those the seat can win.
    /// The first writes the value, the others add to it.
    pub rank: u8,
    pub span: Span,
}

/// One level of the tree, for one traverser.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Level {
    /// Where the traverser acts, and where another seat does.
    pub own: Span,
    pub sum: Span,
}

/// Reach blocks: a list of them and, with prizes, the ones a prize depends on
/// (`Plan::asked`) in fours (`lists[4 * k..4 * k + 4]`), and the ones with a
/// row in the table of splits (`Plan::tie_rows`).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Blocks {
    pub list: Span,
    pub fours: Span,
    pub ties: Span,
}

#[derive(Default)]
pub(crate) struct SeatPlan {
    /// By rank: the pots of one rank belong to different terminals.
    pub groups: Vec<Group>,
    pub leaves: Span,
    /// With payouts or a side game: the terminals whose money depends on the
    /// others' ranges, and those that one look is enough for.
    pub prizes: Span,
    pub settled: Span,
    /// The deepest first.
    pub levels: Vec<Level>,
    /// The seat's own reach blocks, but for the root's.
    pub blocks: Blocks,
}

/// The trust dial of HERO mode (rnr.rs). A seat with a model is the player in
/// it with chance `trust`, and one who learns otherwise. In the plan the seat
/// is the one who learns; the others see the mixture of both. Its arenas come
/// behind the game's own and its reach blocks behind the ones the others see,
/// both in the order of the tree.
pub(crate) struct Trust {
    pub trust: f32,
    pub hero: usize,
    pub seats: Vec<usize>,
    /// Their action nodes.
    pub actions: Span,
    /// All nodes with these seats as the players in their models.
    pub as_read: Vec<Node>,
    /// The reaches of those, one block for each of the learners'.
    pub reads: Vec<f32>,
    /// The learners' arenas now.
    pub regrets: Vec<f32>,
    pub sums: Vec<f32>,
}

#[derive(Default)]
pub(crate) struct Plan {
    pub seats: usize,
    pub nodes: Vec<Node>,
    /// Reach block of seat q at node i: `sources[i * seats + q]`.
    pub sources: Vec<u32>,
    pub reach_blocks: usize,
    pub value_blocks: usize,
    /// Value block of the node each edge leads to.
    pub kid_slots: Vec<u32>,
    pub forced: Vec<f32>,
    /// Lists of nodes and reach blocks, which the spans point into.
    pub lists: Vec<u32>,
    pub items: Vec<Item>,
    pub leaves: Vec<Leaf>,
    pub terms: Vec<Term>,
    pub prizes: Vec<Prize>,
    pub prize_items: Vec<u32>,
    pub masks: Vec<u32>,
    /// The winner of pot k in bits 4k to 4k + 3, one entry per way to end.
    pub winners: Vec<u32>,
    /// What each way is worth to each seat: `changes[way * seats + q]`.
    pub changes: Vec<f32>,
    /// All action nodes.
    pub actions: Span,
    /// The seats' reach blocks at the root.
    pub roots: Blocks,
    /// Action nodes by how often their seat has acted before, then by seat.
    pub down: Vec<Vec<Span>>,
    pub by_seat: Vec<SeatPlan>,
    pub trust: Option<Trust>,
    /// Blocks of flop corrections: the heads-up net's, then the other's.
    pub corrections: usize,
    /// With payouts or a side game, of each reach block: whether what a seat
    /// gets depends on how it does against another range.
    pub asked: Vec<bool>,
    /// Where split pots count: the row of each reach block among those whose
    /// chances to split a folded seat asks for (NONE for the others), and how
    /// many there are. A small part of all blocks.
    pub tie_rows: Vec<u32>,
    pub ties: usize,
    /// With a prize for 7-2: the one at each terminal, in the order of their
    /// value blocks, and under a trust dial, for each edge, the block of the
    /// seat's own reach among the learners' (`Trust::reads` has them alike).
    pub sevens: Vec<Seven>,
    pub own_rows: Vec<u32>,
}

impl Plan {
    pub fn new(s: &PreflopSolver) -> Result<Plan, String> {
        let choices = s.nodes.iter().map(|nd| nd.actions.len()).max();
        if let Some(why) = refused(choices.unwrap_or(0)) {
            return Err(why.into());
        }
        let (n, seats) = (s.nodes.len(), s.n);
        let edges = s.children.len();
        // Everything is addressed in 32 bits, and the top bit of a value
        // block's number is taken.
        if s.arena_len > u32::MAX as usize
            || (edges + seats).max(n) * NUM_CLASSES > u32::MAX as usize
        {
            return Err("the game is too big for the GPU engine's 32-bit addresses".into());
        }
        let flat = match &s.icm {
            Some(tables) => Some(tables.flat(s).ok_or("an all-in has more than eight pots")?),
            None => None,
        };
        // Whether a seat that folds is done with the hand.
        let chips = !s.pays_beyond_chips();
        let mut plan = Plan {
            seats,
            sources: vec![0; n * seats],
            reach_blocks: seats + edges,
            kid_slots: vec![0; edges],
            ..Plan::default()
        };
        for (q, block) in plan.sources[..seats].iter_mut().enumerate() {
            *block = q as u32;
        }

        // Parents come before their children in the tree's order.
        let mut depth = vec![0u32; n];
        let mut turn = vec![0u8; n]; // how often the actor has acted before
        let mut turn_of_block = vec![0u8; plan.reach_blocks];
        for (i, nd) in s.nodes.iter().enumerate() {
            if nd.kind != KIND_ACTION {
                continue;
            }
            let actor = nd.actor as usize;
            turn[i] = turn_of_block[plan.sources[i * seats + actor] as usize];
            for a in 0..nd.actions.len() {
                let edge = nd.child_start as usize + a;
                let child = s.children[edge] as usize;
                depth[child] = depth[i] + 1;
                plan.sources
                    .copy_within(i * seats..(i + 1) * seats, child * seats);
                plan.sources[child * seats + actor] = (seats + edge) as u32;
                turn_of_block[seats + edge] = turn[i] + 1;
            }
        }

        // value blocks: the root, the terminals, two scratch areas
        let deepest = depth.iter().copied().max().unwrap_or(0) as usize;
        let mut widths = vec![0u32; deepest + 1];
        let mut slots = vec![0u32; n];
        let mut next = 1u32;
        for (i, nd) in s.nodes.iter().enumerate().skip(1) {
            if nd.kind == KIND_ACTION {
                slots[i] = widths[depth[i] as usize];
                widths[depth[i] as usize] += 1;
            } else {
                slots[i] = next;
                next += 1;
            }
        }
        let widest = |parity: usize| widths.iter().skip(parity).step_by(2).copied().max();
        let area = [next, next + widest(0).unwrap_or(0)];
        plan.value_blocks = (area[1] + widest(1).unwrap_or(0)) as usize;
        for (i, nd) in s.nodes.iter().enumerate().skip(1) {
            if nd.kind == KIND_ACTION {
                slots[i] += area[depth[i] as usize % 2];
            }
        }

        plan.add_nodes(s, &slots, chips);
        plan.add_trust(s)?;
        let mut acting: Vec<u32> = (0..n as u32)
            .filter(|&i| s.nodes[i as usize].kind == KIND_ACTION)
            .collect();
        plan.add_down(s, &mut acting, &turn);
        if let Some(flat) = &flat {
            plan.add_asked(s, flat);
            plan.add_ties(s, flat);
        }
        plan.roots = plan.blocks(0..seats as u32);
        plan.add_seats(s, &mut acting, &depth, deepest, chips);
        if let Some(flat) = &flat {
            plan.add_terms(s, flat);
        }
        for p in 0..seats {
            plan.add_leaves(s, p, flat.as_ref(), chips);
        }
        plan.add_sevens(s);
        Ok(plan)
    }

    fn list(&mut self, entries: impl IntoIterator<Item = u32>) -> Span {
        let from = self.lists.len();
        self.lists.extend(entries);
        (from as u32, (self.lists.len() - from) as u32)
    }

    fn blocks(&mut self, blocks: impl IntoIterator<Item = u32>) -> Blocks {
        let blocks: Vec<u32> = blocks.into_iter().collect();
        let list = self.list(blocks.iter().copied());
        if self.asked.is_empty() {
            return Blocks {
                list,
                ..Blocks::default()
            };
        }
        let asked: Vec<u32> = (blocks.iter().copied())
            .filter(|&b| self.asked[b as usize])
            .collect();
        let row = |b: &u32| self.tie_rows.get(*b as usize).copied().unwrap_or(NONE);
        let ties: Vec<u32> = (blocks.iter().copied())
            .filter(|b| row(b) != NONE)
            .collect();
        Blocks {
            list,
            fours: self.fours(&asked),
            ties: self.fours(&ties),
        }
    }

    /// The last four are filled up with the last block.
    fn fours(&mut self, blocks: &[u32]) -> Span {
        let Some(&last) = blocks.last() else {
            return Span::default();
        };
        self.lists.resize(self.lists.len().next_multiple_of(4), 0);
        let from = self.lists.len();
        self.lists.extend_from_slice(blocks);
        self.lists
            .resize(self.lists.len().next_multiple_of(4), last);
        (from as u32 / 4, (self.lists.len() - from) as u32 / 4)
    }

    fn add_nodes(&mut self, s: &PreflopSolver, slots: &[u32], chips: bool) {
        self.nodes = Vec::with_capacity(s.nodes.len());
        for (i, nd) in s.nodes.iter().enumerate() {
            let mut node = Node {
                slot: slots[i],
                kids: nd.child_start,
                ..Node::default()
            };
            if nd.kind == KIND_ACTION {
                let actor = nd.actor as usize;
                node.off = nd.data_off as u32;
                node.mine = self.sources[i * self.seats + actor];
                node.actor = nd.actor;
                node.actions = nd.actions.len() as u8;
                node.paid = nd.invested[actor] as f32;
                node.frozen = s.seat_frozen[actor] as u8;
                node.source = if s.seat_frozen[actor] { SUMS } else { LEARNS };
                if let Some(sigma) = s.forced_sigma(i) {
                    node.source = FORCED;
                    node.forced = self.forced.len() as u32;
                    self.forced.extend_from_slice(&sigma);
                }
                for a in 0..nd.actions.len() {
                    let edge = nd.child_start as usize + a;
                    let child = s.children[edge] as usize;
                    let folds = chips && s.nodes[child].live & (1 << actor) == 0;
                    self.kid_slots[edge] = slots[child] | if folds { FOLDED } else { 0 };
                }
            }
            self.nodes.push(node);
        }
    }

    fn add_trust(&mut self, s: &PreflopSolver) -> Result<(), String> {
        let Some((trust, hero)) = s.rnr_active() else {
            return Ok(());
        };
        let seats = s.trust_seats();
        let as_read = self.nodes.clone();
        let (mut nodes, mut reads, mut regrets) = (Vec::new(), Vec::new(), Vec::new());
        let main = arenas(s).0;
        // where a seat's own blocks are, for the edges it chooses
        let mut own = vec![NONE; self.kid_slots.len()];
        for (i, nd) in s.nodes.iter().enumerate() {
            if nd.kind != KIND_ACTION || !seats.contains(&(nd.actor as usize)) {
                continue;
            }
            nodes.push(i as u32);
            let node = &mut self.nodes[i];
            let edge = (node.mine as usize).checked_sub(self.seats);
            let before = edge.map(|edge| own[edge] as usize);
            if let Some(block) = before {
                node.mine = (self.reach_blocks + block) as u32;
            }
            node.off = (s.arena_len + reads.len()) as u32;
            node.frozen = 0;
            if !s.point_locks.contains_key(&(i as u32)) {
                node.source = LEARNS;
            }
            let sigma = s.average_strategy(i);
            regrets.extend_from_slice(&main[nd.data_off..nd.data_off + sigma.len()]);
            for (a, part) in sigma.chunks(NUM_CLASSES).enumerate() {
                own[nd.child_start as usize + a] = (reads.len() / NUM_CLASSES) as u32;
                for (h, x) in part.iter().enumerate() {
                    let reach = before.map_or(class_prob(h), |b| reads[b * NUM_CLASSES + h]);
                    reads.push(reach * x);
                }
            }
        }
        if s.arena_len + reads.len() > u32::MAX as usize
            || self.reach_blocks * NUM_CLASSES + reads.len() > u32::MAX as usize
        {
            return Err("the game is too big for the GPU engine's 32-bit addresses".into());
        }
        let mut sums = vec![0.0; reads.len()];
        let free = s.pf_free.as_deref();
        if let Some(f) = free.filter(|f| (f.hero, &f.seats) == (hero, &seats)) {
            // SAFETY: nobody writes while the caller holds the solver.
            unsafe {
                regrets.copy_from_slice(f.regrets.slice());
                sums.copy_from_slice(f.strat.slice());
            }
        }
        if s.seven_deuce.is_some() {
            self.own_rows = own;
        }
        self.trust = Some(Trust {
            trust,
            hero,
            seats,
            actions: self.list(nodes),
            as_read,
            reads,
            regrets,
            sums,
        });
        Ok(())
    }

    fn add_terms(&mut self, s: &PreflopSolver, flat: &IcmFlat) {
        self.masks = [&flat.masks[..], &flat.a_masks].concat();
        self.winners = [&flat.winners[..], &flat.a_winners].concat();
        self.changes = [&flat.values[..], &flat.a_values].concat();
        let span = |starts: &[u32], t: usize, after: usize| {
            [after as u32 + starts[t], starts[t + 1] - starts[t]]
        };
        for (t, &node) in flat.nodes.iter().enumerate() {
            self.terms.push(Term {
                node,
                live: s.nodes[node as usize].live,
                pots: span(&flat.pot_start, t, 0),
                ends: span(&flat.out_start, t, 0),
                all_in_pots: span(&flat.a_pot_start, t, flat.masks.len()),
                all_in_ends: span(&flat.a_out_start, t, flat.winners.len()),
                weight: flat.weight[t],
                single: (flat.kinds[t] == 1) as u32,
            });
        }
    }

    /// The ranges whose chances against others `prizes` (kernels.metal) asks
    /// for: of each two that a seat's prize depends on, the lower seat's.
    fn add_asked(&mut self, s: &PreflopSolver, flat: &IcmFlat) {
        self.asked = vec![false; self.reach_blocks];
        for (&node, &needs) in flat.nodes.iter().zip(&flat.needs_odds) {
            let node = node as usize;
            for p in (0..self.seats).filter(|p| needs >> p & 1 != 0) {
                let mut others = s.nodes[node].live & !(1 << p);
                while others.count_ones() > 1 {
                    let first = others.trailing_zeros() as usize;
                    self.asked[self.sources[node * self.seats + first] as usize] = true;
                    others &= others - 1;
                }
            }
        }
    }

    /// A row for every range whose chances to split `prizes` (kernels.metal)
    /// asks for: the first player's of two all in, where a folded seat has
    /// something to gain or lose by it.
    fn add_ties(&mut self, s: &PreflopSolver, flat: &IcmFlat) {
        if flat.split_terms.is_empty() {
            return;
        }
        self.tie_rows = vec![NONE; self.reach_blocks];
        for &t in &flat.split_terms {
            let (t, node) = (t as usize, flat.nodes[t as usize] as usize);
            let live = s.nodes[node].live;
            let split = &flat.split[t * self.seats..(t + 1) * self.seats];
            let asks = |(q, &x): (usize, &f32)| live & (1 << q) == 0 && x != 0.0;
            if split.iter().enumerate().any(asks) {
                let first = live.trailing_zeros() as usize;
                let row = &mut self.tie_rows[self.sources[node * self.seats + first] as usize];
                if *row == NONE {
                    *row = self.ties as u32;
                    self.ties += 1;
                }
            }
        }
    }

    fn add_sevens(&mut self, s: &PreflopSolver) {
        let Some(game) = &s.seven_deuce else {
            return;
        };
        let two = s.leaf_terminals().map_or(0, |(nodes, _, _)| nodes.len());
        let terminals = (0..s.nodes.len()).filter(|&i| s.nodes[i].kind != KIND_ACTION);
        let seven = |i: usize| {
            let Some(stake) = game.at(i) else {
                return Seven::default();
            };
            let mut corr = [NONE; 3];
            let players = (0..s.n).filter(|q| stake.live >> q & 1 != 0);
            for (corr, q) in corr.iter_mut().zip(players) {
                *corr = correction_block(s, i, q, two).unwrap_or(NONE);
            }
            Seven {
                live: stake.live,
                payers: stake.payers,
                flop: (stake.decided == Decided::Flop) as u32,
                lift: stake.flop.lift,
                learned: stake.flop.learned,
                extra: stake.flop.extra,
                slope: stake.flop.slope,
                corr,
            }
        };
        self.sevens = terminals.map(seven).collect();
    }

    fn add_down(&mut self, s: &PreflopSolver, acting: &mut [u32], turn: &[u8]) {
        let key = |&i: &u32| (turn[i as usize], s.nodes[i as usize].actor);
        acting.sort_by_key(key);
        self.actions = self.list(acting.iter().copied());
        for part in acting.chunk_by(|a, b| key(a).0 == key(b).0) {
            let before = self.down.last().and_then(|level| level.last());
            let mut at = before.map_or(self.actions.0, |&(first, count)| first + count);
            self.down.push(
                (0..s.n as u8)
                    .map(|q| {
                        let count = part.iter().filter(|i| key(i).1 == q).count() as u32;
                        at += count;
                        (at - count, count)
                    })
                    .collect(),
            );
        }
    }

    fn add_seats(
        &mut self,
        s: &PreflopSolver,
        acting: &mut [u32],
        depth: &[u32],
        deepest: usize,
        chips: bool,
    ) {
        let actor = |i: u32| s.nodes[i as usize].actor;
        acting.sort_by_key(|&i| (depth[i as usize], actor(i)));
        // where each level starts
        let from: Vec<usize> = (0..=deepest + 1)
            .map(|d| acting.partition_point(|&i| (depth[i as usize] as usize) < d))
            .collect();
        let base = self.list(acting.iter().copied()).0;
        let sees = |i: u32, p: usize| !chips || s.nodes[i as usize].live & (1 << p) != 0;
        let two = s.leaf_terminals().map_or(0, |(nodes, _, _)| nodes.len());
        let three = s.leaf3.as_ref().map_or(0, |l| l.nodes.len());
        self.corrections = 2 * two + 3 * three;
        for p in 0..self.seats {
            let mut seat = SeatPlan::default();
            for d in (0..=deepest).rev() {
                let level = &acting[from[d]..from[d + 1]];
                let first = level.partition_point(|&i| (actor(i) as usize) < p);
                let after = level.partition_point(|&i| (actor(i) as usize) <= p);
                let others = level[..first].iter().chain(&level[after..]).copied();
                let sum = self.list(others.filter(|&i| sees(i, p)));
                let own = (base + (from[d] + first) as u32, (after - first) as u32);
                if own.1 + sum.1 > 0 {
                    seat.levels.push(Level { own, sum });
                }
            }
            let blocks = acting.iter().filter(|&&i| actor(i) as usize == p);
            let blocks: Vec<u32> = blocks
                .flat_map(|&i| {
                    let node = &self.nodes[i as usize];
                    let first = self.seats as u32 + node.kids;
                    first..first + node.actions as u32
                })
                .collect();
            seat.blocks = self.blocks(blocks);
            self.by_seat.push(seat);
        }
    }

    /// Seat `p`'s terminals, the pots it can win there and, with payouts or a
    /// side game, the ones whose money it has to work out. `chips`: without
    /// those where it has folded.
    fn add_leaves(&mut self, s: &PreflopSolver, p: usize, flat: Option<&IcmFlat>, chips: bool) {
        let me = 1u32 << p;
        let two = s.leaf_terminals().map_or(0, |(nodes, _, _)| nodes.len());
        let mut items: Vec<((u8, Price), Item)> = Vec::new();
        // the pots of prize t: entries of `items`, which are sorted later
        let mut prizes: [Vec<(Prize, Vec<usize>)>; 2] = Default::default();
        let first = self.leaves.len();
        let mut t = 0; // terminals so far
        for (i, nd) in s.nodes.iter().enumerate() {
            if nd.kind == KIND_ACTION {
                continue;
            }
            t += 1;
            let plays = nd.live & me != 0;
            if chips && !plays {
                continue;
            }
            let shares = nd.kind == KIND_POT_SHARE;
            let kept = nd.pot - s.fold_win_rake(nd);
            let mut leaf = Leaf {
                node: i as u32,
                slot: self.nodes[i].slot | if plays && shares { 0 } else { FOLDED },
                corr: correction_block(s, i, p, two).unwrap_or(NONE),
                cost: match flat {
                    // a prize takes this one's place unless everybody folded
                    Some(f) => -f.values[f.out_start[t - 1] as usize * self.seats + p],
                    None if !shares && plays => (nd.invested[p] - kept) as f32,
                    None => nd.invested[p] as f32,
                },
                chips: nd.pot as f32,
            };
            if !shares {
                self.leaves.push(leaf);
                continue;
            }
            let mut mine = Vec::new();
            let mut calibrated = false;
            if plays {
                for (amount, mask) in pots_of(s, nd).into_iter().filter(|x| x.1 & me != 0) {
                    let (price, weight, amount) = price_of(s, i, p, mask, amount);
                    calibrated |= price == Price::HeadsUp(Realization::Calibrated);
                    let item = Item {
                        node: i as u32,
                        mask,
                        weight,
                        amount: amount as f32,
                    };
                    mine.push(items.len());
                    items.push(((mine.len() as u8 - 1, price), item));
                }
            }
            if let Some(f) = flat {
                let at = (t - 1) * self.seats + p;
                let mut prize = Prize {
                    term: t as u32 - 1,
                    leaf: self.leaves.len() as u32,
                    commit: f.commit[at] / f.wins[at],
                    pot: f.pot[t - 1] / f.wins[at],
                    odds: f.needs_odds[t - 1] >> p & 1,
                    gross: f.gross[t - 1],
                    share_of: if calibrated { f.gross[t - 1] } else { 1.0 },
                    ..Prize::default()
                };
                let split = f.split.get(at).copied().unwrap_or(0.0);
                if plays && split != 0.0 {
                    let item = Item {
                        node: i as u32,
                        mask: nd.live,
                        weight: 1.0,
                        amount: split,
                    };
                    items.push(((mine.len() as u8, Price::Split), item));
                } else {
                    prize.split = split;
                }
                leaf.chips = 0.0;
                let ranges = prize.odds == 1 || prize.split != 0.0;
                prizes[ranges as usize].push((prize, mine));
            }
            self.leaves.push(leaf);
        }
        // by group; `order` tells where each one goes
        let mut order: Vec<usize> = (0..items.len()).collect();
        order.sort_by_key(|&k| items[k].0); // (stable: the tree's order within a group)
        let mut place = vec![0u32; items.len()];
        for (to, &k) in order.iter().enumerate() {
            place[k] = (self.items.len() + to) as u32;
        }
        let mut groups = Vec::new();
        for group in order.chunk_by(|&a, &b| items[a].0 == items[b].0) {
            let (rank, price) = items[group[0]].0;
            groups.push(Group {
                price,
                rank,
                span: (self.items.len() as u32, group.len() as u32),
            });
            self.items.extend(group.iter().map(|&k| items[k].1));
        }
        let [settled, prizes] = prizes.map(|list| {
            let from = self.prizes.len();
            for (mut prize, mine) in list {
                prize.items = self.prize_items.len() as u32;
                self.prize_items.extend(mine.iter().map(|&k| place[k]));
                self.prizes.push(prize);
            }
            (from as u32, (self.prizes.len() - from) as u32)
        });
        let seat = &mut self.by_seat[p];
        seat.groups = groups;
        seat.leaves = (first as u32, (self.leaves.len() - first) as u32);
        (seat.settled, seat.prizes) = (settled, prizes);
    }
}

/// The pots of a terminal net of rake, and the seats that can win each.
fn pots_of(s: &PreflopSolver, nd: &PNode) -> Vec<(f64, u32)> {
    let kept = nd.pot - s.rake_of(nd.pot);
    if nd.side_pots.is_empty() {
        return vec![(kept, nd.live)];
    }
    let part = if nd.pot > 0.0 { kept / nd.pot } else { 0.0 };
    let pots = nd.side_pots.iter();
    pots.map(|&(amount, mask)| (amount * part, mask)).collect()
}

/// How seat `p`'s chance of one pot of terminal `i` is worked out, the share
/// of it the seat realizes, and the amount that is shared, as
/// `plain_terminal_value` does. `amount` is the pot's, net of rake.
fn price_of(s: &PreflopSolver, i: usize, p: usize, mask: u32, amount: f64) -> (Price, f32, f64) {
    let nd = &s.nodes[i];
    let opponents = mask.count_ones() - 1;
    if opponents == 2 && s.three_way.is_some() {
        return (Price::Exact, 1.0, amount);
    }
    if opponents >= 2 && s.multiway.is_some() {
        return (Price::Deck(opponents as u8), 1.0, amount);
    }
    if !nd.side_pots.is_empty() {
        let alone = s.cfg.card_removal && nd.live.count_ones() == 2 && mask == nd.live;
        return (Price::Product { alone }, 1.0, amount);
    }
    let weight = nd.r.get(p).copied().unwrap_or(1.0);
    if opponents >= 2 {
        return (Price::Product { alone: false }, weight, amount);
    }
    let behind = (0..s.n)
        .filter(|&q| nd.live & (1 << q) != 0)
        .map(|q| s.cfg.left(q, nd.invested[q]))
        .fold(f64::MAX, f64::min);
    if balanced_family(&s.cfg.realization) {
        (Price::HeadsUp(Realization::Balanced), weight, amount)
    } else if s.fit.is_some() && behind / nd.pot > 1e-9 {
        (Price::HeadsUp(Realization::Calibrated), weight, nd.pot)
    } else {
        (Price::HeadsUp(Realization::Weighted), weight, amount)
    }
}

/// Which block of flop corrections prices seat `p` at terminal `i`.
fn correction_block(s: &PreflopSolver, i: usize, p: usize, two: usize) -> Option<u32> {
    if let Some(leaf) = &s.leaf {
        let k = leaf.slot[i];
        if k != NONE {
            let side = leaf.seats[k as usize]
                .iter()
                .position(|&q| q as usize == p)?;
            return Some(2 * k + side as u32);
        }
    }
    let leaf = s.leaf3.as_ref()?;
    let k = leaf.slot[i];
    if k == NONE {
        return None;
    }
    let side = leaf.seats[k as usize]
        .iter()
        .position(|&q| q as usize == p)?;
    Some(2 * two as u32 + 3 * k + side as u32)
}

/// Numbers the plan holds for strategies that are given and for a trust dial,
/// at most: forced strategies, and the learners' arenas and reaches with those
/// of the players they were read as.
pub(crate) fn policy_numbers(s: &PreflopSolver) -> u64 {
    let read = s.rnr_active().map_or(Vec::new(), |_| s.trust_seats());
    // (`Plan::own_rows`)
    let rows = match read.is_empty() || s.seven_deuce.is_none() {
        true => 0,
        false => s.children.len() as u64,
    };
    let nodes = s.nodes.iter().enumerate();
    let policies: u64 = nodes
        .filter(|(_, nd)| nd.kind == KIND_ACTION)
        .map(|(i, nd)| {
            let actor = nd.actor as usize;
            let given = s.seat_profiles[actor].is_some() && s.hero != Some(actor)
                || s.point_locks.contains_key(&(i as u32));
            let times = given as usize + 4 * read.contains(&actor) as usize;
            (times * nd.actions.len() * NUM_CLASSES) as u64
        })
        .sum();
    policies + rows
}

/// Both arenas: regrets and strategy sums.
pub(crate) fn arenas(s: &PreflopSolver) -> (&[f32], &[f32]) {
    // SAFETY: nobody else writes while the caller holds the solver.
    unsafe { (s.regrets.slice(), s.strat_sum.slice()) }
}

pub(crate) fn arenas_mut(s: &mut PreflopSolver) -> (&mut [f32], &mut [f32]) {
    // SAFETY: `&mut` means that no pass is running.
    unsafe { (s.regrets.slice_mut(), s.strat_sum.slice_mut()) }
}

/// The arenas of the learners under the trust dial of `t`, if it is still the
/// solver's.
pub(crate) fn learners_mut<'a>(
    s: &'a mut PreflopSolver,
    hero: usize,
    seats: &[usize],
) -> Option<(&'a mut [f32], &'a mut [f32])> {
    s.sync_pf_free();
    let f = s.pf_free.as_deref()?;
    // SAFETY: `&mut` means that no pass is running.
    let both = unsafe { (f.regrets.slice_mut(), f.strat.slice_mut()) };
    (f.hero == hero && f.seats == seats).then_some(both)
}

/// The corrections as the plan numbers them; zeros before the first refresh.
pub(crate) fn corrections(s: &PreflopSolver, out: &mut [f32]) {
    out.fill(0.0);
    let two = s
        .leaf
        .as_ref()
        .map_or(0, |l| 2 * l.nodes.len() * NUM_CLASSES);
    let (first, second) = out.split_at_mut(two);
    if let Some(l) = s.leaf.as_ref().filter(|l| !l.corr.is_empty()) {
        first.copy_from_slice(&l.corr);
    }
    if let Some(l) = s.leaf3.as_ref().filter(|l| !l.corr.is_empty()) {
        second[..l.corr.len()].copy_from_slice(&l.corr);
    }
}

/// The CPU's value of a terminal for seat `p` at these ranges.
#[cfg(test)]
pub(crate) fn terminal_value(
    s: &PreflopSolver,
    node: usize,
    p: usize,
    ranges: &[Vec<f32>],
) -> Vec<f32> {
    let mut out = vec![0.0; NUM_CLASSES];
    s.terminal_value(node, p, ranges, &mut out);
    out
}

/// Changes whenever the corrections do.
pub(crate) fn corrections_version(s: &PreflopSolver) -> (u32, u32) {
    (s.leaf_version(), s.leaf3_version())
}

/// A flop that a leaf net prices: `Flop` in nets.metal.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Flop {
    /// The players' reach blocks, the first to act first.
    pub ranges: [u32; 3],
    /// Its first block of corrections.
    pub corr: u32,
    /// How much of their equity two players realize.
    pub weight: [f32; 2],
    /// The part of the pot that the rake leaves.
    pub kept: f32,
    /// The least and the most a hand of two players can win, in pots; for three
    /// how far a correction may go.
    pub low: f32,
    pub high: f32,
    /// The net's inputs about the pot.
    pub pot: [f32; META],
}

/// The flops of the heads-up net and those of the three-player net, in the
/// order of their corrections.
pub(crate) fn flops(s: &PreflopSolver, plan: &Plan) -> [Vec<Flop>; 2] {
    let block = |node: u32, seat: u8| plan.sources[node as usize * plan.seats + seat as usize];
    let mut both = [Vec::new(), Vec::new()];
    if let (Some(leaf), Some((pots, room, kept))) = (&s.leaf, s.leaf_static_metadata()) {
        let flops = leaf.nodes.iter().zip(&leaf.seats).zip(pots.as_chunks().0);
        for (k, ((&node, &[a, b]), &pot)) in flops.enumerate() {
            let realized = &s.nodes[node as usize].r;
            both[0].push(Flop {
                ranges: [block(node, a), block(node, b), 0],
                corr: 2 * k as u32,
                weight: [a, b].map(|q| realized.get(q as usize).copied().unwrap_or(1.0)),
                kept: kept[k],
                low: -room[k],
                high: 1.0 + room[k],
                pot,
            });
        }
    }
    if let (Some(leaf), Some(pots)) = (&s.leaf3, s.leaf3_pot_inputs()) {
        let flops = leaf.nodes.iter().zip(&leaf.seats).zip(pots.as_chunks().0);
        for (k, ((&node, seats), &pot)) in flops.enumerate() {
            let flop = Flop {
                ranges: seats.map(|q| block(node, q)),
                corr: (2 * both[0].len() + 3 * k) as u32,
                low: -MAX_CORRECTION,
                high: MAX_CORRECTION,
                pot,
                ..Flop::default()
            };
            both[1].push(flop);
        }
    }
    both
}

/// Of each of these flops, the heads-up net's first: the reach blocks of the
/// seats that folded, as they were when they came to it.
pub(crate) fn folded(s: &PreflopSolver, plan: &Plan) -> Vec<Vec<u32>> {
    let mut parents = vec![0; s.children.len()];
    let decisions = s.nodes.iter().enumerate();
    for (i, nd) in decisions.filter(|(_, nd)| nd.kind == KIND_ACTION) {
        parents[nd.child_start as usize..][..nd.actions.len()].fill(i);
    }
    let two = s.leaf.iter().flat_map(|leaf| &leaf.nodes);
    let three = s.leaf3.iter().flat_map(|leaf| &leaf.nodes);
    let of_flop = |&node: &u32| {
        let held = |node: usize, q: usize| plan.sources[node * plan.seats + q];
        let gone = (0..plan.seats).filter(|q| s.nodes[node as usize].live >> q & 1 == 0);
        gone.map(|q| {
            let fold = held(node as usize, q) as usize - plan.seats;
            held(parents[fold], q)
        })
        .collect()
    };
    two.chain(three).map(of_flop).collect()
}

/// The chances of one class against another, by the opponent's class
/// (`[j * 169 + h]`), one table after another.
pub(crate) struct Equities {
    /// The realization model's: its raw equity, and the shares out of and in
    /// position.
    pub model: Vec<f32>,
    /// The equity table as it is, for pots of more (`Price::Product`).
    pub plain: Vec<f32>,
    /// The mean of both ways to read it, for side pots of two.
    pub even: Vec<f32>,
    /// How often the two classes split the pot; empty where nobody asks.
    pub ties: Vec<f32>,
    /// With blockers: how likely class j still is once the seat holds h.
    pub deals: Vec<f32>,
    /// The calibrated realization: a factor per class, and its limits.
    pub base: Vec<f32>,
    pub clip: (f32, f32),
}

impl Equities {
    pub fn new(s: &PreflopSolver) -> Equities {
        const NC: usize = NUM_CLASSES;
        let table = |of: &dyn Fn(usize, usize) -> f32| -> Vec<f32> {
            (0..NC * NC).map(|k| of(k % NC, k / NC)).collect()
        };
        let plain = table(&|h, j| s.eq.eq(h, j));
        let even = table(&|h, j| s.balanced_raw_equity(h, j));
        let model = if balanced_family(&s.cfg.realization) {
            let t = s.balanced_tables();
            [&t.raw_t[..], &t.rel_t[0], &t.rel_t[1]].concat()
        } else {
            plain.repeat(3)
        };
        let (base, clip) = match s.fit.as_ref() {
            Some(fit) => (fit.class_base().to_vec(), fit.clip()),
            None => (vec![1.0; NC], (0.0, f32::MAX)),
        };
        let ties = if s.icm.as_ref().is_some_and(|t| t.has_splits()) {
            TieTable::standard().t.clone()
        } else {
            Vec::new()
        };
        Equities {
            model,
            plain,
            even,
            ties,
            deals: super::removal::weights_by_opponent().to_vec(),
            base,
            clip,
        }
    }
}

/// Particles of the coupled deck a kernel goes through at once, one per lane
/// of a simdgroup.
pub(crate) const LANES: usize = 32;
const BATCHES: usize = SAMPLES / LANES;
/// A particle's 169 places after three empty ones, in fours.
const FOURS: usize = NUM_CLASSES.div_ceil(4);
/// Simdgroups of a threadgroup: each takes a part of the places (as many fours
/// as the others, the last one the rest), then a row of the classes.
const PARTS: usize = NUM_CLASSES.div_ceil(LANES);

/// The coupled deck (multiway.rs) laid out for `deck` in kernels.metal.
///
/// The classes that tie in a particle are one group, and `share` is worked
/// out once per group. A batch is 32 particles in their order, which is what
/// the windows of a learning pass are made of (sample_window.rs), and keeps
/// their groups in one table of `rooms` places.
#[derive(Default)]
pub(crate) struct DeckTables {
    /// `[batch][four][lane][4]`: the class at each place from the weakest up,
    /// bit 8 where a group ends, and the group's place in the high half.
    pub order: Vec<u32>,
    /// `[batch][part][particle / 4][lane][4]`: the place of each class's group.
    pub places: Vec<u16>,
    pub rooms: usize,
}

impl DeckTables {
    pub fn new(deck: &CoupledDeck) -> DeckTables {
        const NC: usize = NUM_CLASSES;
        let ends = |s: usize, i: usize| {
            let h = deck.order[s * NC + i] as usize;
            deck.upper[s * NC + h] as usize == i + 1
        };
        let groups: Vec<usize> = (0..SAMPLES)
            .map(|s| (0..NC).filter(|&i| ends(s, i)).count())
            .collect();
        let most = groups
            .chunks(LANES)
            .map(|batch| batch.iter().sum::<usize>());
        // A particle's groups run down a column, so that neighbouring lanes
        // write to neighbouring places.
        let rows = most.max().unwrap_or(0).div_ceil(LANES);
        let place = |g: usize| ((g % rows) * LANES + g / rows) as u32;
        let part = |i: usize| (i / 4 / (FOURS / PARTS)).min(PARTS - 1);
        let empty = NC as u32; // a class without weight
        let mut order = vec![empty; BATCHES * FOURS * LANES * 4];
        let mut places = vec![0u16; BATCHES * PARTS * (LANES / 4) * LANES * 4];
        for b in 0..BATCHES {
            let mut start = 0;
            let mut group_of = vec![0u16; LANES * NC];
            for lane in 0..LANES {
                let s = b * LANES + lane;
                // backwards, from the group that comes after the particle's last
                let mut g = start + groups[s];
                start = g;
                let mut end = 0; // where its group ends
                for i in (0..NC + 3).rev() {
                    let mut entry = empty;
                    if i >= 3 {
                        let h = deck.order[s * NC + i - 3];
                        let ends = ends(s, i - 3);
                        if ends {
                            (g, end) = (g - 1, i);
                        }
                        entry = h | (ends as u32) << 8;
                        group_of[lane * NC + h as usize] = place(g) as u16;
                    }
                    // Every entry stores a share. Where the group ends in
                    // another part it goes to a row that nobody reads.
                    let here = part(i) == part(end);
                    let to = if here {
                        place(g)
                    } else {
                        (rows * LANES + lane) as u32
                    };
                    let at = ((b * FOURS + i / 4) * LANES + lane) * 4 + i % 4;
                    order[at] = entry | to << 16;
                }
            }
            for h in 0..NC {
                for k in 0..LANES {
                    // each class starts with another particle: the lanes read
                    // from different places at a time
                    let particle = (k + h) % LANES;
                    let at = ((b * PARTS + h / LANES) * (LANES / 4) + k / 4) * LANES + h % LANES;
                    places[at * 4 + k % 4] = group_of[particle * NC + h];
                }
            }
        }
        DeckTables {
            order,
            places,
            rooms: (rows + 1) * LANES,
        }
    }
}

/// What prices pots of three (three_way.rs) laid out for `exact` in kernels.metal:
/// the short form in whole squares of 8 x 8 numbers, 0 where it has none.
#[derive(Default)]
pub(crate) struct ThreeTables {
    /// `[class][direction]`: what an opponent's hand adds to its range's numbers.
    pub others: Vec<f32>,
    /// `[r / 8][s from there on][r % 8][direction]`: what the product of the
    /// opponents' numbers r and s adds to the seat's, once for each r <= s.
    pub core: Vec<f32>,
    /// `[direction][class]`: what one of those adds to a class's part of the pot.
    pub hero: Vec<f32>,
    /// [`Blocked::numbers`](crate::preflop::three_way::blocked::Blocked::numbers)
    pub told_apart: Vec<f32>,
}

impl ThreeTables {
    /// Classes in the rows of `hero`: whole blocks of 24 (`WIDE` in the kernel).
    const WIDE: usize = NUM_CLASSES.next_multiple_of(24);

    pub fn new(ThreeWay { short, blocked }: &ThreeWay) -> ThreeTables {
        const SIDE: usize = 8;
        let mut others = short.others.concat();
        others.resize(NUM_CLASSES.next_multiple_of(SIDE) * DIRECTIONS, 0.0);
        let mut core = Vec::new();
        for first in (0..DIRECTIONS).step_by(SIDE) {
            for s in first..DIRECTIONS {
                for r in first..first + SIDE {
                    // (three_way.rs has the pairs of s behind those of all before it)
                    let pair = (r <= s).then(|| short.core[s * (s + 1) / 2 + r]);
                    core.extend(pair.unwrap_or([0.0; DIRECTIONS]));
                }
            }
        }
        let mut hero = Vec::new();
        for row in short.hero() {
            hero.extend(row);
            hero.resize(hero.len().next_multiple_of(ThreeTables::WIDE), 0.0);
        }
        ThreeTables {
            others,
            core,
            hero,
            told_apart: blocked.numbers(),
        }
    }
}
