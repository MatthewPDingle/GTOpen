//! Practice against a three-player solve: the counterpart of `crate::deal`.
//!
//! All three players get cards from the ranges they bring to the spot, no
//! card twice, and the seats play as the solve plays those very cards. The
//! page's user sits in one seat (`hero`): play stops at their decisions, and
//! `play_on` goes on from the action they chose. As with two players only
//! solved play is dealt: a seat never takes an action its range takes under
//! `PLAYED` of the time. And only solved play is asked for: a decision the
//! user locked is played as they said, not put to them as an answer to learn,
//! and a seat that plays a player model (`profile.rs`) is never the user's.
//!
//! `graded_decision` is what an answer is graded with. It works out what each
//! action is worth for the player to act alone, one walk of the tree below the
//! decision (`played.rs` does so for the one hand a check asks about). Where
//! even that is too much to wait for (`ev_budget`, the first street of a very
//! big tree) `evs` is `None`, and the caller has to say so.

use std::sync::Arc;

use super::{
    eval::{compatible_mass, showdown_equity},
    query::{
        action_views, build_history, display_ev, ev_budget, perm_index, walk, walk_for_view, Walk,
    },
    solver::{Dealt, MwSolver},
    tree::{others, payoff_table, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, NP},
};
use crate::{
    cards::*,
    datagen::Rng,
    deal::{close_call, draw, draw_played, CLOSE, TRIES},
    evaluator::evaluate7,
    query::{ActionView, HistoryStep, PathStep, PROFILE_LABEL},
    reasons::PLAYED,
    tree::SENTINEL,
};

type Cards = (Card, Card);
/// What each action is worth, hand by hand.
pub type ActionEvs = Arc<Vec<Vec<Option<f32>>>>;

/// Draws of three hands tried for one in which no card is held twice.
const CARD_TRIES: usize = 20_000;
/// Where no action has a price, two actions are close when the solve mixes
/// them: each at least this often with the very cards. A solve only mixes
/// actions that are worth the same.
const MIXES: f32 = 0.2;

/// Cards the solve brings to a decision less often than this have no mix
/// there (`mixOf` in hand_check.js), so nothing without a price judges them.
pub const HELD: f32 = 0.005;

/// Where a dealt hand stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MwStand {
    /// The user's turn.
    Turn,
    /// The user folded; the two others may still have play before them.
    Out,
    /// Everyone but this player folded.
    Won(usize),
    /// All the cards are out and two or three players are left.
    Showdown,
}

/// A hand dealt to the user's decision.
pub struct MwDealt {
    /// The three players' cards, in the order they act.
    pub cards: [Cards; NP],
    pub hero: usize,
    pub path: Vec<PathStep>,
}

/// A decision, with what grading an answer to it takes. The lists by hand
/// follow the player's hands in the spot.
pub struct MwDecision {
    pub player: usize,
    /// How many are still in the hand, the player to act among them.
    pub players: u32,
    pub street: u8,
    pub board: Vec<String>,
    pub pot: f64,
    pub actions: Vec<ActionView>,
    pub history: Vec<HistoryStep>,
    /// How often the range takes each action.
    pub freqs: Vec<f64>,
    /// The solved strategy, action by action over the hands.
    pub sigma: Vec<f32>,
    pub reach: Vec<f32>,
    /// Showdown equity against the other players still in (NaN: none).
    pub eq: Vec<f32>,
    /// What each action is worth to each hand that then plays its best
    /// against the solve, as `exploit_view` says it; `None` where that is too
    /// much work to wait for.
    pub evs: Option<ActionEvs>,
    /// Actions the player has no more play after, and whose price is right
    /// however seldom the range takes them: a fold, and one that ends the
    /// betting.
    pub ends: Vec<bool>,
}

/// The end of a hand.
pub struct MwSettled {
    pub board: Vec<String>,
    /// What each player takes from the pot, after rake. A part of a bet
    /// nobody called is not in it.
    pub won: [f64; NP],
    /// The strength of each hand at a showdown (`evaluate7`).
    pub ranks: [Option<u32>; NP],
}

/// How often a range takes each action (weighted by reach).
fn shares(sigma: &[f32], reach: &[f32], na: usize) -> Vec<f64> {
    let nh = reach.len();
    let all: f64 = reach.iter().map(|&r| r as f64).sum();
    (0..na)
        .map(|a| {
            let took: f64 = reach
                .iter()
                .zip(&sigma[a * nh..(a + 1) * nh])
                .map(|(&r, &s)| r as f64 * s as f64)
                .sum();
            if all > 0.0 {
                took / all
            } else {
                0.0
            }
        })
        .collect()
}

