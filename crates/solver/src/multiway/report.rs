//! Line summaries of a solved three-player board: what a flop report keeps of
//! each flop. The same keys, depths and weighting as the two-player
//! `crate::report`, with a number per seat. A player who folded on the way is
//! marked `out` and has no numbers. EVs count from giving up the pot, as in
//! Browse (`query::display_ev`): in chips, without rake, those of the players
//! still in it add up to the pot.

use std::collections::BTreeMap;

use rayon::prelude::*;

use super::{
    eval::{compatible_mass, showdown_equity, terminal_cfv},
    game::MwSpot,
    query::{action_views, display_ev, pot_worth},
    solver::{Dealt, MwSolver},
    tree::{MwNode, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, NP},
};
use crate::{
    report::{add, after, Cats, Line, LineSummary, Lines, Look, Seat, Step},
    tree::SENTINEL,
};

/// Where the walk is.
#[derive(Clone, Copy)]
struct At<'a> {
    node: u32,
    /// The node among `Lines::steps`.
    step: usize,
    reach: [&'a [f32]; NP],
    dealt: Dealt,
    /// The player who has just acted, and what they meet: the others' hands
    /// are what they were before.
    acted: Option<(usize, &'a Met)>,
}

/// What a player's hands meet: the mass of the other players' hands, and the
/// equity against them where the line keeps it.
struct Met {
    mass: Vec<f32>,
    eq: Option<Vec<f32>>,
}

struct Walk<'a> {
    solver: &'a MwSolver,
    spot: &'a MwSpot,
    lines: Lines<NP>,
    cats: Cats<'a, NP>,
}

impl MwSolver {
    /// Line summaries for every recorded node of this solved board. Call
    /// `ensure_symmetric()` first so every card branch carries its strategy.
    pub fn report_lines(&self) -> BTreeMap<String, LineSummary> {
        let spot = &*self.spot;
        let chips = spot.tree.config.chip_ev();
        let look = |i: u32| {
            let node = &spot.tree.nodes[i as usize];
            let children = &spot.tree.children[node.children_start as usize..];
            let pot = node.put.iter().map(|&x| x as f64).sum();
            let worth = || pot_worth(self, node, node.live);
            Look {
                kind: node.kind,
                player: node.player,
                street: node.street,
                pot,
                worth: chips.then_some([pot; NP]).or_else(worth),
                actions: action_views(self, i),
                out: std::array::from_fn(|p| node.live & (1 << p) == 0),
                next: after(node.kind, node.num_children, children),
            }
        };
        let walk = Walk {
            solver: self,
            spot,
            lines: Lines::new(spot.board.len(), &look),
            cats: Cats::new(&spot.board, &spot.hands),
        };
        let mut sums = vec![0f64; walk.lines.len];
        let at = At {
            node: 0,
            step: 0,
            reach: spot.weights.each_ref().map(|w| &w[..]),
            dealt: Dealt::default(),
            acted: None,
        };
        walk.below(at, &mut sums);
        walk.lines.finish(&sums)
    }
}

