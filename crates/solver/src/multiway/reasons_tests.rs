//! The three-player split of a bet (`reasons.rs`), held against a plain sum
//! over every pair of hands the two others can hold.

use std::sync::Arc;

use super::{
    query::{exploit_view, walk},
    reasons::{MwHandGroup, MwReasonsPlan, MwReasonsView},
    solver::Dealt,
    tree::{others, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, NP},
    MwSolver, MwSpot, MwSpotConfig, MwTreeConfig,
};
use crate::{
    cards::card_from_str,
    evaluator::evaluate7,
    query::{LockMode, PathStep},
    store::Storage,
    tree::{parse_sizes, Action, SENTINEL},
};

const POT: f64 = 30.0;

fn act(index: usize) -> PathStep {
    PathStep::Action { index }
}

fn card(card: &str) -> PathStep {
    PathStep::Card { card: card.into() }
}

fn spot(board: &str, ranges: [&str; 3], stacks: [f64; 3], sizes: [&str; 2]) -> MwSpotConfig {
    let [bets, raises] = sizes.map(|s| parse_sizes(s).unwrap());
    let mut tree = MwTreeConfig::uniform(POT, 60.0, &bets, &raises);
    tree.stacks = stacks;
    MwSpotConfig {
        board: board.into(),
        ranges: ranges.map(String::from),
        tree,
        seats: None,
    }
}

fn solved(spot: MwSpotConfig, rounds: u32) -> MwSolver {
    let mut s = MwSolver::new(Arc::new(MwSpot::new(spot).unwrap()), Storage::F32);
    (0..rounds).for_each(|_| s.iterate());
    s.ensure_symmetric();
    s
}

const RIVER: [&str; 3] = [
    "AA,K9s,QJs,JTs,87s",
    "QQ,99,AKs,KJs,T8s",
    "TT,77,KQs,A9s,65s",
];
const SMALL: [&str; 3] = ["AA,KQs,QJs", "QQ,99,JTs", "KK,77,A9s"];

/// The hands' labels a test sends: their place in the range, by threes.
fn labels(s: &MwSolver) -> [Vec<u16>; NP] {
    let of = |p: usize| (0..s.spot.hands[p].len()).map(|i| i as u16 / 3).collect();
    std::array::from_fn(of)
}

/// The split in steps of `turn` cards.
fn split(s: &MwSolver, plan: &MwReasonsPlan, turn: usize) -> MwReasonsView {
    let mut acc = s.reasons_acc(plan, &labels(s)).unwrap();
    for from in (0..plan.len()).step_by(turn) {
        s.reasons_step(plan, from..(from + turn).min(plan.len()), &mut acc);
    }
    s.reasons_finish(plan, acc)
}

/// What hand `i` of `p` makes against one holding of the others, played out
/// from `idx`: the other seats by their strategies, `p` by `play`, the cards
/// one by one. `at`: the hands of the three.
struct OneDeal<'a> {
    s: &'a MwSolver,
    p: usize,
    at: [usize; NP],
    play: &'a dyn Fn(u32, usize) -> Vec<f32>,
}

