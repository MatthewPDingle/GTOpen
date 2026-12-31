//! Three-player postflop game tree.
//!
//! Players are indexed in postflop action order: 0 acts first on every
//! street, 2 acts last. A fold with two players left continues the hand
//! heads-up inside the same tree; the folder's reach freezes and only
//! removes cards. Stacks may differ: a short all-in creates side pots, which
//! terminal payoffs resolve from each player's total contribution.

use serde::{Deserialize, Serialize};

use crate::tree::{
    allin_within, geometric_fault, geometric_to, Action, BetSize, StreetSizing, SENTINEL,
};

pub const NP: usize = 3;

pub const KIND_ACTION: u8 = 0;
pub const KIND_CHANCE: u8 = 1;
/// One live player left; everyone else folded.
pub const KIND_TERM_FOLD: u8 = 2;
/// River showdown (or all-in runout) between two or three live players.
pub const KIND_TERM_SHOWDOWN: u8 = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MwTreeConfig {
    /// Chips in the pot at the root (split equally into the three players'
    /// contributions; dead money therefore sits in the main pot).
    pub starting_pot: f64,
    /// Chips behind for each player at the root, in action order.
    pub stacks: [f64; NP],
    #[serde(default)]
    pub rake_pct: f64,
    #[serde(default)]
    pub rake_cap: f64,
    /// Sizing per player (action order) and street (flop, turn, river).
    /// `donk` lists are ignored: every player leads with `bet`.
    pub sizing: [[StreetSizing; 3]; NP],
    #[serde(default = "default_allin_threshold")]
    pub allin_threshold: f64,
    #[serde(default)]
    pub add_allin: bool,
    /// Raises per street (an all-in still ends the action anyway).
    #[serde(default = "default_max_raises")]
    pub max_raises: u8,
    /// Tournament payouts: terminals pay ICM prize-equity changes (see
    /// `multiway::icm`). Stacks come from `stacks`, so `behind` must be unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icm: Option<crate::icm::postflop::PostflopIcm>,
    /// A side game of the table, as in `tree::TreeConfig.side_gains`, for the
    /// three players in the order of the tree. The main pot decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_gains: Option<crate::side_game::Gains>,
    /// Tree shape switch for old saves. Until 1.74.1 a player with chips the
    /// others cannot match had the all-in threshold measured on the whole
    /// stack, and an all-in for less than a full raise let a player who had
    /// already acted raise again. Unset builds the tree without either;
    /// `save::read_head` sets `Some(true)` for a save from before, so its
    /// numbers still fit their tree. Equal stacks give the same tree both ways.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_unequal_stacks: Option<bool>,
    /// The same kind of switch for what counts as no chips left. Until 1.83.0
    /// that was `EPS` whatever the amounts, and in stacks of millions some
    /// trees kept decisions about what rounding leaves of an all-in. Unset, the
    /// limit grows with the amounts (`MwTreeBuilder::eps`); `save::read_head`
    /// sets `Some(true)` for a save that does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_chip_limit: Option<bool>,
}

fn default_allin_threshold() -> f64 {
    0.85
}
fn default_max_raises() -> u8 {
    2
}

impl MwTreeConfig {
    /// Same bet and raise menus for every player on every street.
    pub fn uniform(starting_pot: f64, stack: f64, bets: &[BetSize], raises: &[BetSize]) -> Self {
        let s = StreetSizing {
            bet: bets.to_vec(),
            raise: raises.to_vec(),
            donk: Vec::new(),
        };
        MwTreeConfig {
            starting_pot,
            stacks: [stack; NP],
            rake_pct: 0.0,
            rake_cap: 0.0,
            sizing: std::array::from_fn(|_| std::array::from_fn(|_| s.clone())),
            allin_threshold: default_allin_threshold(),
            add_allin: false,
            max_raises: default_max_raises(),
            icm: None,
            side_gains: None,
            old_unequal_stacks: None,
            old_chip_limit: None,
        }
    }

    /// The menus (flop, turn, river) when all three players have the same
    /// ones; `None` when a player's differ on some street.
    pub fn shared_sizing(&self) -> Option<&[StreetSizing; 3]> {
        let [first, rest @ ..] = &self.sizing;
        let same = |other: &[StreetSizing; 3]| {
            let mut streets = first.iter().zip(other);
            streets.all(|(a, b)| a.bet == b.bet && a.raise == b.raise)
        };
        rest.iter().all(same).then_some(first)
    }

