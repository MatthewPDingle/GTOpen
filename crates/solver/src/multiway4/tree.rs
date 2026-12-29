//! One betting tree for all boards. Chance has just one successor here.
//! The runout selects a distinct copy of every decision's strategy block.

use crate::{
    icm::postflop::PostflopIcm,
    tree::{allin_within, geometric_fault, geometric_to, Action, BetSize, StreetSizing},
};
use serde::{Deserialize, Serialize};

pub const NP: usize = 4;
const ALL: u8 = (1 << NP) - 1;
const EPS: f64 = 1e-9;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Mw4TreeConfig {
    pub starting_pot: f64,
    /// Behind at the root. The root pot itself goes into the main pot.
    pub stacks: [f64; NP],
    /// In seat order, then flop, turn, river. As in the three-player
    /// tree, all leads use the bet menu and donk lists are ignored.
    pub sizing: [[StreetSizing; 3]; NP],
    pub allin_threshold: f64,
    #[serde(default)]
    pub add_allin: bool,
    pub max_raises: u8,
    /// Fraction, e.g. 0.05. Cap zero means uncapped.
    #[serde(default)]
    pub rake_pct: f64,
    #[serde(default)]
    pub rake_cap: f64,
    #[serde(default)]
    pub icm: Option<PostflopIcm>,
}

impl Mw4TreeConfig {
    pub fn uniform(pot: f64, stack: f64, bets: &[BetSize], raises: &[BetSize]) -> Self {
        Self {
            starting_pot: pot,
            stacks: [stack; NP],
            sizing: std::array::from_fn(|_| {
                std::array::from_fn(|_| StreetSizing {
                    bet: bets.to_vec(),
                    raise: raises.to_vec(),
                    donk: vec![],
                })
            }),
            allin_threshold: 0.85,
            add_allin: false,
            max_raises: 2,
            rake_pct: 0.0,
            rake_cap: 0.0,
            icm: None,
        }
    }

    pub fn root_put(&self) -> f64 {
        self.starting_pot / NP as f64
    }

    /// No flop, no drop. The cap applies once to all matched chips.
    /// All trees built here start with at least three public cards.
    pub fn rake(&self, matched: f64, board_cards: usize) -> f64 {
        if board_cards < 3 {
            return 0.0;
        }
        let drop = self.rake_pct * matched;
        if self.rake_cap > 0.0 {
            drop.min(self.rake_cap)
        } else {
            drop
        }
    }

    fn validate(&self) -> Result<(), String> {
        if self
            .stacks
            .iter()
            .chain([&self.starting_pot])
            .any(|&v| v <= EPS || !v.is_finite())
            || !(self.stacks.iter().sum::<f64>() + self.starting_pot).is_finite()
        {
            return Err("pot and stacks must be positive finite chip amounts".into());
        }
        if !(0.0..1.0).contains(&self.rake_pct) || !self.rake_cap.is_finite() || self.rake_cap < 0.0
        {
            return Err("expected rake fraction in [0,1) and nonnegative cap".into());
        }
        if !(self.allin_threshold > 0.0 && self.allin_threshold <= 1.0) {
            return Err("expected all-in threshold in (0,1]".into());
        }
        for menu in self.sizing.iter().flatten() {
            for (list, raising) in [(&menu.bet, false), (&menu.raise, true)] {
                for size in list {
                    match size {
                        BetSize::PotPct(p) | BetSize::AllInUpTo(p) if p.is_finite() && *p > 0.0 => {
                        }
                        BetSize::PrevMult(m) if raising && m.is_finite() && *m > 1.0 => {}
                        BetSize::AllIn => {}
                        BetSize::Geometric(n, most) if geometric_fault(*n, *most).is_none() => {}
                        _ => return Err(format!("invalid bet or raise size {size:?}")),
                    }
                }
            }
        }
        if let Some(icm) = &self.icm {
            if icm.behind.is_some() {
                return Err(
                    "four-player ICM takes stacks from the tree, leave behind unset".into(),
                );
            }
            icm.validate(
                NP,
                self.stacks.into_iter().fold(f64::INFINITY, f64::min),
                self.rake_pct,
            )?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Action(usize),
    /// Index of the first node on the next street.
    Chance(usize),
    Fold,
    Showdown,
}

#[derive(Debug)]
pub struct Node {
    pub kind: Kind,
    pub street: u8,
    pub live: u8,
    /// Each seat's contribution, including one fourth of the starting pot.
    pub put: [f64; NP],
    pub actions: Vec<(Action, usize)>,
    pub(super) offset: u64,
    pub(super) block: u32,
}

#[derive(Debug, Default)]
pub struct Tree {
    pub nodes: Vec<Node>,
    pub entries: u64,
    pub blocks: u32,
}

#[derive(Clone, Copy)]
struct State {
    street: u8,
    live: u8,
    acted: u8,
    /// Contributions as of the start of this street.
    start: [f64; NP],
    bet: [f64; NP],
    increment: f64,
    raises: u8,
}

impl State {
    fn put(self) -> [f64; NP] {
        std::array::from_fn(|i| self.start[i] + self.bet[i])
    }
    fn high(self) -> f64 {
        self.bet.into_iter().fold(0.0, f64::max)
    }
}

struct Builder<'a> {
    tree: Tree,
    cfg: &'a Mw4TreeConfig,
    hands: [usize; NP],
    /// Number of ordered public runouts on each street below the root.
    runs: [u32; 3],
    limit: usize,
}

impl Tree {
    pub(super) fn build(
        cfg: &Mw4TreeConfig,
        root: u8,
        hands: [usize; NP],
        available: u32,
        max_nodes: Option<usize>,
    ) -> Result<Self, String> {
        cfg.validate()?;
        let mut runs = [1; 3];
        for i in root as usize..2 {
            runs[i + 1] = runs[i] * (available - (i as u32 - root as u32));
        }
        let mut b = Builder {
            tree: Tree::default(),
            cfg,
            hands,
            runs,
            limit: max_nodes.unwrap_or(usize::MAX),
        };
        b.build(
            State {
                street: root,
                live: ALL,
                acted: 0,
                start: [cfg.root_put(); NP],
                bet: [0.0; NP],
                increment: 0.0,
                raises: 0,
            },
            0,
        )?;
        b.tree.validate_arenas()?;
        Ok(b.tree)
    }