impl OneDeal<'_> {
    fn worth(&self, idx: u32, dealt: Dealt) -> f64 {
        let spot = &*self.s.spot;
        let node = &spot.tree.nodes[idx as usize];
        match node.kind {
            KIND_ACTION => {
                let k = node.player as usize;
                let nh = spot.hands[k].len();
                let sigma = self.s.average_strategy(idx);
                let how: Vec<f32> = if k == self.p {
                    (self.play)(idx, self.at[k])
                } else {
                    let of = |a: usize| sigma[a * nh + self.at[k]];
                    (0..node.num_children as usize).map(of).collect()
                };
                let taken = how.iter().enumerate().filter(|x| *x.1 > 0.0);
                taken
                    .map(|(a, &f)| f as f64 * self.worth(spot.tree.child(node, a), dealt))
                    .sum()
            }
            KIND_CHANCE => {
                let held = (0..NP).fold(0, |m, k| m | spot.hands[k][self.at[k]].mask);
                let (mut sum, mut n) = (0.0, 0.0);
                for c in (0..52u8).filter(|&c| held & (1 << c) == 0 && !dealt.contains(c)) {
                    let child = spot.tree.children[node.children_start as usize + c as usize];
                    if child != SENTINEL {
                        sum += self.worth(child, dealt.push(c));
                        n += 1.0;
                    }
                }
                sum / n
            }
            kind => {
                let pay = spot.payoff_table(node, self.p);
                if kind == KIND_TERM_FOLD {
                    return pay[0][0];
                }
                let board = [&spot.board[..], dealt.as_slice()].concat();
                let than = |o: usize| self.stronger(o, &board);
                let (q, r) = others(self.p);
                match &spot.icm {
                    // (who wins between the two others counts as well)
                    Some(icm) => {
                        let ranks = std::array::from_fn(|o| self.rank(o, &board) as i32);
                        icm.values(node, ranks, &mut Default::default())[self.p]
                    }
                    None => pay[than(q)][than(r)],
                }
            }
        }
    }

    fn rank(&self, o: usize, board: &[u8]) -> u32 {
        let h = &self.s.spot.hands[o][self.at[o]];
        evaluate7(&[board, &[h.c1, h.c2]].concat())
    }

    /// Player `o`'s hand against `p`'s: 0 weaker, 1 tied, 2 stronger.
    fn stronger(&self, o: usize, board: &[u8]) -> usize {
        (self.rank(o, board).cmp(&self.rank(self.p, board)) as i8 + 1) as usize
    }
}

/// The best reply `p` plays from `idx` on against these reaches, node by node:
/// for every hand the action with the most `node_values`, or the lock.
fn best_play(
    s: &MwSolver,
    idx: u32,
    p: usize,
    reach: &[Vec<f32>; NP],
    dealt: Dealt,
    out: &mut std::collections::HashMap<u32, Vec<f32>>,
) {
    let spot = &*s.spot;
    let node = &spot.tree.nodes[idx as usize];
    let rr = [&reach[0][..], &reach[1][..], &reach[2][..]];
    match node.kind {
        KIND_ACTION => {
            let (na, k) = (node.num_children as usize, node.player as usize);
            let nh = spot.hands[k].len();
            let sigma = s.average_strategy(idx);
            if k == p {
                let values: Vec<Vec<f32>> = (0..na)
                    .map(|a| s.node_values(spot.tree.child(node, a), p, rr, dealt, true))
                    .collect();
                let mut play = vec![0f32; na * nh];
                for i in 0..nh {
                    let most =
                        (0..na).fold(0, |b, a| if values[a][i] > values[b][i] { a } else { b });
                    play[most * nh + i] = 1.0;
                }
                if s.locks.contains_key(&idx) {
                    play = sigma.clone();
                }
                out.insert(idx, play);
            }
            for a in 0..na {
                let mut r = reach.clone();
                if k != p {
                    r[k].iter_mut()
                        .zip(&sigma[a * nh..])
                        .for_each(|(x, s)| *x *= s);
                }
                best_play(s, spot.tree.child(node, a), p, &r, dealt, out);
            }
        }
        KIND_CHANCE => {
            for c in (0..52u8).filter(|&c| !dealt.contains(c)) {
                let child = spot.tree.children[node.children_start as usize + c as usize];
                if child == SENTINEL {
                    continue;
                }
                let mut r = reach.clone();
                for (r, hands) in r.iter_mut().zip(&spot.hands) {
                    let gone = |h: &crate::game::HandInfo| h.mask & (1 << c) != 0;
                    r.iter_mut()
                        .zip(hands)
                        .filter(|x| gone(x.1))
                        .for_each(|x| *x.0 = 0.0);
                }
                best_play(s, child, p, &r, dealt.push(c), out);
            }
        }
        _ => {}
    }
}

/// One way the replies to the bet can go for a holding: how often, who is
/// left, whether somebody raised, and where it ends.
fn ways(s: &MwSolver, idx: u32, p: usize, at: [usize; NP]) -> Vec<(f64, u8, bool, u32)> {
    let tree = &s.spot.tree;
    let node = &tree.nodes[idx as usize];
    if node.kind != KIND_ACTION || node.player as usize == p {
        return vec![(1.0, node.live, false, idx)];
    }
    let k = node.player as usize;
    let (nh, sigma) = (s.spot.hands[k].len(), s.average_strategy(idx));
    let mut out = Vec::new();
    for (a, act) in tree.node_actions(node).iter().enumerate() {
        let f = sigma[a * nh + at[k]] as f64;
        for (g, live, raised, end) in ways(s, tree.child(node, a), p, at) {
            out.push((f * g, live, raised || act.is_aggressive(), end));
        }
    }
    out
}

