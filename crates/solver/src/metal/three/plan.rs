//! A three-player tree as lists of work for the kernels, level by level, with
//! a row of reaches or of values wherever a node needs one.
//!
//! Only one card of those that mirror each other is walked (`MwSolver`
//! does the same). A player's reaches get new rows where they change: below
//! that player's own decisions and below a card. The values are one
//! traverser's at a time, and a traverser who has folded is done: the first
//! node after the fold is a leaf for that player.

use std::collections::{hash_map::Entry, HashMap};

use rayon::prelude::*;

use super::hands::{stride, HandTables, Mirrors};
use crate::{
    multiway::{
        eval::basis_coeffs,
        game::{MwRiverEval, MwSpot},
        solver::Dealt,
        tree::{others, MwNode, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, NP},
    },
    tree::SENTINEL,
};

/// No lock, no card, no row.
pub(super) const NONE: u32 = u32::MAX;

/// A player's decision, on the way down and as the traverser's.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Act {
    /// Rows of the player's reaches: here, and after the first action.
    from: u32,
    to: u32,
    /// Rows of the player's values.
    out: u32,
    kids: u32,
    actions: u32,
    /// Where a fixed strategy starts.
    lock: u32,
    /// Where the decision's regrets and sums start.
    data: u64,
}

/// A decision of an opponent, for the traverser: the values of all that can
/// follow add up.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Sum {
    out: u32,
    kids: u32,
    actions: u32,
}

/// A card falls: a player's reaches before it and after.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Fall {
    from: u32,
    to: u32,
    card: u32,
}

/// A chance node: the values of its cards, by a table of `Plan::cards`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Deal {
    out: u32,
    kids: u32,
    table: u32,
    /// Mirror images (`Plan::mirrors`).
    mirror: u32,
    share: f32,
}

/// Where nothing is left to decide for the traverser: the row of values, those
/// of both opponents' reaches, and what is paid (see `Pay`).
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Leaf {
    pub out: u32,
    pub reach: [u32; 2],
    pub pay: [f32; 3],
}

/// Leaves in a batch, a multiple of what a threadgroup values together.
pub(super) const BATCH: usize = 32;

/// Up to 32 leaves that use the same tables.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Batch {
    pub first: u32,
    pub count: u32,
    /// The river, or for `Kind::Mass` the mirror images.
    pub table: u32,
}

/// The ways to value leaves, each with a list of batches per traverser.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    /// The same for every hand: times the weight of what the others can hold.
    Mass,
    /// One opponent still in, the first or the second.
    HeadsUp(usize),
    /// All three in and one pot between them.
    OnePot,
    /// All three in, and what is paid is any table of how both opponents' hands
    /// compare with the traverser's: side pots, prizes.
    Table,
    /// More for those pairs of the opponents' hands that both beat the
    /// traverser's (0) or both lose to it (1), by which of the two is the better
    /// one. Only prizes ask for it.
    SideInOrder(usize),
    /// The same for all pairs, when the traverser has folded.
    AllInOrder,
}

impl Kind {
    pub const ALL: [Kind; 8] = [
        Kind::Mass,
        Kind::HeadsUp(0),
        Kind::HeadsUp(1),
        Kind::OnePot,
        Kind::Table,
        Kind::SideInOrder(0),
        Kind::AllInOrder,
        Kind::SideInOrder(1),
    ];
}

/// Entries of a list that belong to one level.
pub(super) type Span = (u32, u32);

#[derive(Clone, Copy, Default)]
pub(super) struct Level {
    pub acts: [Span; NP],
    pub falls: [Span; NP],
    pub sums: [Span; NP],
    pub deals: [Span; NP],
}

