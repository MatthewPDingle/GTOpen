//! Line summaries of a solved three-player board: what a flop report keeps of
//! each flop. The same keys, depths and weighting as the two-player
//! `crate::report`, with a number per seat. A player who folded on the way is
//! marked `out` and has no numbers. EVs count from giving up the pot, as in
//! Browse (`query::display_ev`): in chips, without rake, those of the players
//! still in it add up to the pot.

use std::{collections::BTreeMap, sync::OnceLock};

use rayon::prelude::*;

use super::{
    eval::{compatible_mass, showdown_equity, terminal_cfv},
    query::{action_views, display_ev},
    solver::{Dealt, MwSolver},
    tree::{MwNode, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, NP},
};
use crate::{
    report::{
        classify, finish, merge_into, merge_maps, LineAcc, LineSummary, Seat, FULL_DEPTH,
        RECORD_DEPTH,
    },
    tree::SENTINEL,
};

type Lines = BTreeMap<String, LineAcc<NP>>;
/// Per-hand (made, draw) categories on one board, for each player.
type Cats = [Vec<(u8, u8)>; NP];

/// Where the walk is.
#[derive(Clone, Copy)]
struct At<'a> {
    node: u32,
    reach: [&'a [f32]; NP],
    dealt: Dealt,
    key: &'a str,
    /// Actions since the last card.
    depth: u8,
}

impl MwSolver {
    /// Line summaries for every recorded node of this solved board. Call
    /// `ensure_symmetric()` first so every card branch carries its strategy.
    pub fn report_lines(&self) -> BTreeMap<String, LineSummary> {
        let spot = &*self.spot;
        // categories depend on the cards only, and a board recurs under many
        // betting lines
        let slots = match spot.board.len() {
            3 => 53 + 52 * 52,
            4 => 53,
            _ => 1,
        };
        let cache: Vec<OnceLock<Cats>> = (0..slots).map(|_| OnceLock::new()).collect();
        let mut out = Lines::new();
        let at = At {
            node: 0,
            reach: spot.weights.each_ref().map(|w| &w[..]),
            dealt: Dealt::default(),
            key: "",
            depth: 0,
        };
        self.lines_below(at, &cache, &mut out);
        let chip_ev = spot.tree.config.chip_ev();
        out.into_iter()
            .map(|(k, v)| (k, finish(v, chip_ev)))
            .collect()
    }