    /// Only these EVs can be divided by the chip pot for equity realization
    /// (`tree::TreeConfig::chip_ev`).
    pub fn chip_ev(&self) -> bool {
        self.side_gains.is_none() && self.icm.as_ref().is_none_or(|icm| icm.winner_take_all())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MwNode {
    pub kind: u8,
    /// Action node: actor. Unused elsewhere.
    pub player: u8,
    /// Street of the node (chance nodes: the street dealt into).
    pub street: u8,
    pub num_children: u8,
    /// Bitmask of players who have not folded.
    pub live: u8,
    pub children_start: u32,
    pub actions_start: u32,
    pub data_offset: u64,
    /// Each player's total contribution (root share included).
    pub put: [f32; NP],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MwTree {
    pub config: MwTreeConfig,
    pub root_street: u8,
    pub nodes: Vec<MwNode>,
    /// Action nodes: one entry per action. Chance nodes: 52 slots by card.
    pub children: Vec<u32>,
    /// One immutable menu per betting history, shared across dealt cards.
    pub actions: Vec<Action>,
    /// Arena elements per player (sum of actions x hands over its nodes).
    pub data_size: [u64; NP],
}

impl MwTree {
    pub fn bytes(&self) -> u64 {
        (self.nodes.len() * std::mem::size_of::<MwNode>()
            + self.children.len() * 4
            + self.actions.len() * std::mem::size_of::<Action>()) as u64
    }

    pub fn child(&self, node: &MwNode, i: usize) -> u32 {
        self.children[node.children_start as usize + i]
    }

    pub fn node_actions(&self, node: &MwNode) -> &[Action] {
        let s = node.actions_start as usize;
        &self.actions[s..s + node.num_children as usize]
    }

    /// Initial contribution of each player.
    pub fn root_put(&self) -> f64 {
        self.config.starting_pot / NP as f64
    }

    /// Replay the validated path with the builder's f64 amounts. The node's
    /// f32 contributions alone lose the last full raise and who can reopen.
    pub(super) fn start_at(&self, path: &[crate::query::PathStep]) -> St {
        let b = MwTreeBuilder::new(&self.config, 0, [0; NP], None, false);
        let mut st = St::first(&self.config, self.root_street);
        let mut idx = 0;
        for step in path {
            let node = &self.nodes[idx as usize];
            let slot = match step {
                crate::query::PathStep::Action { index } => {
                    st = b.play(&st, self.node_actions(node)[*index]);
                    *index
                }
                crate::query::PathStep::Card { card } => {
                    st.next_street();
                    crate::cards::card_from_str(card).unwrap() as usize
                }
            };
            idx = self.child(node, slot);
            st.to_act = self.nodes[idx as usize].player;
        }
        // All the cards so far belong to the new root board.
        st
    }
}

#[derive(Clone)]
pub(super) struct St {
    street: u8,
    to_act: u8,
    put: [f64; NP],
    street_bet: [f64; NP],
    last_increment: f64,
    num_raises: u8,
    acted: [bool; NP],
    /// The bet each player had in front of them when they last acted on this
    /// street, their own bet or raise included.
    faced: [Option<f64>; NP],
    live: u8,
    allin: u8,
    /// Cards dealt below the root board (skip their chance slots).
    dealt: u64,
}

impl St {
    fn first(cfg: &MwTreeConfig, street: u8) -> Self {
        Self {
            street,
            to_act: 0,
            put: [cfg.starting_pot / NP as f64; NP],
            street_bet: [0.0; NP],
            last_increment: 0.0,
            num_raises: 0,
            acted: [false; NP],
            faced: [None; NP],
            live: (1 << NP) - 1,
            allin: 0,
            dealt: 0,
        }
    }

    fn next_street(&mut self) {
        self.street += 1;
        self.street_bet = [0.0; NP];
        self.last_increment = 0.0;
        self.num_raises = 0;
        self.acted = [false; NP];
        self.faced = [None; NP];
    }

    pub(super) fn actions(&self, cfg: &MwTreeConfig, sizes: &[BetSize]) -> Vec<Action> {
        let mut builder = MwTreeBuilder::new(cfg, 0, [0; NP], None, false);
        builder.legal_actions(self, Some(sizes), &mut Vec::new());
        builder.actions
    }
}

pub struct MwTreeBuilder<'a> {
    cfg: &'a MwTreeConfig,
    board_mask: u64,
    max_nodes: Option<usize>,
    nodes: Vec<MwNode>,
    children: Vec<u32>,
    actions: Vec<Action>,
    /// Chips under this are none. It grows with the amounts: what rounding
    /// leaves of a stack of millions is more than `EPS`, and a player who has
    /// chips left would act for ever.
    eps: f64,
    num_hands: [u64; NP],
    data_size: [u64; NP],
    /// Deal one card at each chance node, for `measure`: which card comes
    /// changes nothing about the betting after it.
    one_card: bool,
}

/// Build just the first legal deal at each chance node. Count the omitted
/// copies as we go so the budget still applies in full DFS order.
#[derive(Default)]
struct Plan {
    extra_nodes: usize,
    extra_children: usize,
    last_check: usize,
    // Reused across all betting decisions in the template.
    targets: Vec<f64>,
    pending: Vec<u32>,
}

const EPS: f64 = 1e-9;

fn validate_sizes(list: &[BetSize], what: &str) -> Result<(), String> {
    for s in list {
        match s {
            BetSize::PotPct(p) | BetSize::AllInUpTo(p) if !p.is_finite() || *p <= 0.0 => {
                return Err(format!("{what}: size {p} must be a positive finite number"));
            }
            BetSize::PrevMult(m) if !m.is_finite() || *m <= 1.0 => {
                return Err(format!(
                    "{what}: raise multiple '{m}x' must be finite and > 1"
                ));
            }
            BetSize::Geometric(n, most) => {
                if let Some(why) = geometric_fault(*n, *most) {
                    return Err(format!("{what}: {why}"));
                }
            }
            BetSize::PotPct(_) | BetSize::AllInUpTo(_) | BetSize::PrevMult(_) | BetSize::AllIn => {}
        }
    }
    Ok(())
}

impl<'a> MwTreeBuilder<'a> {
    pub fn build(
        cfg: &'a MwTreeConfig,
        board_mask: u64,
        root_street: u8,
        num_hands: [usize; NP],
        max_nodes: Option<usize>,
    ) -> Result<MwTree, String> {
        Self::build_with(cfg, board_mask, root_street, num_hands, max_nodes, false)
    }

    /// The nodes and the arena entries of the tree that `build` makes, by how
    /// many cards are dealt below the root (0, 1, 2), each counted for ONE
    /// runout: worked out from a tree with a single turn and river card, in
    /// about a thousandth of the time and memory of the whole one.
    pub fn measure(
        cfg: &'a MwTreeConfig,
        board_mask: u64,
        root_street: u8,
        num_hands: [usize; NP],
        max_nodes: Option<usize>,
    ) -> Result<[(u64, u64); 3], String> {
        let tree = Self::build_with(cfg, board_mask, root_street, num_hands, max_nodes, true)?;
        let mut out = [(0u64, 0u64); 3];
        for node in &tree.nodes {
            let street = match node.kind {
                KIND_CHANCE => node.street - 1,
                _ => node.street,
            };
            let level = &mut out[(street - root_street) as usize];
            level.0 += 1;
            if node.kind == KIND_ACTION {
                level.1 += node.num_children as u64 * num_hands[node.player as usize] as u64;
            }
        }
        Ok(out)
    }

    fn build_with(
        cfg: &'a MwTreeConfig,
        board_mask: u64,
        root_street: u8,
        num_hands: [usize; NP],
        max_nodes: Option<usize>,
        one_card: bool,
    ) -> Result<MwTree, String> {
        if !(cfg.starting_pot > 0.0 && cfg.starting_pot.is_finite()) {
            return Err("starting pot must be a positive finite number".into());
        }
        for (i, s) in cfg.stacks.iter().enumerate() {
            if !(*s > 0.0 && s.is_finite()) {
                return Err(format!(
                    "stack of player {i} must be a positive finite number"
                ));
            }
        }
        if !cfg.rake_pct.is_finite()
            || !(0.0..1.0).contains(&cfg.rake_pct)
            || !cfg.rake_cap.is_finite()
            || cfg.rake_cap < 0.0
        {
            return Err(
                "rake_pct must be a finite fraction in [0, 1) and rake_cap finite and >= 0".into(),
            );
        }
        if !cfg.allin_threshold.is_finite()
            || cfg.allin_threshold <= 0.0
            || cfg.allin_threshold > 1.0
        {
            return Err(format!(
                "allin_threshold must be a finite fraction in (0, 1], got {}",
                cfg.allin_threshold
            ));
        }
        for (p, streets) in cfg.sizing.iter().enumerate() {
            for (st, s) in streets.iter().enumerate() {
                validate_sizes(&s.bet, &format!("player {p} street {st} bet"))?;
                validate_sizes(&s.raise, &format!("player {p} street {st} raise"))?;
                if s.bet.iter().any(|b| matches!(b, BetSize::PrevMult(_))) {
                    return Err(format!("player {p} street {st}: 'x' sizes are raise-only"));
                }
            }
        }
        Self::new(cfg, board_mask, num_hands, max_nodes, one_card)
            .run(St::first(cfg, root_street), None)
    }

    fn new(
        cfg: &'a MwTreeConfig,
        board_mask: u64,
        num_hands: [usize; NP],
        max_nodes: Option<usize>,
        one_card: bool,
    ) -> Self {
        MwTreeBuilder {
            cfg,
            board_mask,
            max_nodes,
            nodes: Vec::new(),
            children: Vec::new(),
            actions: Vec::new(),
            eps: match cfg.old_chip_limit {
                Some(true) => EPS,
                _ => EPS.max(1e-12 * (cfg.starting_pot + cfg.stacks.iter().sum::<f64>())),
            },
            num_hands: num_hands.map(|n| n as u64),
            data_size: [0; NP],
            one_card,
        }
    }

    pub(super) fn build_from(
        cfg: &'a MwTreeConfig,
        board_mask: u64,
        num_hands: [usize; NP],
        max_nodes: Option<usize>,
        start: &St,
        sizes: Option<&[BetSize]>,
    ) -> Result<MwTree, String> {
        Self::new(cfg, board_mask, num_hands, max_nodes, false).run(start.clone(), sizes)
    }

    fn run(mut self, st: St, sizes: Option<&[BetSize]>) -> Result<MwTree, String> {
        let root_street = st.street;
        let mask = self.board_mask | st.dealt;
        let mut plan = Plan::default();
        self.action_node(st, sizes, &mut plan)?;
        self.actions.shrink_to_fit();
        if plan.extra_nodes != 0 {
            let n = self.nodes.len() + plan.extra_nodes;
            let c = self.children.len() + plan.extra_children;
            let nodes = std::mem::replace(&mut self.nodes, Vec::with_capacity(n));
            let children = std::mem::replace(&mut self.children, Vec::with_capacity(c));
            self.data_size = [0; NP];
            self.expand(&nodes, &children, 0, mask, &mut plan.pending);
            debug_assert_eq!(self.nodes.len(), n);
            debug_assert_eq!(self.children.len(), c);
        } else {
            self.nodes.shrink_to_fit();
            self.children.shrink_to_fit();
        }
        Ok(MwTree {
            config: self.cfg.clone(),
            root_street,
            nodes: self.nodes,
            children: self.children,
            actions: self.actions,
            data_size: self.data_size,
        })
    }

    /// Keep nodes in preorder and child lists in postorder, as in the
    /// template. Each turn gets its own river mask. Below a river deal
    /// there are no more cards to skip, so copy that whole block at once.
    fn expand(
        &mut self,
        nodes: &[MwNode],
        children: &[u32],
        at: u32,
        mask: u64,
        pending: &mut Vec<u32>,
    ) -> u32 {
        let mut node = nodes[at as usize].clone();
        let start = node.children_start as usize;
        let n = node.num_children as usize;
        if node.kind == KIND_ACTION {
            let p = node.player as usize;
            node.data_offset = self.data_size[p];
            self.data_size[p] += n as u64 * self.num_hands[p];
        }
        let idx = self.push(node);
        match nodes[at as usize].kind {
            KIND_ACTION => {
                let base = pending.len();
                for &child in &children[start..start + n] {
                    let next = self.expand(nodes, children, child, mask, pending);
                    pending.push(next);
                }
                self.finish_actions(idx, pending, base);
            }
            KIND_CHANCE => {
                let mut kids = [SENTINEL; 52];
                let mut free = ((1u64 << 52) - 1) & !mask;
                while free != 0 {
                    let card = free.trailing_zeros();
                    free &= free - 1;
                    let slots = self.children.len();
                    let data = self.data_size;
                    // The unique template child immediately follows its parent.
                    let first = self.expand(nodes, children, at + 1, mask | (1 << card), pending);
                    kids[card as usize] = first;
                    if nodes[at as usize].street == 2 {
                        self.copy_rivers(first as usize, slots, data, free, &mut kids);
                        break;
                    }
                }
                self.nodes[idx as usize].children_start = self.children.len() as u32;
                self.children.extend(kids);
            }
            _ => {}
        }
        idx
    }

    fn copy_rivers(
        &mut self,
        first: usize,
        slots: usize,
        data: [u64; NP],
        mut free: u64,
        kids: &mut [u32; 52],
    ) {
        let end = self.nodes.len();
        let end_slots = self.children.len();
        let stride: [u64; NP] = std::array::from_fn(|p| self.data_size[p] - data[p]);
        while free != 0 {
            let card = free.trailing_zeros();
            free &= free - 1;
            kids[card as usize] = self.nodes.len() as u32;
            let shift = (self.nodes.len() - first) as u32;
            let child_shift = (self.children.len() - slots) as u32;
            let offsets: [u64; NP] = std::array::from_fn(|p| self.data_size[p] - data[p]);
            for i in first..end {
                let mut node = self.nodes[i].clone();
                if node.kind == KIND_ACTION {
                    node.children_start += child_shift;
                    node.data_offset += offsets[node.player as usize];
                }
                self.nodes.push(node);
            }
            let start = self.children.len();
            self.children.extend_from_within(slots..end_slots);
            for child in &mut self.children[start..] {
                *child += shift;
            }
            for (size, delta) in self.data_size.iter_mut().zip(stride) {
                *size += delta;
            }
        }
    }

    fn check_budget(&self, count: usize) -> Result<(), String> {
        match self.max_nodes {
            Some(cap) if count >= cap => Err(format!(
                "tree too large: over the budget of {cap} nodes; reduce sizes, raises or streets"
            )),
            _ => Ok(()),
        }
    }

    fn behind(&self, st: &St, p: usize) -> f64 {
        self.cfg.stacks[p] - (st.put[p] - self.cfg.starting_pot / NP as f64)
    }

    fn can_act(st: &St, p: usize) -> bool {
        st.live & (1 << p) != 0 && st.allin & (1 << p) == 0
    }

    fn legal_actions(&mut self, st: &St, only: Option<&[BetSize]>, tos: &mut Vec<f64>) {
        let me = st.to_act as usize;
        let hi = (0..NP)
            .filter(|&i| st.live & (1 << i) != 0)
            .map(|i| st.street_bet[i])
            .fold(0.0, f64::max);
        let facing = hi - st.street_bet[me];
        let behind = self.behind(st, me);
        // The most any other player who can still act (or is live) could match.
        let others_can_act = (0..NP).any(|i| i != me && Self::can_act(st, i));
        let cover = (0..NP)
            .filter(|&i| i != me && st.live & (1 << i) != 0)
            .map(|i| {
                st.street_bet[i]
                    + if st.allin & (1 << i) != 0 {
                        0.0
                    } else {
                        self.behind(st, i)
                    }
            })
            .fold(0.0, f64::max);
        let own_max = st.street_bet[me] + behind;
        let max_to = own_max.min(cover.max(hi));
        let old = self.cfg.old_unequal_stacks == Some(true);
        let allin_from = self.cfg.allin_threshold * if old { own_max } else { max_to };
        // All-ins for less than a full raise do not let a player who already
        // acted raise again, unless together they add up to one.
        let reopened =
            old || st.faced[me].is_none_or(|faced| hi - faced >= st.last_increment - self.eps);
        let sizing = &self.cfg.sizing[me][st.street as usize];
        let out = &mut self.actions;
        tos.clear();
        if facing > self.eps {
            out.push(Action::Fold);
            out.push(Action::Call(hi.min(own_max)));
            let can_raise = behind > facing + self.eps
                && st.num_raises < self.cfg.max_raises
                && reopened
                && others_can_act
                && max_to > hi + self.eps;
            if can_raise {
                let pot_after_call: f64 = st.put.iter().sum::<f64>() + facing;
                let min_to = hi + st.last_increment.max(self.eps);
                for s in only.unwrap_or(&sizing.raise) {
                    let mut to = match s {
                        BetSize::PotPct(p) => hi + p / 100.0 * pot_after_call,
                        BetSize::PrevMult(m) => hi * m,
                        BetSize::AllIn => max_to,
                        BetSize::Geometric(n, most) => {
                            geometric_to(*n, *most, st.street, hi, pot_after_call, max_to)
                        }
                        BetSize::AllInUpTo(p) if !allin_within(max_to - hi, *p, pot_after_call) => {
                            continue
                        }
                        BetSize::AllInUpTo(_) => max_to,
                    };
                    if to < min_to {
                        to = min_to;
                    }
                    if to >= max_to - self.eps || to >= allin_from - self.eps {
                        to = max_to;
                    }
                    if to > hi + self.eps {
                        tos.push(to);
                    }
                }
                if only.is_none() && self.cfg.add_allin {
                    tos.push(max_to);
                }
                dedupe(tos);
                out.extend(tos.iter().copied().map(Action::Raise));
            }
        } else {
            out.push(Action::Check);
            if behind > self.eps && others_can_act && max_to > self.eps {
                let pot: f64 = st.put.iter().sum();
                for s in only.unwrap_or(&sizing.bet) {
                    let mut to = match s {
                        BetSize::PotPct(p) => p / 100.0 * pot,
                        BetSize::AllIn => max_to,
                        BetSize::Geometric(n, most) => {
                            geometric_to(*n, *most, st.street, 0.0, pot, max_to)
                        }
                        BetSize::AllInUpTo(p) if allin_within(max_to, *p, pot) => max_to,
                        BetSize::AllInUpTo(_) | BetSize::PrevMult(_) => continue,
                    };
                    if to <= self.eps {
                        continue;
                    }
                    if to >= max_to - self.eps || to >= allin_from - self.eps {
                        to = max_to;
                    }
                    tos.push(to);
                }
                if only.is_none() && self.cfg.add_allin {
                    tos.push(max_to);
                }
                dedupe(tos);
                out.extend(tos.iter().copied().map(Action::Bet));
            }
        }
    }

    fn push(&mut self, n: MwNode) -> u32 {
        self.nodes.push(n);
        (self.nodes.len() - 1) as u32
    }

    fn action_node(
        &mut self,
        st: St,
        only: Option<&[BetSize]>,
        plan: &mut Plan,
    ) -> Result<u32, String> {
        plan.last_check = self.nodes.len() + plan.extra_nodes;
        self.check_budget(plan.last_check)?;
        let start = self.actions.len();
        self.legal_actions(&st, only, &mut plan.targets);
        let n = self.actions.len() - start;
        if n == 0 || n > 250 {
            return Err(format!("invalid action count {n} during tree build"));
        }
        let me = st.to_act as usize;
        let actions_start = start as u32;
        let data_offset = self.data_size[me];
        self.data_size[me] += n as u64 * self.num_hands[me];
        let idx = self.push(MwNode {
            kind: KIND_ACTION,
            player: st.to_act,
            street: st.street,
            num_children: n as u8,
            live: st.live,
            children_start: 0,
            actions_start,
            data_offset,
            put: st.put.map(|x| x as f32),
        });
        let base = plan.pending.len();
        for i in start..start + n {
            let kid = self.apply(&st, self.actions[i], plan)?;
            plan.pending.push(kid);
        }
        self.finish_actions(idx, &mut plan.pending, base);
        Ok(idx)
    }

    fn finish_actions(&mut self, idx: u32, pending: &mut Vec<u32>, base: usize) {
        self.nodes[idx as usize].children_start = self.children.len() as u32;
        self.children.extend_from_slice(&pending[base..]);
        pending.truncate(base);
    }

    fn play(&self, st0: &St, a: Action) -> St {
        let mut st = st0.clone();
        let me = st.to_act as usize;
        let hi = (0..NP)
            .filter(|&i| st.live & (1 << i) != 0)
            .map(|i| st.street_bet[i])
            .fold(0.0, f64::max);
        st.faced[me] = Some(hi);
        match a {
            Action::Fold => {
                st.live &= !(1 << me);
                st.acted[me] = true;
            }
            Action::Check => st.acted[me] = true,
            Action::Call(to) => {
                st.put[me] += to - st.street_bet[me];
                st.street_bet[me] = to;
                st.acted[me] = true;
                if self.behind(&st, me) <= self.eps {
                    st.allin |= 1 << me;
                }
            }
            Action::Bet(to) | Action::Raise(to) => {
                st.faced[me] = Some(to);
                st.last_increment = st.last_increment.max(to - hi);
                if matches!(a, Action::Raise(_)) {
                    st.num_raises += 1;
                }
                st.put[me] += to - st.street_bet[me];
                st.street_bet[me] = to;
                st.acted = [false; NP];
                st.acted[me] = true;
                if self.behind(&st, me) <= self.eps {
                    st.allin |= 1 << me;
                }
            }
        }
        st
    }

    fn apply(&mut self, st0: &St, a: Action, plan: &mut Plan) -> Result<u32, String> {
        let mut st = self.play(st0, a);
        if st.live.count_ones() == 1 {
            return Ok(self.terminal(KIND_TERM_FOLD, &st));
        }
        if self.street_over(&st) {
            return self.street_end(st, plan);
        }
        match self.next_actor(&st, st.to_act as usize) {
            Some(n) => {
                st.to_act = n as u8;
                self.action_node(st, None, plan)
            }
            None => self.street_end(st, plan),
        }
    }

    fn street_over(&self, st: &St) -> bool {
        let hi = (0..NP)
            .filter(|&i| st.live & (1 << i) != 0)
            .map(|i| st.street_bet[i])
            .fold(0.0, f64::max);
        (0..NP)
            .all(|i| !Self::can_act(st, i) || (st.acted[i] && (st.street_bet[i] - hi).abs() < 1e-7))
    }

    fn next_actor(&self, st: &St, from: usize) -> Option<usize> {
        (1..=NP)
            .map(|k| (from + k) % NP)
            .find(|&j| Self::can_act(st, j))
    }

    fn street_end(&mut self, mut st: St, plan: &mut Plan) -> Result<u32, String> {
        if st.street == 2 {
            return Ok(self.terminal(KIND_TERM_SHOWDOWN, &st));
        }
        plan.last_check = self.nodes.len() + plan.extra_nodes;
        self.check_budget(plan.last_check)?;
        let active = (0..NP).filter(|&i| Self::can_act(&st, i)).count();
        let next = st.street + 1;
        let idx = self.push(MwNode {
            kind: KIND_CHANCE,
            player: 0,
            street: next,
            num_children: 52,
            live: st.live,
            children_start: 0,
            actions_start: 0,
            data_offset: 0,
            put: st.put.map(|x| x as f32),
        });
        let mut kids = [SENTINEL; 52];
        let free = ((1u64 << 52) - 1) & !(self.board_mask | st.dealt);
        if free != 0 {
            let before = self.nodes.len() + plan.extra_nodes;
            let slots = self.children.len() + plan.extra_children;
            let card = free.trailing_zeros();
            st.next_street();
            st.dealt |= 1u64 << card;
            kids[card as usize] = if active <= 1 {
                self.street_end(st, plan)?
            } else {
                st.to_act = self.next_actor(&st, NP - 1).unwrap() as u8;
                self.action_node(st, None, plan)?
            };
            if !self.one_card {
                let copies = free.count_ones() as usize - 1;
                let extra = copies * (self.nodes.len() + plan.extra_nodes - before);
                plan.extra_nodes += extra;
                plan.extra_children += copies * (self.children.len() + plan.extra_children - slots);
                // The original builder checks before decisions and deals only.
                // A run of terminal nodes may legally take it past the cap.
                if plan.last_check >= before {
                    plan.last_check += extra;
                    self.check_budget(plan.last_check)?;
                }
            }
        }
        let start = self.children.len() as u32;
        self.children.extend(kids);
        self.nodes[idx as usize].children_start = start;
        Ok(idx)
    }

    fn terminal(&mut self, kind: u8, st: &St) -> u32 {
        self.push(MwNode {
            kind,
            player: 0,
            street: st.street,
            num_children: 0,
            live: st.live,
            children_start: 0,
            actions_start: 0,
            data_offset: 0,
            put: st.put.map(|x| x as f32),
        })
    }
}

fn dedupe(v: &mut Vec<f64>) {
    v.sort_by(f64::total_cmp);
    v.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
}

/// Payoff table for player `p` at a terminal: `pay[cq][cr]` is p's net chip
/// result given each opponent's hand relative to p's — 0 = the opponent's
/// hand is weaker (p beats it), 1 = tied, 2 = stronger. `q < r` are the
/// other two players. Folded players' categories do not matter (their rows/columns are
/// constant). Side pots are resolved layer by layer from the contributions;
/// rake is charged on the contested pot (uncalled excess is returned) and
/// taken from each contested layer in proportion to its size.
pub fn payoff_table(node: &MwNode, p: usize, rake_pct: f64, rake_cap: f64) -> [[f64; 3]; 3] {
    let put = node.put.map(|x| x as f64);
    let live = node.live;
    let (q, r) = others(p);
    // Distinct contribution levels, ascending.
    let mut levels: Vec<f64> = put.to_vec();
    levels.sort_by(f64::total_cmp);
    levels.dedup_by(|a, b| (*a - *b).abs() < 1e-7);
    // Layers: (amount, contenders mask)
    let mut layers: Vec<(f64, u8)> = Vec::new();
    let mut prev = 0.0;
    for &lv in &levels {
        let payers = (0..NP).filter(|&i| put[i] >= lv - 1e-7).count() as f64;
        let amount = (lv - prev) * payers;
        let mut contenders = 0u8;
        for (i, &put_i) in put.iter().enumerate() {
            if live & (1 << i) != 0 && put_i >= lv - 1e-7 {
                contenders |= 1 << i;
            }
        }
        if amount > 0.0 {
            layers.push((amount, contenders));
        }
        prev = lv;
    }
    // Contested = layers with 2+ payers and at least one contender; a layer
    // only one player paid into (with nobody else live in it) is returned.
    let total: f64 = layers.iter().map(|l| l.0).sum();
    let returned: f64 = layers
        .iter()
        .zip(levels.iter())
        .filter(|((_, c), &lv)| {
            c.count_ones() <= 1 && (0..NP).filter(|&i| put[i] >= lv - 1e-7).count() == 1
        })
        .map(|(l, _)| l.0)
        .sum();
    let contested = total - returned;
    let mut rake = rake_pct * contested;
    if rake_cap > 0.0 {
        rake = rake.min(rake_cap);
    }
    let rake_frac = if contested > 0.0 {
        rake / contested
    } else {
        0.0
    };
    let mut pay = [[0.0; 3]; 3];
    for (cq, prow) in pay.iter_mut().enumerate() {
        for (cr, entry) in prow.iter_mut().enumerate() {
            let mut won = 0.0;
            for (k, &(amount, cont)) in layers.iter().enumerate() {
                let lv = levels[k];
                let single =
                    (0..NP).filter(|&i| put[i] >= lv - 1e-7).count() == 1 && cont.count_ones() <= 1;
                let net = if single {
                    amount
                } else {
                    amount * (1.0 - rake_frac)
                };
                if cont & (1 << p) == 0 {
                    continue;
                }
                // p contends: is p best among contenders, and with how many ties?
                let mut best = true;
                let mut ties = 1.0;
                for (o, c) in [(q, cq), (r, cr)] {
                    if cont & (1 << o) == 0 {
                        continue;
                    }
                    match c {
                        0 => {}
                        1 => ties += 1.0,
                        _ => best = false,
                    }
                }
                if best {
                    won += net / ties;
                }
            }
            *entry = won - put[p];
        }
    }
    pay
}

/// The two players other than `p`, ascending.
#[inline]
pub fn others(p: usize) -> (usize, usize) {
    match p {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_card_budget_and_last_unchecked_terminal() {
        let cfg = MwTreeConfig::uniform(30.0, 90.0, &[], &[]);
        let one = |cap| MwTreeBuilder::build_with(&cfg, 7, 0, [1, 2, 3], Some(cap), true);
        let tree = one(11).unwrap();
        assert_eq!(tree.nodes.len(), 12);
        assert!(one(10).is_err());
        for (i, card) in [(3, 3), (7, 4)] {
            let chance = &tree.nodes[i];
            assert_eq!(chance.kind, KIND_CHANCE);
            for c in 0..52 {
                assert_eq!(
                    tree.child(chance, c),
                    if c == card { i as u32 + 1 } else { SENTINEL }
                );
            }
        }
        assert_eq!(
            MwTreeBuilder::measure(&cfg, 7, 0, [1, 2, 3], Some(11)).unwrap(),
            [(4, 6); 3]
        );
    }
}
