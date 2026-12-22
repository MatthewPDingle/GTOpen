//! scratch version: branches nobody plays into are visited less often
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{
    cfr::{Discounts, Solver},
    game::{fold_cfv, showdown_cfv, Dealt},
    scratch::Buf,
    tree::{KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN},
};

#[derive(Clone, Copy, Debug)]
pub struct Rule {
    pub from: u32,
    /// share of the range (mass) or of the biggest hand (max)
    pub share: f32,
    pub max: bool,
    pub wait: u32,
    pub limit: u32,
    /// store kept values as 16-bit floats
    pub half: bool,
    /// no rescaling by the opponent's mass
    pub flat: bool,
    pub terminals: bool,
    /// a hand's own gain counts when its reach is above this times the threshold
    pub gain: f32,
}

#[derive(Default)]
pub struct Cell {
    seen: u32,
    miss: u32,
    rep: u32,
    wait: u32,
    ready: bool,
    val_mass: f32,
    val: Vec<f32>,
}
pub struct Idle {
    pub rule: Rule,
    cells: Vec<UnsafeCell<Cell>>,
    mass: [f32; 2],
    pub visits: [AtomicU64; 4],
    pub saves: AtomicU64,
    pub held: AtomicU64,
    pub skips: AtomicU64,
    pub most: u64,
    pub hist_at: u32,
    pub hist: [[AtomicU64; 9]; 2],
}
unsafe impl Sync for Idle {}
impl Idle {
    pub fn new(s: &Solver, rule: Rule) -> Idle {
        Idle {
            rule,
            cells: (0..s.spot.tree.nodes.len())
                .map(|_| Default::default())
                .collect(),
            mass: [0, 1].map(|p| s.spot.weights[p].iter().sum::<f32>()),
            visits: Default::default(),
            saves: Default::default(),
            held: Default::default(),
            skips: Default::default(),
            most: 0,
            hist_at: 0,
            hist: Default::default(),
        }
    }
    #[allow(clippy::mut_from_ref)]
    fn cell(&self, n: u32) -> &mut Cell {
        unsafe { &mut *self.cells[n as usize].get() }
    }
}

fn sum(v: &[f32]) -> f32 {
    v.iter().sum()
}

impl Solver {
    pub fn iterate_idle(&mut self) {
        self.begin_idle();
        let disc = Discounts::for_iteration(self.algo, self.iteration);
        for p in 0..2usize {
            let mut out = Buf::zeroed(self.spot.hands[p].len());
            self.walk(
                0,
                p,
                &self.spot.weights[p],
                &self.spot.weights[1 - p],
                Dealt::default(),
                &disc,
                1.0,
                &mut out,
            );
        }
        let l = self.idle.as_mut().unwrap();
        l.most = l.most.max(l.held.swap(0, Ordering::Relaxed));
    }

    fn small(&self, reach: &[f32], actor: usize) -> bool {
        let l = self.idle.as_ref().unwrap();
        let t = l.rule.share * l.mass[actor];
        if l.rule.max {
            reach.iter().all(|&r| r <= t)
        } else {
            sum(reach) <= t
        }
    }

