//! A river with three players, counted by hand. Every triple of hands is
//! played through the solved strategies and the pots are settled here, from
//! what each player put in. The EV of every hand at every decision and what
//! the best replies would win have to be what the solver says.
//!
//! With side pots and rake, in chips and with a side game: whoever wins the
//! main pot alone wins the side game, and the third player pays for that too.

use std::sync::Arc;

use solver::{
    evaluator::evaluate7,
    multiway::{
        game::{MwSpot, MwSpotConfig},
        query::{node_view, MwNodeView},
        solver::MwSolver,
        tree::MwTreeConfig,
    },
    side_game::Gains,
    store::Storage,
    tree::parse_sizes,
    PathStep,
};

const POT: f64 = 12.0;
const STACKS: [f64; 3] = [14.0, 60.0, 31.0];
const RAKE: (f64, f64) = (0.05, 2.0);

/// What each player ends with, over the start of the hand, when the betting
/// is over: `put` in all, `live` still in, the higher `rank` wins.
fn settle(put: [f64; 3], live: [bool; 3], rank: [u32; 3], gains: Option<&Gains>) -> [f64; 3] {
    // what nobody else put in comes back
    let mut put = put;
    let top = (0..3).max_by(|&a, &b| put[a].total_cmp(&put[b])).unwrap();
    put[top] = (0..3).filter(|&p| p != top).fold(0.0, |m, p| put[p].max(m));
    let all: f64 = put.iter().sum();
    let left = 1.0 - (RAKE.0 * all).min(RAKE.1) / all;
    // a pot for each amount a player who is still in has put in
    let mut levels: Vec<f64> = (0..3).filter(|&p| live[p]).map(|p| put[p]).collect();
    levels.sort_by(f64::total_cmp);
    levels.dedup();
    let mut end = put.map(|x| -x);
    let mut below = 0.0;
    for (k, level) in levels.into_iter().enumerate() {
        let pot: f64 = put.iter().map(|x| x.min(level) - x.min(below)).sum();
        let plays = |p: &usize| live[*p] && put[*p] >= level;
        let best = (0..3).filter(plays).map(|p| rank[p]).max().unwrap();
        let won: Vec<usize> = (0..3).filter(|p| plays(p) && rank[*p] == best).collect();
        for &p in &won {
            end[p] += pot * left / won.len() as f64;
        }
        if let (0, [winner], Some(gains)) = (k, &won[..], gains) {
            for (end, gain) in end.iter_mut().zip(&gains[*winner]) {
                *end += gain;
            }
        }
        below = level;
    }
    end
}

enum Step {
    End([f64; 3], [bool; 3]),
    Decision(Box<Decision>),
}

struct Decision {
    /// Its place in `Table::sums`.
    id: usize,
    player: usize,
    view: MwNodeView,
    put: [f64; 3],
    live: [bool; 3],
    next: Vec<Step>,
}

/// Sums over the triples that get to a decision, each as often as the two
/// other players hold theirs.
#[derive(Default)]
struct Sums {
    /// By player and hand: how often, and what comes of it.
    held: [Vec<[f64; 2]>; 3],
    /// What comes of each action, by hand of the player to act.
    acts: Vec<Vec<f64>>,
}

struct Hand {
    cards: [u8; 2],
    weight: f64,
    rank: u32,
}

struct Table<'a> {
    hands: [Vec<Hand>; 3],
    gains: Option<&'a Gains>,
    sums: Vec<Sums>,
}

