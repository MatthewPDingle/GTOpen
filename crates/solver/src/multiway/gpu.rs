//! CUDA three-player CFR: level-synchronous sweeps over the public tree
//! with the arenas resident in VRAM.
//!
//! Suit isomorphism: when a suit swap leaves the board and all three ranges
//! as they are, only one card of every group of equivalent turn or river
//! cards is swept (as the CPU solver does). The branches left out are not in
//! the arenas, reaches or work lists; chance nodes read their values from the
//! twin card's branch with the hands' suits swapped (`mw_up_chance_iso`), and
//! `MwSolver::ensure_symmetric` fills them in after a download. Boards without
//! such a swap run exactly the full tree.
//!
//! One iteration is three traversals. Before traversal p only the player
//! updated last, (p + 2) % 3, needs its reach recomputed; the up sweep then
//! evaluates terminals, chance averages and action nodes level by level.
//! Each traversal is captured into a CUDA graph after the first iteration.
//!
//! Large trees: the arenas can be stored compressed on the device (i16
//! regrets, u16 strategy sums, per-node scales, as in `Storage::Compressed`),
//! and the subtrees below the first chance layer (turn cards for a flop
//! root, river cards for a turn root) can be swept in groups that share one
//! scratch region for reaches and values. Only the root part's reaches and
//! the group roots' values stay resident.
//!
//! Spots too large even for that: with [`SmallNumbers`] the reaches take 16
//! bits instead of 32 and the river's numbers 8 or 16 (kernels.cu compiled
//! with `SMALL_NUMBERS`). Only the app asks for it, and it runs only when
//! nothing above fits.

use std::{collections::HashMap, sync::Arc};

use cudarc::driver::{
    sys, CudaContext, CudaFunction, CudaGraph, CudaModule, CudaSlice, CudaStream, DevicePtr,
    DeviceRepr, LaunchConfig, PushKernelArg, ValidAsZeroBits,
};

use rayon::prelude::*;

use super::{
    game::MwSpot,
    solver::{Dealt, MwProgress, MwSolver},
    tree::{others, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, NP},
};
use crate::{
    cfr::{Algorithm, Discounts},
    gpu::{small, RiverMode},
    store::{Storage, Store},
    tree::SENTINEL,
};

const BLOCK: u32 = 128;
/// VRAM left free for the driver, graphs and fragmentation.
const HEADROOM: u64 = 512 << 20;
/// Most actions a node may have on compressed arenas (kernel register array).
const MAX_ACTIONS_Q: usize = 16;

/// kernels.cu for solves in small numbers.
const SMALL_KERNELS: &str = concat!("#define SMALL_NUMBERS 1\n", include_str!("kernels.cu"));

fn e(err: impl std::fmt::Debug) -> String {
    format!("cuda: {err:?}")
}

/// Pushes every argument (bound to a local so it outlives the launch) and
/// launches `$f` on `$stream`.
macro_rules! launch {
    ($stream:expr, $f:expr, $cfg:expr, [$($a:expr),* $(,)?]) => {
        launch!($stream, $f, $cfg, [$($a),*], &[])
    };
    // `$more`: 64-bit arguments after those, for a solve in small numbers.
    ($stream:expr, $f:expr, $cfg:expr, [$($a:expr),* $(,)?], $more:expr) => {{
        let mut b = $stream.launch_builder($f);
        $( let v = $a; b.arg(&v); )*
        let more: &[u64] = $more;
        for v in more { b.arg(v); }
        unsafe { b.launch($cfg) }.map(|_| ()).map_err(e)
    }};
}

#[derive(Clone, Copy, Default, Debug)]
struct Span {
    start: i32,
    count: i32,
}

#[derive(Clone, Copy, Default, Debug)]
struct LevelSpans {
    action: Span,
    chance: Span,
    edge: Span,
    fold: Span,
    show: Span,
}

/// One level-synchronous sweep: the root part, or one group of subtrees
/// below the first chance layer (entered through `entry` chance edges).
#[derive(Clone, Default, Debug)]
struct Sweep {
    levels: Vec<LevelSpans>,
    entry: Span,
}

/// Mapping from a clustered representative turn/river subtree back to one of
/// its folded non-representative sibling subtrees (used on `to_cpu` / warm-start).
#[derive(Clone, Copy, Debug)]
struct MwRiverClusterCopy {
    src_child: u32,
    dst_child: u32,
    src_dealt: Dealt,
    dst_dealt: Dealt,
}

/// Agglomerative medoid-delta clustering + k-medoids refinement + suit-balanced
/// medoid selection from a precomputed symmetric pairwise distance matrix.
fn medoid_cluster_from_dist_mw(
    valid_cards: &[u8],
    dist: &[f32],
    max_clusters: usize,
    out: &mut [u8; 52],
) {
    use crate::cards::suit;
    let m = valid_cards.len();
    let medoid_cost = |members: &[usize]| -> (usize, f32) {
        let mut best_cand = members[0];
        let mut best_cost = f32::INFINITY;
        for &cand in members {
            let row = &dist[cand * m..(cand + 1) * m];
            let mut csum = 0.0f32;
            for &x in members {
                csum += row[x];
            }
            if csum < best_cost {
                best_cost = csum;
                best_cand = cand;
            }
        }
        (best_cand, best_cost)
    };

    let mut clusters: Vec<Vec<usize>> = (0..m).map(|i| vec![i]).collect();
    let mut cl_cost: Vec<f32> = vec![0.0; m];
    let mut scratch: Vec<usize> = Vec::with_capacity(m);

    while clusters.len() > max_clusters {
        let mut best_pair = (0usize, 1usize);
        let mut best_obj = f32::INFINITY;
        let mut best_merged_cost = 0.0f32;
        for i in 0..clusters.len() {
            for j in (i + 1)..clusters.len() {
                scratch.clear();
                scratch.extend_from_slice(&clusters[i]);
                scratch.extend_from_slice(&clusters[j]);
                let (_, mcost) = medoid_cost(&scratch);
                let delta = mcost - cl_cost[i] - cl_cost[j];
                let obj = delta + 1e-4 * (clusters[i].len() + clusters[j].len()) as f32;
                if obj < best_obj {
                    best_obj = obj;
                    best_pair = (i, j);
                    best_merged_cost = mcost;
                }
            }
        }
        let (i, j) = best_pair;
        let other = clusters.remove(j);
        cl_cost.remove(j);
        clusters[i].extend_from_slice(&other);
        cl_cost[i] = best_merged_cost;
    }

    let mut medoids: Vec<usize> = clusters.iter().map(|cl| medoid_cost(cl).0).collect();
    let k = medoids.len();
    let mut assign = vec![0usize; m];
    for (ci, cl) in clusters.iter().enumerate() {
        for &x in cl {
            assign[x] = ci;
        }
    }
    for _ in 0..4 {
        let mut changed = false;
        let mut cur_w = vec![0usize; k];
        let mut new_clusters: Vec<Vec<usize>> = vec![Vec::new(); k];
        for (ci, &med) in medoids.iter().enumerate() {
            new_clusters[ci].push(med);
            cur_w[ci] += 1;
        }
        for x in 0..m {
            if let Some(ci) = medoids.iter().position(|&med| med == x) {
                if assign[x] != ci {
                    assign[x] = ci;
                    changed = true;
                }
                continue;
            }
            let mut best_c = 0usize;
            let mut best_d = f32::INFINITY;
            for (ci, &med) in medoids.iter().enumerate() {
                let d = dist[x * m + med];
                if d + 1e-5 < best_d || ((d - best_d).abs() <= 1e-5 && cur_w[ci] < cur_w[best_c]) {
                    best_d = d;
                    best_c = ci;
                }
            }
            new_clusters[best_c].push(x);
            cur_w[best_c] += 1;
            if assign[x] != best_c {
                assign[x] = best_c;
                changed = true;
            }
        }
        for ci in 0..k {
            if !new_clusters[ci].is_empty() {
                let (new_med, _) = medoid_cost(&new_clusters[ci]);
                if new_med != medoids[ci] {
                    medoids[ci] = new_med;
                    changed = true;
                }
            }
        }
        clusters = new_clusters;
        if !changed {
            break;
        }
    }

    clusters.sort_by(|a, b| b.len().cmp(&a.len()));
    let mut suit_weight = [0usize; 4];
    for cl in &clusters {
        if cl.is_empty() {
            continue;
        }
        let (_, min_c) = medoid_cost(cl);
        let mut best_rep = valid_cards[cl[0]];
        let mut best_key = (usize::MAX, u8::MAX);
        for &cand in cl {
            let row = &dist[cand * m..(cand + 1) * m];
            let csum: f32 = cl.iter().map(|&x| row[x]).sum();
            if csum <= min_c + 1e-4 {
                let card = valid_cards[cand];
                let s = suit(card);
                let key = (suit_weight[s as usize], s);
                if key < best_key {
                    best_key = key;
                    best_rep = card;
                }
            }
        }
        suit_weight[suit(best_rep) as usize] += cl.len();
        for &x in cl {
            out[valid_cards[x] as usize] = best_rep;
        }
    }
}

/// Group valid river cards at a turn-to-river chance node into at most
/// `max_clusters` clusters using Earth Mover's Distance + hand L1 distance.
fn cluster_river_reps_emd_mw(
    spot: &MwSpot,
    dealt: &Dealt,
    valid_cards: &[u8],
    max_clusters: usize,
    out: &mut [u8; 52],
) {
    for &c in valid_cards {
        out[c as usize] = c;
    }
    let m = valid_cards.len();
    if max_clusters == 0 || m <= max_clusters {
        return;
    }

    const BINS: usize = 32;
    let nh: [usize; NP] = std::array::from_fn(|p| spot.hands[p].len());
    let mut eq: [Vec<f32>; NP] = std::array::from_fn(|p| vec![-1.0f32; m * nh[p]]);
    let mut cdf: [Vec<f32>; NP] = std::array::from_fn(|_| vec![0.0f32; m * BINS]);

    for (idx, &c) in valid_cards.iter().enumerate() {
        let d5 = dealt.push(c);
        let eval = spot.river.get(d5.as_slice());
        for p in 0..NP {
            let my_s = &eval.sorted[p];
            let my_w = &spot.weights[p];
            let my_eq = super::solver::river_equity_3p(eval, &spot.weights, p);
            let eq_row = &mut eq[p][idx * nh[p]..(idx + 1) * nh[p]];
            let mut hist = [0.0f32; BINS];
            let mut total_my_w = 0.0f32;
            for (pos, &(_, h_u16)) in my_s.iter().enumerate() {
                let e = my_eq[pos];
                let h = h_u16 as usize;
                eq_row[h] = e;
                let w = my_w[h];
                if w > 0.0 {
                    let b = ((e * BINS as f32) as usize).min(BINS - 1);
                    hist[b] += w;
                    total_my_w += w;
                }
            }
            let cdf_row = &mut cdf[p][idx * BINS..(idx + 1) * BINS];
            if total_my_w > 0.0 {
                let inv_my = 1.0 / total_my_w;
                let mut acc = 0.0f32;
                for b in 0..BINS {
                    acc += hist[b] * inv_my;
                    cdf_row[b] = acc;
                }
            }
        }
    }

    let mut dist = vec![0.0f32; m * m];
    let inv_bins = 1.0 / BINS as f32;
    let inv_np = 1.0 / NP as f32;
    for a in 0..m {
        for b in (a + 1)..m {
            let mut emd1 = 0.0f32;
            let mut hand_l1 = 0.0f32;
            for p in 0..NP {
                let ca = &cdf[p][a * BINS..(a + 1) * BINS];
                let cb = &cdf[p][b * BINS..(b + 1) * BINS];
                let mut d_cdf = 0.0f32;
                for bin in 0..BINS {
                    d_cdf += (ca[bin] - cb[bin]).abs();
                }
                emd1 += d_cdf * inv_bins;

                let ea = &eq[p][a * nh[p]..(a + 1) * nh[p]];
                let eb = &eq[p][b * nh[p]..(b + 1) * nh[p]];
                let wp = &spot.weights[p];
                let mut num = 0.0f32;
                let mut den = 0.0f32;
                for i in 0..nh[p] {
                    let va = ea[i];
                    let vb = eb[i];
                    if va >= 0.0 && vb >= 0.0 {
                        let w = wp[i];
                        num += w * (va - vb).abs();
                        den += w;
                    }
                }
                if den > 0.0 {
                    hand_l1 += num / den;
                }
            }
            let d = 0.5 * inv_np * (hand_l1 + emd1);
            dist[a * m + b] = d;
            dist[b * m + a] = d;
        }
    }

    medoid_cluster_from_dist_mw(valid_cards, &dist, max_clusters, out);
}

/// Potential-aware EMD clustering of flop-to-turn chance cards on a 3-player
/// flop root (`root_street == 0`).
fn cluster_turn_reps_emd_mw(
    spot: &MwSpot,
    valid_cards: &[u8],
    max_clusters: usize,
    out: &mut [u8; 52],
) {
    use rayon::prelude::*;
    for &c in valid_cards {
        out[c as usize] = c;
    }
    let m = valid_cards.len();
    if max_clusters == 0 || m <= max_clusters {
        return;
    }

    const BINS: usize = 32;
    let nh: [usize; NP] = std::array::from_fn(|p| spot.hands[p].len());
    let mut pairs: Vec<(usize, usize)> = Vec::with_capacity(m * (m - 1) / 2);
    for a in 0..m {
        for b in (a + 1)..m {
            pairs.push((a, b));
        }
    }

    let pair_stats: Vec<(usize, usize, [[f32; BINS]; NP], [Vec<(u16, f32)>; NP])> = pairs
        .par_iter()
        .map(|&(a, b)| {
            let ca = valid_cards[a];
            let cb = valid_cards[b];
            let d5 = Dealt {
                cards: [ca, cb],
                len: 2,
            };
            let eval = spot.river.get(d5.as_slice());
            let mut cdfs = [[0.0f32; BINS]; NP];
            let mut eqs: [Vec<(u16, f32)>; NP] = Default::default();
            for p in 0..NP {
                let my_s = &eval.sorted[p];
                let my_w = &spot.weights[p];
                let my_eq = super::solver::river_equity_3p(eval, &spot.weights, p);
                let mut hist = [0.0f32; BINS];
                let mut total_my_w = 0.0f32;
                let mut list = Vec::with_capacity(my_s.len());
                for (pos, &(_, h_u16)) in my_s.iter().enumerate() {
                    let e = my_eq[pos];
                    list.push((h_u16, e));
                    let w = my_w[h_u16 as usize];
                    if w > 0.0 {
                        let bin = ((e * BINS as f32) as usize).min(BINS - 1);
                        hist[bin] += w;
                        total_my_w += w;
                    }
                }
                if total_my_w > 0.0 {
                    let inv_my = 1.0 / total_my_w;
                    let mut acc = 0.0f32;
                    for bin in 0..BINS {
                        acc += hist[bin] * inv_my;
                        cdfs[p][bin] = acc;
                    }
                }
                eqs[p] = list;
            }
            (a, b, cdfs, eqs)
        })
        .collect();

    let mut eq_sum: [Vec<f32>; NP] = std::array::from_fn(|p| vec![0.0f32; m * nh[p]]);
    let mut eq_sq_sum: [Vec<f32>; NP] = std::array::from_fn(|p| vec![0.0f32; m * nh[p]]);
    let mut eq_cnt: [Vec<u16>; NP] = std::array::from_fn(|p| vec![0u16; m * nh[p]]);
    let mut cdf_sum: [Vec<f32>; NP] = std::array::from_fn(|_| vec![0.0f32; m * BINS]);
    let mut cdf_cnt = vec![0u32; m];

    for (a, b, cdfs, eqs) in pair_stats {
        cdf_cnt[a] += 1;
        cdf_cnt[b] += 1;
        for p in 0..NP {
            let ca_row = &mut cdf_sum[p][a * BINS..(a + 1) * BINS];
            for bin in 0..BINS {
                ca_row[bin] += cdfs[p][bin];
            }
            let cb_row = &mut cdf_sum[p][b * BINS..(b + 1) * BINS];
            for bin in 0..BINS {
                cb_row[bin] += cdfs[p][bin];
            }
            let a_off = a * nh[p];
            let b_off = b * nh[p];
            for &(h_u16, e) in &eqs[p] {
                let h = h_u16 as usize;
                let e2 = e * e;
                eq_sum[p][a_off + h] += e;
                eq_sq_sum[p][a_off + h] += e2;
                eq_cnt[p][a_off + h] += 1;
                eq_sum[p][b_off + h] += e;
                eq_sq_sum[p][b_off + h] += e2;
                eq_cnt[p][b_off + h] += 1;
            }
        }
    }

    let mut eq: [Vec<f32>; NP] = std::array::from_fn(|p| vec![-1.0f32; m * nh[p]]);
    let mut std_eq: [Vec<f32>; NP] = std::array::from_fn(|p| vec![-1.0f32; m * nh[p]]);
    let mut cdf: [Vec<f32>; NP] = std::array::from_fn(|_| vec![0.0f32; m * BINS]);
    let mut cdf_std: [Vec<f32>; NP] = std::array::from_fn(|_| vec![0.0f32; m * BINS]);
    for idx in 0..m {
        let t_bit = 1u64 << valid_cards[idx];
        let inv_r = if cdf_cnt[idx] > 0 {
            1.0 / cdf_cnt[idx] as f32
        } else {
            0.0
        };
        for p in 0..NP {
            let cr = &mut cdf[p][idx * BINS..(idx + 1) * BINS];
            let cs = &cdf_sum[p][idx * BINS..(idx + 1) * BINS];
            for bin in 0..BINS {
                cr[bin] = cs[bin] * inv_r;
            }
            let off = idx * nh[p];
            let wp = &spot.weights[p];
            let mut shist = [0.0f32; BINS];
            let mut stot_w = 0.0f32;
            for h in 0..nh[p] {
                let cnt = eq_cnt[p][off + h];
                if (spot.hands[p][h].mask & t_bit) == 0 && cnt > 0 {
                    let inv_c = 1.0 / cnt as f32;
                    let mu = eq_sum[p][off + h] * inv_c;
                    let var = (eq_sq_sum[p][off + h] * inv_c - mu * mu).max(0.0);
                    let sd = var.sqrt();
                    eq[p][off + h] = mu;
                    std_eq[p][off + h] = sd;
                    let w = wp[h];
                    if w > 0.0 {
                        let bin = ((sd * 2.0 * BINS as f32) as usize).min(BINS - 1);
                        shist[bin] += w;
                        stot_w += w;
                    }
                }
            }
            if stot_w > 0.0 {
                let inv_w = 1.0 / stot_w;
                let mut acc = 0.0f32;
                let sr = &mut cdf_std[p][idx * BINS..(idx + 1) * BINS];
                for bin in 0..BINS {
                    acc += shist[bin] * inv_w;
                    sr[bin] = acc;
                }
            }
        }
    }

    let mut dist = vec![0.0f32; m * m];
    let inv_bins = 1.0 / BINS as f32;
    let inv_np = 1.0 / NP as f32;
    for a in 0..m {
        for b in (a + 1)..m {
            let mut emd_eq = 0.0f32;
            let mut emd_std = 0.0f32;
            let mut hand_mu_l1 = 0.0f32;
            let mut hand_std_l1 = 0.0f32;
            for p in 0..NP {
                let ca = &cdf[p][a * BINS..(a + 1) * BINS];
                let cb = &cdf[p][b * BINS..(b + 1) * BINS];
                let sa = &cdf_std[p][a * BINS..(a + 1) * BINS];
                let sb = &cdf_std[p][b * BINS..(b + 1) * BINS];
                let mut d_cdf = 0.0f32;
                let mut d_scdf = 0.0f32;
                for bin in 0..BINS {
                    d_cdf += (ca[bin] - cb[bin]).abs();
                    d_scdf += (sa[bin] - sb[bin]).abs();
                }
                emd_eq += d_cdf * inv_bins;
                emd_std += d_scdf * inv_bins;

                let ea = &eq[p][a * nh[p]..(a + 1) * nh[p]];
                let eb = &eq[p][b * nh[p]..(b + 1) * nh[p]];
                let sda = &std_eq[p][a * nh[p]..(a + 1) * nh[p]];
                let sdb = &std_eq[p][b * nh[p]..(b + 1) * nh[p]];
                let wp = &spot.weights[p];
                let mut num_mu = 0.0f32;
                let mut num_sd = 0.0f32;
                let mut den = 0.0f32;
                for i in 0..nh[p] {
                    let va = ea[i];
                    let vb = eb[i];
                    if va >= 0.0 && vb >= 0.0 {
                        let w = wp[i];
                        num_mu += w * (va - vb).abs();
                        num_sd += w * 2.0 * (sda[i] - sdb[i]).abs();
                        den += w;
                    }
                }
                if den > 0.0 {
                    let inv_d = 1.0 / den;
                    hand_mu_l1 += num_mu * inv_d;
                    hand_std_l1 += num_sd * inv_d;
                }
            }
            let d =
                inv_np * (0.35 * hand_mu_l1 + 0.25 * hand_std_l1 + 0.25 * emd_eq + 0.15 * emd_std);
            dist[a * m + b] = d;
            dist[b * m + a] = d;
        }
    }

    medoid_cluster_from_dist_mw(valid_cards, &dist, max_clusters, out);
}