pub(super) struct Plan<'a> {
    pub levels: Vec<Level>,
    pub acts: [Vec<Act>; NP],
    pub falls: [Vec<Fall>; NP],
    pub sums: [Vec<Sum>; NP],
    pub deals: [Vec<Deal>; NP],
    pub leaves: [Vec<Leaf>; NP],
    /// The node of each leaf and the cards dealt on the way.
    #[cfg(test)]
    pub at: [Vec<(u32, Dealt)>; NP],
    pub batches: [Vec<Batch>; NP],
    /// Per traverser and kind (`Kind::ALL`): its batches.
    pub kinds: [[Span; Kind::ALL.len()]; NP],
    /// The payoffs of `Kind::Table`, 9 numbers each: a hand of the first and of
    /// the second opponent counts once when it is weaker, once when it is not
    /// stronger and once in any case (as in `eval::basis_coeffs`).
    pub payoffs: Vec<f32>,
    pub reach_rows: [usize; NP],
    pub value_rows: [usize; NP],
    /// Per chance node's cards so far, 52 entries: the card's seat, then which
    /// child of those walked stands for it (8 bits up), and in the upper half
    /// by which suit swap.
    pub cards: Vec<u32>,
    /// Per set of suit swaps that dealt cards leave, by player: the first of a
    /// hand's mirror images. The first has none.
    pub mirrors: Vec<Mirrors<'a>>,
    /// The boards that are played to the end, with their mirror images' place in
    /// `mirrors`.
    pub rivers: Vec<(&'a MwRiverEval, u32)>,
    /// The decisions walked, by player: the tree's node, and where its regrets
    /// and sums start.
    pub decisions: [Vec<(u32, u64)>; NP],
    /// Entries of all of a player's decisions (rows of `stride`).
    pub entries: [usize; NP],
}

/// The cards dealt on the way to a node.
struct State {
    dealt: Dealt,
    mirror: u32,
    river: u32,
    /// What a chance node with these cards does (`Plan::cards`), and the
    /// cards to walk with the state after each.
    table: u32,
    next: Vec<(u8, u16)>,
}

/// The nodes in the order they are walked: by level, siblings together.
struct Walk {
    node: Vec<u32>,
    first_child: Vec<u32>,
    state: Vec<u16>,
    levels: Vec<usize>,
    states: Vec<State>,
    reach: [Vec<u32>; NP],
    reach_rows: [usize; NP],
}

