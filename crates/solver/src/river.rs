//! What the endings of a river pay, all of them at once.
//!
//! Below a decision on the river no more cards come. Every showdown there is a
//! walk along the same order of hands, only with other numbers, and one walk
//! can carry the numbers of several endings side by side in the processor's
//! wide registers. So a traversal that comes to a river first takes the
//! opponent's way through all of it, which gives the reach at every ending,
//! and works out what they pay four by four. The values are those of
//! `Spot::fold_values` and `Spot::showdown_values`, to the last bit.

use std::cell::Cell;

use crate::{
    cfr::Solver,
    game::{folds, Dealt, Spot},
    scratch::Buf,
    tree::{Node, KIND_ACTION, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN},
};

/// `Node::street` on the river.
const RIVER: u8 = 2;

/// How many endings go side by side.
const LANES: usize = 4;

/// The most nodes of a river that are taken at once. What the opponent comes
/// with to all of its endings and what they pay is in memory together, up to
/// 5 MB in every thread for this many. Most rivers have far fewer. A bigger one
/// goes decision by decision until few enough are left below, which is as fast.
pub(crate) const MOST: u32 = 500;

/// What the endings below a river decision pay one player, for a traversal
/// that comes to them in the order of the tree.
pub(crate) struct River {
    /// Up to `LANES` endings of one kind each: every hand's values side by side.
    groups: Vec<Buf>,
    /// The group of each ending and its place there; none where no hand of the
    /// opponent's comes, which is worth nothing.
    endings: Vec<Option<(u32, u8)>>,
    ending: Cell<usize>,
    /// For each action at each of the opponent's decisions whether it is
    /// followed: always, or only if any of their hands takes it (`way`).
    taken: Vec<bool>,
    action: Cell<usize>,
}

impl River {
    /// Write down the values at the next ending.
    pub fn ending(&self, out: &mut [f32]) {
        let ending = self.endings[self.ending.replace(self.ending.get() + 1)];
        let Some((group, lane)) = ending else {
            return out.fill(0.0);
        };
        let group = &self.groups[group as usize];
        if group.len() == out.len() {
            return out.copy_from_slice(group);
        }
        for (out, group) in out.iter_mut().zip(group.as_chunks::<LANES>().0) {
            *out = group[lane as usize];
        }
    }

    /// The next decision of the opponent's: `out` is written over with what
    /// the actions that are followed are worth together, `below` writes one of
    /// them. Their strategy is in the values already.
    pub fn theirs(
        &self,
        children: &[u32],
        out: &mut [f32],
        mut below: impl FnMut(u32, &mut [f32]),
    ) {
        let mut more: Option<Buf> = None;
        let mut any = false;
        for &child in children {
            if !self.taken[self.action.replace(self.action.get() + 1)] {
                continue;
            }
            if !any {
                below(child, out);
                any = true;
                continue;
            }
            let more = more.get_or_insert_with(|| Buf::for_overwrite(out.len()));
            below(child, more);
            for (out, x) in out.iter_mut().zip(&**more) {
                *out += x;
            }
        }
        if !any {
            out.fill(0.0);
        }
    }
}

/// The opponent's way through a river: every ending, and the reach they come
/// there with.
pub(crate) struct Way {
    /// Their reaches, and whether any hand is in them.
    reaches: Vec<(Buf, bool)>,
    /// The node of each ending, and which of the reaches is theirs there.
    endings: Vec<(u32, usize)>,
    /// See `River`.
    taken: Vec<bool>,
}

impl Solver {
    /// Whether a traversal takes all that follows the decision `node_idx` at
    /// once: on the river, if there is not too much of it (`MOST`).
    pub(crate) fn river_at_once(&self, node_idx: u32) -> bool {
        let tree = &self.spot.tree;
        let node = |at: u32| &tree.nodes[at as usize];
        if node(node_idx).street != RIVER {
            return false;
        }
        // (what is below a node comes right after it, the last action's last)
        let mut last = node_idx;
        while let Some(&child) = tree.children_of(node(last)).last() {
            last = child;
        }
        last - node_idx < self.river_most
    }

