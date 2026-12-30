//! Why a hand bets with three players: what a bet earns more than a check (a
//! raise more than a call), split by what the two other players DO.
//!
//! The two-player split (`crate::reasons`) goes by what the opponent holds.
//! With two opponents that would claim too much: when one folds and the other
//! calls, both earned the bet its money together (44 to 78% of what the bet
//! moved in three spots). So the split here goes by who is still in when the
//! replies are over: both fold, one folds and the other stays, both stay.
//!
//! LINES. After the bet the replies are followed until the action is back at
//! the bettor, the betting round is over or the hand ends. A line carries both
//! opponents' reaches times how often they reply that way.
//!
//! GROUPS. The lines that leave the same players in are a group. It earns what
//! the bet makes in its lines, less what the check makes against the same
//! holdings: the line behind the check, walked with the reaches the opponents
//! have in those lines. Those are products of the two reaches, so lines that
//! share one opponent's reach are walked as one, and the group with the most
//! products left is what the others leave of the whole. The groups of a hand
//! add up to the EV gap of the two actions.
//!
//! THE PLAY AFTER either action is the bettor's best reply to the solved
//! strategies, for the reasons `crate::reasons` gives. It is picked against
//! the whole ranges and kept for every group: the walk carries all the reaches
//! at once and goes by the values of the first. A locked decision plays its
//! lock. An action the range takes less than `PLAYED` of the time has no
//! solved line to walk, so the caller asks `rare_step` first.
//!
//! EVS are on the scale of `/node` (`query::display_ev`). With prizes or a side
//! game a fold is worth something else against every holding, so where the
//! bettor can fold, that line is walked and split like the base action's.
//!
//! STEPS. This street's betting is short; the time goes into the cards behind
//! it. A step values one card of one chance node, so that a server can let
//! others at the solver in between; `reasons_finish` takes the sums back up
//! through the betting.

use std::{
    collections::HashMap,
    ops::Range,
    sync::{Arc, Mutex},
};

use rayon::prelude::*;
use serde::Serialize;

use super::{
    eval::{compatible_mass, folded_cfv, standing_mass, terminal_cfv},
    game::MwRiverEval,
    query::{action_views, display_ev, ev_budget, perm_index, walk},
    solver::{opponents_dead, possible_cards, Dealt, MwSolver, Reaches},
    tree::{others, MwNode, KIND_ACTION, KIND_CHANCE, NP},
};
use crate::{
    cards::combo_to_string,
    exit::Exit,
    query::PathStep,
    reasons::{RareStep, PLAYED},
    scratch::Buf,
    tree::Action,
};

type Reach = [Vec<f32>; NP];
type Row<'a> = [&'a [f32]; NP];

/// A kind of hand that brings less than this share of a group is left out.
const TINY_KIND: f32 = 0.01;
/// A group that happens less often than this has no EVs of its own.
const TINY_GROUP: f32 = 1e-4;

fn row(r: &Reach) -> Row<'_> {
    [&r[0], &r[1], &r[2]]
}

/// One way the replies can go, up to its end.
struct Line {
    node: u32,
    /// The players still in.
    live: u8,
    reach: Reach,
    raised: bool,
}

/// A place to value: with every reach it is worth something else, and the
/// play is picked against the first.
struct Place {
    node: u32,
    reach: Vec<Reach>,
}

/// Everything fixed before the first step.
pub struct MwReasonsPlan {
    pub player: usize,
    pub base: usize,
    pub target: usize,
    /// The solver's round the plan was made at.
    pub iteration: u32,
    /// The decision and the reaches there, on the branch the solver visits;
    /// `swap` (index into `suit_perms`) leads there from the board on screen.
    node: u32,
    dealt: Dealt,
    reach: Reach,
    swap: usize,
    lines: Vec<Line>,
    /// The players still in, group by group.
    groups: Vec<u8>,
    /// Each group's holdings as products of the two reaches.
    products: Vec<(u8, Reach)>,
    /// The group that is what the others leave of the whole.
    rest: u8,
    /// The line behind the base action, then the ends of `lines`, and last,
    /// with `folds`, the line behind a fold.
    places: Vec<Place>,
    /// EVs count from a fold that has to be walked for it.
    folds: bool,
    /// The chance nodes this street's betting ends in, and the cards to value
    /// there.
    deals: Vec<Place>,
    steps: Vec<(usize, u8)>,
}