impl<'a> Plan<'a> {
    /// The lists for a tree. `locks`: where a node's fixed strategy starts.
    pub fn new(
        spot: &'a MwSpot,
        use_isomorphism: bool,
        locks: &HashMap<u32, u32>,
        hands: &HandTables,
    ) -> Plan<'a> {
        let mut plan = Plan {
            levels: Vec::new(),
            acts: Default::default(),
            falls: Default::default(),
            sums: Default::default(),
            deals: Default::default(),
            leaves: Default::default(),
            #[cfg(test)]
            at: Default::default(),
            batches: Default::default(),
            kinds: Default::default(),
            payoffs: Vec::new(),
            reach_rows: [0; NP],
            value_rows: [0; NP],
            cards: Vec::new(),
            mirrors: vec![None],
            rivers: Vec::new(),
            decisions: Default::default(),
            entries: [0; NP],
        };
        let walk = plan.walk(spot, use_isomorphism, &hands.seat);
        plan.reach_rows = walk.reach_rows;
        plan.levels = vec![Level::default(); walk.levels.len() - 1];
        for i in 0..walk.node.len() {
            let node = &spot.tree.nodes[walk.node[i] as usize];
            if node.kind == KIND_ACTION {
                let p = node.player as usize;
                plan.decisions[p].push((walk.node[i], plan.entries[p] as u64));
                plan.entries[p] += node.num_children as usize * stride(spot.hands[p].len());
            }
        }
        plan.down(spot, &walk, &hands.seat);
        let prices = plan.prices(spot, &walk);
        let sides: Vec<_> = (0..NP)
            .into_par_iter()
            .map(|p| Side::new(spot, &walk, &plan, p, &prices, locks))
            .collect();
        for (p, side) in sides.into_iter().enumerate() {
            for (level, spans) in plan.levels.iter_mut().zip(side.levels) {
                [level.acts[p], level.sums[p], level.deals[p]] = spans;
            }
            plan.acts[p] = side.acts;
            plan.sums[p] = side.sums;
            plan.deals[p] = side.deals;
            plan.leaves[p] = side.leaves;
            #[cfg(test)]
            {
                plan.at[p] = side.at;
            }
            plan.batches[p] = side.batches;
            plan.kinds[p] = side.kinds;
            plan.value_rows[p] = side.rows;
        }
        plan
    }

    fn walk(&mut self, spot: &'a MwSpot, use_isomorphism: bool, seat: &[u8; 52]) -> Walk {
        let tree = &spot.tree;
        let mut walk = Walk {
            node: vec![0],
            first_child: Vec::new(),
            state: vec![0],
            levels: vec![0],
            states: Vec::new(),
            reach: std::array::from_fn(|_| vec![0]),
            reach_rows: [1; NP],
        };
        let mut rivers = HashMap::new();
        let first = self.state(spot, use_isomorphism, Dealt::default(), &mut rivers);
        walk.states.push(first);
        let mut from = 0;
        while from < walk.node.len() {
            let to = walk.node.len();
            for i in from..to {
                let node = &tree.nodes[walk.node[i] as usize];
                walk.first_child.push(walk.node.len() as u32);
                let state = walk.state[i] as usize;
                match node.kind {
                    KIND_ACTION => {
                        for a in 0..node.num_children as usize {
                            walk.node.push(tree.child(node, a));
                            walk.state.push(state as u16);
                            for k in 0..NP {
                                let new = node.player as usize == k;
                                walk.reach_row(i, k, new);
                            }
                        }
                    }
                    KIND_CHANCE => {
                        if walk.states[state].table == NONE {
                            let table = self.cards_after(
                                spot,
                                use_isomorphism,
                                node,
                                state,
                                &mut walk,
                                &mut rivers,
                            );
                            let seats = table.into_iter().zip(seat);
                            self.cards.extend(seats.map(|(card, &seat)| match card {
                                NONE => NONE,
                                card => card | seat as u32,
                            }));
                        }
                        for j in 0..walk.states[state].next.len() {
                            let (card, after) = walk.states[state].next[j];
                            let slot = node.children_start as usize + card as usize;
                            walk.node.push(tree.children[slot]);
                            walk.state.push(after);
                            (0..NP).for_each(|k| walk.reach_row(i, k, true));
                        }
                    }
                    _ => {}
                }
            }
            from = to;
            walk.levels.push(from);
        }
        walk
    }

    /// The state with these cards dealt.
    fn state(
        &mut self,
        spot: &'a MwSpot,
        use_isomorphism: bool,
        dealt: Dealt,
        rivers: &mut HashMap<usize, u32>,
    ) -> State {
        let first = |p| spot.mirrors(p, dealt.as_slice());
        let mirrors = match (first(0), first(1), first(2)) {
            (Some(a), Some(b), Some(c)) if use_isomorphism => Some([a, b, c]),
            _ => None,
        };
        let known = self.mirrors.iter().position(|m| match (m, &mirrors) {
            (Some(m), Some(n)) => std::ptr::eq(m[0], n[0]),
            (m, n) => m.is_none() && n.is_none(),
        });
        let mirror = known.unwrap_or_else(|| {
            self.mirrors.push(mirrors);
            self.mirrors.len() - 1
        });
        let mut river = NONE;
        if spot.board.len() + dealt.as_slice().len() == 5 {
            river = *rivers
                .entry(spot.river.key(dealt.as_slice()))
                .or_insert_with(|| {
                    self.rivers
                        .push((spot.river.get(dealt.as_slice()), mirror as u32));
                    self.rivers.len() as u32 - 1
                });
        }
        State {
            dealt,
            mirror: mirror as u32,
            river,
            table: NONE,
            next: Vec::new(),
        }
    }

    /// Works out what a chance node with the cards of `state` does.
    fn cards_after(
        &mut self,
        spot: &'a MwSpot,
        use_isomorphism: bool,
        node: &MwNode,
        state: usize,
        walk: &mut Walk,
        rivers: &mut HashMap<usize, u32>,
    ) -> [u32; 52] {
        let dealt = walk.states[state].dealt;
        let valid = if use_isomorphism && spot.suit_perms.len() > 1 {
            spot.perms_fixing(dealt.as_slice())
        } else {
            Vec::new()
        };
        let mut table = [NONE; 52];
        let mut next = Vec::new();
        for card in 0..52u8 {
            if spot.tree.children[node.children_start as usize + card as usize] == SENTINEL {
                continue;
            }
            // (a card stands for itself or for later ones)
            let (stands, swap) = spot.card_rep(card, &valid);
            if stands == card {
                table[card as usize] = (next.len() as u32) << 8;
                walk.states
                    .push(self.state(spot, use_isomorphism, dealt.push(card), rivers));
                next.push((card, walk.states.len() as u16 - 1));
            } else {
                table[card as usize] = table[stands as usize] | (swap as u32) << 16;
            }
        }
        walk.states[state].table = (self.cards.len() / 52) as u32;
        walk.states[state].next = next;
        table
    }

    /// Every way a hand of the tree can end.
    fn prices(&mut self, spot: &MwSpot, walk: &Walk) -> Prices {
        let mut prices = Prices::new();
        for &n in &walk.node {
            let node = &spot.tree.nodes[n as usize];
            if !matches!(node.kind, KIND_TERM_FOLD | KIND_TERM_SHOWDOWN) {
                continue;
            }
            let Entry::Vacant(new) = prices.entry(price_key(node)) else {
                continue;
            };
            let pay = |p| {
                let mut all = vec![Pay::of(
                    node,
                    &spot.payoff_table(node, p),
                    &mut self.payoffs,
                )];
                if let (Some(icm), KIND_TERM_SHOWDOWN) = (&spot.icm, node.kind) {
                    let folded = node.live & (1 << p) == 0;
                    all.extend(Pay::by_order(folded, icm.order(node, p)));
                }
                all
            };
            new.insert([0, 1, 2].map(pay));
        }
        prices
    }

    /// Where the reaches change by a card.
    fn down(&mut self, spot: &MwSpot, walk: &Walk, seat: &[u8; 52]) {
        for (l, level) in self.levels.iter_mut().enumerate() {
            let places = walk.levels[l]..walk.levels[l + 1];
            for k in 0..NP {
                let list = &mut self.falls[k];
                let start = list.len();
                for i in places.clone() {
                    if spot.tree.nodes[walk.node[i] as usize].kind != KIND_CHANCE {
                        continue;
                    }
                    let next = &walk.states[walk.state[i] as usize].next;
                    list.extend(next.iter().enumerate().map(|(j, &(card, _))| Fall {
                        from: walk.reach[k][i],
                        to: walk.reach[k][walk.first_child[i] as usize + j],
                        card: seat[card as usize] as u32,
                    }));
                }
                level.falls[k] = (start as u32, (list.len() - start) as u32);
            }
        }
    }
}

