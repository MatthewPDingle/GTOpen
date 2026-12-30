//! The learned value of a flop that three players see (the "three-player
//! leaf net", tools/leafnet3).
//!
//! A flop three players see is priced as a check-down: each class's
//! showdown share of the pot against the other two ranges
//! ([`super::three_way`]). Solved three-player flops show what that leaves
//! out: the first seat to act loses about 4% of the pot against a
//! check-down and the last gains 1.5%, and single hands are off by much
//! more. The net predicts that difference per class and seat, as a fraction
//! of the pot, from the three ranges in flop action order and the pot's
//! numbers; the solve adds `pot x correction` to the check-down value, the
//! way the heads-up leaf net's correction is added to the balanced value
//! ([`super::leaf_model`]).
//!
//! On for a game that names a shipped net (`PreflopConfig::leaf_net_3p`,
//! [`SHIPPED_NETS_3P`]) or, for research, when the environment names a net
//! file (`LEAF_NET_3P=path`); only under realization "leafnet". A game that
//! names none keeps the check-down, as every game built before the net
//! shipped does. A flop with a side pot, or with nobody's chips behind, keeps
//! the check-down value. With tournament payouts the correction changes the
//! share of the pot, and [`super::icm`] turns that into prize money as it
//! does the check-down's; it learned from flops played for chips. The GPU
//! engine runs the net on the card and adds its output there (gpu/leaf3.rs);
//! the code here is its reference, and the way of a solve on the processor.
//!
//! The file is the heads-up net's container (`tools/datagen/leafnet_io.py`)
//! with 517 inputs and 507 outputs; `tools/leafnet3/pool3.py` defines the
//! layout, and [`LeafNet3::features`] builds the same numbers.
use std::{cmp::Ordering, path::Path, sync::Arc};

use rayon::prelude::*;

use super::{
    equity::{class_prob, NUM_CLASSES},
    leafnet::{pot_type_for_raises, Layer, Member},
    PreflopSolver, KIND_ACTION, KIND_POT_SHARE,
};

const MAGIC: &[u8; 8] = b"GTOLEAF1";
/// The numbers of the pot among the net's inputs.
pub(crate) const META: usize = 10;
const SEATS: usize = 3;
/// The net's inputs: three ranges, then the ten numbers of the pot.
pub const INPUTS3: usize = SEATS * NUM_CLASSES + META;
/// The net's outputs: a correction per class for the first seat to act on
/// the flop, then the second, then the last.
pub const OUTPUTS3: usize = SEATS * NUM_CLASSES;
const NO_SLOT: u32 = u32::MAX;
/// A correction is kept within this share of the pot either way. Solved
/// flops, averaged over flops, stay far inside it; a net asked about
/// ranges unlike any it was trained on should not be able to do worse.
pub(crate) const MAX_CORRECTION: f32 = 1.0;

/// A three-player net that ships in cache/.
pub struct ShippedNet3 {
    pub name: &'static str,
    pub file: &'static str,
    pub desc: &'static str,
}

/// The shipped three-player nets, newest first.
///
/// v1 (2026-12-21) averages three nets trained with two layers of 512 units.
/// A flop-aware teacher model, fitted on the pool's 2,579 solved
/// three-player flops, gave a value to 129,194 practice flops: random ranges
/// as the pool has them and the three-way ranges of solved Preflop Lab
/// games. The nets learned that value averaged over flops (tools/leafnet3,
/// `real.py` run "all"). The file leaves out the unused hidden units.
pub const SHIPPED_NETS_3P: [ShippedNet3; 1] = [ShippedNet3 {
    name: "v1",
    file: "leaf_net_3p_v1.bin",
    desc: "shipped with GTOpen: mean of three nets, trained on solved three-player flops of the pool and on the three-way ranges of solved preflop games",
}];

/// The shipped three-player net of that name (`PreflopConfig::leaf_net_3p`).
pub fn shipped3(name: &str) -> Result<&'static ShippedNet3, String> {
    SHIPPED_NETS_3P
        .iter()
        .find(|n| n.name == name)
        .ok_or_else(|| {
            let names: Vec<&str> = SHIPPED_NETS_3P.iter().map(|n| n.name).collect();
            format!(
                "three-player leaf net \"{name}\" is not a shipped net ({})",
                names.join(", ")
            )
        })
}

/// A loaded three-player leaf net (one net, or the mean of several).
pub struct LeafNet3 {
    pub header: serde_json::Value,
    members: Vec<Member>,
}

/// The inputs after the ranges: ln pot, ln stack, ln(stack / pot), 10 x rake
/// fraction, rake cap / pot, raked (0/1), the pot type one-hot
/// (`leafnet::POT_TYPES`).
fn pot_inputs(
    pot_bb: f64,
    stack_bb: f64,
    rake_frac: f64,
    rake_cap_bb: f64,
    pot_type: usize,
) -> [f32; META] {
    let mut x = [0f32; META];
    let numbers = [
        pot_bb.ln(),
        stack_bb.ln(),
        (stack_bb / pot_bb).ln(),
        10.0 * rake_frac,
        rake_cap_bb / pot_bb,
        if rake_frac > 0.0 { 1.0 } else { 0.0 },
    ];
    for (x, v) in x.iter_mut().zip(numbers) {
        *x = v as f32;
    }
    if let Some(x) = x.get_mut(numbers.len() + pot_type) {
        *x = 1.0;
    }
    x
}