/// Every number of the split for hand `i`, by the plain sum. Returns how many
/// holdings went into it.
fn check_hand(s: &MwSolver, plan: &MwReasonsPlan, view: &MwReasonsView, at: &Checked, i: usize) {
    let spot = &*s.spot;
    let p = plan.player;
    let node = &spot.tree.nodes[at.idx as usize];
    let (q, r) = others(p);
    let play = |idx: u32, i: usize| {
        let nh = spot.hands[p].len();
        let rows = at.play[&idx].chunks_exact(nh);
        rows.map(|row| row[i]).collect()
    };
    let n = view.groups.len();
    // what giving up makes: with prizes or a side game what a fold does against
    // the same holding, where there is one
    let fold = spot.icm.is_some() && matches!(spot.tree.node_actions(node)[0], Action::Fold);
    let given_up = match &spot.icm {
        Some(icm) => icm.given_up(node, node.live, p),
        None => -(node.put[p] as f64),
    };
    // often, raised, bet, base, ahead, ties, folds better, giving up
    let mut sums = vec![[0f64; 8]; n];
    let mut kinds = vec![std::collections::HashMap::<(u8, u16), f64>::new(); n];
    let mut all = 0f64;
    let h = &spot.hands[p][i];
    let board = [&spot.board[..], at.dealt.as_slice()].concat();
    for (jq, hq) in spot.hands[q].iter().enumerate() {
        for (jr, hr) in spot.hands[r].iter().enumerate() {
            let w = at.reach[q][jq] as f64 * at.reach[r][jr] as f64;
            if w == 0.0 || h.mask & hq.mask != 0 || (h.mask | hq.mask) & hr.mask != 0 {
                continue;
            }
            let mut hands = [0; NP];
            (hands[p], hands[q], hands[r]) = (i, jq, jr);
            let deal = OneDeal {
                s,
                p,
                at: hands,
                play: &play,
            };
            all += w;
            let base = deal.worth(spot.tree.child(node, plan.base), at.dealt);
            let given_up = match fold {
                true => deal.worth(spot.tree.child(node, 0), at.dealt),
                false => given_up,
            };
            for (f, live, raised, end) in ways(s, spot.tree.child(node, plan.target), p, hands) {
                if f == 0.0 {
                    continue;
                }
                let g = view
                    .groups
                    .iter()
                    .position(|g| g.stays.iter().fold(1 << p, |m, &o| m | 1 << o) == live)
                    .unwrap();
                let group = &view.groups[g];
                let of = |list: &[u8]| {
                    let them = list.iter().map(|&o| deal.stronger(o as usize, &board));
                    them.max().unwrap_or(0)
                };
                let best = match group.stays.is_empty() {
                    true => of(&group.folds),
                    false => of(&group.stays),
                };
                let x = w * f;
                let row = [
                    1.0,
                    raised as u8 as f64,
                    deal.worth(end, at.dealt),
                    base,
                    (best == 0) as u8 as f64,
                    (best == 1) as u8 as f64,
                    (of(&group.folds) == 2) as u8 as f64,
                    given_up,
                ];
                sums[g].iter_mut().zip(row).for_each(|(s, v)| *s += x * v);
                for (o, j) in [(q, jq), (r, jr)] {
                    if node.live & (1 << o) != 0 {
                        *kinds[g].entry((o as u8, j as u16 / 3)).or_default() += x;
                    }
                }
            }
        }
    }
    let hand = &view.hands[i];
    let name = &hand.combo;
    if all == 0.0 {
        assert!(hand.gain.is_none() && hand.groups.is_empty());
        return;
    }
    let near = |got: f32, want: f64, tol: f64, what: &str| {
        assert!(
            (got as f64 - want).abs() < tol,
            "{name} {what}: {got} vs {want}"
        );
    };
    let mut gain = 0.0;
    for (g, sum) in sums.iter().enumerate() {
        let got = &hand.groups[g];
        let [often, raised, bet, base, ahead, ties, better, given_up] = *sum;
        near(got.often, often / all, 1e-5, "often");
        near(got.gain, (bet - base) / all, 2e-3, "gain");
        gain += (bet - base) / all;
        if often < 1e-3 * all {
            continue;
        }
        near(got.raised, raised / often, 1e-4, "raised");
        near(got.ev.unwrap(), (bet - given_up) / often, 2e-2, "ev");
        let base = (base - given_up) / often;
        near(got.base_ev.unwrap(), base, 2e-2, "base ev");
        near(got.ahead, ahead / often, 1e-4, "ahead");
        near(got.ties, ties / often, 1e-4, "ties");
        near(got.folds_better, better / often, 1e-4, "folds better");
        for (kind, x) in &kinds[g] {
            let found = got.kinds.iter().find(|k| (k.0, k.1) == *kind);
            match found {
                Some(k) => near(k.2, x / often, 1e-4, "kind"),
                None => assert!(x / often < 0.0101, "{name} {kind:?} left out"),
            }
        }
    }
    near(hand.gain.unwrap(), gain, 2e-3, "the whole");
}

