//! Three-player play with every hand at once.
//!
//! As `range`, for three seats. A hand's value at the end of a line now
//! depends on the hands of two opponents, who cannot hold each other's
//! cards either. For hand h facing seats q and r it is a sum of "pair
//! masses": the likelihood of every pair (hq, hr), hq from a set X of q's
//! hands and hr from a set Y of r's, where h, hq and hr share no card. A
//! pair mass is exact by counting the shared cards out:
//!
//!   M = T'x T'y - sum over cards c not in h of S'x[c] S'y[c] + K'xy
//!
//! with T a set's total likelihood, S[c] its likelihood through card c,
//! primes meaning "hands that avoid h only", and K the likelihood of the
//! same two cards being in both sets (taken out twice by the sum). At a
//! showdown the sets are an opponent's weaker hands and its tied hands,
//! kept as running totals while the hands are swept in rising strength, so
//! a hand costs a few passes over the deck.
//!
//! Strategies come from a `range::Policy`, decisions go to a
//! `range::Recorder`, and cards to come are tried or drawn as in `range`.
//! No range inputs. The river betting can be solved on the spot for the
//! ranges that arrive (`Walker3::river_iters`), as in `range`.

use rayon::prelude::*;

use super::abstraction::{strengths, Abstraction, Rng, Runout};
use super::range::{
    all_zero, pick_draws, At, Chance, NodeView, Policy, Recorder, RiverNode, RiverPlay,
};
use super::tree::*;
#[cfg(test)]
use crate::cards::combo_index;
use crate::cards::{combo_from_index, Card, NUM_COMBOS};

const NP: usize = 3;

/// Per seat and hand: the value summed over the other two seats' ranges.
/// A seat that was not asked for has empty vectors.
pub struct Vals3 {
    /// Every seat playing its strategy.
    pub avg: [Vec<f32>; NP],
    /// The seat playing a perfect reply to the other two (empty unless
    /// asked for): from the first street on, from the turn on only, and on
    /// the river only. Before the street a reply starts on, the seat plays
    /// its own strategy.
    pub best: [[Vec<f32>; NP]; 3],
}

/// One opponent's range by card: `m[a * 52 + b]` is the likelihood of the
/// hand (a, b), `s[c]` the likelihood of holding card c, `t` the total.
struct Dense {
    m: Vec<f64>,
    t: f64,
    s: [f64; 52],
}

// The sets below serve the slow calculations kept for tests.
#[cfg(test)]
/// Total and per-card likelihood of a set of hands.
#[derive(Clone)]
struct Sums {
    t: f64,
    s: [f64; 52],
}

#[cfg(test)]
impl Sums {
    fn new() -> Sums {
        Sums {
            t: 0.0,
            s: [0.0; 52],
        }
    }
    #[inline]
    fn add(&mut self, a: usize, b: usize, w: f64) {
        self.t += w;
        self.s[a] += w;
        self.s[b] += w;
    }
    fn add_all(&mut self, o: &Sums) {
        self.t += o.t;
        for c in 0..52 {
            self.s[c] += o.s[c];
        }
    }
}

#[cfg(test)]
/// One set of one opponent's hands as hand (a, b) sees it: the set's hands
/// through card a and through card b, its likelihood through every other
/// card among hands that avoid a and b, and the total of those hands.
struct Seen {
    xa: [f64; 52],
    xb: [f64; 52],
    e: [f64; 52],
    t: f64,
    pab: f64,
}

#[cfg(test)]
impl Seen {
    /// `keep(strength)` says which hands are in the set.
    #[inline]
    fn new(
        d: &Dense,
        sums: &Sums,
        a: usize,
        b: usize,
        strength: Option<&[u32]>,
        keep: impl Fn(u32) -> bool,
    ) -> Seen {
        let mut v = Seen {
            xa: [0.0; 52],
            xb: [0.0; 52],
            e: [0.0; 52],
            t: 0.0,
            pab: 0.0,
        };
        let (ra, rb) = (&d.m[a * 52..a * 52 + 52], &d.m[b * 52..b * 52 + 52]);
        match strength {
            Some(st) => {
                let (ka, kb) = (&st[a * 52..a * 52 + 52], &st[b * 52..b * 52 + 52]);
                for c in 0..52 {
                    v.xa[c] = if keep(ka[c]) { ra[c] } else { 0.0 };
                    v.xb[c] = if keep(kb[c]) { rb[c] } else { 0.0 };
                }
            }
            None => {
                v.xa.copy_from_slice(ra);
                v.xb.copy_from_slice(rb);
            }
        }
        for c in 0..52 {
            v.e[c] = sums.s[c] - v.xa[c] - v.xb[c];
        }
        v.e[a] = 0.0;
        v.e[b] = 0.0;
        v.pab = v.xa[b];
        v.t = sums.t - sums.s[a] - sums.s[b] + v.pab;
        v
    }
}

#[cfg(test)]
/// The pair mass of two sets as one hand sees them. `k` is the likelihood
/// of the same two cards being in both sets, over all hands.
#[inline]
fn mass(x: &Seen, y: &Seen, k: f64) -> f64 {
    let mut dot = 0.0f64;
    let mut z = 0.0f64;
    for c in 0..52 {
        dot += x.e[c] * y.e[c];
        z += x.xa[c] * y.xa[c] + x.xb[c] * y.xb[c];
    }
    x.t * y.t - dot + k - z + x.pab * y.pab
}

/// Running pair-mass tables of two growing sets of hands, X (seat q's) and
/// Y (seat r's), so the pair mass for any hand is a handful of lookups
/// (the terms of `Walker3::all_mass`, kept up to date as hands join):
/// `p` = sum over cards of s[c] u[c], `vsn[i]` = sum of s[c] n[i][c],
/// `vum[i]` = sum of u[c] m[i][c], `g[i][j]` = sum of m[i][c] n[j][c]
/// (kept as `gx[i][j] + gy[j][i]`, the parts from hands joining X and Y,
/// so both are written along rows), and `k` = the likelihood of the same
/// hand in both sets.
struct Table {
    m: Vec<f64>,
    n: Vec<f64>,
    s: [f64; 52],
    u: [f64; 52],
    t: f64,
    tu: f64,
    p: f64,
    vsn: [f64; 52],
    vum: [f64; 52],
    gx: Vec<f64>,
    gy: Vec<f64>,
    k: f64,
}