/// Tree structure shared by every grouping choice.
struct Layout {
    order: Vec<u32>,
    /// 0 = root part, 1 + c = below first-layer card c.
    seg: Vec<u8>,
    /// Level within the node's segment (group roots are level 0).
    level: Vec<u32>,
    dealt: Vec<Dealt>,
    /// Reach slots per player and level widths of the root part.
    root_slots: [usize; NP],
    root_width: Vec<u32>,
    /// Per first-layer card: reach slots per player and level widths
    /// (level 0, the group roots, excluded: their values are resident).
    card_slots: Vec<[usize; NP]>,
    card_width: Vec<Vec<u32>>,
    num_roots: usize,
    /// Suit isomorphism (None when every branch is swept or clustering is active).
    twins: Option<Twins>,
    /// Clustered children table & per-slot weights when EMD turn/river clustering is active.
    clustered_children: Option<(Vec<u32>, Vec<u8>)>,
    /// Non-representative turn/river branches folded by EMD clustering.
    turn_cluster_copies: Vec<MwRiverClusterCopy>,
    river_cluster_copies: Vec<MwRiverClusterCopy>,
    /// Arena offset of every swept action node, and entries per player: the
    /// tree's own offsets with the branches left out squeezed out.
    data_offset: Vec<u64>,
    data_size: [u64; NP],
}

/// Chance children under suit isomorphism, parallel to `MwTree::children`.
struct Twins {
    /// The tree's children, with a card's twin branch in place of its own
    /// where that is not swept.
    children: Vec<u32>,
    /// Suit permutation taking the card onto its twin (0 = itself).
    perm: Vec<u8>,
}

/// A stretch of a player's arena that lies in one piece both on the device
/// and in the full tree.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    dev: usize,
    host: usize,
    len: usize,
}

impl Layout {
    fn build(
        spot: &MwSpot,
        use_iso: bool,
        turn_clusters: Option<usize>,
        river_clusters: Option<usize>,
    ) -> Result<Layout, String> {
        let tree = &spot.tree;
        let nn = tree.nodes.len();
        let tc = turn_clusters.filter(|&k| k > 0);
        let rc = river_clusters.filter(|&k| k > 0);
        // When EMD clustering is active, cluster all valid cards directly
        // (suit-iso twins have 0 EMD distance and merge naturally into the
        // same medoid cluster; Stage-2 unclustered refinement runs with full
        // suit-iso `Twins`).
        let iso_enabled = use_iso && tc.is_none() && rc.is_none() && spot.suit_perms.len() > 1;
        let mut twins = iso_enabled.then(|| Twins {
            children: tree.children.clone(),
            perm: vec![0u8; tree.children.len()],
        });
        let mut seg = vec![0u8; nn];
        let mut level = vec![u32::MAX; nn];
        let mut dealt = vec![Dealt::default(); nn];
        let mut order: Vec<u32> = Vec::with_capacity(nn);
        level[0] = 0;
        order.push(0);
        let mut head = 0;
        let mut root_slots = [1usize; NP];
        let mut card_slots = vec![[0usize; NP]; 52];
        let mut num_roots = 0;
        let mut kids: Vec<(usize, Option<u8>)> = Vec::new();
        let mut valid_cards: Vec<u8> = Vec::with_capacity(52);
        let mut clustered_children: Option<(Vec<u32>, Vec<u8>)> = None;
        let mut turn_cluster_cache: Option<[u8; 52]> = None;
        let mut river_cluster_cache: HashMap<(u8, u8), [u8; 52]> = HashMap::new();
        let mut turn_cluster_copies: Vec<MwRiverClusterCopy> = Vec::new();
        let mut river_cluster_copies: Vec<MwRiverClusterCopy> = Vec::new();
        while head < order.len() {
            let n = order[head] as usize;
            head += 1;
            let node = &tree.nodes[n];
            kids.clear();
            match node.kind {
                KIND_ACTION => kids.extend(
                    (0..node.num_children as usize).map(|a| (tree.child(node, a) as usize, None)),
                ),
                KIND_CHANCE => {
                    let cs = node.children_start as usize;
                    if twins.is_some() {
                        let valid = spot.perms_fixing(dealt[n].as_slice());
                        for c in 0..52u8 {
                            let ch = tree.children[cs + c as usize];
                            if ch == SENTINEL {
                                continue;
                            }
                            let (rep, k) = spot.card_rep(c, &valid);
                            if rep == c {
                                kids.push((ch as usize, Some(c)));
                            } else if let Some(t) = &mut twins {
                                t.children[cs + c as usize] = tree.children[cs + rep as usize];
                                t.perm[cs + c as usize] = k as u8;
                            }
                        }
                    } else {
                        valid_cards.clear();
                        for c in 0..52u8 {
                            if tree.children[cs + c as usize] != SENTINEL {
                                valid_cards.push(c);
                            }
                        }
                        let first_is_action = !valid_cards.is_empty()
                            && tree.nodes[tree.children[cs + valid_cards[0] as usize] as usize]
                                .kind
                                == KIND_ACTION;
                        let do_turn_cluster = tc.is_some_and(|max_k| {
                            node.street == 1
                                && tree.root_street == 0
                                && valid_cards.len() > max_k
                                && first_is_action
                        });
                        let do_river_cluster = rc.is_some_and(|max_k| {
                            node.street == 2 && valid_cards.len() > max_k && first_is_action
                        });
                        if do_turn_cluster || do_river_cluster {
                            let rep_of = if do_turn_cluster {
                                let max_k = tc.unwrap();
                                *turn_cluster_cache.get_or_insert_with(|| {
                                    let mut map = [0u8; 52];
                                    cluster_turn_reps_emd_mw(spot, &valid_cards, max_k, &mut map);
                                    map
                                })
                            } else {
                                let max_k = rc.unwrap();
                                let cache_key = (dealt[n].len, dealt[n].cards[0]);
                                *river_cluster_cache.entry(cache_key).or_insert_with(|| {
                                    let mut map = [0u8; 52];
                                    cluster_river_reps_emd_mw(
                                        spot,
                                        &dealt[n],
                                        &valid_cards,
                                        max_k,
                                        &mut map,
                                    );
                                    map
                                })
                            };
                            let mut wt = [0u8; 52];
                            for &c in &valid_cards {
                                wt[rep_of[c as usize] as usize] += 1;
                            }
                            let (ch_vec, wt_vec) = clustered_children.get_or_insert_with(|| {
                                let w = tree
                                    .children
                                    .iter()
                                    .map(|&x| u8::from(x != SENTINEL))
                                    .collect();
                                (tree.children.clone(), w)
                            });
                            let copies_out = if do_turn_cluster {
                                &mut turn_cluster_copies
                            } else {
                                &mut river_cluster_copies
                            };
                            for &c in &valid_cards {
                                let ch = tree.children[cs + c as usize];
                                let rep = rep_of[c as usize];
                                if c == rep {
                                    wt_vec[cs + c as usize] = wt[c as usize];
                                    kids.push((ch as usize, Some(c)));
                                } else {
                                    ch_vec[cs + c as usize] = SENTINEL;
                                    wt_vec[cs + c as usize] = 0;
                                    let rep_ch = tree.children[cs + rep as usize];
                                    copies_out.push(MwRiverClusterCopy {
                                        src_child: rep_ch,
                                        dst_child: ch,
                                        src_dealt: dealt[n].push(rep),
                                        dst_dealt: dealt[n].push(c),
                                    });
                                }
                            }
                        } else {
                            for &c in &valid_cards {
                                kids.push((tree.children[cs + c as usize] as usize, Some(c)));
                            }
                        }
                    }
                }
                _ => {}
            }
            for &(c, card) in &kids {
                if level[c] != u32::MAX {
                    return Err("tree node reached twice".into());
                }
                if let (Some(k), 0) = (card, seg[n]) {
                    seg[c] = 1 + k;
                    level[c] = 0;
                    num_roots += 1;
                } else {
                    seg[c] = seg[n];
                    level[c] = level[n] + 1;
                }
                dealt[c] = match card {
                    Some(k) => dealt[n].push(k),
                    None => dealt[n],
                };
                let slots = if seg[c] == 0 {
                    &mut root_slots
                } else {
                    &mut card_slots[seg[c] as usize - 1]
                };
                for (k, s) in slots.iter_mut().enumerate() {
                    if card.is_some() || (node.kind == KIND_ACTION && node.player as usize == k) {
                        *s += 1;
                    }
                }
                order.push(c as u32);
            }
        }
        if twins.is_none() && clustered_children.is_none() && order.len() != nn {
            return Err("tree has unreachable nodes".into());
        }
        if order.len() == nn {
            twins = None; // nothing left out: no card is dealt below the root
        }
        // The tree hands out arena offsets in node order.
        let mut data_offset = vec![0u64; nn];
        let mut data_size = [0u64; NP];
        for (n, node) in tree.nodes.iter().enumerate() {
            if node.kind == KIND_ACTION && level[n] != u32::MAX {
                let p = node.player as usize;
                data_offset[n] = data_size[p];
                data_size[p] += node.num_children as u64 * spot.hands[p].len() as u64;
            }
        }
        let mut root_width = Vec::new();
        let mut card_width: Vec<Vec<u32>> = vec![Vec::new(); 52];
        for &n in &order {
            let (l, s) = (level[n as usize] as usize, seg[n as usize]);
            let w = if s == 0 {
                &mut root_width
            } else {
                &mut card_width[s as usize - 1]
            };
            if w.len() <= l {
                w.resize(l + 1, 0);
            }
            if s == 0 || l > 0 {
                w[l] += 1;
            }
        }
        Ok(Layout {
            order,
            seg,
            level,
            dealt,
            root_slots,
            root_width,
            card_slots,
            card_width,
            num_roots,
            twins,
            clustered_children,
            turn_cluster_copies,
            river_cluster_copies,
            data_offset,
            data_size,
        })
    }

    /// Whether the node is swept (false: its branch is another one's twin or folded).
    fn swept(&self, n: usize) -> bool {
        self.level[n] != u32::MAX
    }

    /// Children table of the kernels.
    fn children<'a>(&'a self, spot: &'a MwSpot) -> &'a [u32] {
        if let Some(t) = &self.twins {
            &t.children
        } else if let Some((ch, _)) = &self.clustered_children {
            ch
        } else {
            &spot.tree.children
        }
    }

    /// Where each player's device arena lies in the full tree's arena.
    fn runs(&self, spot: &MwSpot) -> [Vec<Run>; NP] {
        let mut runs: [Vec<Run>; NP] = Default::default();
        for (n, node) in spot.tree.nodes.iter().enumerate() {
            if node.kind != KIND_ACTION || !self.swept(n) {
                continue;
            }
            let p = node.player as usize;
            let len = node.num_children as usize * spot.hands[p].len();
            let (dev, host) = (self.data_offset[n] as usize, node.data_offset as usize);
            match runs[p].last_mut() {
                Some(r) if r.dev + r.len == dev && r.host + r.len == host => r.len += len,
                _ => runs[p].push(Run { dev, host, len }),
            }
        }
        runs
    }

    /// Reach bytes (`entry` each) and widest level of one group of
    /// first-layer cards.
    fn group_bytes(&self, cards: &[u8], nh: &[usize; NP], entry: usize) -> (u64, u32) {
        let mut reach = 0u64;
        let mut width: Vec<u32> = Vec::new();
        for &c in cards {
            let s = &self.card_slots[c as usize];
            reach += (0..NP).map(|k| (s[k] * nh[k] * entry) as u64).sum::<u64>();
            let w = &self.card_width[c as usize];
            if width.len() < w.len() {
                width.resize(w.len(), 0);
            }
            for (l, &x) in w.iter().enumerate() {
                width[l] += x;
            }
        }
        (reach, width.into_iter().max().unwrap_or(0))
    }

    /// Where the players' numbers lie when a solve keeps the river's apart,
    /// in arenas of their own (`RiverMode::is_compact`).
    fn split_river(&self, spot: &MwSpot) -> SplitRiver {
        let mut out = SplitRiver {
            offset: vec![0; spot.tree.nodes.len()],
            ..Default::default()
        };
        for (n, node) in spot.tree.nodes.iter().enumerate() {
            if node.kind != KIND_ACTION || !self.swept(n) {
                continue;
            }
            let (p, river) = (node.player as usize, node.street >= 2);
            let len = node.num_children as usize * spot.hands[p].len();
            let part = &mut out.parts[river as usize][p];
            let (dev, host) = (part.len, node.data_offset as usize);
            out.offset[n] = dev as u64 | if river { RIVER_BIT } else { 0 };
            part.len += len;
            match part.runs.last_mut() {
                Some(r) if r.dev + r.len == dev && r.host + r.len == host => r.len += len,
                _ => part.runs.push(Run { dev, host, len }),
            }
        }
        out
    }

    fn cards_present(&self) -> Vec<u8> {
        (0..52u8)
            .filter(|&c| self.card_slots[c as usize].iter().any(|&x| x > 0))
            .collect()
    }
}

/// Set in a node's arena offset when it lies in the river arenas
/// (`RIVER_BIT` in kernels.cu).
const RIVER_BIT: u64 = 1 << 63;

/// One player's numbers in the arenas of the first streets or of the river.
#[derive(Clone, Debug, Default)]
struct ArenaPart {
    len: usize,
    runs: Vec<Run>,
}

#[derive(Default)]
struct SplitRiver {
    /// By node, with `RIVER_BIT`.
    offset: Vec<u64>,
    /// The first streets, the river.
    parts: [[ArenaPart; NP]; 2],
}

/// When a solve may use small numbers ([`RiverMode`]): 16-bit reaches, and
/// fewer bits for the river than `Storage::Compressed` has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SmallNumbers {
    /// Never: a spot that does not fit otherwise is refused.
    #[default]
    Never,
    /// Only for a spot that does not fit otherwise.
    ToFit,
    /// Always, in this mode (tests and tuning).
    Always(RiverMode),
}

/// Memory of a plan, by part.
#[derive(Clone, Copy, Debug, Default)]
pub struct GpuBytes {
    pub arenas: u64,
    pub reach: u64,
    pub values: u64,
    pub tables: u64,
}

impl GpuBytes {
    pub fn total(&self) -> u64 {
        self.arenas + self.reach + self.values + self.tables
    }
}

/// Arena bytes of a solve in small numbers.
fn small_arena_bytes(spot: &MwSpot, layout: &Layout, river: RiverMode) -> u64 {
    let (mut early, mut last) = (0u64, 0u64);
    for (n, node) in spot.tree.nodes.iter().enumerate() {
        if node.kind == KIND_ACTION && layout.swept(n) {
            let len = node.num_children as u64 * spot.hands[node.player as usize].len() as u64;
            *(if node.street >= 2 {
                &mut last
            } else {
                &mut early
            }) += len;
        }
    }
    let river_bytes = if river.is_compact() {
        river.river_bytes(0) + river.river_bytes(1)
    } else {
        4
    };
    early * 4 + last * river_bytes as u64 + spot.tree.nodes.len() as u64 * 4 * NP as u64 * 2
}

fn arena_bytes(spot: &MwSpot, layout: &Layout, storage: Storage, algo: Algorithm) -> u64 {
    let e: u64 = layout.data_size.iter().sum();
    let nn = spot.tree.nodes.len() as u64;
    let pcfr = algo == Algorithm::PcfrPlus;
    match storage {
        Storage::F32 => e * if pcfr { 12 } else { 8 },
        Storage::Compressed => {
            e * if pcfr { 6 } else { 4 } + nn * 4 * NP as u64 * if pcfr { 3 } else { 2 }
        }
    }
}

fn table_bytes(spot: &MwSpot, layout: &Layout, river_slots: usize) -> u64 {
    let nn = spot.tree.nodes.len() as u64;
    // suit permutations: one per chance child, and the hands under each
    let twins = match &layout.twins {
        Some(t) => {
            t.perm.len() as u64
                + (spot.suit_perms.len() * spot.hands.iter().map(Vec::len).sum::<usize>() * 4)
                    as u64
        }
        None => 0,
    };
    let cluster_wt = layout
        .clustered_children
        .as_ref()
        .map_or(0, |(_, w)| w.len() as u64);
    // per node: player, na, offset (8), children start, cdiv, class, river,
    // cfv slot, 3 reach slots, lock offset (8); level lists; chance edges.
    nn * 72
        + spot.tree.children.len() as u64 * 4
        + river_slots as u64 * (2704 * 4 + 53 * 4 * NP as u64)
        + spot.hands.iter().map(|h| h.len() as u64 * 64).sum::<u64>()
        + twins
        + cluster_wt
}

/// Bytes of one reach on the device.
fn reach_entry(small: Option<RiverMode>) -> usize {
    if small.is_some() {
        2
    } else {
        4
    }
}

/// Groups first-layer cards so each group's scratch fits `scratch` bytes.
/// None when even single cards do not fit.
fn group_cards(
    layout: &Layout,
    nh: &[usize; NP],
    scratch: u64,
    entry: usize,
) -> Option<Vec<Vec<u8>>> {
    let nh_max = *nh.iter().max().unwrap() as u64;
    let root_width = layout.root_width.iter().copied().max().unwrap_or(0) as u64;
    let cost = |cards: &[u8]| {
        let (reach, w) = layout.group_bytes(cards, nh, entry);
        reach + 2 * (w as u64).max(root_width) * nh_max * 4
    };
    let mut groups: Vec<Vec<u8>> = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    for c in layout.cards_present() {
        cur.push(c);
        if cost(&cur) > scratch {
            cur.pop();
            if cur.is_empty() {
                return None;
            }
            groups.push(std::mem::take(&mut cur));
            cur.push(c);
            if cost(&cur) > scratch {
                return None;
            }
        }
    }
    if !cur.is_empty() {
        groups.push(cur);
    }
    Some(groups)
}