    /// The way through the river from its decision `node_idx` on of an
    /// opponent of player `p` who comes there with `reach_o` and plays what
    /// `strategy` writes down. `everywhere`: also behind actions that none of
    /// their hands takes. `reach_o` may be several villains' reaches one after
    /// the other; then so is what `strategy` writes for each action.
    pub(crate) fn way(
        &self,
        node_idx: u32,
        p: usize,
        reach_o: &[f32],
        everywhere: bool,
        strategy: impl Fn(u32, &Node, &mut [f32]),
    ) -> Way {
        let mut here = Buf::for_overwrite(reach_o.len());
        here.copy_from_slice(reach_o);
        let any = here.iter().any(|&r| r > 0.0);
        let mut way = Way {
            reaches: vec![(here, any)],
            endings: Vec::new(),
            taken: Vec::new(),
        };
        self.walk(&mut way, node_idx, p, 0, everywhere, &strategy);
        way
    }

    fn walk(
        &self,
        way: &mut Way,
        node_idx: u32,
        p: usize,
        reach: usize,
        everywhere: bool,
        strategy: &impl Fn(u32, &Node, &mut [f32]),
    ) {
        let node = &self.spot.tree.nodes[node_idx as usize];
        if node.kind != KIND_ACTION {
            return way.endings.push((node_idx, reach));
        }
        let children = self.spot.tree.children_of(node);
        if node.player as usize == p {
            for &child in children {
                self.walk(way, child, p, reach, everywhere, strategy);
            }
            return;
        }
        let nh = way.reaches[reach].0.len();
        let mut sigma = Buf::for_overwrite(children.len() * nh);
        strategy(node_idx, node, &mut sigma);
        for (&child, sigma) in children.iter().zip(sigma.chunks_exact(nh)) {
            let mut there = Buf::for_overwrite(nh);
            let here = &*way.reaches[reach].0;
            for ((there, here), sigma) in there.iter_mut().zip(here).zip(sigma) {
                *there = here * sigma;
            }
            let any = there.iter().any(|&r| r > 0.0);
            way.taken.push(any || everywhere);
            if any || everywhere {
                way.reaches.push((there, any));
                let reach = way.reaches.len() - 1;
                self.walk(way, child, p, reach, everywhere, strategy);
            }
        }
    }
}

impl Way {
    /// Every reach as `of` makes it.
    pub fn with_reaches(mut self, of: impl Fn(&[f32]) -> Buf) -> Way {
        for (reach, _) in &mut self.reaches {
            *reach = of(reach);
        }
        self
    }

    /// What the endings pay player `p` on the board that `dealt` completes.
    pub fn pays(self, spot: &Spot, p: usize, dealt: &Dealt) -> River {
        let mut groups: Vec<Buf> = Vec::new();
        let mut endings = vec![None; self.endings.len()];
        for kind in [KIND_TERM_FOLD, KIND_TERM_SHOWDOWN] {
            let mut left = (self.endings.iter().enumerate()).filter(|&(_, &(node, reach))| {
                spot.tree.nodes[node as usize].kind == kind && self.reaches[reach].1
            });
            loop {
                let mut few = [(0, 0); LANES];
                let mut n = 0;
                for (few, (k, &ending)) in few.iter_mut().zip(&mut left) {
                    *few = ending;
                    endings[k] = Some((groups.len() as u32, n as u8));
                    n += 1;
                }
                groups.push(match n {
                    0 => break,
                    1 => self.pay::<1>(spot, p, dealt, &few[..1]),
                    _ => self.pay::<LANES>(spot, p, dealt, &few[..n]),
                });
            }
        }
        River {
            groups,
            endings,
            ending: Cell::new(0),
            taken: self.taken,
            action: Cell::new(0),
        }
    }