impl Table<'_> {
    fn build(
        &mut self,
        s: &MwSolver,
        path: &mut Vec<PathStep>,
        put: [f64; 3],
        live: [bool; 3],
    ) -> Step {
        let view = node_view(s, path).unwrap();
        assert!(
            (0..3).all(|p| (view.put[p] - put[p]).abs() < 1e-4),
            "{put:?}"
        );
        assert_eq!(view.live, live);
        let player = view.player.unwrap() as usize;
        let id = self.sums.len();
        self.sums.push(Sums {
            held: self.hands.each_ref().map(|h| vec![[0.0; 2]; h.len()]),
            acts: vec![vec![0.0; self.hands[player].len()]; view.actions.len()],
        });
        let next = (0..view.actions.len())
            .map(|index| {
                let (mut put, mut live) = (put, live);
                let act = &view.actions[index];
                let most = put.iter().fold(0.0f64, |m, &x| m.max(x));
                match act.kind.as_str() {
                    "fold" => live[player] = false,
                    "check" => {}
                    "call" => put[player] = most.min(POT / 3.0 + STACKS[player]),
                    "bet" | "raise" => put[player] = POT / 3.0 + act.amount,
                    other => panic!("{other}"),
                }
                if view.next[index].starts_with("terminal") {
                    return Step::End(put, live);
                }
                path.push(PathStep::Action { index });
                let below = self.build(s, path, put, live);
                path.pop();
                below
            })
            .collect();
        Step::Decision(Box::new(Decision {
            id,
            player,
            view,
            put,
            live,
            next,
        }))
    }

    fn often(&self, d: &Decision, hand: usize, a: usize) -> f64 {
        d.view.players[d.player].hands[hand]
            .strategy
            .as_ref()
            .unwrap()[a] as f64
    }

    /// One triple from here to the end: what each of the three makes of it.
    /// `reach`: how often each of them holds their hand here.
    fn play(&mut self, step: &Step, at: [usize; 3], reach: [f64; 3]) -> [f64; 3] {
        let d = match step {
            Step::End(put, live) => {
                let rank = [0, 1, 2].map(|p| self.hands[p][at[p]].rank);
                return settle(*put, *live, rank, self.gains);
            }
            Step::Decision(d) => d,
        };
        let others = |p: usize| reach[(p + 1) % 3] * reach[(p + 2) % 3];
        let (p, mut made) = (d.player, [0.0; 3]);
        for (a, next) in d.next.iter().enumerate() {
            let often = self.often(d, at[p], a);
            let mut reach = reach;
            reach[p] *= often;
            let after = self.play(next, at, reach);
            self.sums[d.id].acts[a][at[p]] += others(p) * after[p];
            (0..3).for_each(|q| made[q] += often * after[q]);
        }
        for q in 0..3 {
            let held = &mut self.sums[d.id].held[q][at[q]];
            held[0] += others(q);
            held[1] += others(q) * made[q];
        }
        made
    }

    /// What `p` makes with hand `i` by the best play from here on, against
    /// the hands the two others hold this often, times how often that is.
    fn best(&self, step: &Step, p: usize, i: usize, theirs: &[Vec<f64>; 3]) -> f64 {
        let (q, r) = ((p + 1) % 3, (p + 2) % 3);
        let d = match step {
            Step::End(put, live) => {
                let mut sum = 0.0;
                for (j, x) in theirs[q].iter().enumerate() {
                    for (k, y) in theirs[r].iter().enumerate() {
                        let mut at = [i; 3];
                        (at[q], at[r]) = (j, k);
                        if x * y > 0.0 && self.fits(at) {
                            let rank = [0, 1, 2].map(|p| self.hands[p][at[p]].rank);
                            sum += x * y * settle(*put, *live, rank, self.gains)[p];
                        }
                    }
                }
                return sum;
            }
            Step::Decision(d) => d,
        };
        if d.player == p {
            let all = d.next.iter().map(|n| self.best(n, p, i, theirs));
            return all.fold(f64::NEG_INFINITY, f64::max);
        }
        let one = |(a, next): (usize, &Step)| {
            let mut theirs = theirs.clone();
            for (j, x) in theirs[d.player].iter_mut().enumerate() {
                *x *= self.often(d, j, a);
            }
            self.best(next, p, i, &theirs)
        };
        d.next.iter().enumerate().map(one).sum()
    }

    /// No card twice.
    fn fits(&self, at: [usize; 3]) -> bool {
        let cards = |p: usize| self.hands[p][at[p]].cards;
        let mask = |p: usize| cards(p).iter().fold(0u64, |m, &c| m | 1 << c);
        mask(0) & mask(1) == 0 && (mask(0) | mask(1)) & mask(2) == 0
    }

    /// The numbers of a decision and of those after it; how many there were.
    fn compare(&self, step: &Step, name: &str) -> usize {
        let Step::Decision(d) = step else { return 0 };
        let sums = &self.sums[d.id];
        let mut seen = 0;
        let mut close = |got: Option<f32>, want: f64, what: &str| {
            let got = got.unwrap_or_else(|| panic!("{name}: no {what}")) as f64;
            let label = d
                .view
                .history
                .iter()
                .filter_map(|h| h.chosen)
                .collect::<Vec<_>>();
            assert!(
                (got - want).abs() < 2e-3,
                "{name} {label:?} {what}: {got} is not {want}"
            );
            seen += 1;
        };
        for p in (0..3).filter(|&p| d.live[p]) {
            // giving up leaves the pot and the side game to one of the others
            // who are in, each as often as the other
            let others: Vec<usize> = (0..3).filter(|&o| o != p && d.live[o]).collect();
            let side = |o: &usize| self.gains.map_or(0.0, |g| g[*o][p]);
            let given_up = others.iter().map(side).sum::<f64>() / others.len() as f64 - d.put[p];
            let fold = d.view.actions.iter().position(|a| a.kind == "fold");
            for (i, hand) in d.view.players[p].hands.iter().enumerate() {
                let [often, made] = sums.held[p][i];
                if often < 1e-3 {
                    continue;
                }
                // (who can fold is told what that really makes: the others play on)
                let zero = match fold.filter(|_| p == d.player) {
                    Some(fold) => sums.acts[fold][i] / often,
                    None => given_up,
                };
                close(
                    hand.ev,
                    made / often - zero,
                    &format!("EV of {} for {p}", hand.combo),
                );
                if p != d.player {
                    continue;
                }
                for (a, acts) in sums.acts.iter().enumerate() {
                    let what = format!("{} {} for {p}", hand.combo, d.view.actions[a].label);
                    close(hand.evs.as_ref().unwrap()[a], acts[i] / often - zero, &what);
                }
            }
        }
        seen + d.next.iter().map(|n| self.compare(n, name)).sum::<usize>()
    }
}