impl MwReasonsPlan {
    /// How many steps there are (none on the river).
    pub fn len(&self) -> usize {
        self.steps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

/// The sums over the cards valued so far, a row per reach of each chance
/// node, and the caller's labels of the other players' hands.
pub struct MwReasonsAcc {
    sums: Vec<Vec<f32>>,
    labels: [Vec<u16>; NP],
}

/// The players who fold to the bet and the ones who stay in.
#[derive(Debug, Clone, Serialize)]
pub struct MwReasonsGroup {
    pub folds: Vec<u8>,
    pub stays: Vec<u8>,
}

/// A group against one hand.
#[derive(Debug, Clone, Serialize)]
pub struct MwHandGroup {
    /// How often it happens when the hand bets; a hand's groups add to 1.
    pub often: f32,
    /// In how much of it somebody raises.
    pub raised: f32,
    /// What it brings of the hand's gain.
    pub gain: f32,
    /// What the bet and the base action make against these holdings, on the
    /// scale of `/node`; none when this hardly ever happens.
    pub ev: Option<f32>,
    pub base_ev: Option<f32>,
    /// On the board as it lies: how often the hand is ahead of everybody who
    /// stays in (where both fold, of both), and how often it ties for best.
    pub ahead: f32,
    pub ties: f32,
    /// How often somebody who folds had the better hand.
    pub folds_better: f32,
    /// (player, the caller's label, share of the group): what they hold.
    pub kinds: Vec<(u8, u16, f32)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MwReasonsHand {
    pub combo: String,
    pub c1: u8,
    pub c2: u8,
    pub reach: f32,
    /// How often the hand takes the explained action and the base action.
    pub freq: f32,
    pub base_freq: f32,
    /// EV of the explained action less that of the base action; none for a
    /// hand that goes with no holdings of the others.
    pub gain: Option<f32>,
    /// In the order of the view's groups.
    pub groups: Vec<MwHandGroup>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MwReasonsView {
    pub player: u8,
    pub base: usize,
    pub target: usize,
    /// The labels of the decision's actions.
    pub actions: Vec<String>,
    pub groups: Vec<MwReasonsGroup>,
    pub hands: Vec<MwReasonsHand>,
    pub iteration: u32,
}

/// A walk of the bettor's best reply. `picks` is what each of its hands plays,
/// decision by decision; `known` what chance nodes valued before are worth.
struct BestReply<'a> {
    s: &'a MwSolver,
    p: usize,
    known: HashMap<u32, Vec<f32>>,
    picks: Mutex<HashMap<u32, Arc<Vec<u8>>>>,
}

impl BestReply<'_> {
    /// What the bettor makes at `at`, a row per reach. `apart`: once the play is
    /// picked, the reaches after the first go side by side.
    fn values(&self, at: &Place, dealt: Dealt, apart: bool) -> Vec<f32> {
        let nh = self.s.spot.hands[self.p].len();
        let rows: Vec<_> = at.reach.iter().map(row).collect();
        let mut out = vec![0f32; rows.len() * nh];
        let together = if apart && !rows.is_empty() {
            1
        } else {
            rows.len()
        };
        let (first, parts) = out.split_at_mut(together * nh);
        self.walk(at.node, &rows[..together], dealt, None, first);
        if together < rows.len() && nh > 0 {
            let every = vec![true; nh];
            let parts = parts.par_chunks_exact_mut(nh);
            rows[together..].par_iter().zip(parts).for_each(|(r, out)| {
                self.walk(at.node, &[*r], dealt, Some(&every), out);
            });
        }
        out
    }

    /// What the bettor makes below `idx` against each of `reach`, a row of
    /// `out` each (zeroed before). Without `hands` every hand picks its play
    /// against the first of them. With `hands` only those walk on, each down
    /// the line it picked; what `out` has for the others means nothing.
    fn walk(
        &self,
        idx: u32,
        reach: Reaches,
        dealt: Dealt,
        hands: Option<&[bool]>,
        out: &mut [f32],
    ) {
        let (s, p) = (self.s, self.p);
        if reach.iter().all(|r| opponents_dead(p, r)) {
            return;
        }
        let spot = &*s.spot;
        let node = s.node(idx);
        let nh = spot.hands[p].len();
        let rows = |out: &mut [f32], value: &dyn Fn(Row, &mut [f32])| {
            for (r, out) in reach.iter().zip(out.chunks_exact_mut(nh)) {
                if !opponents_dead(p, r) {
                    value(*r, out);
                }
            }
        };
        if s.is_out(node, p) {
            return rows(out, &|r, out| folded_cfv::<f64>(spot, node, p, r, out));
        }
        match node.kind {
            KIND_CHANCE => {
                if let Some(values) = self.known.get(&idx) {
                    return out.copy_from_slice(values);
                }
                let hands = hands.map(|h| self.with_twins(node, dealt, h));
                // (a split is left between its steps, never inside a walk)
                let exit = Exit::when(&|| false);
                s.chance_node(node, p, reach, dealt, &exit, out, &|_, c, r, d, o| {
                    self.walk(c, r, d, hands.as_deref(), o)
                });
            }
            KIND_ACTION => {
                let actor = node.player as usize;
                let nh_a = spot.hands[actor].len();
                let mut sigma = Buf::for_overwrite(node.num_children as usize * nh_a);
                s.average_strategy_into(idx, node, &mut sigma);
                let mut vals = Buf::for_overwrite(out.len());
                if actor == p {
                    self.own_play(idx, &sigma, reach, dealt, hands, &mut vals, out);
                    return;
                }
                for (a, sig) in sigma.chunks_exact(nh_a).enumerate() {
                    let taken = |r: &Row| {
                        let mut b = Buf::for_overwrite(nh_a);
                        let of = r[actor].iter().zip(sig);
                        b.iter_mut().zip(of).for_each(|(b, (x, s))| *b = x * s);
                        b
                    };
                    let bufs: Vec<Buf> = reach.iter().map(taken).collect();
                    let mut below = reach.to_vec();
                    for (r, b) in below.iter_mut().zip(&bufs) {
                        r[actor] = b;
                    }
                    vals.fill(0.0);
                    self.walk(spot.tree.child(node, a), &below, dealt, hands, &mut vals);
                    out.iter_mut().zip(vals.iter()).for_each(|(o, v)| *o += v);
                }
            }
            _ => rows(out, &|r, out| {
                terminal_cfv::<f64>(spot, node, dealt.as_slice(), p, r, out, None)
            }),
        }
    }

    /// `walk` at a decision of the bettor's own.
    #[allow(clippy::too_many_arguments)]
    fn own_play(
        &self,
        idx: u32,
        sigma: &[f32],
        reach: Reaches,
        dealt: Dealt,
        hands: Option<&[bool]>,
        vals: &mut [f32],
        out: &mut [f32],
    ) {
        let node = self.s.node(idx);
        let nh = self.s.spot.hands[self.p].len();
        let locked = self.s.locks.contains_key(&idx);
        let known = match hands {
            Some(_) if !locked => Some(self.picks.lock().unwrap()[&idx].clone()),
            _ => None,
        };
        let mut picks = vec![0u8; nh];
        for (a, sig) in sigma.chunks_exact(nh).enumerate() {
            let takes = |i: usize| match &known {
                Some(picks) => picks[i] as usize == a,
                None => sig[i] > 0.0,
            };
            let on: Option<Vec<bool>> = hands.map(|h| (0..nh).map(|i| h[i] && takes(i)).collect());
            if on.as_ref().is_some_and(|on| !on.contains(&true)) {
                continue;
            }
            vals.fill(0.0);
            let child = self.s.spot.tree.child(node, a);
            self.walk(child, reach, dealt, on.as_deref(), vals);
            for i in 0..nh {
                let plays = match &on {
                    Some(on) => on[i],
                    None => a == 0 || vals[i] > out[i],
                };
                if !locked && !plays {
                    continue;
                }
                picks[i] = a as u8;
                for k in (i..out.len()).step_by(nh) {
                    out[k] = if locked {
                        out[k] + sig[i] * vals[k]
                    } else {
                        vals[k]
                    };
                }
            }
        }
        if hands.is_none() && !locked {
            self.picks.lock().unwrap().insert(idx, Arc::new(picks));
        }
    }

    /// `hands` with those that stand for them on the cards that are read off
    /// a suit twin.
    fn with_twins(&self, node: &MwNode, dealt: Dealt, hands: &[bool]) -> Vec<bool> {
        let mut out = hands.to_vec();
        for next in self.s.next_cards(node, dealt) {
            if next.card != next.stands {
                let twins = &self.s.spot.hand_perm[self.p][next.swap];
                for (i, _) in hands.iter().enumerate().filter(|h| *h.1) {
                    out[twins[i] as usize] = true;
                }
            }
        }
        out
    }
}

impl MwSolver {
    /// The first step of `path` that the range taking it takes less than
    /// `PLAYED` of the time: nothing behind it was solved.
    pub fn rare_step(&self, path: &[PathStep]) -> Result<Option<RareStep>, String> {
        let path = self.canonical_path(path);
        let mut street = self.spot.tree.root_street;
        for (i, step) in path.iter().enumerate() {
            let PathStep::Action { index } = step else {
                street += 1;
                continue;
            };
            let (player, freqs, actions) = self.range_play(&path[..i])?;
            let share = *freqs.get(*index).ok_or("no such action")? as f32;
            if share < PLAYED {
                return Ok(Some(RareStep {
                    player: player as u8,
                    street,
                    action: actions[*index].label.clone(),
                    share,
                }));
            }
        }
        Ok(None)
    }

    /// Set up the split for the decision at `path`: what `target` earns more
    /// than `base`. By default the bet or raise the range uses most, against
    /// the check or the call.
    pub fn reasons_plan(
        &self,
        path: &[PathStep],
        base: Option<usize>,
        target: Option<usize>,
    ) -> Result<MwReasonsPlan, String> {
        let spot = &*self.spot;
        let (canon, perm) = self.canonical_path_with_perm(path);
        let (idx, reach, dealt) = walk(self, &canon)?;
        let node = self.node(idx);
        if node.kind != KIND_ACTION {
            return Err("nobody acts here".into());
        }
        if !ev_budget(self, node).0 {
            let street = ["flop", "turn", "river"][node.street as usize];
            return Err(format!(
                "This spot is too big to work out WHY on the {street}. Pick a decision on a later street."
            ));
        }
        let p = node.player as usize;
        let acts = spot.tree.node_actions(node);
        // check or call, then bets and raises by size
        let loud = |a: usize| match acts.get(a) {
            None => Err("no such action"),
            Some(Action::Fold) => Err("with three players WHY does not compare with a fold"),
            Some(Action::Check | Action::Call(_)) => Ok(0.0),
            Some(Action::Bet(x) | Action::Raise(x)) => Ok(*x),
        };
        let quiet = |a: &Action| matches!(a, Action::Check | Action::Call(_));
        let base = base
            .or_else(|| acts.iter().position(quiet))
            .ok_or("no check or call here to compare a bet with")?;
        let target = match target {
            Some(t) => t,
            None => {
                let freqs = self.range_play(&canon)?.1;
                (0..acts.len())
                    .filter(|&a| acts[a].is_aggressive())
                    .max_by(|&a, &b| freqs[a].total_cmp(&freqs[b]).then(b.cmp(&a)))
                    .ok_or("no bet or raise at this decision")?
            }
        };
        if loud(target)? <= loud(base)? {
            return Err(
                "the action to explain must be a bet or a raise, against a check, a call or a smaller bet"
                    .into(),
            );
        }

        let mut lines = Vec::new();
        self.replies(spot.tree.child(node, target), p, &reach, false, &mut lines);
        let mut groups: Vec<u8> = Vec::new();
        for line in &lines {
            if !groups.contains(&line.live) {
                groups.push(line.live);
            }
        }
        let products = products(&lines, others(p));
        let count = |g: u8| products.iter().filter(|x| x.0 == g).count();
        let rest = *groups.iter().max_by_key(|&&g| count(g)).unwrap();

        let mut whole = vec![reach.clone()];
        whole.extend(products.iter().filter(|x| x.0 != rest).map(|x| x.1.clone()));
        let below = |a: usize| Place {
            node: spot.tree.child(node, a),
            reach: whole.clone(),
        };
        let mut places = vec![below(base)];
        places.extend(lines.iter().map(|l| Place {
            node: l.node,
            reach: vec![l.reach.clone()],
        }));
        // (a fold is the first action where there is one)
        let folds = spot.icm.is_some() && matches!(acts[0], Action::Fold);
        if folds {
            places.push(below(0));
        }
        let mut deals = Vec::new();
        for at in &places {
            self.deals_below(at.node, p, at.reach.clone(), &mut deals);
        }
        let mut steps = Vec::new();
        for (k, at) in deals.iter().enumerate() {
            let cards = self.next_cards(self.node(at.node), dealt);
            let stands = cards.iter().filter(|n| n.card == n.stands);
            steps.extend(stands.map(|n| (k, n.card)));
        }
        Ok(MwReasonsPlan {
            player: p,
            base,
            target,
            iteration: self.iteration,
            node: idx,
            dealt,
            reach,
            swap: perm_index(spot, &perm)?,
            lines,
            groups,
            products,
            rest,
            places,
            folds,
            deals,
            steps,
        })
    }

    /// The replies of the others from `idx` on, up to where they end.
    fn replies(&self, idx: u32, p: usize, reach: &Reach, raised: bool, out: &mut Vec<Line>) {
        let node = self.node(idx);
        if node.kind != KIND_ACTION || node.player as usize == p {
            out.push(Line {
                node: idx,
                live: node.live & !(1 << p),
                reach: reach.clone(),
                raised,
            });
            return;
        }
        let acts = self.spot.tree.node_actions(node);
        for (a, r) in self.after_each(idx, reach).iter().enumerate() {
            let raised = raised || acts[a].is_aggressive();
            self.replies(self.spot.tree.child(node, a), p, r, raised, out);
        }
    }

    /// The reaches behind each action of a decision.
    fn after_each(&self, idx: u32, reach: &Reach) -> Vec<Reach> {
        let k = self.node(idx).player as usize;
        let sigma = self.average_strategy(idx);
        let taken = sigma.chunks_exact(reach[k].len()).map(|sig| {
            let mut r = reach.clone();
            r[k].iter_mut().zip(sig).for_each(|(x, s)| *x *= s);
            r
        });
        taken.collect()
    }

    /// The chance nodes this street's betting from `idx` on ends in.
    fn deals_below(&self, idx: u32, p: usize, reach: Vec<Reach>, out: &mut Vec<Place>) {
        let node = self.node(idx);
        if self.is_out(node, p) || opponents_dead(p, &row(&reach[0])) {
            return;
        }
        if node.kind == KIND_CHANCE {
            out.push(Place { node: idx, reach });
        } else if node.kind == KIND_ACTION {
            let na = node.num_children as usize;
            let mut below = vec![reach.clone(); na];
            if node.player as usize != p {
                for (k, r) in reach.iter().enumerate() {
                    for (a, r) in self.after_each(idx, r).into_iter().enumerate() {
                        below[a][k] = r;
                    }
                }
            }
            for (a, r) in below.into_iter().enumerate() {
                self.deals_below(self.spot.tree.child(node, a), p, r, out);
            }
        }
    }

    fn best_reply(&self, p: usize, known: HashMap<u32, Vec<f32>>) -> BestReply<'_> {
        BestReply {
            s: self,
            p,
            known,
            picks: Default::default(),
        }
    }

    /// Empty sums for `plan`. `labels`: the caller's label of every hand of
    /// the other players, in the order of `/node`. A player who is in the hand
    /// needs one for each: that is refused here, before a card is valued.
    pub fn reasons_acc(
        &self,
        plan: &MwReasonsPlan,
        labels: &[Vec<u16>; NP],
    ) -> Result<MwReasonsAcc, String> {
        let live = self.node(plan.node).live;
        let fits = |o: usize| labels[o].len() == self.spot.hands[o].len();
        if (0..NP).any(|o| o != plan.player && live & (1 << o) != 0 && !fits(o)) {
            return Err("groups must label every hand of the other players".into());
        }
        let nh = plan.reach[plan.player].len();
        let sums = |at: &Place| vec![0f32; at.reach.len() * nh];
        Ok(MwReasonsAcc {
            sums: plan.deals.iter().map(sums).collect(),
            labels: labels.clone(),
        })
    }

    /// Value the cards of `steps` and add them to the sums.
    pub fn reasons_step(&self, plan: &MwReasonsPlan, steps: Range<usize>, acc: &mut MwReasonsAcc) {
        let p = plan.player;
        let nh = plan.reach[p].len();
        let steps = &plan.steps[steps];
        let value = |&(k, card): &(usize, u8)| {
            let at = &plan.deals[k];
            let reach: Vec<_> = at.reach.iter().map(row).collect();
            let reply = self.best_reply(p, HashMap::new());
            let below = |rows: Reaches, hands: Option<&[bool]>| {
                self.card_values(
                    self.node(at.node),
                    p,
                    rows,
                    plan.dealt,
                    card,
                    rows.len() * nh,
                    &|_, c, r, d, o| reply.walk(c, r, d, hands, o),
                )
            };
            // the play is picked against the whole ranges; for the parts of
            // them every hand then only goes down its own line
            let mut out = below(&reach[..1], None).to_vec();
            if reach.len() > 1 {
                out.extend_from_slice(&below(&reach[1..], Some(&vec![true; nh])));
            }
            out
        };
        let values: Vec<Vec<f32>> = steps.par_iter().map(value).collect();
        for (&(k, card), values) in steps.iter().zip(&values) {
            let cards = self.next_cards(self.node(plan.deals[k].node), plan.dealt);
            for next in cards.iter().filter(|n| n.stands == card) {
                let rows = acc.sums[k].chunks_exact_mut(nh);
                for (out, values) in rows.zip(values.chunks_exact(nh)) {
                    self.add_card(p, next, values, out);
                }
            }
        }
    }

    /// The split from the finished sums.
    pub fn reasons_finish(&self, plan: &MwReasonsPlan, acc: MwReasonsAcc) -> MwReasonsView {
        let spot = &*self.spot;
        let p = plan.player;
        let nh = spot.hands[p].len();
        let node = self.node(plan.node);
        let (q, r) = others(p);
        let in_hand = |o: usize| node.live & (1 << o) != 0;
        let MwReasonsAcc { sums, labels } = acc;

        // this street's betting, on top of the cards behind it
        let mut known = HashMap::new();
        for (at, mut sums) in plan.deals.iter().zip(sums) {
            let inv = 1.0 / possible_cards(self.node(at.node));
            sums.iter_mut().for_each(|x| *x *= inv);
            known.insert(at.node, sums);
        }
        let reply = self.best_reply(p, known);
        // a few hands are done before another thread is awake
        let few = spot.hands.iter().map(Vec::len).sum::<usize>() < 100;
        let at_once = if few { usize::MAX } else { 1 };
        // on a river there were no steps: the whole split is worked out here
        let apart = plan.deals.is_empty() && !few;
        let values = |at: &Place| reply.values(at, plan.dealt, apart);
        let places = plan.places.par_iter().with_min_len(at_once);
        let values: Vec<Vec<f32>> = places.map(values).collect();
        let (base, ends) = values.split_first().unwrap();
        let add = |to: &mut [f64], x: &[f32], sign: f64| {
            to.iter_mut()
                .zip(x)
                .for_each(|(t, &x)| *t += sign * x as f64);
        };
        let mut made = vec![vec![0f64; nh]; plan.groups.len()];
        let group = |live: u8| plan.groups.iter().position(|&g| g == live).unwrap();
        for (line, values) in plan.lines.iter().zip(ends) {
            add(&mut made[group(line.live)], values, 1.0);
        }
        // what a line walked with the whole ranges makes against each group
        let split = |of: &[f32]| {
            let mut out = vec![vec![0f64; nh]; plan.groups.len()];
            let rest = group(plan.rest);
            add(&mut out[rest], &of[..nh], 1.0);
            let walked = plan.products.iter().filter(|x| x.0 != plan.rest);
            for ((live, _), values) in walked.zip(of[nh..].chunks_exact(nh)) {
                add(&mut out[group(*live)], values, 1.0);
                add(&mut out[rest], values, -1.0);
            }
            out
        };
        let base_made = split(base);

        let mass = |r: &Reach| {
            let mut out = vec![0f32; nh];
            compatible_mass(spot, p, row(r), &mut out);
            out
        };
        let all = mass(&plan.reach);
        let mut raised = vec![vec![0f64; nh]; plan.groups.len()];
        for line in plan.lines.iter().filter(|l| l.raised) {
            add(&mut raised[group(line.live)], &mass(&line.reach), 1.0);
        }
        let board = [&spot.board[..], plan.dealt.as_slice()].concat();
        let strength = MwRiverEval::new(&board, &spot.hands);
        // the labels as the branch the solver visits has the hands
        let mut own_labels = labels.clone();
        for o in [q, r].into_iter().filter(|&o| in_hand(o)) {
            for (j, &at) in spot.hand_perm[o][plan.swap].iter().enumerate() {
                own_labels[o][at as usize] = labels[o][j];
            }
        }
        let stats: Vec<GroupStats> = plan
            .groups
            .par_iter()
            .with_min_len(at_once)
            .map(|&live| {
                let folds = node.live & !live & !(1 << p);
                let holdings: Vec<&Reach> = plan
                    .products
                    .iter()
                    .filter(|x| x.0 == live)
                    .map(|x| &x.1)
                    .collect();
                let sum = |f: &dyn Fn(&Reach) -> Vec<f32>| {
                    let mut out = vec![0f64; nh];
                    holdings.iter().for_each(|r| add(&mut out, &f(r), 1.0));
                    out
                };
                // the best hand of the players in `of` against the bettor's:
                // 0 weaker, 1 tied, 2 stronger
                let best = |of: u8, x: usize, y: usize| {
                    let is = |o: usize, x: usize| if of & (1 << o) != 0 { x } else { 0 };
                    is(q, x).max(is(r, y))
                };
                let stands = |of: u8, how: usize| {
                    sum(&|r| {
                        let mut out = vec![0f32; nh];
                        let counts = |x, y| best(of, x, y) == how;
                        standing_mass(&strength, p, row(r), counts, &mut out);
                        out
                    })
                };
                let against = if live == 0 { folds } else { live };
                let mut kinds = Vec::new();
                for o in [q, r].into_iter().filter(|&o| in_hand(o)) {
                    let mut names = own_labels[o].clone();
                    names.sort_unstable();
                    names.dedup();
                    for name in names {
                        let of_kind = sum(&|r| {
                            let mut only = r.clone();
                            for (x, &l) in only[o].iter_mut().zip(&own_labels[o]) {
                                *x *= (l == name) as u8 as f32;
                            }
                            mass(&only)
                        });
                        kinds.push((o as u8, name, of_kind));
                    }
                }
                GroupStats {
                    often: sum(&mass),
                    ahead: stands(against, 0),
                    ties: stands(against, 1),
                    folds_better: stands(folds, 2),
                    kinds,
                }
            })
            .collect();

        // EVs as `/node` has them, for each group against its own holdings
        let floats = |x: &[f64]| x.iter().map(|&x| x as f32).collect::<Vec<_>>();
        let often: Vec<_> = stats.iter().map(|st| floats(&st.often)).collect();
        let folds: Vec<Vec<Vec<f32>>> = match ends.last() {
            Some(fold) if plan.folds => split(fold).iter().map(|f| vec![floats(f)]).collect(),
            _ => vec![Vec::new(); stats.len()],
        };
        let evs: Vec<_> = often
            .iter()
            .zip(&folds)
            .map(|(often, fold)| display_ev(self, node, node.live, p, often, fold))
            .collect();

        let sigma = self.average_strategy(plan.node);
        let hands = (0..nh)
            .map(|shown| {
                let h = &spot.hands[p][shown];
                let i = spot.hand_perm[p][plan.swap][shown] as usize;
                let m = all[i] as f64;
                let gain = |g: usize| (made[g][i] - base_made[g][i]) / m;
                let of_group = |(g, st): (usize, &GroupStats)| {
                    let often = st.often[i];
                    let share = |x: f64| {
                        if often > 0.0 {
                            (x / often).clamp(0.0, 1.0) as f32
                        } else {
                            0.0
                        }
                    };
                    let known = often > TINY_GROUP as f64 * m;
                    let ev = |v: f64| known.then(|| evs[g](v as f32, i)).flatten();
                    MwHandGroup {
                        often: (often / m) as f32,
                        raised: share(raised[g][i]),
                        gain: gain(g) as f32,
                        ev: ev(made[g][i]),
                        base_ev: ev(base_made[g][i]),
                        ahead: share(st.ahead[i]),
                        ties: share(st.ties[i]),
                        folds_better: share(st.folds_better[i]),
                        kinds: st
                            .kinds
                            .iter()
                            .map(|(o, name, of_kind)| (*o, *name, share(of_kind[i])))
                            .filter(|k| k.2 >= TINY_KIND)
                            .collect(),
                    }
                };
                MwReasonsHand {
                    combo: combo_to_string(h.c1, h.c2),
                    c1: h.c1,
                    c2: h.c2,
                    reach: plan.reach[p][i],
                    freq: sigma[plan.target * nh + i],
                    base_freq: sigma[plan.base * nh + i],
                    gain: (m > 0.0).then(|| (0..made.len()).map(gain).sum::<f64>() as f32),
                    groups: if m > 0.0 {
                        stats.iter().enumerate().map(of_group).collect()
                    } else {
                        Vec::new()
                    },
                }
            })
            .collect();
        let seats = |mask: u8| (0..NP as u8).filter(|o| mask & (1 << o) != 0).collect();
        MwReasonsView {
            player: p as u8,
            base: plan.base,
            target: plan.target,
            actions: action_views(self, plan.node)
                .into_iter()
                .map(|a| a.label)
                .collect(),
            groups: plan
                .groups
                .iter()
                .map(|&live| MwReasonsGroup {
                    folds: seats(node.live & !live & !(1 << p)),
                    stays: seats(live),
                })
                .collect(),
            hands,
            iteration: plan.iteration,
        }
    }
}

/// One group's reach masses, hand by hand.
struct GroupStats {
    often: Vec<f64>,
    ahead: Vec<f64>,
    ties: Vec<f64>,
    folds_better: Vec<f64>,
    kinds: Vec<(u8, u16, Vec<f64>)>,
}

/// The lines' holdings as few products of the two reaches as possible: lines
/// that leave the same players in and share one opponent's reach are one.
fn products(lines: &[Line], (q, r): (usize, usize)) -> Vec<(u8, Reach)> {
    let mut out: Vec<(u8, Reach)> = Vec::new();
    for line in lines {
        // the opponent to add up, where the other one's reach is the same
        let adds = |(live, reach): &(u8, Reach)| {
            let same = |o: usize| *live == line.live && reach[o] == line.reach[o];
            same(q).then_some(r).or(same(r).then_some(q))
        };
        let found = out.iter().enumerate();
        match found.map(|(k, x)| (k, adds(x))).find(|x| x.1.is_some()) {
            Some((k, Some(o))) => {
                let sum = out[k].1[o].iter_mut();
                sum.zip(&line.reach[o]).for_each(|(x, y)| *x += y);
            }
            _ => out.push((line.live, line.reach.clone())),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        multiway::{MwSpot, MwSpotConfig, MwTreeConfig},
        query::LockMode,
        store::Storage,
        tree::parse_sizes,
    };

    /// On a river the reaches after the first are walked side by side: each
    /// gets what one walk with all of them gives it, to the last bit.
    #[test]
    fn reaches_walked_apart_get_what_they_get_together() {
        let [bets, raises] = ["66", "80"].map(|sizes| parse_sizes(sizes).unwrap());
        let spot = MwSpotConfig {
            board: "Ks8h4d2c3h".into(),
            ranges: ["AA,K9s,QJs,87s", "QQ,99,AKs,T8s", "TT,77,KQs,A9s"].map(String::from),
            tree: MwTreeConfig::uniform(30.0, 90.0, &bets, &raises),
            seats: None,
        };
        let mut s = MwSolver::new(Arc::new(MwSpot::new(spot).unwrap()), Storage::F32);
        (0..60).for_each(|_| s.iterate());
        // the first player checked and faces a bet: a play held where it mixes
        let act = |index| PathStep::Action { index };
        let mode = LockMode::Range {
            freqs: vec![0.4, 0.4, 0.2],
        };
        let facing = [act(0), act(1), act(0)];
        s.lock_node(&facing, mode, String::new()).unwrap();
        s.ensure_symmetric();
        let mut parts = 0;
        for path in [&[][..], &[act(0)], &[act(1)], &[act(0), act(1)]] {
            let plan = s.reasons_plan(path, None, None).unwrap();
            assert!(plan.deals.is_empty());
            for at in &plan.places {
                let bits = |apart: bool| -> Vec<u32> {
                    let reply = s.best_reply(plan.player, HashMap::new());
                    let values = reply.values(at, plan.dealt, apart);
                    values.iter().map(|x| x.to_bits()).collect()
                };
                assert_eq!(bits(true), bits(false));
                parts += at.reach.len() - 1;
            }
        }
        assert!(parts > 5, "{parts}");
    }

    /// Parallel river reaches also match one walk bit-for-bit with >= 100
    /// total combos under ICM prizes, unequal stacks (side pot), and a lock.
    #[test]
    fn reaches_walked_apart_with_icm_and_side_pot() {
        let [bets, raises] = ["60", "a"].map(|sizes| parse_sizes(sizes).unwrap());
        let mut tree = MwTreeConfig::uniform(30.0, 60.0, &bets, &raises);
        tree.stacks = [25.0, 60.0, 40.0];
        tree.icm = Some(crate::icm::postflop::PostflopIcm {
            payouts: vec![50.0, 30.0, 20.0],
            behind: None,
            others: vec![],
            field_groups: vec![],
            bounties: None,
        });
        let spot = MwSpotConfig {
            board: "Ks8h4d2c3h".into(),
            ranges: ["AA-TT,K9s+,QJs,AQo", "QQ-88,AKs,T8s+,AJo", "TT-66,A9s+,KQo"]
                .map(String::from),
            tree,
            seats: None,
        };
        let mut s = MwSolver::new(Arc::new(MwSpot::new(spot).unwrap()), Storage::F32);
        assert!(s.spot.hands.iter().map(Vec::len).sum::<usize>() >= 100);
        (0..40).for_each(|_| s.iterate());
        let act = |index| PathStep::Action { index };
        let mode = LockMode::Range {
            freqs: vec![0.4, 0.4, 0.2],
        };
        s.lock_node(&[act(1)], mode, String::new()).unwrap();
        s.ensure_symmetric();
        let mut parts = 0;
        let mut saw_folds = false;
        for (path, base, target) in [
            (&[][..], None, None),
            (&[act(0)][..], None, None),
            (&[act(1)][..], Some(1), Some(2)),
        ] {
            let plan = s.reasons_plan(path, base, target).unwrap();
            assert!(plan.deals.is_empty());
            saw_folds |= plan.folds;
            for at in &plan.places {
                let bits = |apart: bool| -> Vec<u32> {
                    let reply = s.best_reply(plan.player, HashMap::new());
                    let values = reply.values(at, plan.dealt, apart);
                    values.iter().map(|x| x.to_bits()).collect()
                };
                assert_eq!(bits(true), bits(false));
                parts += at.reach.len().saturating_sub(1);
            }
        }
        assert!(saw_folds);
        assert!(parts > 5, "{parts}");
    }
}
