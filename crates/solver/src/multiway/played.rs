//! One played hand in a three-player solve, for a check of the user's own
//! hands (the server's `hands_three.rs`): what a decision of theirs looked
//! like, what each action was worth to their two cards, how often a bet wins
//! the pot at once, and a line the solve hardly plays learned after all.
//!
//! `query::node_view` answers for every hand of every player and refuses the
//! dearest values on the first street of a big spot, since a page waits for
//! it. A check waits for a whole solve anyway and asks about one hand.

use super::{
    eval::{compatible_mass, showdown_equity},
    query::{action_views, display_ev, walk_for_view, Walk},
    solver::{Dealt, MwSolver},
    tree::*,
};
use crate::{
    cards::card_to_string,
    query::{ActionView, PathStep},
    reasons::try_share,
    tree::{Action, SENTINEL},
};

/// The user's own cards at a decision.
#[derive(Debug, Clone)]
pub struct Held {
    /// How often these cards take each action (at their own decision only).
    pub strategy: Option<Vec<f32>>,
    /// The share of these cards that the solve brings here (1 = all).
    pub arrives: f64,
    /// How often they win at showdown against what the other players bring
    /// here, with no more betting (a tie counts for its share).
    pub eq: Option<f32>,
}

/// A place in the hand, as one player's cards see it.
#[derive(Debug, Clone)]
pub struct Decision {
    pub street: u8,
    pub board: Vec<String>,
    pub pot: f64,
    /// Whose turn it is; nobody's where only cards are left.
    pub player: Option<usize>,
    /// Who is still in.
    pub live: [bool; NP],
    pub actions: Vec<ActionView>,
    /// How often the range of the player to act takes each action.
    pub freqs: Vec<f64>,
    /// None: the cards are in no range, or a dealt card is one of them.
    pub held: Option<Held>,
}

/// Everybody's reach and `p`'s mass of the others' cards at the end of a path.
struct Place {
    walk: Walk,
    mass: Vec<f32>,
    /// The hand asked about, under the suits of the branch that is solved.
    hand: Option<usize>,
}

impl MwSolver {
    fn place(&self, path: &[PathStep], p: usize, cards: (u8, u8)) -> Result<Place, String> {
        let spot = &*self.spot;
        let (canon, perm) = self.canonical_path_with_perm(path);
        let walk = walk_for_view(self, &canon)?;
        let mut mass = vec![0f32; spot.hands[p].len()];
        let [a, b, c] = &walk.reach;
        compatible_mass(spot, p, [a, b, c], &mut mass);
        let gone = walk.dealt.as_slice().iter().fold(0u64, |m, &c| m | 1 << c);
        for (m, h) in mass.iter_mut().zip(&spot.hands[p]) {
            if h.mask & gone != 0 {
                *m = 0.0;
            }
        }
        let k = spot
            .suit_perms
            .iter()
            .position(|pm| *pm == perm)
            .ok_or("suit permutation is not in the spot symmetry group")?;
        let hand = spot.hands[p]
            .iter()
            .position(|h| (h.c1, h.c2) == cards || (h.c2, h.c1) == cards)
            .map(|i| spot.hand_perm[p][k][i] as usize)
            .filter(|&j| spot.hands[p][j].mask & gone == 0);
        Ok(Place { walk, mass, hand })
    }

    /// The decision at `path` as the player `p` with `cards` meets it.
    pub fn decision(
        &self,
        path: &[PathStep],
        p: usize,
        cards: (u8, u8),
    ) -> Result<Decision, String> {
        let spot = &*self.spot;
        let Place { walk, mass, hand } = self.place(path, p, cards)?;
        let node = &spot.tree.nodes[walk.idx as usize];
        let mut board: Vec<String> = spot.board.iter().map(|&c| card_to_string(c)).collect();
        // (the cards as they really came, not the suits that stand for them)
        board.extend(path.iter().filter_map(|step| match step {
            PathStep::Card { card } => Some(card.clone()),
            PathStep::Action { .. } => None,
        }));
        let actor = (node.kind == KIND_ACTION).then_some(node.player as usize);
        let na = node.num_children as usize;
        let (mut freqs, mut strategy) = (Vec::new(), None);
        if let Some(k) = actor {
            let nh = spot.hands[k].len();
            let sigma = self.average_strategy(walk.idx);
            let reach = &walk.reach[k];
            let all: f64 = reach.iter().map(|&r| r as f64).sum();
            freqs = (0..na)
                .map(|a| {
                    let row = sigma[a * nh..(a + 1) * nh].iter().zip(reach);
                    let takes: f64 = row.map(|(&s, &r)| s as f64 * r as f64).sum();
                    if all > 1e-12 {
                        takes / all
                    } else {
                        0.0
                    }
                })
                .collect();
            strategy = hand
                .filter(|_| k == p)
                .map(|j| (0..na).map(|a| sigma[a * nh + j]).collect());
        }
        let held = hand.map(|j| {
            let [a, b, c] = &walk.reach;
            let dealt = walk.dealt.as_slice();
            let eq = showdown_equity(spot, node.live, dealt, p, [a, b, c], &mass)[j];
            let weight = spot.weights[p][j];
            Held {
                strategy,
                arrives: if weight > 0.0 {
                    (walk.reach[p][j] / weight) as f64
                } else {
                    0.0
                },
                eq: (!eq.is_nan()).then_some(eq),
            }
        });
        Ok(Decision {
            street: node.street,
            board,
            pot: node.put.iter().map(|&x| x as f64).sum(),
            player: actor,
            live: std::array::from_fn(|k| node.live & (1 << k) != 0),
            actions: action_views(self, walk.idx),
            freqs,
            held,
        })
    }