impl LeafNet3 {
    /// The members' weights as slices, for the GPU engine.
    #[cfg(feature = "card")]
    pub(crate) fn member_refs(&self) -> Vec<super::leafnet::MemberRef<'_>> {
        self.members.iter().map(Member::as_ref).collect()
    }

    /// The layer sizes of each member after removing unused hidden units.
    pub fn working_sizes(&self) -> Vec<Vec<usize>> {
        self.members.iter().map(Member::sizes).collect()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let mut net = Self::parse(bytes)?;
        for member in &mut net.members {
            // The three-player loader also flushes subnormal input means.
            for v in &mut member.mu {
                if v.abs() < f32::MIN_POSITIVE {
                    *v = 0.0;
                }
            }
            member.tidy();
        }
        Ok(net)
    }

    /// The file as written, before tidying the members.
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 12 || &bytes[..8] != MAGIC {
            return Err("not a GTOpen leaf net file".into());
        }
        let hlen = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        let body = 12 + hlen;
        if bytes.len() < body {
            return Err("leaf net header is truncated".into());
        }
        let header: serde_json::Value = serde_json::from_slice(&bytes[12..body])
            .map_err(|e| format!("leaf net header: {e}"))?;
        if header["players"].as_u64() != Some(SEATS as u64) {
            return Err("not a three-player leaf net (its header has no \"players\": 3)".into());
        }
        let sizes_of = |v: &serde_json::Value| -> Result<Vec<usize>, String> {
            let sizes: Vec<usize> = v
                .as_array()
                .ok_or("leaf net header has no sizes")?
                .iter()
                .map(|v| v.as_u64().map(|x| x as usize))
                .collect::<Option<_>>()
                .ok_or("leaf net sizes must be integers")?;
            if sizes.len() < 2
                || sizes[0] != INPUTS3
                || *sizes.last().unwrap() != OUTPUTS3
                || sizes.contains(&0)
            {
                return Err(format!(
                    "leaf net sizes {sizes:?} do not match the three-player layout ({INPUTS3} inputs, {OUTPUTS3} outputs)"
                ));
            }
            Ok(sizes)
        };
        let all_sizes: Vec<Vec<usize>> = match header.get("ensemble") {
            None => vec![sizes_of(&header["sizes"])?],
            Some(list) => {
                let list = list
                    .as_array()
                    .filter(|l| !l.is_empty())
                    .ok_or("leaf net ensemble must list its members' sizes")?;
                list.iter().map(sizes_of).collect::<Result<_, _>>()?
            }
        };
        let data = &bytes[body..];
        if !data.len().is_multiple_of(4) {
            return Err("leaf net data is not whole f32 values".into());
        }
        let mut values = data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c));
        let mut take = |n: usize| -> Result<Vec<f32>, String> {
            let v: Vec<f32> = values.by_ref().take(n).collect();
            if v.len() != n {
                return Err("leaf net data is truncated".into());
            }
            if v.iter().any(|x| !x.is_finite()) {
                return Err("leaf net has invalid numbers".into());
            }
            Ok(v)
        };
        let mut members = Vec::new();
        for sizes in &all_sizes {
            let mu = take(sizes[0])?;
            let sd = take(sizes[0])?;
            if sd.iter().any(|s| s.abs() < f32::MIN_POSITIVE) {
                return Err("leaf net has invalid numbers".into());
            }
            let mut layers = Vec::new();
            for win in sizes.windows(2) {
                let w = take(win[0] * win[1])?;
                let b = take(win[1])?;
                layers.push(Layer::new(win[0], w, b));
            }
            members.push(Member { mu, sd, layers });
        }
        if values.next().is_some() {
            return Err("leaf net data has unexpected trailing values".into());
        }
        Ok(LeafNet3 { header, members })
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, String> {
        let p = path.as_ref();
        let bytes = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        Self::from_bytes(&bytes).map_err(|e| format!("{}: {e}", p.display()))
    }

    /// A shipped net by its name, from cache/.
    pub fn load_shipped(name: &str) -> Result<Arc<Self>, String> {
        let file = shipped3(name)?.file;
        Self::load(crate::files::shipped(&format!("cache/{file}")))
            .map(Arc::new)
            .map_err(|e| format!("three-player leaf net {name}: {e}"))
    }

    /// The input vector, exactly as `tools/leafnet3/pool3.py` builds it:
    /// each range (per-class frequencies on any scale, seats in flop action
    /// order) scaled so its largest weight is 1 and rounded to three
    /// decimals, as the pool's ranges are; then the pot's numbers
    /// (`pot_inputs`).
    pub fn features(
        range: [&[f32]; SEATS],
        pot_bb: f64,
        stack_bb: f64,
        rake_frac: f64,
        rake_cap_bb: f64,
        pot_type: usize,
    ) -> Vec<f32> {
        let mut x = Vec::with_capacity(INPUTS3);
        for r in range {
            let max = r.iter().cloned().fold(0f32, f32::max);
            let scale = if max > 0.0 { 1.0 / max } else { 0.0 };
            x.extend(r.iter().map(|w| (w * scale * 1000.0).round() / 1000.0));
        }
        x.extend(pot_inputs(
            pot_bb,
            stack_bb,
            rake_frac,
            rake_cap_bb,
            pot_type,
        ));
        x
    }

    /// The net's output for one input vector: per class what the hand is
    /// worth above its check-down share, as a fraction of the pot, for the
    /// first seat to act, then the second, then the last.
    pub fn correction(&self, x: &[f32]) -> Vec<f32> {
        assert_eq!(x.len(), INPUTS3);
        self.correction_batch(x)
    }

    /// `correction` for many inputs at once, back to back like the outputs.
    /// Same numbers, but the weights are read once per batch.
    pub fn correction_batch(&self, xs: &[f32]) -> Vec<f32> {
        assert!(
            xs.len().is_multiple_of(INPUTS3),
            "three-player leaf net batch length {} is not a multiple of {INPUTS3}",
            xs.len()
        );
        if xs.is_empty() {
            return Vec::new();
        }
        // Preserve exact pre-batching accumulation from `+0.0` before ensemble
        // scaling so both `-0.0` normalization (`+0.0 + (-0.0) == +0.0`) and
        // negative subnormal underflow (`-min_subnormal * 0.5 == -0.0`) match
        // bit-for-bit for every member count.
        let mut sum = vec![0f32; xs.len() / INPUTS3 * OUTPUTS3];
        for m in &self.members {
            let h = m.outputs(xs, INPUTS3);
            for (s, v) in sum.iter_mut().zip(&h) {
                *s += v;
            }
        }
        let inv = 1.0 / self.members.len() as f32;
        sum.iter_mut().for_each(|s| *s *= inv);
        sum
    }
}

/// A net whose output ignores its input: `bias[k]` for output k. For tests
/// of the solver's use of the net.
#[cfg(test)]
pub(crate) fn constant_net3(bias: &[f32]) -> LeafNet3 {
    assert_eq!(bias.len(), OUTPUTS3);
    LeafNet3 {
        header: serde_json::json!({"players": 3, "sizes": [INPUTS3, 1, OUTPUTS3]}),
        members: vec![Member {
            mu: vec![0.0; INPUTS3],
            sd: vec![1.0; INPUTS3],
            layers: vec![
                Layer::new(INPUTS3, vec![0.0; INPUTS3], vec![0.0]),
                Layer::new(1, vec![0.0; OUTPUTS3], bias.to_vec()),
            ],
        }],
    }
}

pub(crate) struct Leaf3State {
    pub(crate) net: Arc<LeafNet3>,
    /// Per node: index of its learned terminal, or NO_SLOT.
    pub(crate) slot: Vec<u32>,
    /// Per learned terminal: its node and its seats in flop action order.
    pub(crate) nodes: Vec<u32>,
    pub(crate) seats: Vec<[u8; SEATS]>,
    /// Corrections, terminal-major: [terminal][seat in flop order][169].
    /// Empty until the first refresh (pricing is then a plain check-down).
    pub(crate) corr: Vec<f32>,
    pub(crate) refreshes: u32,
    /// Iterations between refreshes (the heads-up net's schedule).
    pub(crate) interval: u32,
    /// The iteration whose average strategies `corr` was computed for.
    pub(crate) fresh_at: Option<u32>,
    /// Bumped whenever `corr` changes or resets (the GPU engine tracks it).
    pub(crate) version: u32,
}

/// Summary of one refresh, for logs and tests.
#[derive(Debug, Clone, Default)]
pub struct Leaf3Refresh {
    /// Learned terminals that all three players reach with positive mass.
    pub priced: usize,
    pub terminals: usize,
    /// Reach-weighted mean |correction| and largest |correction|, fraction of the pot.
    pub mean_abs: f64,
    pub max_abs: f64,
    /// Reach-weighted share of hands whose correction the net put past
    /// MAX_CORRECTION, so it was cut there. `max_abs` alone says little: one
    /// class a seat hardly ever holds at one flop hardly ever reached sets it.
    pub cut: f64,
}

impl PreflopSolver {
    /// The game's own three-player net (`leaf_net_3p`), else the research
    /// switch's (called from `new` under realization "leafnet").
    pub(super) fn install_leaf3(&mut self) -> Result<(), String> {
        match self.cfg.leaf_net_3p.clone() {
            Some(name) => {
                let net = LeafNet3::load_shipped(&name)?;
                self.install_leaf3_net(net)
            }
            None => self.install_leaf3_from_env(),
        }
    }