/// Asked about alone, a hand gets the numbers it has in the whole range's split.
fn one_hand_alone(s: &MwSolver, path: &[PathStep], view: &MwReasonsView, i: usize) {
    let plan = s.reasons_plan(path, Some(view.base), Some(view.target));
    let alone = split(s, &plan.unwrap().for_hand(i), 7);
    let [got] = &alone.hands[..] else {
        panic!("{} hands", alone.hands.len());
    };
    let want = &view.hands[i];
    let name = &want.combo;
    assert_eq!(
        (&got.combo, got.reach, got.freq, got.base_freq),
        (name, want.reach, want.freq, want.base_freq)
    );
    let near = |a: Option<f32>, b: Option<f32>, tol: f32| {
        let far = (a.unwrap_or(0.0) - b.unwrap_or(0.0)).abs();
        assert!(
            a.is_some() == b.is_some() && far < tol,
            "{name}: {a:?} vs {b:?}"
        );
    };
    near(got.gain, want.gain, 1e-3);
    assert_eq!(got.groups.len(), want.groups.len());
    for (a, b) in got.groups.iter().zip(&want.groups) {
        near(Some(a.gain), Some(b.gain), 1e-3);
        near(a.ev, b.ev, 1e-2);
        near(a.base_ev, b.base_ev, 1e-2);
        assert_eq!((a.often, a.raised, a.ahead), (b.often, b.raised, b.ahead));
        assert_eq!(a.kinds, b.kinds);
    }
}

/// The decision on the branch the solver visits, and the best play below it.
struct Checked {
    idx: u32,
    reach: [Vec<f32>; NP],
    dealt: Dealt,
    play: std::collections::HashMap<u32, Vec<f32>>,
}