    // Store takes u64 lengths but indexes each backing allocation with
    // usize, including in its unchecked parallel slices. Validate the
    // largest element width and every scale array before a spot exists.
    fn validate_arenas(&self) -> Result<(), String> {
        let data = arena_size(self.entries, isize::MAX as usize)?;
        let scales = arena_size(u64::from(self.blocks), isize::MAX as usize)?;
        // The byte budget also has to represent all three PCFR+ stores.
        data.checked_mul(3).ok_or("F32 arena budget overflow")?;
        (data / 2)
            .checked_add(scales)
            .and_then(|bytes| bytes.checked_mul(3))
            .ok_or("compressed arena budget overflow")?;
        Ok(())
    }
}

fn arena_size(count: u64, limit: usize) -> Result<u64, String> {
    let len = usize::try_from(count).map_err(|_| "arena length exceeds address space")?;
    let bytes = len
        .checked_mul(size_of::<f32>())
        .filter(|&n| n <= limit)
        .ok_or("arena exceeds allocation limit")?;
    Ok(bytes as u64)
}

fn decision_entries(actions: usize, hands: usize, runs: u32) -> Result<u64, String> {
    actions
        .checked_mul(hands)
        .and_then(|len| (len as u64).checked_mul(u64::from(runs)))
        .ok_or_else(|| "too many entries at one decision".into())
}

#[test]
fn arena_bounds_are_checked_without_allocating() {
    let limit32 = i32::MAX as usize;
    let last = (limit32 / size_of::<f32>()) as u64;
    assert_eq!(arena_size(last, limit32).unwrap(), last * 4);
    assert!(arena_size(last + 1, limit32).is_err());
    // 1,168 hands and 26 river leads in the audit's flop tree.
    assert!(arena_size(4_296_754_304, limit32).is_err());
    assert!(arena_size(u64::MAX, isize::MAX as usize).is_err());
    assert!(decision_entries(usize::MAX, 2, 1).is_err());
    #[cfg(target_pointer_width = "64")]
    {
        assert!(decision_entries(usize::MAX, 1, u32::MAX).is_err());
        let oversized = Tree {
            entries: (isize::MAX as u64) / 4,
            ..Tree::default()
        };
        assert!(oversized.validate_arenas().is_err()); // three stores overflow u64
    }
}

impl Builder<'_> {
    fn max_bet(&self, st: State, p: usize) -> f64 {
        self.cfg.stacks[p] + self.cfg.root_put() - st.start[p]
    }