impl MwSolver {
    /// The three hands' places in the players' ranges.
    fn seats_of(&self, cards: &[Cards; NP]) -> Result<[usize; NP], String> {
        let mut out = [0; NP];
        let mut seen = 0u64;
        for (p, c) in cards.iter().enumerate() {
            let want = card_mask(c.0) | card_mask(c.1);
            if seen & want != 0 {
                return Err("a card is held twice".into());
            }
            seen |= want;
            out[p] = self.spot.hands[p]
                .iter()
                .position(|h| h.mask == want)
                .ok_or("these cards are not in that player's range")?;
        }
        Ok(out)
    }

    /// Three hands drawn by these weights, no card in two of them: every such
    /// triple comes up as often as the product of its weights says.
    fn draw_cards(&self, weights: &[Vec<f32>; NP], rng: &mut Rng) -> Result<[Cards; NP], String> {
        for _ in 0..CARD_TRIES {
            let mut cards = [(0, 0); NP];
            let (mut seen, mut clash) = (0u64, false);
            for p in 0..NP {
                let i =
                    draw(weights[p].iter().map(|&w| w as f64), rng).ok_or("a range is empty")?;
                let h = &self.spot.hands[p][i];
                clash |= seen & h.mask != 0;
                seen |= h.mask;
                cards[p] = (h.c1, h.c2);
            }
            if !clash {
                return Ok(cards);
            }
        }
        Err("the three ranges hardly leave each other any cards".into())
    }

    /// Where every step of `path` was taken and what could be done there.
    pub fn path_history(&self, path: &[PathStep]) -> Result<Vec<HistoryStep>, String> {
        Ok(build_history(self, path)?.0)
    }

    /// True when nobody acts again after `path` (see `Solver::betting_over`).
    pub fn betting_over(&self, path: &[PathStep]) -> Result<bool, String> {
        let tree = &self.spot.tree;
        let (mut idx, _, dealt) = walk(self, path)?;
        loop {
            let node = &tree.nodes[idx as usize];
            match node.kind {
                KIND_ACTION => return Ok(false),
                KIND_CHANCE => {
                    let kids = node.children_start as usize;
                    idx = (0..52u8)
                        .filter(|&c| !dealt.contains(c))
                        .map(|c| tree.children[kids + c as usize])
                        .find(|&c| c != SENTINEL)
                        .ok_or("no card is left to deal")?;
                }
                _ => return Ok(true),
            }
        }
    }

    /// True when `seat` plays a player model in this solve: every decision of
    /// it is locked, and none is an answer to learn (`Solver::plays_a_model`).
    pub fn plays_a_model(&self, seat: usize) -> bool {
        let nodes = &self.spot.tree.nodes;
        self.lock_labels.iter().any(|(&n, l)| {
            l.starts_with(PROFILE_LABEL) && nodes[n as usize].player as usize == seat
        })
    }

    /// True when the user locked how the decision at `path` is played, by
    /// hand or with a player model. A lock sits on the branch the solver
    /// visits, so suit twins agree.
    fn settled(&self, path: &[PathStep]) -> Result<bool, String> {
        if self.locks.is_empty() {
            return Ok(false);
        }
        let at = walk(self, &self.canonical_path_with_perm(path).0)?.0;
        Ok(self.locks.contains_key(&at))
    }