    /// What each action at `path`, a decision of player `p`, is worth to
    /// `cards` when they play their best from there on (`exploit_view`'s
    /// `evs`). One pass over the tree below for each action.
    pub fn action_evs(
        &self,
        path: &[PathStep],
        p: usize,
        cards: (u8, u8),
    ) -> Result<Vec<Option<f32>>, String> {
        let spot = &*self.spot;
        let Place { walk, mass, hand } = self.place(path, p, cards)?;
        let node = &spot.tree.nodes[walk.idx as usize];
        if node.kind != KIND_ACTION || node.player as usize != p {
            return Err("not a decision of this player".into());
        }
        let [a, b, c] = &walk.reach;
        let values: Vec<Vec<f32>> = (0..node.num_children as usize)
            .map(|act| {
                let child = spot.tree.child(node, act);
                self.node_values(child, p, [a, b, c], walk.dealt, true)
            })
            .collect();
        let ev = display_ev(self, node, walk.ev_live, p, &mass, &values);
        Ok(values
            .iter()
            .map(|cfv| hand.and_then(|j| ev(cfv[j], j)))
            .collect())
    }

    /// How often a bet or raise wins the pot at once: every other player
    /// folds to action `action` of player `p` at `path`, as the solve plays
    /// against someone holding `cards`. None where a player who is all-in
    /// cannot fold.
    pub fn all_fold(
        &self,
        path: &[PathStep],
        action: usize,
        p: usize,
        cards: (u8, u8),
    ) -> Result<Option<f64>, String> {
        let spot = &*self.spot;
        let Place { walk, mass, hand } = self.place(path, p, cards)?;
        let Some(j) = hand.filter(|&j| mass[j] > 0.0) else {
            return Ok(None);
        };
        let node = &spot.tree.nodes[walk.idx as usize];
        if node.kind != KIND_ACTION || action >= node.num_children as usize {
            return Err("no such action here".into());
        }
        let mut reach = walk.reach;
        let mut idx = spot.tree.child(node, action);
        loop {
            let node = &spot.tree.nodes[idx as usize];
            if node.kind == KIND_TERM_FOLD {
                break;
            }
            let k = node.player as usize;
            let fold = (node.kind == KIND_ACTION && k != p)
                .then(|| {
                    let acts = spot.tree.node_actions(node);
                    acts.iter().position(|a| matches!(a, Action::Fold))
                })
                .flatten();
            let Some(fold) = fold else {
                return Ok(None);
            };
            let nh = spot.hands[k].len();
            let sigma = self.average_strategy(idx);
            for (r, s) in reach[k].iter_mut().zip(&sigma[fold * nh..]) {
                *r *= s;
            }
            idx = spot.tree.child(node, fold);
        }
        let mut after = vec![0f32; mass.len()];
        let [a, b, c] = &reach;
        compatible_mass(spot, p, [a, b, c], &mut after);
        Ok(Some((after[j] as f64 / mass[j] as f64).clamp(0.0, 1.0)))
    }