/// Holds the split of `path` against the plain sums for some of the hands,
/// and against the values the best reply has at the decision.
fn check(
    s: &MwSolver,
    path: &[PathStep],
    base: usize,
    target: usize,
    hands: usize,
) -> MwReasonsView {
    let plan = s.reasons_plan(path, Some(base), Some(target)).unwrap();
    let view = split(s, &plan, 7);
    assert_eq!((view.base, view.target), (base, target));
    let (idx, reach, dealt) = walk(s, path).unwrap();
    let node = &s.spot.tree.nodes[idx as usize];
    let p = node.player as usize;
    let mut play = Default::default();
    for a in [base, target] {
        let child = s.spot.tree.child(node, a);
        best_play(s, child, p, &reach, dealt, &mut play);
    }
    let at = Checked {
        idx,
        reach,
        dealt,
        play,
    };
    let nh = s.spot.hands[p].len();
    for i in (0..nh).step_by(nh.div_ceil(hands)) {
        check_hand(s, &plan, &view, &at, i);
        one_hand_alone(s, path, &view, i);
    }
    // the groups add up to the gap the best reply sees, for every hand
    let best = exploit_view(s, path, p).unwrap();
    for (h, b) in view.hands.iter().zip(&best.hands) {
        let Some(gain) = h.gain else {
            assert!(b.valid <= 0.0, "{}", h.combo);
            continue;
        };
        let evs = b.evs.as_ref().unwrap();
        let gap = evs[target].unwrap() - evs[base].unwrap();
        assert!((gap - gain).abs() < 2e-3, "{}: {gap} vs {gain}", h.combo);
        let sum = |f: fn(&MwHandGroup) -> f32| h.groups.iter().map(f).sum::<f32>();
        assert!((sum(|g| g.often) - 1.0).abs() < 1e-5, "{}", h.combo);
        assert!((sum(|g| g.gain) - gain).abs() < 1e-3, "{}", h.combo);
        // and what the two make in them to the EVs shown there
        let bet = sum(|g| g.often * g.ev.unwrap_or(0.0));
        assert!((bet - evs[target].unwrap()).abs() < 2e-2, "{}", h.combo);
        let quiet = sum(|g| g.often * g.base_ev.unwrap_or(0.0));
        assert!((quiet - evs[base].unwrap()).abs() < 2e-2, "{}", h.combo);
    }
    view
}

/// The groups as the players who fold and the ones who stay.
fn groups(view: &MwReasonsView) -> Vec<(Vec<u8>, Vec<u8>)> {
    let of = |g: &super::reasons::MwReasonsGroup| (g.folds.clone(), g.stays.clone());
    view.groups.iter().map(of).collect()
}

fn three() -> Vec<(Vec<u8>, Vec<u8>)> {
    vec![
        (vec![1, 2], vec![]),
        (vec![1], vec![2]),
        (vec![2], vec![1]),
        (vec![], vec![1, 2]),
    ]
}

#[test]
fn a_river_split_is_the_plain_sum_over_every_holding() {
    let s = solved(spot("Ks9d4c7h2s", RIVER, [60.0; 3], ["50 100", "a"]), 60);
    // the first player bets, small and big; the others raise all-in too
    for target in [1, 2] {
        let view = check(&s, &[], 0, target, 12);
        assert_eq!(groups(&view), three());
    }
    // the big bet against the small one
    check(&s, &[], 1, 2, 8);
    // the second player, behind a check; and a raise over a call, with the
    // last player still to act behind it
    let view = check(&s, &[act(0)], 0, 1, 8);
    assert_eq!(view.player, 1);
    let view = check(&s, &[act(1)], 1, 2, 8);
    assert_eq!(view.actions[1].split(' ').next(), Some("Call"));
    assert!(
        view.groups[0].folds == [0, 2],
        "the bettor may fold as well"
    );
    // either against a fold: behind the call the last player still acts, and
    // where he raises the bettor can fold to it
    check(&s, &[act(1)], 0, 2, 6);
    let view = check(&s, &[act(1)], 0, 1, 12);
    assert_eq!(
        groups(&view),
        [(vec![2], vec![0]), (vec![], vec![0, 2]), (vec![0], vec![2])]
    );
    // nobody acts behind the last player's call: it goes one way
    let view = check(&s, &[act(1), act(1)], 0, 1, 12);
    assert_eq!(groups(&view), [(vec![], vec![0, 1])]);
}

#[test]
fn a_player_who_folded_before_only_takes_up_cards() {
    let s = solved(spot("Ks9d4c7h2s", RIVER, [60.0; 3], ["50", "a"]), 60);
    // the first bets, the second folds, the third raises
    let view = check(&s, &[act(1), act(0)], 1, 2, 12);
    assert_eq!(view.player, 2);
    assert_eq!(groups(&view), [(vec![0], vec![]), (vec![], vec![0])]);
    let kinds = view.hands.iter().flat_map(|h| &h.groups);
    assert!(kinds.flat_map(|g| &g.kinds).all(|k| k.0 == 0));
}

