//! The Preflop Lab on the processor against its rules written out plainly:
//! one hand class, one opponent and one pot at a time, every sum in the order
//! of the classes. The solver works many of them out side by side, and has to
//! give the same numbers to the last bit.

use std::sync::{Arc, OnceLock};

use solver::{
    files::shipped,
    preflop::{
        equity::{class_prob, EquityTable},
        leaf3::LeafNet3,
        leafnet::{LeafNet, LeafSpot, NEAR_ZERO_TAU},
        multiway::CoupledDeck,
        removal::{conditioned_mass, weights},
        PreflopSolver, RealizationFit,
    },
};

const N: usize = 169;

fn bits(v: &[f32]) -> Vec<u32> {
    v.iter().map(|x| x.to_bits()).collect()
}

fn mass(range: &[f32]) -> f32 {
    // eight running sums, then the last class
    let mut sums = [0f32; 8];
    (0..168).for_each(|h| sums[h % 8] += range[h]);
    sums.iter().chain(&range[168..]).sum()
}

/// How often each action is played: what is above zero in `weights`, as shares of one.
fn shares_of(weights: &[f32]) -> Vec<f32> {
    let kinds = weights.len() / N;
    let share = |at: usize| {
        let of = |a: usize| weights[a * N + at % N].max(0.0);
        let sum = (0..kinds).fold(0f32, |sum, a| sum + of(a));
        match sum > 1e-12 {
            true => of(at / N) / sum,
            false => 1.0 / kinds as f32,
        }
    };
    (0..weights.len()).map(share).collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Pass {
    Learn,
    Average,
    Best,
}

/// A solver of its own over the tree of `s`, for games for chips.
struct Plain {
    s: PreflopSolver,
    /// `[h][j]`: the raw equity, and the shares out of and in position.
    equity: Vec<[f32; 3]>,
    regrets: Vec<f32>,
    sums: Vec<f32>,
    rounds: u32,
    /// Actions of the learner itself that were passed over.
    pruned: usize,
}

impl Plain {
    fn new(s: PreflopSolver) -> Self {
        let fit = RealizationFit::load_default().unwrap();
        let equity = (0..N * N)
            .map(|at| {
                let (h, j) = (at / N, at % N);
                let raw = 0.5 * (s.eq.eq(h, j) + (1.0 - s.eq.eq(j, h)));
                let share = |oop| fit.balanced_share(raw, h, j, oop);
                [raw, share(true), share(false)]
            })
            .collect();
        let (regrets, sums) = s.arena_snapshot();
        Plain {
            s,
            equity,
            regrets,
            sums,
            rounds: 0,
            pruned: 0,
        }
    }

    /// One pot's share for every class of the seat that asks, against normalized ranges.
    fn pot(&self, opponents: &[Vec<f32>]) -> [f64; N] {
        let raw = |h: usize, j: usize| self.equity[h * N + j][0] as f64;
        match opponents {
            [] => [1.0; N],
            [one] => {
                std::array::from_fn(|h| (0..N).fold(0f64, |sum, j| sum + one[j] as f64 * raw(h, j)))
            }
            _ => CoupledDeck::shared().equities(opponents),
        }
    }

    /// What the end of a hand is worth to `p`, times the chance of getting there.
    fn price(&self, node: usize, p: usize, reaches: &[Vec<f32>]) -> [f32; N] {
        let (nd, cfg) = (&self.s.nodes[node], &self.s.cfg);
        let others = |mask: u32| (0..self.s.n).filter(move |&q| q != p && mask & (1 << q) != 0);
        let mut prob = 1f64;
        let mut chance = [1f64; N];
        for q in others(u32::MAX) {
            prob *= mass(&reaches[q]) as f64;
            let mut left = [0f64; N];
            conditioned_mass(&reaches[q], &mut left);
            (0..N).for_each(|h| chance[h] *= left[h]);
        }
        if prob <= 0.0 {
            return [0.0; N];
        }
        let rake = (nd.pot * cfg.rake_pct / 100.0).min(cfg.rake_cap);
        let (won, paid) = (nd.pot - rake, nd.invested[p]);
        let normal = |q: usize| -> Vec<f32> {
            let mass = mass(&reaches[q]);
            reaches[q].iter().map(|x| x / mass).collect()
        };
        let value: [f32; N] = if nd.live & (1 << p) == 0 {
            [(prob * -paid) as f32; N]
        } else if nd.live == 1 << p {
            [(prob * (nd.pot - self.s.fold_win_rake(nd) - paid)) as f32; N]
        } else if nd.live.count_ones() == 2 && nd.side_pots.is_empty() {
            let q = others(nd.live).next().unwrap();
            let place = if nd.r[p] < 1.0 { 1 } else { 2 };
            let blend = ((nd.r[p] - 1.0).abs() / 0.08).min(1.0);
            let dist = normal(q);
            return std::array::from_fn(|h| {
                let of = |j: usize| self.equity[h * N + j];
                if !cfg.card_removal {
                    let sum = |k: usize| (0..N).fold(0f32, |sum, j| sum + dist[j] * of(j)[k]);
                    let share = sum(0) + blend * (sum(place) - sum(0));
                    return (prob * (won * share as f64 - paid)) as f32;
                }
                let left = |j: usize| reaches[q][j] as f64 * weights()[h * N + j] as f64;
                let sum = |k: usize| (0..N).fold(0f64, |sum, j| sum + left(j) * of(j)[k] as f64);
                let all = (0..N).fold(0f64, |sum, j| sum + left(j));
                if all <= 0.0 {
                    return 0.0;
                }
                let share = (sum(0) + blend as f64 * (sum(place) - sum(0))) / all;
                (chance[h] * (won * share - paid)) as f32
            });
        } else if nd.side_pots.is_empty() {
            let shares = self.pot(&others(nd.live).map(normal).collect::<Vec<_>>());
            shares.map(|share| (prob * (won * share - paid)) as f32)
        } else {
            let mut all = [0f64; N];
            for &(amount, mask) in nd.side_pots.iter().filter(|pot| pot.1 & (1 << p) != 0) {
                let shares = self.pot(&others(mask).map(normal).collect::<Vec<_>>());
                (0..N).for_each(|h| all[h] += amount * (won / nd.pot) * shares[h]);
            }
            all.map(|all| (prob * (all - paid)) as f32)
        };
        if !cfg.card_removal {
            return value;
        }
        std::array::from_fn(|h| (value[h] as f64 / prob * chance[h]) as f32)
    }

    fn visit(&mut self, pass: Pass, node: usize, p: usize, reaches: &mut [Vec<f32>]) -> [f32; N] {
        let nd = &self.s.nodes[node];
        if nd.actions.is_empty() || nd.live & (1 << p) == 0 {
            return self.price(node, p, reaches);
        }
        let (actor, at, kinds) = (nd.actor as usize, nd.data_off, nd.actions.len());
        let place = at..at + kinds * N;
        let plays = shares_of(match pass {
            Pass::Learn => &self.regrets[place],
            _ => &self.sums[place],
        });
        let mine = actor == p;
        let before = reaches[actor].clone();
        let best = mine && pass == Pass::Best;
        let mut out = [if best { f32::MIN } else { 0.0 }; N];
        let mut values = Vec::new();
        for (a, play) in plays.chunks(N).enumerate() {
            // an action nobody plays is passed over, but the learner's own now and then
            let look = mine && (self.rounds < 32 || self.rounds.is_multiple_of(8));
            let passed = kinds > 1 && !look && play.iter().all(|x| *x == 0.0);
            if pass == Pass::Learn && passed && self.s.prune {
                self.pruned += usize::from(mine);
                continue;
            }
            (0..N).for_each(|h| reaches[actor][h] = before[h] * play[h]);
            let child = self.s.child(node, a);
            let value = self.visit(pass, child, p, reaches);
            (0..N).for_each(|h| match mine {
                true if best => out[h] = out[h].max(value[h]),
                true => out[h] += play[h] * value[h],
                false => out[h] += value[h],
            });
            values.push((a, value));
        }
        reaches[actor] = before;
        if mine && pass == Pass::Learn {
            for (a, value) in values {
                for h in 0..N {
                    self.regrets[at + a * N + h] += value[h] - out[h];
                    self.sums[at + a * N + h] += reaches[p][h] * plays[a * N + h];
                }
            }
        }
        out
    }

    fn root(&mut self, pass: Pass, p: usize) -> [f32; N] {
        let dealt: Vec<f32> = (0..N).map(class_prob).collect();
        self.visit(pass, 0, p, &mut vec![dealt; self.s.n])
    }

    fn round(&mut self) {
        (0..self.s.n).for_each(|p| {
            self.root(Pass::Learn, p);
        });
        self.rounds += 1;
        let t = self.rounds as f64;
        let good = (t.powf(1.5) / (t.powf(1.5) + 1.0)) as f32;
        let kept = (t / (t + 1.0)).powf(2.0) as f32;
        let regrets = self.regrets.iter_mut();
        regrets.for_each(|r| *r *= if *r > 0.0 { good } else { 0.5 });
        self.sums.iter_mut().for_each(|s| *s *= kept);
    }
}

fn game(positions: &[&str], more: serde_json::Value) -> PreflopSolver {
    static TABLE: OnceLock<Arc<EquityTable>> = OnceLock::new();
    let table = TABLE.get_or_init(|| Arc::new(EquityTable::standard()));
    let mut posts = vec![0.0; positions.len() - 2];
    posts.extend([0.5, 1.0]);
    let mut cfg = serde_json::json!({
        "positions": positions, "posts": posts, "stack": 8.0, "limp": false,
        "open_raises": [2.0], "raise_mults": [3.0], "max_raises": 2, "add_allin": true,
        "rake_pct": 5.0, "rake_cap": 0.3, "realization": "balanced", "card_removal": true,
    });
    let more = more.as_object().unwrap().clone();
    cfg.as_object_mut().unwrap().extend(more);
    PreflopSolver::new(serde_json::from_value(cfg).unwrap(), table.clone()).unwrap()
}

#[test]
fn a_solve_is_the_plain_solve_to_the_bit() {
    let four = ["CO", "BTN", "SB", "BB"];
    let three = &four[1..];
    let limps = serde_json::json!({"limp": true, "stack": 12.0});
    let open = serde_json::json!({"limp": true, "card_removal": false, "max_raises": 1});
    let short = serde_json::json!({"stacks": [8.0, 3.0, 5.0], "max_raises": 1});
    let cash4 = serde_json::json!({"stack": 6.0, "max_raises": 1, "add_allin": false});
    for (name, seats, more, rounds) in [
        ("two players, pruning", &three[1..], limps, 36),
        ("two players, no blockers", &three[1..], open.clone(), 3),
        ("three players, side pots", three, short, 2),
        ("three players, no blockers", three, open, 1),
        ("four players, cash", &four[..], cash4, 2),
    ] {
        let mut s = game(seats, more.clone());
        let mut plain = Plain::new(game(seats, more));
        for _ in 0..rounds {
            s.iterate();
            plain.round();
        }
        let (regrets, sums) = s.arena_snapshot();
        assert!(rounds < 33 || plain.pruned > 0, "{name}: nothing pruned");
        assert!(bits(&regrets) == bits(&plain.regrets), "{name}: regrets");
        assert!(bits(&sums) == bits(&plain.sums), "{name}: strategy sums");
        let (gaps, evs) = s.gaps_and_evs();
        for p in 0..s.n {
            let (best, own) = (plain.root(Pass::Best, p), plain.root(Pass::Average, p));
            let dealt = |h: usize| class_prob(h) as f64;
            let gap = (0..N).fold(0f64, |sum, h| sum + dealt(h) * (best[h] - own[h]) as f64);
            let ev = (0..N).fold(0f64, |sum, h| sum + dealt(h) * own[h] as f64);
            let same = [gaps[p].to_bits(), evs[p].to_bits()] == [gap.to_bits(), ev.to_bits()];
            assert!(same, "{name}: seat {p}, {} and {gap}", gaps[p]);
        }
    }
}

/// A net file's output for one input vector, by a loop over every weight.
fn plain_net(file: &[u8], x: &[f32]) -> Vec<f32> {
    let body = 12 + u32::from_le_bytes(file[8..12].try_into().unwrap()) as usize;
    let header: serde_json::Value = serde_json::from_slice(&file[12..body]).unwrap();
    let numbers = file[body..].as_chunks::<4>().0;
    let mut numbers = numbers.iter().map(|c| f32::from_le_bytes(*c));
    let mut take = |n: usize| -> Vec<f32> { numbers.by_ref().take(n).collect() };
    let members = header["ensemble"].as_array().cloned();
    let members = members.unwrap_or_else(|| vec![header["sizes"].clone()]);
    let mut mean = Vec::new();
    for sizes in &members {
        let sizes: Vec<usize> = serde_json::from_value(sizes.clone()).unwrap();
        let near_zero = |w: &f32| (-w.clamp(0.0, 1.0) / NEAR_ZERO_TAU).exp();
        let mut h = x.to_vec();
        h.extend(x[..sizes[0] - x.len()].iter().map(near_zero));
        let (mu, sd) = (take(sizes[0]), take(sizes[0]));
        (0..h.len()).for_each(|i| h[i] = (h[i] - mu[i]) / sd[i]);
        for (k, size) in sizes.windows(2).enumerate() {
            let (w, mut out) = (take(size[0] * size[1]), take(size[1]));
            for (x, w) in h.iter().zip(w.chunks(size[1])).filter(|(x, _)| **x != 0.0) {
                (0..out.len()).for_each(|j| out[j] += x * w[j]);
            }
            if k + 2 < sizes.len() {
                out.iter_mut().for_each(|x| *x = x.max(0.0));
            }
            h = out;
        }
        mean.resize(h.len(), 0f32);
        (0..h.len()).for_each(|j| mean[j] += h[j]);
    }
    let part = 1.0 / members.len() as f32;
    mean.iter().map(|x| x * part).collect()
}

#[test]
fn the_nets_give_what_plain_loops_give_to_the_bit() {
    // ranges with more and more hands left out
    let range = |k: usize| -> Vec<f32> {
        let weight = |h: usize| ((h * 37 + k * 11) % 23) as f32 / 22.0;
        let held = |h: usize| (h * 5 + k) % 7 >= k % 6;
        (0..N).map(|h| weight(h) * held(h) as u32 as f32).collect()
    };
    let read = |file: &str| std::fs::read(shipped(file)).unwrap();
    for file in ["cache/leaf_net_v4.bin", "cache/leaf_net_v1.bin"].map(read) {
        let net = LeafNet::from_bytes(&file).unwrap();
        for samples in [1, 6] {
            let xs = (0..samples).map(|k| {
                LeafNet::features(&LeafSpot {
                    range: [&range(k), &range(k + 3)],
                    balanced: [&range(2 * k + 1), &range(3 * k)],
                    pot_bb: 5.5 + k as f64,
                    stack_bb: 40.0 / (k + 1) as f64,
                    rake_frac: 0.05,
                    rake_cap_bb: 3.0,
                    pot_type: k % 4,
                })
            });
            let xs: Vec<Vec<f32>> = xs.collect();
            let want: Vec<f32> = xs.iter().flat_map(|x| plain_net(&file, x)).collect();
            assert!(bits(&net.residual_batch(&xs.concat())) == bits(&want));
        }
    }
    let file = read("cache/leaf_net_3p_v1.bin");
    let net = LeafNet3::from_bytes(&file).unwrap();
    let xs = (0..5).map(|k| {
        let ranges = [range(k), range(k + 2), range(k + 5)];
        let ranges = [&ranges[0][..], &ranges[1][..], &ranges[2][..]];
        LeafNet3::features(ranges, 7.5 + k as f64, 30.0, 0.05, 3.0, k % 4)
    });
    let xs: Vec<Vec<f32>> = xs.collect();
    let want: Vec<f32> = xs.iter().flat_map(|x| plain_net(&file, x)).collect();
    assert!(bits(&net.correction_batch(&xs.concat())) == bits(&want));
    assert!(bits(&net.correction(&xs[1])) == bits(&want[3 * N..6 * N]));
}