    /// What up to `K` endings of one kind pay each hand, side by side.
    fn pay<const K: usize>(
        &self,
        spot: &Spot,
        p: usize,
        dealt: &Dealt,
        few: &[(u32, usize)],
    ) -> Buf {
        let (mine, theirs) = (&spot.hands[p], &spot.hands[1 - p]);
        // (places left over repeat the first ending)
        let real = few;
        let few: [(u32, usize); K] = std::array::from_fn(|k| *few.get(k).unwrap_or(&few[0]));
        let mut reach = Buf::for_overwrite(K * theirs.len());
        let reach = reach.as_chunks_mut::<K>().0;
        let from = few.map(|(_, k)| &self.reaches[k].0[..theirs.len()]);
        for (j, reach) in reach.iter_mut().enumerate() {
            *reach = std::array::from_fn(|k| from[k][j]);
        }
        let same = &spot.same_combo[p];
        let node = |at: u32| &spot.tree.nodes[at as usize];
        let mut out = Buf::for_overwrite(K * mine.len());
        if node(few[0].0).kind == KIND_TERM_FOLD {
            let pays = few.map(|(at, _)| spot.fold_payoff(at, node(at), p));
            folds(mine, theirs, reach, same, pays, out.as_chunks_mut().0);
        } else {
            let mut pays = [[0f32; K]; 3];
            for (k, (at, _)) in few.into_iter().enumerate() {
                (pays[0][k], pays[1][k], pays[2][k]) = spot.showdown_payoffs(at, node(at), p);
            }
            out.fill(0.0);
            let out = out.as_chunks_mut().0;
            spot.price_showdowns(dealt, p, reach, pays, out);
        }
        if spot.prize.as_ref().is_some_and(|prize| prize.in_play()) {
            // (it goes with the cards of who wins, and few hands have it)
            let mut one = Buf::for_overwrite(mine.len());
            let out = out.as_chunks_mut::<K>().0;
            for (k, &(at, reach)) in real.iter().enumerate() {
                for (one, out) in one.iter_mut().zip(&*out) {
                    *one = out[k];
                }
                spot.add_prize(node(at), dealt, p, &self.reaches[reach].0, &mut one);
                for (out, one) in out.iter_mut().zip(&*one) {
                    out[k] = *one;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cfr::Algorithm,
        game::SpotConfig,
        query::PostflopStats,
        seven_deuce::SevenDeucePrize,
        store::{Storage, Store},
        tree::{BetSize, StreetSizing, TreeConfig},
    };

    /// Any number from 0 to 1 for these three.
    fn dice(a: usize, b: usize, c: usize) -> f32 {
        let mut x = (a as u64) << 40 | (b as u64) << 20 | c as u64;
        x = (x ^ (x >> 31)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        x = (x ^ (x >> 29)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        ((x >> 40) as f64 / (1u64 << 24) as f64) as f32
    }

    fn solver(board: &str, rake_pct: f64, prize: f64) -> Solver {
        Solver::new(spot(board, rake_pct, prize).into())
    }

    /// `prize`: what 7-2 wins from the other player and from one who folded.
    fn spot(board: &str, rake_pct: f64, prize: f64) -> Spot {
        let sizes = StreetSizing {
            bet: vec![BetSize::PotPct(50.0), BetSize::PotPct(120.0)],
            raise: vec![BetSize::PotPct(70.0)],
            ..Default::default()
        };
        let streets = [sizes.clone(), sizes.clone(), sizes];
        let spot = Spot::new(SpotConfig {
            board: board.into(),
            range_oop: "22+,A2s+,K9s+,QTs+,JTs,T9s,AJo+,KQo,72s,72o:0.4".into(),
            range_ip: "TT-22,ATs-A2s,KTs+,Q9s+,J9s+,T8s+,98s,ATo+,KJo+,72o".into(),
            tree: TreeConfig {
                starting_pot: 10.0,
                effective_stack: 60.0,
                rake_pct,
                oop: streets.clone(),
                ip: streets,
                seven_deuce: (prize > 0.0).then_some(SevenDeucePrize {
                    gain: 2.0 * prize,
                    pay: prize,
                    suited: true,
                }),
                ..Default::default()
            },
        });
        spot.unwrap()
    }

    /// The opponent's play in these tests: any, with an action here and there
    /// that no hand takes.
    fn play(at: u32, node: &Node, sigma: &mut [f32]) {
        let na = node.num_children as usize;
        let nh = sigma.len() / na;
        for a in 0..na {
            let never = a > 0 && dice(at as usize, a, 4000) < 0.3;
            for h in 0..nh {
                sigma[a * nh + h] = if never { 0.0 } else { dice(at as usize, a, h) };
            }
        }
    }

    /// Go through the river as a traversal does and ask for every ending.
    /// Returns how many there were and how many actions nobody took.
    fn compare(
        s: &Solver,
        river: &River,
        at: u32,
        p: usize,
        reach: &[f32],
        dealt: &Dealt,
        everywhere: bool,
    ) -> [usize; 2] {
        let spot = &*s.spot;
        let node = &spot.tree.nodes[at as usize];
        let (mine, theirs) = (&spot.hands[p], &spot.hands[1 - p]);
        if node.kind != KIND_ACTION {
            let mut want = vec![0f32; mine.len()];
            if node.kind == KIND_TERM_FOLD {
                spot.fold_values(at, node, p, reach, &mut want);
            } else {
                spot.showdown_values(at, node, dealt, p, reach, &mut want);
            }
            let mut got = vec![f32::NAN; mine.len()];
            river.ending(&mut got);
            assert_eq!(got, want, "the ending at {at}");
            return [1, 0];
        }
        let mut count = [0; 2];
        let mut add = |more: [usize; 2]| (0..2).for_each(|k| count[k] += more[k]);
        let children = spot.tree.children_of(node);
        if node.player as usize == p {
            for &child in children {
                add(compare(s, river, child, p, reach, dealt, everywhere));
            }
            return count;
        }
        let nh = theirs.len();
        let mut sigma = vec![0f32; children.len() * nh];
        play(at, node, &mut sigma);
        let mut ways: Vec<(u32, Vec<f32>)> = Vec::new();
        for (&child, sigma) in children.iter().zip(sigma.chunks(nh)) {
            let there: Vec<f32> = reach.iter().zip(sigma).map(|(r, s)| r * s).collect();
            if there.iter().all(|&r| r == 0.0) {
                add([0, 1]);
                if !everywhere {
                    continue;
                }
            }
            ways.push((child, there));
        }
        // `theirs` goes to the actions that are taken, in this order, and adds
        // up what `below` writes
        let mut k = 0;
        let mut out = vec![f32::NAN; mine.len()];
        river.theirs(children, &mut out, |child, out| {
            assert_eq!(child, ways[k].0);
            add(compare(s, river, child, p, &ways[k].1, dealt, everywhere));
            k += 1;
            out.fill(k as f32);
        });
        assert_eq!(k, ways.len());
        let sum = (k * (k + 1) / 2) as f32;
        assert!(out.iter().all(|&x| x == sum));
        count
    }

    /// Side by side, the endings pay what each pays by itself, to the last
    /// bit: with and without rake (which makes a split pot cost something)
    /// and a prize for 7-2, for both players, behind actions nobody takes, and
    /// in a pot that no hand of the opponent's comes to.
    #[test]
    fn endings_side_by_side_pay_what_each_pays_alone() {
        for (board, rake, prize) in [
            ("Ks7h2d9c4s", 0.0, 0.0),
            ("Ks7h2d9c4s", 0.05, 0.0),
            ("QhJhTh9d9s", 0.05, 0.0),
            ("Ks7h2d9c4s", 0.05, 6.0),
            ("Ks7h2d2c4s", 0.0, 6.0),
        ] {
            let s = solver(board, rake, prize);
            let dealt = Dealt::default();
            for p in 0..2 {
                let nh = s.spot.hands[1 - p].len();
                let some: Vec<f32> = (0..nh).map(|h| dice(9, p, h)).collect();
                for (reach, everywhere) in [(&some, true), (&some, false), (&vec![0.0; nh], true)] {
                    let way = s.way(0, p, reach, everywhere, play);
                    let river = way.pays(&s.spot, p, &dealt);
                    let [endings, never] = compare(&s, &river, 0, p, reach, &dealt, everywhere);
                    assert_eq!(endings, river.endings.len());
                    assert!(
                        endings > 15 && never > 0,
                        "{endings} endings, {never} never"
                    );
                }
            }
        }
    }

    /// Everything the two players have learned, the free one of "trust the
    /// read" too.
    fn learned(s: &Solver) -> Vec<f32> {
        let mut all = Vec::new();
        let mut add = |store: &Store| match store {
            Store::F32(x) => all.extend(x.as_slice()),
            Store::I16 { q, scale } => {
                all.extend(q.as_slice().iter().map(|&x| x as f32));
                all.extend(scale.as_slice());
            }
            Store::U16 { q, scale } => {
                all.extend(q.as_slice().iter().map(|&x| x as f32));
                all.extend(scale.as_slice());
            }
        };
        s.regrets.iter().chain(&s.strat).for_each(&mut add);
        s.preds.iter().flat_map(|p| p.iter()).for_each(&mut add);
        if let Some((_, regrets, sums)) = s.free_villain() {
            [regrets, sums].into_iter().for_each(&mut add);
        }
        all
    }

    /// How a river is taken changes no digit of a solve and of what is
    /// measured on it: all at once, decision by decision, or its larger parts
    /// one way and what is below them the other.
    #[test]
    fn a_solve_is_the_same_however_its_rivers_are_taken() {
        let folds = PostflopStats {
            contextual_betting: None,
            cbet: [60.0, 55.0, 50.0],
            fold_to_bet: [70.0, 70.0, 75.0],
            fold_to_pot: None,
            raise_bet: 5.0,
            donk: 30.0,
            bet_size: "min".into(),
            lead: None,
            stab: None,
            bet_pct: None,
        };
        let (turn, river) = ("As7s2sAh", "Ks7h2d9c4s");
        for (board, algo, storage, prize) in [
            (turn, Algorithm::Dcfr, Storage::Compressed, 0.0),
            (turn, Algorithm::PcfrPlus, Storage::F32, 5.0),
            (river, Algorithm::Dcfr, Storage::F32, 0.0),
            (river, Algorithm::Dcfr, Storage::F32, 5.0),
            (river, Algorithm::PcfrPlus, Storage::Compressed, 0.0),
        ] {
            let spot = std::sync::Arc::new(spot(board, 0.05, prize));
            let solved = [MOST, 0, 12].map(|most| {
                let mut s = Solver::with_storage(spot.clone(), storage);
                (s.river_most, s.algo) = (most, algo);
                let mut found = Vec::new();
                for trust in [None, Some(1.0), Some(0.4)] {
                    if trust == Some(1.0) {
                        s.lock_profile(1, &folds, None).unwrap();
                    }
                    s.set_trust(trust).unwrap();
                    (0..3).for_each(|_| s.iterate());
                    found.push((learned(&s), s.exploitability()));
                }
                let read = s.trust_readout().unwrap();
                (
                    found,
                    read.hero_ev_vs_mixture,
                    read.villain_best_response_ev,
                )
            });
            for (other, limit) in solved[1..].iter().zip([0, 12]) {
                let case = format!("{board} {algo:?} {storage:?} limit={limit}");
                assert_eq!(solved[0].0.len(), other.0.len(), "{case}");
                for (i, ((a, x), (b, y))) in solved[0].0.iter().zip(&other.0).enumerate() {
                    assert_eq!(a.len(), b.len(), "{case} stage={i}");
                    if let Some(at) = a.iter().zip(b).position(|(x, y)| x != y) {
                        panic!("{case} stage={i} entry={at}: {} vs {}", a[at], b[at]);
                    }
                    assert_eq!(x, y, "{case} stage={i} exploitability");
                }
                assert_eq!(solved[0].1, other.1, "{case} hero");
                assert_eq!(solved[0].2, other.2, "{case} villain");
            }
        }
    }

    /// What follows a decision on the river is counted right, and nothing on
    /// an earlier street is taken for a river (on this board cards are
    /// missing below a chance node, the last one too).
    #[test]
    fn a_huge_river_is_not_taken_at_once() {
        fn nodes(s: &Solver, at: u32) -> u32 {
            let tree = &s.spot.tree;
            let children = tree.children_of(&tree.nodes[at as usize]);
            1 + children.iter().map(|&child| nodes(s, child)).sum::<u32>()
        }
        let mut s = solver("As7s2sAh", 0.0, 0.0);
        let mut rivers = 0;
        for (at, node) in s.spot.clone().tree.nodes.iter().enumerate() {
            let at = at as u32;
            if node.kind != KIND_ACTION {
                continue;
            }
            if node.street != RIVER {
                assert!(!s.river_at_once(at));
                continue;
            }
            s.river_most = nodes(&s, at);
            assert!(s.river_at_once(at));
            s.river_most -= 1;
            assert!(!s.river_at_once(at));
            rivers += 1;
        }
        assert!(rivers > 1000, "{rivers}");
    }
}
