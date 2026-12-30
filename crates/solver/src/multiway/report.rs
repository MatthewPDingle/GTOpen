//! Line summaries of a solved three-player board: what a flop report keeps of
//! each flop. The same keys, depths and weighting as the two-player
//! `crate::report`, with a number per seat. A player who folded on the way is
//! marked `out` and has no numbers. EVs count from giving up the pot, as in
//! Browse (`query::display_ev`): in chips, without rake, those of the players
//! still in it add up to the pot.
//!
//! Where cards differ only by their suits, the walk goes down one of them and
//! counts it for all: per-hand CFVs match bit-for-bit, and pooled line totals
//! match up to f64 summation order across twin cards.

use std::collections::BTreeMap;

use rayon::prelude::*;

use super::{
    eval::{compatible_mass, showdown_equity, terminal_cfv},
    game::MwSpot,
    query::{action_views, display_ev},
    solver::{possible_cards, Dealt, MwSolver, NextCard},
    tree::{MwNode, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, NP},
};
use crate::{
    cards::permute_card,
    report::{add, after, Cats, Line, LineSummary, Lines, Look, Seat, Step},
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
    /// Cards that differ only by their suits are still walked as one.
    as_one: bool,
    /// The turn cards that this one is walked for: the swap of suits
    /// (`MwSpot::suit_perms`) that makes each into it. Its own comes first and
    /// swaps nothing.
    twins: &'a [usize],
}

/// Every player's values, a row for each of `At::twins`: the rivers after a twin
/// add up in an order of its own, and so to last digits of its own.
type Values = [Vec<f32>; NP];

/// Row `k` of the values of a player with so many `hands`.
fn row(values: &[f32], hands: usize, k: usize) -> &[f32] {
    &values[k * hands..][..hands]
}

/// What a player's hands meet: the mass of the other players' hands, and the
/// equity against them where the line keeps it.
struct Met {
    mass: Vec<f32>,
    /// `mass` as a `Seat` has it.
    valid: Vec<f64>,
    eq: Option<Vec<f32>>,
}

struct Walk<'a> {
    solver: &'a MwSolver,
    spot: &'a MwSpot,
    lines: Lines<NP>,
    cats: Cats<'a, NP>,
    /// By card, each player's hands that hold it.
    holding: Vec<[Vec<u16>; NP]>,
}

impl MwSolver {
    /// Line summaries for every recorded node of this solved board. Call
    /// `ensure_symmetric()` first so every card branch carries its strategy.
    pub fn report_lines(&self) -> BTreeMap<String, LineSummary> {
        let spot = &*self.spot;
        let look = |i: u32| {
            let node = &spot.tree.nodes[i as usize];
            let children = &spot.tree.children[node.children_start as usize..];
            Look {
                kind: node.kind,
                player: node.player,
                street: node.street,
                pot: node.put.iter().map(|&x| x as f64).sum(),
                actions: action_views(self, i),
                out: std::array::from_fn(|p| node.live & (1 << p) == 0),
                next: after(node.kind, node.num_children, children),
            }
        };
        let holding = |c: u8| {
            spot.hands.each_ref().map(|hands| {
                let holds = |&i: &u16| hands[i as usize].mask & (1 << c) != 0;
                (0..hands.len() as u16).filter(holds).collect()
            })
        };
        let walk = Walk {
            solver: self,
            spot,
            lines: Lines::new(spot.board.len(), &look),
            cats: Cats::new(&spot.board, &spot.hands),
            holding: (0..52).map(holding).collect(),
        };
        let mut sums = vec![0f64; walk.lines.len];
        // (after a card a lock is exact on one of the twins, on the others rounded)
        let no_card = |i: &u32| spot.tree.nodes[*i as usize].street == spot.tree.root_street;
        let at = At {
            node: 0,
            step: 0,
            reach: spot.weights.each_ref().map(|w| &w[..]),
            dealt: Dealt::default(),
            acted: None,
            as_one: self.locks.keys().all(no_card),
            twins: &[0],
        };
        walk.below(at, &mut sums);
        walk.lines.finish(&sums, spot.tree.config.chip_ev())
    }
}