impl Table {
    fn new() -> Table {
        Table {
            m: vec![0.0; 52 * 52],
            n: vec![0.0; 52 * 52],
            s: [0.0; 52],
            u: [0.0; 52],
            t: 0.0,
            tu: 0.0,
            p: 0.0,
            vsn: [0.0; 52],
            vum: [0.0; 52],
            gx: vec![0.0; 52 * 52],
            gy: vec![0.0; 52 * 52],
            k: 0.0,
        }
    }

    fn clear(&mut self) {
        self.m.fill(0.0);
        self.n.fill(0.0);
        self.gx.fill(0.0);
        self.gy.fill(0.0);
        self.s = [0.0; 52];
        self.u = [0.0; 52];
        self.vsn = [0.0; 52];
        self.vum = [0.0; 52];
        (self.t, self.tu, self.p, self.k) = (0.0, 0.0, 0.0, 0.0);
    }

    /// All of X at once, into an empty table.
    fn set_x(&mut self, d: &Dense) {
        self.m.copy_from_slice(&d.m);
        self.s = d.s;
        self.t = d.t;
    }

    /// All of Y at once, into an empty table.
    fn set_y(&mut self, d: &Dense) {
        self.n.copy_from_slice(&d.m);
        self.u = d.s;
        self.tu = d.t;
    }

    #[inline]
    fn add_x(&mut self, a: usize, b: usize, w: f64) {
        if w == 0.0 {
            return;
        }
        self.p += w * (self.u[a] + self.u[b]);
        self.vum[a] += w * self.u[b];
        self.vum[b] += w * self.u[a];
        self.k += w * self.n[a * 52 + b];
        let (na, nb) = (&self.n[a * 52..a * 52 + 52], &self.n[b * 52..b * 52 + 52]);
        for i in 0..52 {
            self.vsn[i] += w * (na[i] + nb[i]);
        }
        let (ga, gb) = if a < b {
            let (lo, hi) = self.gx.split_at_mut(b * 52);
            (&mut lo[a * 52..a * 52 + 52], &mut hi[..52])
        } else {
            let (lo, hi) = self.gx.split_at_mut(a * 52);
            (&mut hi[..52], &mut lo[b * 52..b * 52 + 52])
        };
        for j in 0..52 {
            ga[j] += w * nb[j];
            gb[j] += w * na[j];
        }
        self.m[a * 52 + b] += w;
        self.m[b * 52 + a] += w;
        self.s[a] += w;
        self.s[b] += w;
        self.t += w;
    }

    #[inline]
    fn add_y(&mut self, a: usize, b: usize, w: f64) {
        if w == 0.0 {
            return;
        }
        self.p += w * (self.s[a] + self.s[b]);
        self.vsn[a] += w * self.s[b];
        self.vsn[b] += w * self.s[a];
        self.k += w * self.m[a * 52 + b];
        let (ma, mb) = (&self.m[a * 52..a * 52 + 52], &self.m[b * 52..b * 52 + 52]);
        for i in 0..52 {
            self.vum[i] += w * (ma[i] + mb[i]);
        }
        let (ya, yb) = if a < b {
            let (lo, hi) = self.gy.split_at_mut(b * 52);
            (&mut lo[a * 52..a * 52 + 52], &mut hi[..52])
        } else {
            let (lo, hi) = self.gy.split_at_mut(a * 52);
            (&mut hi[..52], &mut lo[b * 52..b * 52 + 52])
        };
        for i in 0..52 {
            ya[i] += w * mb[i];
            yb[i] += w * ma[i];
        }
        self.n[a * 52 + b] += w;
        self.n[b * 52 + a] += w;
        self.u[a] += w;
        self.u[b] += w;
        self.tu += w;
    }

    #[inline]
    fn g(&self, i: usize, j: usize) -> f64 {
        self.gx[i * 52 + j] + self.gy[j * 52 + i]
    }

    /// The pair mass of X and Y as hand (a, b) sees it.
    #[inline]
    fn query(&self, a: usize, b: usize) -> f64 {
        let (pq, pr) = (self.m[a * 52 + b], self.n[a * 52 + b]);
        let tq = self.t - self.s[a] - self.s[b] + pq;
        let tr = self.tu - self.u[a] - self.u[b] + pr;
        tq * tr - self.p + self.vum[a] + self.vum[b] + self.vsn[a] + self.vsn[b]
            - 2.0 * self.g(a, a)
            - 2.0 * self.g(b, b)
            - self.g(a, b)
            - self.g(b, a)
            + (self.s[a] - pq) * (self.u[a] - pr)
            + (self.s[b] - pq) * (self.u[b] - pr)
            + self.k
            + pq * pr
    }
}

/// The pair mass of one strength group of each opponent (both live), for
/// the hands of that group: the same terms as `Table`, but a group's hands
/// through any card are few, so each term is a short sum over them.
struct Ties {
    /// Per card: the group's hands through it, as (other card, q's
    /// likelihood, r's likelihood).
    inc: Vec<Vec<(usize, f64, f64)>>,
    m: Vec<f64>,
    n: Vec<f64>,
    s: [f64; 52],
    u: [f64; 52],
}

impl Ties {
    fn new() -> Ties {
        Ties {
            inc: vec![Vec::new(); 52],
            m: vec![0.0; 52 * 52],
            n: vec![0.0; 52 * 52],
            s: [0.0; 52],
            u: [0.0; 52],
        }
    }

