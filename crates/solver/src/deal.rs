//! Practice: a hand dealt from a solve and played on by it.
//!
//! Both players get cards from the ranges they bring to the spot, and the
//! seats play as the solve plays those very cards, drawn at random by its
//! mix. The page's user sits in one seat (`hero`): play stops at their
//! decisions, and `play_on` goes on from the action they chose.
//!
//! Only solved play is dealt. An action the acting range takes under
//! `PLAYED` of the time starts a line nobody was trained on (see
//! `Solver::rare_step`), so the solve's own seat never picks one, and the
//! caller ends the hand after the user does. And only solved play is asked
//! for: what the user locked, or gave to a player model, is played as they
//! said and never put to them as an answer to learn.

use crate::cards::{card_mask, card_to_string, Card};
use crate::cfr::Solver;
use crate::datagen::Rng;
use crate::query::{HistoryStep, NodeView, PathStep, PROFILE_LABEL};
use crate::reasons::PLAYED;
use crate::tree::{KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, SENTINEL};

/// Deals tried for one that reaches the user's decision on the street asked for.
pub(crate) const TRIES: usize = 4_000;
/// Two actions are close when their values are within this share of the pot.
pub(crate) const CLOSE: f64 = 0.05;

/// Where a dealt hand stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stand {
    /// The user's turn.
    Turn,
    /// This player folded.
    Fold(usize),
    /// All the cards are out and nobody folded.
    Showdown,
}

/// A hand dealt to the user's decision.
pub struct Dealt {
    /// The two players' cards, first to act after the flop first.
    pub cards: [(Card, Card); 2],
    pub hero: usize,
    pub path: Vec<PathStep>,
}

/// One index drawn by weight, or `None` when nothing weighs anything.
pub(crate) fn draw(weights: impl Iterator<Item = f64> + Clone, rng: &mut Rng) -> Option<usize> {
    let total: f64 = weights.clone().sum();
    if total.is_nan() || total <= 1e-12 {
        return None;
    }
    let mut at = rng.f64() * total;
    let mut last = None;
    for (i, w) in weights.enumerate() {
        if w <= 0.0 {
            continue;
        }
        last = Some(i);
        at -= w;
        if at < 0.0 {
            break;
        }
    }
    last
}

// When these cards only play rare actions, fall back to the range, keeping
// the same cutoff for both draws.
pub(crate) fn draw_played(
    share: &[f64],
    all: f64,
    hand: impl Fn(usize) -> f64 + Copy,
    rng: &mut Rng,
) -> Option<usize> {
    let played = |a: usize| all > 0.0 && share[a] >= PLAYED as f64 * all;
    let actions = 0..share.len();
    let mine = actions
        .clone()
        .map(|a| if played(a) { hand(a) } else { 0.0 });
    let range = actions.map(|a| if played(a) { share[a] } else { 0.0 });
    draw(mine, rng).or_else(|| draw(range, rng))
}

impl Solver {
    /// True when `seat` plays a player model in this solve: every decision of
    /// it is locked, and none is an answer to learn.
    pub fn plays_a_model(&self, seat: usize) -> bool {
        let nodes = &self.spot.tree.nodes;
        self.lock_labels.iter().any(|(&n, l)| {
            l.starts_with(PROFILE_LABEL) && nodes[n as usize].player as usize == seat
        })
    }

    /// True when the user locked how the decision at `path` is played. A lock
    /// sits on the branch of its suit group that is solved.
    fn settled(&self, path: &[PathStep]) -> Result<bool, String> {
        if self.locks.is_empty() {
            return Ok(false);
        }
        let at = self.walk_path(&self.canonical_path(path))?.node_idx;
        Ok(self.locks.contains_key(&at))
    }

    /// Where every step of `path` was taken and what could be done there
    /// (`NodeView::history`), without the values of the node it ends on.
    pub fn path_history(&self, path: &[PathStep]) -> Result<Vec<HistoryStep>, String> {
        self.build_history(path)
    }

    /// True when nobody acts again after `path`: a fold, a call on the river,
    /// a call that puts a player all-in. Such an action has a price even
    /// where the range hardly ever takes it, since no play comes after it.
    pub fn betting_over(&self, path: &[PathStep]) -> Result<bool, String> {
        let tree = &self.spot.tree;
        let mut idx = self.walk_path(path)?.node_idx;
        loop {
            let node = &tree.nodes[idx as usize];
            match node.kind {
                KIND_ACTION => return Ok(false),
                KIND_CHANCE => {
                    let kids = node.children_start as usize;
                    idx = *tree.children[kids..kids + 52]
                        .iter()
                        .find(|&&c| c != SENTINEL)
                        .ok_or("no card is left to deal")?;
                }
                _ => return Ok(true),
            }
        }
    }