impl Walk<'_> {
    /// Every player's counterfactual values below a node under the average
    /// strategies, adding to the `sums` of its line and of those after it.
    ///
    /// Where somebody's range never gets, nothing counts for anybody: the
    /// lines are still there (they can be opened, at 0%), but nothing is
    /// worked out.
    fn below(&self, at: At, sums: &mut [f64]) -> [Vec<f32>; NP] {
        let (spot, step) = (self.spot, &self.lines.steps[at.step]);
        let node = &spot.tree.nodes[at.node as usize];
        let mut cfv: [Vec<f32>; NP] = std::array::from_fn(|p| vec![0f32; spot.hands[p].len()]);
        if at.reach.iter().any(|r| r.iter().all(|&x| x <= 0.0)) {
            self.unplayed(step, at.dealt, sums);
            return cfv;
        }
        let (line, sums, after) = self.line(step, sums);
        match node.kind {
            KIND_TERM_FOLD | KIND_TERM_SHOWDOWN => {
                for (p, v) in cfv.iter_mut().enumerate() {
                    let dealt = at.dealt.as_slice();
                    terminal_cfv::<f64>(spot, node, dealt, p, at.reach, v, None);
                }
            }
            KIND_CHANCE => {
                let child = |c: u8| spot.tree.children[node.children_start as usize + c as usize];
                let cards: Vec<u8> = (0..52u8)
                    .filter(|&c| child(c) != SENTINEL && !at.dealt.contains(c))
                    .collect();
                let run = |&c: &u8| {
                    let holds = |p: usize, i: usize| spot.hands[p][i].mask & (1u64 << c) != 0;
                    let reach: [Vec<f32>; NP] = std::array::from_fn(|p| {
                        let r = at.reach[p].iter().enumerate();
                        r.map(|(i, &x)| if holds(p, i) { 0.0 } else { x }).collect()
                    });
                    let next = At {
                        node: child(c),
                        step: step.next,
                        reach: reach.each_ref().map(|r| &r[..]),
                        dealt: at.dealt.push(c),
                        acted: None,
                    };
                    let mut sums = vec![0f64; after.len()];
                    let mut v = self.below(next, &mut sums);
                    // a hand holding the dealt card does not exist here
                    for (p, v) in v.iter_mut().enumerate() {
                        for (i, x) in v.iter_mut().enumerate() {
                            if holds(p, i) {
                                *x = 0.0;
                            }
                        }
                    }
                    (v, sums)
                };
                // (the last card of a bare runout is too little to share out)
                let last = |&c: &u8| spot.tree.nodes[child(c) as usize].kind == KIND_TERM_SHOWDOWN;
                let results: Vec<([Vec<f32>; NP], Vec<f64>)> = if cards.first().is_some_and(last) {
                    cards.iter().map(run).collect()
                } else {
                    cards.par_iter().map(run).collect()
                };
                for (v, part) in results {
                    for (sum, v) in cfv.iter_mut().zip(&v) {
                        add(sum, v);
                    }
                    add(after, &part);
                }
                // 52 - board - 6 hole cards: turn 43, river 42
                let inv = 1.0 / (44 - node.street as i32) as f32;
                cfv.iter_mut().flatten().for_each(|x| *x *= inv);
                if let Some(line) = line {
                    // EV going INTO the street, for the ribbon
                    let met = self.met(node, at, Some(line));
                    self.note(line, sums, node, at, &cfv, &met, None, &[]);
                }
            }
            KIND_ACTION => {
                let q = node.player as usize;
                let nh = spot.hands[q].len();
                let sigma = self.solver.average_strategy(at.node);
                let met = self.met(node, at, line);
                // how much of each hand takes each action
                let mut taken = sigma.clone();
                for taken in taken.chunks_exact_mut(nh) {
                    taken.iter_mut().zip(at.reach[q]).for_each(|(x, r)| *x *= r);
                }
                let run = |(a, (step, sums)): (usize, (usize, &mut [f64]))| {
                    let mut reach = at.reach;
                    reach[q] = &taken[a * nh..][..nh];
                    let next = At {
                        node: spot.tree.child(node, a),
                        step,
                        reach,
                        dealt: at.dealt,
                        acted: self.what(q, at, &met).map(|met| (q, met)),
                    };
                    self.below(next, sums)
                };
                // with prizes or a side game the actor's EVs count from a fold
                let mut each = Vec::new();
                let keep = |(v, play): ([Vec<f32>; NP], &[f32])| {
                    for (p, (sum, v)) in cfv.iter_mut().zip(&v).enumerate() {
                        if p == q {
                            for ((x, y), s) in sum.iter_mut().zip(v).zip(play) {
                                *x += s * y;
                            }
                        } else {
                            add(sum, v);
                        }
                    }
                    if spot.icm.is_some() {
                        each.extend(v.into_iter().nth(q));
                    }
                };
                let next = self.lines.split(step, after).enumerate();
                let plays = sigma.chunks_exact(nh);
                if at.dealt.len == 0 {
                    // the first round's branches at once: one by one, threads
                    // would wait for the last cards of each
                    let next: Vec<_> = next.collect();
                    let results: Vec<_> = next.into_par_iter().map(run).collect();
                    results.into_iter().zip(plays).for_each(keep);
                } else {
                    next.map(run).zip(plays).for_each(keep);
                }
                if let Some(line) = line {
                    self.note(line, sums, node, at, &cfv, &met, Some(&sigma), &each);
                    // a flop board's turn decision: the same numbers again
                    // under each thing this turn card did to the flop
                    if line.split {
                        line.split_turn(sums, &spot.board, at.dealt.as_slice()[0]);
                    }
                }
            }
            _ => unreachable!(),
        }
        cfv
    }

    /// The line of a step, its own `sums`, and those of the lines after it.
    fn line<'a>(
        &self,
        step: &Step,
        sums: &'a mut [f64],
    ) -> (Option<&Line<NP>>, &'a mut [f64], &'a mut [f64]) {
        let line = step.line.map(|line| &self.lines.lines[line]);
        let (own, after) = sums.split_at_mut(line.map_or(0, Line::len));
        (line, own, after)
    }

    /// The lines from a step on that nobody gets to: nothing in them but the
    /// first turn card.
    fn unplayed(&self, step: &Step, dealt: Dealt, sums: &mut [f64]) {
        let (line, sums, after) = self.line(step, sums);
        if let Some(line) = line.filter(|line| line.split) {
            line.split_turn(sums, &self.spot.board, dealt.as_slice()[0]);
        }
        if step.kind == KIND_CHANCE {
            let free = |&c: &u8| self.spot.board_mask & (1 << c) == 0 && !dealt.contains(c);
            let card = (0..52).find(free).expect("a card is left");
            self.unplayed(&self.lines.steps[step.next], dealt.push(card), after);
        } else {
            for (next, sums) in self.lines.split(step, after) {
                self.unplayed(&self.lines.steps[next], dealt, sums);
            }
        }
    }

    /// What the players still in the hand meet at a node, as far as its `line`
    /// needs it and it is not what it was before the last action.
    fn met(&self, node: &MwNode, at: At, line: Option<&Line<NP>>) -> [Option<Met>; NP] {
        std::array::from_fn(|p| {
            let line = line?;
            let known = at.acted.is_some_and(|(who, _)| who == p);
            if known || node.live & (1 << p) == 0 {
                return None;
            }
            let mut mass = vec![0f32; self.spot.hands[p].len()];
            compatible_mass(self.spot, p, at.reach, &mut mass);
            let eq = line.full.then(|| {
                let dealt = at.dealt.as_slice();
                showdown_equity(self.spot, node.live, dealt, p, at.reach, &mass)
            });
            Some(Met { mass, eq })
        })
    }

    /// What player `p` meets at a node: worked out there or before.
    fn what<'a>(&self, p: usize, at: At<'a>, met: &'a [Option<Met>; NP]) -> Option<&'a Met> {
        match at.acted {
            Some((who, met)) if who == p => Some(met),
            _ => met[p].as_ref(),
        }
    }

    /// Notes the seats still in the hand; the strategy where somebody acts
    /// (`play`), with the values of `each` action where `display_ev` asks for
    /// them.
    #[allow(clippy::too_many_arguments)]
    fn note(
        &self,
        line: &Line<NP>,
        sums: &mut [f64],
        node: &MwNode,
        at: At,
        cfv: &[Vec<f32>; NP],
        met: &[Option<Met>; NP],
        play: Option<&[f32]>,
        each: &[Vec<f32>],
    ) {
        let cats = line.full.then(|| self.cats.on(at.dealt.as_slice()));
        for p in 0..NP {
            if node.live & (1 << p) == 0 {
                continue;
            }
            let Met { mass, eq } = self.what(p, at, met).expect("worked out for the line");
            let acts = play.is_some() && p == node.player as usize;
            let each = if acts { each } else { &[] };
            let display = display_ev(self.solver, node, node.live, p, mass, each);
            let ev = |(i, &v): (usize, &f32)| display(v, i).unwrap_or(0.0) as f64;
            let seat = Seat {
                reach: at.reach[p],
                valid: &mass.iter().map(|&m| m as f64).collect::<Vec<_>>(),
                ev: &cfv[p].iter().enumerate().map(ev).collect::<Vec<_>>(),
                eq: eq.as_deref().filter(|_| line.full),
                cats: cats.map(|c| &c[p][..]),
                plays: play.filter(|_| acts),
            };
            line.note(sums, p, &seat);
        }
    }
}