    /// Make every hand take `action` half of the time at the decision at
    /// `path` and play the rest as it does now, scaled down; and hold the
    /// play on the way there as it is solved, so all three still arrive with
    /// the ranges they have now. The two-player `Solver::play_sometimes`, and
    /// like it meant for a private solve that is then solved on, so that
    /// everybody learns the line after that action.
    pub fn play_sometimes(&mut self, path: &[PathStep], action: usize) -> Result<(), String> {
        let canon = self.canonical_path(path);
        let at = walk_for_view(self, &canon)?;
        let node = self.spot.tree.nodes[at.idx as usize].clone();
        let na = node.num_children as usize;
        if node.kind != KIND_ACTION || action >= na {
            return Err("no such action here".to_string());
        }
        let p = node.player as usize;
        let nh = self.spot.hands[p].len();
        let share = try_share(1);
        let mut sigma = self.average_strategy(at.idx);
        for a in 0..na {
            let add = if a == action { share } else { 0.0 };
            for x in &mut sigma[a * nh..(a + 1) * nh] {
                *x = (1.0 - share) * *x + add;
            }
        }
        self.symmetrize_lock(p, at.dealt, na, &mut sigma);
        // every decision on the way, unless a lock holds it already
        for (i, step) in canon.iter().enumerate() {
            if !matches!(step, PathStep::Action { .. }) {
                continue;
            }
            let on_way = walk_for_view(self, &canon[..i])?;
            if self.locks.contains_key(&on_way.idx) {
                continue;
            }
            let node = &self.spot.tree.nodes[on_way.idx as usize];
            let (q, n) = (node.player as usize, node.num_children as usize);
            let mut held = self.average_strategy(on_way.idx);
            self.symmetrize_lock(q, on_way.dealt, n, &mut held);
            self.put_lock(on_way.idx, held, "check: as solved".to_string());
        }
        self.put_lock(at.idx, sigma, "check: line played".to_string());
        // The averages gathered after that action answer a line that was
        // hardly played (see the two-player one for what was measured).
        self.forget_below(self.spot.tree.child(&node, action), at.dealt);
        self.restart_after_locks(self.iteration);
        self.mark_sym_dirty();
        Ok(())
    }