/// `small` replaces `storage`'s arenas and the f32 reaches by small numbers.
fn plan_bytes(
    spot: &MwSpot,
    layout: &Layout,
    groups: &[Vec<u8>],
    (storage, small): (Storage, Option<RiverMode>),
    algo: Algorithm,
    river_slots: usize,
) -> GpuBytes {
    let entry = reach_entry(small);
    let nh: [usize; NP] = std::array::from_fn(|k| spot.hands[k].len());
    let nh_max = *nh.iter().max().unwrap() as u64;
    let mut reach_slots = layout.root_slots;
    let mut width = layout.root_width.iter().copied().max().unwrap_or(0);
    let mut max_group = [0usize; NP];
    for g in groups {
        let mut s = [0usize; NP];
        for &c in g {
            for k in 0..NP {
                s[k] += layout.card_slots[c as usize][k];
            }
        }
        for k in 0..NP {
            max_group[k] = max_group[k].max(s[k]);
        }
        width = width.max(layout.group_bytes(g, &nh, entry).1);
    }
    for k in 0..NP {
        reach_slots[k] += max_group[k];
    }
    GpuBytes {
        arenas: match small {
            None => arena_bytes(spot, layout, storage, algo),
            Some(river) => small_arena_bytes(spot, layout, river),
        },
        reach: (0..NP)
            .map(|k| (reach_slots[k] * nh[k] * entry) as u64)
            .sum(),
        values: (2 * width as u64 + layout.num_roots as u64) * nh_max * 4,
        tables: table_bytes(spot, layout, river_slots),
    }
}

/// How a spot runs within `budget` device bytes: storage, first-layer card
/// groups and memory. Prefers f32 arenas, then as few groups as fit, and
/// small numbers (when `opts` allows them) only after all of those.
fn choose(
    spot: &MwSpot,
    layout: &Layout,
    algo: Algorithm,
    budget: u64,
    opts: &MwGpuOptions,
    river_slots: usize,
) -> Result<(Storage, Option<RiverMode>, Vec<Vec<u8>>, GpuBytes), String> {
    let nh: [usize; NP] = std::array::from_fn(|k| spot.hands[k].len());
    let nh_max = *nh.iter().max().unwrap() as u64;
    let all = layout.cards_present();
    let max_na = max_actions(spot);
    let storages: Vec<Storage> = match opts.storage {
        Some(Storage::Compressed) if max_na > MAX_ACTIONS_Q => {
            return Err(format!(
                "compressed GPU arenas support at most {MAX_ACTIONS_Q} actions per node"
            ))
        }
        Some(s) => vec![s],
        None if max_na > MAX_ACTIONS_Q => vec![Storage::F32],
        None => vec![Storage::F32, Storage::Compressed],
    };
    let mut kinds: Vec<(Storage, Option<RiverMode>)> =
        storages.into_iter().map(|s| (s, None)).collect();
    match opts.small {
        SmallNumbers::Never => {}
        SmallNumbers::ToFit => {
            if can_be_small(spot, algo) {
                kinds.extend(RiverMode::ALL.map(|river| (Storage::Compressed, Some(river))));
            }
        }
        SmallNumbers::Always(river) => {
            if !can_be_small(spot, algo) {
                return Err("this spot cannot be solved in small numbers".into());
            }
            kinds = vec![(Storage::Compressed, Some(river))];
        }
    }
    let mut smallest: Option<GpuBytes> = None;
    for kind in kinds {
        let entry = reach_entry(kind.1);
        let groups: Vec<Vec<u8>> = match opts.max_cards_per_group {
            Some(k) => all.chunks(k.max(1)).map(|c| c.to_vec()).collect(),
            None => {
                let single: Vec<Vec<u8>> = if all.is_empty() {
                    vec![]
                } else {
                    vec![all.clone()]
                };
                let b = plan_bytes(spot, layout, &single, kind, algo, river_slots);
                if b.total() <= budget {
                    single
                } else {
                    let resident = b.arenas
                        + b.tables
                        + layout
                            .root_slots
                            .iter()
                            .zip(&nh)
                            .map(|(&s, &h)| (s * h * entry) as u64)
                            .sum::<u64>()
                        + layout.num_roots as u64 * nh_max * 4;
                    match budget
                        .checked_sub(resident)
                        .and_then(|scratch| group_cards(layout, &nh, scratch, entry))
                    {
                        Some(g) => g,
                        None => {
                            let singles: Vec<Vec<u8>> = all.iter().map(|&c| vec![c]).collect();
                            let b = plan_bytes(spot, layout, &singles, kind, algo, river_slots);
                            if smallest.map_or(true, |x| b.total() < x.total()) {
                                smallest = Some(b);
                            }
                            continue;
                        }
                    }
                }
            }
        };
        let b = plan_bytes(spot, layout, &groups, kind, algo, river_slots);
        if b.total() <= budget {
            return Ok((kind.0, kind.1, groups, b));
        }
        if smallest.map_or(true, |x| b.total() < x.total()) {
            smallest = Some(b);
        }
    }
    let b = smallest.unwrap_or_default();
    Err(format!(
        "spot needs at least {:.2} GB of GPU memory ({:.2} GB arenas, {:.2} GB reach, {:.2} GB values, {:.2} GB tables); {:.2} GB available",
        b.total() as f64 / 1e9,
        b.arenas as f64 / 1e9,
        b.reach as f64 / 1e9,
        b.values as f64 / 1e9,
        b.tables as f64 / 1e9,
        budget as f64 / 1e9
    ))
}

/// Small numbers hold no PCFR+ predictions, and reaches up to 1.
fn can_be_small(spot: &MwSpot, algo: Algorithm) -> bool {
    algo != Algorithm::PcfrPlus
        && max_actions(spot) <= MAX_ACTIONS_Q
        && spot.weights.iter().flatten().all(|&w| w <= 1.0)
}

fn max_actions(spot: &MwSpot) -> usize {
    spot.tree
        .nodes
        .iter()
        .filter(|n| n.kind == KIND_ACTION)
        .map(|n| n.num_children as usize)
        .max()
        .unwrap_or(0)
}

/// Terminal payoff classes and river boards (independent of grouping).
struct Terminals {
    node_class: Vec<i32>,
    node_river: Vec<i32>,
    coef: Vec<f32>,
    /// ICM order coefficients, 6 per player per class (mw_icm_order).
    ocoef: Vec<f32>,
    river_keys: Vec<usize>,
}

fn terminals(spot: &MwSpot, layout: &Layout) -> Terminals {
    let tree = &spot.tree;
    let nn = tree.nodes.len();
    let mut node_class = vec![-1i32; nn];
    let mut node_river = vec![-1i32; nn];
    let mut classes: HashMap<Vec<u32>, i32> = HashMap::new();
    let mut coef: Vec<f32> = Vec::new();
    let mut ocoef: Vec<f32> = Vec::new();
    let mut river_slots: HashMap<usize, i32> = HashMap::new();
    let mut river_keys: Vec<usize> = Vec::new();
    for (n, node) in tree.nodes.iter().enumerate() {
        if (node.kind != KIND_TERM_FOLD && node.kind != KIND_TERM_SHOWDOWN) || !layout.swept(n) {
            continue;
        }
        let mut c27 = [0f32; 27];
        for p in 0..NP {
            let cf = super::eval::basis_coeffs(&spot.payoff_table(node, p));
            for x in 0..3 {
                for y in 0..3 {
                    c27[p * 9 + x * 3 + y] = cf[x][y] as f32;
                }
            }
        }
        // Opponents' order under ICM: above / below p when p is live,
        // over all hands when p has folded (see multiway::icm).
        let mut o18 = [0f32; 18];
        if let (Some(icm), KIND_TERM_SHOWDOWN) = (&spot.icm, node.kind) {
            for p in 0..NP {
                let o = icm.order(node, p);
                let at = if node.live & (1 << p) == 0 {
                    [4, 5, 99, 99]
                } else {
                    [0, 1, 2, 3]
                };
                for k in 0..4 {
                    if at[k] < 6 {
                        o18[p * 6 + at[k]] = o[k] as f32;
                    }
                }
            }
        }
        let key: Vec<u32> = c27.iter().chain(&o18).map(|v| v.to_bits()).collect();
        let next = classes.len() as i32;
        node_class[n] = *classes.entry(key).or_insert_with(|| {
            coef.extend_from_slice(&c27);
            ocoef.extend_from_slice(&o18);
            next
        });
        if node.kind == KIND_TERM_SHOWDOWN {
            let k = spot.river.key(layout.dealt[n].as_slice());
            let next = river_keys.len() as i32;
            node_river[n] = *river_slots.entry(k).or_insert_with(|| {
                river_keys.push(k);
                next
            });
        }
    }
    if coef.is_empty() {
        coef.push(0.0);
        ocoef.push(0.0);
    }
    Terminals {
        node_class,
        node_river,
        coef,
        ocoef,
        river_keys,
    }
}

/// Host-side layout of the tree for the kernels.
struct Plan {
    sweeps: Vec<Sweep>,
    action: Vec<u32>,
    chance: Vec<u32>,
    edge_par: Vec<u32>,
    edge_chi: Vec<u32>,
    edge_card: Vec<u32>,
    fold: Vec<u32>,
    show: Vec<u32>,
    node_player: Vec<i32>,
    node_na: Vec<i32>,
    node_off: Vec<u64>,
    node_cs: Vec<u32>,
    node_cdiv: Vec<f32>,
    node_class: Vec<i32>,
    node_river: Vec<i32>,
    cfv_slot: Vec<u32>,
    cfv_slots: usize,
    reach_slot: [Vec<u32>; NP],
    reach_slots: [usize; NP],
    coef: Vec<f32>,
    ocoef: Vec<f32>,
    srt_off: [Vec<u32>; NP],
    srt_str: [Vec<u32>; NP],
    srt_idx: [Vec<u32>; NP],
    cpos_off: [Vec<u32>; NP],
    cpos: [Vec<u32>; NP],
    rank_pair: Vec<u32>,
    max_sorted: [usize; NP],
}

impl Plan {
    fn build(
        spot: &MwSpot,
        layout: &Layout,
        term: Terminals,
        groups: &[Vec<u8>],
    ) -> Result<Plan, String> {
        let tree = &spot.tree;
        let nn = tree.nodes.len();
        let mut group_of = [usize::MAX; 52];
        for (g, cards) in groups.iter().enumerate() {
            for &c in cards {
                group_of[c as usize] = g;
            }
        }
        // Sweep of each node: 0 = root part, 1 + group.
        let sweep_of = |n: usize| -> usize {
            match layout.seg[n] {
                0 => 0,
                s => 1 + group_of[s as usize - 1],
            }
        };
        let num_sweeps = 1 + groups.len();
        let mut num_levels = vec![0usize; num_sweeps];
        for &n in &layout.order {
            let s = sweep_of(n as usize);
            num_levels[s] = num_levels[s].max(layout.level[n as usize] as usize + 1);
        }

        // cfv slots: index within (sweep, level); halves alternate by level
        // parity; group roots get resident slots after both halves.
        let mut width: Vec<Vec<u32>> = num_levels.iter().map(|&l| vec![0u32; l]).collect();
        let mut cfv_slot = vec![0u32; nn];
        let mut root_idx = vec![u32::MAX; nn];
        let mut roots = 0u32;
        for &n in &layout.order {
            let n = n as usize;
            let s = sweep_of(n);
            let l = layout.level[n] as usize;
            if s > 0 && l == 0 {
                root_idx[n] = roots;
                roots += 1;
            } else {
                cfv_slot[n] = width[s][l];
                width[s][l] += 1;
            }
        }
        let w = width
            .iter()
            .flat_map(|v| v.iter().copied())
            .max()
            .unwrap_or(0);
        for n in 0..nn {
            if root_idx[n] != u32::MAX {
                cfv_slot[n] = 2 * w + root_idx[n];
            } else if layout.level[n] % 2 == 1 {
                cfv_slot[n] += w;
            }
        }

        // Reach slots (BFS order: parents first). The root part counts from
        // 0 with the owner trick; every group counts from the root part's
        // total, sharing one scratch region.
        let mut reach_slot: [Vec<u32>; NP] = std::array::from_fn(|_| vec![0u32; nn]);
        let mut next_slot: Vec<[usize; NP]> = vec![layout.root_slots; num_sweeps];
        next_slot[0] = [1; NP];
        let mut kids: Vec<(usize, bool)> = Vec::new();
        for &n in &layout.order {
            let n = n as usize;
            let node = &tree.nodes[n];
            kids.clear();
            match node.kind {
                KIND_ACTION => kids.extend(
                    (0..node.num_children as usize).map(|a| (tree.child(node, a) as usize, false)),
                ),
                KIND_CHANCE => kids.extend(
                    (0..52usize)
                        .map(|c| tree.children[node.children_start as usize + c])
                        .filter(|&ch| ch != SENTINEL && layout.swept(ch as usize))
                        .map(|ch| (ch as usize, true)),
                ),
                _ => {}
            }
            for &(c, chance) in &kids {
                let s = sweep_of(c);
                for k in 0..NP {
                    if chance || (node.kind == KIND_ACTION && node.player as usize == k) {
                        reach_slot[k][c] = next_slot[s][k] as u32;
                        next_slot[s][k] += 1;
                    } else {
                        reach_slot[k][c] = reach_slot[k][n];
                    }
                }
            }
        }
        let reach_slots: [usize; NP] =
            std::array::from_fn(|k| next_slot.iter().map(|x| x[k]).max().unwrap());

        // Work lists, sweep by sweep, level by level.
        let mut by: Vec<Vec<[Vec<u32>; 4]>> = num_levels
            .iter()
            .map(|&l| (0..l).map(|_| Default::default()).collect())
            .collect();
        let mut edges: Vec<Vec<Vec<(u32, u32, u32)>>> =
            num_levels.iter().map(|&l| vec![Vec::new(); l]).collect();
        let mut entry: Vec<Vec<(u32, u32, u32)>> = vec![Vec::new(); num_sweeps];
        for &n in &layout.order {
            let nu = n as usize;
            let node = &tree.nodes[nu];
            let s = sweep_of(nu);
            let l = layout.level[nu] as usize;
            let k = match node.kind {
                KIND_ACTION => 0,
                KIND_CHANCE => 1,
                KIND_TERM_FOLD => 2,
                KIND_TERM_SHOWDOWN => 3,
                _ => return Err("unknown node kind".into()),
            };
            by[s][l][k].push(n);
            if node.kind == KIND_CHANCE {
                for c in 0..52u32 {
                    let ch = tree.children[node.children_start as usize + c as usize];
                    if ch == SENTINEL || !layout.swept(ch as usize) {
                        continue;
                    }
                    let cs = sweep_of(ch as usize);
                    if cs == s {
                        edges[s][l].push((n, ch, c));
                    } else {
                        entry[cs].push((n, ch, c));
                    }
                }
            }
        }
        let mut lists: [Vec<u32>; 4] = Default::default();
        let (mut edge_par, mut edge_chi, mut edge_card) = (Vec::new(), Vec::new(), Vec::new());
        let mut push_edges = |list: &[(u32, u32, u32)]| {
            let span = Span {
                start: edge_par.len() as i32,
                count: list.len() as i32,
            };
            for &(a, b, c) in list {
                edge_par.push(a);
                edge_chi.push(b);
                edge_card.push(c);
            }
            span
        };
        let mut sweeps = Vec::with_capacity(num_sweeps);
        for s in 0..num_sweeps {
            let mut sw = Sweep {
                entry: push_edges(&entry[s]),
                levels: Vec::new(),
            };
            for l in 0..num_levels[s] {
                let mut spans = [Span::default(); 4];
                for (k, out) in lists.iter_mut().enumerate() {
                    spans[k] = Span {
                        start: out.len() as i32,
                        count: by[s][l][k].len() as i32,
                    };
                    out.extend_from_slice(&by[s][l][k]);
                }
                sw.levels.push(LevelSpans {
                    action: spans[0],
                    chance: spans[1],
                    fold: spans[2],
                    show: spans[3],
                    edge: push_edges(&edges[s][l]),
                });
            }
            sweeps.push(sw);
        }
        let [action, chance, fold, show] = lists;

        let mut node_player = vec![-1i32; nn];
        let mut node_na = vec![0i32; nn];
        let mut node_off = vec![0u64; nn];
        let mut node_cs = vec![0u32; nn];
        let mut node_cdiv = vec![0f32; nn];
        for (n, node) in tree.nodes.iter().enumerate() {
            node_cs[n] = node.children_start;
            match node.kind {
                KIND_ACTION => {
                    node_player[n] = node.player as i32;
                    node_na[n] = node.num_children as i32;
                    node_off[n] = layout.data_offset[n];
                }
                KIND_CHANCE => node_cdiv[n] = 1.0 / (44 - node.street as i32) as f32,
                _ => {}
            }
        }

        // River boards.
        let mut srt_off: [Vec<u32>; NP] = Default::default();
        let mut srt_str: [Vec<u32>; NP] = Default::default();
        let mut srt_idx: [Vec<u32>; NP] = Default::default();
        let mut cpos_off: [Vec<u32>; NP] = Default::default();
        let mut cpos: [Vec<u32>; NP] = Default::default();
        let mut rank_pair = Vec::with_capacity(term.river_keys.len() * 2704);
        let mut max_sorted = [0usize; NP];
        for &key in &term.river_keys {
            let ev = spot.river.entries[key]
                .as_deref()
                .ok_or("river eval missing")?;
            rank_pair.extend_from_slice(&ev.rank_pair);
            for k in 0..NP {
                srt_off[k].push(srt_str[k].len() as u32);
                let list = &ev.sorted[k];
                max_sorted[k] = max_sorted[k].max(list.len());
                let mut by_card: Vec<Vec<u32>> = vec![Vec::new(); 52];
                for (pos, &(s, i)) in list.iter().enumerate() {
                    srt_str[k].push(s);
                    srt_idx[k].push(i as u32);
                    let h = &spot.hands[k][i as usize];
                    by_card[h.c1 as usize].push(pos as u32);
                    by_card[h.c2 as usize].push(pos as u32);
                }
                for v in by_card {
                    cpos_off[k].push(cpos[k].len() as u32);
                    cpos[k].extend(v);
                }
                cpos_off[k].push(cpos[k].len() as u32);
            }
        }
        for k in 0..NP {
            srt_off[k].push(srt_str[k].len() as u32);
        }

        Ok(Plan {
            sweeps,
            action,
            chance,
            edge_par,
            edge_chi,
            edge_card,
            fold,
            show,
            node_player,
            node_na,
            node_off,
            node_cs,
            node_cdiv,
            node_class: term.node_class,
            node_river: term.node_river,
            cfv_slot,
            cfv_slots: 2 * w as usize + roots as usize,
            reach_slot,
            reach_slots,
            coef: term.coef,
            ocoef: term.ocoef,
            srt_off,
            srt_str,
            srt_idx,
            cpos_off,
            cpos,
            rank_pair,
            max_sorted,
        })
    }
}

/// Device memory a spot needs: (fully resident with f32 arenas, smallest
/// workable plan). The second decides whether the GPU can take it at all.
pub fn estimate_device_bytes(spot: &MwSpot, algo: Algorithm) -> (u64, u64) {
    let (full, min, _) = estimate(spot, algo, false);
    (full, min)
}

/// `estimate_device_bytes`, then the least memory a solve needs when it may
/// use small numbers ([`SmallNumbers::ToFit`]).
pub fn estimate_with_small(spot: &MwSpot, algo: Algorithm) -> (u64, u64, u64) {
    estimate(spot, algo, true)
}

fn estimate(spot: &MwSpot, algo: Algorithm, with_small: bool) -> (u64, u64, u64) {
    let Ok(layout) = Layout::build(spot, true, None, None) else {
        return (0, 0, 0);
    };
    let rivers = terminals(spot, &layout).river_keys.len();
    let all = layout.cards_present();
    let single: Vec<Vec<u8>> = if all.is_empty() {
        vec![]
    } else {
        vec![all.clone()]
    };
    let full =
        plan_bytes(spot, &layout, &single, (Storage::F32, None), algo, rivers).total() + HEADROOM;
    let singles: Vec<Vec<u8>> = all.iter().map(|&c| vec![c]).collect();
    let max_na = max_actions(spot);
    let storage = if max_na > MAX_ACTIONS_Q {
        Storage::F32
    } else {
        Storage::Compressed
    };
    let min = plan_bytes(spot, &layout, &singles, (storage, None), algo, rivers).total() + HEADROOM;
    let min = min.min(full);
    let small = if with_small && can_be_small(spot, algo) {
        let kind = (Storage::Compressed, Some(RiverMode::CompactU8Sqrt));
        plan_bytes(spot, &layout, &singles, kind, algo, rivers).total() + HEADROOM
    } else {
        min
    };
    (full, min, small.min(min))
}