#[test]
fn unequal_stacks_with_a_side_pot() {
    // the last player is all-in with a call, the others play on behind it
    let s = solved(
        spot("Ks9d4c7h2s", RIVER, [90.0, 60.0, 12.0], ["60", "a"]),
        60,
    );
    check(&s, &[], 0, 1, 12);
    // the short stack goes all-in itself: whoever calls it can be asked again
    // when the other raises
    let path = [act(0), act(0)];
    let view = check(&s, &path, 0, 1, 12);
    assert_eq!(view.player, 2);
    assert_eq!(view.groups.len(), 4);
    assert!(view
        .hands
        .iter()
        .flat_map(|h| &h.groups)
        .any(|g| g.raised > 0.0));
}

#[test]
fn rake_and_prize_money_are_in_it() {
    let mut raked = spot("Ks9d4c7h2s", RIVER, [90.0, 60.0, 12.0], ["60", "a"]);
    (raked.tree.rake_pct, raked.tree.rake_cap) = (0.05, 4.0);
    check(&solved(raked, 60), &[], 0, 1, 6);
    // with prizes a player who folded still cares who wins
    let paid = |board, ranges, stacks, sizes| {
        let mut spot = spot(board, ranges, stacks, sizes);
        spot.tree.icm = Some(crate::icm::postflop::PostflopIcm {
            before_hand: None,
            payouts: vec![50.0, 30.0, 20.0],
            behind: None,
            others: vec![],
            field_groups: vec![],
            bounties: None,
        });
        spot
    };
    let river = paid("Ks9d4c7h2s", RIVER, [25.0, 60.0, 40.0], ["60", ""]);
    let s = solved(river, 60);
    check(&s, &[], 0, 1, 4);
    check(&s, &[act(0)], 0, 1, 4);
    // (and what a fold is worth then goes by it too)
    check(&s, &[act(1)], 0, 1, 4);
    // a raise against a call: both count from the fold beside them
    let river = paid("Ks9d4c7h2s", RIVER, [25.0, 60.0, 40.0], ["60", "a"]);
    check(&solved(river, 60), &[act(1)], 1, 2, 4);
    let turn = paid("Ks9d4c7h", SMALL, [25.0, 40.0, 40.0], ["60", "a"]);
    check(&solved(turn, 40), &[act(1)], 1, 2, 3);
}

#[test]
fn a_side_game_is_in_it() {
    let game = |board, ranges, stacks| {
        let mut spot = spot(board, ranges, stacks, ["60", "a"]);
        spot.tree.side_gains = Some(vec![
            vec![6.0, -3.0, -3.0],
            vec![-7.0, 10.0, -3.0],
            vec![-3.0, -3.0, 6.0],
        ]);
        spot
    };
    let s = solved(game("Ks9d4c7h2s", RIVER, [25.0, 60.0, 40.0]), 60);
    check(&s, &[], 0, 1, 4);
    // whoever folds still pays the winner
    check(&s, &[act(1)], 1, 2, 4);
    check(&s, &[act(1)], 0, 1, 4);
    let s = solved(game("Ks9d4c7h", SMALL, [25.0, 40.0, 40.0]), 40);
    check(&s, &[act(1)], 1, 2, 3);
    check(&s, &[act(1)], 0, 2, 3);
}

#[test]
fn a_turn_split_is_the_plain_sum_over_holdings_and_rivers() {
    let mut s = solved(spot("Ks9d4c7h", SMALL, [25.0, 40.0, 40.0], ["60", "a"]), 40);
    check(&s, &[], 0, 1, 4);
    // facing a bet: a raise all-in against a call
    check(&s, &[act(1)], 1, 2, 3);
    // a locked decision of the bettor's behind the check plays its lock
    let behind = [act(0), act(1), act(0)];
    let mode = LockMode::Range {
        freqs: vec![0.3, 0.5, 0.2],
    };
    s.lock_node(&behind, mode, String::new()).unwrap();
    s.ensure_symmetric();
    check(&s, &[], 0, 1, 4);
}