impl Walk {
    /// The row of player k's reaches at the node added last, a child of the
    /// one at `i`.
    fn reach_row(&mut self, i: usize, k: usize, new: bool) {
        let row = if new {
            self.reach_rows[k] += 1;
            self.reach_rows[k] as u32 - 1
        } else {
            self.reach[k][i]
        };
        self.reach[k].push(row);
    }
}

/// What a leaf pays its traverser.
#[derive(Clone, Copy, Debug)]
struct Pay {
    kind: Kind,
    /// `Mass`: the amount. `HeadsUp`: against a weaker, a tied and a stronger
    /// hand. `OnePot`: what is lost in any case, and the pot. `Table`: the
    /// number of its payoffs, as bits. `SideInOrder` and `AllInOrder`: when the
    /// first opponent's hand beats the second's, and when they tie.
    amounts: [f32; 3],
}

impl Pay {
    fn new(kind: Kind, amounts: [f64; 3]) -> Pay {
        Pay {
            kind,
            amounts: amounts.map(|v| v as f32),
        }
    }

    /// What `payoff_table` says, in the simplest form the kernels know.
    fn of(node: &MwNode, table: &[[f64; 3]; 3], payoffs: &mut Vec<f32>) -> Pay {
        let size = table.iter().flatten().fold(0f64, |m, v| m.max(v.abs()));
        let same = |a: f64, b: f64| (a - b).abs() <= 1e-9 * size;
        let base = table[2][2];
        if node.kind == KIND_TERM_FOLD || table.iter().flatten().all(|&v| same(v, base)) {
            return Pay::new(Kind::Mass, [base, 0.0, 0.0]);
        }
        // one opponent's hand does not matter: that one folded
        let turned = std::array::from_fn(|y| std::array::from_fn(|x| table[x][y]));
        for (k, table) in [*table, turned].iter().enumerate() {
            if table.iter().all(|row| row.iter().all(|&v| same(v, row[0]))) {
                return Pay::new(Kind::HeadsUp(k), table.map(|row| row[0]));
            }
        }
        // a tie halves a pot, three hands that tie share it by thirds
        let share = [[1.0, 0.5, 0.0], [0.5, 1.0 / 3.0, 0.0], [0.0; 3]];
        let pot = table[0][0] - base;
        let fits = |x: usize, y: usize| same(table[x][y], base + pot * share[x][y]);
        if (0..9).all(|i| fits(i / 3, i % 3)) {
            return Pay::new(Kind::OnePot, [base, pot, 0.0]);
        }
        let number = (payoffs.len() / 9) as u32;
        payoffs.extend(basis_coeffs(table).as_flattened().iter().map(|&c| c as f32));
        Pay {
            kind: Kind::Table,
            amounts: [f32::from_bits(number), 0.0, 0.0],
        }
    }
}