/// Device bytes a solve may plan for. `SOLVER_GPU_MEM_GB` overrides it.
/// On Windows (WDDM) the driver's free-memory figure ignores what the
/// desktop holds and allocations past physical VRAM succeed but page to
/// system RAM, so the budget also keeps 12% of the card free there.
fn device_budget(free: u64, total: u64) -> u64 {
    if let Some(gb) = std::env::var("SOLVER_GPU_MEM_GB")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
    {
        return (gb * 1e9) as u64;
    }
    let cap = if cfg!(windows) {
        total - total / 8
    } else {
        total
    };
    free.min(cap).saturating_sub(HEADROOM)
}

/// Default Stage-1 turn cluster cap for 3-way multiway two-stage solves
/// (`root_street == 0`). Empirically optimal VRAM/wall-clock sweet spot on 3-way flops.
pub const DEFAULT_WARM_START_TURN_CLUSTERS: usize = 16;
/// Default Stage-1 river cluster cap for 3-way multiway two-stage solves.
pub const DEFAULT_WARM_START_RIVER_CLUSTERS: usize = 16;
/// Default Stage-1 coarse iteration count before `to_cpu_regrets` handoff to Stage 2.
pub const DEFAULT_WARM_START_COARSE_ITERS: u32 = 100;

/// Overrides for tests and tuning.
#[derive(Clone, Debug, Default)]
pub struct MwGpuOptions {
    /// Arena storage on the device (default: f32 when it fits).
    pub storage: Option<Storage>,
    /// Device bytes to plan for (default: free memory minus headroom).
    pub budget_bytes: Option<u64>,
    /// Sweep the subtrees below the first chance layer in groups of at most
    /// this many cards (default: as few groups as fit).
    pub max_cards_per_group: Option<usize>,
    /// Sweep every branch, equivalent suits included.
    pub no_isomorphism: bool,
    /// Small numbers, for spots that do not fit otherwise.
    pub small: SmallNumbers,
    /// Optional potential-aware EMD turn card clustering: fold flop-to-turn chance
    /// nodes into at most `N` representative turn cards.
    pub turn_clusters: Option<usize>,
    /// Optional EMD river card clustering: fold turn-to-river chance nodes into
    /// at most `N` representative river cards.
    pub river_clusters: Option<usize>,
}

impl MwGpuOptions {
    /// Recommended Stage-1 coarse options for a two-stage 3-way warm-start solve
    /// (16 turn / 16 river EMD clusters). After [`DEFAULT_WARM_START_COARSE_ITERS`]
    /// iterations, call `MwGpuSolver::to_cpu_regrets()` and construct Stage 2 with
    /// [`MwGpuOptions::two_stage_fine`]. Stage 2 automatically decouples the
    /// quadratic strategy clock (`burn_in = 0, gamma = 2`).
    pub fn two_stage_coarse(root_street: u8, budget_bytes: Option<u64>) -> Self {
        Self {
            storage: Some(Storage::Compressed),
            budget_bytes,
            max_cards_per_group: None,
            no_isomorphism: false,
            turn_clusters: (root_street == 0).then_some(DEFAULT_WARM_START_TURN_CLUSTERS),
            river_clusters: (root_street < 2).then_some(DEFAULT_WARM_START_RIVER_CLUSTERS),
            small: SmallNumbers::Never,
        }
    }

    /// Recommended Stage-2 unclustered refinement options. When built from
    /// `to_cpu_regrets()`, `MwGpuSolver` automatically enables the decoupled
    /// quadratic strategy clock.
    pub fn two_stage_fine(budget_bytes: Option<u64>) -> Self {
        Self {
            storage: Some(Storage::Compressed),
            budget_bytes,
            max_cards_per_group: None,
            no_isomorphism: false,
            turn_clusters: None,
            river_clusters: None,
            small: SmallNumbers::Never,
        }
    }
}

enum DevArenas {
    F32 {
        reg: [CudaSlice<f32>; NP],
        str: [CudaSlice<f32>; NP],
        prd: Option<[CudaSlice<f32>; NP]>,
    },
    Q {
        reg: [CudaSlice<i16>; NP],
        str: [CudaSlice<u16>; NP],
        prd: Option<[CudaSlice<i16>; NP]>,
        rsc: [CudaSlice<f32>; NP],
        ssc: [CudaSlice<f32>; NP],
        psc: Option<[CudaSlice<f32>; NP]>,
    },
}

/// What a solve in small numbers has besides the normal buffers. Its reaches
/// are packed in `Bufs::reach`, two to an f32.
struct Small {
    river: RiverMode,
    /// The river's regrets and strategy sums (none when `river` keeps them in
    /// 16 bits with the rest), in bytes.
    arenas: Option<[[CudaSlice<u8>; NP]; 2]>,
    split: SplitRiver,
}

impl Small {
    /// The kernels' arguments for the river arenas of `players`.
    fn args(&self, stream: &CudaStream, players: &[usize]) -> Vec<u64> {
        let mut v = vec![self.river.kernel_code() as u64];
        for which in 0..2 {
            let arena = |&p: &usize| {
                self.arenas
                    .as_ref()
                    .map_or(0, |a| ptr(&a[which][p], stream))
            };
            v.extend(players.iter().map(arena));
        }
        v
    }

    /// The river's part of a download.
    fn download_river(&self, stream: &Arc<CudaStream>, s: &mut MwSolver) -> Result<(), String> {
        let Some(arenas) = &self.arenas else {
            return Ok(());
        };
        for p in 0..NP {
            let runs = &self.split.parts[1][p].runs;
            for (which, store) in [&mut s.regrets[p], &mut s.strat[p]].into_iter().enumerate() {
                let host = small::numbers_of(store);
                unpack_river(stream, self.river, &arenas[which][p], which, runs, host)?;
            }
        }
        Ok(())
    }
}

struct Bufs {
    action: CudaSlice<u32>,
    chance: CudaSlice<u32>,
    edge_par: CudaSlice<u32>,
    edge_chi: CudaSlice<u32>,
    edge_card: CudaSlice<u32>,
    fold: CudaSlice<u32>,
    show: CudaSlice<u32>,
    node_player: CudaSlice<i32>,
    node_na: CudaSlice<i32>,
    node_off: CudaSlice<u64>,
    node_cs: CudaSlice<u32>,
    node_cdiv: CudaSlice<f32>,
    node_class: CudaSlice<i32>,
    node_river: CudaSlice<i32>,
    children: CudaSlice<u32>,
    child_wt: Option<CudaSlice<u8>>,
    cfv_slot: CudaSlice<u32>,
    cfv: CudaSlice<f32>,
    reach_slot: [CudaSlice<u32>; NP],
    reach: [CudaSlice<f32>; NP],
    weights: [CudaSlice<f32>; NP],
    c1: [CudaSlice<u32>; NP],
    c2: [CudaSlice<u32>; NP],
    mask: [CudaSlice<u64>; NP],
    same: [CudaSlice<u32>; NP],
    coef: CudaSlice<f32>,
    ocoef: CudaSlice<f32>,
    srt_off: [CudaSlice<u32>; NP],
    srt_str: [CudaSlice<u32>; NP],
    srt_idx: [CudaSlice<u32>; NP],
    cpos_off: [CudaSlice<u32>; NP],
    cpos: [CudaSlice<u32>; NP],
    rank_pair: CudaSlice<u32>,
    lock_off: CudaSlice<i64>,
    lock_sigma: CudaSlice<f32>,
    /// {pos, neg, strat, iteration bits}
    disc: CudaSlice<f32>,
    arenas: DevArenas,
}

/// Raw device pointer of a buffer. Event tracking is disabled (everything
/// runs on one stream), so the guard carries no synchronization.
fn ptr<T>(s: &CudaSlice<T>, stream: &CudaStream) -> u64 {
    s.device_ptr(stream).0
}

/// Uploads `v`, or `len` zeros when it is empty (kernels never read the
/// arena of a player without decisions, but allocations must be non-empty).
fn upload<T: DeviceRepr + ValidAsZeroBits>(
    stream: &Arc<CudaStream>,
    v: &[T],
    len: usize,
) -> Result<CudaSlice<T>, String> {
    if v.is_empty() {
        stream.alloc_zeros::<T>(len.max(1)).map_err(e)
    } else {
        stream.clone_htod(v).map_err(e)
    }
}

/// Suit isomorphism on the device.
struct DevTwins {
    f_up_chance: CudaFunction,
    /// Suit permutation per chance child (parallel to the children table).
    perm: CudaSlice<u8>,
    /// Each player's hands under every permutation, one after the other.
    hand_perm: [CudaSlice<u32>; NP],
}

pub struct MwGpuSolver {
    pub spot: Arc<MwSpot>,
    pub iteration: u32,
    pub algo: Algorithm,
    pub storage: Storage,
    _ctx: Arc<CudaContext>,
    stream: Arc<CudaStream>,
    _module: Arc<CudaModule>,
    f_copy_root: CudaFunction,
    f_down_action: CudaFunction,
    f_down_action_q: CudaFunction,
    f_down_chance: CudaFunction,
    f_up_fold: CudaFunction,
    f_up_show: CudaFunction,
    /// ICM spots only: corrections for the opponents' order.
    f_icm_order: Option<CudaFunction>,
    f_up_chance: CudaFunction,
    f_up_action: CudaFunction,
    f_up_action_q: CudaFunction,
    sweeps: Vec<Sweep>,
    nh: [i32; NP],
    nh_max: i32,
    max_sorted: [usize; NP],
    show_threads: Option<u32>,
    /// The showdown kernel runs in its lean shared-memory layout.
    show_lean: bool,
    bufs: Bufs,
    use_iso: bool,
    /// None when every branch of the tree is swept.
    twins: Option<DevTwins>,
    /// Where each player's arena lies in the full tree's.
    runs: [Vec<Run>; NP],
    /// Solve in small numbers (None for every spot that fits without).
    small: Option<Small>,
    bytes: GpuBytes,
    /// Reach buffers hold current-strategy reaches for every player.
    reach_current: bool,
    graphs: Option<Vec<CudaGraph>>,
    /// Per-kernel wall time and launch count while profiling (no graphs).
    prof: Option<std::cell::RefCell<HashMap<&'static str, (f64, u64)>>>,
    /// Non-representative turn/river branches folded by EMD clustering.
    turn_cluster_copies: Vec<MwRiverClusterCopy>,
    river_cluster_copies: Vec<MwRiverClusterCopy>,
    /// Optional decoupled strategy-averaging clock for regret-only warm-started
    /// Stage-2 refinement: `Some(k)` weights strategy updates by `(k/(k+1))^gamma`.
    strat_iter: Option<u32>,
    /// Number of iterations run by this `MwGpuSolver` instance (for graph capture).
    iters_run: u32,
}

impl MwGpuSolver {
    /// Fresh solver (zero regrets) for `spot`.
    pub fn new(spot: Arc<MwSpot>, algo: Algorithm) -> Result<MwGpuSolver, String> {
        Self::build(spot, algo, None, &MwGpuOptions::default())
    }

    pub fn with_options(
        spot: Arc<MwSpot>,
        algo: Algorithm,
        opts: &MwGpuOptions,
    ) -> Result<MwGpuSolver, String> {
        Self::build(spot, algo, None, opts)
    }

    /// Continue from a CPU solver's state (any storage; locks unsupported).
    pub fn from_solver(s: &MwSolver) -> Result<MwGpuSolver, String> {
        Self::from_solver_with(s, &MwGpuOptions::default())
    }

    pub fn from_solver_with(s: &MwSolver, opts: &MwGpuOptions) -> Result<MwGpuSolver, String> {
        if !s.locks.is_empty() {
            return Err("the GPU solver does not support node locks yet".into());
        }
        let mut g = Self::build(s.spot.clone(), s.algo, Some(s), opts)?;
        g.iteration = s.iteration;
        Ok(g)
    }

    fn build(
        spot: Arc<MwSpot>,
        algo: Algorithm,
        init: Option<&MwSolver>,
        opts: &MwGpuOptions,
    ) -> Result<MwGpuSolver, String> {
        let use_iso = !opts.no_isomorphism && init.is_none_or(|s| s.use_isomorphism);
        let turn_clusters = opts.turn_clusters.filter(|&k| k > 0);
        let river_clusters = opts.river_clusters.filter(|&k| k > 0);
        let layout = Layout::build(&spot, use_iso, turn_clusters, river_clusters)?;
        let term = terminals(&spot, &layout);
        let ctx = CudaContext::new(0).map_err(e)?;
        let stream = ctx.new_stream().map_err(e)?;
        // One stream: cross-stream event tracking is unnecessary and its
        // events would break graph capture.
        unsafe { ctx.disable_event_tracking() };
        let budget = match opts.budget_bytes {
            Some(b) => b,
            None => {
                let (free, total) = ctx.mem_get_info().map_err(e)?;
                device_budget(free as u64, total as u64)
            }
        };
        let mut opts = opts.clone();
        if opts.small == SmallNumbers::ToFit && init.is_some_and(|s| s.storage == Storage::F32) {
            opts.small = SmallNumbers::Never; // they start from 16-bit ones
        }
        let (storage, small, groups, bytes) =
            choose(&spot, &layout, algo, budget, &opts, term.river_keys.len())?;
        let mut plan = Plan::build(&spot, &layout, term, &groups)?;
        let mut runs = layout.runs(&spot);

        let (cc_maj, cc_min) = ctx.compute_capability().map_err(e)?;
        let arch: &'static str = Box::leak(format!("compute_{cc_maj}{cc_min}").into_boxed_str());
        static PTX: std::sync::OnceLock<Result<cudarc::nvrtc::Ptx, String>> =
            std::sync::OnceLock::new();
        static SMALL_PTX: std::sync::OnceLock<Result<cudarc::nvrtc::Ptx, String>> =
            std::sync::OnceLock::new();
        let compile = |source: &str| {
            cudarc::nvrtc::compile_ptx_with_opts(
                source,
                cudarc::nvrtc::CompileOptions {
                    arch: Some(arch),
                    ..Default::default()
                },
            )
            .map_err(e)
        };
        let ptx = match small {
            None => PTX.get_or_init(|| compile(include_str!("kernels.cu"))),
            Some(_) => SMALL_PTX.get_or_init(|| compile(SMALL_KERNELS)),
        }
        .clone()?;
        let module = ctx.load_module(ptx).map_err(e)?;
        let func = |name: &str| module.load_function(name).map_err(e);
        let f_up_show = func("mw_up_show")?;
        // Always opt in: the kernel's static shared memory counts toward the
        // 48 KB default too. A card may give less than the kernel's fast
        // layout asks for on wide ranges (64 KB a block on 20-series cards,
        // where up to 80 KB is asked): the lean layout then reads the rank
        // table and the card lists where they lie instead of from copies in
        // shared memory. Same numbers, slower reads.
        let show_attr = |lean: bool| {
            let need = (0..NP)
                .map(|p| Self::show_shared_bytes(&plan.max_sorted, p, lean))
                .max()
                .unwrap();
            f_up_show
                .set_attribute(
                    sys::CUfunction_attribute::CU_FUNC_ATTRIBUTE_MAX_DYNAMIC_SHARED_SIZE_BYTES,
                    need as i32,
                )
                .map_err(|err| {
                    format!("showdown kernel needs {need} bytes of shared memory: {err:?}")
                })
        };
        let show_lean = if std::env::var("SOLVER_SHOW_LEAN")
            .map(|v| v == "1")
            .unwrap_or(false)
        {
            show_attr(true)?;
            true
        } else if show_attr(false).is_ok() {
            false
        } else {
            show_attr(true)?;
            true
        };
        let f_icm_order = match spot.icm {
            Some(_) => {
                let f = func("mw_icm_order")?;
                let need = (0..NP)
                    .map(|p| Self::icm_order_shared_bytes(&plan.max_sorted, p))
                    .max()
                    .unwrap();
                f.set_attribute(
                    sys::CUfunction_attribute::CU_FUNC_ATTRIBUTE_MAX_DYNAMIC_SHARED_SIZE_BYTES,
                    need as i32,
                )
                .map_err(|err| {
                    format!("ICM order kernel needs {need} bytes of shared memory: {err:?}")
                })?;
                Some(f)
            }
            None => None,
        };

        let up32 = |v: &[u32]| upload(&stream, v, 1);
        let upi = |v: &[i32]| upload(&stream, v, 1);
        let up64 = |v: &[u64]| upload(&stream, v, 1);
        let upf = |v: &[f32]| upload(&stream, v, 1);

        let nh: [usize; NP] = std::array::from_fn(|p| spot.hands[p].len());
        let nh_max = *nh.iter().max().unwrap();
        let hands = &spot.hands;
        let c1: [Vec<u32>; NP] =
            std::array::from_fn(|k| hands[k].iter().map(|h| h.c1 as u32).collect());
        let c2: [Vec<u32>; NP] =
            std::array::from_fn(|k| hands[k].iter().map(|h| h.c2 as u32).collect());
        let mask: [Vec<u64>; NP] =
            std::array::from_fn(|k| hands[k].iter().map(|h| h.mask).collect());
        // same[p][j]: hand j of q (first opponent) as a hand of r, if held.
        let same: [Vec<u32>; NP] = std::array::from_fn(|p| {
            let (q, r) = others(p);
            spot.hand_combo[q]
                .iter()
                .map(|&k| {
                    let j = spot.combo_hand[r][k as usize];
                    if j == super::game::NO_HAND {
                        u32::MAX
                    } else {
                        j as u32
                    }
                })
                .collect()
        });

        let (arenas, small) = match small {
            None => (
                upload_arenas(&stream, &spot, &layout, &runs, storage, algo, init)?,
                None,
            ),
            Some(river) => {
                let (arenas, small) = upload_small(&stream, &spot, &layout, &runs, river, init)?;
                if small.arenas.is_some() {
                    // the 16-bit arenas hold only the first streets
                    plan.node_off.clone_from(&small.split.offset);
                    runs = std::array::from_fn(|p| small.split.parts[0][p].runs.clone());
                }
                (arenas, Some(small))
            }
        };
        let reach_words = |p: usize| {
            let entries = plan.reach_slots[p] * nh[p];
            match small {
                None => entries,
                Some(_) => entries.div_ceil(2),
            }
        };
        let twins = match &layout.twins {
            Some(t) => {
                let flat = |k: usize| -> Vec<u32> {
                    let perms = spot.hand_perm[k].iter();
                    perms.flatten().map(|&j| j as u32).collect()
                };
                Some(DevTwins {
                    f_up_chance: func("mw_up_chance_iso")?,
                    perm: stream.clone_htod(&t.perm).map_err(e)?,
                    hand_perm: [up32(&flat(0))?, up32(&flat(1))?, up32(&flat(2))?],
                })
            }
            None => None,
        };
        let child_wt = match &layout.clustered_children {
            Some((_, wt)) => Some(stream.clone_htod(wt).map_err(e)?),
            None => None,
        };
        let nn = spot.tree.nodes.len();
        let bufs = Bufs {
            action: up32(&plan.action)?,
            chance: up32(&plan.chance)?,
            edge_par: up32(&plan.edge_par)?,
            edge_chi: up32(&plan.edge_chi)?,
            edge_card: up32(&plan.edge_card)?,
            fold: up32(&plan.fold)?,
            show: up32(&plan.show)?,
            node_player: upi(&plan.node_player)?,
            node_na: upi(&plan.node_na)?,
            node_off: up64(&plan.node_off)?,
            node_cs: up32(&plan.node_cs)?,
            node_cdiv: upf(&plan.node_cdiv)?,
            node_class: upi(&plan.node_class)?,
            node_river: upi(&plan.node_river)?,
            children: up32(layout.children(&spot))?,
            child_wt,
            cfv_slot: up32(&plan.cfv_slot)?,
            cfv: stream
                .alloc_zeros::<f32>(plan.cfv_slots.max(1) * nh_max)
                .map_err(e)?,
            reach_slot: [
                up32(&plan.reach_slot[0])?,
                up32(&plan.reach_slot[1])?,
                up32(&plan.reach_slot[2])?,
            ],
            reach: [
                stream.alloc_zeros::<f32>(reach_words(0)).map_err(e)?,
                stream.alloc_zeros::<f32>(reach_words(1)).map_err(e)?,
                stream.alloc_zeros::<f32>(reach_words(2)).map_err(e)?,
            ],
            weights: [
                upf(&spot.weights[0])?,
                upf(&spot.weights[1])?,
                upf(&spot.weights[2])?,
            ],
            c1: [up32(&c1[0])?, up32(&c1[1])?, up32(&c1[2])?],
            c2: [up32(&c2[0])?, up32(&c2[1])?, up32(&c2[2])?],
            mask: [up64(&mask[0])?, up64(&mask[1])?, up64(&mask[2])?],
            same: [up32(&same[0])?, up32(&same[1])?, up32(&same[2])?],
            coef: upf(&plan.coef)?,
            ocoef: upf(&plan.ocoef)?,
            srt_off: [
                up32(&plan.srt_off[0])?,
                up32(&plan.srt_off[1])?,
                up32(&plan.srt_off[2])?,
            ],
            srt_str: [
                up32(&plan.srt_str[0])?,
                up32(&plan.srt_str[1])?,
                up32(&plan.srt_str[2])?,
            ],
            srt_idx: [
                up32(&plan.srt_idx[0])?,
                up32(&plan.srt_idx[1])?,
                up32(&plan.srt_idx[2])?,
            ],
            cpos_off: [
                up32(&plan.cpos_off[0])?,
                up32(&plan.cpos_off[1])?,
                up32(&plan.cpos_off[2])?,
            ],
            cpos: [
                up32(&plan.cpos[0])?,
                up32(&plan.cpos[1])?,
                up32(&plan.cpos[2])?,
            ],
            rank_pair: up32(&plan.rank_pair)?,
            lock_off: stream.clone_htod(&vec![-1i64; nn]).map_err(e)?,
            lock_sigma: stream.alloc_zeros::<f32>(1).map_err(e)?,
            disc: stream.alloc_zeros::<f32>(4).map_err(e)?,
            arenas,
        };

        Ok(MwGpuSolver {
            iteration: 0,
            algo,
            storage,
            f_copy_root: func("mw_copy_root")?,
            f_down_action: func("mw_down_action")?,
            f_down_action_q: func("mw_down_action_q")?,
            f_down_chance: func("mw_down_chance")?,
            f_up_fold: func("mw_up_fold")?,
            f_up_show,
            f_icm_order,
            f_up_chance: func("mw_up_chance")?,
            f_up_action: func("mw_up_action")?,
            f_up_action_q: func("mw_up_action_q")?,
            sweeps: plan.sweeps,
            nh: nh.map(|x| x as i32),
            nh_max: nh_max as i32,
            max_sorted: plan.max_sorted,
            show_lean,
            show_threads: std::env::var("SOLVER_SHOW_THREADS")
                .ok()
                .and_then(|v| v.parse::<u32>().ok())
                .map(|t| (t + 31) / 32 * 32)
                .filter(|&t| (32..=256).contains(&t)),
            bufs,
            use_iso,
            twins,
            runs,
            small,
            bytes,
            reach_current: false,
            graphs: None,
            prof: None,
            turn_cluster_copies: layout.turn_cluster_copies,
            river_cluster_copies: layout.river_cluster_copies,
            strat_iter: init
                .is_some_and(|s| {
                    std::env::var("FP_AVG").is_ok_and(|v| v == "own")
                        && s.iteration > 0
                        && s.strat.iter().all(Store::is_blank)
                })
                .then_some(0),
            iters_run: 0,
            spot,
            _ctx: ctx,
            stream,
            _module: module,
        })
    }