#[test]
fn suit_twins_change_nothing() {
    let ranges = ["AA,KQs,QJs,T9s", "QQ-99,AKs,JTs", "KK,77,A9s,65s"];
    // two suits mirror each other on the turn, three on the flop
    for (board, path) in [
        ("Ks9d4cKh", vec![]),
        ("Ks9d4cKh", vec![act(0), act(0), act(0), card("2s"), act(0)]),
        ("Kh9h4h", vec![act(0), act(0), act(0), card("2s")]),
    ] {
        let mut s = solved(spot(board, ranges, [30.0; 3], ["60", ""]), 25);
        assert!(s.spot.suit_perms.len() > 1);
        let [a, b] = [true, false].map(|twins| {
            s.use_isomorphism = twins;
            let plan = s.reasons_plan(&path, None, None).unwrap();
            (plan.len(), split(&s, &plan, 5))
        });
        assert!(a.0 == 0 || a.0 < b.0, "the twins are read, not walked");
        s.use_isomorphism = true;
        for i in (0..a.1.hands.len()).step_by(5) {
            one_hand_alone(&s, &path, &a.1, i);
        }
        for (x, y) in a.1.hands.iter().zip(&b.1.hands) {
            assert_eq!((x.gain.is_some(), &x.combo), (y.gain.is_some(), &y.combo));
            assert!((x.gain.unwrap_or(0.0) - y.gain.unwrap_or(0.0)).abs() < 2e-3);
            for (g, h) in x.groups.iter().zip(&y.groups) {
                assert!((g.often - h.often).abs() < 1e-4, "{}", x.combo);
                assert!((g.gain - h.gain).abs() < 2e-3, "{}", x.combo);
                assert!((g.ahead - h.ahead).abs() < 1e-4, "{}", x.combo);
                assert_eq!(g.kinds.len(), h.kinds.len(), "{}", x.combo);
                for (k, l) in g.kinds.iter().zip(&h.kinds) {
                    assert_eq!((k.0, k.1), (l.0, l.1), "{}", x.combo);
                    assert!((k.2 - l.2).abs() < 1e-3, "{}", x.combo);
                }
            }
        }
    }
}

/// My Hands asks a solve whose twin branches nobody has filled in
/// (`ensure_symmetric`): the split never reads them.
#[test]
fn a_split_does_not_read_the_twins() {
    let ranges = ["AA,KQs,QJs,T9s", "QQ-99,AKs,JTs", "KK,77,A9s,65s"];
    let mut s = MwSolver::new(
        Arc::new(MwSpot::new(spot("Ks9d4cKh", ranges, [30.0; 3], ["60", ""])).unwrap()),
        Storage::F32,
    );
    (0..25).for_each(|_| s.iterate());
    let all = |s: &MwSolver| {
        [vec![], vec![card("2s"), act(0)], vec![card("2h"), act(0)]].map(|then| {
            let checks = [act(0), act(0), act(0)];
            let path = match then.is_empty() {
                true => then,
                false => [&checks[..], &then].concat(),
            };
            let plan = s.reasons_plan(&path, None, None).unwrap();
            serde_json::to_string(&split(s, &plan, 5)).unwrap()
        })
    };
    let before = all(&s);
    s.ensure_symmetric();
    assert_eq!(before, all(&s));
}

#[test]
fn a_flop_split_is_the_plain_sum_over_holdings_and_runouts() {
    // few hands and one bet a hand: every runout can be played out
    let few = ["AhAd,KhQh,8s7s,5h5d", "QdQc,JhTh,AcKc", "KdKc,7h7d,Ad9d"];
    let s = solved(spot("Ks9d4s", few, [15.0; 3], ["60", ""]), 30);
    let view = check(&s, &[], 0, 1, 4);
    assert_eq!(groups(&view), three());
    check(&s, &[act(0)], 0, 1, 3);
    // however the cards are cut into steps
    let ranges = ["AA,KQs,87s", "QQ,JTs,A5s", "KK,77,A9s"];
    let s = solved(spot("Ks9d4s", ranges, [20.0; 3], ["60", ""]), 12);
    let plan = s.reasons_plan(&[], None, None).unwrap();
    let whole = split(&s, &plan, 1000);
    for (a, b) in split(&s, &plan, 3).hands.iter().zip(&whole.hands) {
        assert_eq!(a.gain, b.gain, "{}", a.combo);
    }
    let best = exploit_view(&s, &[], 0).unwrap();
    for (h, b) in whole.hands.iter().zip(&best.hands) {
        let evs = b.evs.as_ref().unwrap();
        let gap = evs[plan.target].unwrap() - evs[plan.base].unwrap();
        let gain = h.gain.unwrap();
        assert!((gap - gain).abs() < 2e-3, "{}: {gap} vs {gain}", h.combo);
    }
}