    /// `LEAF_NET_3P=path`: price three-player flops with that net.
    fn install_leaf3_from_env(&mut self) -> Result<(), String> {
        match std::env::var("LEAF_NET_3P") {
            Ok(p) if !p.trim().is_empty() => {
                let net = LeafNet3::load(p.trim()).map_err(|e| format!("LEAF_NET_3P: {e}"))?;
                self.install_leaf3_net(Arc::new(net))?;
                let note = format!(
                    "three-player flops priced with the three-player leaf net {}",
                    p.trim()
                );
                eprintln!("{note}");
                if !self.realization_note.is_empty() {
                    self.realization_note.push_str("; ");
                }
                self.realization_note.push_str(&note);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Use a specific three-player net (tests; research).
    pub fn install_leaf3_net(&mut self, net: Arc<LeafNet3>) -> Result<(), String> {
        if self.cfg.realization != "leafnet" {
            return Err(
                "the three-player leaf net is only used under realization \"leafnet\"".into(),
            );
        }
        if self.multiway.is_none() {
            return Err(
                "the three-player leaf net needs this game's multiway equity model (an old save has none)"
                    .into(),
            );
        }
        let order = self.postflop_order();
        let mut slot = vec![NO_SLOT; self.nodes.len()];
        let (mut nodes, mut seats) = (Vec::new(), Vec::new());
        for (i, nd) in self.nodes.iter().enumerate() {
            if nd.kind != KIND_POT_SHARE
                || nd.live.count_ones() != SEATS as u32
                || !nd.side_pots.is_empty()
            {
                continue;
            }
            let live: Vec<usize> = order
                .iter()
                .cloned()
                .filter(|&q| nd.live & (1 << q) != 0)
                .collect();
            let left = live
                .iter()
                .map(|&q| self.cfg.left(q, nd.invested[q]))
                .fold(f64::MAX, f64::min);
            if (left / nd.pot).partial_cmp(&1e-9) != Some(Ordering::Greater) {
                continue; // all in: no postflop play to learn
            }
            slot[i] = nodes.len() as u32;
            nodes.push(i as u32);
            seats.push([live[0] as u8, live[1] as u8, live[2] as u8]);
        }
        self.leaf3 = Some(Box::new(Leaf3State {
            net,
            slot,
            nodes,
            seats,
            corr: Vec::new(),
            refreshes: 0,
            interval: super::leaf_model::refresh_interval(),
            fresh_at: None,
            version: 0,
        }));
        Ok(())
    }

    /// The learned correction of class values at a three-player flop
    /// terminal for seat `p`, as a fraction of the pot (None: a plain
    /// check-down).
    #[inline]
    pub(super) fn leaf3_correction(&self, node: usize, p: usize) -> Option<&[f32]> {
        let at = self.leaf3_correction_start(node, p)?;
        self.leaf3.as_ref()?.corr.get(at..at + NUM_CLASSES)
    }

    /// Where it starts in the corrections of all terminals.
    #[inline]
    pub(super) fn leaf3_correction_start(&self, node: usize, p: usize) -> Option<usize> {
        let st = self.leaf3.as_ref()?;
        let k = *st.slot.get(node)?;
        if k == NO_SLOT {
            return None;
        }
        let side = st.seats[k as usize].iter().position(|&q| q as usize == p)?;
        Some((k as usize * SEATS + side) * NUM_CLASSES)
    }

    /// How many three-player flop terminals the net prices (None without it).
    pub fn leaf3_terminals(&self) -> Option<usize> {
        self.leaf3.as_ref().map(|st| st.nodes.len())
    }

    pub fn leaf3_refresh_due(&self, iteration: u32) -> bool {
        self.leaf3
            .as_ref()
            .is_some_and(|st| iteration > 0 && iteration.is_multiple_of(st.interval))
    }

    /// True when the average strategies have moved on since the three-player
    /// net was last run on them (always false without it).
    pub fn leaf3_values_stale(&self) -> bool {
        self.leaf3
            .as_ref()
            .is_some_and(|st| self.iteration > 0 && st.fresh_at != Some(self.iteration))
    }

    /// Changes whenever the three-player corrections do (or reset).
    pub fn leaf3_version(&self) -> u32 {
        self.leaf3.as_ref().map_or(0, |st| st.version)
    }

    /// Bring the three-player corrections to the current average strategies
    /// if they were computed for an earlier iteration (when a solve ends).
    pub fn leaf3_settle(&mut self, force: bool) {
        let stale = self
            .leaf3
            .as_ref()
            .is_some_and(|st| force || (self.iteration > 0 && st.fresh_at != Some(self.iteration)));
        if stale {
            self.refresh_leaf3_values();
        }
    }

    /// Run the net on the current average strategies and price the
    /// three-player flop terminals with its output from here on.
    pub fn refresh_leaf3_values(&mut self) -> Option<Leaf3Refresh> {
        let st = self.leaf3.as_ref()?;
        // reaches of the three seats at every learned terminal, under the average strategies
        let mut at: Vec<Option<[Vec<f32>; SEATS]>> = vec![None; st.nodes.len()];
        let mut reaches: Vec<Vec<f32>> = self.root_reaches();
        self.leaf3_walk(0, &mut reaches, st, &mut at);
        let per = SEATS * NUM_CLASSES;
        let mut flat = vec![0f32; st.nodes.len() * per];
        for (out, trio) in flat.chunks_mut(per).zip(&at) {
            if let Some(trio) = trio {
                for (side, r) in trio.iter().enumerate() {
                    out[side * NUM_CLASSES..(side + 1) * NUM_CLASSES].copy_from_slice(r);
                }
            }
        }
        self.refresh_leaf3_from(&flat)
    }

    /// The stack behind at a learned terminal: the shortest of its three seats'.
    fn leaf3_stack(&self, node: usize, seats: &[u8; SEATS]) -> f64 {
        let nd = &self.nodes[node];
        seats
            .iter()
            .map(|&q| self.cfg.left(q as usize, nd.invested[q as usize]))
            .fold(f64::MAX, f64::min)
    }

    /// The pot's numbers among the net's inputs, per learned terminal: they
    /// do not change while a game solves, so the GPU engine uploads them once.
    #[cfg(feature = "card")]
    pub(crate) fn leaf3_pot_inputs(&self) -> Option<Vec<f32>> {
        let st = self.leaf3.as_ref()?;
        let mut out = Vec::with_capacity(st.nodes.len() * META);
        for (&node, seats) in st.nodes.iter().zip(&st.seats) {
            let nd = &self.nodes[node as usize];
            out.extend(pot_inputs(
                self.felt_pot(nd),
                self.leaf3_stack(node as usize, seats),
                self.cfg.rake_pct / 100.0,
                self.cfg.rake_cap,
                pot_type_for_raises(nd.raises),
            ));
        }
        Some(out)
    }

    /// Take the corrections the GPU engine worked out for the average
    /// strategies of `fresh_at` (None: they have moved since).
    #[cfg(feature = "card")]
    pub(crate) fn leaf3_apply_gpu_snapshot(&mut self, corr: Vec<f32>, fresh_at: Option<u32>) {
        if let Some(st) = self.leaf3.as_mut() {
            st.corr = corr;
            st.refreshes += 1;
            st.fresh_at = fresh_at;
            st.version = st.version.wrapping_add(1);
        }
    }

    /// Run the net on the learned terminals' reaches under the average
    /// strategies and price the terminals with its output from here on.
    /// `reach` is laid out as the corrections are: [terminal][seat in flop
    /// order][169], each class weighted by how often it is dealt
    /// (`class_prob`) times the seat's probability of the line.
    fn refresh_leaf3_from(&mut self, reach: &[f32]) -> Option<Leaf3Refresh> {
        let mut st = self.leaf3.take()?;
        let per = SEATS * NUM_CLASSES;
        let terminals = st.nodes.len();
        assert_eq!(reach.len(), terminals * per, "three-player reaches");
        let mut corr = vec![0f32; terminals * per];
        // Scale batch size with thread count (matching `leaf_model.rs`) so small
        // three-player trees still fan out across cores while large trees amortize
        // weight reads up to 32 terminals per batch.
        let batch_size = terminals
            .div_ceil(rayon::current_num_threads())
            .clamp(4, 32);
        // Per-terminal (joint reach, joint * abs, max |c|, joint * cut) filled in parallel,
        // then reduced strictly in terminal order `0..terminals` so reported aggregates are
        // deterministic and independent of thread count or batch size.
        let mut term_stats: Vec<Option<(f64, f64, f64, f64)>> = vec![None; terminals];
        corr.par_chunks_mut(batch_size * per)
            .zip(reach.par_chunks(batch_size * per))
            .zip(term_stats.par_chunks_mut(batch_size))
            .enumerate()
            .for_each(|(batch, ((out, reach), stats_out))| {
                // the terminals that all three players reach, and the net's inputs there
                let (mut live, mut xs) = (Vec::new(), Vec::new());
                for (k, trio) in reach.chunks_exact(per).enumerate() {
                    let trio: [&[f32]; SEATS] = std::array::from_fn(|side| {
                        &trio[side * NUM_CLASSES..(side + 1) * NUM_CLASSES]
                    });
                    let mass = trio.map(|r| r.iter().sum::<f32>());
                    if mass
                        .iter()
                        .any(|m| m.partial_cmp(&1e-12) != Some(Ordering::Greater))
                    {
                        continue;
                    }
                    let at = batch * batch_size + k;
                    let nd = &self.nodes[st.nodes[at] as usize];
                    let range = trio.map(|r| -> [f32; NUM_CLASSES] {
                        std::array::from_fn(|h| r[h] / class_prob(h))
                    });
                    xs.extend(LeafNet3::features(
                        [&range[0], &range[1], &range[2]],
                        self.felt_pot(nd),
                        self.leaf3_stack(st.nodes[at] as usize, &st.seats[at]),
                        self.cfg.rake_pct / 100.0,
                        self.cfg.rake_cap,
                        pot_type_for_raises(nd.raises),
                    ));
                    live.push((k, trio, mass));
                }
                if live.is_empty() {
                    return;
                }
                let ys = st.net.correction_batch(&xs);
                for ((k, trio, mass), y) in live.into_iter().zip(ys.chunks_exact(per)) {
                    let out = &mut out[k * per..(k + 1) * per];
                    let joint: f64 = mass.iter().map(|&m| m as f64).product();
                    let (mut abs, mut max, mut cut) = (0f64, 0f64, 0f64);
                    for side in 0..SEATS {
                        for h in 0..NUM_CLASSES {
                            let raw = y[side * NUM_CLASSES + h];
                            let c = raw.clamp(-MAX_CORRECTION, MAX_CORRECTION);
                            out[side * NUM_CLASSES + h] = c;
                            let w = (trio[side][h] / mass[side]) as f64;
                            abs += w * c.abs() as f64 / SEATS as f64;
                            if raw.abs() > MAX_CORRECTION {
                                cut += w / SEATS as f64;
                            }
                            if w > 0.0 {
                                max = max.max(c.abs() as f64);
                            }
                        }
                    }
                    stats_out[k] = Some((joint, joint * abs, max, joint * cut));
                }
            });
        let sums = term_stats.into_iter().flatten().fold(
            (0usize, 0f64, 0f64, 0f64, 0f64),
            |a, (joint, abs, max, cut)| (a.0 + 1, a.1 + joint, a.2 + abs, a.3.max(max), a.4 + cut),
        );
        st.corr = corr;
        st.refreshes += 1;
        st.fresh_at = Some(self.iteration);
        st.version = st.version.wrapping_add(1);
        let stats = Leaf3Refresh {
            priced: sums.0,
            terminals: st.nodes.len(),
            mean_abs: if sums.1 > 0.0 { sums.2 / sums.1 } else { 0.0 },
            max_abs: sums.3,
            cut: if sums.1 > 0.0 { sums.4 / sums.1 } else { 0.0 },
        };
        self.leaf3 = Some(st);
        Some(stats)
    }

    fn leaf3_walk(
        &self,
        node: usize,
        reaches: &mut [Vec<f32>],
        st: &Leaf3State,
        at: &mut [Option<[Vec<f32>; SEATS]>],
    ) {
        let nd = &self.nodes[node];
        if nd.kind != KIND_ACTION {
            let k = st.slot[node];
            if k != NO_SLOT {
                at[k as usize] = Some(st.seats[k as usize].map(|q| reaches[q as usize].clone()));
            }
            return;
        }
        let actor = nd.actor as usize;
        if reaches[actor].iter().all(|&v| v <= 0.0) {
            return; // nothing below is reached
        }
        let sigma = self.average_strategy(node);
        let saved = reaches[actor].clone();
        for a in 0..nd.actions.len() {
            for h in 0..NUM_CLASSES {
                reaches[actor][h] = saved[h] * sigma[a * NUM_CLASSES + h];
            }
            self.leaf3_walk(self.child(node, a), reaches, st, at);
        }
        reaches[actor] = saved;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preflop::{equity::EquityTable, PreflopConfig};

    /// Built in memory: a test must not touch the repository's cached table.
    fn table() -> Arc<EquityTable> {
        static T: std::sync::OnceLock<Arc<EquityTable>> = std::sync::OnceLock::new();
        T.get_or_init(|| Arc::new(EquityTable::build(300))).clone()
    }

    fn game() -> PreflopSolver {
        game_with(&[2.5])
    }

    fn game_with(open_raises: &[f64]) -> PreflopSolver {
        let cfg: PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "stack": 40.0, "posts": [0.0, 0.5, 1.0], "limp": true,
            "open_raises": open_raises, "raise_mults": [3.0], "max_raises": 3, "add_allin": true,
            "rake_pct": 5.0, "rake_cap": 2.0, "realization": "leafnet",
        }))
        .unwrap();
        PreflopSolver::new(cfg, table()).unwrap()
    }

    fn file(sizes: &[usize], members: usize, fill: impl Fn(usize) -> f32) -> Vec<u8> {
        let header = if members > 1 {
            serde_json::json!({"format": "gtopen-leaf-net-3p", "players": 3, "sizes": sizes,
                               "ensemble": vec![sizes; members]})
        } else {
            serde_json::json!({"format": "gtopen-leaf-net-3p", "players": 3, "sizes": sizes})
        };
        let blob = serde_json::to_vec(&header).unwrap();
        let mut bytes = MAGIC.to_vec();
        bytes.extend((blob.len() as u32).to_le_bytes());
        bytes.extend(&blob);
        let mut k = 0usize;
        let mut push = |v: f32| {
            bytes.extend(v.to_le_bytes());
        };
        for _ in 0..members {
            for _ in 0..sizes[0] {
                push(0.0); // mu
            }
            for _ in 0..sizes[0] {
                push(1.0); // sd
            }
            for win in sizes.windows(2) {
                for _ in 0..win[0] * win[1] + win[1] {
                    push(fill(k));
                    k += 1;
                }
            }
        }
        bytes
    }

    #[test]
    fn a_net_file_loads_and_computes_what_its_weights_say() {
        // one hidden unit that adds up the inputs; every output reads it with weight 2 and bias 0.5
        let sizes = [INPUTS3, 1, OUTPUTS3];
        let fill = |k: usize| {
            if k < INPUTS3 {
                1.0 // first layer weights
            } else if k == INPUTS3 {
                0.0 // its bias
            } else if k < INPUTS3 + 1 + OUTPUTS3 {
                2.0
            } else {
                0.5
            }
        };
        let net = LeafNet3::from_bytes(&file(&sizes, 1, fill)).unwrap();
        let mut x = vec![0f32; INPUTS3];
        x[3] = 0.25;
        x[400] = 0.5;
        let y = net.correction(&x);
        assert_eq!(y.len(), OUTPUTS3);
        assert!(y.iter().all(|v| (v - 2.0).abs() < 1e-6), "0.75 x 2 + 0.5");
        x[3] = -5.0; // the hidden unit goes below zero and is cut off
        assert!(net.correction(&x).iter().all(|v| (v - 0.5).abs() < 1e-6));
        // two members: the mean (the second member's weights follow the first's)
        let both = LeafNet3::from_bytes(&file(&sizes, 2, |k| {
            let per = INPUTS3 + 1 + 2 * OUTPUTS3;
            if k < per {
                fill(k)
            } else if k - per < INPUTS3 + 1 + OUTPUTS3 {
                0.0
            } else {
                1.5
            }
        }))
        .unwrap();
        x[3] = 0.25;
        assert!(both.correction(&x).iter().all(|v| (v - 1.75).abs() < 1e-6));
    }

    #[test]
    fn an_untidied_three_player_file_loses_only_unused_units() {
        // Of twelve hidden units only the first has a normal weight coming in.
        let width = 12;
        let bytes = file(&[INPUTS3, width, OUTPUTS3], 1, |k| {
            if k < INPUTS3 * width && !k.is_multiple_of(width) {
                -f32::MIN_POSITIVE / 2.0
            } else if (INPUTS3 * width..(INPUTS3 + 1) * width).contains(&k) {
                0.0
            } else {
                0.125
            }
        });
        let raw = LeafNet3::parse(&bytes).unwrap();
        let net = LeafNet3::from_bytes(&bytes).unwrap();
        assert_eq!(raw.working_sizes(), [[INPUTS3, width, OUTPUTS3]]);
        assert_eq!(net.working_sizes(), [[INPUTS3, 1, OUTPUTS3]]);
        let x = vec![0.25; INPUTS3];
        let want = raw.correction(&x);
        let got = net.correction(&x);
        assert!(want.iter().all(|&v| v > 0.125));
        assert!(want
            .iter()
            .zip(got)
            .all(|(a, b)| a.to_bits() == b.to_bits()));
    }

    #[test]
    fn even_a_constant_net_has_nonempty_layers_for_the_card() {
        // The entire second layer reads the first, but the output reads none of it.
        let last = (INPUTS3 + 1) * 5 + (5 + 1) * 4;
        let bytes = file(&[INPUTS3, 5, 4, OUTPUTS3], 1, |k| {
            if (last..last + 4 * OUTPUTS3).contains(&k) {
                0.0
            } else {
                0.75
            }
        });
        let net = LeafNet3::from_bytes(&bytes).unwrap();
        assert_eq!(net.working_sizes(), [[INPUTS3, 1, 1, OUTPUTS3]]);
        assert_eq!(net.correction(&[1.0; INPUTS3]), [0.75; OUTPUTS3]);
    }

    #[test]
    fn the_shipped_three_player_nets_are_already_tidy() {
        let range = |step| {
            (0..NUM_CLASSES)
                .map(|i| (i % step) as f32)
                .collect::<Vec<_>>()
        };
        let (a, b, c) = (range(3), range(7), range(13));
        for shipped in SHIPPED_NETS_3P {
            let path = format!("cache/{}", shipped.file);
            let bytes = std::fs::read(crate::files::shipped(&path)).unwrap();
            assert!(bytes.len() < 2_000_000, "{path}");
            let raw = LeafNet3::parse(&bytes).unwrap();
            let net = LeafNet3::from_bytes(&bytes).unwrap();
            assert!(
                raw.members
                    .iter()
                    .flat_map(Member::values)
                    .all(|x| !x.is_subnormal()),
                "{path}"
            );
            assert_eq!(raw.working_sizes(), net.working_sizes(), "{path}");
            for kind in 0..4 {
                let x = LeafNet3::features([&a, &b, &c], 7.5, 97.5, 0.05, 3.0, kind);
                let want = raw.correction(&x);
                let got = net.correction(&x);
                assert!(want.iter().all(|v| v.is_finite()), "{path}");
                assert!(want.iter().any(|v| v.abs() > 0.01), "{path}");
                assert_eq!(got.len(), OUTPUTS3);
                assert!(
                    want.iter()
                        .zip(got)
                        .all(|(a, b)| a.to_bits() == b.to_bits()),
                    "{path}"
                );
            }
        }
    }

    #[test]
    fn rejects_files_that_are_not_three_player_nets() {
        assert!(LeafNet3::from_bytes(b"nonsense").is_err());
        let good = file(&[INPUTS3, 2, OUTPUTS3], 1, |_| 0.1);
        assert!(LeafNet3::from_bytes(&good).is_ok());
        assert!(LeafNet3::from_bytes(&good[..good.len() - 4]).is_err());
        let mut longer = good.clone();
        longer.extend(0f32.to_le_bytes());
        assert!(LeafNet3::from_bytes(&longer).is_err());
        // the heads-up layout, and a heads-up file
        assert!(LeafNet3::from_bytes(&file(&[686, 2, 338], 1, |_| 0.1)).is_err());
        let two = std::fs::read("../../cache/leaf_net_v1.bin").unwrap();
        assert!(LeafNet3::from_bytes(&two).is_err());
        // and the heads-up loader does not take a three-player file
        assert!(super::super::leafnet::LeafNet::from_bytes(&good).is_err());
    }

    /// What the GPU engine uploads once is what a refresh here would build.
    #[cfg(feature = "card")]
    #[test]
    fn the_pots_numbers_for_the_card_are_those_of_a_refresh() {
        let mut s = game();
        s.install_leaf3_net(Arc::new(constant_net3(&vec![0.0; OUTPUTS3])))
            .unwrap();
        let numbers = s.leaf3_pot_inputs().unwrap();
        let st = s.leaf3.as_ref().unwrap();
        assert_eq!(numbers.len(), st.nodes.len() * META);
        let range = vec![1f32; NUM_CLASSES];
        for ((&node, seats), got) in st.nodes.iter().zip(&st.seats).zip(numbers.chunks(META)) {
            let nd = &s.nodes[node as usize];
            let left = seats.map(|q| s.cfg.left(q as usize, nd.invested[q as usize]));
            let x = LeafNet3::features(
                [&range, &range, &range],
                nd.pot,
                left.into_iter().fold(f64::MAX, f64::min),
                0.05,
                2.0,
                pot_type_for_raises(nd.raises),
            );
            assert_eq!(got, &x[SEATS * NUM_CLASSES..], "node {node}");
        }
    }

    #[test]
    fn inputs_are_laid_out_as_the_training_tool_lays_them_out() {
        let mut a = vec![0f32; NUM_CLASSES];
        a[0] = 0.5;
        a[7] = 0.25;
        a[9] = 0.0002; // rounds to nothing, as a pooled range has three decimals
        let b = vec![2.0f32; NUM_CLASSES];
        let c = vec![0f32; NUM_CLASSES];
        let x = LeafNet3::features([&a, &b, &c], 7.5, 97.5, 0.05, 3.0, 1);
        assert_eq!(x.len(), INPUTS3);
        assert_eq!((x[0], x[7], x[9], x[1]), (1.0, 0.5, 0.0, 0.0));
        assert!(x[NUM_CLASSES..2 * NUM_CLASSES].iter().all(|&v| v == 1.0));
        assert!(x[2 * NUM_CLASSES..3 * NUM_CLASSES]
            .iter()
            .all(|&v| v == 0.0));
        let m = &x[3 * NUM_CLASSES..];
        let want = [
            7.5f64.ln(),
            97.5f64.ln(),
            (97.5f64 / 7.5).ln(),
            0.5,
            0.4,
            1.0,
            0.0,
            1.0,
            0.0,
            0.0,
        ];
        for (got, want) in m.iter().zip(want) {
            assert!((*got as f64 - want).abs() < 1e-6, "{m:?}");
        }
    }

    #[test]
    fn a_zero_net_prices_a_plain_check_down() {
        let mut plain = game();
        let mut with = game();
        with.install_leaf3_net(Arc::new(constant_net3(&[0.0; OUTPUTS3])))
            .unwrap();
        assert!(with.leaf3_terminals().unwrap() > 0);
        for _ in 0..60 {
            plain.iterate();
            with.iterate();
        }
        assert_eq!(with.leaf3.as_ref().unwrap().refreshes, 1);
        let (ga, ea) = plain.gaps_and_evs();
        let (gb, eb) = with.gaps_and_evs();
        assert_eq!((ga, ea), (gb, eb));
    }

    #[test]
    fn corrections_land_on_the_right_seat_and_class() {
        let mut s = game();
        // seat sides in flop action order: SB (1), BB (2), BTN (0)
        let mut bias = vec![0f32; OUTPUTS3];
        for side in 0..SEATS {
            for h in 0..NUM_CLASSES {
                bias[side * NUM_CLASSES + h] = 0.01 * (side as f32 + 1.0) + 0.0001 * h as f32;
            }
        }
        for _ in 0..10 {
            s.iterate();
        }
        // a three-player flop terminal everybody reaches
        let node = (0..s.nodes.len())
            .find(|&i| {
                let nd = &s.nodes[i];
                nd.kind == KIND_POT_SHARE && nd.live.count_ones() == 3 && nd.side_pots.is_empty()
            })
            .unwrap();
        let reaches = s.root_reaches();
        let mut before = vec![vec![0f32; NUM_CLASSES]; 3];
        for (p, out) in before.iter_mut().enumerate() {
            s.terminal_value(node, p, &reaches, out);
        }
        s.install_leaf3_net(Arc::new(constant_net3(&bias))).unwrap();
        let stats = s.refresh_leaf3_values().unwrap();
        assert!(stats.priced > 0 && stats.priced <= stats.terminals);
        assert!(stats.mean_abs > 0.0 && stats.max_abs < 0.05);
        assert_eq!(stats.cut, 0.0, "nothing is near the limit");
        let st = s.leaf3.as_ref().unwrap();
        let k = st.slot[node] as usize;
        assert_eq!(st.seats[k], [1, 2, 0], "SB first, the button last");
        let pot = s.nodes[node].pot;
        for (p, was) in before.iter().enumerate() {
            let side = st.seats[k].iter().position(|&q| q as usize == p).unwrap();
            let mut after = vec![0f32; NUM_CLASSES];
            s.terminal_value(node, p, &reaches, &mut after);
            // root reaches: the other two seats' mass is 1 each
            for h in [0usize, 57, 168] {
                let want = pot * bias[side * NUM_CLASSES + h] as f64;
                let got = (after[h] - was[h]) as f64;
                assert!(
                    (got - want).abs() < 1e-4,
                    "seat {p} class {h}: {got} vs {want}"
                );
            }
        }
    }

    /// A net that asks for more than the whole pot is cut there, and the
    /// summary says for how much of the weight: here one seat of three.
    #[test]
    fn corrections_past_the_limit_are_cut_and_counted() {
        let mut s = game();
        for _ in 0..10 {
            s.iterate();
        }
        let mut bias = vec![0.02f32; OUTPUTS3];
        bias[NUM_CLASSES..2 * NUM_CLASSES].fill(-1.5);
        s.install_leaf3_net(Arc::new(constant_net3(&bias))).unwrap();
        let stats = s.refresh_leaf3_values().unwrap();
        assert!(stats.priced > 0);
        assert!((stats.max_abs - MAX_CORRECTION as f64).abs() < 1e-9);
        assert!((stats.cut - 1.0 / 3.0).abs() < 1e-6, "{}", stats.cut);
        let st = s.leaf3.as_ref().unwrap();
        assert!(st.corr.iter().all(|c| c.abs() <= MAX_CORRECTION));
    }

    /// More terminals than the net runs on at a time, each with ranges of its
    /// own, and some that nobody reaches. Checks per-terminal bitwise parity
    /// and all reported `Leaf3Refresh` aggregates (including clamping).
    #[test]
    fn a_refresh_gives_each_terminal_what_the_net_gives_it_alone() {
        let mut s = game_with(&[2.5, 3.5, 4.5]);
        let weight = |k: usize| ((k * 7919) % 101) as f32 / 50.0 - 0.85;
        let net = LeafNet3::from_bytes(&file(&[INPUTS3, 4, OUTPUTS3], 1, weight)).unwrap();
        s.install_leaf3_net(Arc::new(net)).unwrap();
        let per = SEATS * NUM_CLASSES;
        let terminals = s.leaf3.as_ref().unwrap().nodes.len();
        assert!(terminals > 32, "{terminals} terminals");
        let nobody = |k: usize| k % 5 == 3;
        let range = |i: usize| match nobody(i / per) {
            true => 0.0,
            false => ((i % per * 31 + i / per * 17) % 23) as f32 / 22.0,
        };
        let dealt = |i: usize| range(i) * class_prob(i % NUM_CLASSES);
        let reach: Vec<f32> = (0..terminals * per).map(dealt).collect();
        // Verify cross-thread-count determinism across distinct batch sizes (1 thread vs 8 threads).
        let pool1 = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap();
        let pool8 = rayon::ThreadPoolBuilder::new()
            .num_threads(8)
            .build()
            .unwrap();
        let stats = pool1.install(|| s.refresh_leaf3_from(&reach).unwrap());
        let corr1 = s.leaf3.as_ref().unwrap().corr.clone();
        let stats_again = pool8.install(|| s.refresh_leaf3_from(&reach).unwrap());
        let corr8 = s.leaf3.as_ref().unwrap().corr.clone();
        assert_eq!(stats.priced, stats_again.priced);
        assert_eq!(stats.terminals, stats_again.terminals);
        assert_eq!(stats.mean_abs.to_bits(), stats_again.mean_abs.to_bits());
        assert_eq!(stats.max_abs.to_bits(), stats_again.max_abs.to_bits());
        assert_eq!(stats.cut.to_bits(), stats_again.cut.to_bits());
        assert!(corr1
            .iter()
            .zip(&corr8)
            .all(|(a, b)| a.to_bits() == b.to_bits()));
        assert_eq!(stats.priced, (0..terminals).filter(|&k| !nobody(k)).count());
        assert_eq!(stats.terminals, terminals);
        let st = s.leaf3.as_ref().unwrap();
        let (mut want_priced, mut want_joint, mut want_abs, mut want_max, mut want_cut) =
            (0usize, 0f64, 0f64, 0f64, 0f64);
        for (k, (corr, reach)) in st.corr.chunks(per).zip(reach.chunks(per)).enumerate() {
            let nd = &s.nodes[st.nodes[k] as usize];
            let mut played = reach.to_vec();
            for (i, r) in played.iter_mut().enumerate() {
                *r /= class_prob(i % NUM_CLASSES);
            }
            let x = LeafNet3::features(
                std::array::from_fn(|side| &played[side * NUM_CLASSES..][..NUM_CLASSES]),
                s.felt_pot(nd),
                s.leaf3_stack(st.nodes[k] as usize, &st.seats[k]),
                0.05,
                2.0,
                pot_type_for_raises(nd.raises),
            );
            let want = match nobody(k) {
                true => vec![0.0; per],
                false => {
                    let raw = st.net.correction(&x);
                    let trio: [&[f32]; SEATS] = std::array::from_fn(|side| {
                        &reach[side * NUM_CLASSES..(side + 1) * NUM_CLASSES]
                    });
                    let mass = trio.map(|r| r.iter().sum::<f32>());
                    let joint: f64 = mass.iter().map(|&m| m as f64).product();
                    let (mut abs, mut max, mut cut) = (0f64, 0f64, 0f64);
                    let clamped: Vec<f32> = raw
                        .iter()
                        .enumerate()
                        .map(|(idx, &r)| {
                            let side = idx / NUM_CLASSES;
                            let h = idx % NUM_CLASSES;
                            let c = r.clamp(-MAX_CORRECTION, MAX_CORRECTION);
                            let w = (trio[side][h] / mass[side]) as f64;
                            abs += w * c.abs() as f64 / SEATS as f64;
                            if r.abs() > MAX_CORRECTION {
                                cut += w / SEATS as f64;
                            }
                            if w > 0.0 {
                                max = max.max(c.abs() as f64);
                            }
                            c
                        })
                        .collect();
                    want_priced += 1;
                    want_joint += joint;
                    want_abs += joint * abs;
                    want_max = want_max.max(max);
                    want_cut += joint * cut;
                    clamped
                }
            };
            for (a, b) in corr.iter().zip(want) {
                assert_eq!(a.to_bits(), b.to_bits(), "terminal {k}");
            }
        }
        assert_eq!(stats.priced, want_priced);
        assert_eq!(stats.max_abs.to_bits(), want_max.to_bits());
        assert!(
            want_cut > 0.0,
            "fixture should exercise correction clamping"
        );
        assert_eq!(stats.mean_abs.to_bits(), (want_abs / want_joint).to_bits());
        assert_eq!(stats.cut.to_bits(), (want_cut / want_joint).to_bits());

        // Single-member and multi-member `-0.0` normalize to `+0.0`, matching
        // pre-batching accumulation from `+0.0`.
        let neg_zero = constant_net3(&vec![-0.0; OUTPUTS3]);
        assert_eq!(
            neg_zero.correction(&vec![0.0; INPUTS3])[0].to_bits(),
            0.0f32.to_bits()
        );
        assert!(neg_zero.correction_batch(&[]).is_empty());
        let two_member = LeafNet3 {
            header: serde_json::json!({"players": 3, "sizes": [INPUTS3, 1, OUTPUTS3]}),
            members: vec![
                Member {
                    mu: vec![0.0; INPUTS3],
                    sd: vec![1.0; INPUTS3],
                    layers: vec![
                        Layer::new(INPUTS3, vec![0.0; INPUTS3], vec![0.0]),
                        Layer::new(1, vec![0.0; OUTPUTS3], vec![-0.0; OUTPUTS3]),
                    ],
                },
                Member {
                    mu: vec![0.0; INPUTS3],
                    sd: vec![1.0; INPUTS3],
                    layers: vec![
                        Layer::new(INPUTS3, vec![0.0; INPUTS3], vec![0.0]),
                        Layer::new(1, vec![0.0; OUTPUTS3], vec![-0.0; OUTPUTS3]),
                    ],
                },
            ],
        };
        assert_eq!(
            two_member.correction(&vec![0.0; INPUTS3])[0].to_bits(),
            0.0f32.to_bits()
        );
        // Legitimate negative subnormal underflow during averaging preserves `-0.0`.
        let underflow = LeafNet3 {
            header: serde_json::json!({"players": 3, "sizes": [INPUTS3, 1, OUTPUTS3]}),
            members: vec![
                Member {
                    mu: vec![0.0; INPUTS3],
                    sd: vec![1.0; INPUTS3],
                    layers: vec![
                        Layer::new(INPUTS3, vec![0.0; INPUTS3], vec![0.0]),
                        Layer::new(
                            1,
                            vec![0.0; OUTPUTS3],
                            vec![f32::from_bits(0x8000_0001); OUTPUTS3],
                        ),
                    ],
                },
                Member {
                    mu: vec![0.0; INPUTS3],
                    sd: vec![1.0; INPUTS3],
                    layers: vec![
                        Layer::new(INPUTS3, vec![0.0; INPUTS3], vec![0.0]),
                        Layer::new(1, vec![0.0; OUTPUTS3], vec![0.0; OUTPUTS3]),
                    ],
                },
            ],
        };
        assert_eq!(
            underflow.correction(&vec![0.0; INPUTS3])[0].to_bits(),
            (-0.0f32).to_bits()
        );
    }

    #[test]
    fn the_net_needs_the_learned_realization() {
        let cfg: PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "stack": 40.0, "posts": [0.0, 0.5, 1.0],
            "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3, "realization": "balanced",
        }))
        .unwrap();
        let mut s = PreflopSolver::new(cfg, table()).unwrap();
        assert!(s
            .install_leaf3_net(Arc::new(constant_net3(&[0.0; OUTPUTS3])))
            .is_err());
        assert!(s.leaf3_terminals().is_none() && s.refresh_leaf3_values().is_none());
    }

    /// The test game with settings added on top.
    fn settings(extra: serde_json::Value) -> PreflopConfig {
        let mut v = serde_json::json!({
            "positions": ["BTN", "SB", "BB"], "stack": 40.0, "posts": [0.0, 0.5, 1.0], "limp": true,
            "open_raises": [2.5], "raise_mults": [3.0], "max_raises": 3, "add_allin": true,
            "rake_pct": 5.0, "rake_cap": 2.0, "realization": "leafnet",
        });
        for (k, x) in extra.as_object().unwrap() {
            v[k.as_str()] = x.clone();
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn a_game_that_names_the_net_is_priced_with_it() {
        let named = settings(serde_json::json!({"leaf_net_3p": "v1"}));
        let mut with = PreflopSolver::new(named.clone(), table()).unwrap();
        let terminals = with.leaf3_terminals().unwrap();
        assert!(terminals > 0);
        // the size walk counts the same flops before the game is built
        let est = crate::preflop::estimate_tree(&named).unwrap();
        assert_eq!(est.gpu.leaf3_terminals as usize, terminals);
        // a game that names none is the check-down it always was
        let mut plain = game();
        assert!(plain.leaf3_terminals().is_none());
        assert!(!serde_json::to_string(&plain.cfg)
            .unwrap()
            .contains("leaf_net_3p"));
        for _ in 0..60 {
            plain.iterate();
            with.iterate();
        }
        let stats = with.refresh_leaf3_values().unwrap();
        assert!(stats.priced > 0 && stats.mean_abs > 0.0);
        assert_ne!(plain.gaps_and_evs(), with.gaps_and_evs());
        // the net's value is added to the multiway model's check-down, so the old model cannot carry it
        let mut fresh = PreflopSolver::new(named, table()).unwrap();
        assert!(fresh.set_multiway_equity_model("legacy_product").is_err());
        assert!(fresh.leaf3_terminals().is_some());
    }

    #[test]
    fn a_game_cannot_name_a_net_it_cannot_use() {
        let refused = |extra: serde_json::Value, word: &str| {
            let e = PreflopSolver::new(settings(extra.clone()), table())
                .err()
                .unwrap_or_else(|| panic!("{extra} was built"));
            assert!(e.contains(word), "{extra}: {e}");
            // and the size walk, which the page asks before a build, says the same
            assert!(crate::preflop::estimate_tree(&settings(extra)).is_err());
        };
        refused(
            serde_json::json!({"leaf_net_3p": "v9"}),
            "not a shipped net",
        );
        refused(
            serde_json::json!({"leaf_net_3p": "../../cache/leaf_net_v1.bin"}),
            "not a shipped net",
        );
        refused(
            serde_json::json!({"leaf_net_3p": "v1", "realization": "balanced"}),
            "leafnet",
        );
    }

    #[test]
    fn with_payouts_the_net_is_worth_what_its_chips_are_worth_in_prizes() {
        let solve = |icm: Option<serde_json::Value>| {
            let mut extra =
                serde_json::json!({"leaf_net_3p": "v1", "rake_pct": 0.0, "rake_cap": 0.0});
            if let Some(icm) = icm {
                extra["icm"] = icm;
            }
            let mut s = PreflopSolver::new(settings(extra), table()).unwrap();
            for _ in 0..60 {
                s.iterate();
            }
            assert!(s
                .leaf3
                .as_ref()
                .unwrap()
                .corr
                .iter()
                .any(|c| c.abs() > 0.01));
            s
        };
        // when the winner takes it all, prizes are chips
        let chips = solve(None).gaps_and_evs();
        for three in [0.0, 0.2] {
            let icm = serde_json::json!(
                {"payouts": [100.0], "field": [20.0, 35.0], "stack_off_3p": three}
            );
            let prizes = solve(Some(icm)).gaps_and_evs();
            for (x, y) in (chips.0.iter().chain(&chips.1)).zip(prizes.0.iter().chain(&prizes.1)) {
                assert!((x - y).abs() < 2e-3, "stack-off {three}: {x} vs {y}");
            }
        }
        // with a pay ladder every class's correction is scaled alike, by less than the pot
        let mut s = solve(Some(
            serde_json::json!({"payouts": [50.0, 30.0, 20.0], "field": [20.0], "stack_off_3p": 0.2}),
        ));
        let st = s.leaf3.as_ref().unwrap();
        let (node, seat) = (st.nodes[0] as usize, st.seats[0][2] as usize);
        let corr = st.corr[2 * NUM_CLASSES..3 * NUM_CLASSES].to_vec();
        let reaches: Vec<Vec<f32>> = (0..3)
            .map(|_| (0..NUM_CLASSES).map(class_prob).collect())
            .collect();
        let (mut with, mut without) = (vec![0f32; NUM_CLASSES], vec![0f32; NUM_CLASSES]);
        s.terminal_value(node, seat, &reaches, &mut with);
        s.leaf3 = None;
        s.terminal_value(node, seat, &reaches, &mut without);
        let pot = s.nodes[node].pot;
        let worth: Vec<f64> = (0..NUM_CLASSES)
            .filter(|&h| corr[h].abs() > 0.02)
            .map(|h| (with[h] - without[h]) as f64 / corr[h] as f64 / pot)
            .collect();
        assert!(worth.len() > 20, "{}", worth.len());
        for x in &worth {
            assert!((x - worth[0]).abs() < 1e-3, "{x} vs {}", worth[0]);
            assert!((0.3..0.99).contains(x), "{x} of the pot");
        }
    }

    #[test]
    fn saves_of_a_game_with_the_net_use_v12_and_round_trip() {
        use crate::preflop::save::{MAGIC_LEAF3, MAGIC_RAKE3BET};
        let path =
            std::env::temp_dir().join(format!("gtopen-leaf3-save-{}.gtop", std::process::id()));
        let path = path.to_str().unwrap();
        let rewrite = |change: &dyn Fn(&mut serde_json::Value)| {
            let bytes = std::fs::read(path).unwrap();
            let end = 12 + bytes[12..].iter().position(|&b| b == b'\n').unwrap();
            let mut header: serde_json::Value = serde_json::from_slice(&bytes[12..end]).unwrap();
            change(&mut header);
            let mut out = bytes[..12].to_vec();
            out.extend(serde_json::to_vec(&header).unwrap());
            out.extend_from_slice(&bytes[end..]);
            std::fs::write(path, out).unwrap();
        };
        let mut s = PreflopSolver::new(settings(serde_json::json!({"leaf_net_3p": "v1"})), table())
            .unwrap();
        for _ in 0..60 {
            s.iterate();
        }
        s.leaf_settle(false);
        s.leaf3_settle(false);
        s.save_game(path).unwrap();
        assert_eq!(&std::fs::read(path).unwrap()[..12], MAGIC_LEAF3);
        let loaded = PreflopSolver::load_game(path, table()).unwrap();
        assert_eq!(loaded.cfg.leaf_net_3p.as_deref(), Some("v1"));
        assert_eq!(loaded.arena_snapshot(), s.arena_snapshot());
        // priced as it was solved: the loaded game shows the values the solve ended with
        assert_eq!(loaded.gaps_and_evs(), s.gaps_and_evs());
        // a v12 file whose header lost the net must not continue as a check-down game
        rewrite(&|h| {
            h["config"].as_object_mut().unwrap().remove("leaf_net_3p");
        });
        let e = PreflopSolver::load_game(path, table()).err().unwrap();
        assert!(e.contains("v12"), "{e}");
        // an older file claiming a net must not be read as one
        let mut old = game();
        for _ in 0..3 {
            old.iterate();
        }
        old.save_game(path).unwrap();
        assert_ne!(&std::fs::read(path).unwrap()[..12], MAGIC_LEAF3);
        rewrite(&|h| h["config"]["leaf_net_3p"] = "v1".into());
        let e = PreflopSolver::load_game(path, table()).err().unwrap();
        assert!(e.contains("v12"), "{e}");
        // v12 carries the earlier features, each present or not: the 3-bet rake rule (v11) here
        let both = settings(serde_json::json!({"leaf_net_3p": "v1", "rake_threebet": true}));
        let mut s = PreflopSolver::new(both, table()).unwrap();
        for _ in 0..3 {
            s.iterate();
        }
        s.save_game(path).unwrap();
        assert_eq!(&std::fs::read(path).unwrap()[..12], MAGIC_LEAF3);
        let loaded = PreflopSolver::load_game(path, table()).unwrap();
        assert!(loaded.cfg.rake_threebet && loaded.cfg.leaf_net_3p.is_some());
        assert_eq!(loaded.arena_snapshot(), s.arena_snapshot());
        // and a game with that rule alone still saves as v11
        let mut s = PreflopSolver::new(
            settings(serde_json::json!({"rake_threebet": true})),
            table(),
        )
        .unwrap();
        s.iterate();
        s.save_game(path).unwrap();
        assert_eq!(&std::fs::read(path).unwrap()[..12], MAGIC_RAKE3BET);
        assert!(PreflopSolver::load_game(path, table()).is_ok());
        std::fs::remove_file(path).unwrap();
    }
}