impl Pay {
    /// What comes on top by the order of the opponents' hands (`MwIcm::order`).
    fn by_order(folded: bool, [a, b, c, d]: [f64; 4]) -> impl Iterator<Item = Pay> {
        let first = match folded {
            true => Kind::AllInOrder,
            false => Kind::SideInOrder(0),
        };
        let all = [(first, a, b), (Kind::SideInOrder(1), c, d)].into_iter();
        all.filter(|&(_, win, tie)| (win, tie) != (0.0, 0.0))
            .map(|(kind, win, tie)| Pay::new(kind, [win, tie, 0.0]))
    }
}

/// By node what each player gets there, one part or more.
type Prices = HashMap<(u8, u8, [u32; NP]), [Vec<Pay>; NP]>;

fn price_key(node: &MwNode) -> (u8, u8, [u32; NP]) {
    (node.kind, node.live, node.put.map(f32::to_bits))
}

/// A leaf on the way: its place in the walk, and what it pays.
type Found = (u32, [f32; 3]);

/// The way up for one traverser.
struct Side {
    levels: Vec<[Span; 3]>,
    acts: Vec<Act>,
    sums: Vec<Sum>,
    deals: Vec<Deal>,
    leaves: Vec<Leaf>,
    #[cfg(test)]
    at: Vec<(u32, Dealt)>,
    batches: Vec<Batch>,
    kinds: [Span; Kind::ALL.len()],
    rows: usize,
}