    /// Forget the sums behind the average strategies at every decision from
    /// `node_idx` down, a branch that is solved with `dealt` out. Regrets and
    /// locks stay. Branches whose suits only mirror another's hold nothing.
    fn forget_below(&mut self, node_idx: u32, dealt: Dealt) {
        let spot = self.spot.clone();
        let mut todo = vec![(node_idx, dealt)];
        let mut zero = Vec::new();
        while let Some((idx, dealt)) = todo.pop() {
            let node = &spot.tree.nodes[idx as usize];
            let first = node.children_start as usize;
            match node.kind {
                KIND_ACTION => {
                    let na = node.num_children as usize;
                    let below = &spot.tree.children[first..first + na];
                    todo.extend(below.iter().map(|&c| (c, dealt)));
                    if !self.locks.contains_key(&idx) {
                        let p = node.player as usize;
                        let n = na * spot.hands[p].len();
                        zero.resize(n.max(zero.len()), 0f32);
                        unsafe { self.strat[p].write_f32(idx, node.data_offset, n, &zero[..n]) };
                    }
                }
                KIND_CHANCE => {
                    let kept = spot.perms_fixing(dealt.as_slice());
                    let own = |c: u8| !self.use_isomorphism || spot.card_rep(c, &kept).0 == c;
                    for c in 0..52u8 {
                        let child = spot.tree.children[first + c as usize];
                        if child != SENTINEL && own(c) {
                            todo.push((child, dealt.push(c)));
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        query::{exploit_view, node_view},
        tests::{cfg, solve, R0, R1, R2},
        MwSize, MwSpot,
    };
    use super::*;
    use crate::{cards::parse_cards, cfr::Algorithm, store::Storage};

    fn act(index: usize) -> PathStep {
        PathStep::Action { index }
    }

    fn card(card: &str) -> PathStep {
        PathStep::Card { card: card.into() }
    }

    fn cards(combo: &str) -> (u8, u8) {
        let c = parse_cards(combo).unwrap();
        (c[0], c[1])
    }

    /// The size worked out from one runout is that of the tree that is built.
    #[test]
    fn measured_sizes_are_those_of_the_built_tree() {
        for (board, stacks, bets, raises) in [
            ("Ks9d4c", [20.0; 3], "50", ""),
            ("Ks9s4c", [20.0; 3], "50", ""),
            ("Ks9s4s", [20.0, 6.0, 12.0], "50", ""),
            ("KsKd4c", [12.0, 30.0, 9.0], "75", "a"),
            ("Ks9s4s7s", [90.0, 40.0, 60.0], "33 75", "60"),
            ("Ks9d4c7h2s", [90.0; 3], "33 75", "60 a"),
        ] {
            let c = cfg(
                board,
                ["AA,KQ", "QQ,JTs", "99,A5s"],
                30.0,
                stacks,
                bets,
                raises,
            );
            let size = MwSpot::measure(&c, None).unwrap();
            let spot = MwSpot::new(c).unwrap();
            let mut swept = 0;
            let mut todo = vec![(0u32, Dealt::default())];
            while let Some((idx, dealt)) = todo.pop() {
                let node = &spot.tree.nodes[idx as usize];
                let first = node.children_start as usize;
                match node.kind {
                    KIND_ACTION => {
                        let (na, p) = (node.num_children as usize, node.player as usize);
                        swept += (na * spot.hands[p].len()) as u64;
                        todo.extend((0..na).map(|a| (spot.tree.children[first + a], dealt)));
                    }
                    KIND_CHANCE => {
                        let kept = spot.perms_fixing(dealt.as_slice());
                        for c in 0..52u8 {
                            let child = spot.tree.children[first + c as usize];
                            if child != SENTINEL && spot.card_rep(c, &kept).0 == c {
                                todo.push((child, dealt.push(c)));
                            }
                        }
                    }
                    _ => {}
                }
            }
            let built = MwSize {
                nodes: spot.tree.nodes.len() as u64,
                entries: spot.tree.data_size.iter().sum(),
                swept,
            };
            assert_eq!(size, built, "{board} {stacks:?}");
        }
        let deep = cfg("Ks9d4c", [R0, R1, R2], 5.0, [100.0; 3], "33 75", "60");
        assert!(MwSpot::measure(&deep, Some(500)).is_err());
    }

    /// One hand's numbers are those the Browse page shows for it, also past a
    /// card whose suit only mirrors the one that was solved.
    #[test]
    fn one_hand_reads_as_it_does_in_browse() {
        let c = cfg("Ks9s4c7c", [R0, R1, R2], 30.0, [60.0; 3], "66", "a");
        let (s, _) = solve(c, 40, Storage::F32, true, Algorithm::Dcfr);
        let checked = [act(0), act(0), act(0)];
        let river = |c: &str| [&checked[..], &[card(c), act(1)]].concat();
        let spots: [(Vec<PathStep>, usize, &str); 6] = [
            (vec![], 0, "AhKh"),
            (vec![act(1)], 1, "QhJh"),
            (vec![act(1), act(0)], 2, "AdKd"),
            (river("2d"), 1, "QdJd"),
            (river("2h"), 1, "QdJd"),
            (river("2h"), 1, "AcJc"),
        ];
        let close = |a: Option<f32>, b: Option<f32>| match (a, b) {
            (Some(a), Some(b)) => (a - b).abs() < 2e-4,
            (a, b) => a.is_none() && b.is_none(),
        };
        for (path, p, combo) in spots {
            let at = format!("{combo} after {} steps", path.len());
            let d = s.decision(&path, p, cards(combo)).unwrap();
            let view = node_view(&s, &path).unwrap();
            let best = exploit_view(&s, &path, p).unwrap();
            assert_eq!(d.player, Some(p));
            assert_eq!((&d.board, d.live), (&view.board, view.live), "{at}");
            assert!((d.pot - view.pot).abs() < 1e-6);
            let hand = |h: &str| cards(h) == cards(combo);
            let h = view.players[p]
                .hands
                .iter()
                .find(|h| hand(&h.combo))
                .unwrap();
            let held = d.held.expect("in the range");
            for (x, y) in held
                .strategy
                .unwrap()
                .iter()
                .zip(h.strategy.as_ref().unwrap())
            {
                assert!((x - y).abs() < 1e-4, "{at}: {x} {y}");
            }
            assert!((held.arrives - h.reach as f64).abs() < 1e-4, "{at}");
            assert!(close(held.eq, h.eq), "{at}: {:?} {:?}", held.eq, h.eq);
            let all: f64 = view.players[p].hands.iter().map(|h| h.reach as f64).sum();
            for (a, &f) in d.freqs.iter().enumerate() {
                let takes = |h: &crate::query::HandView| {
                    h.reach as f64 * h.strategy.as_ref().unwrap()[a] as f64
                };
                let want = view.players[p].hands.iter().map(takes).sum::<f64>() / all;
                assert!((f - want).abs() < 1e-4, "{at}: action {a} {f} {want}");
            }
            let evs = s.action_evs(&path, p, cards(combo)).unwrap();
            let b = best.hands.iter().find(|h| hand(&h.combo)).unwrap();
            for (x, y) in evs.iter().zip(b.evs.as_ref().unwrap()) {
                assert!(close(*x, *y), "{at}: {evs:?} {:?}", b.evs);
            }
        }
        // someone else's turn, cards that are on the board, a hand nobody has
        assert!(s.action_evs(&[], 1, cards("QhJh")).is_err());
        assert!(s
            .decision(&[], 1, cards("QhJh"))
            .unwrap()
            .held
            .unwrap()
            .strategy
            .is_none());
        assert!(s
            .decision(&river("2d"), 0, cards("AcKs"))
            .unwrap()
            .held
            .is_none());
        assert!(s.decision(&[], 0, cards("7h2d")).unwrap().held.is_none());
    }

    /// How often both others fold, against every pair of hands counted out.
    #[test]
    fn a_bet_wins_at_once_when_both_others_fold() {
        let c = cfg("Ks9s4c7c2h", [R0, R1, R2], 30.0, [60.0; 3], "66", "a");
        let (s, _) = solve(c, 60, Storage::F32, true, Algorithm::Dcfr);
        let me = cards("AhKh");
        let got = s.all_fold(&[], 1, 0, me).unwrap().unwrap();
        let folds = |path: &[PathStep], p: usize| -> Vec<(u64, f64, f64)> {
            let view = node_view(&s, path).unwrap();
            assert_eq!(view.actions[0].kind, "fold");
            let hands = &view.players[p].hands;
            let row = |h: &crate::query::HandView| {
                let (a, b) = cards(&h.combo);
                let mask = 1u64 << a | 1 << b;
                (mask, h.reach as f64, h.strategy.as_ref().unwrap()[0] as f64)
            };
            hands.iter().map(row).collect()
        };
        let mine = 1u64 << me.0 | 1 << me.1;
        let (one, two) = (folds(&[act(1)], 1), folds(&[act(1), act(0)], 2));
        let (mut all, mut both) = (0.0, 0.0);
        for (m1, r1, f1) in one.iter().filter(|h| h.0 & mine == 0) {
            for (_, r2, f2) in two.iter().filter(|h| h.0 & (mine | m1) == 0) {
                all += r1 * r2;
                both += r1 * r2 * f1 * f2;
            }
        }
        assert!((got - both / all).abs() < 1e-4, "{got} {}", both / all);
        assert!(got > 0.05 && got < 0.95, "{got}");
        // after a check nobody folds; and with one player already out only the
        // other's fold counts
        assert_eq!(s.all_fold(&[], 0, 0, me).unwrap(), None);
        // an all-in player cannot fold: 1 shoves over the bet, 2 folds, and
        // player 0 can only call or fold
        let view = node_view(&s, &[act(1)]).unwrap();
        let shove = view.actions.iter().position(|a| a.kind == "raise").unwrap();
        let faced = [act(1), act(shove), act(0)];
        assert_eq!(s.all_fold(&faced, 1, 0, me).unwrap(), None);
    }

    /// A line that the solve never takes: made half of everybody's play there
    /// and solved on, the players after it have learned what to do, and the
    /// way there stays as it was.
    #[test]
    fn a_line_hardly_played_is_learned() {
        let c = cfg("Ks9s4c7c", [R0, R1, R2], 30.0, [60.0; 3], "66", "a");
        let (mut s, _) = solve(c, 60, Storage::Compressed, true, Algorithm::Dcfr);
        let way = [act(0), act(0), act(0), card("2h")];
        let before: Vec<Vec<f32>> = (0..3)
            .map(|i| {
                let at = super::super::query::walk(&s, &way[..i]).unwrap().0;
                s.average_strategy(at)
            })
            .collect();
        s.play_sometimes(&way, 1).unwrap();
        for _ in 0..60 {
            s.iterate();
        }
        for (i, was) in before.iter().enumerate() {
            let at = super::super::query::walk(&s, &way[..i]).unwrap().0;
            for (x, y) in s.average_strategy(at).iter().zip(was) {
                assert!((x - y).abs() < 1e-3, "step {i}: {x} {y}");
            }
        }
        let bet = s.decision(&way, 0, cards("AhKh")).unwrap();
        assert!(bet.freqs[1] >= 0.5 - 1e-3, "{:?}", bet.freqs);
        // the first one to face that bet plays close to their best against it
        let faced = [&way[..], &[act(1)]].concat();
        let view = exploit_view(&s, &faced, 1).unwrap();
        assert!(view.avg_gain.unwrap() < 0.3, "{:?}", view.avg_gain);
        assert!(s.play_sometimes(&way, 9).is_err());
    }
}