    fn actions(&self, st: State, p: usize, active: u8) -> Vec<Action> {
        let hi = st.high();
        let facing = hi - st.bet[p];
        let own = self.max_bet(st, p);
        let mut actions = if facing > EPS {
            vec![Action::Fold, Action::Call(own.min(hi))]
        } else {
            vec![Action::Check]
        };
        // One or several short shoves only reopen betting once the player
        // is facing a full raise since their own last decision.
        if active.count_ones() < 2
            || (hi > EPS
                && (st.raises >= self.cfg.max_raises
                    || (st.acted & (1 << p) != 0 && facing + EPS < st.increment)))
        {
            return actions;
        }
        let cover = (0..NP)
            .filter(|&i| i != p && active & (1 << i) != 0)
            .map(|i| self.max_bet(st, i))
            .fold(0.0, f64::max);
        let cap = own.min(cover);
        if cap <= hi + EPS {
            return actions;
        }
        let menu = &self.cfg.sizing[p][st.street as usize];
        let sizes = if hi > EPS { &menu.raise } else { &menu.bet };
        let pot = st.put().iter().sum::<f64>() + facing;
        let mut amounts = Vec::new();
        for size in sizes
            .iter()
            .copied()
            .chain(self.cfg.add_allin.then_some(BetSize::AllIn))
        {
            let to = match size {
                BetSize::PotPct(x) => hi + pot * (x / 100.0),
                BetSize::PrevMult(x) => hi * x,
                BetSize::AllIn => cap,
                BetSize::Geometric(n, most) => geometric_to(n, most, st.street, hi, pot, cap),
                BetSize::AllInUpTo(x) if !allin_within(cap - hi, x, pot) => continue,
                BetSize::AllInUpTo(_) => cap,
            }
            .max(hi + st.increment);
            let to = if to + EPS >= (own * self.cfg.allin_threshold).min(cap) {
                cap
            } else {
                to
            };
            if to > hi + EPS {
                amounts.push(to);
            }
        }
        amounts.sort_unstable_by(f64::total_cmp);
        amounts.dedup_by(|a, b| (*a - *b).abs() <= EPS);
        actions.extend(amounts.into_iter().map(|to| {
            if hi > EPS {
                Action::Raise(to)
            } else {
                Action::Bet(to)
            }
        }));
        actions
    }

    fn build(&mut self, st: State, first: usize) -> Result<usize, String> {
        let runs = self.runs[st.street as usize];
        self.limit = self
            .limit
            .checked_sub(runs as usize)
            .ok_or("four-player tree exceeds node budget")?;
        let idx = self.tree.nodes.len();
        let put = st.put();
        self.tree.nodes.push(Node {
            put,
            live: st.live,
            street: st.street,
            kind: Kind::Fold,
            actions: vec![],
            offset: self.tree.entries,
            block: self.tree.blocks,
        });
        if st.live.count_ones() == 1 {
            return Ok(idx);
        }
        let mut active = st.live;
        for i in 0..NP {
            if st.bet[i] + EPS >= self.max_bet(st, i) {
                active &= !(1 << i);
            }
        }
        let hi = st.high();
        let actor = (first..first + NP).map(|p| p % NP).find(|&p| {
            active & (1 << p) != 0
                && (st.bet[p] + EPS < hi || (st.acted & (1 << p) == 0 && active.count_ones() > 1))
        });
        if let Some(p) = actor {
            let actions = self.actions(st, p, active);
            self.tree.blocks = self
                .tree
                .blocks
                .checked_add(runs)
                .ok_or("too many strategy blocks")?;
            self.tree.entries = self
                .tree
                .entries
                .checked_add(decision_entries(actions.len(), self.hands[p], runs)?)
                .ok_or("too many strategy entries")?;
            self.tree.nodes[idx].kind = Kind::Action(p);
            for action in actions {
                let mut next = st;
                next.acted |= 1 << p;
                match action {
                    Action::Fold => next.live &= !(1 << p),
                    Action::Check => {}
                    Action::Call(to) => next.bet[p] = to,
                    Action::Bet(to) | Action::Raise(to) => {
                        next.bet[p] = to;
                        next.increment = st.increment.max(to - hi);
                        next.raises += matches!(action, Action::Raise(_)) as u8;
                    }
                }
                let child = self.build(next, (p + 1) % NP)?;
                self.tree.nodes[idx].actions.push((action, child));
            }
        } else if st.street == 2 {
            self.tree.nodes[idx].kind = Kind::Showdown;
        } else {
            let next = State {
                street: st.street + 1,
                live: st.live,
                start: put,
                bet: [0.0; NP],
                increment: 0.0,
                raises: 0,
                acted: 0,
            };
            let child = self.build(next, 0)?;
            self.tree.nodes[idx].kind = Kind::Chance(child);
        }
        Ok(idx)
    }
}