#[test]
fn what_cannot_be_split_is_refused_in_words() {
    let mut s = solved(spot("Ks9d4c7h2s", RIVER, [60.0; 3], ["50 100", "a"]), 60);
    let why = |s: &MwSolver, path: &[PathStep], base, target| {
        s.reasons_plan(path, base, target).err().unwrap()
    };
    let over = [act(0), act(0), act(0)];
    assert_eq!(why(&s, &over, None, None), "nobody acts here");
    assert_eq!(why(&s, &[], Some(9), None), "no such action");
    assert!(why(&s, &[], Some(2), Some(1)).contains("must be the louder of the two"));
    assert!(why(&s, &[act(1)], Some(1), Some(0)).contains("must be the louder of the two"));
    // an all-in: the others can only call or fold
    let all_in = [act(2), act(2)];
    assert!(why(&s, &all_in, None, None).contains("no bet or raise"));
    // labels that do not fit, before anything is worked out: one too few for
    // a player who is in the hand (the bettor's own are not read)
    let plan = s.reasons_plan(&[], None, None).unwrap();
    let mut names = labels(&s);
    names[0].clear();
    assert!(s.reasons_acc(&plan, &names).is_ok());
    names[2].pop();
    let refused = s.reasons_acc(&plan, &names).err().unwrap();
    assert!(refused.contains("label every hand"), "{refused}");
    // (the second player folded: the labels of that seat are not needed)
    let folded = [act(1), act(0)];
    let plan = s.reasons_plan(&folded, None, None).unwrap();
    let mut names = labels(&s);
    names[1].clear();
    assert!(s.reasons_acc(&plan, &names).is_ok());
    // a step the range hardly ever takes
    assert_eq!(s.rare_step(&[act(0)]).unwrap(), None);
    let mode = LockMode::Range {
        freqs: vec![0.98, 0.01, 0.01],
    };
    s.lock_node(&[], mode, String::new()).unwrap();
    let rare = s.rare_step(&[act(2), act(0)]).unwrap().unwrap();
    assert_eq!((rare.player, rare.street), (0, 2));
    assert!((rare.share - 0.01).abs() < 1e-3 && rare.action.starts_with("Bet"));
    assert_eq!(card_from_str("2s").unwrap(), s.spot.board[4]);
}

#[test]
fn a_lock_counts_on_both_cards_of_a_twin() {
    // (hearts and spades mirror each other)
    let mut s = solved(spot("Ks9d4cKh", SMALL, [30.0; 3], ["60", ""]), 25);
    let river = |c: &str| vec![act(0), act(0), act(0), card(c)];
    let mode = LockMode::Range {
        freqs: vec![0.997, 0.003],
    };
    s.lock_node(&river("2s"), mode, String::new()).unwrap();
    s.iterate();
    s.ensure_symmetric();
    let rare = ["2h", "2s"].map(|c| {
        let bets = [river(c), vec![act(1)]].concat();
        s.rare_step(&bets).unwrap().unwrap()
    });
    assert_eq!((rare[1].player, rare[1].street), (0, 2));
    assert!((rare[1].share - 0.003).abs() < 1e-4, "{}", rare[1].share);
    assert_eq!(rare[0].share, rare[1].share);
    // the next player's bet is told apart as the twins' hands are
    let [a, b] = ["2h", "2s"].map(|c| {
        let path = [river(c), vec![act(0)]].concat();
        let plan = s.reasons_plan(&path, None, None).unwrap();
        split(&s, &plan, 5)
    });
    let twin = |h: &str| h.replace('h', "x").replace('s', "h").replace('x', "s");
    for h in &a.hands {
        let same = |x: &&super::reasons::MwReasonsHand| {
            let (c1, c2) = x.combo.split_at(2);
            [format!("{c1}{c2}"), format!("{c2}{c1}")].contains(&twin(&h.combo))
        };
        let t = b.hands.iter().find(same).unwrap();
        assert_eq!((h.gain, h.freq), (t.gain, t.freq), "{}", h.combo);
    }
}