impl Side {
    fn new(
        spot: &MwSpot,
        walk: &Walk,
        plan: &Plan,
        p: usize,
        prices: &Prices,
        locks: &HashMap<u32, u32>,
    ) -> Side {
        let tree = &spot.tree;
        // (For a player who is out before this tree begins these are the accuracy
        // check's alone. In chips the root is then the one leaf.)
        let mut me = Side {
            levels: Vec::new(),
            acts: Vec::new(),
            sums: Vec::new(),
            deals: Vec::new(),
            leaves: Vec::new(),
            #[cfg(test)]
            at: Vec::new(),
            batches: Vec::new(),
            kinds: Default::default(),
            rows: 0,
        };
        // the row of each node's values, siblings side by side
        let mut row = vec![NONE; walk.node.len()];
        row[0] = 0;
        me.rows = 1;
        // by kind and table, as places in the walk with what they pay
        let mut leaves: Vec<Vec<Vec<Found>>> = Kind::ALL
            .iter()
            .map(|kind| match kind {
                Kind::Mass => vec![Vec::new(); plan.mirrors.len()],
                _ => vec![Vec::new(); plan.rivers.len()],
            })
            .collect();
        let (q, r) = others(p);
        let mut decision = 0;
        for l in 0..plan.levels.len() {
            let start = [me.acts.len(), me.sums.len(), me.deals.len()];
            for i in walk.levels[l]..walk.levels[l + 1] {
                let n = walk.node[i];
                let node = &tree.nodes[n as usize];
                let out = row[i];
                if out == NONE {
                    continue;
                }
                let state = &walk.states[walk.state[i] as usize];
                let gone = node.live & (1 << p) == 0 && spot.icm.is_none();
                if gone || matches!(node.kind, KIND_TERM_FOLD | KIND_TERM_SHOWDOWN) {
                    let gone_for = [Pay::new(Kind::Mass, [-(node.put[p] as f64), 0.0, 0.0])];
                    let pays = match gone {
                        true => &gone_for[..],
                        false => &prices[&price_key(node)][p],
                    };
                    for pay in pays {
                        let kind = Kind::ALL.iter().position(|&k| k == pay.kind).unwrap();
                        let table = match pay.kind {
                            Kind::Mass => state.mirror,
                            _ => state.river,
                        };
                        leaves[kind][table as usize].push((i as u32, pay.amounts));
                    }
                    continue;
                }
                let kids = walk.first_child[i] as usize;
                let count = if node.kind == KIND_CHANCE {
                    state.next.len()
                } else {
                    node.num_children as usize
                };
                for slot in &mut row[kids..kids + count] {
                    *slot = me.rows as u32;
                    me.rows += 1;
                }
                if node.kind == KIND_CHANCE {
                    me.deals.push(Deal {
                        out,
                        kids: row[kids],
                        table: state.table,
                        mirror: state.mirror,
                        share: 1.0 / crate::multiway::solver::possible_cards(node),
                    });
                } else if node.player as usize == p {
                    let (known, data) = plan.decisions[p][decision];
                    debug_assert_eq!(known, n);
                    decision += 1;
                    me.acts.push(Act {
                        from: walk.reach[p][i],
                        to: walk.reach[p][kids],
                        out,
                        kids: row[kids],
                        actions: count as u32,
                        lock: locks.get(&n).copied().unwrap_or(NONE),
                        data,
                    });
                } else {
                    me.sums.push(Sum {
                        out,
                        kids: row[kids],
                        actions: count as u32,
                    });
                }
            }
            let end = [me.acts.len(), me.sums.len(), me.deals.len()];
            me.levels.push(std::array::from_fn(|k| {
                (start[k] as u32, (end[k] - start[k]) as u32)
            }));
        }
        debug_assert_eq!(decision, plan.decisions[p].len());
        for (kind, tables) in leaves.into_iter().enumerate() {
            let start = me.batches.len();
            for (table, group) in tables.into_iter().enumerate() {
                for part in group.chunks(BATCH) {
                    me.batches.push(Batch {
                        first: me.leaves.len() as u32,
                        count: part.len() as u32,
                        table: table as u32,
                    });
                    me.leaves.extend(part.iter().map(|&(i, pay)| Leaf {
                        out: row[i as usize],
                        reach: [q, r].map(|k| walk.reach[k][i as usize]),
                        pay,
                    }));
                    #[cfg(test)]
                    me.at.extend(part.iter().map(|&(i, _)| {
                        let state = &walk.states[walk.state[i as usize] as usize];
                        (walk.node[i as usize], state.dealt)
                    }));
                }
            }
            me.kinds[kind] = (start as u32, (me.batches.len() - start) as u32);
        }
        me
    }
}