    fn line_cats<'a>(&self, cache: &'a [OnceLock<Cats>], dealt: Dealt) -> &'a Cats {
        let key = match *dealt.as_slice() {
            [] => 0,
            [c] => 1 + c as usize,
            [a, b, ..] => 53 + a.min(b) as usize * 52 + a.max(b) as usize,
        };
        cache[key].get_or_init(|| {
            let mut board = self.spot.board.clone();
            board.extend(dealt.as_slice());
            std::array::from_fn(|p| {
                let hands = self.spot.hands[p].iter();
                hands.map(|h| classify(&board, h.c1, h.c2)).collect()
            })
        })
    }

    /// Every player's counterfactual values below a node under the average
    /// strategies, noting summaries on the way.
    ///
    /// Where somebody's range never gets, nothing counts for anybody: the
    /// line is still noted (it can be opened, at 0%), but nothing is worked
    /// out and one card stands for all of them.
    fn lines_below(&self, at: At, cache: &[OnceLock<Cats>], out: &mut Lines) -> [Vec<f32>; NP] {
        let spot = &*self.spot;
        let node = &spot.tree.nodes[at.node as usize];
        let dead = at.reach.iter().any(|r| r.iter().all(|&x| x <= 0.0));
        let mut cfv: [Vec<f32>; NP] = std::array::from_fn(|p| vec![0f32; spot.hands[p].len()]);
        // a chance node's `street` is the one being dealt INTO; the actions
        // that led to it were on the previous street, whose cap applies
        let street = match node.kind {
            KIND_CHANCE => (node.street as usize).saturating_sub(1),
            _ => node.street as usize,
        };
        let record = at.depth <= RECORD_DEPTH[street.min(2)];
        let pot = node.put.iter().map(|&x| x as f64).sum();
        let step = |s: String| match at.key {
            "" => s,
            key => format!("{key},{s}"),
        };

        match node.kind {
            KIND_TERM_FOLD | KIND_TERM_SHOWDOWN => {
                if !dead {
                    for (p, v) in cfv.iter_mut().enumerate() {
                        let dealt = at.dealt.as_slice();
                        terminal_cfv::<f64>(spot, node, dealt, p, at.reach, v, None);
                    }
                }
                if record {
                    let kind = match node.kind {
                        KIND_TERM_FOLD => "terminal_fold",
                        _ => "terminal_showdown",
                    };
                    out.entry(at.key.to_string())
                        .or_insert_with(|| LineAcc::new(kind, node.street, pot));
                }
            }
            KIND_CHANCE => {
                let child = |c: u8| spot.tree.children[node.children_start as usize + c as usize];
                let mut cards: Vec<u8> = (0..52u8)
                    .filter(|&c| child(c) != SENTINEL && !at.dealt.contains(c))
                    .collect();
                if dead {
                    cards.truncate(1);
                }
                let below = step("c".into());
                let run = |&c: &u8| {
                    let holds = |p: usize, i: usize| spot.hands[p][i].mask & (1u64 << c) != 0;
                    let reach: [Vec<f32>; NP] = std::array::from_fn(|p| {
                        let r = at.reach[p].iter().enumerate();
                        r.map(|(i, &x)| if holds(p, i) { 0.0 } else { x }).collect()
                    });
                    let mut local = Lines::new();
                    let next = At {
                        node: child(c),
                        reach: reach.each_ref().map(|r| &r[..]),
                        dealt: at.dealt.push(c),
                        key: &below,
                        depth: 0,
                    };
                    let mut v = self.lines_below(next, cache, &mut local);
                    // a hand holding the dealt card does not exist here
                    for (p, v) in v.iter_mut().enumerate() {
                        for (i, x) in v.iter_mut().enumerate() {
                            if holds(p, i) {
                                *x = 0.0;
                            }
                        }
                    }
                    (v, local)
                };
                // parallel where the cards open a betting round, as the solve
                let opens = |&c: &u8| spot.tree.nodes[child(c) as usize].kind == KIND_ACTION;
                let results: Vec<([Vec<f32>; NP], Lines)> = if cards.first().is_some_and(opens) {
                    cards.par_iter().map(run).collect()
                } else {
                    cards.iter().map(run).collect()
                };
                for (v, local) in results {
                    for (sum, v) in cfv.iter_mut().zip(&v) {
                        for (x, y) in sum.iter_mut().zip(v) {
                            *x += y;
                        }
                    }
                    merge_maps(out, local);
                }
                // 52 - board - 6 hole cards: turn 43, river 42
                let inv = 1.0 / (44 - node.street as i32) as f32;
                cfv.iter_mut().flatten().for_each(|x| *x *= inv);
                if record {
                    // EV going INTO the street, for the ribbon
                    let mut acc = LineAcc::new("chance", node.street, pot);
                    self.note_seats(&mut acc, node, at, &cfv, dead, None, None, &[]);
                    merge_into(out, at.key, acc);
                }
            }
            KIND_ACTION => {
                let q = node.player as usize;
                let (na, nh) = (node.num_children as usize, spot.hands[q].len());
                let sigma = self.average_strategy(at.node);
                // with prizes or a side game the actor's EVs count from a fold
                let mut each = Vec::new();
                let mut mine = vec![0f32; nh];
                for (a, play) in sigma.chunks_exact(nh).enumerate() {
                    for (x, (r, s)) in mine.iter_mut().zip(at.reach[q].iter().zip(play)) {
                        *x = r * s;
                    }
                    let mut reach = at.reach;
                    reach[q] = &mine;
                    let next = At {
                        node: spot.tree.child(node, a),
                        reach,
                        dealt: at.dealt,
                        key: &step(format!("a{a}")),
                        depth: at.depth + 1,
                    };
                    let v = self.lines_below(next, cache, out);
                    for (p, (sum, v)) in cfv.iter_mut().zip(&v).enumerate() {
                        for (i, (x, y)) in sum.iter_mut().zip(v).enumerate() {
                            *x += if p == q { play[i] * y } else { *y };
                        }
                    }
                    if spot.icm.is_some() {
                        each.extend(v.into_iter().nth(q));
                    }
                }
                if record {
                    let views = action_views(self, at.node);
                    let mut acc = LineAcc::new("action", node.street, pot).deciding(
                        node.player,
                        views.iter().map(|v| v.label.clone()).collect(),
                        views.iter().map(|v| v.kind.clone()).collect(),
                    );
                    let full = at.depth <= FULL_DEPTH[street.min(2)];
                    let cats = full.then(|| self.line_cats(cache, at.dealt));
                    let play = Some((&sigma[..], na));
                    self.note_seats(&mut acc, node, at, &cfv, dead, cats, play, &each);
                    // a flop board's turn decision: the same numbers again
                    // under each thing this turn card did to the flop
                    if let ([card], 3, true) = (at.dealt.as_slice(), spot.board.len(), full) {
                        acc.split_turn(&spot.board, *card);
                    }
                    merge_into(out, at.key, acc);
                }
            }
            _ => unreachable!(),
        }
        cfv
    }

    /// Notes the seats still in the hand; equities and hand classes where
    /// there are `cats`, the strategy where somebody acts (`play`), with the
    /// values of `each` action where `display_ev` asks for them.
    #[allow(clippy::too_many_arguments)]
    fn note_seats(
        &self,
        acc: &mut LineAcc<NP>,
        node: &MwNode,
        at: At,
        cfv: &[Vec<f32>; NP],
        dead: bool,
        cats: Option<&Cats>,
        play: Option<(&[f32], usize)>,
        each: &[Vec<f32>],
    ) {
        let spot = &*self.spot;
        for p in 0..NP {
            if node.live & (1 << p) == 0 {
                acc.players[p].out = true;
                continue;
            }
            let nh = spot.hands[p].len();
            let mut mass = vec![0f32; nh];
            let mut eq = None;
            if !dead {
                compatible_mass(spot, p, at.reach, &mut mass);
                if cats.is_some() {
                    let dealt = at.dealt.as_slice();
                    let e = showdown_equity(spot, node.live, dealt, p, at.reach, &mass);
                    eq = Some(e);
                }
            }
            let acts = play.is_some() && p == node.player as usize;
            let each = if acts { each } else { &[] };
            let ev = display_ev(self, node, node.live, p, &mass, each);
            acc.note(
                p,
                &Seat {
                    reach: at.reach[p],
                    valid: &mass.iter().map(|&m| m as f64).collect::<Vec<_>>(),
                    ev: &|i| ev(cfv[p][i], i).unwrap_or(0.0) as f64,
                    eq: eq.as_deref(),
                    cats: cats.map(|c| &c[p][..]),
                },
                play.filter(|_| acts),
            );
        }
    }
}
