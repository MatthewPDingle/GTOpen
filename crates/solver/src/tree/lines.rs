//! Bets given or taken away one by one (`add_line` and `remove_line` in
//! docs/upi.md), on top of the size menus or in place of them. A line lists
//! what the player to act has put in since the root, action by action.

use std::cell::Cell;

use serde::{Deserialize, Serialize};

use super::{Action, BuildState, TreeBuilder, TreeConfig};

/// Both kinds of line counted.
pub(crate) const MAX_LINES: usize = 65_536;
pub(crate) const MAX_LINE_STEPS: usize = 64;

/// Changes to the size menus, in cumulative chips from the root.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TreeLines {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub add_lines: Vec<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove_lines: Vec<Vec<f64>>,
}

impl TreeConfig {
    pub fn has_lines(&self) -> bool {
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

/// Stops at the limits instead of reading a damaged save to its end.
pub(super) fn deserialize_lines<'de, D: serde::Deserializer<'de>>(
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

/// Only the paths named by a line, shared by all cards of a deal. A removal
/// follows the path without adding any of its bets, and wins over an addition.
#[derive(Default)]
pub(super) struct Lines {
    /// What each had put in at the start of the street, and the most put
    /// in now. Both count from the root. Only Actions count from the street.
    base: f64,
    high: f64,
    pass: Option<Box<Lines>>,
    bets: Vec<Lines>,
    add: bool,
    remove: bool,
    /// The removal took a bet away, at this decision on one card or another.
    removed: Cell<bool>,
}

impl Lines {
    fn at(base: f64, high: f64) -> Self {
        Self {
            base,
            high,
            ..Self::default()
        }
    }

    /// The lines whose removal found nothing, as the script gives them.
    /// `path`: the line up to here.
    pub(super) fn idle_removals(&self, path: &mut Vec<f64>, out: &mut Vec<Vec<f64>>) {
        if self.remove && !self.removed.get() {
            out.push(path.clone());
        }
        for next in self.pass.iter().map(|p| &**p).chain(&self.bets) {
            path.push(next.high);
            next.idle_removals(path, out);
            path.pop();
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

    pub(super) fn new(config: &TreeConfig, street: u8) -> Result<Self, String> {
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
pub(super) trait Changes: Copy {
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
        let none = config.same_bet();
        let allin = stack_after <= none || opp_stack_after <= none;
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
pub(super) struct LineWalk<'a> {
    node: Option<&'a Lines>,
    half: f64,
    street_base: f64,
    from_root: [f64; 2],
}

impl<'a> LineWalk<'a> {
    pub(super) fn from_path(config: &TreeConfig, root: Option<&'a Lines>, path: &[Action]) -> Self {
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

    pub(super) fn replay_stack(config: &TreeConfig, path: &[Action], player: usize) -> f64 {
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
                // (taking back a bet that a line adds counts too)
                if child.add || !near.is_empty() {
                    child.removed.set(true);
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

#[cfg(test)]
mod tests {
    use super::super::*;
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
    fn a_removal_that_finds_no_bet_is_named() {
        let mut cfg = config(
            &[&[30.0, 90.0]],
            &[
                &[30.0, 90.0],
                &[0.0, 40.0],
                &[25.0],
                &[20.0, 60.0],
                &[0.0, 0.0, 30.0],
            ],
        );
        cfg.ip[1].bet = parse_sizes("66.6666666667").unwrap();
        cfg.oop[2].bet = parse_sizes("50").unwrap();
        // (taking away the only river bet leaves a runout: still a bet found)
        let t = TreeBuilder::build(&cfg, &[0, 1, 2, 3], [2; 2]).unwrap();
        assert_eq!(t.idle_removals, [vec![20.0, 60.0], vec![25.0]]);
        assert_eq!(menu(&t, &[]), [Check, Bet(30.0)]);
        assert_eq!(menu(&t, &[1]), [Fold, Call(30.0)]);
        assert!(!serde_json::to_string(&t).unwrap().contains("idle"));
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