    /// `out[g]`: the pair mass of the group's q hands and r hands as group
    /// hand g sees it.
    fn masses(&mut self, group: &[(usize, usize, usize, f64, f64)], out: &mut Vec<f64>) {
        let (mut t, mut tu, mut k) = (0.0f64, 0.0f64, 0.0f64);
        for &(_, a, b, wq, wr) in group {
            self.inc[a].push((b, wq, wr));
            self.inc[b].push((a, wq, wr));
            self.m[a * 52 + b] = wq;
            self.m[b * 52 + a] = wq;
            self.n[a * 52 + b] = wr;
            self.n[b * 52 + a] = wr;
            self.s[a] += wq;
            self.s[b] += wq;
            self.u[a] += wr;
            self.u[b] += wr;
            t += wq;
            tu += wr;
            k += wq * wr;
        }
        let p: f64 = (0..52).map(|c| self.s[c] * self.u[c]).sum();
        let (inc, m, n, s, u) = (&self.inc, &self.m, &self.n, &self.s, &self.u);
        let vum = |i: usize| inc[i].iter().map(|&(c, wq, _)| u[c] * wq).sum::<f64>();
        let vsn = |i: usize| inc[i].iter().map(|&(c, _, wr)| s[c] * wr).sum::<f64>();
        let g = |i: usize, j: usize| {
            inc[i]
                .iter()
                .map(|&(c, wq, _)| wq * n[j * 52 + c])
                .sum::<f64>()
        };
        out.clear();
        for &(_, a, b, _, _) in group {
            let (pq, pr) = (m[a * 52 + b], n[a * 52 + b]);
            let tq = t - s[a] - s[b] + pq;
            let tr = tu - u[a] - u[b] + pr;
            out.push(
                tq * tr - p + vum(a) + vum(b) + vsn(a) + vsn(b)
                    - 2.0 * g(a, a)
                    - 2.0 * g(b, b)
                    - g(a, b)
                    - g(b, a)
                    + (s[a] - pq) * (u[a] - pr)
                    + (s[b] - pq) * (u[b] - pr)
                    + k
                    + pq * pr,
            );
        }
        for &(_, a, b, _, _) in group {
            self.inc[a].clear();
            self.inc[b].clear();
            self.m[a * 52 + b] = 0.0;
            self.m[b * 52 + a] = 0.0;
            self.n[a * 52 + b] = 0.0;
            self.n[b * 52 + a] = 0.0;
            self.s[a] = 0.0;
            self.s[b] = 0.0;
            self.u[a] = 0.0;
            self.u[b] = 0.0;
        }
    }
}

/// River showdown strengths on each board: by hand (0 for a hand that
/// cannot be held), and the hands in rising order.
struct River {
    key: Vec<Vec<u32>>,
    order: Vec<Vec<u16>>,
}

struct Cx<'a> {
    policy: &'a dyn Policy,
    chance: Chance,
    want_best: bool,
    /// The seats whose values are worked out.
    want: [bool; NP],
    seed: u64,
}

pub struct Walker3<'a> {
    pub tree: &'a BpTree,
    pub abs: &'a Abstraction,
    c1: [u8; NUM_COMBOS],
    c2: [u8; NUM_COMBOS],
    /// Above 0: the policy plays the flop and the turn only, and the betting
    /// of each river spot is solved on the spot, in this many rounds, for
    /// the three ranges that arrive there. No decision on the river is
    /// then shown to a recorder.
    pub river_iters: u32,
}

fn others(p: usize) -> (usize, usize) {
    ((p + 1) % NP, (p + 2) % NP)
}