    /// Play the hand on from the end of `path`, adding the steps to it: the
    /// next cards come off the deck, and the seats act as the solve does with
    /// their cards, until it is `hero`'s turn on street `from` or later
    /// (0 flop, 1 turn, 2 river), `hero` has folded or the hand is over. A
    /// decision of `hero`'s that the user locked is played as locked.
    pub fn play_on(
        &self,
        path: &mut Vec<PathStep>,
        cards: &[Cards; NP],
        hero: usize,
        from: u8,
        rng: &mut Rng,
    ) -> Result<MwStand, String> {
        let spot = &*self.spot;
        let at = self.seats_of(cards)?;
        loop {
            let (idx, reach, dealt) = walk(self, path)?;
            let node = &spot.tree.nodes[idx as usize];
            if node.live & (1 << hero) == 0 {
                return Ok(MwStand::Out);
            }
            match node.kind {
                KIND_ACTION => {
                    let p = node.player as usize;
                    if p == hero && node.street >= from && !self.settled(path)? {
                        return Ok(MwStand::Turn);
                    }
                    let (na, nh) = (node.num_children as usize, spot.hands[p].len());
                    let sigma = self.average_strategy(idx);
                    let share = shares(&sigma, &reach[p], na);
                    let mine = |a: usize| sigma[a * nh + at[p]] as f64;
                    let index =
                        draw_played(&share, 1.0, mine, rng).ok_or("nothing is solved here")?;
                    path.push(PathStep::Action { index });
                }
                KIND_CHANCE => {
                    let held: u64 = cards.iter().map(|c| card_mask(c.0) | card_mask(c.1)).sum();
                    let kids = node.children_start as usize;
                    let out: Vec<Card> = (0..52u8)
                        .filter(|&c| {
                            spot.tree.children[kids + c as usize] != SENTINEL
                                && !dealt.contains(c)
                                && held & card_mask(c) == 0
                        })
                        .collect();
                    if out.is_empty() {
                        return Err("no card is left to deal".into());
                    }
                    let card = out[rng.below(out.len() as u64) as usize];
                    path.push(PathStep::Card {
                        card: card_to_string(card),
                    });
                }
                KIND_TERM_FOLD => return Ok(MwStand::Won(node.live.trailing_zeros() as usize)),
                _ => return Ok(MwStand::Showdown),
            }
        }
    }

    /// Deal a hand and play it to `hero`'s first decision on street `from`
    /// or later. Hands that end before that are thrown away and dealt again.
    pub fn deal_hand(&self, hero: usize, from: u8, rng: &mut Rng) -> Result<MwDealt, String> {
        if self.plays_a_model(hero) {
            return Err("that seat plays a player model in this solve, so there is no answer to learn in it: take another one".into());
        }
        for _ in 0..TRIES {
            let cards = self.draw_cards(&self.spot.weights, rng)?;
            let mut path = Vec::new();
            if self.play_on(&mut path, &cards, hero, from, rng)? == MwStand::Turn {
                return Ok(MwDealt { cards, hero, path });
            }
        }
        Err(if self.locks.is_empty() {
            "the solve hardly ever gets to a decision of yours there".into()
        } else {
            "the solve hardly ever gets to a decision of yours there that you did not lock".into()
        })
    }

    /// `deal_hand` for a seat drawn at random, or for the next one where that
    /// seat has no decision left to ask about (it plays a player model, the
    /// user locked all of them, or it is all-in before that street).
    pub fn deal_any(&self, from: u8, rng: &mut Rng) -> Result<MwDealt, String> {
        // the three seats in any of their six orders
        let (first, step) = (rng.below(NP as u64) as usize, 1 + rng.below(2) as usize);
        let seats = (0..NP).map(|k| (first + k * step) % NP);
        let mut why =
            "every seat plays a player model in this solve, so there is no answer to learn in it"
                .to_string();
        for seat in seats.filter(|&p| !self.plays_a_model(p)) {
            match self.deal_hand(seat, from, rng) {
                Ok(dealt) => return Ok(dealt),
                Err(e) => why = e,
            }
        }
        Err(why)
    }