    /// Dynamic shared memory of the showdown kernel for traverser p: the
    /// fast layout, or the lean one without the copies of the rank table
    /// and the card lists (see `mw_up_show`).
    fn show_shared_bytes(max_sorted: &[usize; NP], p: usize, lean: bool) -> usize {
        let (q, r) = others(p);
        if lean {
            (2 * 2704 + 4 * max_sorted[q] + 3 * max_sorted[r]) * 4
        } else {
            (3 * 2704 + 6 * max_sorted[q] + 5 * max_sorted[r]) * 4
        }
    }

    /// Dynamic shared memory of the ICM order kernel for traverser p.
    fn icm_order_shared_bytes(max_sorted: &[usize; NP], p: usize) -> usize {
        let (q, r) = others(p);
        (2 * 2704 + 3 * max_sorted[q] + 9 * max_sorted[r]) * 4
    }

    pub fn device_bytes(&self) -> u64 {
        self.bytes.total()
    }

    /// Groups the subtrees below the first chance layer are swept in.
    pub fn num_groups(&self) -> usize {
        self.sweeps.len() - 1
    }

    pub fn describe(&self) -> String {
        let s = match self.storage {
            Storage::F32 => "f32",
            Storage::Compressed => match self.small.as_ref().map(|s| s.river) {
                None => "16-bit",
                Some(RiverMode::Exact16) => "16-bit (reaches too)",
                Some(RiverMode::I8RegretU16Strat) => "16-bit (river 8/16)",
                Some(RiverMode::CompactU8Sqrt) => "16-bit (river 8)",
            },
        };
        let groups = match self.num_groups() {
            0 | 1 => String::new(),
            g => format!(", {g} card groups"),
        };
        format!(
            "CUDA, {s} arenas, {:.2} GB on the GPU{groups}",
            self.device_bytes() as f64 / 1e9
        )
    }

    /// Time every kernel (synchronizing around each launch; CUDA graphs
    /// are dropped while on). For tuning only.
    pub fn set_profiling(&mut self, on: bool) {
        self.prof = on.then(Default::default);
        self.graphs = None;
    }

    /// Kernel name, seconds and launches since profiling started, slowest
    /// first.
    pub fn profile(&self) -> Vec<(&'static str, f64, u64)> {
        let mut v: Vec<_> = match &self.prof {
            Some(p) => p.borrow().iter().map(|(&k, &(t, n))| (k, t, n)).collect(),
            None => Vec::new(),
        };
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        v
    }

    fn timed(
        &self,
        name: &'static str,
        f: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let Some(prof) = &self.prof else { return f() };
        self.stream.synchronize().map_err(e)?;
        let t = std::time::Instant::now();
        f()?;
        self.stream.synchronize().map_err(e)?;
        let mut p = prof.borrow_mut();
        let x = p.entry(name).or_insert((0.0, 0));
        x.0 += t.elapsed().as_secs_f64();
        x.1 += 1;
        Ok(())
    }

    fn cfg(blocks: i32, shared: usize) -> LaunchConfig {
        LaunchConfig {
            grid_dim: (blocks as u32, 1, 1),
            block_dim: (BLOCK, 1, 1),
            shared_mem_bytes: shared as u32,
        }
    }

    /// The river arenas of `players` for the kernels of a solve in small
    /// numbers (nothing otherwise).
    fn small_args(&self, players: &[usize]) -> Vec<u64> {
        let small = self.small.as_ref();
        small.map_or_else(Vec::new, |s| s.args(&self.stream, players))
    }

    fn p<T>(&self, s: &CudaSlice<T>) -> u64 {
        ptr(s, &self.stream)
    }

    fn copy_root(&self) -> Result<(), String> {
        let b = &self.bufs;
        let [nh0, nh1, nh2] = self.nh;
        self.timed("copy_root", || {
            launch!(
                self.stream,
                &self.f_copy_root,
                Self::cfg(8, 0),
                [
                    self.p(&b.weights[0]),
                    self.p(&b.weights[1]),
                    self.p(&b.weights[2]),
                    self.p(&b.reach[0]),
                    self.p(&b.reach[1]),
                    self.p(&b.reach[2]),
                    nh0,
                    nh1,
                    nh2,
                ]
            )
        })
    }

    fn down_edges(&self, sp: Span, only: i32) -> Result<(), String> {
        if sp.count == 0 {
            return Ok(());
        }
        let b = &self.bufs;
        let [nh0, nh1, nh2] = self.nh;
        self.timed("down_chance", || {
            launch!(
                self.stream,
                &self.f_down_chance,
                Self::cfg(sp.count, 0),
                [
                    self.p(&b.edge_par),
                    self.p(&b.edge_chi),
                    self.p(&b.edge_card),
                    sp.start,
                    sp.count,
                    only,
                    self.p(&b.reach_slot[0]),
                    self.p(&b.reach_slot[1]),
                    self.p(&b.reach_slot[2]),
                    self.p(&b.mask[0]),
                    self.p(&b.mask[1]),
                    self.p(&b.mask[2]),
                    self.p(&b.reach[0]),
                    self.p(&b.reach[1]),
                    self.p(&b.reach[2]),
                    nh0,
                    nh1,
                    nh2,
                ]
            )
        })
    }

    /// Down sweep of one sweep. mode 0 uses current strategies, 1 average
    /// strategies. only >= 0 recomputes just that player's reach.
    fn down(&self, s: usize, mode: i32, only: i32) -> Result<(), String> {
        let b = &self.bufs;
        let [nh0, nh1, nh2] = self.nh;
        let reach = [
            self.p(&b.reach[0]),
            self.p(&b.reach[1]),
            self.p(&b.reach[2]),
        ];
        let null = 0u64;
        let sw = &self.sweeps[s];
        self.down_edges(sw.entry, only)?;
        for ls in &sw.levels {
            let sp = ls.action;
            if sp.count > 0 {
                match &b.arenas {
                    DevArenas::F32 { reg, str, prd } => {
                        let pr = |k: usize| prd.as_ref().map(|x| self.p(&x[k])).unwrap_or(null);
                        self.timed("down_action", || {
                            launch!(
                                self.stream,
                                &self.f_down_action,
                                Self::cfg(sp.count, 0),
                                [
                                    self.p(&b.action),
                                    sp.start,
                                    sp.count,
                                    mode,
                                    only,
                                    self.p(&b.node_player),
                                    self.p(&b.node_na),
                                    self.p(&b.node_off),
                                    self.p(&b.node_cs),
                                    self.p(&b.children),
                                    self.p(&b.reach_slot[0]),
                                    self.p(&b.reach_slot[1]),
                                    self.p(&b.reach_slot[2]),
                                    self.p(&reg[0]),
                                    self.p(&reg[1]),
                                    self.p(&reg[2]),
                                    pr(0),
                                    pr(1),
                                    pr(2),
                                    self.p(&str[0]),
                                    self.p(&str[1]),
                                    self.p(&str[2]),
                                    self.p(&b.lock_sigma),
                                    self.p(&b.lock_off),
                                    reach[0],
                                    reach[1],
                                    reach[2],
                                    nh0,
                                    nh1,
                                    nh2,
                                ]
                            )
                        })?;
                    }
                    DevArenas::Q {
                        reg,
                        str,
                        prd,
                        rsc,
                        psc,
                        ..
                    } => {
                        let pr = |k: usize| prd.as_ref().map(|x| self.p(&x[k])).unwrap_or(null);
                        let ps = |k: usize| psc.as_ref().map(|x| self.p(&x[k])).unwrap_or(null);
                        let more = self.small_args(&[0, 1, 2]);
                        self.timed("down_action_q", || {
                            launch!(
                                self.stream,
                                &self.f_down_action_q,
                                Self::cfg(sp.count, 0),
                                [
                                    self.p(&b.action),
                                    sp.start,
                                    sp.count,
                                    mode,
                                    only,
                                    self.p(&b.node_player),
                                    self.p(&b.node_na),
                                    self.p(&b.node_off),
                                    self.p(&b.node_cs),
                                    self.p(&b.children),
                                    self.p(&b.reach_slot[0]),
                                    self.p(&b.reach_slot[1]),
                                    self.p(&b.reach_slot[2]),
                                    self.p(&reg[0]),
                                    self.p(&reg[1]),
                                    self.p(&reg[2]),
                                    pr(0),
                                    pr(1),
                                    pr(2),
                                    self.p(&str[0]),
                                    self.p(&str[1]),
                                    self.p(&str[2]),
                                    self.p(&rsc[0]),
                                    self.p(&rsc[1]),
                                    self.p(&rsc[2]),
                                    ps(0),
                                    ps(1),
                                    ps(2),
                                    reach[0],
                                    reach[1],
                                    reach[2],
                                    nh0,
                                    nh1,
                                    nh2,
                                ],
                                &more
                            )
                        })?;
                    }
                }
            }
            self.down_edges(ls.edge, only)?;
        }
        Ok(())
    }