impl<'a> Walker3<'a> {
    pub fn new(tree: &'a BpTree, abs: &'a Abstraction) -> Result<Walker3<'a>, String> {
        if tree.players() != NP {
            return Err("three-player whole-range play needs exactly three players".into());
        }
        let mut w = Walker3 {
            tree,
            abs,
            c1: [0; NUM_COMBOS],
            c2: [0; NUM_COMBOS],
            river_iters: 0,
        };
        for h in 0..NUM_COMBOS {
            let (a, b) = combo_from_index(h);
            w.c1[h] = a;
            w.c2[h] = b;
        }
        Ok(w)
    }

    #[inline]
    fn hits(&self, h: usize, mask: u64) -> bool {
        (1u64 << self.c1[h] | 1u64 << self.c2[h]) & mask != 0
    }

    /// Every hand that fits the starting boards, with weight 1.
    pub fn root_reach(&self) -> Vec<f32> {
        (0..NUM_COMBOS)
            .map(|h| {
                if self.hits(h, self.abs.dead) {
                    0.0
                } else {
                    1.0
                }
            })
            .collect()
    }

    /// Number of ways to deal three hands at the root.
    pub fn root_triples(&self) -> f64 {
        let reach = self.root_reach();
        let mass = self.pair_mass(&reach, &reach);
        (0..NUM_COMBOS).map(|h| reach[h] as f64 * mass[h]).sum()
    }

    /// Pairs of opposing hands one hand can face at the root.
    pub fn root_norm(&self) -> f32 {
        let free = 52.0 - self.abs.dead.count_ones() as f32;
        (free - 2.0) * (free - 3.0) / 2.0 * (free - 4.0) * (free - 5.0) / 2.0
    }

    fn dense(&self, reach: &[f32]) -> Dense {
        let mut d = Dense {
            m: vec![0.0; 52 * 52],
            t: 0.0,
            s: [0.0; 52],
        };
        for h in 0..NUM_COMBOS {
            let w = reach[h] as f64;
            if w != 0.0 {
                let (a, b) = (self.c1[h] as usize, self.c2[h] as usize);
                d.m[a * 52 + b] = w;
                d.m[b * 52 + a] = w;
                d.t += w;
                d.s[a] += w;
                d.s[b] += w;
            }
        }
        d
    }

    /// For each hand, the summed likelihood of the pairs of hands, one from
    /// each range, that share no card with it or with each other.
    pub fn pair_mass(&self, reach_q: &[f32], reach_r: &[f32]) -> Vec<f64> {
        let (dq, dr) = (self.dense(reach_q), self.dense(reach_r));
        self.all_mass(&dq, &dr, same(reach_q, reach_r))
    }

    /// The pair mass of two whole ranges for every hand. Written out, the
    /// sum over cards in a pair mass is a handful of terms that do not
    /// depend on the hand, plus entries of the product of the two ranges'
    /// card tables: one product serves every hand.
    fn all_mass(&self, dq: &Dense, dr: &Dense, k: f64) -> Vec<f64> {
        let mut out = vec![0.0f64; NUM_COMBOS];
        if dq.t == 0.0 || dr.t == 0.0 {
            return out;
        }
        fn row(d: &Dense, i: usize) -> &[f64] {
            &d.m[i * 52..i * 52 + 52]
        }
        // g[i * 52 + j]: hands of q through card i against hands of r
        // through card j, summed over the card they share.
        let mut g = vec![0.0f64; 52 * 52];
        let mut vq = [0.0f64; 52];
        let mut vr = [0.0f64; 52];
        for i in 0..52 {
            if dq.s[i] != 0.0 {
                let ri = row(dq, i);
                vq[i] = (0..52).map(|c| ri[c] * dr.s[c]).sum();
                for j in 0..52 {
                    if dr.s[j] != 0.0 {
                        let rj = row(dr, j);
                        g[i * 52 + j] = (0..52).map(|c| ri[c] * rj[c]).sum();
                    }
                }
            }
            if dr.s[i] != 0.0 {
                let ri = row(dr, i);
                vr[i] = (0..52).map(|c| ri[c] * dq.s[c]).sum();
            }
        }
        let d: f64 = (0..52).map(|c| dq.s[c] * dr.s[c]).sum();
        for h in 0..NUM_COMBOS {
            let (a, b) = (self.c1[h] as usize, self.c2[h] as usize);
            let (pq, pr) = (dq.m[a * 52 + b], dr.m[a * 52 + b]);
            let tq = dq.t - dq.s[a] - dq.s[b] + pq;
            let tr = dr.t - dr.s[a] - dr.s[b] + pr;
            out[h] = tq * tr - d + vq[a] + vq[b] + vr[a] + vr[b]
                - 2.0 * g[a * 52 + a]
                - 2.0 * g[b * 52 + b]
                - g[a * 52 + b]
                - g[b * 52 + a]
                + (dq.s[a] - pq) * (dr.s[a] - pr)
                + (dq.s[b] - pq) * (dr.s[b] - pr)
                + k
                + pq * pr;
        }
        out
    }

    /// The same, one hand at a time (the plain formula).
    #[cfg(test)]
    pub fn pair_mass_plain(&self, reach_q: &[f32], reach_r: &[f32]) -> Vec<f64> {
        let (dq, dr) = (self.dense(reach_q), self.dense(reach_r));
        let k = same(reach_q, reach_r);
        let (sq, sr) = (Sums { t: dq.t, s: dq.s }, Sums { t: dr.t, s: dr.s });
        (0..NUM_COMBOS)
            .map(|h| {
                let (a, b) = (self.c1[h] as usize, self.c2[h] as usize);
                mass(
                    &Seen::new(&dq, &sq, a, b, None, |_| true),
                    &Seen::new(&dr, &sr, a, b, None, |_| true),
                    k,
                )
            })
            .collect()
    }

    fn river(&self, runout: &Runout) -> River {
        let nb = self.abs.num_boards();
        let fulls: Vec<[Card; 5]> = (0..nb).map(|b| self.abs.full_board(b, runout)).collect();
        let all = fulls.iter().flatten().fold(0u64, |m, &c| m | 1u64 << c);
        let mut r = River {
            key: Vec::new(),
            order: Vec::new(),
        };
        for full in &fulls {
            let key = strengths(full, all);
            let mut order: Vec<u16> = (0..NUM_COMBOS as u16)
                .filter(|&h| key[h as usize] != 0)
                .collect();
            order.sort_unstable_by_key(|&h| key[h as usize]);
            r.key.push(key);
            r.order.push(order);
        }
        r
    }

    /// What every hand of seat `p` earns at the end of a line, summed over
    /// the other two seats' ranges.
    fn terminal(
        &self,
        node_idx: u32,
        p: usize,
        reach: &[Vec<f32>; NP],
        dense: &[Option<Dense>; NP],
        river: Option<&River>,
    ) -> Vec<f32> {
        let node = &self.tree.nodes[node_idx as usize];
        let (q, r) = others(p);
        let (dq, dr) = (
            dense[q].as_ref().expect("range by card"),
            dense[r].as_ref().expect("range by card"),
        );
        if dq.t == 0.0 || dr.t == 0.0 {
            return vec![0.0; NUM_COMBOS];
        }
        let put = self.tree.put(node_idx, p) as f64;
        let live = |s: usize| node.live >> s & 1 != 0;
        if node.kind == KIND_FOLD || !live(p) {
            let gain = if live(p) {
                node.pot_net as f64 - put
            } else {
                -put
            };
            let base = self.all_mass(dq, dr, same(&reach[q], &reach[r]));
            return base.iter().map(|&m| (gain * m) as f32).collect();
        }
        let river = river.expect("river strengths");
        let nb = self.abs.num_boards();
        let win = node.pot_net as f64 / nb as f64;
        // What the hand puts in, against every pair it can face: the table
        // holds both whole ranges once the first board is swept (a hand
        // that cannot be held on the board has no likelihood).
        let mut out = vec![0.0f64; NUM_COMBOS];
        let (fq, fr) = (!live(q), !live(r));
        let (rq, rr) = (&reach[q], &reach[r]);
        let mut tab = Table::new();
        let mut ties = Ties::new();
        let mut group: Vec<(usize, usize, usize, f64, f64)> = Vec::new();
        let (mut q1, mut qa, mut tt) = (Vec::new(), Vec::new(), Vec::new());
        for b in 0..nb {
            let (key, order) = (&river.key[b], &river.order[b]);
            // A folded opponent's hands are all in from the start; a live
            // one's join as the sweep passes them.
            tab.clear();
            if fq {
                tab.set_x(dq);
            }
            if fr {
                tab.set_y(dr);
            }
            let mut i = 0;
            while i < order.len() {
                let s = key[order[i] as usize];
                group.clear();
                let mut j = i;
                while j < order.len() && key[order[j] as usize] == s {
                    let h = order[j] as usize;
                    let (a, c) = (self.c1[h] as usize, self.c2[h] as usize);
                    group.push((h, a, c, rq[h] as f64, rr[h] as f64));
                    j += 1;
                }
                // Below: what the hand sees before its group joins, after
                // q's part of it joins, and after r's part joins.
                q1.clear();
                q1.extend(group.iter().map(|&(_, a, c, _, _)| tab.query(a, c)));
                if !fq {
                    for &(_, a, c, wq, _) in &group {
                        tab.add_x(a, c, wq);
                    }
                }
                qa.clear();
                qa.extend(group.iter().map(|&(_, a, c, _, _)| tab.query(a, c)));
                if !fr {
                    for &(_, a, c, _, wr) in &group {
                        tab.add_y(a, c, wr);
                    }
                }
                // Pairs of tied hands of both opponents (both live only).
                if !fq && !fr {
                    ties.masses(&group, &mut tt);
                }
                for (g, &(h, a, c, _, _)) in group.iter().enumerate() {
                    let q3 = tab.query(a, c);
                    let share = match (fq, fr) {
                        // q out: q's whole range against r weaker or tied.
                        (true, _) => q1[g] + (q3 - q1[g]) / 2.0,
                        // r out: likewise with the roles turned.
                        (_, true) => q1[g] + (qa[g] - q1[g]) / 2.0,
                        (false, false) => {
                            // Weaker against weaker wins the pot, one tie
                            // splits it in two, two ties in three: with
                            // q3 - q1 = (tied q or r) and tt = both tied,
                            // q1 + (q3 - q1 - tt) / 2 + tt / 3.
                            q1[g] + (q3 - q1[g]) / 2.0 - tt[g] / 6.0
                        }
                    };
                    out[h] += win * share;
                }
                i = j;
            }
            if b == 0 {
                for (h, v) in out.iter_mut().enumerate() {
                    let (a, c) = (self.c1[h] as usize, self.c2[h] as usize);
                    *v -= put * tab.query(a, c);
                }
            }
        }
        out.iter().map(|&v| v as f32).collect()
    }

    /// `terminal` the slow way: every hand builds its opponents' weaker and
    /// tied sets afresh.
    #[cfg(test)]
    fn terminal_plain(
        &self,
        node_idx: u32,
        p: usize,
        reach: &[Vec<f32>; NP],
        dense: &[Option<Dense>; NP],
        river: Option<&River>,
    ) -> Vec<f32> {
        let node = &self.tree.nodes[node_idx as usize];
        let (q, r) = others(p);
        let (dq, dr) = (
            dense[q].as_ref().expect("range by card"),
            dense[r].as_ref().expect("range by card"),
        );
        if dq.t == 0.0 || dr.t == 0.0 {
            return vec![0.0; NUM_COMBOS];
        }
        let k_all = same(&reach[q], &reach[r]);
        let base = self.all_mass(dq, dr, k_all);
        let put = self.tree.put(node_idx, p) as f64;
        let live = |s: usize| node.live >> s & 1 != 0;
        if node.kind == KIND_FOLD || !live(p) {
            let gain = if live(p) {
                node.pot_net as f64 - put
            } else {
                -put
            };
            return base.iter().map(|&m| (gain * m) as f32).collect();
        }
        let river = river.expect("river strengths");
        let nb = self.abs.num_boards();
        let win = node.pot_net as f64 / nb as f64;
        let mut out: Vec<f64> = base.iter().map(|&m| -put * m).collect();
        let all = [Sums { t: dq.t, s: dq.s }, Sums { t: dr.t, s: dr.s }];
        let ds = [dq, dr];
        let folded = [!live(q), !live(r)];
        let (rq, rr) = (&reach[q], &reach[r]);
        for b in 0..nb {
            let (key, order) = (&river.key[b], &river.order[b]);
            let mut by_pair = vec![0u32; 52 * 52];
            for x in 0..52u8 {
                for y in 0..x {
                    let k = key[combo_index(x, y)];
                    by_pair[x as usize * 52 + y as usize] = k;
                    by_pair[y as usize * 52 + x as usize] = k;
                }
            }
            let by_pair = &by_pair[..];
            let mut low = [Sums::new(), Sums::new()];
            let mut k_low = 0.0f64;
            let mut i = 0;
            while i < order.len() {
                let s = key[order[i] as usize];
                let mut tie = [Sums::new(), Sums::new()];
                let mut k_tie = 0.0f64;
                let mut j = i;
                while j < order.len() && key[order[j] as usize] == s {
                    let h = order[j] as usize;
                    let (a, c) = (self.c1[h] as usize, self.c2[h] as usize);
                    let (wq, wr) = (rq[h] as f64, rr[h] as f64);
                    tie[0].add(a, c, wq);
                    tie[1].add(a, c, wr);
                    k_tie += wq * wr;
                    j += 1;
                }
                for &h in &order[i..j] {
                    let h = h as usize;
                    let (a, c) = (self.c1[h] as usize, self.c2[h] as usize);
                    // Each opponent's sets: weaker and tied hands when it
                    // is still in, every hand when it has folded.
                    let seen: [[Option<Seen>; 2]; 2] = std::array::from_fn(|o| {
                        if folded[o] {
                            [Some(Seen::new(ds[o], &all[o], a, c, None, |_| true)), None]
                        } else {
                            [
                                (low[o].t != 0.0).then(|| {
                                    Seen::new(ds[o], &low[o], a, c, Some(by_pair), |k| {
                                        k != 0 && k < s
                                    })
                                }),
                                (tie[o].t != 0.0).then(|| {
                                    Seen::new(ds[o], &tie[o], a, c, Some(by_pair), |k| k == s)
                                }),
                            ]
                        }
                    });
                    let mut share = 0.0f64;
                    for x in 0..2 {
                        let Some(sx) = &seen[0][x] else { continue };
                        for y in 0..2 {
                            let Some(sy) = &seen[1][y] else { continue };
                            // Tied opponents split the pot with the hand.
                            let ties =
                                (!folded[0] && x == 1) as usize + (!folded[1] && y == 1) as usize;
                            let k = match (folded[0], folded[1]) {
                                (false, false) if x != y => 0.0,
                                (false, _) => [k_low, k_tie][x],
                                (true, _) => [k_low, k_tie][y],
                            };
                            share += mass(sx, sy, k) / (ties + 1) as f64;
                        }
                    }
                    out[h] += win * share;
                }
                low[0].add_all(&tie[0]);
                low[1].add_all(&tie[1]);
                k_low += k_tie;
                i = j;
            }
        }
        out.iter().map(|&v| v as f32).collect()
    }

    /// Walk the game from the root with every hand in every seat. `only`
    /// limits the work to one seat's values (what a recorder of that seat's
    /// decisions needs); `rng` is used only when cards are sampled.
    pub fn run(
        &self,
        policy: &dyn Policy,
        chance: Chance,
        want_best: bool,
        only: Option<usize>,
        rec: Option<&mut dyn Recorder>,
        rng: &mut Rng,
    ) -> Vals3 {
        let reach = [self.root_reach(), self.root_reach(), self.root_reach()];
        self.run_from(&reach, policy, chance, want_best, only, rec, rng)
    }

    /// As `run`, from any starting ranges.
    #[allow(clippy::too_many_arguments)]
    pub fn run_from(
        &self,
        reach: &[Vec<f32>; NP],
        policy: &dyn Policy,
        chance: Chance,
        want_best: bool,
        only: Option<usize>,
        mut rec: Option<&mut dyn Recorder>,
        rng: &mut Rng,
    ) -> Vals3 {
        let want = std::array::from_fn(|p| only.map_or(true, |s| s == p));
        let cx = Cx {
            policy,
            chance,
            want_best,
            want,
            seed: rng.next_u64(),
        };
        let root = self.abs.root_street as usize;
        let runout: Runout = [[0; 2]; 2];
        let river = (root == 2).then(|| self.river(&runout));
        self.eval(
            &cx,
            &mut rec,
            rng,
            0,
            root,
            reach,
            &runout,
            self.abs.dead,
            river.as_ref(),
        )
    }

    fn zeros(&self, cx: &Cx) -> Vals3 {
        let avg: [Vec<f32>; NP] = std::array::from_fn(|p| {
            if cx.want[p] {
                vec![0.0f32; NUM_COMBOS]
            } else {
                Vec::new()
            }
        });
        let best = self.best_like(cx, &avg);
        Vals3 { avg, best }
    }

    fn best_like(&self, cx: &Cx, avg: &[Vec<f32>; NP]) -> [[Vec<f32>; NP]; 3] {
        if cx.want_best {
            [avg.clone(), avg.clone(), avg.clone()]
        } else {
            Default::default()
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn eval(
        &self,
        cx: &Cx,
        rec: &mut Option<&mut dyn Recorder>,
        rng: &mut Rng,
        node_idx: u32,
        have: usize,
        reach: &[Vec<f32>; NP],
        runout: &Runout,
        used: u64,
        river: Option<&River>,
    ) -> Vals3 {
        let node = &self.tree.nodes[node_idx as usize];
        // A seat's values are zero once either opponent's range is empty.
        let empty: [bool; NP] = std::array::from_fn(|p| all_zero(&reach[p]));
        let alive = |p: usize| {
            let (q, r) = others(p);
            cx.want[p] && !empty[q] && !empty[r]
        };
        if !(0..NP).any(alive) {
            return self.zeros(cx);
        }
        let need = if node.kind == KIND_SHOWDOWN {
            2
        } else {
            node.street as usize
        };
        if node.kind != KIND_FOLD && have < need {
            return self.deal_street(cx, rec, rng, node_idx, have, reach, runout, used);
        }
        if node.kind != KIND_ACTION {
            let dense: [Option<Dense>; NP] = std::array::from_fn(|o| {
                (0..NP)
                    .any(|p| p != o && alive(p))
                    .then(|| self.dense(&reach[o]))
            });
            let avg: [Vec<f32>; NP] = std::array::from_fn(|p| {
                if alive(p) {
                    self.terminal(node_idx, p, reach, &dense, river)
                } else if cx.want[p] {
                    vec![0.0f32; NUM_COMBOS]
                } else {
                    Vec::new()
                }
            });
            let best = self.best_like(cx, &avg);
            return Vals3 { avg, best };
        }
        let actor = node.player as usize;
        let na = node.num_children as usize;
        let street = node.street as usize;
        let mut sigma = vec![0.0f32; na * NUM_COMBOS];
        cx.policy.strategies(
            &At {
                node_idx,
                runout,
                used,
                range: None,
            },
            &mut sigma,
        );
        let mut out = self.zeros(cx);
        if cx.want_best && cx.want[actor] {
            // A reply that starts on a later street plays the mix here.
            for (k, b) in out.best.iter_mut().enumerate() {
                if street >= k {
                    b[actor].fill(f32::NEG_INFINITY);
                }
            }
        }
        let recording = rec.is_some() && cx.want[actor];
        let mut action_vals: Vec<Vec<f32>> = Vec::new();
        let mut child_reach = reach.clone();
        for a in 0..na {
            let sa = &sigma[a * NUM_COMBOS..(a + 1) * NUM_COMBOS];
            let r: Vec<f32> = (0..NUM_COMBOS).map(|h| reach[actor][h] * sa[h]).collect();
            if all_zero(&r) && !recording && !(cx.want_best && cx.want[actor]) {
                // Never played: adds nothing to any seat's value.
                continue;
            }
            child_reach[actor] = r;
            let v = self.eval(
                cx,
                rec,
                rng,
                self.tree.child(node, a),
                have,
                &child_reach,
                runout,
                used,
                river,
            );
            for p in 0..NP {
                if !cx.want[p] {
                    continue;
                }
                if p == actor {
                    for h in 0..NUM_COMBOS {
                        out.avg[p][h] += sa[h] * v.avg[p][h];
                    }
                } else {
                    for h in 0..NUM_COMBOS {
                        out.avg[p][h] += v.avg[p][h];
                    }
                }
                if cx.want_best {
                    for (k, b) in out.best.iter_mut().enumerate() {
                        let vb = &v.best[k][p];
                        if p != actor {
                            for h in 0..NUM_COMBOS {
                                b[p][h] += vb[h];
                            }
                        } else if street >= k {
                            for h in 0..NUM_COMBOS {
                                if vb[h] > b[p][h] {
                                    b[p][h] = vb[h];
                                }
                            }
                        } else {
                            for h in 0..NUM_COMBOS {
                                b[p][h] += sa[h] * vb[h];
                            }
                        }
                    }
                }
            }
            if recording {
                let mut v = v;
                action_vals.push(std::mem::take(&mut v.avg[actor]));
            }
        }
        if recording {
            if let Some(r) = rec.as_deref_mut() {
                let (q, o) = others(actor);
                let opp_mass: Vec<f32> = self
                    .pair_mass(&reach[q], &reach[o])
                    .iter()
                    .map(|&m| m as f32)
                    .collect();
                r.node(&NodeView {
                    node_idx,
                    runout,
                    used,
                    actor,
                    sigma: &sigma,
                    own_reach: &reach[actor],
                    opp_mass: &opp_mass,
                    action_vals: &action_vals,
                    node_val: &out.avg[actor],
                    range: None,
                });
            }
        }
        out
    }

    /// Deal the next street on every board and average over the cards.
    #[allow(clippy::too_many_arguments)]
    fn deal_street(
        &self,
        cx: &Cx,
        rec: &mut Option<&mut dyn Recorder>,
        rng: &mut Rng,
        node_idx: u32,
        have: usize,
        reach: &[Vec<f32>; NP],
        runout: &Runout,
        used: u64,
    ) -> Vals3 {
        let nb = self.abs.num_boards();
        let next = have + 1;
        // Cards left once the three hands are out of the deck.
        let left = (52 - used.count_ones()) as f64 - 6.0;
        let prob = if nb == 1 {
            1.0 / left
        } else {
            1.0 / (left * (left - 1.0))
        };
        let (draws, total) = pick_draws(self.abs, cx.chance, cx.seed, have, runout, used);
        let scale = (prob * total as f64 / draws.len() as f64) as f32;
        let one = |draw: &[Card; 2], rec: &mut Option<&mut dyn Recorder>, rng: &mut Rng| -> Vals3 {
            let mut ro = *runout;
            let mut mask = 0u64;
            for b in 0..nb {
                ro[b][next - 1] = draw[b];
                mask |= 1u64 << draw[b];
            }
            let mut r = reach.clone();
            for h in 0..NUM_COMBOS {
                if self.hits(h, mask) {
                    for p in r.iter_mut() {
                        p[h] = 0.0;
                    }
                }
            }
            let river = (next == 2).then(|| self.river(&ro));
            let solve = next == 2
                && self.river_iters > 0
                && self.tree.nodes[node_idx as usize].kind == KIND_ACTION;
            let mut v = match (solve, river.as_ref()) {
                (true, Some(rv)) => self.solve_river(cx, node_idx, &r, &ro, used | mask, rv),
                _ => self.eval(
                    cx,
                    rec,
                    rng,
                    node_idx,
                    next,
                    &r,
                    &ro,
                    used | mask,
                    river.as_ref(),
                ),
            };
            for h in 0..NUM_COMBOS {
                if self.hits(h, mask) {
                    for p in 0..NP {
                        if cx.want[p] {
                            v.avg[p][h] = 0.0;
                            if cx.want_best {
                                for b in v.best.iter_mut() {
                                    b[p][h] = 0.0;
                                }
                            }
                        }
                    }
                }
            }
            v
        };
        let add = |mut acc: Vals3, v: Vals3| {
            for p in 0..NP {
                if !cx.want[p] {
                    continue;
                }
                for h in 0..NUM_COMBOS {
                    acc.avg[p][h] += v.avg[p][h];
                }
                if cx.want_best {
                    for (a, b) in acc.best.iter_mut().zip(&v.best) {
                        for h in 0..NUM_COMBOS {
                            a[p][h] += b[p][h];
                        }
                    }
                }
            }
            acc
        };
        // The first cards dealt fan out over the threads, unless a recorder
        // is listening (it takes the decisions in order). So do river cards
        // whose betting is solved on the spot: no decision below them is
        // shown to the recorder.
        let solved = next == 2 && self.river_iters > 0;
        let mut sum = if (have == self.abs.root_street as usize && rec.is_none()) || solved {
            let seeds: Vec<u64> = draws.iter().map(|_| rng.next_u64()).collect();
            draws
                .par_iter()
                .zip(seeds.par_iter())
                .map(|(d, &seed)| one(d, &mut None, &mut Rng::new(seed)))
                .reduce(|| self.zeros(cx), add)
        } else {
            let mut acc = self.zeros(cx);
            for d in &draws {
                acc = add(acc, one(d, rec, rng));
            }
            acc
        };
        for p in 0..NP {
            sum.avg[p].iter_mut().for_each(|x| *x *= scale);
            for b in sum.best.iter_mut() {
                b[p].iter_mut().for_each(|x| *x *= scale);
            }
        }
        sum
    }

    /// Solve the river betting that starts at `node_idx` for the ranges
    /// that arrive there, and return what every hand earns in the solution
    /// (and, when asked, with a perfect reply to it).
    fn solve_river(
        &self,
        cx: &Cx,
        node_idx: u32,
        reach: &[Vec<f32>; NP],
        runout: &Runout,
        used: u64,
        river: &River,
    ) -> Vals3 {
        let mut tabs = std::collections::HashMap::new();
        // How often a hand takes each line of the river betting itself,
        // whether or not it is in the range that arrives: so hands outside
        // the range get a worked-out strategy too, and a fair value.
        let valid: Vec<f32> = (0..NUM_COMBOS)
            .map(|h| if self.hits(h, used) { 0.0 } else { 1.0 })
            .collect();
        let sub = [valid.clone(), valid.clone(), valid];
        for t in 1..=self.river_iters {
            self.river_round(&mut tabs, t, node_idx, reach, &sub, river, [false; NP]);
        }
        let rows = tabs
            .into_iter()
            .map(|(k, tab)| {
                let na = tab.sum.len() / NUM_COMBOS;
                let mut row = vec![1.0 / na as f32; tab.sum.len()];
                for h in 0..NUM_COMBOS {
                    let total: f32 = (0..na).map(|a| tab.sum[a * NUM_COMBOS + h]).sum();
                    if total > 0.0 {
                        for a in 0..na {
                            row[a * NUM_COMBOS + h] = tab.sum[a * NUM_COMBOS + h] / total;
                        }
                    }
                }
                (k, row)
            })
            .collect();
        let play = RiverPlay {
            tree: self.tree,
            rows,
        };
        let local = Cx {
            policy: &play,
            chance: Chance::All,
            want_best: cx.want_best,
            want: cx.want,
            seed: 0,
        };
        self.eval(
            &local,
            &mut None,
            &mut Rng::new(0),
            node_idx,
            2,
            reach,
            runout,
            used,
            Some(river),
        )
    }

    /// One round of a river solve (regrets and average discounted as in
    /// `range`: round t's positive regrets by t^1.5 / (t^1.5 + 1), negative
    /// ones halved, the average by (t / (t + 1))^2). Returns the values of
    /// the seats in `acted`, those that made a decision on the way here in
    /// this river's betting: only their decisions above use them. The other
    /// seats' vectors are empty.
    #[allow(clippy::too_many_arguments)]
    fn river_round(
        &self,
        tabs: &mut std::collections::HashMap<u32, RiverNode>,
        t: u32,
        node_idx: u32,
        reach: &[Vec<f32>; NP],
        sub: &[Vec<f32>; NP],
        river: &River,
        acted: [bool; NP],
    ) -> [Vec<f32>; NP] {
        let node = &self.tree.nodes[node_idx as usize];
        let empty: [bool; NP] = std::array::from_fn(|p| all_zero(&reach[p]));
        // A seat's values are zero once either opponent's range is empty.
        let alive = |p: usize| {
            let (q, r) = others(p);
            !empty[q] && !empty[r]
        };
        let zeros = |on: [bool; NP]| -> [Vec<f32>; NP] {
            std::array::from_fn(|p| {
                if on[p] {
                    vec![0.0f32; NUM_COMBOS]
                } else {
                    Vec::new()
                }
            })
        };
        if !(0..NP).any(alive) {
            return zeros(acted);
        }
        if node.kind != KIND_ACTION {
            let wanted = |p: usize| acted[p] && alive(p);
            let dense: [Option<Dense>; NP] = std::array::from_fn(|o| {
                (0..NP)
                    .any(|p| p != o && wanted(p))
                    .then(|| self.dense(&reach[o]))
            });
            return std::array::from_fn(|p| {
                if wanted(p) {
                    self.terminal(node_idx, p, reach, &dense, Some(river))
                } else if acted[p] {
                    vec![0.0f32; NUM_COMBOS]
                } else {
                    Vec::new()
                }
            });
        }
        let actor = node.player as usize;
        let na = node.num_children as usize;
        let mut tab = tabs.remove(&node_idx).unwrap_or_else(|| RiverNode {
            regret: vec![0.0; na * NUM_COMBOS],
            sum: vec![0.0; na * NUM_COMBOS],
        });
        let mut sigma = vec![1.0 / na as f32; na * NUM_COMBOS];
        for h in 0..NUM_COMBOS {
            let total: f32 = (0..na)
                .map(|a| tab.regret[a * NUM_COMBOS + h].max(0.0))
                .sum();
            if total > 0.0 {
                for a in 0..na {
                    sigma[a * NUM_COMBOS + h] = tab.regret[a * NUM_COMBOS + h].max(0.0) / total;
                }
            }
        }
        let mut below = acted;
        below[actor] = true;
        let mut out = zeros(below);
        let mut action_vals: Vec<Vec<f32>> = Vec::with_capacity(na);
        let mut child_reach = reach.clone();
        let mut child_sub = sub.clone();
        for a in 0..na {
            let sa = &sigma[a * NUM_COMBOS..(a + 1) * NUM_COMBOS];
            child_reach[actor] = (0..NUM_COMBOS).map(|h| reach[actor][h] * sa[h]).collect();
            child_sub[actor] = (0..NUM_COMBOS).map(|h| sub[actor][h] * sa[h]).collect();
            let mut v = self.river_round(
                tabs,
                t,
                self.tree.child(node, a),
                &child_reach,
                &child_sub,
                river,
                below,
            );
            for p in 0..NP {
                if p == actor {
                    for h in 0..NUM_COMBOS {
                        out[p][h] += sa[h] * v[p][h];
                    }
                } else if acted[p] {
                    for h in 0..NUM_COMBOS {
                        out[p][h] += v[p][h];
                    }
                }
            }
            action_vals.push(std::mem::take(&mut v[actor]));
        }
        let tf = (t as f32).powf(1.5);
        let (pos, avg) = (tf / (tf + 1.0), (t as f32 / (t as f32 + 1.0)).powi(2));
        for a in 0..na {
            for h in 0..NUM_COMBOS {
                let i = a * NUM_COMBOS + h;
                let r = tab.regret[i] + action_vals[a][h] - out[actor][h];
                tab.regret[i] = r * if r > 0.0 { pos } else { 0.5 };
                tab.sum[i] = (tab.sum[i] + sub[actor][h] * sigma[i]) * avg;
            }
        }
        tabs.insert(node_idx, tab);
        if !acted[actor] {
            out[actor] = Vec::new();
        }
        out
    }
}

/// The likelihood of the same two cards being in both ranges.
fn same(reach_q: &[f32], reach_r: &[f32]) -> f64 {
    (0..NUM_COMBOS)
        .map(|h| reach_q[h] as f64 * reach_r[h] as f64)
        .sum()
}

#[cfg(test)]
mod table_tests {
    use super::*;
    use crate::bombpot::abstraction::AbsConfig;
    use crate::cards::parse_cards;
    use crate::tree::parse_sizes;

    /// The running tables give the same showdown and fold values as the
    /// slow sets, for full uneven ranges with some hands left out, at every
    /// end of a river game, single and double board.
    #[test]
    fn running_tables_match_the_slow_sets() {
        for (boards, seed) in [
            (&["AsKd7c4h2s"][..], 1u64),
            (&["AsKsQsJsTs"][..], 2),
            (&["8s8d8c3h3s"][..], 3),
            (&["AsKd7c4h2s", "QhJh9d6c3c"][..], 4),
        ] {
            let cards: Vec<Vec<Card>> = boards.iter().map(|b| parse_cards(b).unwrap()).collect();
            let abs = Abstraction::new(&cards, &AbsConfig::default()).unwrap();
            let cfg = BpTreeConfig::uniform(
                3,
                2.0,
                20.0,
                &parse_sizes("66").unwrap(),
                &parse_sizes("100").unwrap(),
            );
            let tree = BpTreeBuilder::build(&cfg, abs.root_street, 1_000_000).unwrap();
            let w = Walker3::new(&tree, &abs).unwrap();
            let mut rng = Rng::new(seed);
            let reach: [Vec<f32>; NP] = std::array::from_fn(|_| {
                let mut v = w.root_reach();
                for x in v.iter_mut() {
                    if *x != 0.0 {
                        *x = if rng.below(6) == 0 { 0.0 } else { rng.f32() };
                    }
                }
                v
            });
            let dense: [Option<Dense>; NP] = std::array::from_fn(|o| Some(w.dense(&reach[o])));
            let river = w.river(&[[0; 2]; 2]);
            let (mut ends, mut fast_s, mut slow_s) = (0, 0.0f64, 0.0f64);
            for (i, node) in tree.nodes.iter().enumerate() {
                if node.kind == KIND_ACTION {
                    continue;
                }
                for p in 0..NP {
                    let t0 = std::time::Instant::now();
                    let fast = w.terminal(i as u32, p, &reach, &dense, Some(&river));
                    let t1 = std::time::Instant::now();
                    let slow = w.terminal_plain(i as u32, p, &reach, &dense, Some(&river));
                    let t2 = std::time::Instant::now();
                    if node.kind == KIND_SHOWDOWN {
                        fast_s += (t1 - t0).as_secs_f64();
                        slow_s += (t2 - t1).as_secs_f64();
                    }
                    let scale = slow.iter().fold(1e-9f32, |m, v| m.max(v.abs()));
                    for h in 0..NUM_COMBOS {
                        assert!(
                            (fast[h] - slow[h]).abs() <= 1e-5 * scale,
                            "{boards:?} node {i} seat {p} hand {h}: {} against {}",
                            fast[h],
                            slow[h]
                        );
                    }
                    ends += 1;
                }
            }
            eprintln!(
                "{boards:?}: {ends} ends agree; showdowns {:.1} ms running tables, {:.1} ms slow sets",
                fast_s * 1e3,
                slow_s * 1e3
            );
        }
    }
}