impl Walk<'_> {
    /// Every player's counterfactual values below a node under the average
    /// strategies, adding to the `sums` of its line and of those after it.
    ///
    /// Where somebody's range never gets, nothing counts for anybody: the
    /// lines are still there (they can be opened, at 0%), but nothing is
    /// worked out.
    fn below(&self, at: At, sums: &mut [f64]) -> Values {
        let (spot, step) = (self.spot, &self.lines.steps[at.step]);
        let node = &spot.tree.nodes[at.node as usize];
        let rows = at.twins.len();
        let mut cfv: Values = std::array::from_fn(|p| vec![0f32; rows * spot.hands[p].len()]);
        if at.reach.iter().any(|r| r.iter().all(|&x| x <= 0.0)) {
            self.unplayed(step, at.dealt, rows, sums);
            return cfv;
        }
        let (line, sums, after) = self.line(step, sums);
        match node.kind {
            KIND_TERM_FOLD | KIND_TERM_SHOWDOWN => {
                for (p, v) in cfv.iter_mut().enumerate() {
                    let dealt = at.dealt.as_slice();
                    let (row, others) = v.split_at_mut(spot.hands[p].len());
                    terminal_cfv::<f64>(spot, node, dealt, p, at.reach, row, None);
                    let others = others.chunks_exact_mut(row.len());
                    others.for_each(|other| other.copy_from_slice(row));
                }
            }
            KIND_CHANCE => {
                self.deal(node, step, at, after, &mut cfv);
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
                let mut taken = Vec::with_capacity(sigma.len());
                for play in sigma.chunks_exact(nh) {
                    taken.extend(play.iter().zip(at.reach[q]).map(|(s, r)| s * r));
                }
                let run = |(a, (step, sums)): (usize, (usize, &mut [f64]))| {
                    let mut reach = at.reach;
                    reach[q] = &taken[a * nh..][..nh];
                    let next = At {
                        node: spot.tree.child(node, a),
                        step,
                        reach,
                        acted: self.what(q, at, &met).map(|met| (q, met)),
                        ..at
                    };
                    self.below(next, sums)
                };
                // with prizes or a side game the actor's EVs count from a fold
                let mut each = Vec::new();
                let keep = |(v, play): (Values, &[f32])| {
                    for (p, (sum, v)) in cfv.iter_mut().zip(&v).enumerate() {
                        if p == q {
                            let rows = sum.chunks_exact_mut(nh).zip(v.chunks_exact(nh));
                            for (sum, v) in rows {
                                for ((x, y), s) in sum.iter_mut().zip(v).zip(play) {
                                    *x += s * y;
                                }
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
                }
            }
            _ => unreachable!(),
        }
        cfv
    }

    /// `below` at a chance `node`: adds up what its cards bring in `cfv`, and in
    /// `after` the lines after it.
    ///
    /// Of cards that differ only by their suits the first is walked for all.
    /// What is kept after the others is a copy, their hands swapped
    /// (`MwSolver::ensure_symmetric`), so their numbers are the same once hands
    /// that turn into one another got here equally often. After a solve on a
    /// graphics card their last digits can differ: then each card is walked.
    fn deal(&self, node: &MwNode, step: &Step, at: At, after: &mut [f64], cfv: &mut Values) {
        let spot = self.spot;
        let child = |c: u8| spot.tree.children[node.children_start as usize + c as usize];
        let turn = node.street == 1;
        let mut cards = self.solver.next_cards(node, at.dealt);
        let as_one = at.as_one && self.alike(&cards, at.reach);
        if !as_one {
            for next in &mut cards {
                (next.stands, next.swap) = (next.card, 0);
            }
        }
        let walked = cards.iter().filter(|next| next.card == next.stands);
        let walked: Vec<u8> = walked.map(|next| next.card).collect();
        let run = |&c: &u8| {
            let mut reach = at.reach.map(<[f32]>::to_vec);
            self.take_out(c, &mut reach);
            let twins = cards.iter().filter(|next| next.stands == c);
            let twins: Vec<usize> = twins.map(|next| next.swap).collect();
            let next = At {
                node: child(c),
                step: step.next,
                reach: reach.each_ref().map(|r| &r[..]),
                dealt: at.dealt.push(c),
                acted: None,
                as_one,
                // (no card adds up after a river: its values are its twins' too)
                twins: if turn { &twins } else { &[0] },
            };
            let mut sums = vec![0f64; after.len()];
            let mut v = self.below(next, &mut sums);
            // a hand holding the dealt card does not exist here
            self.take_out(c, &mut v);
            // The lines after a turn card have its twins in them already. Those
            // after a river have it alone, after the first of the turn's twins.
            let alone = twins.len() * at.twins.len();
            let times = if turn { 1 } else { alone };
            (v, sums, times as f64)
        };
        // (the last card of a bare runout is too little to share out)
        let last = |&c: &u8| spot.tree.nodes[child(c) as usize].kind == KIND_TERM_SHOWDOWN;
        let results: Vec<(Values, Vec<f64>, f64)> = if walked.first().is_some_and(last) {
            walked.iter().map(run).collect()
        } else {
            walked.par_iter().map(run).collect()
        };
        for (_, part, times) in &results {
            let sums = after.iter_mut().zip(part);
            sums.for_each(|(sum, x)| *sum += x * times);
        }
        // by card: its values, which row of them, and the swap to read it by
        let mut by_card = [None; 52];
        for (k, next) in cards.iter().enumerate() {
            let of = walked.iter().position(|&c| c == next.stands).unwrap();
            let before = cards[..k].iter().filter(|x| x.stands == next.stands);
            let own = if turn { before.count() } else { 0 };
            by_card[next.card as usize] = Some((&results[of].0, own, next.swap));
        }
        let inv = 1.0 / possible_cards(node);
        for (p, sums) in cfv.iter_mut().enumerate() {
            let nh = spot.hands[p].len();
            for (sum, &twin) in sums.chunks_exact_mut(nh).zip(at.twins) {
                // the cards after this twin in their order, as they are here
                let cards = (0..52).map(|c| permute_card(c, &spot.suit_perms[twin]));
                for (v, own, swap) in cards.filter_map(|c| by_card[c as usize]) {
                    let v = row(&v[p], nh, own);
                    if swap == 0 {
                        add(sum, v);
                    } else {
                        let sums = sum.iter_mut().zip(&spot.hand_perm[p][swap]);
                        sums.for_each(|(x, &i)| *x += v[i as usize]);
                    }
                }
                sum.iter_mut().for_each(|x| *x *= inv);
            }
        }
    }

    /// Whether every hand got here exactly as often as those it turns into when
    /// one of the `cards` is swapped for the first of its twins.
    fn alike(&self, cards: &[NextCard], reach: [&[f32]; NP]) -> bool {
        let mut swaps: Vec<usize> = cards.iter().map(|next| next.swap).collect();
        swaps.sort_unstable();
        swaps.dedup();
        let same =
            |r: &[f32], twins: &[u16]| r.iter().zip(twins).all(|(x, &i)| *x == r[i as usize]);
        swaps.into_iter().all(|swap| {
            let mut players = reach.iter().zip(&self.spot.hand_perm);
            players.all(|(r, twins)| same(r, &twins[swap]))
        })
    }

    /// Zeroes, in every row of each player's `numbers`, the hands that hold a
    /// card.
    fn take_out(&self, card: u8, numbers: &mut Values) {
        for (p, numbers) in numbers.iter_mut().enumerate() {
            for row in numbers.chunks_exact_mut(self.spot.hands[p].len()) {
                let hands = self.holding[card as usize][p].iter();
                hands.for_each(|&i| row[i as usize] = 0.0);
            }
        }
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
    /// first turn card, or this one and its `twins`.
    fn unplayed(&self, step: &Step, dealt: Dealt, twins: usize, sums: &mut [f64]) {
        let (line, sums, after) = self.line(step, sums);
        if let Some(line) = line {
            self.each_twin(line, sums, dealt, twins, |_, _| ());
        }
        if step.kind == KIND_CHANCE {
            let free = |&c: &u8| self.spot.board_mask & (1 << c) == 0 && !dealt.contains(c);
            let card = (0..52).find(free).expect("a card is left");
            self.unplayed(&self.lines.steps[step.next], dealt.push(card), 1, after);
        } else {
            for (next, sums) in self.lines.split(step, after) {
                self.unplayed(&self.lines.steps[next], dealt, twins, sums);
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
            let valid = mass.iter().map(|&m| m as f64).collect();
            Some(Met { mass, valid, eq })
        })
    }

    /// What player `p` meets at a node: worked out there or before.
    fn what<'a>(&self, p: usize, at: At<'a>, met: &'a [Option<Met>; NP]) -> Option<&'a Met> {
        match at.acted {
            Some((who, met)) if who == p => Some(met),
            _ => met[p].as_ref(),
        }
    }

    /// Has `note` write the row of each of the `twins` to a line's `sums`. A flop
    /// board's turn decision has the same numbers again under each thing the
    /// turn card did to the flop.
    fn each_twin(
        &self,
        line: &Line<NP>,
        sums: &mut [f64],
        dealt: Dealt,
        twins: usize,
        mut note: impl FnMut(usize, &mut [f64]),
    ) {
        if !line.split {
            return (0..twins).for_each(|k| note(k, sums));
        }
        let mut card = |k: usize, sums: &mut [f64]| {
            note(k, sums);
            line.split_turn(sums, &self.spot.board, dealt.as_slice()[0]);
        };
        card(0, sums);
        for k in 1..twins {
            let mut own = vec![0f64; line.len()];
            card(k, &mut own);
            add(sums, &own);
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
        cfv: &Values,
        met: &[Option<Met>; NP],
        play: Option<&[f32]>,
        each: &[Vec<f32>],
    ) {
        let cats = line.full.then(|| self.cats.on(at.dealt.as_slice()));
        let mut ev = Vec::new();
        self.each_twin(line, sums, at.dealt, at.twins.len(), |k, sums| {
            for p in (0..NP).filter(|p| node.live & (1 << p) != 0) {
                let met = self.what(p, at, met).expect("worked out for the line");
                let acts = play.is_some() && p == node.player as usize;
                let own = |v: &Vec<f32>| row(v, met.mass.len(), k).to_vec();
                let each: Vec<_> = each.iter().filter(|_| acts).map(own).collect();
                let display = display_ev(self.solver, node, node.live, p, &met.mass, &each);
                let evs = row(&cfv[p], met.mass.len(), k).iter().enumerate();
                ev.clear();
                ev.extend(evs.map(|(i, &v)| display(v, i).unwrap_or(0.0) as f64));
                let seat = Seat {
                    reach: at.reach[p],
                    valid: &met.valid,
                    ev: &ev,
                    eq: met.eq.as_deref().filter(|_| line.full),
                    cats: cats.map(|c| &c[p][..]),
                    plays: play.filter(|_| acts),
                };
                line.note(sums, p, &seat);
            }
        });
    }
}