    /// Play the hand on from the end of `path`, adding the steps to it: the
    /// next cards come off the deck, and both seats act as the solve does
    /// with their cards, until it is `hero`'s turn on street `from` or later
    /// (0 flop, 1 turn, 2 river) or the hand is over. A decision of `hero`'s
    /// that the user locked is played as locked.
    pub fn play_on(
        &self,
        path: &mut Vec<PathStep>,
        cards: [(Card, Card); 2],
        hero: usize,
        from: u8,
        rng: &mut Rng,
    ) -> Result<Stand, String> {
        let spot = &*self.spot;
        let seat = |p: usize| {
            let want = card_mask(cards[p].0) | card_mask(cards[p].1);
            spot.hands[p]
                .iter()
                .position(|h| h.mask == want)
                .ok_or("these cards are not in that player's range")
        };
        let at = [seat(0)?, seat(1)?];
        let held = [cards[0].0, cards[0].1, cards[1].0, cards[1].1];
        loop {
            let walk = self.walk_path(path)?;
            let node = &spot.tree.nodes[walk.node_idx as usize];
            let kids = node.children_start as usize;
            match node.kind {
                KIND_ACTION => {
                    let p = node.player as usize;
                    if p == hero && node.street >= from && !self.settled(path)? {
                        return Ok(Stand::Turn);
                    }
                    let (na, nh) = (node.num_children as usize, spot.hands[p].len());
                    let sigma = self.average_strategy(walk.node_idx, node);
                    // how often the range takes each action
                    let mut share = vec![0f64; na];
                    let mut all = 0f64;
                    for (i, &r) in walk.reach[p].iter().enumerate() {
                        all += r as f64;
                        for (a, s) in share.iter_mut().enumerate() {
                            *s += r as f64 * sigma[a * nh + i] as f64;
                        }
                    }
                    let mine = |a: usize| sigma[a * nh + at[p]] as f64;
                    let index =
                        draw_played(&share, all, mine, rng).ok_or("nothing is solved here")?;
                    path.push(PathStep::Action { index });
                }
                KIND_CHANCE => {
                    let out: Vec<Card> = (0..52u8)
                        .filter(|&c| {
                            spot.tree.children[kids + c as usize] != SENTINEL
                                && !walk.dealt.contains(c)
                                && !held.contains(&c)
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
                KIND_TERM_FOLD => return Ok(Stand::Fold(node.player as usize)),
                _ => return Ok(Stand::Showdown),
            }
        }
    }

    /// Deal a hand and play it to `hero`'s first decision on street `from`
    /// or later. Hands that end before that are thrown away and dealt again.
    pub fn deal_hand(&self, hero: usize, from: u8, rng: &mut Rng) -> Result<Dealt, String> {
        let spot = &*self.spot;
        if self.plays_a_model(hero) {
            return Err("that seat plays a player model in this solve, so there is no answer to learn in it: take the other one".into());
        }
        for _ in 0..TRIES {
            let mut pick = |p: usize| draw(spot.weights[p].iter().map(|&w| w as f64), rng);
            let (Some(a), Some(b)) = (pick(0), pick(1)) else {
                return Err("a range is empty".into());
            };
            let (a, b) = (&spot.hands[0][a], &spot.hands[1][b]);
            if a.mask & b.mask != 0 {
                continue;
            }
            let cards = [(a.c1, a.c2), (b.c1, b.c2)];
            let mut path = Vec::new();
            if self.play_on(&mut path, cards, hero, from, rng)? == Stand::Turn {
                return Ok(Dealt { cards, hero, path });
            }
        }
        Err(if self.locks.is_empty() {
            "the solve hardly ever gets to a decision of yours there".into()
        } else {
            "the solve hardly ever gets to a decision of yours there that you did not lock".into()
        })
    }

    /// True when the decision at `path` can be practiced: the solve gets there
    /// by actions the acting ranges take at least `PLAYED` of the time, there
    /// is something to decide, and the user did not lock how it is played. Not
    /// while the solve is older than the locks: its play answers the game before.
    pub fn can_deal_at(&self, path: &[PathStep]) -> Result<bool, String> {
        let node = &self.spot.tree.nodes[self.walk_path(path)?.node_idx as usize];
        Ok(self.iteration > 0
            && !self.locks_moved()
            && node.kind == KIND_ACTION
            && node.num_children > 1
            && !self.settled(path)?
            && self.rare_step(path)?.is_none())
    }

    /// Deal a hand that stands at the decision at `path`: the player to act
    /// there is the user, and both get cards as often as the solve brings
    /// them there.
    pub fn deal_at(&self, path: &[PathStep], rng: &mut Rng) -> Result<Dealt, String> {
        let spot = &*self.spot;
        let walk = self.walk_path(path)?;
        let node = &spot.tree.nodes[walk.node_idx as usize];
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
        for _ in 0..TRIES {
            let mut pick = |p: usize| draw(walk.reach[p].iter().map(|&w| w as f64), rng);
            let (Some(a), Some(b)) = (pick(0), pick(1)) else {
                break;
            };
            let (a, b) = (&spot.hands[0][a], &spot.hands[1][b]);
            if a.mask & b.mask == 0 {
                return Ok(Dealt {
                    cards: [(a.c1, a.c2), (b.c1, b.c2)],
                    hero: node.player as usize,
                    path: path.to_vec(),
                });
            }
        }
        Err("no two hands get to this decision together".into())
    }

    /// Give the user other cards for the same decision: ones the solve also
    /// brings there and for which its two best actions are worth about the
    /// same (within `CLOSE` of the pot). `view` is the decision, `evs` what
    /// each action is worth per hand of the user's range there, `freqs` how
    /// often the range takes each action. The cards stay as dealt when none
    /// are close.
    pub fn deal_close(
        &self,
        dealt: &mut Dealt,
        view: &NodeView,
        evs: &[Option<Vec<Option<f32>>>],
        freqs: &[f64],
        rng: &mut Rng,
    ) {
        let other = dealt.cards[1 - dealt.hero];
        let taken = card_mask(other.0) | card_mask(other.1);
        let gap = CLOSE * view.pot;
        let hands = &view.players[dealt.hero].hands;
        let weights: Vec<f64> = hands
            .iter()
            .zip(evs)
            .map(|(h, evs)| {
                let free = taken & (card_mask(h.c1) | card_mask(h.c2)) == 0;
                let close = evs
                    .as_deref()
                    .is_some_and(|evs| close_call(evs, |a| freqs[a] >= PLAYED as f64, gap));
                if free && close {
                    h.reach as f64
                } else {
                    0.0
                }
            })
            .collect();
        if let Some(i) = draw(weights.iter().copied(), rng) {
            dealt.cards[dealt.hero] = (hands[i].c1, hands[i].c2);
        }
    }
}

/// True when the two best solved actions are within `gap` of each other.
pub(crate) fn close_call(evs: &[Option<f32>], solved: impl Fn(usize) -> bool, gap: f64) -> bool {
    let mut worth: Vec<f64> = evs
        .iter()
        .enumerate()
        .filter(|(a, _)| solved(*a))
        .filter_map(|(_, v)| v.map(f64::from))
        .collect();
    worth.sort_by(|a, b| b.total_cmp(a));
    worth.len() > 1 && worth[0] - worth[1] <= gap
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::parse_cards;
    use crate::game::{Spot, SpotConfig};
    use crate::tree::{parse_sizes, StreetSizing, TreeConfig};

    #[test]
    fn range_fallback_never_deals_a_rare_action() {
        let mut rng = Rng::new(7);
        let share = [0.04, 0.96];
        for _ in 0..512 {
            let mine = |a: usize| [1.0, 0.0][a];
            assert_eq!(draw_played(&share, 1.0, mine, &mut rng), Some(1));
        }
        assert_eq!(draw_played(&[0.0; 2], 0.0, |_| 1.0, &mut rng), None);
    }

    fn solved() -> Solver {
        let menu = || StreetSizing {
            bet: parse_sizes("50").unwrap(),
            raise: parse_sizes("60").unwrap(),
            ..Default::default()
        };
        let tree = TreeConfig {
            starting_pot: 10.0,
            effective_stack: 20.0,
            oop: [menu(), menu(), menu()],
            ip: [menu(), menu(), menu()],
            ..Default::default()
        };
        let spot = Spot::new(SpotConfig {
            board: "Ks8h4d".into(),
            range_oop: "KK,AK,KQ,88,A8s,JTs,65s".into(),
            range_ip: "AA,KQ,KJ,QJs,77,44,T9s".into(),
            tree,
        })
        .unwrap();
        let mut s = Solver::new(std::sync::Arc::new(spot));
        for _ in 0..40 {
            s.iterate();
        }
        s.ensure_symmetric();
        s
    }

    fn cards_of(path: &[PathStep]) -> Vec<Card> {
        path.iter()
            .filter_map(|s| match s {
                PathStep::Card { card } => Some(parse_cards(card).unwrap()[0]),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn deals_stop_at_the_users_turn_with_no_card_twice() {
        let s = solved();
        let mut rng = Rng::new(7);
        for hero in 0..2 {
            for from in 0..3u8 {
                for _ in 0..30 {
                    let d = s.deal_hand(hero, from, &mut rng).unwrap();
                    let view = s.node_view(&d.path).unwrap();
                    assert_eq!(view.player, Some(hero as u8));
                    assert!(view.street >= from);
                    let mut seen = parse_cards("Ks8h4d").unwrap();
                    seen.extend(cards_of(&d.path));
                    seen.extend(d.cards.iter().flat_map(|c| [c.0, c.1]));
                    let n = seen.len();
                    seen.sort_unstable();
                    seen.dedup();
                    assert_eq!(seen.len(), n, "a card was dealt twice");
                    // the other seat's own steps are ones the solve makes
                    let mut on = Vec::new();
                    for step in &d.path {
                        if let PathStep::Action { index } = step {
                            let v = s.node_view(&on).unwrap();
                            let p = v.player.unwrap() as usize;
                            let (mut all, mut took) = (0f64, 0f64);
                            for h in &v.players[p].hands {
                                all += h.reach as f64;
                                took +=
                                    h.reach as f64 * h.strategy.as_ref().unwrap()[*index] as f64;
                            }
                            assert!(took >= PLAYED as f64 * all * 0.999);
                        }
                        on.push(step.clone());
                    }
                }
            }
        }
    }

    #[test]
    fn what_the_user_locked_is_played_and_never_asked() {
        let mut s = solved();
        let mut rng = Rng::new(3);
        // the first player's first decision: their hands are asked about later ones
        let mode = crate::query::LockMode::Range {
            freqs: vec![0.5, 0.5],
        };
        s.lock_node(&[], mode, String::new()).unwrap();
        s.ensure_symmetric();
        let check = [PathStep::Action { index: 0 }];
        // behind the lock the play is the one from before it until it is solved again
        assert!(!s.can_deal_at(&check).unwrap());
        let old = s.deal_at(&check, &mut rng).err().unwrap();
        assert!(old.contains("solve again"), "{old}");
        s.iterate();
        s.ensure_symmetric();
        assert!(!s.can_deal_at(&[]).unwrap());
        let locked = s.deal_at(&[], &mut rng).err().unwrap();
        assert!(locked.contains("locked"), "{locked}");
        for _ in 0..30 {
            assert!(!s.deal_hand(0, 0, &mut rng).unwrap().path.is_empty());
        }
        // a player model on the last seat: only the other one has something to learn
        assert!(s.can_deal_at(&check).unwrap());
        let station = crate::query::PostflopStats {
            contextual_betting: None,
            cbet: [40.0; 3],
            fold_to_bet: [15.0; 3],
            fold_to_pot: None,
            raise_bet: 2.0,
            donk: 10.0,
            bet_size: "min".into(),
            lead: None,
            stab: None,
            bet_pct: None,
        };
        s.lock_profile(1, &station, Some(1)).unwrap();
        s.iterate();
        s.ensure_symmetric();
        assert_eq!([0, 1].map(|p| s.plays_a_model(p)), [false, true]);
        assert!(!s.can_deal_at(&check).unwrap());
        let none = s.deal_hand(1, 0, &mut rng).err().unwrap();
        assert!(none.contains("player model"), "{none}");
        for _ in 0..10 {
            let d = s.deal_hand(0, 0, &mut rng).unwrap();
            assert_eq!(s.node_view(&d.path).unwrap().player, Some(0));
        }
    }

    #[test]
    fn a_hand_plays_on_to_its_end() {
        let s = solved();
        let mut rng = Rng::new(3);
        let (mut folds, mut shown) = (0, 0);
        for _ in 0..60 {
            let d = s.deal_hand(1, 0, &mut rng).unwrap();
            let mut path = d.path.clone();
            // the user takes the last action of the menu each time
            let end = loop {
                let v = s.node_view(&path).unwrap();
                path.push(PathStep::Action {
                    index: v.actions.len() - 1,
                });
                match s.play_on(&mut path, d.cards, 1, 0, &mut rng).unwrap() {
                    Stand::Turn => continue,
                    end => break end,
                }
            };
            let v = s.node_view(&path).unwrap();
            match end {
                Stand::Fold(p) => {
                    assert_eq!(p, 0, "the user never folds here");
                    assert_eq!(v.node_type, "terminal_fold");
                    folds += 1;
                }
                _ => {
                    assert_eq!(v.node_type, "terminal_showdown");
                    assert_eq!(v.board.len(), 5);
                    shown += 1;
                }
            }
            assert_eq!(s.path_history(&path).unwrap().len(), path.len() + 1);
            assert!(s.betting_over(&path).unwrap());
            assert!(!s.betting_over(&d.path).unwrap());
        }
        assert!(folds > 0 && shown > 0);
    }

    #[test]
    fn a_drill_deals_the_hands_that_get_to_its_decision() {
        let s = solved();
        let mut rng = Rng::new(5);
        // decisions on every street that the solve plays its way to
        let lines: Vec<_> = (0..6)
            .map(|i| s.deal_hand(i % 2, i as u8 / 2, &mut rng).unwrap().path)
            .collect();
        for line in &lines {
            let view = s.node_view(line).unwrap();
            let hero = view.player.unwrap() as usize;
            assert!(s.can_deal_at(line).unwrap());
            for _ in 0..40 {
                let d = s.deal_at(line, &mut rng).unwrap();
                assert_eq!((d.hero, d.path.len()), (hero, line.len()));
                let mut seen: Vec<Card> = view
                    .board
                    .iter()
                    .map(|c| parse_cards(c).unwrap()[0])
                    .collect();
                for p in 0..2 {
                    let c = d.cards[p];
                    let held = view.players[p].hands.iter().find(|h| (h.c1, h.c2) == c);
                    assert!(held.unwrap().reach > 0.0, "a hand that never gets there");
                    seen.extend([c.0, c.1]);
                }
                let n = seen.len();
                seen.sort_unstable();
                seen.dedup();
                assert_eq!(seen.len(), n, "a card was dealt twice");
                // and it plays on from there
                let mut on = d.path.clone();
                on.push(PathStep::Action { index: 0 });
                s.play_on(&mut on, d.cards, d.hero, 0, &mut rng).unwrap();
            }
        }
    }

    #[test]
    fn a_drill_needs_a_decision_the_solve_gets_to() {
        let mut s = solved();
        let mut rng = Rng::new(5);
        // after a check, a bet and a fold nobody acts
        let mut over = vec![PathStep::Action { index: 0 }, PathStep::Action { index: 1 }];
        over.push(PathStep::Action { index: 0 });
        assert!(!s.can_deal_at(&over).unwrap());
        assert!(s.deal_at(&over, &mut rng).is_err());
        assert!(s.can_deal_at(&[PathStep::Action { index: 9 }]).is_err());
        // a bet the range is held to never making
        let mode = crate::query::LockMode::Range {
            freqs: vec![1.0, 0.0],
        };
        s.lock_node(&[], mode, String::new()).unwrap();
        s.iterate();
        s.ensure_symmetric();
        let bet = [PathStep::Action { index: 1 }];
        assert!(s.rare_step(&bet).unwrap().is_some());
        assert!(!s.can_deal_at(&bet).unwrap());
        assert!(s.deal_at(&bet, &mut rng).is_err());
    }

    #[test]
    fn close_ones_are_close() {
        let s = solved();
        let mut rng = Rng::new(11);
        let solved = |_| true;
        assert!(close_call(&[Some(1.0), Some(0.9), None], solved, 0.2));
        assert!(!close_call(&[Some(1.0), Some(0.9)], |a| a == 0, 0.2));
        assert!(!close_call(&[Some(1.0), Some(0.5)], solved, 0.2));
        for _ in 0..20 {
            let mut d = s.deal_hand(0, 0, &mut rng).unwrap();
            let view = s.node_view(&d.path).unwrap();
            let evs: Vec<_> = s
                .exploit_view(&d.path, 0)
                .unwrap()
                .hands
                .into_iter()
                .map(|h| h.evs)
                .collect();
            let freqs = vec![1.0; view.actions.len()];
            let any = evs.iter().zip(&view.players[0].hands).any(|(e, h)| {
                h.reach > 0.0
                    && e.as_deref()
                        .is_some_and(|e| close_call(e, solved, CLOSE * view.pot))
            });
            s.deal_close(&mut d, &view, &evs, &freqs, &mut rng);
            let i = view.players[0]
                .hands
                .iter()
                .position(|h| (h.c1, h.c2) == d.cards[0])
                .unwrap();
            if any {
                assert!(close_call(
                    evs[i].as_deref().unwrap(),
                    solved,
                    CLOSE * view.pot
                ));
            }
            let (a, b) = (d.cards[0], d.cards[1]);
            assert!(![b.0, b.1].contains(&a.0) && ![b.0, b.1].contains(&a.1));
        }
    }
}