#[test]
fn every_triple_played_out_by_hand() {
    let gains = vec![
        vec![6.0, -4.0, -2.0],
        vec![-1.0, 2.5, 0.0],
        vec![-5.0, -7.0, 10.0],
    ];
    for (name, gains) in [("chips", None), ("a side game", Some(gains))] {
        let mut tree = MwTreeConfig::uniform(
            POT,
            STACKS[0],
            &parse_sizes("50").unwrap(),
            &parse_sizes("a").unwrap(),
        );
        tree.stacks = STACKS;
        (tree.rake_pct, tree.rake_cap) = RAKE;
        tree.side_gains = gains.clone();
        let spot = MwSpot::new(MwSpotConfig {
            board: "Ks9d4c7h2s".into(),
            // (kings and queens are in two ranges, nines and sevens in two:
            // hands that tie, and cards that are in each other's way)
            ranges: [
                "AhAd,KhQh,JTs,9h9c:0.5",
                "AKs,KQo:0.3,99,65s",
                "KdQd,QQ,77,A5s:0.6",
            ]
            .map(String::from),
            tree,
            seats: None,
        });
        let mut s = MwSolver::new(Arc::new(spot.unwrap()), Storage::F32);
        (0..25).for_each(|_| s.iterate());

        let root = node_view(&s, &[]).unwrap();
        let board = s.spot.board.clone();
        let hands = root.players.each_ref().map(|p| {
            let hand = |h: &solver::query::HandView| Hand {
                cards: [h.c1, h.c2],
                weight: h.weight as f64,
                rank: evaluate7(&[&board[..], &[h.c1, h.c2]].concat()),
            };
            p.hands.iter().map(hand).collect::<Vec<_>>()
        });
        let weights = hands
            .each_ref()
            .map(|h| h.iter().map(|h| h.weight).collect::<Vec<_>>());
        let mut table = Table {
            hands,
            gains: gains.as_ref(),
            sums: vec![],
        };
        let tree = table.build(&s, &mut vec![], [POT / 3.0; 3], [true; 3]);
        let (mut all, mut made) = (0.0, [0.0; 3]);
        for i in 0..weights[0].len() {
            for j in 0..weights[1].len() {
                for k in 0..weights[2].len() {
                    if !table.fits([i, j, k]) {
                        continue;
                    }
                    let reach = [weights[0][i], weights[1][j], weights[2][k]];
                    let after = table.play(&tree, [i, j, k], reach);
                    let often: f64 = reach.iter().product();
                    all += often;
                    (0..3).for_each(|p| made[p] += often * after[p]);
                }
            }
        }
        let seen = table.compare(&tree, name);
        assert!(seen > 2_000, "{name}: {seen}");

        // the accuracy: what each would win by the best play against the others
        let (evs, gaps) = s.exploitability();
        for p in 0..3 {
            let hands = weights[p].iter().enumerate();
            let best = hands
                .map(|(i, w)| w * table.best(&tree, p, i, &weights))
                .sum::<f64>();
            let want = (made[p] / all, (best - made[p]) / all);
            assert!(
                (evs[p] - want.0).abs() < 2e-3,
                "{name}: {evs:?}, {want:?} of {p}"
            );
            assert!(
                (gaps[p] - want.1).abs() < 2e-3,
                "{name}: {gaps:?}, {want:?} of {p}"
            );
        }
        println!(
            "{name}: {} decisions, {seen} numbers, EVs {evs:.3?}, gaps {gaps:.3?}",
            table.sums.len()
        );
    }
}