    /// Up sweep of one sweep for traverser p. mode 0: CFR update, 1: best
    /// response, 2: average strategy. The root's values end in cfv slot 0.
    fn up(&self, s: usize, p: usize, mode: i32) -> Result<(), String> {
        let b = &self.bufs;
        let (q, r) = others(p);
        let (pi, qi, ri) = (p as i32, q as i32, r as i32);
        let (nh_p, nh_q, nh_r, nh_max) = (self.nh[p], self.nh[q], self.nh[r], self.nh_max);
        let fold_shared = 2 * 2704 * 4;
        let show_shared = Self::show_shared_bytes(&self.max_sorted, p, self.show_lean);
        // One thread per hand of p in whole warps, at most 256 (the kernel's
        // launch bound; SOLVER_SHOW_THREADS overrides, for tuning).
        let show_threads = self
            .show_threads
            .unwrap_or(((nh_p as u32 + 31) / 32 * 32).clamp(64, 256));
        let null = 0u64;
        for ls in self.sweeps[s].levels.iter().rev() {
            let sp = ls.fold;
            if sp.count > 0 {
                self.timed("up_fold", || {
                    launch!(
                        self.stream,
                        &self.f_up_fold,
                        Self::cfg(sp.count, fold_shared),
                        [
                            self.p(&b.fold),
                            sp.start,
                            sp.count,
                            pi,
                            qi,
                            ri,
                            self.p(&b.node_class),
                            self.p(&b.coef),
                            self.p(&b.reach_slot[q]),
                            self.p(&b.reach_slot[r]),
                            self.p(&b.reach[q]),
                            self.p(&b.reach[r]),
                            self.p(&b.c1[p]),
                            self.p(&b.c2[p]),
                            self.p(&b.c1[q]),
                            self.p(&b.c2[q]),
                            self.p(&b.c1[r]),
                            self.p(&b.c2[r]),
                            self.p(&b.same[p]),
                            self.p(&b.cfv_slot),
                            self.p(&b.cfv),
                            nh_p,
                            nh_q,
                            nh_r,
                            nh_max,
                        ]
                    )
                })?;
            }
            let sp = ls.show;
            if sp.count > 0 {
                let cfg = LaunchConfig {
                    grid_dim: (sp.count as u32, 1, 1),
                    block_dim: (show_threads, 1, 1),
                    shared_mem_bytes: show_shared as u32,
                };
                self.timed("up_show", || {
                    launch!(
                        self.stream,
                        &self.f_up_show,
                        cfg,
                        [
                            self.p(&b.show),
                            sp.start,
                            sp.count,
                            pi,
                            qi,
                            ri,
                            self.p(&b.node_class),
                            self.p(&b.coef),
                            self.p(&b.node_river),
                            self.p(&b.reach_slot[q]),
                            self.p(&b.reach_slot[r]),
                            self.p(&b.reach[q]),
                            self.p(&b.reach[r]),
                            self.p(&b.srt_off[p]),
                            self.p(&b.srt_str[p]),
                            self.p(&b.srt_idx[p]),
                            self.p(&b.srt_off[q]),
                            self.p(&b.srt_str[q]),
                            self.p(&b.srt_idx[q]),
                            self.p(&b.srt_off[r]),
                            self.p(&b.srt_str[r]),
                            self.p(&b.srt_idx[r]),
                            self.p(&b.cpos_off[q]),
                            self.p(&b.cpos[q]),
                            self.p(&b.cpos_off[r]),
                            self.p(&b.cpos[r]),
                            self.p(&b.rank_pair),
                            self.p(&b.c1[p]),
                            self.p(&b.c2[p]),
                            self.p(&b.c1[q]),
                            self.p(&b.c2[q]),
                            self.p(&b.c1[r]),
                            self.p(&b.c2[r]),
                            self.p(&b.same[p]),
                            self.p(&b.cfv_slot),
                            self.p(&b.cfv),
                            nh_p,
                            nh_q,
                            nh_r,
                            nh_max,
                            self.show_lean as i32,
                        ]
                    )
                })?;
                if let Some(f) = &self.f_icm_order {
                    let cfg = LaunchConfig {
                        grid_dim: (sp.count as u32, 1, 1),
                        block_dim: (show_threads, 1, 1),
                        shared_mem_bytes: Self::icm_order_shared_bytes(&self.max_sorted, p) as u32,
                    };
                    self.timed("icm_order", || {
                        launch!(
                            self.stream,
                            f,
                            cfg,
                            [
                                self.p(&b.show),
                                sp.start,
                                sp.count,
                                pi,
                                self.p(&b.node_class),
                                self.p(&b.ocoef),
                                self.p(&b.node_river),
                                self.p(&b.reach_slot[q]),
                                self.p(&b.reach_slot[r]),
                                self.p(&b.reach[q]),
                                self.p(&b.reach[r]),
                                self.p(&b.srt_off[p]),
                                self.p(&b.srt_str[p]),
                                self.p(&b.srt_idx[p]),
                                self.p(&b.srt_off[q]),
                                self.p(&b.srt_str[q]),
                                self.p(&b.srt_idx[q]),
                                self.p(&b.srt_off[r]),
                                self.p(&b.srt_str[r]),
                                self.p(&b.srt_idx[r]),
                                self.p(&b.cpos_off[q]),
                                self.p(&b.cpos[q]),
                                self.p(&b.cpos_off[r]),
                                self.p(&b.cpos[r]),
                                self.p(&b.rank_pair),
                                self.p(&b.c1[p]),
                                self.p(&b.c2[p]),
                                self.p(&b.c1[q]),
                                self.p(&b.c2[q]),
                                self.p(&b.c1[r]),
                                self.p(&b.c2[r]),
                                self.p(&b.cfv_slot),
                                self.p(&b.cfv),
                                nh_q,
                                nh_r,
                                nh_max,
                            ]
                        )
                    })?;
                }
            }
            let sp = ls.chance;
            if sp.count > 0 {
                let wt_ptr = b.child_wt.as_ref().map(|x| self.p(x)).unwrap_or(null);
                self.timed("up_chance", || match &self.twins {
                    None => launch!(
                        self.stream,
                        &self.f_up_chance,
                        Self::cfg(sp.count, 0),
                        [
                            self.p(&b.chance),
                            sp.start,
                            sp.count,
                            self.p(&b.node_cs),
                            self.p(&b.children),
                            wt_ptr,
                            self.p(&b.node_cdiv),
                            self.p(&b.mask[p]),
                            self.p(&b.cfv_slot),
                            self.p(&b.cfv),
                            nh_p,
                            nh_max,
                        ]
                    ),
                    Some(t) => launch!(
                        self.stream,
                        &t.f_up_chance,
                        Self::cfg(sp.count, 0),
                        [
                            self.p(&b.chance),
                            sp.start,
                            sp.count,
                            self.p(&b.node_cs),
                            self.p(&b.children),
                            self.p(&t.perm),
                            self.p(&t.hand_perm[p]),
                            self.p(&b.node_cdiv),
                            self.p(&b.mask[p]),
                            self.p(&b.cfv_slot),
                            self.p(&b.cfv),
                            nh_p,
                            nh_max,
                        ]
                    ),
                })?;
            }
            let sp = ls.action;
            if sp.count > 0 {
                match &b.arenas {
                    DevArenas::F32 { reg, str, prd } => {
                        let prd = prd.as_ref().map(|x| self.p(&x[p])).unwrap_or(null);
                        self.timed("up_action", || {
                            launch!(
                                self.stream,
                                &self.f_up_action,
                                Self::cfg(sp.count, 0),
                                [
                                    self.p(&b.action),
                                    sp.start,
                                    sp.count,
                                    pi,
                                    mode,
                                    self.p(&b.node_player),
                                    self.p(&b.node_na),
                                    self.p(&b.node_off),
                                    self.p(&b.node_cs),
                                    self.p(&b.children),
                                    self.p(&reg[p]),
                                    prd,
                                    self.p(&str[p]),
                                    self.p(&b.lock_sigma),
                                    self.p(&b.lock_off),
                                    self.p(&b.reach_slot[p]),
                                    self.p(&b.reach[p]),
                                    self.p(&b.disc),
                                    self.p(&b.cfv_slot),
                                    self.p(&b.cfv),
                                    nh_p,
                                    nh_max,
                                ]
                            )
                        })?;
                    }
                    DevArenas::Q {
                        reg,
                        str,
                        prd,
                        rsc,
                        ssc,
                        psc,
                    } => {
                        let prd = prd.as_ref().map(|x| self.p(&x[p])).unwrap_or(null);
                        let psc = psc.as_ref().map(|x| self.p(&x[p])).unwrap_or(null);
                        let more = self.small_args(&[p]);
                        self.timed("up_action_q", || {
                            launch!(
                                self.stream,
                                &self.f_up_action_q,
                                Self::cfg(sp.count, 0),
                                [
                                    self.p(&b.action),
                                    sp.start,
                                    sp.count,
                                    pi,
                                    mode,
                                    self.p(&b.node_player),
                                    self.p(&b.node_na),
                                    self.p(&b.node_off),
                                    self.p(&b.node_cs),
                                    self.p(&b.children),
                                    self.p(&reg[p]),
                                    prd,
                                    self.p(&str[p]),
                                    self.p(&rsc[p]),
                                    psc,
                                    self.p(&ssc[p]),
                                    self.p(&b.reach_slot[p]),
                                    self.p(&b.reach[p]),
                                    self.p(&b.disc),
                                    self.p(&b.cfv_slot),
                                    self.p(&b.cfv),
                                    nh_p,
                                    nh_max,
                                ],
                                &more
                            )
                        })?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Group reaches persist between traversals only with a single group.
    fn groups_resident(&self) -> bool {
        self.sweeps.len() <= 2
    }

    /// Whole-tree down sweep for every player.
    fn down_all(&self, mode: i32) -> Result<(), String> {
        self.copy_root()?;
        for s in 0..self.sweeps.len() {
            self.down(s, mode, -1)?;
        }
        Ok(())
    }

    /// Traversal p of one iteration: refresh the reach of the player updated
    /// last, then the CFR up sweep (groups first, then the root part).
    fn traversal(&self, p: usize) -> Result<(), String> {
        let refresh = ((p + 2) % NP) as i32;
        self.down(0, 0, refresh)?;
        let group_only = if self.groups_resident() { refresh } else { -1 };
        for s in 1..self.sweeps.len() {
            self.down(s, 0, group_only)?;
            self.up(s, p, 0)?;
        }
        self.up(0, p, 0)
    }

    /// The discounts of iteration `self.iteration`. While the average runs on
    /// a clock of its own (`strat_iter`), that one weighs the average.
    fn next_discounts(&mut self) -> Discounts {
        let cards = self.spot.board.len();
        let mut d = Discounts::for_solve(self.algo, cards, self.iteration);
        if let Some(t) = &mut self.strat_iter {
            *t += 1;
            d.strat = Discounts::for_solve(self.algo, cards, *t).strat;
        }
        d
    }

    pub fn iterate(&mut self) -> Result<(), String> {
        self.iteration += 1;
        self.iters_run += 1;
        let d = self.next_discounts();
        self.stream
            .memcpy_htod(
                &[d.pos, d.neg, d.strat, f32::from_bits(self.iteration)],
                &mut self.bufs.disc,
            )
            .map_err(e)?;
        if !self.reach_current {
            self.down_all(0)?;
            self.reach_current = true;
        }
        if self.graphs.is_none() && self.iters_run > 1 && self.prof.is_none() {
            // The first iteration ran eagerly (module JIT, lazy loading);
            // capture the three traversals. Kernels read the discounts and
            // the iteration from device memory, so the graphs stay valid.
            let mut graphs = Vec::with_capacity(NP);
            for p in 0..NP {
                self.stream
                    .begin_capture(sys::CUstreamCaptureMode::CU_STREAM_CAPTURE_MODE_THREAD_LOCAL)
                    .map_err(e)?;
                let res = self.traversal(p);
                let g = self
                    .stream
                    .end_capture(sys::CUgraphInstantiate_flags::CUDA_GRAPH_INSTANTIATE_FLAG_AUTO_FREE_ON_LAUNCH)
                    .map_err(e)?;
                res?;
                graphs.push(g.ok_or("graph capture failed")?);
            }
            self.graphs = Some(graphs);
        }
        match &self.graphs {
            Some(gs) => {
                for g in gs {
                    g.launch().map_err(e)?;
                }
            }
            None => {
                for p in 0..NP {
                    self.traversal(p)?;
                }
            }
        }
        Ok(())
    }

    /// Waits for queued work.
    pub fn synchronize(&self) -> Result<(), String> {
        self.stream.synchronize().map_err(e)
    }

    fn root_values(&self, p: usize) -> Result<Vec<f32>, String> {
        let nh = self.nh[p] as usize;
        // The root is level 0, slot 0.
        let view = self.bufs.cfv.slice(0..nh);
        let mut out = vec![0f32; nh];
        self.stream.memcpy_dtoh(&view, &mut out).map_err(e)?;
        Ok(out)
    }

    /// Root values for traverser p under the average strategies (mode 1: p
    /// best responds, 2: p plays its average).
    fn eval_values(&self, p: usize, mode: i32) -> Result<Vec<f32>, String> {
        for s in 1..self.sweeps.len() {
            if !self.groups_resident() {
                self.down(s, 1, -1)?;
            }
            self.up(s, p, mode)?;
        }
        self.up(0, p, mode)?;
        self.root_values(p)
    }

    /// Root EVs and best-response gaps (chips) under the average strategy,
    /// computed on the device. Matches `MwSolver::exploitability`.
    pub fn exploitability(&mut self) -> Result<([f64; NP], [f64; NP]), String> {
        let (best, avg) = self.root_values_all()?;
        let denom = self.spot.root_triple_mass();
        let mut evs = [0f64; NP];
        let mut gaps = [0f64; NP];
        for p in 0..NP {
            let w = &self.spot.weights[p];
            let dot = |v: &[f32]| {
                w.iter()
                    .zip(v)
                    .map(|(&a, &b)| a as f64 * b as f64)
                    .sum::<f64>()
                    / denom
            };
            let br = dot(&best[p]);
            let ev = dot(&avg[p]);
            evs[p] = ev;
            gaps[p] = (br - ev).max(0.0);
        }
        Ok((evs, gaps))
    }

    /// Every player's counterfactual value per hand at the root under the
    /// average strategies: (when that player best responds, when it plays
    /// its own average). The same numbers as `MwSolver::node_values(0, ..)`
    /// with the range weights as reaches, without downloading the arenas.
    pub fn root_values_all(&mut self) -> Result<([Vec<f32>; NP], [Vec<f32>; NP]), String> {
        self.reach_current = false;
        self.copy_root()?;
        self.down(0, 1, -1)?;
        if self.groups_resident() {
            for s in 1..self.sweeps.len() {
                self.down(s, 1, -1)?;
            }
        }
        let mut best: [Vec<f32>; NP] = Default::default();
        let mut avg: [Vec<f32>; NP] = Default::default();
        for p in 0..NP {
            best[p] = self.eval_values(p, 1)?;
            avg[p] = self.eval_values(p, 2)?;
        }
        Ok((best, avg))
    }

    pub fn progress(&mut self, elapsed: f64) -> Result<MwProgress, String> {
        let (evs, gaps) = self.exploitability()?;
        let mean = gaps.iter().sum::<f64>() / NP as f64;
        Ok(MwProgress {
            iteration: self.iteration,
            gaps,
            evs,
            exploit_chips: mean,
            exploit_pct_pot: mean / self.spot.tree.config.starting_pot * 100.0,
            elapsed_secs: elapsed,
        })
    }

    /// Downloads the arenas into a CPU solver (same storage as the device)
    /// for queries, saves or further CPU iterations. Under suit isomorphism
    /// the branches not swept stay empty until `ensure_symmetric`. When EMD
    /// turn/river clustering is active, folded subtrees are populated via
    /// 3-player equity-aligned remapping.
    pub fn to_cpu(&self) -> Result<MwSolver, String> {
        self.download_cpu(true)
    }

    /// Downloads only regrets (and PCFR+ predictions), leaving average strategy
    /// sums blank — for fast two-stage coarse-to-fine warm starts where Stage 2
    /// accumulates a clean unclustered average strategy with an auto-decoupled
    /// quadratic strategy clock.
    pub fn to_cpu_regrets(&self) -> Result<MwSolver, String> {
        self.download_cpu(false)
    }

    fn download_cpu(&self, include_strat: bool) -> Result<MwSolver, String> {
        let mut s = MwSolver::new(self.spot.clone(), self.storage);
        s.algo = self.algo;
        s.iteration = self.iteration;
        s.use_isomorphism = self.use_iso;
        if self.twins.is_some() {
            s.mark_sym_dirty();
        }
        let ds = self.spot.tree.data_size;
        let nn = self.spot.tree.nodes.len();
        let st = &self.stream;
        let mut preds: Option<[Store; NP]> = None;
        match &self.bufs.arenas {
            DevArenas::F32 { reg, str, prd } => {
                let get = |dev: &CudaSlice<f32>, store: &mut Store, p: usize| {
                    let Store::F32(buf) = store else {
                        unreachable!()
                    };
                    download(st, dev, &self.runs[p], buf.as_mut_slice())
                };
                for p in 0..NP {
                    get(&reg[p], &mut s.regrets[p], p)?;
                    if include_strat {
                        get(&str[p], &mut s.strat[p], p)?;
                    }
                }
                if let Some(pr) = prd {
                    let mut host: [Store; NP] = std::array::from_fn(|p| Store::f32(ds[p]));
                    for p in 0..NP {
                        get(&pr[p], &mut host[p], p)?;
                    }
                    preds = Some(host);
                }
            }
            DevArenas::Q {
                reg,
                str,
                prd,
                rsc,
                ssc,
                psc,
            } => {
                let signed =
                    |dev: &CudaSlice<i16>, sc: &CudaSlice<f32>, store: &mut Store, p: usize| {
                        let Store::I16 { q, scale } = store else {
                            unreachable!()
                        };
                        download(st, dev, &self.runs[p], q.as_mut_slice())?;
                        st.memcpy_dtoh(&sc.slice(0..nn), scale.as_mut_slice())
                            .map_err(e)
                    };
                for p in 0..NP {
                    signed(&reg[p], &rsc[p], &mut s.regrets[p], p)?;
                    if include_strat {
                        let Store::U16 { q, scale } = &mut s.strat[p] else {
                            unreachable!()
                        };
                        download(st, &str[p], &self.runs[p], q.as_mut_slice())?;
                        st.memcpy_dtoh(&ssc[p].slice(0..nn), scale.as_mut_slice())
                            .map_err(e)?;
                    }
                }
                if let Some(small) = &self.small {
                    small.download_river(st, &mut s)?;
                }
                if let (Some(pr), Some(ps)) = (prd, psc) {
                    let mut host: [Store; NP] = std::array::from_fn(|p| Store::i16(ds[p], nn));
                    for p in 0..NP {
                        signed(&pr[p], &ps[p], &mut host[p], p)?;
                    }
                    preds = Some(host);
                }
            }
        }
        s.preds = preds.map(Box::new);
        if !self.river_cluster_copies.is_empty() || !self.turn_cluster_copies.is_empty() {
            let rcopies: Vec<_> = self
                .river_cluster_copies
                .iter()
                .map(|c| (c.src_child, c.dst_child, c.src_dealt, c.dst_dealt))
                .collect();
            let tcopies: Vec<_> = self
                .turn_cluster_copies
                .iter()
                .map(|c| (c.src_child, c.dst_child, c.src_dealt, c.dst_dealt))
                .collect();
            s.expand_clusters_equity_remapped(
                &rcopies,
                &tcopies,
                true,
                include_strat,
                self.algo == Algorithm::PcfrPlus,
            );
        }
        Ok(s)
    }
}

/// Entries moved at once between a device arena and the scattered parts of
/// the host's.
const STAGE: usize = 16 << 20;

/// Copies one player's device arena to its places in the full tree's arena.
fn download<T: DeviceRepr + Copy + Default>(
    stream: &Arc<CudaStream>,
    dev: &CudaSlice<T>,
    runs: &[Run],
    host: &mut [T],
) -> Result<(), String> {
    if let [r] = runs {
        // One piece (always so without suit isomorphism): straight across.
        return stream
            .memcpy_dtoh(
                &dev.slice(r.dev..r.dev + r.len),
                &mut host[r.host..r.host + r.len],
            )
            .map_err(e);
    }
    let total = runs.last().map_or(0, |r| r.dev + r.len);
    let mut stage = vec![T::default(); STAGE.min(total)];
    let mut at = 0;
    for from in (0..total).step_by(STAGE) {
        let to = (from + STAGE).min(total);
        stream
            .memcpy_dtoh(&dev.slice(from..to), &mut stage[..to - from])
            .map_err(e)?;
        while let Some(r) = runs.get(at).filter(|r| r.dev < to) {
            let (a, b) = (r.dev.max(from), (r.dev + r.len).min(to));
            host[r.host + a - r.dev..r.host + b - r.dev]
                .copy_from_slice(&stage[a - from..b - from]);
            if r.dev + r.len > to {
                break; // the rest of this run comes with the next piece
            }
            at += 1;
        }
    }
    Ok(())
}

/// The parts of a full arena that the device holds, in device order.
fn gather<T: Copy>(runs: &[Run], host: &[T]) -> Vec<T> {
    let mut v = Vec::with_capacity(runs.iter().map(|r| r.len).sum());
    for r in runs {
        v.extend_from_slice(&host[r.host..r.host + r.len]);
    }
    v
}

/// Uploads one player's arena, held in the full tree's layout.
fn upload_runs<T: DeviceRepr + ValidAsZeroBits + Copy>(
    stream: &Arc<CudaStream>,
    runs: &[Run],
    host: &[T],
) -> Result<CudaSlice<T>, String> {
    match runs {
        [r] => upload(stream, &host[r.host..r.host + r.len], 1),
        _ => upload(stream, &gather(runs, host), 1),
    }
}

/// Device arenas: zeros, or uploaded from a CPU solver (converted to the
/// device storage when the modes differ).
fn upload_arenas(
    stream: &Arc<CudaStream>,
    spot: &MwSpot,
    layout: &Layout,
    runs: &[Vec<Run>; NP],
    storage: Storage,
    algo: Algorithm,
    init: Option<&MwSolver>,
) -> Result<DevArenas, String> {
    let ds = layout.data_size;
    let nn = spot.tree.nodes.len();
    let pcfr = algo == Algorithm::PcfrPlus;
    // which: 0 regrets, 1 strategy sums, 2 predictions
    let source = |p: usize, which: usize| -> Option<&Store> {
        let s = init?;
        match which {
            0 => Some(&s.regrets[p]),
            1 => Some(&s.strat[p]),
            _ => s.preds.as_ref().map(|pr| &pr[p]),
        }
    };
    match storage {
        Storage::F32 => {
            let arena = |p: usize, which: usize| -> Result<CudaSlice<f32>, String> {
                match source(p, which) {
                    None => upload::<f32>(stream, &[], ds[p] as usize),
                    Some(Store::F32(b)) => upload_runs(stream, &runs[p], b.as_slice()),
                    Some(store) => upload(stream, &decode(spot, layout, p, store), 1),
                }
            };
            let three = |which: usize| -> Result<[CudaSlice<f32>; NP], String> {
                Ok([arena(0, which)?, arena(1, which)?, arena(2, which)?])
            };
            Ok(DevArenas::F32 {
                reg: three(0)?,
                str: three(1)?,
                prd: if pcfr { Some(three(2)?) } else { None },
            })
        }
        Storage::Compressed => {
            let signed =
                |p: usize, which: usize| -> Result<(CudaSlice<i16>, CudaSlice<f32>), String> {
                    match source(p, which) {
                        None => Ok((
                            upload::<i16>(stream, &[], ds[p] as usize)?,
                            upload::<f32>(stream, &[], nn)?,
                        )),
                        Some(Store::I16 { q, scale }) => Ok((
                            upload_runs(stream, &runs[p], q.as_slice())?,
                            upload(stream, scale.as_slice(), nn)?,
                        )),
                        Some(store) => {
                            let (q, sc) =
                                encode(spot, layout, p, store, 0i16, crate::store::encode_i16);
                            Ok((upload(stream, &q, 1)?, upload(stream, &sc, nn)?))
                        }
                    }
                };
            let unsigned = |p: usize| -> Result<(CudaSlice<u16>, CudaSlice<f32>), String> {
                match source(p, 1) {
                    None => Ok((
                        upload::<u16>(stream, &[], ds[p] as usize)?,
                        upload::<f32>(stream, &[], nn)?,
                    )),
                    Some(Store::U16 { q, scale }) => Ok((
                        upload_runs(stream, &runs[p], q.as_slice())?,
                        upload(stream, scale.as_slice(), nn)?,
                    )),
                    Some(store) => {
                        let (q, sc) =
                            encode(spot, layout, p, store, 0u16, crate::store::encode_u16);
                        Ok((upload(stream, &q, 1)?, upload(stream, &sc, nn)?))
                    }
                }
            };
            let [r0, r1, r2] = [signed(0, 0)?, signed(1, 0)?, signed(2, 0)?];
            let [s0, s1, s2] = [unsigned(0)?, unsigned(1)?, unsigned(2)?];
            let (prd, psc) = if pcfr {
                let [p0, p1, p2] = [signed(0, 2)?, signed(1, 2)?, signed(2, 2)?];
                (Some([p0.0, p1.0, p2.0]), Some([p0.1, p1.1, p2.1]))
            } else {
                (None, None)
            };
            Ok(DevArenas::Q {
                reg: [r0.0, r1.0, r2.0],
                rsc: [r0.1, r1.1, r2.1],
                str: [s0.0, s1.0, s2.0],
                ssc: [s0.1, s1.1, s2.1],
                prd,
                psc,
            })
        }
    }
}

/// Device arenas of a solve in small numbers: zeros, or a CPU solver's
/// 16-bit ones.
fn upload_small(
    stream: &Arc<CudaStream>,
    spot: &MwSpot,
    layout: &Layout,
    runs: &[Vec<Run>; NP],
    river: RiverMode,
    init: Option<&MwSolver>,
) -> Result<(DevArenas, Small), String> {
    if init.is_some_and(|s| s.storage != Storage::Compressed) {
        return Err("small numbers start from a 16-bit solve".into());
    }
    if !river.is_compact() {
        let algo = Algorithm::Dcfr;
        let arenas = upload_arenas(stream, spot, layout, runs, Storage::Compressed, algo, init)?;
        let small = Small {
            river,
            arenas: None,
            split: SplitRiver::default(),
        };
        return Ok((arenas, small));
    }
    let split = layout.split_river(spot);
    let nn = spot.tree.nodes.len();
    let scale = |store: Option<&Store>| match store {
        Some(Store::I16 { scale, .. } | Store::U16 { scale, .. }) => {
            upload(stream, scale.as_slice(), nn)
        }
        _ => upload(stream, &[], nn),
    };
    let early = |p: usize| &split.parts[0][p];
    let regrets = |p: usize| match init.map(|s| &s.regrets[p]) {
        Some(Store::I16 { q, .. }) => upload_runs(stream, &early(p).runs, q.as_slice()),
        _ => upload::<i16>(stream, &[], early(p).len),
    };
    let sums = |p: usize| match init.map(|s| &s.strat[p]) {
        Some(Store::U16 { q, .. }) => upload_runs(stream, &early(p).runs, q.as_slice()),
        _ => upload::<u16>(stream, &[], early(p).len),
    };
    let last = |which: usize, p: usize| -> Result<CudaSlice<u8>, String> {
        let part = &split.parts[1][p];
        let store = init.map(|s| {
            if which == 0 {
                &s.regrets[p]
            } else {
                &s.strat[p]
            }
        });
        match store {
            None => upload::<u8>(stream, &[], part.len * river.river_bytes(which)),
            Some(store) => upload(stream, &pack_river(river, store, which, &part.runs)?, 1),
        }
    };
    let reg = |p: usize| scale(init.map(|s| &s.regrets[p]));
    let strat = |p: usize| scale(init.map(|s| &s.strat[p]));
    let arenas = DevArenas::Q {
        reg: [regrets(0)?, regrets(1)?, regrets(2)?],
        str: [sums(0)?, sums(1)?, sums(2)?],
        prd: None,
        rsc: [reg(0)?, reg(1)?, reg(2)?],
        ssc: [strat(0)?, strat(1)?, strat(2)?],
        psc: None,
    };
    let rivers = [
        [last(0, 0)?, last(0, 1)?, last(0, 2)?],
        [last(1, 0)?, last(1, 1)?, last(1, 2)?],
    ];
    let small = Small {
        river,
        arenas: Some(rivers),
        split,
    };
    Ok((arenas, small))
}

/// One player's river numbers of a 16-bit arena, as the device's river arena.
fn pack_river(
    river: RiverMode,
    store: &Store,
    which: usize,
    runs: &[Run],
) -> Result<Vec<u8>, String> {
    let (host, _) = small::numbers(store)?;
    let width = river.river_bytes(which);
    let mut out = vec![0u8; runs.iter().map(|r| r.len).sum::<usize>() * width];
    let mut rest = out.as_mut_slice();
    let mut pieces = Vec::with_capacity(runs.len());
    for r in runs {
        let (to, after) = rest.split_at_mut(r.len * width);
        pieces.push((&host[r.host..r.host + r.len], to));
        rest = after;
    }
    pieces
        .into_par_iter()
        .for_each(|(from, to)| river.encode(from, which, to));
    Ok(out)
}

/// `download` for a river arena.
fn unpack_river(
    stream: &Arc<CudaStream>,
    river: RiverMode,
    dev: &CudaSlice<u8>,
    which: usize,
    runs: &[Run],
    mut host: &mut [u16],
) -> Result<(), String> {
    let width = river.river_bytes(which);
    let total = runs.last().map_or(0, |r| r.dev + r.len);
    let mut stage = vec![0u8; STAGE.min(total * width)];
    // `host` is what lies past `done` in the full arena: runs come in order
    let (mut at, mut done) = (0, 0);
    for from in (0..total).step_by(STAGE / width) {
        let to = (from + STAGE / width).min(total);
        let bytes = &mut stage[..(to - from) * width];
        let view = dev.slice(from * width..to * width);
        stream.memcpy_dtoh(&view, bytes).map_err(e)?;
        let mut pieces = Vec::new();
        while let Some(r) = runs.get(at).filter(|r| r.dev < to) {
            let (a, b) = (r.dev.max(from), (r.dev + r.len).min(to));
            let start = r.host + a - r.dev;
            let (_, rest) = std::mem::take(&mut host).split_at_mut(start - done);
            let (piece, rest) = rest.split_at_mut(b - a);
            pieces.push((&bytes[(a - from) * width..(b - from) * width], piece));
            (host, done) = (rest, start + b - a);
            if r.dev + r.len > to {
                break; // the rest of this run comes with the next piece
            }
            at += 1;
        }
        pieces
            .into_par_iter()
            .for_each(|(from, to)| river.decode(from, which, to));
    }
    Ok(())
}

/// Every swept action node of player p: (node, offset in the full arena,
/// offset on the device, entries).
fn for_nodes(spot: &MwSpot, layout: &Layout, p: usize, mut f: impl FnMut(u32, u64, usize, usize)) {
    let nh = spot.hands[p].len();
    for (i, n) in spot.tree.nodes.iter().enumerate() {
        if n.kind == KIND_ACTION && n.player as usize == p && layout.swept(i) {
            f(
                i as u32,
                n.data_offset,
                layout.data_offset[i] as usize,
                n.num_children as usize * nh,
            );
        }
    }
}

/// One player's swept nodes as f32, in device order.
fn decode(spot: &MwSpot, layout: &Layout, p: usize, store: &Store) -> Vec<f32> {
    let mut out = vec![0f32; layout.data_size[p] as usize];
    for_nodes(spot, layout, p, |i, host, dev, k| unsafe {
        store.read_f32(i, host, k, &mut out[dev..dev + k])
    });
    out
}

/// One player's swept nodes as 16-bit entries in device order, with the
/// scales by node.
fn encode<T: Copy>(
    spot: &MwSpot,
    layout: &Layout,
    p: usize,
    store: &Store,
    zero: T,
    enc: impl Fn(&[f32], &mut [T]) -> f32,
) -> (Vec<T>, Vec<f32>) {
    let mut q = vec![zero; layout.data_size[p] as usize];
    let mut sc = vec![0f32; spot.tree.nodes.len()];
    let mut buf = Vec::new();
    for_nodes(spot, layout, p, |i, host, dev, k| {
        buf.resize(k, 0f32);
        unsafe { store.read_f32(i, host, k, &mut buf) };
        sc[i as usize] = enc(&buf, &mut q[dev..dev + k]);
    });
    (q, sc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        multiway::{MwSpotConfig, MwTreeConfig},
        tree::parse_sizes,
    };

    /// PTX compiles (needs libnvrtc, not a device).
    #[test]
    fn kernels_compile() {
        for source in [include_str!("kernels.cu"), SMALL_KERNELS] {
            cudarc::nvrtc::compile_ptx_with_opts(
                source,
                cudarc::nvrtc::CompileOptions {
                    arch: Some("compute_86"),
                    ..Default::default()
                },
            )
            .expect("multiway kernels compile");
        }
    }

    const R0: &str = "AA,KK,QQ,JJ,TT,99,AK,AQ,KQ,QJ,JT,T9s,98s,87s,A5s";
    const R1: &str = "QQ-77,AQ,AJ,KQ,KJs,QJs,JTs,T9s,98s,A4s,A3s";
    const R2: &str = "AA-88,AK,AQ,AJs,KQs,KJs,QJs,JTs,65s,54s";

    fn spot(board: &str, stacks: [f64; 3], bets: &str, raises: &str, rake: f64) -> Arc<MwSpot> {
        let mut t = MwTreeConfig::uniform(
            30.0,
            stacks[0],
            &parse_sizes(bets).unwrap(),
            &parse_sizes(raises).unwrap(),
        );
        t.stacks = stacks;
        t.rake_pct = rake;
        t.rake_cap = if rake > 0.0 { 3.0 } else { 0.0 };
        let c = MwSpotConfig {
            board: board.into(),
            ranges: [R0, R1, R2].map(String::from),
            tree: t,
            seats: None,
        };
        Arc::new(MwSpot::new(c).unwrap())
    }

    /// A tournament spot: payouts and the stacks of players outside the hand.
    fn icm_spot(
        board: &str,
        stacks: [f64; 3],
        bets: &str,
        raises: &str,
        payouts: &[f64],
        others: &[f64],
    ) -> Arc<MwSpot> {
        let mut t = MwTreeConfig::uniform(
            30.0,
            stacks[0],
            &parse_sizes(bets).unwrap(),
            &parse_sizes(raises).unwrap(),
        );
        t.stacks = stacks;
        t.icm = Some(crate::icm::postflop::PostflopIcm {
            payouts: payouts.to_vec(),
            behind: None,
            others: others.to_vec(),
            field_groups: vec![],
            bounties: None,
        });
        let c = MwSpotConfig {
            board: board.into(),
            ranges: [R0, R1, R2].map(String::from),
            tree: t,
            seats: None,
        };
        Arc::new(MwSpot::new(c).unwrap())
    }

    /// The same spot in a progressive knockout: `heads` on the three players
    /// and the same on everyone else together.
    fn with_bounties(spot: &MwSpot, heads: [f64; 3]) -> Arc<MwSpot> {
        let mut c = spot.config.clone();
        c.tree.icm.as_mut().unwrap().bounties = Some(crate::icm::bounty::Bounties {
            start: 0.0,
            seats: heads.to_vec(),
            elsewhere: heads.iter().sum(),
            paid: 0.5,
        });
        Arc::new(MwSpot::new(c).unwrap())
    }

    fn opts(storage: Storage, group: Option<usize>) -> MwGpuOptions {
        MwGpuOptions {
            storage: Some(storage),
            budget_bytes: None,
            max_cards_per_group: group,
            ..Default::default()
        }
    }

    /// Device exploitability equals the CPU's on the downloaded arenas.
    fn assert_eval_matches(g: &mut MwGpuSolver, label: &str) {
        let tol = 2e-4 * g.spot.tree.config.starting_pot;
        let (ev_g, gap_g) = g.exploitability().unwrap();
        let (ev_c, gap_c) = g.to_cpu().unwrap().exploitability();
        for p in 0..NP {
            assert!(
                (ev_g[p] - ev_c[p]).abs() < tol,
                "{label} ev p{p}: gpu {} cpu {}",
                ev_g[p],
                ev_c[p]
            );
            assert!(
                (gap_g[p] - gap_c[p]).abs() < tol,
                "{label} gap p{p}: gpu {} cpu {}",
                gap_g[p],
                gap_c[p]
            );
        }
    }

    /// A CPU solver with random strategy sums (regrets zero).
    fn random_strategies(sp: &Arc<MwSpot>, seed: u64) -> MwSolver {
        let mut c = MwSolver::new(sp.clone(), Storage::F32);
        c.use_isomorphism = false;
        let mut x = 0x9E37_79B9_7F4A_7C15u64 ^ seed;
        for p in 0..NP {
            let Store::F32(b) = &mut c.strat[p] else {
                unreachable!()
            };
            for v in b.as_mut_slice() {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *v = (x >> 40) as f32 / (1u64 << 24) as f32;
            }
        }
        c
    }

    fn eval_cases() -> Vec<Arc<MwSpot>> {
        let final_table = icm_spot(
            "9h9d8c8s",
            [20.0, 60.0, 45.0],
            "75 a",
            "a",
            &[40.0, 25.0, 15.0, 10.0, 10.0],
            &[30.0, 50.0],
        );
        let bounties = with_bounties(&final_table, [12.0, 3.0, 6.0]);
        vec![
            spot("9h9d8c8s", [60.0; 3], "75", "100", 0.0),
            spot("Ks9d4c7h", [20.0, 120.0, 60.0], "50 a", "a", 0.05),
            spot("Ks9d4c7h2s", [100.0; 3], "50 100", "100", 0.0),
            spot("QsQd3c3h", [100.0; 3], "33 a", "a", 0.05),
            // ICM: the opponents' order matters (busts, side pots, folds).
            icm_spot(
                "Ks9d4c7h2s",
                [25.0, 140.0, 60.0],
                "50 a",
                "a",
                &[50.0, 30.0, 20.0],
                &[],
            ),
            final_table,
            bounties,
        ]
    }

    /// Terminal and traversal math alone: random strategy sums, then BR and
    /// EV values on both engines (no CFR dynamics involved), for every
    /// storage and with the river cards swept in groups.
    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_eval_matches_cpu_random_strategies() {
        for (ci, sp) in eval_cases().into_iter().enumerate() {
            let c = random_strategies(&sp, ci as u64);
            let (ev_c, gap_c) = c.exploitability();
            let tol = 2e-4 * sp.tree.config.starting_pot;
            let mut g = MwGpuSolver::from_solver_with(&c, &opts(Storage::F32, None)).unwrap();
            let (ev_g, gap_g) = g.exploitability().unwrap();
            for p in 0..NP {
                assert!(
                    (ev_g[p] - ev_c[p]).abs() < tol,
                    "case {ci} ev p{p}: gpu {} cpu {}",
                    ev_g[p],
                    ev_c[p]
                );
                assert!(
                    (gap_g[p] - gap_c[p]).abs() < tol,
                    "case {ci} gap p{p}: gpu {} cpu {}",
                    gap_g[p],
                    gap_c[p]
                );
            }
            for (storage, group) in [
                (Storage::F32, Some(5)),
                (Storage::Compressed, None),
                (Storage::Compressed, Some(3)),
            ] {
                let mut g = MwGpuSolver::from_solver_with(&c, &opts(storage, group)).unwrap();
                let label = format!("case {ci} {storage:?} groups {}", g.num_groups());
                assert_eval_matches(&mut g, &label);
            }
        }
    }

    /// Iterations: for each storage and grouping, the device's
    /// exploitability matches the CPU's on its arenas, before and after
    /// further iterations (reach refresh after an evaluation), and the run
    /// tracks the CPU solver's convergence.
    fn check(sp: Arc<MwSpot>, algo: Algorithm, iters: u32) {
        let mut c = MwSolver::new(sp.clone(), Storage::F32);
        c.algo = algo;
        c.use_isomorphism = false;
        for _ in 0..iters {
            c.iterate();
        }
        let e_c = c.progress(0.0).exploit_pct_pot;
        for (storage, group) in [
            (Storage::F32, None),
            (Storage::F32, Some(4)),
            (Storage::Compressed, None),
            (Storage::Compressed, Some(4)),
        ] {
            let mut g = MwGpuSolver::with_options(sp.clone(), algo, &opts(storage, group)).unwrap();
            let label = format!("{algo:?} {storage:?} groups {}", g.num_groups());
            for _ in 0..iters {
                g.iterate().unwrap();
            }
            assert_eval_matches(&mut g, &label);
            let e_g = g.progress(0.0).unwrap().exploit_pct_pot;
            println!("{label}: gpu {e_g:.4}% cpu {e_c:.4}% after {iters}");
            // Same dynamics, different rounding: runs drift apart where regrets
            // are exactly zero, so only the convergence level is compared.
            assert!(
                (e_g - e_c).abs() < 0.3 * e_c + 0.05,
                "{label}: gpu {e_g}% cpu {e_c}% pot"
            );
            g.iterate().unwrap();
            assert_eval_matches(&mut g, &format!("{label} after eval"));
        }
    }

    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_matches_cpu_river() {
        check(
            spot("Ks9d4c7h2s", [100.0; 3], "50 100", "100", 0.0),
            Algorithm::Dcfr,
            30,
        );
    }

    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_matches_cpu_turn_side_pots_rake() {
        check(
            spot("Ks9d4c7h", [20.0, 120.0, 60.0], "50 a", "a", 0.05),
            Algorithm::Dcfr,
            30,
        );
    }

    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_matches_cpu_icm_turn() {
        check(
            icm_spot(
                "Ks9d4c7h",
                [20.0, 120.0, 60.0],
                "50 a",
                "a",
                &[50.0, 30.0, 20.0],
                &[35.0],
            ),
            Algorithm::Dcfr,
            30,
        );
    }

    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_matches_cpu_turn_pcfr() {
        check(
            spot("Ks9d4c7h", [90.0; 3], "66", "a", 0.0),
            Algorithm::PcfrPlus,
            30,
        );
    }

    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_matches_cpu_paired_turn() {
        check(
            spot("9h9d8c8s", [60.0; 3], "75", "100", 0.0),
            Algorithm::Dcfr,
            30,
        );
    }

    /// Every regret of two f32 solvers agrees to rounding: 1e-4 of the
    /// decision's largest regret, or of `floor` where that is larger.
    fn assert_regrets_match(x: &MwSolver, y: &MwSolver, floor: f32, label: &str) {
        for p in 0..NP {
            let (Store::F32(u), Store::F32(v)) = (&x.regrets[p], &y.regrets[p]) else {
                unreachable!()
            };
            let nh = x.spot.hands[p].len();
            let nodes = x.spot.tree.nodes.iter();
            for n in nodes.filter(|n| n.kind == KIND_ACTION && n.player as usize == p) {
                let from = n.data_offset as usize;
                let r = from..from + n.num_children as usize * nh;
                let (u, v) = (&u.as_slice()[r.clone()], &v.as_slice()[r]);
                let scale = u.iter().fold(floor, |m, x| m.max(x.abs()));
                for (s, t) in u.iter().zip(v) {
                    assert!(
                        (s - t).abs() <= 1e-4 * scale,
                        "{label}: p{p} regret {s} vs {t} (node scale {scale})"
                    );
                }
            }
        }
    }

    /// Boards whose suits can be swapped: two suits off the board, a pair's
    /// two suits, two pairs, trips, one-suit boards, and a flop.
    const TWIN_BOARDS: [(&str, usize); 6] = [
        ("Ks9s4s7s", 6),
        ("Ks9s4c7s", 2),
        ("9h9d8c8s", 4),
        ("9h9d4c4s2h", 2),
        ("9h9d9c4s", 6),
        ("Ks9s4c", 2),
    ];

    /// Suit isomorphism is only a shortcut: the first iteration's regrets
    /// equal the full tree's, on the branches swept and on the twins,
    /// and the accuracy the device reports is the one a sweep of every
    /// branch finds, for every storage and grouping.
    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_isomorphism_matches_full_tree() {
        for (board, swaps) in TWIN_BOARDS {
            let sp = spot(board, [60.0; 3], "50", "a", 0.05);
            assert_eq!(sp.suit_perms.len(), swaps, "{board}");
            let full = MwGpuOptions {
                no_isomorphism: true,
                ..opts(Storage::F32, None)
            };
            let mut a = MwGpuSolver::with_options(sp.clone(), Algorithm::Dcfr, &full).unwrap();
            a.iterate().unwrap();
            // The full tree with every twin branch replaced by a copy of the
            // one that stands for it: what the merged sweep must reproduce.
            let every = a.to_cpu().unwrap();
            let mut copied = a.to_cpu().unwrap();
            copied.use_isomorphism = true;
            copied.mark_sym_dirty();
            copied.ensure_symmetric();
            // The full tree itself treats twins alike only to rounding: the
            // two branches add the same numbers in another order, and at
            // decisions hardly ever reached little else is left of a regret.
            assert_regrets_match(&every, &copied, 1e-2, board);
            for group in [None, Some(4)] {
                let o = opts(Storage::F32, group);
                let mut b = MwGpuSolver::with_options(sp.clone(), Algorithm::Dcfr, &o).unwrap();
                assert!(b.device_bytes() <= a.device_bytes());
                b.iterate().unwrap();
                let mut y = b.to_cpu().unwrap();
                y.ensure_symmetric();
                assert_regrets_match(&copied, &y, 1e-3, board);
            }
            for _ in 1..40 {
                a.iterate().unwrap();
            }
            let ea = a.progress(0.0).unwrap().exploit_pct_pot;
            for (storage, group) in [(Storage::F32, None), (Storage::Compressed, Some(4))] {
                let o = opts(storage, group);
                let mut b = MwGpuSolver::with_options(sp.clone(), Algorithm::Dcfr, &o).unwrap();
                for _ in 0..40 {
                    b.iterate().unwrap();
                }
                let label = format!("{board} {storage:?} groups {}", b.num_groups());
                let (ev, gap) = b.exploitability().unwrap();
                let mut c = b.to_cpu().unwrap();
                c.ensure_symmetric();
                c.use_isomorphism = false;
                let mut c = MwGpuSolver::from_solver_with(&c, &opts(storage, None)).unwrap();
                assert!(c.twins.is_none());
                let (ev_c, gap_c) = c.exploitability().unwrap();
                for p in 0..NP {
                    let tol = 2e-4 * sp.tree.config.starting_pot;
                    assert!((ev[p] - ev_c[p]).abs() < tol, "{label} ev p{p}");
                    assert!((gap[p] - gap_c[p]).abs() < tol, "{label} gap p{p}");
                }
                let eb = b.progress(0.0).unwrap().exploit_pct_pot;
                println!("{label}: {eb:.4}% pot, full tree {ea:.4}%");
                assert!(eb < 1.3 * ea + 0.05, "{label}: {eb}% vs full tree {ea}%");
            }
        }
    }

    /// Without a device: what is swept, and where it lies in the full arena.
    #[test]
    fn plan_leaves_out_suit_twins() {
        for (board, swaps) in TWIN_BOARDS.into_iter().chain([("Ks9d4c", 1)]) {
            let sp = spot(board, [60.0; 3], "50", "a", 0.0);
            assert_eq!(sp.suit_perms.len(), swaps, "{board}");
            let full = Layout::build(&sp, false, None, None).unwrap();
            let layout = Layout::build(&sp, true, None, None).unwrap();
            assert_eq!(full.data_size, sp.tree.data_size);
            assert_eq!(full.order.len(), sp.tree.nodes.len());
            assert_eq!(full.runs(&sp).map(|r| r.len()), [1; NP]);
            let whole = swaps == 1 || sp.board.len() == 5;
            assert_eq!(layout.twins.is_none(), whole);
            assert_eq!(layout.order.len() == sp.tree.nodes.len(), whole);
            for (n, node) in sp.tree.nodes.iter().enumerate() {
                assert!(!full.twins.is_some() && full.data_offset[n] == node.data_offset);
                if node.kind != KIND_CHANCE || !layout.swept(n) {
                    continue;
                }
                for c in 0..52usize {
                    let at = node.children_start as usize + c;
                    let own = sp.tree.children[at];
                    let read = layout.children(&sp)[at];
                    assert_eq!(own == SENTINEL, read == SENTINEL);
                    if own == SENTINEL {
                        continue;
                    }
                    assert!(layout.swept(read as usize), "{board}: {c} reads a gap");
                    let k = layout.twins.as_ref().map_or(0, |t| t.perm[at] as usize);
                    let twin = crate::cards::permute_card(c as u8, &sp.suit_perms[k]);
                    let path = |n: u32| full.dealt[n as usize].cards;
                    let last = layout.dealt[n].len as usize;
                    assert_eq!(path(read)[last], twin);
                    assert_eq!(path(read)[..last], path(own)[..last]);
                    assert_eq!(k == 0, own == read);
                }
            }
            // Host arenas squeeze onto the device and back into place.
            let runs = layout.runs(&sp);
            for p in 0..NP {
                let host: Vec<u32> = (0..sp.tree.data_size[p] as u32).collect();
                let dev = gather(&runs[p], &host);
                assert_eq!(dev.len() as u64, layout.data_size[p]);
                for_nodes(&sp, &layout, p, |_, h, d, k| {
                    assert_eq!(dev[d..d + k], host[h as usize..h as usize + k]);
                });
            }
            let (all, swept) = (sp.tree.nodes.len(), layout.order.len());
            println!("{board}: {swept} of {all} nodes, {} runs", runs[0].len());
        }
    }

    /// Grouped sweeps do the same arithmetic as resident ones: first-iteration
    /// regrets agree to rounding (later iterations drift apart chaotically,
    /// like GPU and CPU runs, where regrets sit at exactly zero), and both
    /// runs converge alike.
    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_groups_match_resident() {
        let sp = spot("Ks9d4c7h", [90.0; 3], "66", "a", 0.0);
        let mut a =
            MwGpuSolver::with_options(sp.clone(), Algorithm::Dcfr, &opts(Storage::F32, None))
                .unwrap();
        let mut b =
            MwGpuSolver::with_options(sp.clone(), Algorithm::Dcfr, &opts(Storage::F32, Some(3)))
                .unwrap();
        assert!(a.num_groups() == 1 && b.num_groups() > 1);
        a.iterate().unwrap();
        b.iterate().unwrap();
        assert_regrets_match(&a.to_cpu().unwrap(), &b.to_cpu().unwrap(), 1e-3, "groups");
        for _ in 1..150 {
            a.iterate().unwrap();
            b.iterate().unwrap();
        }
        let ea = a.progress(0.0).unwrap().exploit_pct_pot;
        let eb = b.progress(0.0).unwrap().exploit_pct_pot;
        assert!(
            (ea - eb).abs() < 0.2 * ea.max(eb) + 0.02,
            "resident {ea}% vs grouped {eb}% pot"
        );
    }

    /// Compressed arenas move between host and device unchanged.
    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_compressed_round_trip() {
        // The second board is held without the twins' branches.
        for board in ["Ks9d4c7h", "Ks9s4c7s"] {
            let sp = spot(board, [90.0; 3], "66", "a", 0.0);
            let mut c = MwSolver::new(sp.clone(), Storage::Compressed);
            c.algo = Algorithm::PcfrPlus;
            for _ in 0..5 {
                c.iterate();
            }
            c.ensure_symmetric();
            let g = MwGpuSolver::from_solver_with(&c, &opts(Storage::Compressed, Some(6))).unwrap();
            let mut d = g.to_cpu().unwrap();
            d.ensure_symmetric();
            let same = |x: &Store, y: &Store| match (x, y) {
                (Store::I16 { q: a, scale: s }, Store::I16 { q: b, scale: t }) => {
                    a.as_slice() == b.as_slice() && s.as_slice() == t.as_slice()
                }
                (Store::U16 { q: a, scale: s }, Store::U16 { q: b, scale: t }) => {
                    a.as_slice() == b.as_slice() && s.as_slice() == t.as_slice()
                }
                _ => false,
            };
            for p in 0..NP {
                assert!(same(&c.regrets[p], &d.regrets[p]), "{board} regrets p{p}");
                assert!(same(&c.strat[p], &d.strat[p]), "{board} strat p{p}");
                assert!(
                    same(&c.preds.as_ref().unwrap()[p], &d.preds.as_ref().unwrap()[p]),
                    "{board} preds p{p}"
                );
            }
        }
    }

    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_turn_converges() {
        let s = spot("Ks9d4c7h", [90.0; 3], "66", "a", 0.0);
        for (storage, group) in [(Storage::F32, None), (Storage::Compressed, Some(5))] {
            let mut g =
                MwGpuSolver::with_options(s.clone(), Algorithm::Dcfr, &opts(storage, group))
                    .unwrap();
            for _ in 0..150 {
                g.iterate().unwrap();
            }
            let e = g.progress(0.0).unwrap().exploit_pct_pot;
            assert!(e < 1.0, "{storage:?}: gpu turn exploitability {e}% pot");
        }
    }

    /// A small flop: turn cards swept in groups on compressed arenas, the
    /// layout big trees use.
    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_flop_grouped_compressed() {
        let sp = spot("Ks9d4c", [60.0; 3], "50", "a", 0.0);
        let mut g = MwGpuSolver::with_options(
            sp.clone(),
            Algorithm::Dcfr,
            &opts(Storage::Compressed, Some(8)),
        )
        .unwrap();
        println!("{}", g.describe());
        assert!(g.num_groups() > 1);
        for _ in 0..40 {
            g.iterate().unwrap();
        }
        assert_eval_matches(&mut g, "flop");
        let e = g.progress(0.0).unwrap().exploit_pct_pot;
        println!("flop after 40: {e:.3}% pot");
        assert!(e < 5.0, "flop exploitability {e}% pot");
    }

    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_mw_emd_clustering_and_two_stage_converge() {
        // Test suit-iso flop board through Stage 1 (EMD 16T/16R) -> to_cpu_regrets
        // -> Stage 2 (unclustered with suit-iso + auto-decoupled strategy clock).
        let sp = spot("Ks9s4c", [60.0; 3], "50", "a", 0.0);
        let coarse_opts = MwGpuOptions::two_stage_coarse(sp.tree.root_street, None);
        let fine_opts = MwGpuOptions::two_stage_fine(None);

        let mut g1 = MwGpuSolver::with_options(sp.clone(), Algorithm::Dcfr, &coarse_opts).unwrap();
        assert!(!g1.turn_cluster_copies.is_empty());
        assert!(!g1.river_cluster_copies.is_empty());
        let coarse_bytes = g1.device_bytes();
        for _ in 0..30 {
            g1.iterate().unwrap();
        }
        let warm = g1.to_cpu_regrets().unwrap();
        drop(g1);

        let mut g2 = MwGpuSolver::from_solver_with(&warm, &fine_opts).unwrap();
        assert_eq!(
            g2.strat_iter,
            Some(0),
            "regret-only warm start must auto-decouple MW strategy clock"
        );
        assert!(
            coarse_bytes < g2.device_bytes() / 2,
            "expected >2x VRAM reduction in Stage 1 ({} vs {})",
            coarse_bytes,
            g2.device_bytes()
        );
        for _ in 0..40 {
            g2.iterate().unwrap();
        }
        let pr = g2.progress(0.0).unwrap();
        println!(
            "MW two-stage 30+40: stage1 {:.1} MB, stage2 {:.1} MB, exploit {:.3}% pot",
            coarse_bytes as f64 / 1e6,
            g2.device_bytes() as f64 / 1e6,
            pr.exploit_pct_pot
        );
        assert!(
            pr.exploit_pct_pot < 2.0,
            "MW two-stage did not converge: {:.3}% pot",
            pr.exploit_pct_pot
        );
    }

    /// Planning alone (no device): grouping kicks in under a small budget
    /// and fails cleanly under a tiny one.
    #[test]
    fn plan_groups_under_budget() {
        let sp = spot("Ks9d4c", [60.0; 3], "50", "a", 0.0);
        let layout = Layout::build(&sp, true, None, None).unwrap();
        let rivers = terminals(&sp, &layout).river_keys.len();
        let o = MwGpuOptions::default();
        let (full, min) = estimate_device_bytes(&sp, Algorithm::Dcfr);
        assert!(min < full);
        let (s, _, g, b) = choose(&sp, &layout, Algorithm::Dcfr, full, &o, rivers).unwrap();
        assert_eq!((s, g.len()), (Storage::F32, 1));
        assert!(b.total() <= full);
        let (s, _, g, b) = choose(&sp, &layout, Algorithm::Dcfr, min, &o, rivers).unwrap();
        println!("full {full}, min {min}: {s:?}, {} groups, {b:?}", g.len());
        assert!(
            g.len() > 1 && b.total() <= min,
            "{} groups, {} > {}",
            g.len(),
            b.total(),
            min
        );
        let plan = Plan::build(&sp, &layout, terminals(&sp, &layout), &g).unwrap();
        assert_eq!(plan.sweeps.len(), g.len() + 1);
        let c = MwGpuOptions {
            storage: Some(Storage::Compressed),
            ..Default::default()
        };
        let (_, _, g, b) = choose(&sp, &layout, Algorithm::Dcfr, min, &c, rivers).unwrap();
        assert!(b.total() <= min && g.len() <= 49);
        assert!(choose(&sp, &layout, Algorithm::Dcfr, min / 4, &o, rivers).is_err());
    }

    fn small_opts(river: RiverMode, group: Option<usize>) -> MwGpuOptions {
        MwGpuOptions {
            max_cards_per_group: group,
            small: SmallNumbers::Always(river),
            ..Default::default()
        }
    }

    /// Small numbers change nothing for a spot that fits without them, and
    /// go on where today's smallest layout stops (planning alone, no device).
    #[test]
    fn small_numbers_only_when_nothing_else_fits() {
        let sp = spot("Ks9d4c7h", [60.0; 3], "50 100", "a", 0.0);
        let algo = Algorithm::Dcfr;
        let layout = Layout::build(&sp, true, None, None).unwrap();
        let rivers = terminals(&sp, &layout).river_keys.len();
        let never = MwGpuOptions::default();
        let to_fit = MwGpuOptions {
            small: SmallNumbers::ToFit,
            ..Default::default()
        };
        let (full, min, small) = estimate_with_small(&sp, algo);
        assert_eq!(estimate_device_bytes(&sp, algo), (full, min));
        assert!(small < min, "{small} against {min}");
        let (min, small) = (min - HEADROOM, small - HEADROOM);
        let mut seen = Vec::new();
        for step in 0..=40 {
            let budget = small + (full - small) / 40 * step;
            let (a, b) = (
                choose(&sp, &layout, algo, budget, &never, rivers),
                choose(&sp, &layout, algo, budget, &to_fit, rivers),
            );
            let (storage, river, groups, bytes) = b.unwrap();
            assert!(bytes.total() <= budget);
            match a {
                Ok(a) => {
                    assert!(river.is_none());
                    assert_eq!((a.0, a.2), (storage, groups));
                }
                Err(_) => {
                    assert!(budget < min);
                    seen.push(river.unwrap());
                }
            }
        }
        // the least memory takes the smallest numbers, more of it better ones
        assert_eq!(seen[0], RiverMode::CompactU8Sqrt);
        let rank = |m: &RiverMode| RiverMode::ALL.iter().position(|x| x == m);
        assert!(seen.windows(2).all(|w| rank(&w[1]) <= rank(&w[0])));
        assert!(choose(&sp, &layout, algo, small - 1, &to_fit, rivers).is_err());
        // PCFR+ has predictions, which small numbers do not hold
        let pcfr = Algorithm::PcfrPlus;
        assert!(choose(&sp, &layout, pcfr, small, &to_fit, rivers).is_err());
    }

    /// The river's own arenas and the 16-bit ones hold every swept node once,
    /// and the plan counts exactly their bytes.
    #[test]
    fn split_river_covers_every_node_once() {
        for (board, iso) in [("Ks9d4c", true), ("9h9d8c", true), ("9h9d8c", false)] {
            let sp = spot(board, [40.0; 3], "50", "a", 0.0);
            let layout = Layout::build(&sp, iso, None, None).unwrap();
            let split = layout.split_river(&sp);
            let whole = layout.runs(&sp);
            let mut entries = [0u64; 2];
            for p in 0..NP {
                let mut hosts: Vec<Run> = Vec::new();
                for (part, total) in split.parts.iter().zip(&mut entries) {
                    let mut at = 0;
                    for r in &part[p].runs {
                        assert_eq!(r.dev, at);
                        at += r.len;
                    }
                    assert_eq!(at, part[p].len);
                    *total += at as u64;
                    hosts.extend(&part[p].runs);
                }
                hosts.sort_by_key(|r| r.host);
                assert!(hosts.windows(2).all(|w| w[0].host + w[0].len <= w[1].host));
                let sum = |runs: &[Run]| runs.iter().map(|r| r.len).sum::<usize>();
                assert_eq!(sum(&hosts), sum(&whole[p]));
            }
            let scales = sp.tree.nodes.len() as u64 * 24;
            for (river, bytes) in RiverMode::ALL.into_iter().zip([4, 3, 2]) {
                assert_eq!(
                    small_arena_bytes(&sp, &layout, river),
                    entries[0] * 4 + entries[1] * bytes + scales
                );
            }
        }
    }

    /// The device's values in small numbers are the CPU's on the downloaded
    /// arenas, whole and in card groups, before and after more iterations,
    /// and a solve taken up again from the download goes on from there.
    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_small_numbers_match_the_cpu() {
        for (ci, sp) in eval_cases().into_iter().enumerate() {
            for river in RiverMode::ALL {
                for group in [None, Some(4)] {
                    let o = small_opts(river, group);
                    let algo = Algorithm::Dcfr;
                    let mut g = MwGpuSolver::with_options(sp.clone(), algo, &o).unwrap();
                    let label = format!("case {ci} {}", g.describe());
                    for _ in 0..12 {
                        g.iterate().unwrap();
                    }
                    assert_eval_matches(&mut g, &label);
                    g.iterate().unwrap();
                    assert_eval_matches(&mut g, &format!("{label} after eval"));
                    let mut cpu = g.to_cpu().unwrap();
                    let before = g.exploitability().unwrap();
                    let mut back = MwGpuSolver::from_solver_with(&cpu, &o).unwrap();
                    // the kernels add up in any order: not to the last bit
                    let after = back.exploitability().unwrap();
                    let tol = 1e-5 * sp.tree.config.starting_pot;
                    for p in 0..NP {
                        assert!((before.0[p] - after.0[p]).abs() < tol, "{label} again");
                        assert!((before.1[p] - after.1[p]).abs() < tol, "{label} again");
                    }
                    cpu.ensure_symmetric();
                    back.iterate().unwrap();
                    assert_eval_matches(&mut back, &format!("{label} taken up again"));
                }
            }
        }
    }

    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_small_numbers_converge() {
        let sp = spot("Ks9d4c7h", [90.0; 3], "66", "a", 0.0);
        let run = |o: &MwGpuOptions| {
            let mut g = MwGpuSolver::with_options(sp.clone(), Algorithm::Dcfr, o).unwrap();
            for _ in 0..200 {
                g.iterate().unwrap();
            }
            let e = g.progress(0.0).unwrap().exploit_pct_pot;
            println!("{}: {e:.4}% pot", g.describe());
            e
        };
        let today = run(&MwGpuOptions::default());
        for (river, slack) in RiverMode::ALL.into_iter().zip([1.1, 1.15, 1.6]) {
            let e = run(&small_opts(river, Some(5)));
            assert!(e < today * slack + 0.02, "{river:?}: {e}% against {today}%");
        }
    }

    /// Through the whole ladder: today's layouts while they fit, bit for bit
    /// the same solve, then small numbers.
    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_small_numbers_only_to_fit() {
        let sp = spot("Ks9d4c", [60.0; 3], "50", "a", 0.0);
        let algo = Algorithm::Dcfr;
        let (full, min, small) = estimate_with_small(&sp, algo);
        let host = MwSolver::new(sp.clone(), Storage::Compressed);
        for (budget, fits) in [(full, true), (min, true), (small - HEADROOM, false)] {
            let o = |small| MwGpuOptions {
                budget_bytes: Some(budget),
                small,
                ..Default::default()
            };
            let mut g = MwGpuSolver::from_solver_with(&host, &o(SmallNumbers::ToFit)).unwrap();
            println!("{budget}: {}", g.describe());
            assert_eq!(g.small.is_none(), fits);
            assert!(g.device_bytes() <= budget);
            let never = MwGpuSolver::from_solver_with(&host, &o(SmallNumbers::Never));
            assert_eq!(never.is_ok(), fits);
            for _ in 0..8 {
                g.iterate().unwrap();
            }
            assert_eval_matches(&mut g, "ladder");
            if let Ok(mut never) = never {
                assert_eq!(never.describe(), g.describe());
                for _ in 0..8 {
                    never.iterate().unwrap();
                }
            }
        }
    }
}