    fn go(&self, c: u32, p: usize, actor: usize, reach: &[f32]) -> Option<f32> {
        let l = self.idle.as_ref().unwrap();
        let ru = &l.rule;
        let e = l.cell(c);
        if p == 0 {
            let skip = e.ready
                && e.wait + 1 < ru.wait
                && self.iteration - e.seen < ru.limit
                && self.small(reach, actor)
                && (ru.terminals || self.spot.tree.nodes[c as usize].kind < 2);
            if skip {
                e.wait += 1;
                l.skips.fetch_add(1, Ordering::Relaxed);
                return None;
            }
            e.rep = e.wait + 1;
            e.wait = 0;
            Some(e.rep as f32)
        } else if e.seen == self.iteration {
            Some(e.rep as f32)
        } else {
            None
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk(
        &self,
        n: u32,
        p: usize,
        reach_p: &[f32],
        reach_o: &[f32],
        dealt: Dealt,
        disc: &Discounts,
        times: f32,
        out: &mut [f32],
    ) {
        let l = self.idle.as_ref().unwrap();
        let ru = &l.rule;
        let node = &self.spot.tree.nodes[n as usize];
        l.visits[node.kind as usize].fetch_add(1, Ordering::Relaxed);
        let cell = l.cell(n);
        if self.iteration == l.hist_at {
            let (a, b) = (sum(reach_p) / l.mass[p], sum(reach_o) / l.mass[1 - p]);
            let cost = match node.kind {
                0 => 10,
                1 => 0,
                2 => 5,
                _ => 15,
            };
            let bin = |x: f32| {
                if x <= 0.0 {
                    8
                } else {
                    (-x.log10()).floor().clamp(0.0, 7.0) as usize
                }
            };
            l.hist[0][bin(a.min(b))].fetch_add(cost, Ordering::Relaxed);
            l.hist[1][bin(a.max(b))].fetch_add(cost, Ordering::Relaxed);
        }
        if p == 0 {
            cell.miss = self.iteration - cell.seen;
            cell.seen = self.iteration;
        }
        let spot = &*self.spot;
        match node.kind {
            KIND_TERM_FOLD => fold_cfv(
                &spot.hands[p],
                &spot.hands[1 - p],
                reach_o,
                &spot.same_combo[p],
                spot.fold_payoff(n, node, p),
                out,
            ),
            KIND_TERM_SHOWDOWN => {
                let (w, lo, t) = spot.showdown_payoffs(n, node, p);
                showdown_cfv(
                    spot.river.get(&dealt),
                    p,
                    &spot.hands[p],
                    &spot.hands[1 - p],
                    reach_o,
                    &spot.same_combo[p],
                    w,
                    lo,
                    t,
                    out,
                );
            }
            KIND_CHANCE => self.chance_node(
                node,
                p,
                reach_p,
                reach_o,
                dealt,
                out,
                |s, c, rp, ro, d, o| s.walk(c, p, rp, ro, d, disc, times, o),
            ),
            KIND_ACTION => {
                let na = node.num_children as usize;
                let nh = spot.hands[p].len();
                let actor = node.player as usize;
                let nh_a = spot.hands[actor].len();
                let child = |a: usize| spot.tree.children[node.children_start as usize + a];
                let mut sigma = Buf::for_overwrite(na * nh_a);
                self.current_strategy(n, node, &mut sigma, false);
                let mut buf = Buf::for_overwrite(nh_a);
                if actor != p {
                    let mut got = Buf::for_overwrite(nh);
                    for a in 0..na {
                        for j in 0..nh_a {
                            buf[j] = reach_o[j] * sigma[a * nh_a + j];
                        }
                        if self.go(child(a), p, actor, &buf).is_none() {
                            continue;
                        }
                        got.fill(0.0);
                        self.walk(child(a), p, reach_p, &buf, dealt, disc, times, &mut got);
                        for i in 0..nh {
                            out[i] += got[i];
                        }
                    }
                    return;
                }
                let mass = if ru.flat { 1.0 } else { sum(reach_o) };
                let mut vals = Buf::zeroed(na * nh);
                let mut quiet = [false; 16];
                for a in 0..na {
                    for i in 0..nh {
                        buf[i] = reach_p[i] * sigma[a * nh + i];
                    }
                    let v = &mut vals[a * nh..(a + 1) * nh];
                    quiet[a] = self.small(&buf, p);
                    match self.go(child(a), p, p, &buf) {
                        Some(rep) => {
                            self.walk(child(a), p, &buf, reach_o, dealt, disc, times * rep, v)
                        }
                        None => {
                            let e = l.cell(child(a));
                            let k = if e.val_mass > 0.0 {
                                mass / e.val_mass
                            } else {
                                0.0
                            };
                            for i in 0..nh {
                                v[i] = e.val[i] * k;
                            }
                        }
                    }
                }
                for a in 0..na {
                    for i in 0..nh {
                        out[i] += sigma[a * nh + i] * vals[a * nh + i];
                    }
                }
                if self.iteration + 1 >= ru.from {
                    for a in 0..na {
                        let e = l.cell(child(a));
                        let v = &vals[a * nh..(a + 1) * nh];
                        let kept = e.seen != self.iteration;
                        let gain = {
                            let t = ru.gain * ru.share * l.mass[p];
                            ru.gain < 1e9 && (0..nh).any(|i| reach_p[i] > t && v[i] > out[i])
                        };
                        e.ready = quiet[a] && !gain;
                        if e.ready
                            && !kept
                            && (ru.terminals || spot.tree.nodes[child(a) as usize].kind < 2)
                        {
                            l.saves.fetch_add(1, Ordering::Relaxed);
                            e.val.clear();
                            e.val.extend_from_slice(v);
                            if ru.half {
                                for x in &mut e.val {
                                    *x = f32::from_bits((x.to_bits() + 0x8000) & 0xffff0000);
                                }
                            }
                            e.val_mass = mass;
                        }
                        if e.ready {
                            l.held.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                let k = if cell.miss >= self.iteration {
                    1
                } else {
                    cell.miss
                };
                if k > 1 || times > 1.0 {
                    let late = Discounts {
                        pos: disc.pos.powi(k as i32),
                        neg: disc.neg.powi(k as i32),
                        strat: disc.strat.powi(k as i32),
                        over: (2.0 / k as f32).min(1.0),
                    };
                    for a in 0..na {
                        for i in 0..nh {
                            let v = &mut vals[a * nh + i];
                            *v = out[i] + (*v - out[i]) * times;
                        }
                    }
                    self.update_node(n, node, p, &sigma, &vals, out, reach_p, &late, false);
                } else {
                    self.update_node(n, node, p, &sigma, &vals, out, reach_p, disc, false);
                }
            }
            _ => unreachable!(),
        }
    }
}