    /// True when the decision at `path` can be practiced (see
    /// `Solver::can_deal_at`): solved since the locks last changed, something to
    /// decide, not locked, and no step on the way that the acting range takes
    /// under `PLAYED` of the time. Read on the branch the solver visits, where
    /// the locks are, so suit twins agree.
    pub fn can_deal_at(&self, path: &[PathStep]) -> Result<bool, String> {
        let path = self.canonical_path_with_perm(path).0;
        let at = walk(self, &path)?.0;
        let node = &self.spot.tree.nodes[at as usize];
        if self.iteration == 0
            || self.locks_moved()
            || node.kind != KIND_ACTION
            || node.num_children < 2
            || self.locks.contains_key(&at)
        {
            return Ok(false);
        }
        for (n, step) in path.iter().enumerate() {
            if let PathStep::Action { index } = step {
                if self.range_play(&path[..n])?.1[*index] < PLAYED as f64 {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// Deal a hand that stands at the decision at `path`: the player to act
    /// there is the user, and all three get cards as often as the solve
    /// brings them there, a player who folded on the way included.
    pub fn deal_at(&self, path: &[PathStep], rng: &mut Rng) -> Result<MwDealt, String> {
        let (idx, mut reach, _) = walk(self, path)?;
        let node = &self.spot.tree.nodes[idx as usize];
        if node.kind != KIND_ACTION {
            return Err("nobody acts there".into());
        }
        if self.settled(path)? {
            return Err(
                "you locked how this decision is played, so there is no answer to learn there"
                    .into(),
            );
        }
        if self.locks_moved() {
            return Err("the locks changed since this was solved: solve again first".into());
        }
        if !self.can_deal_at(path)? {
            return Err("the solve hardly ever gets to this decision, so there is no play to practice there".into());
        }
        let hero = node.player as usize;
        if !ev_budget(self, node).0 {
            // no prices: only cards the solve's own play can judge
            for (r, w) in reach[hero].iter_mut().zip(&self.spot.weights[hero]) {
                if *r < HELD * w {
                    *r = 0.0;
                }
            }
        }
        let cards = self
            .draw_cards(&reach, rng)
            .map_err(|_| "no three hands get to this decision together")?;
        Ok(MwDealt {
            cards,
            hero,
            path: path.to_vec(),
        })
    }

    /// Who acts at the end of `path`, and how often their range takes each
    /// action there.
    pub fn range_play(
        &self,
        path: &[PathStep],
    ) -> Result<(usize, Vec<f64>, Vec<ActionView>), String> {
        let (idx, reach, _) = walk(self, path)?;
        let node = &self.spot.tree.nodes[idx as usize];
        if node.kind != KIND_ACTION {
            return Err("nobody acts there".into());
        }
        let (p, na) = (node.player as usize, node.num_children as usize);
        let freqs = shares(&self.average_strategy(idx), &reach[p], na);
        Ok((p, freqs, action_views(self, idx)))
    }

    /// The decision at the end of `path`. `known`: its `evs` from before, for
    /// a caller that keeps them (nothing may have been solved or locked since).
    pub fn graded_decision(
        &self,
        path: &[PathStep],
        known: Option<ActionEvs>,
    ) -> Result<MwDecision, String> {
        let spot = &*self.spot;
        let (idx, reach, dealt) = walk(self, path)?;
        let node = &spot.tree.nodes[idx as usize];
        if node.kind != KIND_ACTION {
            return Err("nobody acts there".into());
        }
        let (p, na) = (node.player as usize, node.num_children as usize);
        let rr = [&reach[0][..], &reach[1][..], &reach[2][..]];
        let mut mass = vec![0f32; spot.hands[p].len()];
        compatible_mass(spot, p, rr, &mut mass);
        let sigma = self.average_strategy(idx);
        let mut line = path.to_vec();
        let mut ends = Vec::with_capacity(na);
        let actions = action_views(self, idx);
        for (index, action) in actions.iter().enumerate() {
            line.push(PathStep::Action { index });
            ends.push(action.kind == "fold" || self.betting_over(&line)?);
            line.pop();
        }
        Ok(MwDecision {
            player: p,
            players: node.live.count_ones(),
            street: node.street,
            board: self.board_with(dealt),
            pot: node.put.iter().map(|&x| x as f64).sum(),
            actions,
            history: build_history(self, path)?.0,
            freqs: shares(&sigma, &reach[p], na),
            sigma,
            eq: showdown_equity(spot, node.live, dealt.as_slice(), p, rr, &mass),
            reach: reach[p].clone(),
            evs: match known {
                None if ev_budget(self, node).0 => Some(Arc::new(self.range_evs(path)?)),
                known => known,
            },
            ends,
        })
    }

    fn board_with(&self, dealt: Dealt) -> Vec<String> {
        let all = self.spot.board.iter().chain(dealt.as_slice());
        all.map(|&c| card_to_string(c)).collect()
    }

    /// `evs` of `exploit_view` for the player to act, without the rest of
    /// that view. Worked out on the branch the solver visits, where the locks
    /// are, and read back through the suit swap.
    fn range_evs(&self, path: &[PathStep]) -> Result<Vec<Vec<Option<f32>>>, String> {
        let spot = &*self.spot;
        let (canon, perm) = self.canonical_path_with_perm(path);
        let Walk {
            idx,
            reach,
            dealt,
            ev_live,
        } = walk_for_view(self, &canon)?;
        let node = &spot.tree.nodes[idx as usize];
        let p = node.player as usize;
        let rr = [&reach[0][..], &reach[1][..], &reach[2][..]];
        let mut mass = vec![0f32; spot.hands[p].len()];
        compatible_mass(spot, p, rr, &mut mass);
        let board = dealt.as_slice().iter().fold(0, |m, &c| m | card_mask(c));
        for (m, h) in mass.iter_mut().zip(&spot.hands[p]) {
            if h.mask & board != 0 {
                *m = 0.0;
            }
        }
        let cfv: Vec<Vec<f32>> = (0..node.num_children as usize)
            .map(|a| self.node_values(spot.tree.child(node, a), p, rr, dealt, true))
            .collect();
        let ev_of = display_ev(self, node, ev_live, p, &mass, &cfv);
        let worth = |&i: &u16| {
            cfv.iter()
                .map(|v| ev_of(v[i as usize], i as usize))
                .collect()
        };
        let hands = &spot.hand_perm[p][perm_index(spot, &perm)?];
        Ok(hands.iter().map(worth).collect())
    }

    /// Give the user other cards for the same decision: ones the solve also
    /// brings there and for which its two best actions are worth about the
    /// same (within `CLOSE` of the pot), or, where nothing has a price, ones
    /// it mixes its play with (`MIXES`). The cards stay as dealt when none
    /// are close.
    pub fn deal_close(&self, dealt: &mut MwDealt, d: &MwDecision, rng: &mut Rng) {
        let taken: u64 = (0..NP)
            .filter(|&p| p != d.player)
            .map(|p| card_mask(dealt.cards[p].0) | card_mask(dealt.cards[p].1))
            .sum();
        let hands = &self.spot.hands[d.player];
        let weight = &self.spot.weights[d.player];
        let solved = |a: usize| d.freqs[a] >= PLAYED as f64;
        let close = |i: usize| match &d.evs {
            Some(evs) => close_call(&evs[i], solved, CLOSE * d.pot),
            None => {
                let often = |a: &usize| solved(*a) && d.sigma[a * hands.len() + i] >= MIXES;
                d.reach[i] >= HELD * weight[i] && (0..d.actions.len()).filter(often).count() > 1
            }
        };
        let weights: Vec<f64> = hands
            .iter()
            .enumerate()
            .map(|(i, h)| match h.mask & taken == 0 && close(i) {
                true => d.reach[i] as f64,
                false => 0.0,
            })
            .collect();
        if let Some(i) = draw(weights.iter().copied(), rng) {
            dealt.cards[dealt.hero] = (hands[i].c1, hands[i].c2);
        }
    }

    /// Who takes what at the end of `path`, side pots and rake included, or
    /// `None` when the hand is not over there.
    pub fn settle(
        &self,
        path: &[PathStep],
        cards: &[Cards; NP],
    ) -> Result<Option<MwSettled>, String> {
        let (idx, _, dealt) = walk(self, path)?;
        let node = &self.spot.tree.nodes[idx as usize];
        if matches!(node.kind, KIND_ACTION | KIND_CHANCE) {
            return Ok(None);
        }
        let mut board = self.spot.board.clone();
        board.extend_from_slice(dealt.as_slice());
        let ranks: [Option<u32>; NP] = std::array::from_fn(|p| {
            (node.kind != KIND_TERM_FOLD && node.live & (1 << p) != 0).then(|| {
                let mut all = board.clone();
                all.extend([cards[p].0, cards[p].1]);
                evaluate7(&all)
            })
        });
        let cfg = &self.spot.tree.config;
        let put = node.put.map(|x| x as f64);
        let won = std::array::from_fn(|p| {
            let pay = payoff_table(node, p, cfg.rake_pct, cfg.rake_cap);
            let (q, r) = others(p);
            let against = |o: usize| ranks[o].cmp(&ranks[p]) as i8 + 1;
            // the part of a bet nobody called comes back, it was never won
            let back = put[p] - put[q].max(put[r]);
            let won = pay[against(q) as usize][against(r) as usize] + put[p] - back.max(0.0);
            // (a folded player's row says nothing about who has the best hand)
            if node.live & (1 << p) == 0 || won < 1e-6 {
                0.0
            } else {
                won
            }
        });
        Ok(Some(MwSettled {
            board: self.board_with(dealt),
            won,
            ranks,
        }))
    }
}
